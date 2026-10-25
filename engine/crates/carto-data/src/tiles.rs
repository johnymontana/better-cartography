//! Vector tile fetching, decoding and the persistent project tile cache.
//! Tiles are ordinary spatial tables, so style filters and expressions stay SQL.

use std::io::Read;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use carto_core::{Bbox, TileUrl};
use geozero::mvt::{Message, Tile, tile};
use geozero::wkb::{WkbDialect, WkbWriter};
use geozero::{GeomProcessor, GeozeroGeometry, ToGeo};
use serde_json::{Map, Value};

use crate::{DataError, Database, quote_ident};

pub const MERCATOR_WIDTH: f64 = 40_075_016.685_578_49;
pub const MAX_TILES_PER_BUILD: usize = 64;
pub const MAX_TILE_ROWS: usize = 2_000_000;
const MAX_TILE_BYTES: usize = 64 * 1024 * 1024;
/// How long one tile request may take, headers and body.
const TILE_TIMEOUT: Duration = Duration::from_secs(30);
/// The geometry preparation of a cached tile (`prepare_tile_geometry`):
/// `_fetched.geometry_version`. Version 0 tiles are upgraded offline.
pub const TILE_GEOMETRY_VERSION: u8 = 1;

/// Why one tile could not be cached (#272). None of them writes a
/// `_fetched` row: the only negative cache is a genuine 404/204, so a
/// failure is never remembered as an empty tile.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TileFetchError {
    /// 408, 429, 5xx, a timeout or a transport failure: asking again later
    /// may succeed.
    #[error("{0}")]
    Retryable(String),
    /// Retryable, and the server said how long to wait first (a 408, 429 or
    /// 5xx with `Retry-After` in seconds).
    #[error("{reason}")]
    RetryAfter { reason: String, after: Duration },
    /// A payload that does not decode as a vector tile (a 2xx that is not
    /// MVT, malformed geometry, a body over 64 MiB), an archive that cannot
    /// be opened or read, or a refusal no retry changes.
    #[error("{0}")]
    Invalid(String),
    /// The document closed or its database was replaced mid-request.
    #[error("the tile request was cancelled")]
    Cancelled,
}

impl TileFetchError {
    /// Whether asking again later may succeed by itself.
    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::Retryable(_) | Self::RetryAfter { .. })
    }

    /// How long the server asked to wait before the next request.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::RetryAfter { after, .. } => Some(*after),
            _ => None,
        }
    }
}

impl From<TileFetchError> for DataError {
    fn from(e: TileFetchError) -> Self {
        DataError::Other(e.to_string())
    }
}

/// What [`Database::fetch_tile`] did with one tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileFetched {
    /// It was cached already (and prepared now if it was not); nothing was
    /// requested. `empty` for the negative cache.
    Cached { empty: bool },
    /// Fetched and stored with this many features.
    Inserted(usize),
    /// The source has no such tile (404/204, or an archive miss): stored as
    /// the negative cache.
    Empty,
}

/// How far [`Database::fetch_tile_within`] evicts after an insert: down to
/// `max_rows` features, never removing a pinned tile, the stored one or
/// those `keep` returns (the tiles some view still draws). `keep` is asked
/// once per insert, after the fetch, so it reflects the newest views.
pub struct TileBudget<'a> {
    pub max_rows: usize,
    pub keep: &'a dyn Fn() -> Vec<TileCoord>,
}

/// What [`Database::fetch_tile_within`] did, and the tiles its eviction
/// removed, which are no longer cached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileStored {
    pub fetched: TileFetched,
    pub evicted: Vec<TileCoord>,
}

/// A tile URL, URL template or PMTiles location as it may be reported
/// (#272): a `scheme://` location loses its user information, query and
/// fragment, any of which may carry a credential (`user:pass@`, `?key=`, a
/// presigned `X-Amz-Signature`); a local path is returned as it is.
///
/// It works on the text rather than through `url::Url`, which would
/// percent-encode a template's `{z}` placeholders and refuses `{s}` in a
/// host, so a template reads back as it was entered.
pub fn redacted_url(location: &str) -> String {
    let Some((scheme, rest)) = location.split_once("://") else {
        return location.to_string();
    };
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    format!("{scheme}://{host}{path}")
}

/// `message` with `location` [redacted](redacted_url) wherever it appears,
/// as given or percent-encoded in a GDAL `/vsicurl?…&url=` path, and so
/// is every other `scheme://` URL in it (a redirect GDAL followed): GDAL's
/// network errors print the URL they requested, query included.
pub fn redacted_message(message: &str, location: &str) -> String {
    let shown = redacted_url(location);
    let mut message = message.to_string();
    if location.contains("://") {
        message = message
            .replace(location, &shown)
            .replace(&percent_encoded(location), &shown);
    }
    let mut out = String::with_capacity(message.len());
    let mut rest = message.as_str();
    while let Some(at) = rest.find("://") {
        // The scheme: the ASCII letters before `://`.
        let start = rest[..at]
            .rfind(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.'))
            .map_or(0, |i| i + 1);
        // The URL ends at whitespace, a quote or a closing bracket.
        let end = rest[at..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '>' | ')' | ']'))
            .map_or(rest.len(), |i| at + i);
        out.push_str(&rest[..start]);
        out.push_str(&redacted_url(&rest[start..end]));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// `text` percent-encoded as `crate::pmtiles` puts a URL in a `/vsicurl`
/// path.
fn percent_encoded(text: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            write!(&mut encoded, "%{byte:02X}").expect("write to String");
        }
    }
    encoded
}

