//! WMS 1.1.1/1.3.0 and WMTS 1.0.0 map imagery (#348): what a layer offers,
//! what a plan asks for and what the job delivered, plus the pure tile and
//! chunk arithmetic. Nothing here reaches the network or reads a CRS
//! database: carto-session parses capabilities and resolves CRSs (through
//! `carto_data::ogc_crs`) into these types.
//!
//! The fixed decisions, repeated here so they do not drift:
//!
//! - Bundled descriptors ship with the app and search works offline. A WMS
//!   or WMTS descriptor is made only by an explicit describe, kept in the
//!   session only, with `release.verified_on` the retrieval date.
//! - The licence starts as `check`, or `varies` with the AccessConstraints
//!   and Fees text in the note; either blocks Add until the user records a
//!   licence (`catalog.service_licence.set`, host-only). Nothing generic
//!   clears it.
//! - The area is frozen at plan time as EPSG:4326 `lon_lat`; it is turned
//!   into the service CRS and axis order only when a request is built.
//! - Requested and delivered detail stay distinct: the plan says
//!   "requested <r> <unit>/px in <CRS>", the snapshot "<dx>×<dy> <unit>/px
//!   in <CRS>, the service's pixel size, not an authoritative ground
//!   resolution"; a WMTS matrix coarser than requested says so.
//! - An unknown estimate stays unknown with a reason: download bytes depend
//!   on the service's compression, and imagery has no features.
//! - Credentials are opaque references; user-entered services carry none.
//! - No lock or History transaction spans network or decode work; one Undo
//!   step per add, "Add “<name>”".
//! - The job never uses GDAL's WMS/WMTS drivers; they serve only the live
//!   link's rendering.
//!
//! [`imagery_storage`] is a bounded, rule-driven preflight, not legal
//! advice: stored copies are made only when the user recorded a licence
//! that permits them, or when the service advertises neither
//! AccessConstraints nor Fees (or says "none" for both). Otherwise the
//! layer is a live link that needs the network.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::descriptor::DatasetDescriptor;
use crate::plan::CredentialRef;
use crate::service::ServiceKind;

/// A plan result: the service's image for the area, stored in the package.
pub const RESULT_SERVICE_IMAGE: &str = "service_image";
/// A plan result: a live link the map reads from the service as it is
/// viewed.
pub const RESULT_LIVE_SERVICE_LINK: &str = "live_service_link";
/// The restriction [`imagery_storage`] reads as the user's statement that
/// the terms permit stored copies (`ServiceLicence.permits_storage`).
pub const STORAGE_PERMITTED_BY_USER: &str =
    "stored copies permitted by the licence the user recorded";

/// Which axis a CRS's coordinates name first, as its authority defines it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImageryAxisOrder {
    EastNorth,
    NorthEast,
}

/// A CRS a layer or tile matrix set offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageryCrs {
    /// As advertised (`EPSG:4326`, `CRS:84`, `urn:ogc:def:crs:EPSG::2056`).
    pub identifier: String,
    /// `EPSG:2056`, or `OGC:CRS84`.
    pub code: String,
    pub axis_order: ImageryAxisOrder,
    /// `metre`, `degree`, …
    pub unit: String,
    pub metres_per_unit: f64,
    /// The layer's bounding box in this CRS, `[minx, miny, maxx, maxy]`
    /// with x east and y north, when the capabilities give one.
    pub bbox: Option<[f64; 4]>,
}

/// A named style.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageryStyle {
    pub name: String,
    pub title: Option<String>,
    pub legend_url: Option<String>,
    pub is_default: bool,
}

/// A WMS or WMTS dimension (time, elevation, or another, lower-cased).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageryDimension {
    pub name: String,
    pub units: Option<String>,
    pub default: Option<String>,
    /// As written: a list (`a,b,c`), intervals (`start/end/period`) or both.
    pub extent: String,
    pub multiple_values: bool,
    pub nearest_value: bool,
    pub current: bool,
}

/// What the capabilities say a map must credit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageryAttribution {
    pub title: Option<String>,
    pub url: Option<String>,
    pub logo_url: Option<String>,
}

