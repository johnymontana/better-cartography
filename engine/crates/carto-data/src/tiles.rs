//! Vector tile fetching, decoding and the persistent project tile cache.
//! Tiles are ordinary spatial tables, so style filters and expressions stay SQL.

use std::ffi::{CStr, CString};
use std::io::Read;
use std::sync::{Mutex, PoisonError};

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

// cpl_http.h is not included by gdal-sys's generated bindings. This is
// the public C layout of CPLHTTPResult; the final multipart fields are
// opaque here because a vector tile is one binary payload.
#[repr(C)]
struct HttpResult {
    status: std::ffi::c_int,
    content_type: *mut std::ffi::c_char,
    error: *mut std::ffi::c_char,
    data_len: std::ffi::c_int,
    data_alloc: std::ffi::c_int,
    data: *mut u8,
    headers: *mut *mut std::ffi::c_char,
    mime_count: std::ffi::c_int,
    mime_parts: *mut std::ffi::c_void,
}
unsafe extern "C" {
    fn CPLHTTPFetch(
        url: *const std::ffi::c_char,
        options: *const *const std::ffi::c_char,
    ) -> *mut HttpResult;
    fn CPLHTTPDestroyResult(result: *mut HttpResult);
}

struct HttpResponse(*mut HttpResult);
impl Drop for HttpResponse {
    fn drop(&mut self) {
        // SAFETY: this owns the one result allocated by CPLHTTPFetch.
        unsafe {
            CPLHTTPDestroyResult(self.0);
        }
    }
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
        TileCoord::new(z, x, y)?;
        self.reader()?.tile(z, x, y)
    }
}

pub struct XyzFetcher {
    template: String,
}