/// Whether a GDAL network error on a remote archive says asking again may
/// succeed: a 408, 429 or 5xx response, a timeout or a lost connection.
/// Anything else (a 403 or 404, a malformed archive) stays as it is.
fn transient_network_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    // GDAL: "HTTP response code: <code>" or "HTTP response code on <url>:
    // <code>"; the code is the first number after the URL, if any.
    if let Some(rest) = lower.split("response code").nth(1) {
        let rest = rest.strip_prefix(" on ").map_or(rest, |url| {
            url.split_once(char::is_whitespace)
                .map_or("", |(_, tail)| tail)
        });
        let code = rest
            .trim_start_matches(|c: char| !c.is_ascii_digit())
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|c| c.parse::<u16>().ok());
        if let Some(code) = code {
            return matches!(code, 408 | 429 | 500..=599);
        }
    }
    [
        "timed out",
        "timeout",
        "resolve",
        "couldn't connect",
        "could not connect",
        "connection",
        "recv failure",
        "send failure",
    ]
    .iter()
    .any(|what| lower.contains(what))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileCoord {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

impl TileCoord {
    pub fn new(z: u8, x: u32, y: u32) -> Result<Self, DataError> {
        if z > 30 || x >= 1u32 << z || y >= 1u32 << z {
            return Err(DataError::Other(format!("invalid tile {z}/{x}/{y}")));
        }
        Ok(Self { z, x, y })
    }

    pub fn bounds(self) -> Bbox {
        let size = MERCATOR_WIDTH / 2f64.powi(i32::from(self.z));
        let left = -MERCATOR_WIDTH / 2.0 + f64::from(self.x) * size;
        let top = MERCATOR_WIDTH / 2.0 - f64::from(self.y) * size;
        Bbox::new(left, top - size, left + size, top)
    }
}

/// A source returns an absent tile for HTTP 404/204 or an archive miss.
pub trait TileFetcher {
    fn fetch(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, DataError>;

    /// [`fetch`](Self::fetch) with its failure classified (#272). A source
    /// that cannot tell says [`TileFetchError::Retryable`]: an unclassified
    /// failure must never become a permanent empty tile.
    fn try_fetch(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, TileFetchError> {
        self.fetch(z, x, y)
            .map_err(|e| TileFetchError::Retryable(e.to_string()))
    }
}

/// Archive readers survive scene builds, so their root and leaf directories
/// are fetched once. Raster readers retain their own archive handle.
pub struct PmtilesFetcher {
    path_or_url: String,
}

impl PmtilesFetcher {
    /// Delay opening until a tile is missing from the project database;
    /// previously visited vector views then reopen without the archive.
    pub fn new(path_or_url: &str) -> Result<Self, DataError> {
        TileUrl::Pmtiles(path_or_url.into())
            .validate()
            .map_err(DataError::Other)?;
        Ok(Self {
            path_or_url: path_or_url.into(),
        })
    }

    fn reader(&self) -> Result<std::sync::Arc<crate::pmtiles::PmtilesReader>, DataError> {
        let path_or_url = self.path_or_url.as_str();
        type Cached = (String, std::sync::Arc<crate::pmtiles::PmtilesReader>);
        static READERS: std::sync::LazyLock<Mutex<std::collections::VecDeque<Cached>>> =
            std::sync::LazyLock::new(Mutex::default);
        let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = readers.iter().position(|(path, _)| path == path_or_url) {
            let (path, reader) = readers.remove(index).expect("known cache position");
            readers.push_front((path, reader.clone()));
            return Ok(reader);
        }
        drop(readers);
        let reader = std::sync::Arc::new(crate::pmtiles::PmtilesReader::open(path_or_url)?);
        if reader.info().tile_type != crate::pmtiles::TileType::Mvt {
            return Err(DataError::Other(
                "this PMTiles archive contains raster tiles".into(),
            ));
        }
        let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
        readers.retain(|(path, _)| path != path_or_url);
        readers.push_front((path_or_url.into(), reader.clone()));
        readers.truncate(16);
        Ok(reader)
    }
}

impl TileFetcher for PmtilesFetcher {
    fn fetch(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, DataError> {
        Ok(self.try_fetch(z, x, y)?)
    }

    /// An archive that cannot be opened or read is invalid: a missing or
    /// unreadable local file, a raster or malformed archive, a remote 404 or
    /// 403 stays so however often it is asked. Only a remote archive's 408,
    /// 429, 5xx, timeout or lost connection is retryable. A remote
    /// archive's URL is [redacted](redacted_message) wherever GDAL's
    /// message names it.
    fn try_fetch(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, TileFetchError> {
        TileCoord::new(z, x, y).map_err(|e| TileFetchError::Invalid(e.to_string()))?;
        let remote = self.path_or_url.contains("://");
        self.reader()
            .and_then(|reader| reader.tile(z, x, y))
            .map_err(|e| {
                let message = redacted_message(&e.to_string(), &self.path_or_url);
                if remote && transient_network_error(&message) {
                    TileFetchError::Retryable(message)
                } else {
                    TileFetchError::Invalid(message)
                }
            })
    }
}

pub struct XyzFetcher {
    template: String,
    /// Set when the document closes or its database is replaced: a request
    /// in flight stops mid-body and nothing is inserted.
    cancel: Arc<AtomicBool>,
}

impl XyzFetcher {
    pub fn new(template: &str) -> Result<Self, DataError> {
        Self::with_cancel(template, Arc::new(AtomicBool::new(false)))
    }

    /// A fetcher whose requests stop once `cancel` is set (#272).
    pub fn with_cancel(template: &str, cancel: Arc<AtomicBool>) -> Result<Self, DataError> {
        // The native runtime's resource paths are fixed before decoding
        // (GDAL prepares tile geometry), as before #272.
        crate::raster::configure_gdal();
        TileUrl::Xyz(template.into())
            .validate()
            .map_err(DataError::Other)?;
        Ok(Self {
            template: template.into(),
            cancel,
        })
    }

    pub fn url(&self, tile: TileCoord) -> String {
        self.template
            .replace("{z}", &tile.z.to_string())
            .replace("{x}", &tile.x.to_string())
            .replace("{y}", &tile.y.to_string())
            .replace("{-y}", &((1u32 << tile.z) - 1 - tile.y).to_string())
            .replace("{s}", "a")
    }
}

impl TileFetcher for XyzFetcher {
    fn fetch(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, DataError> {
        Ok(self.try_fetch(z, x, y)?)
    }

    /// Whole tiles use the engine's libcurl client (`crate::http`, #336):
    /// bounded, cancellable, and it reports the status of every response,
    /// so a 404 (no tile) is told from a 503 (try again). Reported URLs
    /// carry no query, which may hold a key. A tile request identifies the
    /// app and allows a CDN's cached copy (`http::fetch_cacheable`), as
    /// public tile hosts' usage policies ask.
    fn try_fetch(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, TileFetchError> {
        use crate::http::{HttpError, HttpRequest};
        let tile = TileCoord::new(z, x, y).map_err(|e| TileFetchError::Invalid(e.to_string()))?;
        let url = self.url(tile);
        let shown = redacted_url(&url);
        let response = crate::http::fetch_cacheable(
            &HttpRequest {
                url: &url,
                range: None,
                if_match: None,
                bearer: None,
                limit: MAX_TILE_BYTES,
                timeout: TILE_TIMEOUT,
            },
            &self.cancel,
        )
        .map_err(|e| match e {
            HttpError::Cancelled => TileFetchError::Cancelled,
            HttpError::InvalidUrl(reason) => TileFetchError::Invalid(format!("{shown}: {reason}")),
            // A body over the limit is the same body next time.
            HttpError::TooLarge { .. } => {
                TileFetchError::Invalid(format!("{shown}: vector tile exceeds 64 MiB"))
            }
            other => TileFetchError::Retryable(format!("{shown}: {other}")),
        })?;
        match response.status {
            404 | 204 => Ok(None),
            200..=299 if response.bytes.is_empty() => Ok(None),
            // Servers gzip tiles whatever Accept-Encoding says.
            200..=299 => inflate_tile(&response.bytes)
                .map(Some)
                .map_err(|e| TileFetchError::Invalid(format!("{shown}: {e}"))),
            408 | 429 | 500..=599 => {
                let reason = format!("{shown}: HTTP {}", response.status);
                // Delta seconds only; an HTTP date is rare on tile hosts and
                // falls back to the loader's own backoff.
                let after = response
                    .header("retry-after")
                    .and_then(|s| s.parse::<u64>().ok())
                    .map(Duration::from_secs);
                Err(match after {
                    Some(after) => TileFetchError::RetryAfter { reason, after },
                    None => TileFetchError::Retryable(reason),
                })
            }
            status => Err(TileFetchError::Invalid(format!("{shown}: HTTP {status}"))),
        }
    }
}

fn inflate_tile(bytes: &[u8]) -> Result<Vec<u8>, DataError> {
    if bytes.len() > MAX_TILE_BYTES {
        return Err(DataError::Other("vector tile exceeds 64 MiB".into()));
    }
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return Ok(bytes.to_vec());
    }
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(MAX_TILE_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| DataError::Other(format!("invalid gzipped vector tile: {e}")))?;
    if out.len() > MAX_TILE_BYTES {
        return Err(DataError::Other(
            "expanded vector tile exceeds 64 MiB".into(),
        ));
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct TileFeature {
    pub source_layer: String,
    /// Stable per source-layer feature index, even if a tile is evicted and read again.
    pub fid: i64,
    /// OGC WKB, with coordinates in EPSG:3857 metres.
    pub geometry: Vec<u8>,
    pub properties: Value,
    /// The MVT feature's own `id`, when the source gives one (#273): the
    /// provider's identity, distinct from the cache's `fid`.
    pub source_id: Option<u64>,
}

/// Fixed FNV-1a with length-delimited layer names, rather than DefaultHasher
/// whose algorithm is not a persistence guarantee.
pub fn feature_id(tile: TileCoord, layer: &str, index: usize) -> i64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in [
        u64::from(tile.z),
        u64::from(tile.x),
        u64::from(tile.y),
        layer.len() as u64,
        index as u64,
    ]
    .into_iter()
    .flat_map(u64::to_le_bytes)
    .chain(layer.bytes())
    {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    (hash & i64::MAX as u64) as i64
}

pub fn decode_mvt(bytes: &[u8], z: u8, x: u32, y: u32) -> Result<Vec<TileFeature>, DataError> {
    let coord = TileCoord::new(z, x, y)?;
    let bytes = inflate_tile(bytes)?;
    let tile = Tile::decode(bytes.as_slice())
        .map_err(|e| DataError::Other(format!("invalid MVT: {e}")))?;
    let bounds = coord.bounds();
    let mut out = Vec::new();
    for layer in tile.layers {
        let extent = layer.extent.unwrap_or(4096);
        if extent == 0 || !matches!(layer.version, 1 | 2) {
            return Err(DataError::Other(format!(
                "MVT layer {} has unsupported version or zero extent",
                layer.name
            )));
        }
        let scale = bounds.width() / f64::from(extent);
        for (index, feature) in layer.features.iter().enumerate() {
            if feature.r#type.unwrap_or(0) == 0 {
                continue;
            }
            validate_geometry(feature, extent)?;
            let properties = feature_properties(&layer, feature)?;
            let mut geometry = Vec::new();
            let mut writer = WkbWriter::new(&mut geometry, WkbDialect::Wkb).pre_process_xy(
                |x: &mut f64, y: &mut f64| {
                    *x = bounds.min_x + *x * scale;
                    *y = bounds.max_y - *y * scale;
                },
            );
            // The MVT reader reports a ring's count without its closing
            // point. Materialize through GeoWriter so WKB receives the
            // actual closed ring length (a direct MVT→WKB stream is invalid).
            feature
                .to_geo()
                .map_err(|e| DataError::Other(format!("invalid MVT geometry: {e}")))?
                .process_geom(&mut writer)
                .map_err(|e| DataError::Other(format!("invalid MVT geometry: {e}")))?;
            if !geometry.is_empty() {
                let geometry = prepare_tile_geometry(&geometry)?;
                out.push(TileFeature {
                    source_layer: layer.name.clone(),
                    fid: feature_id(coord, &layer.name, index),
                    geometry,
                    properties,
                    source_id: feature.id,
                });
            }
        }
    }
    Ok(out)
}

/// Tile edges need intermediate vertices before a nonlinear projection.
/// Keep this once-per-fetch work in the cache, in its original Mercator CRS.
/// Only buffers outside the world's valid Mercator square are discarded.
fn prepare_tile_geometry(wkb: &[u8]) -> Result<Vec<u8>, DataError> {
    use gdal::vector::Geometry;
    const STEP: f64 = 50_000.0;
    const MAX_VERTICES: usize = 2_000_000;
    let mut geometry = Geometry::from_wkb(wkb)?;
    let half = MERCATOR_WIDTH / 2.0 - 1e-7;
    let b = geometry.envelope();
    if b.MinX < -half || b.MaxX > half || b.MinY < -half || b.MaxY > half {
        let world = Geometry::bbox(-half, -half, half, half)?;
        geometry = geometry
            .intersection(&world)
            .or_else(|| {
                geometry
                    .make_valid(&gdal::cpl::CslStringList::new())
                    .ok()?
                    .intersection(&world)
            })
            .ok_or_else(|| {
                DataError::Other("cannot clip MVT geometry to the Web Mercator world".into())
            })?;
    }
    fn estimated_vertices(geometry: &Geometry, remaining: &mut usize) -> bool {
        let mut last: Option<(f64, f64)> = None;
        for i in 0..geometry.point_count() {
            let (x, y, _) = geometry.get_point(i as i32);
            let added = last.map_or(1, |(px, py)| {
                ((x - px).hypot(y - py) / STEP).ceil().max(1.0) as usize
            });
            let Some(left) = remaining.checked_sub(added) else {
                return false;
            };
            *remaining = left;
            last = Some((x, y));
        }
        (0..geometry.geometry_count())
            .all(|i| estimated_vertices(&geometry.get_geometry(i), remaining))
    }
    let mut remaining = MAX_VERTICES;
    if !estimated_vertices(&geometry, &mut remaining) {
        return Err(DataError::Other(
            "densified MVT geometry exceeds two million vertices".into(),
        ));
    }
    // SAFETY: geometry owns a live OGR handle. Segmentize changes only its
    // coordinates and STEP is a positive, finite length in source metres.
    unsafe {
        gdal_sys::OGR_G_Segmentize(geometry.c_geometry(), STEP);
    }
    Ok(geometry.wkb()?)
}

fn feature_properties(layer: &tile::Layer, feature: &tile::Feature) -> Result<Value, DataError> {
    let mut out = Map::new();
    let error = || DataError::Other(format!("invalid property tags in MVT layer {}", layer.name));
    for pair in feature.tags.chunks(2) {
        let [key, value] = pair else {
            return Err(error());
        };
        let key = layer.keys.get(*key as usize).ok_or_else(error)?;
        let value = layer.values.get(*value as usize).ok_or_else(error)?;
        let value = if let Some(v) = &value.string_value {
            Value::String(v.clone())
        } else if let Some(v) = value.float_value {
            serde_json::json!(v)
        } else if let Some(v) = value.double_value {
            serde_json::json!(v)
        } else if let Some(v) = value.int_value {
            v.into()
        } else if let Some(v) = value.uint_value {
            v.into()
        } else if let Some(v) = value.sint_value {
            v.into()
        } else if let Some(v) = value.bool_value {
            v.into()
        } else {
            Value::Null
        };
        out.insert(key.clone(), value);
    }
    Ok(Value::Object(out))
}

/// Geozero's reader indexes command slices directly. Check their layout and
/// coordinate arithmetic before passing untrusted network data to it.
fn validate_geometry(feature: &tile::Feature, extent: u32) -> Result<(), DataError> {
    let error = || DataError::Other("invalid MVT geometry commands".into());
    let kind = feature.r#type.unwrap_or(0);
    if kind == 0 {
        return Ok(());
    }
    if !matches!(kind, 1..=3) || feature.geometry.is_empty() {
        return Err(error());
    }
    let mut remaining = feature.geometry.as_slice();
    let mut cursor = [0i64, 0];
    let mut coordinates = |values: &[u32]| -> Result<(), DataError> {
        for pair in values.chunks_exact(2) {
            for axis in 0..2 {
                let value = pair[axis];
                let delta = i64::from((value >> 1) as i32 ^ -((value & 1) as i32));
                cursor[axis] += delta;
                if cursor[axis].abs() > i64::from(extent).saturating_mul(64).min(1 << 24) {
                    return Err(DataError::Other(
                        "MVT coordinate exceeds supported tile buffer".into(),
                    ));
                }
            }
        }
        Ok(())
    };
    while !remaining.is_empty() {
        let command = remaining[0];
        let count = (command >> 3) as usize;
        if command & 7 != 1 || count == 0 || (kind != 1 && count != 1) {
            return Err(error());
        }
        let length = 1 + count * 2;
        if remaining.len() < length {
            return Err(error());
        }
        coordinates(&remaining[1..length])?;
        remaining = &remaining[length..];
        if kind == 1 {
            if !remaining.is_empty() {
                return Err(error());
            }
            break;
        }
        let Some(&command) = remaining.first() else {
            return Err(error());
        };
        let count = (command >> 3) as usize;
        if command & 7 != 2 || count < if kind == 3 { 2 } else { 1 } {
            return Err(error());
        }
        let length = 1 + count * 2;
        if remaining.len() < length {
            return Err(error());
        }
        coordinates(&remaining[1..length])?;
        remaining = &remaining[length..];
        if kind == 3 {
            if remaining.first() != Some(&15) {
                return Err(error());
            }
            remaining = &remaining[1..];
        }
    }
    Ok(())
}

/// Zoom for a 512-point tile, using metres per paper point at the view centre.
pub fn tile_zoom(metres_per_point: f64, min_zoom: u8, max_zoom: u8) -> u8 {
    let min = min_zoom.min(30);
    let max = max_zoom.clamp(min, 30);
    if !metres_per_point.is_finite() || metres_per_point <= 0.0 {
        return min;
    }
    (MERCATOR_WIDTH / (metres_per_point * 512.0))
        .log2()
        .round()
        .clamp(f64::from(min), f64::from(max)) as u8
}

/// Web Mercator tile coverage. Lower the requested zoom until the read is
/// bounded; clipping to the world prevents polar and wrapped extra tiles.
pub fn tiles_for_window(window: Bbox, zoom: u8, min_zoom: u8) -> Vec<TileCoord> {
    let half = MERCATOR_WIDTH / 2.0;
    let left = window.min_x.max(-half);
    let right = window.max_x.min(half);
    let bottom = window.min_y.max(-half);
    let top = window.max_y.min(half);
    if left >= right || bottom >= top {
        return Vec::new();
    }
    let mut z = zoom.min(30);
    loop {
        let n = 1u32 << z;
        let index = |v: f64| -> u32 { v.floor().clamp(0.0, f64::from(n - 1)) as u32 };
        let x0 = index((left + half) / MERCATOR_WIDTH * f64::from(n));
        let x1 = index(((right + half) / MERCATOR_WIDTH * f64::from(n)).ceil() - 1.0);
        let y0 = index((half - top) / MERCATOR_WIDTH * f64::from(n));
        let y1 = index(((half - bottom) / MERCATOR_WIDTH * f64::from(n)).ceil() - 1.0);
        let count = u64::from(x1 - x0 + 1) * u64::from(y1 - y0 + 1);
        if count <= MAX_TILES_PER_BUILD as u64 {
            return (y0..=y1)
                .flat_map(|y| (x0..=x1).map(move |x| TileCoord { z, x, y }))
                .collect();
        }
        if z == 0 || z <= min_zoom {
            // No partial coverage: a source whose minimum zoom is too
            // detailed for this view is left empty, not arbitrarily cropped.
            return Vec::new();
        }
        z -= 1;
    }
}

/// Every write to a tile cache table's rows holds this, one tile at a time
/// (insert, offline preparation, eviction, pinning), and so does
/// [`Database::copy_to_file`] (#272): a Save, Save As or database export
/// copies whole tiles only, and waits for at most one tile write, never for
/// a network request (fetching runs outside it). It also serializes the
/// inserts of map layers sharing one tile set on parallel render
/// connections.
///
/// Reads never take it, and neither does [`Database::tile_table`]: a copy
/// holds it for a whole database, so a canvas frame, `tile.status.describe`
/// or a layer description must not wait for any document's Save.
///
/// Tile cache tables are not project state: inserting tiles bumps no project
/// revision and adds no Undo step, so a tile fetch never runs inside a
/// `History::transaction`.
static TILE_WRITES: Mutex<()> = Mutex::new(());

pub(crate) fn tile_writes() -> MutexGuard<'static, ()> {
    TILE_WRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Serializes [`Database::tile_table`]'s schema statements, so parallel
/// render connections creating one new tile set do not race in the
/// catalog. Held for those statements only, never by a database copy.
static TILE_SCHEMA: Mutex<()> = Mutex::new(());

/// Named points where a test runs code on the thread that reaches them, for
/// one database ([`Database::id`]) only, so parallel tests do not see each
/// other's hooks: ordering is proven with marks, never with sleeps.
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::sync::Mutex;

    type Hook = Box<dyn FnOnce() + Send>;
    static HOOKS: Mutex<Vec<(u64, &'static str, Hook)>> = Mutex::new(Vec::new());

    /// Run `hook` once, the next time database `db` reaches `point`.
    pub(crate) fn on(db: u64, point: &'static str, hook: Hook) {
        HOOKS.lock().unwrap().push((db, point, hook));
    }

    pub(crate) fn fire(db: u64, point: &str) {
        let fire: Vec<Hook> = {
            let mut hooks = HOOKS.lock().unwrap();
            let (fire, keep) = hooks
                .drain(..)
                .partition(|(d, p, _)| *d == db && *p == point);
            *hooks = keep;
            fire.into_iter().map(|(_, _, hook)| hook).collect()
        };
        for hook in fire {
            hook();
        }
    }
}

/// A tile cache table's contents (#272): `tiles` fetched (`empty_tiles` of
/// them genuinely empty, the 404/204 negative cache), the feature `rows`
/// they hold, and the `pinned_tiles` routine eviction never removes.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
pub struct TileCacheTotals {
    pub tiles: u64,
    pub empty_tiles: u64,
    pub rows: i64,
    pub pinned_tiles: u64,
}

/// One cached tile, as [`Database::cached_tiles`] reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachedTile {
    /// The 404/204 negative cache: the source has no such tile.
    pub empty: bool,
    /// Its geometry has the current preparation; an older one is upgraded
    /// offline by [`Database::fetch_tile`] before it is drawn.
    pub prepared: bool,
}

/// Which parts of a tile cache table's schema exist
/// ([`Database::tile_table`] makes them all).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TileSchemaState {
    pub(crate) table: bool,
    pub(crate) index: bool,
    pub(crate) fetched: bool,
    /// `_fetched.geometry_version`, from before #272.
    pub(crate) geometry_version: bool,
    /// `_fetched.pinned`, since #272.
    pub(crate) pinned: bool,
    /// The feature table's `source_id` (the MVT feature id), since #273.
    pub(crate) source_id: bool,
    /// `_fetched.source_ids`: the tile was stored with its source ids
    /// (#273); a tile from before has none recorded.
    pub(crate) source_ids: bool,
}

impl TileSchemaState {
    fn current(self) -> bool {
        self.table
            && self.index
            && self.fetched
            && self.geometry_version
            && self.pinned
            && self.source_id
            && self.source_ids
    }
}

/// `(z, x, y) IN (VALUES …)` for `tiles`; integers only, so nothing to quote.
pub(crate) fn coord_list(tiles: &[TileCoord]) -> String {
    tiles
        .iter()
        .map(|t| format!("({},{},{})", t.z, t.x, t.y))
        .collect::<Vec<_>>()
        .join(",")
}

impl Database {
    /// Create cache table `name` and its `_fetched` table, or bring an
    /// older package's up to date (`geometry_version`, `pinned`). It takes
    /// no [`TILE_WRITES`], so it never waits for a Save, and a schema that
    /// is current already runs no DDL: only a catalog read.
    pub fn tile_table(&self, name: &str) -> Result<(), DataError> {
        check_table_name(name)?;
        if self.tile_schema_state(name)?.current() {
            return Ok(());
        }
        let _schema = TILE_SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
        let t = quote_ident(name);
        let fetched = quote_ident(&format!("{name}_fetched"));
        let index = quote_ident(&format!("{name}_geom_idx"));
        self.run(|conn| conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {t} (z INTEGER, x INTEGER, y INTEGER, source_layer VARCHAR, fid BIGINT, geom GEOMETRY('EPSG:3857'), properties JSON);\n\
             CREATE INDEX IF NOT EXISTS {index} ON {t} USING RTREE (geom);\n\
             CREATE TABLE IF NOT EXISTS {fetched} (z INTEGER, x INTEGER, y INTEGER, fetched_at TIMESTAMP, status SMALLINT, PRIMARY KEY (z, x, y));\n\
             ALTER TABLE {fetched} ADD COLUMN IF NOT EXISTS geometry_version UTINYINT DEFAULT 0;\n\
             ALTER TABLE {fetched} ADD COLUMN IF NOT EXISTS pinned BOOLEAN DEFAULT false;\n\
             ALTER TABLE {t} ADD COLUMN IF NOT EXISTS source_id UBIGINT;\n\
             ALTER TABLE {fetched} ADD COLUMN IF NOT EXISTS source_ids BOOLEAN DEFAULT false;"
        )))
    }

    /// What of cache table `name`'s schema exists, read from the catalog
    /// only: it changes nothing, so an Inspect path may call it. The
    /// columns are read with the target-only `pragma_table_info`, not
    /// `duckdb_columns()`, which binds every view while it enumerates them.
    pub(crate) fn tile_schema_state(&self, name: &str) -> Result<TileSchemaState, DataError> {
        let fetched = format!("{name}_fetched");
        let index = format!("{name}_geom_idx");
        self.run(|conn| {
            let (table, has_fetched, has_index): (bool, bool, bool) = conn.query_row(
                "SELECT \
                 (SELECT count(*) > 0 FROM duckdb_tables() WHERE database_name = current_database() \
                  AND schema_name = 'main' AND table_name = ?1), \
                 (SELECT count(*) > 0 FROM duckdb_tables() WHERE database_name = current_database() \
                  AND schema_name = 'main' AND table_name = ?2), \
                 (SELECT count(*) > 0 FROM duckdb_indexes() WHERE database_name = current_database() \
                  AND schema_name = 'main' AND index_name = ?3)",
                duckdb::params![name, fetched, index],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            let (geometry_version, pinned, source_ids) = if has_fetched {
                conn.query_row(
                    "SELECT count(*) FILTER (WHERE name = 'geometry_version') > 0, \
                     count(*) FILTER (WHERE name = 'pinned') > 0, \
                     count(*) FILTER (WHERE name = 'source_ids') > 0 FROM pragma_table_info(?)",
                    [&fetched],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?
            } else {
                (false, false, false)
            };
            let source_id = table
                && conn.query_row(
                    "SELECT count(*) FILTER (WHERE name = 'source_id') > 0 \
                     FROM pragma_table_info(?)",
                    [name],
                    |row| row.get(0),
                )?;
            Ok(TileSchemaState {
                table,
                index: has_index,
                fetched: has_fetched,
                geometry_version,
                pinned,
                source_id,
                source_ids,
            })
        })
    }

    /// Fetch only missing tiles, including persistent negative-cache entries,
    /// on the calling thread: what exports, `render_png` and the CLI use, so
    /// their output is complete. Failed requests leave no row (#272): they
    /// stay retryable and never become empty tiles. The first failure ends
    /// the call, as a [`DataError`], after the tiles before it are stored.
    pub fn ensure_tiles(
        &self,
        name: &str,
        tiles: &[TileCoord],
        fetcher: &dyn TileFetcher,
    ) -> Result<usize, DataError> {
        self.tile_table(name)?;
        // Eviction after each insert leaves this call's own tiles, so the
        // view it prepares is still whole when it is drawn.
        let keep = || tiles.to_vec();
        let budget = TileBudget {
            max_rows: MAX_TILE_ROWS,
            keep: &keep,
        };
        let mut count = 0;
        for &tile in tiles {
            match self
                .fetch_tile_within(name, tile, fetcher, &budget)?
                .fetched
            {
                TileFetched::Cached { .. } => {}
                TileFetched::Inserted(_) | TileFetched::Empty => count += 1,
            }
        }
        tracing::debug!(
            table = name,
            fetched = count,
            requested = tiles.len(),
            "vector tile cache"
        );
        Ok(count)
    }

    /// Make one tile present in cache table `name` (created already, by
    /// [`tile_table`](Self::tile_table)): nothing when it is cached, else
    /// fetch it, decode it and insert it in one transaction. The request
    /// runs without [`TILE_WRITES`]; only the insert holds it, and a tile
    /// another connection stored meanwhile is kept, not inserted twice.
    /// A 200 with features or a 404/204 writes a `_fetched` row; an error
    /// writes nothing. After an insert the table is evicted down to
    /// [`MAX_TILE_ROWS`], the stored tile excepted.
    pub fn fetch_tile(
        &self,
        name: &str,
        tile: TileCoord,
        fetcher: &dyn TileFetcher,
    ) -> Result<TileFetched, TileFetchError> {
        let keep = Vec::new;
        let budget = TileBudget {
            max_rows: MAX_TILE_ROWS,
            keep: &keep,
        };
        Ok(self
            .fetch_tile_within(name, tile, fetcher, &budget)?
            .fetched)
    }

    /// [`fetch_tile`](Self::fetch_tile) within `budget`: after an insert,
    /// the oldest unpinned tiles other than the stored one and
    /// `budget.keep`'s are evicted until the table holds at most
    /// `budget.max_rows` features, and the result names them, so a caller
    /// that counted them cached can stop doing so.
    pub fn fetch_tile_within(
        &self,
        name: &str,
        tile: TileCoord,
        fetcher: &dyn TileFetcher,
        budget: &TileBudget<'_>,
    ) -> Result<TileStored, TileFetchError> {
        let retryable = |e: DataError| TileFetchError::Retryable(e.to_string());
        let stored = |fetched| TileStored {
            fetched,
            evicted: Vec::new(),
        };
        if let Some((version, empty)) = self.cached_tile(name, tile).map_err(retryable)? {
            if version < TILE_GEOMETRY_VERSION {
                let _writes = tile_writes();
                // Its geometry (over the vertex budget, or a clip that fails)
                // is the same next time: no retry changes it.
                self.prepare_cached_tile(name, tile).map_err(|e| {
                    TileFetchError::Invalid(format!("tile {}/{}/{}: {e}", tile.z, tile.x, tile.y))
                })?;
            }
            return Ok(stored(TileFetched::Cached { empty }));
        }
        let bytes = fetcher.try_fetch(tile.z, tile.x, tile.y)?;
        let features = match bytes.as_deref() {
            Some(bytes) => decode_mvt(bytes, tile.z, tile.x, tile.y).map_err(|e| {
                TileFetchError::Invalid(format!("tile {}/{}/{}: {e}", tile.z, tile.x, tile.y))
            })?,
            None => Vec::new(),
        };
        // Asked before the write lock, which the caller's own locks never
        // nest inside.
        let mut keep = (budget.keep)();
        keep.push(tile);
        let _writes = tile_writes();
        if let Some((_, empty)) = self.cached_tile(name, tile).map_err(retryable)? {
            return Ok(stored(TileFetched::Cached { empty }));
        }
        #[cfg(test)]
        test_hooks::fire(self.id(), "tile_insert:locked");
        let status = if bytes.is_some() { 200 } else { 404 };
        self.insert_tile_locked(name, tile, &features, status)
            .map_err(retryable)?;
        #[cfg(test)]
        test_hooks::fire(self.id(), "tile_insert:committed");
        let evicted = self
            .evict_tiles_locked(name, budget.max_rows, &keep)
            .map_err(retryable)?;
        Ok(TileStored {
            fetched: match bytes {
                Some(_) => TileFetched::Inserted(features.len()),
                None => TileFetched::Empty,
            },
            evicted,
        })
    }

    /// The geometry version of a cached tile and whether it is empty.
    fn cached_tile(&self, name: &str, tile: TileCoord) -> Result<Option<(u8, bool)>, DataError> {
        let fetched = quote_ident(&format!("{name}_fetched"));
        self.run(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT coalesce(geometry_version, 0), status FROM {fetched} WHERE z=? AND x=? AND y=?"
            ))?;
            let mut rows = statement.query(duckdb::params![tile.z, tile.x, tile.y])?;
            match rows.next()? {
                Some(row) => Ok(Some((row.get(0)?, row.get::<_, i16>(1)? == 404))),
                None => Ok(None),
            }
        })
    }

    #[cfg(test)]
    pub(crate) fn insert_tile(
        &self,
        name: &str,
        tile: TileCoord,
        features: &[TileFeature],
        status: i16,
    ) -> Result<(), DataError> {
        let _writes = tile_writes();
        self.insert_tile_locked(name, tile, features, status)
    }

    /// One tile's features and its `_fetched` row, in one transaction, so
    /// a reader on another connection sees all of the tile or none of it.
    /// The caller holds [`TILE_WRITES`].
    fn insert_tile_locked(
        &self,
        name: &str,
        tile: TileCoord,
        features: &[TileFeature],
        status: i16,
    ) -> Result<(), DataError> {
        if features.len() > MAX_TILE_ROWS {
            return Err(DataError::Other(
                "vector tile exceeds two million features".into(),
            ));
        }
        let t = quote_ident(name);
        let fetched = quote_ident(&format!("{name}_fetched"));
        let result = self.run(|conn| {
            conn.execute_batch("BEGIN; CREATE TEMP TABLE __carto_tile_insert (z INTEGER, x INTEGER, y INTEGER, source_layer VARCHAR, fid BIGINT, wkb BLOB, properties VARCHAR, source_id UBIGINT);")?;
            {
                let mut appender = conn.appender("__carto_tile_insert")?;
                for feature in features {
                    appender.append_row(duckdb::params![tile.z, tile.x, tile.y, feature.source_layer, feature.fid, feature.geometry, feature.properties.to_string(), feature.source_id])?;
                }
                appender.flush()?;
            }
            conn.execute_batch(&format!("INSERT INTO {t} (z,x,y,source_layer,fid,geom,properties,source_id) SELECT z,x,y,source_layer,fid,ST_GeomFromWKB(wkb),properties::JSON,source_id FROM __carto_tile_insert; DROP TABLE __carto_tile_insert;"))?;
            // `fetched_at` is local wall time, which can go back (a DST fall-back,
            // a package reopened further west, a clock set back). A tile stored
            // now is later than every tile of the table, so a tile fetched
            // again is never mistaken for one of an earlier snapshot (#273).
            conn.execute(&format!("INSERT INTO {fetched} (z, x, y, fetched_at, status, geometry_version, source_ids) VALUES (?, ?, ?, (SELECT greatest(CAST(current_timestamp AS TIMESTAMP), coalesce(max(fetched_at) + INTERVAL 1 MICROSECOND, CAST(current_timestamp AS TIMESTAMP))) FROM {fetched}), ?, {TILE_GEOMETRY_VERSION}, true)"), duckdb::params![tile.z, tile.x, tile.y, status])?;
            conn.execute_batch("COMMIT;")
        });
        if result.is_err() {
            let _ = self.conn().execute_batch("ROLLBACK;");
            self.recover();
        }
        result
    }

    /// Upgrade previously visited tiles offline, preserving feature IDs,
    /// attributes and the negative cache while making their edges projectable.
    /// The caller holds [`TILE_WRITES`].
    fn prepare_cached_tile(&self, name: &str, tile: TileCoord) -> Result<(), DataError> {
        let t = quote_ident(name);
        let fetched = quote_ident(&format!("{name}_fetched"));
        let rows: Vec<(i64, Vec<u8>)> = self.run(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT fid, ST_AsWKB(geom) FROM {t} WHERE z=? AND x=? AND y=?"
            ))?;
            statement
                .query_map(duckdb::params![tile.z, tile.x, tile.y], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect()
        })?;
        let prepared = rows
            .into_iter()
            .map(|(fid, wkb)| Ok((fid, prepare_tile_geometry(&wkb)?)))
            .collect::<Result<Vec<_>, DataError>>()?;
        let result = self.run(|conn| {
            conn.execute_batch("BEGIN; CREATE TEMP TABLE __carto_tile_prepared (fid BIGINT, wkb BLOB);")?;
            {
                let mut appender = conn.appender("__carto_tile_prepared")?;
                for (fid,wkb) in &prepared { appender.append_row(duckdb::params![fid,wkb])?; }
                appender.flush()?;
            }
            conn.execute_batch(&format!("UPDATE {t} SET geom=ST_GeomFromWKB(p.wkb) FROM __carto_tile_prepared p WHERE {t}.fid=p.fid; DROP TABLE __carto_tile_prepared;"))?;
            conn.execute(&format!("UPDATE {fetched} SET geometry_version={TILE_GEOMETRY_VERSION} WHERE z=? AND x=? AND y=?"),duckdb::params![tile.z,tile.x,tile.y])?;
            conn.execute_batch("COMMIT;")
        });
        if result.is_err() {
            let _ = self.conn().execute_batch("ROLLBACK;");
            self.recover();
        }
        result
    }

    /// Of `tiles`, how many are cached (`.0`, empty ones included) and how
    /// many of those are genuinely empty (`.1`, the 404/204 negative cache).
    /// A tile that failed is in neither: it was never stored.
    pub fn tile_cache_counts(
        &self,
        name: &str,
        tiles: &[TileCoord],
    ) -> Result<(u32, u32), DataError> {
        let cached = self.cached_tiles(name, tiles)?;
        let empty = cached.values().filter(|t| t.empty).count();
        Ok((cached.len() as u32, empty as u32))
    }

    /// Which of `tiles` are cached, each with whether it is genuinely empty
    /// and whether its geometry is prepared (`TILE_GEOMETRY_VERSION`); one
    /// read, so the answer is one consistent snapshot.
    pub fn cached_tiles(
        &self,
        name: &str,
        tiles: &[TileCoord],
    ) -> Result<std::collections::HashMap<TileCoord, CachedTile>, DataError> {
        check_table_name(name)?;
        if tiles.is_empty() {
            return Ok(Default::default());
        }
        let fetched = quote_ident(&format!("{name}_fetched"));
        let list = coord_list(tiles);
        self.run(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT z, x, y, status, coalesce(geometry_version, 0) FROM {fetched} \
                 WHERE (z, x, y) IN (VALUES {list})"
            ))?;
            statement
                .query_map([], |row| {
                    let status: i16 = row.get(3)?;
                    let version: u8 = row.get(4)?;
                    Ok((
                        TileCoord {
                            z: row.get(0)?,
                            x: row.get(1)?,
                            y: row.get(2)?,
                        },
                        CachedTile {
                            empty: status == 404,
                            prepared: version >= TILE_GEOMETRY_VERSION,
                        },
                    ))
                })?
                .collect()
        })
    }

    /// The whole cache table's [`TileCacheTotals`]. Reads only: it changes
    /// no schema and takes no lock, so `tile.status.describe` never waits
    /// for a Save. A cache table not made yet is empty; a `_fetched` table
    /// from before `pinned` (#272) has no pinned tile.
    pub fn tile_cache_totals(&self, name: &str) -> Result<TileCacheTotals, DataError> {
        check_table_name(name)?;
        let schema = self.tile_schema_state(name)?;
        if !schema.fetched {
            return Ok(TileCacheTotals::default());
        }
        let fetched = quote_ident(&format!("{name}_fetched"));
        let rows = if schema.table {
            format!("(SELECT count(*) FROM {})::BIGINT", quote_ident(name))
        } else {
            "0::BIGINT".to_string()
        };
        let pinned = if schema.pinned {
            "(count(*) FILTER (WHERE coalesce(pinned, false)))::UBIGINT"
        } else {
            "0::UBIGINT"
        };
        self.run(|conn| {
            conn.query_row(
                &format!(
                    "SELECT count(*)::UBIGINT, (count(*) FILTER (WHERE status = 404))::UBIGINT, \
                     {rows}, {pinned} FROM {fetched}"
                ),
                [],
                |row| {
                    Ok(TileCacheTotals {
                        tiles: row.get(0)?,
                        empty_tiles: row.get(1)?,
                        rows: row.get(2)?,
                        pinned_tiles: row.get(3)?,
                    })
                },
            )
        })
    }

    /// Mark cached `tiles` pinned (or not): routine eviction never removes a
    /// pinned tile. The hook for prepared offline coverage (#273, Prepare
    /// Offline); a visited tile is never pinned by visiting it. Returns how
    /// many cached tiles changed; a tile not cached is left out.
    pub fn pin_tiles(
        &self,
        name: &str,
        tiles: &[TileCoord],
        pinned: bool,
    ) -> Result<usize, DataError> {
        self.tile_table(name)?;
        if tiles.is_empty() {
            return Ok(0);
        }
        let fetched = quote_ident(&format!("{name}_fetched"));
        let list = coord_list(tiles);
        let _writes = tile_writes();
        self.run(|conn| {
            conn.execute(
                &format!(
                    "UPDATE {fetched} SET pinned = ? \
                     WHERE (z, x, y) IN (VALUES {list}) AND coalesce(pinned, false) <> ?"
                ),
                duckdb::params![pinned, pinned],
            )
        })
    }

    /// Describe one source layer, excluding unrelated layers in the shared cache.
    pub fn tile_schema(
        &self,
        name: &str,
        source_layer: &str,
    ) -> Result<(i64, Option<String>, Vec<String>), DataError> {
        check_table_name(name)?;
        let t = quote_ident(name);
        self.run(|conn| {
            let (rows,kind) = conn.query_row(&format!("SELECT count(*), first(CAST(ST_GeometryType(geom) AS VARCHAR)) FROM {t} WHERE source_layer=?"), [source_layer], |row|Ok((row.get(0)?,row.get(1)?)))?;
            let mut statement = conn.prepare(&format!("SELECT DISTINCT unnest(json_keys(properties)) AS key FROM {t} WHERE source_layer=? ORDER BY key LIMIT 100"))?;
            let keys = statement.query_map([source_layer],|row|row.get::<_,String>(0))?.collect::<duckdb::Result<Vec<_>>>()?;
            Ok((rows,kind,keys))
        })
    }

    #[cfg(test)]
    fn evict_tiles(&self, name: &str, max_rows: usize) -> Result<(), DataError> {
        let _writes = tile_writes();
        self.evict_tiles_locked(name, max_rows, &[]).map(drop)
    }

    /// Remove the oldest unpinned tiles not in `keep` until the table holds
    /// at most `max_rows` features, and say which went. Pinned tiles and
    /// `keep` (the views being drawn) are never removed, even when they
    /// alone hold more: evicting a tile a view still shows would only have
    /// it fetched again, and again. The caller holds [`TILE_WRITES`].
    fn evict_tiles_locked(
        &self,
        name: &str,
        max_rows: usize,
        keep: &[TileCoord],
    ) -> Result<Vec<TileCoord>, DataError> {
        let t = quote_ident(name);
        let fetched = quote_ident(&format!("{name}_fetched"));
        let kept = if keep.is_empty() {
            String::new()
        } else {
            format!(" AND (z, x, y) NOT IN (VALUES {})", coord_list(keep))
        };
        let mut evicted = Vec::new();
        let result = self.run(|conn| {
            let mut count: i64 =
                conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |row| row.get(0))?;
            while count > max_rows as i64 {
                let coord: Option<(u8, u32, u32)> = conn
                    .query_row(
                        &format!(
                            "SELECT z,x,y FROM {fetched} WHERE NOT coalesce(pinned, false){kept} \
                             ORDER BY fetched_at, z, x, y LIMIT 1"
                        ),
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .map(Some)
                    .or_else(|e| match e {
                        duckdb::Error::QueryReturnedNoRows => Ok(None),
                        e => Err(e),
                    })?;
                let Some(coord) = coord else { break };
                conn.execute_batch("BEGIN;")?;
                let removed = conn.execute(
                    &format!("DELETE FROM {t} WHERE z=? AND x=? AND y=?"),
                    duckdb::params![coord.0, coord.1, coord.2],
                )?;
                conn.execute(
                    &format!("DELETE FROM {fetched} WHERE z=? AND x=? AND y=?"),
                    duckdb::params![coord.0, coord.1, coord.2],
                )?;
                conn.execute_batch("COMMIT;")?;
                evicted.push(TileCoord {
                    z: coord.0,
                    x: coord.1,
                    y: coord.2,
                });
                count -= removed as i64;
            }
            Ok(())
        });
        if result.is_err() {
            let _ = self.conn().execute_batch("ROLLBACK;");
            self.recover();
        }
        result.map(|()| evicted)
    }
}