/// One WMTS TileMatrix, its corner normalised to x (east), y (north).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TileMatrix {
    pub identifier: String,
    pub scale_denominator: f64,
    /// CRS units per pixel: `scale_denominator · 0.00028 / metres_per_unit`.
    pub cell_size: f64,
    /// `[x, y]` of the matrix's top-left corner.
    pub top_left: [f64; 2],
    pub tile_width: u32,
    pub tile_height: u32,
    pub matrix_width: u32,
    pub matrix_height: u32,
}

/// The tiles a layer has in one matrix (`TileMatrixSetLimits`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TileMatrixLimits {
    pub tile_matrix: String,
    pub min_row: u32,
    pub max_row: u32,
    pub min_col: u32,
    pub max_col: u32,
}

/// A WMTS TileMatrixSet a layer links to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TileMatrixSetFacts {
    pub identifier: String,
    pub crs: ImageryCrs,
    pub well_known_scale_set: Option<String>,
    /// Coarsest first, as the capabilities list them.
    pub matrices: Vec<TileMatrix>,
    pub limits: Vec<TileMatrixLimits>,
}

/// A WMTS `ResourceURL resourceType="tile"`: the format its tiles are in
/// and the template, on the service's authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageryResourceUrl {
    pub format: String,
    pub template: String,
}

/// What one WMS or WMTS layer offers, recorded on its descriptor's
/// `service.ogc_imagery`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OgcImageryLayer {
    /// The WMS layer Name or WMTS layer Identifier.
    pub layer: String,
    /// WMS: the CRSs this build reads (inherited ones included). WMTS: the
    /// CRS of each linked matrix set.
    pub crs: Vec<ImageryCrs>,
    /// Advertised CRSs this build refuses (AUTO:, compound, unknown).
    pub unsupported_crs: Vec<String>,
    /// `image/png` or `image/jpeg` formats as advertised.
    pub formats: Vec<String>,
    pub styles: Vec<ImageryStyle>,
    pub dimensions: Vec<ImageryDimension>,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub opaque: bool,
    pub min_scale_denominator: Option<f64>,
    pub max_scale_denominator: Option<f64>,
    pub attribution: Option<ImageryAttribution>,
    pub access_constraints: Option<String>,
    pub fees: Option<String>,
    /// WMS GetMap URL, without a query, on the service's own authority.
    pub get_map_url: Option<String>,
    pub tile_matrix_sets: Vec<TileMatrixSetFacts>,
    /// WMTS `ResourceURL resourceType="tile"` templates in PNG or JPEG, on
    /// the service's authority, each with the format it serves.
    pub resource_urls: Vec<ImageryResourceUrl>,
    /// WMTS KVP GetTile URL, without a query, same authority.
    pub get_tile_url: Option<String>,
}

impl OgcImageryLayer {
    /// The ResourceURL template that serves `format` (compared without
    /// case), if the layer has one. A WMTS plan uses it, else the KVP
    /// GetTile; a template of another format is never used for it.
    pub fn tile_template(&self, format: &str) -> Option<&str> {
        self.resource_urls
            .iter()
            .find(|r| r.format.trim().eq_ignore_ascii_case(format.trim()))
            .map(|r| r.template.as_str())
    }
}

/// Store a copy of the service's image, or link to the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OgcImageryStorageMode {
    Materialize,
    Live,
}

/// The storage the terms allow, and why ([`imagery_storage`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OgcImageryStorage {
    pub mode: OgcImageryStorageMode,
    pub basis: String,
}

/// What a plan request asks of a WMS or WMTS layer; every field optional.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OgcImageryRequest {
    /// A style name the layer lists; `""` asks for the service default.
    #[serde(default)]
    pub style: Option<String>,
    /// A CRS identifier the layer lists, as advertised or as `EPSG:n`.
    #[serde(default)]
    pub crs: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub elevation: Option<String>,
    /// CRS units per pixel.
    #[serde(default)]
    pub resolution: Option<f64>,
    #[serde(default)]
    pub tile_matrix_set: Option<String>,
    /// Select a named WMTS matrix instead of choosing by resolution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile_matrix: Option<String>,
    #[serde(default)]
    pub transparent: Option<bool>,
    #[serde(default)]
    pub storage: Option<OgcImageryStorageMode>,
    /// Publish a result with missing tiles, naming them, instead of failing.
    #[serde(default)]
    pub keep_partial: bool,
}