impl XyzFetcher {
    pub fn new(template: &str) -> Result<Self, DataError> {
        crate::raster::configure_gdal();
        TileUrl::Xyz(template.into())
            .validate()
            .map_err(DataError::Other)?;
        Ok(Self {
            template: template.into(),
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
        let url = CString::new(self.url(TileCoord::new(z, x, y)?))
            .map_err(|_| DataError::Other("tile URL contains a NUL byte".into()))?;
        // Whole tiles use GDAL's curl request API: seekable /vsicurl/
        // requires Content-Length, while /vsicurl_streaming/ hides the
        // HTTP status of empty responses. CPLHTTPFetch handles both and
        // obeys the same #214 HTTP configuration, with no second client.
        let limit = CString::new(format!("MAX_FILE_SIZE={MAX_TILE_BYTES}")).expect("numeric limit");
        let options = [limit.as_ptr(), std::ptr::null()];
        // SAFETY: URL and the NUL-terminated options remain alive for the
        // call; GDAL returns an owned result, checked before dereference.
        let result = unsafe { CPLHTTPFetch(url.as_ptr(), options.as_ptr()) };
        if result.is_null() {
            return Err(DataError::Other(format!(
                "could not fetch tile {z}/{x}/{y}"
            )));
        }
        let response = HttpResponse(result);
        // SAFETY: response owns a live CPLHTTPResult until this function ends.
        let result = unsafe { &*response.0 };
        let error = if result.error.is_null() {
            String::new()
        } else {
            // SAFETY: GDAL's optional error is a NUL-terminated C string.
            unsafe { CStr::from_ptr(result.error) }
                .to_string_lossy()
                .into_owned()
        };
        if error.contains("404") || error.contains("204") {
            return Ok(None);
        }
        if result.status != 0 || !error.is_empty() {
            return Err(DataError::Other(format!(
                "could not fetch tile {z}/{x}/{y}: {error} (curl {})",
                result.status
            )));
        }
        if result.data_len == 0 {
            return Ok(None);
        }
        let len = usize::try_from(result.data_len)
            .ok()
            .filter(|len| *len <= MAX_TILE_BYTES)
            .ok_or_else(|| DataError::Other("vector tile exceeds 64 MiB".into()))?;
        if result.data.is_null() {
            return Err(DataError::Other("GDAL returned no tile payload".into()));
        }
        // SAFETY: GDAL owns data_len initialized bytes in this result.
        let bytes = unsafe { std::slice::from_raw_parts(result.data, len) };
        Ok(Some(inflate_tile(bytes)?))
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

/// Per-process serialization avoids duplicate fetches and write conflicts
/// between map layers using the same tile set on parallel render connections.
static TILE_WRITES: Mutex<()> = Mutex::new(());

impl Database {
    pub fn tile_table(&self, name: &str) -> Result<(), DataError> {
        check_table_name(name)?;
        let t = quote_ident(name);
        let fetched = quote_ident(&format!("{name}_fetched"));
        let index = quote_ident(&format!("{name}_geom_idx"));
        self.run(|conn| conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {t} (z INTEGER, x INTEGER, y INTEGER, source_layer VARCHAR, fid BIGINT, geom GEOMETRY('EPSG:3857'), properties JSON);\n\
             CREATE INDEX IF NOT EXISTS {index} ON {t} USING RTREE (geom);\n\
             CREATE TABLE IF NOT EXISTS {fetched} (z INTEGER, x INTEGER, y INTEGER, fetched_at TIMESTAMP, status SMALLINT, PRIMARY KEY (z, x, y));\n\
             ALTER TABLE {fetched} ADD COLUMN IF NOT EXISTS geometry_version UTINYINT DEFAULT 0;"
        )))
    }

    /// Fetch only missing tiles, including persistent negative-cache entries.
    /// Failed network requests remain retryable and do not poison the cache.
    pub fn ensure_tiles(
        &self,
        name: &str,
        tiles: &[TileCoord],
        fetcher: &dyn TileFetcher,
    ) -> Result<usize, DataError> {
        let _guard = TILE_WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        self.tile_table(name)?;
        let fetched = quote_ident(&format!("{name}_fetched"));
        let mut count = 0;
        for &tile in tiles {
            let version: Option<u8> = self.run(|conn| {
                conn.query_row(
                    &format!(
                        "SELECT max(geometry_version) FROM {fetched} WHERE z=? AND x=? AND y=?"
                    ),
                    duckdb::params![tile.z, tile.x, tile.y],
                    |row| row.get(0),
                )
            })?;
            if let Some(version) = version {
                if version == 0 {
                    self.prepare_cached_tile(name, tile)?;
                }
                continue;
            }
            let bytes = fetcher.fetch(tile.z, tile.x, tile.y)?;
            let features = match bytes.as_deref() {
                Some(bytes) => decode_mvt(bytes, tile.z, tile.x, tile.y)?,
                None => Vec::new(),
            };
            self.insert_tile(
                name,
                tile,
                &features,
                if bytes.is_some() { 200 } else { 404 },
            )?;
            count += 1;
        }
        self.evict_tiles(name, MAX_TILE_ROWS)?;
        tracing::debug!(
            table = name,
            fetched = count,
            requested = tiles.len(),
            "vector tile cache"
        );
        Ok(count)
    }

    fn insert_tile(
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
            conn.execute_batch("BEGIN; CREATE TEMP TABLE __carto_tile_insert (z INTEGER, x INTEGER, y INTEGER, source_layer VARCHAR, fid BIGINT, wkb BLOB, properties VARCHAR);")?;
            {
                let mut appender = conn.appender("__carto_tile_insert")?;
                for feature in features {
                    appender.append_row(duckdb::params![tile.z, tile.x, tile.y, feature.source_layer, feature.fid, feature.geometry, feature.properties.to_string()])?;
                }
                appender.flush()?;
            }
            conn.execute_batch(&format!("INSERT INTO {t} SELECT z,x,y,source_layer,fid,ST_GeomFromWKB(wkb),properties::JSON FROM __carto_tile_insert; DROP TABLE __carto_tile_insert;"))?;
            conn.execute(&format!("INSERT INTO {fetched} VALUES (?, ?, ?, current_timestamp, ?, 1)"), duckdb::params![tile.z, tile.x, tile.y, status])?;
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
            conn.execute(&format!("UPDATE {fetched} SET geometry_version=1 WHERE z=? AND x=? AND y=?"),duckdb::params![tile.z,tile.x,tile.y])?;
            conn.execute_batch("COMMIT;")
        });
        if result.is_err() {
            let _ = self.conn().execute_batch("ROLLBACK;");
            self.recover();
        }
        result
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

    fn evict_tiles(&self, name: &str, max_rows: usize) -> Result<(), DataError> {
        let t = quote_ident(name);
        let fetched = quote_ident(&format!("{name}_fetched"));
        let result = self.run(|conn| {
            let mut count: i64 =
                conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |row| row.get(0))?;
            while count > max_rows as i64 {
                let coord: (u8, u32, u32) = conn.query_row(
                    &format!("SELECT z,x,y FROM {fetched} ORDER BY fetched_at,z,x,y LIMIT 1"),
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?;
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
                count -= removed as i64;
            }
            Ok(())
        });
        if result.is_err() {
            let _ = self.conn().execute_batch("ROLLBACK;");
            self.recover();
        }
        result
    }
}

fn check_table_name(name: &str) -> Result<(), DataError> {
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
}