pub(crate) fn check_table_name(name: &str) -> Result<(), DataError> {
    if !name
        .strip_prefix("__carto_tiles_")
        .is_some_and(|hash| hash.len() == 8 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(DataError::Other(
            "invalid vector tile cache table name".into(),
        ));
    }
    Ok(())
}

/// Deterministic vector tiles built with geozero's writer, shared by the
/// engine's data, scene and session tests rather than fetched fixtures.
#[doc(hidden)]
pub mod test_tiles {
    use super::*;
    use geozero::{ToMvt, wkt::Wkt};

    pub fn mvt() -> Vec<u8> {
        let mut water = Wkt("POLYGON ((0 0,4096 0,4096 4096,0 4096,0 0),(1024 1024,1024 3072,3072 3072,3072 1024,1024 1024))")
            .to_mvt_unscaled().expect("fixture polygon");
        water.tags = vec![0, 0, 1, 1, 2, 2, 3, 3];
        let mut road = Wkt("LINESTRING (-128 2048,4224 2048)")
            .to_mvt_unscaled()
            .expect("fixture line");
        road.tags = vec![0, 0];
        Tile {
            layers: vec![
                tile::Layer {
                    version: 2,
                    name: "water".into(),
                    extent: Some(4096),
                    features: vec![water],
                    keys: vec![
                        "class".into(),
                        "name".into(),
                        "population".into(),
                        "visible".into(),
                    ],
                    values: vec![
                        tile::Value {
                            string_value: Some("ocean".into()),
                            ..Default::default()
                        },
                        tile::Value {
                            string_value: Some("Water".into()),
                            ..Default::default()
                        },
                        tile::Value {
                            int_value: Some(42),
                            ..Default::default()
                        },
                        tile::Value {
                            bool_value: Some(true),
                            ..Default::default()
                        },
                    ],
                },
                tile::Layer {
                    version: 2,
                    name: "roads".into(),
                    extent: Some(4096),
                    features: vec![road],
                    keys: vec!["class".into()],
                    values: vec![tile::Value {
                        string_value: Some("primary".into()),
                        ..Default::default()
                    }],
                },
            ],
        }
        .encode_to_vec()
    }