/// The resolved imagery request of a plan: everything the job sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OgcImageryPlan {
    pub kind: ServiceKind,
    /// The canonical service URL.
    pub endpoint: String,
    pub version: String,
    pub layer: String,
    /// `""` asks for the service's default style.
    pub style: String,
    /// The CRS sent, its identifier as advertised.
    pub crs: ImageryCrs,
    pub format: String,
    pub transparent: bool,
    pub time: Option<String>,
    pub elevation: Option<String>,
    /// CRS units per pixel asked for.
    pub requested_resolution: f64,
    pub tile_matrix_set: Option<String>,
    pub tile_matrix: Option<String>,
    /// CRS units per pixel that will be delivered (a WMTS matrix's cell).
    pub pixel_size: f64,
    /// The output image's bounds in `crs`, x/y: the area's envelope in the
    /// service CRS, snapped outward to whole pixels.
    pub extent: [f64; 4],
    pub width: u32,
    pub height: u32,
    /// Requests the job sends, the capabilities read again included.
    pub requests: u64,
    pub storage: OgcImageryStorage,
    pub keep_partial: bool,
    pub cache_key: String,
}

/// What an imagery job delivered, recorded on the source snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OgcImageryDelivery {
    pub plan: OgcImageryPlan,
    pub request_count: u64,
    pub bytes: u64,
    /// `[dx, dy]` in CRS units per pixel of the stored image.
    pub delivered_pixel_size: [f64; 2],
    pub width: u32,
    pub height: u32,
    /// `TileMatrix 12 row 5 col 7` or `GetMap chunk x 0 y 256` per gap.
    pub missing_tiles: Vec<String>,
    pub attribution: Option<ImageryAttribution>,
    pub access_constraints: Option<String>,
    pub fees: Option<String>,
}

/// Whether a terms text says nothing restrictive: absent, empty or "none".
fn says_none(text: Option<&str>) -> bool {
    text.map(str::trim)
        .is_none_or(|t| t.is_empty() || t.eq_ignore_ascii_case("none"))
}

/// Whether stored copies of `descriptor`'s imagery are allowed, by the
/// rule in the [module documentation](self).
pub fn imagery_storage(descriptor: &DatasetDescriptor) -> OgcImageryStorage {
    if descriptor
        .licence
        .restrictions
        .iter()
        .any(|r| r == STORAGE_PERMITTED_BY_USER)
    {
        return OgcImageryStorage {
            mode: OgcImageryStorageMode::Materialize,
            basis: format!(
                "the licence the user recorded{} permits stored copies",
                descriptor
                    .licence
                    .name
                    .as_deref()
                    .map(|n| format!(" ({n})"))
                    .unwrap_or_default()
            ),
        };
    }
    let layer = descriptor
        .service
        .as_ref()
        .and_then(|s| s.ogc_imagery.as_ref());
    let access = layer.and_then(|l| l.access_constraints.as_deref());
    let fees = layer.and_then(|l| l.fees.as_deref());
    if says_none(access) && says_none(fees) {
        return OgcImageryStorage {
            mode: OgcImageryStorageMode::Materialize,
            basis: "the capabilities advertise no AccessConstraints or Fees (absent or \"none\")"
                .into(),
        };
    }
    let mut terms = Vec::new();
    if let Some(a) = access.filter(|a| !says_none(Some(a))) {
        terms.push(format!("AccessConstraints: {}", a.trim()));
    }
    if let Some(f) = fees.filter(|f| !says_none(Some(f))) {
        terms.push(format!("Fees: {}", f.trim()));
    }
    OgcImageryStorage {
        mode: OgcImageryStorageMode::Live,
        basis: format!(
            "the service's terms ({}) do not say stored copies are permitted",
            terms.join("; ")
        ),
    }
}

/// The cache key of one imagery request: the lowercase hex SHA-256 of the
/// compact JSON of every key below, sorted by name. The same request from
/// another account (profile) gets another key.
#[allow(clippy::too_many_arguments)]
pub fn cache_key(
    endpoint: &str,
    version: &str,
    layer: &str,
    style: &str,
    crs: &str,
    format: &str,
    time: Option<&str>,
    elevation: Option<&str>,
    tile_matrix_set: Option<&str>,
    transparent: bool,
    credential: &CredentialRef,
) -> String {
    let account = match credential {
        CredentialRef::None => serde_json::Value::Null,
        CredentialRef::Required { provider_profile } => {
            serde_json::Value::String(format!("required:{provider_profile}"))
        }
        CredentialRef::Profile { profile_id } => {
            serde_json::Value::String(format!("profile:{profile_id}"))
        }
    };
    let mut keys = std::collections::BTreeMap::<&str, serde_json::Value>::new();
    keys.insert("account", account);
    keys.insert("crs", crs.into());
    keys.insert("elevation", elevation.into());
    keys.insert("endpoint", endpoint.into());
    keys.insert("format", format.into());
    keys.insert("layer", layer.into());
    keys.insert("style", style.into());
    keys.insert("tile_matrix_set", tile_matrix_set.into());
    keys.insert("time", time.into());
    keys.insert("transparent", transparent.into());
    keys.insert("version", version.into());
    let text = serde_json::to_string(&keys).expect("cache keys serialize");
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The matrix a request at `requested_resolution` (CRS units per pixel)
/// reads: the coarsest whose cell is no larger than asked for (so the
/// detail is at least the request), else the finest the set has.
///
/// # Panics
///
/// When the set has no matrix; parsing refuses such a set.
pub fn select_tile_matrix(set: &TileMatrixSetFacts, requested_resolution: f64) -> &TileMatrix {
    // A relative tolerance, so a matrix whose cell equals the request up
    // to rounding of its scale denominator is chosen.
    let fits = |m: &&TileMatrix| m.cell_size <= requested_resolution * (1.0 + 1e-9);
    set.matrices
        .iter()
        .filter(fits)
        .max_by(|a, b| a.cell_size.total_cmp(&b.cell_size))
        .or_else(|| {
            set.matrices
                .iter()
                .min_by(|a, b| a.cell_size.total_cmp(&b.cell_size))
        })
        .expect("a tile matrix set has matrices")
}

/// The tiles of `matrix` covering `extent` (`[minx, miny, maxx, maxy]` in
/// the set's CRS, x/y): `(min_col, min_row, max_col, max_row)`, inclusive.
/// `col = floor((x − TLx) / (tileWidth · cell))`, `row = floor((TLy − y) /
/// (tileHeight · cell))`, clamped to the matrix and to `limits`; `None`
/// when nothing of the extent lies on tiles the layer has.
pub fn tile_range(
    matrix: &TileMatrix,
    extent: [f64; 4],
    limits: Option<&TileMatrixLimits>,
) -> Option<(u32, u32, u32, u32)> {
    let [minx, miny, maxx, maxy] = extent;
    if !(minx < maxx && miny < maxy) || !extent.iter().all(|v| v.is_finite()) {
        return None;
    }
    let span_x = f64::from(matrix.tile_width) * matrix.cell_size;
    let span_y = f64::from(matrix.tile_height) * matrix.cell_size;
    if !(span_x > 0.0 && span_y > 0.0) || matrix.matrix_width == 0 || matrix.matrix_height == 0 {
        return None;
    }
    let [tlx, tly] = matrix.top_left;
    // A tiny epsilon keeps an edge that lies exactly on a tile boundary
    // from reaching the next tile.
    let eps = 1e-9;
    let col0 = ((minx - tlx) / span_x + eps).floor();
    let col1 = ((maxx - tlx) / span_x - eps).floor();
    let row0 = ((tly - maxy) / span_y + eps).floor();
    let row1 = ((tly - miny) / span_y - eps).floor();
    let (mut lo_c, mut hi_c) = (0.0, f64::from(matrix.matrix_width - 1));
    let (mut lo_r, mut hi_r) = (0.0, f64::from(matrix.matrix_height - 1));
    if let Some(l) = limits {
        lo_c = f64::from(l.min_col).max(lo_c);
        hi_c = f64::from(l.max_col).min(hi_c);
        lo_r = f64::from(l.min_row).max(lo_r);
        hi_r = f64::from(l.max_row).min(hi_r);
    }
    let c0 = col0.max(lo_c);
    let c1 = col1.min(hi_c);
    let r0 = row0.max(lo_r);
    let r1 = row1.min(hi_r);
    (c0 <= c1 && r0 <= r1).then_some((c0 as u32, r0 as u32, c1 as u32, r1 as u32))
}

/// An image of `width × height` pixels cut into GetMap requests of at
/// most `max_width × max_height`: `(x, y, w, h)` per chunk, row-major.
pub fn wms_chunks(
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
) -> Vec<(u32, u32, u32, u32)> {
    let (mw, mh) = (max_width.max(1), max_height.max(1));
    let mut out = Vec::new();
    let mut y = 0;
    while y < height {
        let h = mh.min(height - y);
        let mut x = 0;
        while x < width {
            let w = mw.min(width - x);
            out.push((x, y, w, h));
            x += w;
        }
        y += h;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matrix(id: &str, cell: f64, tl: [f64; 2], size: u32, mw: u32, mh: u32) -> TileMatrix {
        TileMatrix {
            identifier: id.into(),
            scale_denominator: cell / 0.00028,
            cell_size: cell,
            top_left: tl,
            tile_width: size,
            tile_height: size,
            matrix_width: mw,
            matrix_height: mh,
        }
    }

    fn set(matrices: Vec<TileMatrix>) -> TileMatrixSetFacts {
        TileMatrixSetFacts {
            identifier: "s".into(),
            crs: ImageryCrs {
                identifier: "EPSG:2056".into(),
                code: "EPSG:2056".into(),
                axis_order: ImageryAxisOrder::EastNorth,
                unit: "metre".into(),
                metres_per_unit: 1.0,
                bbox: None,
            },
            well_known_scale_set: None,
            matrices,
            limits: Vec::new(),
        }
    }

    #[test]
    fn select_tile_matrix_takes_the_coarsest_fine_enough() {
        let s = set(vec![
            matrix("0", 100.0, [0.0, 0.0], 256, 1, 1),
            matrix("1", 50.0, [0.0, 0.0], 256, 2, 2),
            matrix("2", 25.0, [0.0, 0.0], 256, 4, 4),
        ]);
        assert_eq!(select_tile_matrix(&s, 60.0).identifier, "1");
        assert_eq!(select_tile_matrix(&s, 50.0).identifier, "1");
        assert_eq!(select_tile_matrix(&s, 1000.0).identifier, "0");
        // Finer than any matrix: the finest, which is coarser than asked.
        assert_eq!(select_tile_matrix(&s, 1.0).identifier, "2");
    }

    #[test]
    fn tile_range_follows_the_formula_and_clamps() {
        // LV95-like: top-left 2420000 1350000, 256 px tiles of 10 m.
        let m = matrix("12", 10.0, [2_420_000.0, 1_350_000.0], 256, 10, 8);
        let span = 2560.0;
        // Inside col 2 row 1 exactly.
        let r = tile_range(
            &m,
            [
                2_420_000.0 + 2.0 * span + 1.0,
                1_350_000.0 - 2.0 * span + 1.0,
                2_420_000.0 + 3.0 * span - 1.0,
                1_350_000.0 - span - 1.0,
            ],
            None,
        );
        assert_eq!(r, Some((2, 1, 2, 1)));
        // An edge on a tile boundary does not reach the next tile.
        let r = tile_range(
            &m,
            [
                2_420_000.0,
                1_350_000.0 - 2.0 * span,
                2_420_000.0 + 2.0 * span,
                1_350_000.0,
            ],
            None,
        );
        assert_eq!(r, Some((0, 0, 1, 1)));
        // Clamped to the matrix, then to the layer's limits.
        let r = tile_range(&m, [0.0, 0.0, 9e9, 9e9], None);
        assert_eq!(r, Some((0, 0, 9, 7)));
        let limits = TileMatrixLimits {
            tile_matrix: "12".into(),
            min_row: 2,
            max_row: 3,
            min_col: 4,
            max_col: 5,
        };
        assert_eq!(
            tile_range(&m, [0.0, 0.0, 9e9, 9e9], Some(&limits)),
            Some((4, 2, 5, 3))
        );
        // Wholly outside: none.
        assert_eq!(tile_range(&m, [0.0, 0.0, 1.0, 1.0], None), None);
        assert_eq!(tile_range(&m, [5.0, 0.0, 1.0, 1.0], None), None);
    }

    #[test]
    fn wms_chunks_cover_the_image_row_major() {
        assert_eq!(wms_chunks(256, 256, 256, 256), vec![(0, 0, 256, 256)]);
        assert_eq!(
            wms_chunks(600, 300, 256, 256),
            vec![
                (0, 0, 256, 256),
                (256, 0, 256, 256),
                (512, 0, 88, 256),
                (0, 256, 256, 44),
                (256, 256, 256, 44),
                (512, 256, 88, 44),
            ]
        );
        let area: u64 = wms_chunks(5000, 3001, 2048, 2048)
            .iter()
            .map(|c| u64::from(c.2) * u64::from(c.3))
            .sum();
        assert_eq!(area, 5000 * 3001);
    }

    #[test]
    fn cache_key_covers_endpoint_layer_style_crs_dimensions_version_profile() {
        let base = || {
            cache_key(
                "https://example.org/wms",
                "1.3.0",
                "relief",
                "",
                "EPSG:2056",
                "image/png",
                Some("2026-01-01"),
                Some("0"),
                None,
                true,
                &CredentialRef::None,
            )
        };
        let k = base();
        assert_eq!(k.len(), 64);
        assert_eq!(k, base());
        let other = [
            cache_key(
                "https://example.org/wms2",
                "1.3.0",
                "relief",
                "",
                "EPSG:2056",
                "image/png",
                Some("2026-01-01"),
                Some("0"),
                None,
                true,
                &CredentialRef::None,
            ),
            cache_key(
                "https://example.org/wms",
                "1.1.1",
                "relief",
                "",
                "EPSG:2056",
                "image/png",
                Some("2026-01-01"),
                Some("0"),
                None,
                true,
                &CredentialRef::None,
            ),
            cache_key(
                "https://example.org/wms",
                "1.3.0",
                "roads",
                "",
                "EPSG:2056",
                "image/png",
                Some("2026-01-01"),
                Some("0"),
                None,
                true,
                &CredentialRef::None,
            ),
            cache_key(
                "https://example.org/wms",
                "1.3.0",
                "relief",
                "grey",
                "EPSG:2056",
                "image/png",
                Some("2026-01-01"),
                Some("0"),
                None,
                true,
                &CredentialRef::None,
            ),
            cache_key(
                "https://example.org/wms",
                "1.3.0",
                "relief",
                "",
                "EPSG:4326",
                "image/png",
                Some("2026-01-01"),
                Some("0"),
                None,
                true,
                &CredentialRef::None,
            ),
            cache_key(
                "https://example.org/wms",
                "1.3.0",
                "relief",
                "",
                "EPSG:2056",
                "image/jpeg",
                Some("2026-01-01"),
                Some("0"),
                None,
                true,
                &CredentialRef::None,
            ),
            cache_key(
                "https://example.org/wms",
                "1.3.0",
                "relief",
                "",
                "EPSG:2056",
                "image/png",
                Some("2026-02-01"),
                Some("0"),
                None,
                true,
                &CredentialRef::None,
            ),
            cache_key(
                "https://example.org/wms",
                "1.3.0",
                "relief",
                "",
                "EPSG:2056",
                "image/png",
                Some("2026-01-01"),
                Some("100"),
                None,
                true,
                &CredentialRef::None,
            ),
            cache_key(
                "https://example.org/wms",
                "1.3.0",
                "relief",
                "",
                "EPSG:2056",
                "image/png",
                Some("2026-01-01"),
                Some("0"),
                Some("lv95"),
                true,
                &CredentialRef::None,
            ),
            cache_key(
                "https://example.org/wms",
                "1.3.0",
                "relief",
                "",
                "EPSG:2056",
                "image/png",
                Some("2026-01-01"),
                Some("0"),
                None,
                false,
                &CredentialRef::None,
            ),
            cache_key(
                "https://example.org/wms",
                "1.3.0",
                "relief",
                "",
                "EPSG:2056",
                "image/png",
                Some("2026-01-01"),
                Some("0"),
                None,
                true,
                &CredentialRef::Profile {
                    profile_id: "work".into(),
                },
            ),
        ];
        let mut seen = std::collections::BTreeSet::new();
        seen.insert(k);
        for key in other {
            assert!(seen.insert(key), "every key differs");
        }
    }
}