    /// One fixture feature of [`mvt_with`]: its MVT id, WKT and properties.
    pub type FixtureFeature<'a> = (Option<u64>, &'a str, Value);

    /// A tile of `layers`, each a name and its features: an optional MVT
    /// feature id, a WKT geometry in tile coordinates (extent 4096) and a
    /// JSON object of properties (strings, integers, floats, booleans), for
    /// fixtures with source ids, several source layers and sparse or mixed
    /// property types (#273).
    pub fn mvt_with(layers: &[(&str, &[FixtureFeature<'_>])]) -> Vec<u8> {
        Tile {
            layers: layers
                .iter()
                .map(|(name, features)| {
                    let mut keys: Vec<String> = Vec::new();
                    let mut values: Vec<tile::Value> = Vec::new();
                    let features = features
                        .iter()
                        .map(|(id, wkt, properties)| {
                            let mut feature = Wkt(*wkt).to_mvt_unscaled().expect("fixture WKT");
                            feature.id = *id;
                            feature.tags.clear();
                            for (key, value) in properties.as_object().expect("an object") {
                                let k = keys.iter().position(|k| k == key).unwrap_or_else(|| {
                                    keys.push(key.clone());
                                    keys.len() - 1
                                });
                                values.push(mvt_value(value));
                                feature.tags.extend([k as u32, (values.len() - 1) as u32]);
                            }
                            feature
                        })
                        .collect();
                    tile::Layer {
                        version: 2,
                        name: (*name).into(),
                        extent: Some(4096),
                        features,
                        keys,
                        values,
                    }
                })
                .collect(),
        }
        .encode_to_vec()
    }

    fn mvt_value(value: &Value) -> tile::Value {
        let mut out = tile::Value::default();
        match value {
            Value::String(s) => out.string_value = Some(s.clone()),
            Value::Bool(b) => out.bool_value = Some(*b),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    out.int_value = Some(i);
                } else if let Some(u) = n.as_u64() {
                    out.uint_value = Some(u);
                } else {
                    out.double_value = n.as_f64();
                }
            }
            other => panic!("an MVT value is a string, number or boolean: {other}"),
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_testkit::tiles::TileServer;
    use std::io::Write;

    fn db() -> Option<Database> {
        match Database::open_in_memory() {
            Ok(db) => Some(db),
            Err(e) => {
                eprintln!("skipped tile cache test: {e}");
                None
            }
        }
    }

    /// Opt-in: the template changes when OpenFreeMap publishes a snapshot.
    #[test]
    #[ignore = "uses the public OpenFreeMap service; set CARTO_MVT_URL to override its current template"]
    fn openfreemap_water_network_smoke() {
        let template = std::env::var("CARTO_MVT_URL").unwrap_or_else(|_| {
            "https://tiles.openfreemap.org/planet/20261004_113936_pt/{z}/{x}/{y}.pbf".into()
        });
        let bytes = XyzFetcher::new(&template)
            .unwrap()
            .fetch(0, 0, 0)
            .unwrap()
            .unwrap();
        let features = decode_mvt(&bytes, 0, 0, 0).unwrap();
        assert!(
            features
                .iter()
                .any(|feature| feature.source_layer == "water" && !feature.geometry.is_empty())
        );
    }

    #[test]
    fn tile_ids_are_stable_and_distinct() {
        let tile = TileCoord::new(10, 301, 387).unwrap();
        assert_eq!(feature_id(tile, "water", 0), 1727840850585891227);
        assert_ne!(feature_id(tile, "water", 0), feature_id(tile, "roads", 0));
        assert_ne!(feature_id(tile, "water", 0), feature_id(tile, "water", 1));
        assert_ne!(
            feature_id(tile, "water", 0),
            feature_id(TileCoord { x: 302, ..tile }, "water", 0)
        );
    }

    #[test]
    fn tile_zoom_coverage_and_url_substitution_are_bounded() {
        for z in [0, 1, 10, 22] {
            assert_eq!(
                tile_zoom(MERCATOR_WIDTH / (512.0 * 2f64.powi(z)), 0, 22),
                z as u8
            );
        }
        assert_eq!(tile_zoom(1e20, 3, 14), 3);
        assert_eq!(tile_zoom(0.001, 3, 14), 14);
        let world = TileCoord::new(0, 0, 0).unwrap().bounds();
        assert_eq!(
            tiles_for_window(world, 0, 0),
            vec![TileCoord { z: 0, x: 0, y: 0 }]
        );
        let tiles = tiles_for_window(world, 12, 0);
        assert_eq!(tiles.len(), 64);
        assert!(tiles.iter().all(|t| t.z == 3));
        let tile = TileCoord::new(10, 301, 387).unwrap();
        assert_eq!(tiles_for_window(tile.bounds(), 10, 0), vec![tile]);
        let xyz = XyzFetcher::new("https://{s}.example.test/{z}/{x}/{-y}.pbf").unwrap();
        assert_eq!(xyz.url(tile), "https://a.example.test/10/301/636.pbf");
        assert!(TileCoord::new(31, 0, 0).is_err());
    }

    #[test]
    fn old_tile_cache_geometry_is_upgraded_offline_without_changing_features() {
        let Some(db) = db() else {
            return;
        };
        let name = TileUrl::Xyz("https://example.test/{z}/{x}/{y}.pbf".into()).table_name();
        db.tile_table(&name).unwrap();
        let tile = TileCoord::new(0, 0, 0).unwrap();
        let features = decode_mvt(&test_tiles::mvt(), 0, 0, 0).unwrap();
        db.insert_tile(&name, tile, &features, 200).unwrap();
        let t = quote_ident(&name);
        let f = quote_ident(&format!("{name}_fetched"));
        let h = MERCATOR_WIDTH / 2.0;
        db.execute_batch(&format!("UPDATE {t} SET geom=ST_MakeEnvelope({},{},{},{}) WHERE source_layer='water'; ALTER TABLE {f} DROP COLUMN geometry_version",-h,-h,h,h)).unwrap();
        let identity = db
            .query_json(&format!("SELECT fid,properties FROM {t} ORDER BY fid"))
            .unwrap();
        struct Offline;
        impl TileFetcher for Offline {
            fn fetch(&self, _: u8, _: u32, _: u32) -> Result<Option<Vec<u8>>, DataError> {
                panic!("visited tiles must not be fetched for geometry upgrade")
            }
        }
        assert_eq!(db.ensure_tiles(&name, &[tile], &Offline).unwrap(), 0);
        assert_eq!(
            db.query_json(&format!("SELECT fid,properties FROM {t} ORDER BY fid"))
                .unwrap(),
            identity
        );
        let points: i64 = db
            .conn()
            .query_row(
                &format!("SELECT ST_NPoints(geom) FROM {t} WHERE source_layer='water'"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            points > 1000,
            "long cached world edges need intermediate points: {points}"
        );
        let version: u8 = db
            .conn()
            .query_row(&format!("SELECT geometry_version FROM {f}"), [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(version, 1);
        assert_eq!(db.ensure_tiles(&name, &[tile], &Offline).unwrap(), 0);
    }

    #[test]
    fn mvt_decodes_winding_properties_and_mercator_coordinates() {
        let Some(db) = db() else {
            return;
        };
        for tile in [
            TileCoord::new(0, 0, 0).unwrap(),
            TileCoord::new(10, 301, 387).unwrap(),
        ] {
            let decoded = decode_mvt(&test_tiles::mvt(), tile.z, tile.x, tile.y).unwrap();
            assert_eq!(decoded.len(), 2);
            let water = &decoded[0];
            assert_eq!(
                water.properties,
                serde_json::json!({"class":"ocean","name":"Water","population":42,"visible":true})
            );
            let (valid, holes, area, min_x, max_y): (bool,i32,f64,f64,f64) = db.conn().query_row(
                "SELECT ST_IsValid(g), ST_NumInteriorRings(g), ST_Area(g), ST_XMin(g), ST_YMax(g) FROM (SELECT ST_GeomFromWKB(?) g)",
                duckdb::params![water.geometry], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
            let bounds = tile.bounds();
            assert!(valid);
            assert_eq!(holes, 1);
            assert!((area / (bounds.width() * bounds.height()) - 0.75).abs() < 1e-9);
            assert!((min_x - bounds.min_x).abs() < 1e-6);
            assert!((max_y - bounds.max_y).abs() < 1e-6);
            let min_x: f64 = db
                .conn()
                .query_row(
                    "SELECT ST_XMin(ST_GeomFromWKB(?))",
                    duckdb::params![decoded[1].geometry],
                    |r| r.get(0),
                )
                .unwrap();
            if tile.z == 0 {
                assert!(
                    (min_x - bounds.min_x).abs() < 1e-6,
                    "world overflow is clipped"
                );
            } else {
                assert!(min_x < bounds.min_x, "interior tile buffers are preserved");
            }
        }
        for geometry in [
            vec![],
            vec![9],
            vec![9, 0, 0, 18, 0],
            vec![9, 0, 0, 18, 0, 0, 0, 0],
        ] {
            let malformed = Tile {
                layers: vec![tile::Layer {
                    version: 2,
                    name: "bad".into(),
                    extent: Some(4096),
                    features: vec![tile::Feature {
                        r#type: Some(3),
                        geometry,
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
            }
            .encode_to_vec();
            assert!(decode_mvt(&malformed, 0, 0, 0).is_err());
        }
    }

    #[test]
    fn rejected_geometry_rolls_back_tile_and_keeps_connection_usable() {
        let Some(db) = db() else {
            return;
        };
        let name = "__carto_tiles_deadbeef";
        db.tile_table(name).unwrap();
        let tile = TileCoord::new(0, 0, 0).unwrap();
        let mut features = decode_mvt(&test_tiles::mvt(), 0, 0, 0).unwrap();
        let good = features.clone();
        features[0].geometry = vec![0];
        assert!(db.insert_tile(name, tile, &features, 200).is_err());
        assert_eq!(db.row_count(name).unwrap(), 0);
        assert_eq!(db.row_count(&format!("{name}_fetched")).unwrap(), 0);
        db.insert_tile(name, tile, &good, 200).unwrap();
        assert_eq!(db.row_count(name).unwrap(), 2);
    }

    /// `fetched_at` is local wall time, which can go back (a DST fall-back,
    /// a package reopened further west). A tile stored after one whose
    /// `fetched_at` is in the future of this clock still gets a later one,
    /// so a snapshot's `as_of` never covers a tile fetched after it (#273).
    #[test]
    fn stored_tiles_are_later_than_every_cached_tile_when_the_clock_goes_back() {
        let Some(db) = db() else { return };
        let name = "__carto_tiles_feedc0de";
        db.tile_table(name).unwrap();
        let fetched = quote_ident(&format!("{name}_fetched"));
        let features = decode_mvt(&test_tiles::mvt(), 0, 0, 0).unwrap();
        db.insert_tile(name, TileCoord::new(0, 0, 0).unwrap(), &features, 200)
            .unwrap();
        // As if it was stored an hour ahead of this clock.
        db.execute_batch(&format!(
            "UPDATE {fetched} SET fetched_at = fetched_at + INTERVAL 1 HOUR"
        ))
        .unwrap();
        db.insert_tile(name, TileCoord::new(1, 0, 0).unwrap(), &[], 404)
            .unwrap();
        let times: Vec<i64> = db
            .run(|conn| {
                conn.prepare(&format!(
                    "SELECT epoch_us(fetched_at) FROM {fetched} ORDER BY z"
                ))?
                .query_map([], |row| row.get(0))?
                .collect()
            })
            .unwrap();
        assert_eq!(times.len(), 2);
        assert!(times[1] > times[0], "{times:?}");
    }

    #[test]
    fn vector_import_cannot_replace_reserved_tile_cache_tables() {
        let Some(db) = db() else { return };
        let url = carto_core::TileUrl::Xyz("https://tiles.example/{z}/{x}/{y}.pbf".into());
        let table = url.table_name();
        db.tile_table(&table).unwrap();
        db.insert_tile(
            &table,
            TileCoord::new(0, 0, 0).unwrap(),
            &decode_mvt(&test_tiles::mvt(), 0, 0, 0).unwrap(),
            200,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{table}.geojson"));
        std::fs::write(&path, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"replacement"},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#).unwrap();
        for name in [table.clone(), format!("{table}_fetched")] {
            let query = format!("SELECT * FROM {} ORDER BY rowid", quote_ident(&name));
            let before = db.query_json(&query).unwrap();
            let schema = db.describe(&name).unwrap();
            for spelling in [name.clone(), name.to_ascii_uppercase()] {
                let error = db.import_vector(&path, &spelling).unwrap_err().to_string();
                assert!(error.contains("reserved"), "{error}");
                assert_eq!(db.query_json(&query).unwrap(), before);
                assert_eq!(db.describe(&name).unwrap(), schema);
            }
        }
        assert!(db.tile_table("__tiles_deadbeef").is_err());
    }

    #[test]
    fn xyz_reads_without_content_length_and_accepts_no_content() {
        use std::net::TcpListener;
        use std::time::Duration;
        for (status, body) in [
            ("200 OK", test_tiles::mvt()),
            ("204 No Content", Vec::new()),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!(
                "http://{}/{{z}}/{{x}}/{{y}}.pbf",
                listener.local_addr().unwrap()
            );
            let expected = (!body.is_empty()).then_some(body.clone());
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = stream.read(&mut buf).unwrap();
                    assert_ne!(n, 0);
                    request.extend_from_slice(&buf[..n]);
                }
                assert!(request.starts_with(b"GET "));
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/x-protobuf\r\nConnection: close\r\n\r\n").unwrap();
                stream.write_all(&body).unwrap();
            });
            let fetched = XyzFetcher::new(&url).unwrap().fetch(0, 0, 0).unwrap();
            server.join().unwrap();
            assert_eq!(fetched, expected);
        }
    }

    #[test]
    fn xyz_gzip_missing_tiles_and_persistent_cache() {
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(&test_tiles::mvt()).unwrap();
        let bytes = gzip.finish().unwrap();
        let server = TileServer::start(move |path| {
            if path == "/1/0/0.pbf" {
                Some(("application/x-protobuf", bytes.clone()))
            } else {
                None
            }
        });
        let fetcher = XyzFetcher::new(&server.url("/{z}/{x}/{y}.pbf")).unwrap();
        let path = tempfile::tempdir().unwrap();
        let db_path = path.path().join("tiles.duckdb");
        let db = Database::open(&db_path).unwrap();
        let name = TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf")).table_name();
        let tiles = [
            TileCoord::new(1, 0, 0).unwrap(),
            TileCoord::new(1, 1, 0).unwrap(),
        ];
        assert_eq!(db.ensure_tiles(&name, &tiles, &fetcher).unwrap(), 2);
        assert_eq!(db.row_count(&name).unwrap(), 2);
        let requests = server.requests();
        assert!(!requests.is_empty());
        assert_eq!(db.ensure_tiles(&name, &tiles, &fetcher).unwrap(), 0);
        assert_eq!(server.requests(), requests);
        let ids: Vec<i64> = db
            .conn()
            .prepare(&format!(
                "SELECT fid FROM {} ORDER BY fid",
                quote_ident(&name)
            ))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let fetched: i64 = db
            .conn()
            .query_row(
                &format!(
                    "SELECT count(*) FROM {} WHERE status=404",
                    quote_ident(&format!("{name}_fetched"))
                ),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fetched, 1);
        drop(db);
        struct Offline;
        impl TileFetcher for Offline {
            fn fetch(&self, _: u8, _: u32, _: u32) -> Result<Option<Vec<u8>>, DataError> {
                panic!("offline cache made a request")
            }
        }
        let db = Database::open(&db_path).unwrap();
        assert_eq!(db.ensure_tiles(&name, &tiles, &Offline).unwrap(), 0);
        db.evict_tiles(&name, 1).unwrap();
        assert_eq!(db.row_count(&name).unwrap(), 0);
        db.ensure_tiles(&name, &tiles, &fetcher).unwrap();
        let again: Vec<i64> = db
            .conn()
            .prepare(&format!(
                "SELECT fid FROM {} ORDER BY fid",
                quote_ident(&name)
            ))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(again, ids);
    }

    fn fetched_rows(db: &Database, name: &str) -> Vec<(u8, u32, u32, i16)> {
        let fetched = quote_ident(&format!("{name}_fetched"));
        db.conn()
            .prepare(&format!(
                "SELECT z, x, y, status FROM {fetched} ORDER BY z, x, y"
            ))
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Reported locations lose user information, query and fragment; a
    /// template keeps its placeholders and a local path is unchanged.
    #[test]
    fn redacted_url_drops_userinfo_query_and_fragment() {
        for (given, shown) in [
            (
                "https://user:pa%40ss@tiles.example/{z}/{x}/{y}.pbf?key=k#f",
                "https://tiles.example/{z}/{x}/{y}.pbf",
            ),
            (
                "https://token@{s}.tiles.example:8443/{z}/{x}/{-y}.pbf",
                "https://{s}.tiles.example:8443/{z}/{x}/{-y}.pbf",
            ),
            (
                "https://bucket.s3.example/a.pmtiles?X-Amz-Signature=sig",
                "https://bucket.s3.example/a.pmtiles",
            ),
            ("https://host?key=k", "https://host"),
            ("/Users/me/maps/a.pmtiles", "/Users/me/maps/a.pmtiles"),
        ] {
            assert_eq!(redacted_url(given), shown, "{given}");
        }
        let location = "https://u:pw@bucket.example/a.pmtiles?X-Amz-Signature=sig";
        let gdal = format!(
            "PMTiles: could not open remote archive: HTTP response code on \
             /vsicurl?empty_dir=yes&url={}: 403; redirected to \
             \"https://cdn.example/a.pmtiles?token=t2\"",
            percent_encoded(location)
        );
        let shown = redacted_message(&gdal, location);
        for secret in ["pw", "sig", "t2", "Signature", "%3F"] {
            assert!(!shown.contains(secret), "{secret} in {shown}");
        }
        assert!(
            shown.contains("https://bucket.example/a.pmtiles: 403"),
            "{shown}"
        );
        assert!(
            shown.contains("\"https://cdn.example/a.pmtiles\""),
            "{shown}"
        );
        assert_eq!(
            redacted_message(&format!("HTTP response code on {location}: 404"), location),
            "HTTP response code on https://bucket.example/a.pmtiles: 404"
        );
        assert!(transient_network_error(
            "HTTP response code on https://h/a: 503"
        ));
        assert!(transient_network_error(
            "could not open: HTTP response code: 502"
        ));
        assert!(!transient_network_error(
            "HTTP response code: 403 - Failure writing output to destination, passed 27"
        ));
        assert!(!transient_network_error(
            "HTTP response code on https://h:8443/a: 404"
        ));
        assert!(transient_network_error(
            "HTTP response code on https://h/a: 429"
        ));
        assert!(!transient_network_error(
            "HTTP response code on https://h/a: 404"
        ));
        assert!(!transient_network_error(
            "HTTP response code on https://h/a: 403"
        ));
        assert!(transient_network_error(
            "Operation timed out after 30000 ms"
        ));
        assert!(!transient_network_error(
            "PMTiles: expected a version 3 archive header"
        ));
    }

    /// A template with user information is refused when the layer is added
    /// (`TileUrl::validate`, with the credential policy as the remedy), and
    /// so is a fetcher for one a package saved before that refusal still
    /// holds; the HTTP client refuses such a URL too. Nothing is sent, and
    /// no message carries the password, the user or the query.
    #[test]
    fn a_userinfo_template_fails_without_its_secret() {
        use carto_testkit::catalog::server::FaultServer;
        let server = FaultServer::start();
        let template = server
            .url("/{z}/{x}/{y}.pbf?key=k")
            .replace("http://", "http://user:hunter2@");
        let refused = TileUrl::Xyz(template.clone()).validate().unwrap_err();
        assert!(
            refused.contains("user information") && refused.contains("credentials"),
            "{refused}"
        );
        let Err(error) = XyzFetcher::new(&template) else {
            panic!("a fetcher for a userinfo template")
        };
        let mut reasons = vec![refused, error.to_string()];
        let url = template.replace("{z}/{x}/{y}", "0/0/0");
        let http = crate::http::fetch_cacheable(
            &crate::http::HttpRequest {
                url: &url,
                range: None,
                if_match: None,
                bearer: None,
                limit: MAX_TILE_BYTES,
                timeout: TILE_TIMEOUT,
            },
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(
            matches!(http, crate::http::HttpError::InvalidUrl(_)),
            "{http:?}"
        );
        reasons.push(http.to_string());
        for reason in &reasons {
            assert!(
                !reason.contains("hunter2")
                    && !reason.contains("user:")
                    && !reason.contains("key=k"),
                "{reason}"
            );
        }
        assert!(server.requests().is_empty(), "nothing was sent");
    }

    /// A remote PMTiles archive that answers 403 (an expired presigned
    /// URL) is invalid, not retried, and its reason carries neither the
    /// signature nor the user information; a 503 is retryable, also
    /// redacted. A missing local archive and a raster archive are invalid.
    #[test]
    fn pmtiles_failures_are_classified_and_redacted() {
        use crate::pmtiles::{TileType, test_archives::archive};
        use carto_testkit::catalog::server::{Fault, FaultServer};
        let server = FaultServer::start();
        let route = "/a.pmtiles?X-Amz-Signature=s3cr3t";
        for (round, expected_retryable) in [(1, false), (2, true)] {
            // A new location each round: GDAL keeps what it learnt of one.
            let location = server
                .url(&format!("{route}&round={round}"))
                .replace("http://", "http://u:pw@");
            server.script(
                &format!("{route}&round={round}"),
                vec![Fault::Status {
                    code: if round == 1 { 403 } else { 503 },
                    body: vec![],
                    headers: vec![],
                }],
            );
            let error = PmtilesFetcher::new(&location)
                .unwrap()
                .try_fetch(0, 0, 0)
                .unwrap_err();
            let reason = error.to_string();
            assert_eq!(error.is_retryable(), expected_retryable, "{error:?}");
            let code = if round == 1 { "403" } else { "503" };
            assert!(reason.contains(code), "GDAL's own reason: {reason}");
            for secret in ["s3cr3t", "Signature", "pw@", "round="] {
                assert!(!reason.contains(secret), "{secret} in {reason}");
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.pmtiles");
        let error = PmtilesFetcher::new(&missing.to_string_lossy())
            .unwrap()
            .try_fetch(0, 0, 0)
            .unwrap_err();
        assert!(matches!(error, TileFetchError::Invalid(_)), "{error:?}");
        let raster = dir.path().join("raster.pmtiles");
        std::fs::write(
            &raster,
            archive(
                TileType::Png,
                &[(0, 0, 0, vec![1, 2, 3])],
                serde_json::json!({}),
            ),
        )
        .unwrap();
        let error = PmtilesFetcher::new(&raster.to_string_lossy())
            .unwrap()
            .try_fetch(0, 0, 0)
            .unwrap_err();
        assert!(
            matches!(&error, TileFetchError::Invalid(m) if m.contains("raster")),
            "{error:?}"
        );
    }

    /// An oversized body is invalid: the same body would come back.
    #[test]
    fn an_oversized_tile_is_invalid() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Resource};
        let server = FaultServer::start();
        server.script(
            "/0/0/0.pbf",
            vec![Fault::Ok(Resource::new(
                vec![0; MAX_TILE_BYTES + 1],
                "\"big\"",
                "application/x-protobuf",
            ))],
        );
        let error = XyzFetcher::new(&server.url("/{z}/{x}/{y}.pbf"))
            .unwrap()
            .try_fetch(0, 0, 0)
            .unwrap_err();
        assert!(
            matches!(&error, TileFetchError::Invalid(m) if m.contains("exceeds 64 MiB")),
            "{error:?}"
        );
    }

    fn mvt_resource() -> carto_testkit::catalog::server::Resource {
        carto_testkit::catalog::server::Resource::new(
            test_tiles::mvt(),
            "\"t1\"",
            "application/x-protobuf",
        )
    }

    /// A 500, a 429, a malformed payload and a 403 leave no `_fetched` row
    /// (#272): a failure is never remembered as an empty tile, and the next
    /// request for the tile asks again and stores what it gets. Only a
    /// genuine 404 is the negative cache.
    #[test]
    fn http_500_and_malformed_tiles_are_not_cached_as_empty() {
        use carto_testkit::catalog::server::{Fault, FaultServer};
        let Some(db) = db() else { return };
        let server = FaultServer::start();
        let template = server.url("/{z}/{x}/{y}.pbf?key=secret");
        let name = TileUrl::Xyz(template.clone()).table_name();
        db.tile_table(&name).unwrap();
        let fetcher = XyzFetcher::new(&template).unwrap();
        let tile = TileCoord::new(1, 0, 0).unwrap();
        server.script(
            "/1/0/0.pbf?key=secret",
            vec![
                Fault::Status {
                    code: 500,
                    body: b"oops".to_vec(),
                    headers: vec![],
                },
                Fault::RateLimited { retry_after_s: 3 },
                Fault::Malformed {
                    mime: "application/x-protobuf",
                    body: b"<html>not a tile</html>".to_vec(),
                },
                Fault::Status {
                    code: 403,
                    body: vec![],
                    headers: vec![],
                },
                Fault::Ok(mvt_resource()),
            ],
        );
        let retryable = db.fetch_tile(&name, tile, &fetcher).unwrap_err();
        assert!(
            matches!(&retryable, TileFetchError::Retryable(m) if m.ends_with("/1/0/0.pbf: HTTP 500") && !m.contains("secret")),
            "{retryable:?}"
        );
        let limited = db.fetch_tile(&name, tile, &fetcher).unwrap_err();
        assert!(
            matches!(&limited, TileFetchError::RetryAfter { reason, after }
                if reason.contains("HTTP 429") && *after == Duration::from_secs(3)),
            "{limited:?}"
        );
        assert!(limited.is_retryable());
        let malformed = db.fetch_tile(&name, tile, &fetcher).unwrap_err();
        assert!(
            matches!(&malformed, TileFetchError::Invalid(m) if m.contains("invalid MVT")),
            "{malformed:?}"
        );
        let forbidden = db.fetch_tile(&name, tile, &fetcher).unwrap_err();
        assert!(
            matches!(&forbidden, TileFetchError::Invalid(m) if m.contains("HTTP 403")),
            "{forbidden:?}"
        );
        assert!(fetched_rows(&db, &name).is_empty(), "no negative cache");
        assert_eq!(db.row_count(&name).unwrap(), 0);
        assert_eq!(db.tile_cache_counts(&name, &[tile]).unwrap(), (0, 0));
        assert_eq!(
            db.fetch_tile(&name, tile, &fetcher).unwrap(),
            TileFetched::Inserted(2)
        );
        assert_eq!(fetched_rows(&db, &name), [(1, 0, 0, 200)]);
        let asked = server.requests_for("/1/0/0.pbf?key=secret");
        assert_eq!(asked.len(), 5);
        // Every tile request names the app and lets a CDN answer from its
        // cache, as public tile hosts ask.
        for request in &asked {
            assert_eq!(
                request.headers.get("user-agent").map(String::as_str),
                Some(crate::http::USER_AGENT),
                "{:?}",
                request.headers
            );
            assert!(
                request
                    .headers
                    .get("user-agent")
                    .unwrap()
                    .starts_with("BetterCartography/")
            );
            assert!(
                !request.headers.contains_key("cache-control"),
                "{:?}",
                request.headers
            );
        }
        // A genuine 404 is stored, and is the only empty tile.
        let missing = TileCoord::new(1, 1, 0).unwrap();
        assert_eq!(
            db.fetch_tile(&name, missing, &fetcher).unwrap(),
            TileFetched::Empty
        );
        assert_eq!(
            db.tile_cache_counts(&name, &[tile, missing]).unwrap(),
            (2, 1)
        );
        assert_eq!(
            db.fetch_tile(&name, missing, &fetcher).unwrap(),
            TileFetched::Cached { empty: true }
        );
        assert_eq!(server.requests_for("/1/1/0.pbf?key=secret").len(), 1);
        // ensure_tiles reports the first failure and stores nothing for it.
        server.script(
            "/1/0/1.pbf?key=secret",
            vec![Fault::Status {
                code: 503,
                body: vec![],
                headers: vec![],
            }],
        );
        let error = db
            .ensure_tiles(&name, &[TileCoord::new(1, 0, 1).unwrap()], &fetcher)
            .unwrap_err()
            .to_string();
        assert!(error.contains("HTTP 503"), "{error}");
        assert_eq!(fetched_rows(&db, &name).len(), 2);
    }

    /// Eviction removes the oldest tiles but never a pinned one, even when
    /// the pinned tiles alone are over the budget (#272); unpinning makes a
    /// tile evictable again. Pinning reports only the cached tiles it changed.
    #[test]
    fn pinned_tiles_survive_eviction() {
        let Some(db) = db() else { return };
        let name = "__carto_tiles_0badcafe";
        db.tile_table(name).unwrap();
        let features = decode_mvt(&test_tiles::mvt(), 2, 0, 0).unwrap();
        let tiles: Vec<TileCoord> = (0..4).map(|x| TileCoord::new(2, x, 0).unwrap()).collect();
        for tile in &tiles {
            let features = decode_mvt(&test_tiles::mvt(), tile.z, tile.x, tile.y).unwrap();
            db.insert_tile(name, *tile, &features, 200).unwrap();
        }
        assert_eq!(features.len(), 2);
        let not_cached = TileCoord::new(2, 3, 3).unwrap();
        assert_eq!(
            db.pin_tiles(name, &[tiles[0], tiles[1], not_cached], true)
                .unwrap(),
            2
        );
        assert_eq!(db.pin_tiles(name, &[tiles[0]], true).unwrap(), 0);
        assert_eq!(
            db.tile_cache_totals(name).unwrap(),
            TileCacheTotals {
                tiles: 4,
                empty_tiles: 0,
                rows: 8,
                pinned_tiles: 2,
            }
        );
        db.evict_tiles(name, 1).unwrap();
        assert_eq!(
            db.tile_cache_counts(name, &tiles).unwrap(),
            (2, 0),
            "both unpinned tiles went, the pinned ones stayed over budget"
        );
        assert_eq!(db.cached_tiles(name, &tiles).unwrap().len(), 2);
        assert!(
            db.cached_tiles(name, &tiles[..2])
                .unwrap()
                .values()
                .all(|t| t.prepared && !t.empty)
        );
        assert_eq!(db.pin_tiles(name, &[tiles[1]], false).unwrap(), 1);
        db.evict_tiles(name, 2).unwrap();
        assert_eq!(db.tile_cache_counts(name, &tiles[..1]).unwrap(), (1, 0));
        assert_eq!(db.tile_cache_counts(name, &tiles[1..2]).unwrap(), (0, 0));
        assert_eq!(db.tile_cache_totals(name).unwrap().pinned_tiles, 1);
    }

    /// The columns of `table`, from the catalog.
    fn columns(db: &Database, table: &str) -> Vec<(String, String)> {
        db.describe(table)
            .unwrap()
            .into_iter()
            .map(|c| (c.name, c.data_type))
            .collect()
    }

    /// `tile_cache_totals` (what `tile.status.describe` reads) on a package
    /// cached before #272, whose `_fetched` has no `pinned` column, reads
    /// the totals with every tile unpinned and changes no schema; on a tile
    /// set never cached it reports nothing and creates no table.
    #[test]
    fn tile_cache_totals_on_a_pre_272_cache_changes_no_schema() {
        let Some(db) = db() else { return };
        let name = "__carto_tiles_01d0cac4";
        db.execute_batch(&format!(
            "CREATE TABLE \"{name}\" (z INTEGER, x INTEGER, y INTEGER, source_layer VARCHAR, fid BIGINT, geom GEOMETRY('EPSG:3857'), properties JSON);
             CREATE INDEX \"{name}_geom_idx\" ON \"{name}\" USING RTREE (geom);
             CREATE TABLE \"{name}_fetched\" (z INTEGER, x INTEGER, y INTEGER, fetched_at TIMESTAMP, status SMALLINT, PRIMARY KEY (z, x, y));
             ALTER TABLE \"{name}_fetched\" ADD COLUMN geometry_version UTINYINT DEFAULT 0;
             INSERT INTO \"{name}\" VALUES (0, 0, 0, 'water', 1, ST_Point(0, 0)::GEOMETRY('EPSG:3857'), '{{}}');
             INSERT INTO \"{name}_fetched\" VALUES (0, 0, 0, current_timestamp, 200, 1), (1, 0, 0, current_timestamp, 404, 1);"
        ))
        .unwrap();
        let before = (columns(&db, name), columns(&db, &format!("{name}_fetched")));
        assert!(!before.1.iter().any(|(c, _)| c == "pinned"));
        assert_eq!(
            db.tile_cache_totals(name).unwrap(),
            TileCacheTotals {
                tiles: 2,
                empty_tiles: 1,
                rows: 1,
                pinned_tiles: 0,
            }
        );
        let after = (columns(&db, name), columns(&db, &format!("{name}_fetched")));
        assert_eq!(after, before, "no schema change");
        let never = "__carto_tiles_00000000";
        assert_eq!(
            db.tile_cache_totals(never).unwrap(),
            TileCacheTotals::default()
        );
        assert!(columns(&db, &format!("{never}_fetched")).is_empty());
        // A write path brings it up to date.
        db.tile_table(name).unwrap();
        assert!(
            columns(&db, &format!("{name}_fetched"))
                .iter()
                .any(|(c, _)| c == "pinned")
        );
    }

    /// While a Save holds the tile write lock (`copy_to_file` takes it for
    /// the whole copy), the read and inspect paths do not wait for it:
    /// `tile_table` of a current schema, `tile_cache_totals`,
    /// `cached_tiles` and `tile_schema` all return. Done on another thread,
    /// so a regression fails at the hang guard instead of deadlocking.
    #[test]
    fn tile_reads_do_not_wait_for_the_write_lock() {
        let Some(db) = db() else { return };
        let name = "__carto_tiles_5a7e5a7e";
        db.tile_table(name).unwrap();
        let reader = db.try_clone().unwrap();
        let _save = tile_writes();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let tile = TileCoord::new(0, 0, 0).unwrap();
            let result = (|| -> Result<(), DataError> {
                reader.tile_table(name)?;
                reader.tile_cache_totals(name)?;
                reader.cached_tiles(name, &[tile])?;
                reader.tile_schema(name, "water")?;
                Ok(())
            })();
            let _ = tx.send(result.map_err(|e| e.to_string()));
        });
        let result = rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("the reads waited for the write lock");
        result.unwrap();
    }

    /// A Save (database copy) that arrives while a tile is being inserted
    /// waits for that insert and copies the whole tile (#272): the copy
    /// takes the tile write lock, which the insert holds from its check to
    /// its commit. Ordered by marks, not by time: the copy is started from
    /// the insert's own hook, inside the lock, and must not reach its own
    /// lock before the insert committed.
    #[test]
    fn copy_to_file_waits_for_a_tile_insert() {
        use carto_testkit::catalog::server::Sequencer;
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("live.duckdb")).unwrap();
        let name = "__carto_tiles_c0ffee00";
        db.tile_table(name).unwrap();
        let seq = Sequencer::new();
        let copy_db = db.try_clone().unwrap();
        let copy_path = dir.path().join("saved.duckdb");
        let (copy_seq, target) = (seq.clone(), copy_path.clone());
        let (started_tx, started) = std::sync::mpsc::channel();
        let copier: Arc<Mutex<Option<std::thread::JoinHandle<()>>>> = Arc::default();
        let handle = copier.clone();
        test_hooks::on(
            db.id(),
            "tile_insert:locked",
            Box::new(move || {
                copy_seq.mark("insert:locked");
                let s = copy_seq.clone();
                let thread = std::thread::spawn(move || {
                    copy_db.copy_to_file(&target).unwrap();
                    s.mark("copy:done");
                });
                *handle.lock().unwrap() = Some(thread);
                // The copier is running and about to ask for the lock this
                // thread holds.
                started.recv().unwrap();
            }),
        );
        let s = seq.clone();
        test_hooks::on(
            db.id(),
            "copy:before_tile_lock",
            Box::new(move || {
                s.mark("copy:asks");
                started_tx.send(()).unwrap();
            }),
        );
        let s = seq.clone();
        test_hooks::on(
            db.id(),
            "copy:tile_lock",
            Box::new(move || {
                s.mark("copy:locked");
            }),
        );
        let s = seq.clone();
        test_hooks::on(
            db.id(),
            "tile_insert:committed",
            Box::new(move || {
                s.mark("insert:committed");
            }),
        );
        struct Fixed;
        impl TileFetcher for Fixed {
            fn fetch(&self, _: u8, _: u32, _: u32) -> Result<Option<Vec<u8>>, DataError> {
                Ok(Some(test_tiles::mvt()))
            }
        }
        let tile = TileCoord::new(0, 0, 0).unwrap();
        assert_eq!(
            db.fetch_tile(name, tile, &Fixed).unwrap(),
            TileFetched::Inserted(2)
        );
        let thread = copier.lock().unwrap().take().expect("the copy started");
        thread.join().unwrap();
        let order: Vec<String> = seq.marks().into_iter().map(|(_, l)| l).collect();
        assert_eq!(
            order,
            [
                "insert:locked",
                "copy:asks",
                "insert:committed",
                "copy:locked",
                "copy:done"
            ]
        );
        let saved = Database::open(&copy_path).unwrap();
        assert_eq!(saved.row_count(name).unwrap(), 2, "the whole tile");
        assert_eq!(fetched_rows(&saved, name), [(0, 0, 0, 200)]);
    }
}
