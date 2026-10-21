//! Web Mercator tile maths of a tiled dataset (AWS Terrain Tiles, #352):
//! which `z/x/y` tiles a frozen lon/lat area needs at a zoom, and what one
//! pixel of a tile measures. Pure, offline arithmetic shared by the plan
//! (the tile count it discloses) and #336's job (the tiles it fetches), so
//! the two can never disagree.
//!
//! Tiles are addressed in EPSG:3857 `x_y` order: `x` grows east from
//! 180° W, `y` grows south from 85.0511° N. The frozen area is EPSG:4326
//! `lon_lat`; its latitudes are clamped to the Web Mercator limit.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::CatalogError;
use crate::area::GeographicBounds;
use crate::catalog::Catalog;
use crate::descriptor::DatasetDescriptor;
use crate::provider::BundledProvider;

/// The most tiles one acquisition fetches. With [`XYZ_TILE_BYTE_LIMIT`]
/// this bounds a download at 256 MiB, the job's `max_download_bytes`.
pub const MAX_XYZ_TILES: u64 = 1024;

/// The largest single tile the job accepts (256 KiB); a larger body fails
/// the download. Real Terrarium tiles are usually well under it.
pub const XYZ_TILE_BYTE_LIMIT: u64 = 256 * 1024;

/// The equatorial circumference of the Web Mercator sphere, in metres.
const WORLD_M: f64 = 40_075_016.685_578_49;

/// The latitude where Web Mercator's square world ends.
pub const MERCATOR_MAX_LATITUDE: f64 = 85.051_128_779_8;

/// How a tile's pixels encode height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum XyzEncoding {
    /// Mapzen Terrarium: `R·256 + G + B/256 − 32768` metres.
    Terrarium,
}

/// The ground size of one pixel at one zoom.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XyzLevel {
    pub zoom: u8,
    /// Metres per pixel at the equator, rounded to 0.01; smaller by the
    /// cosine of the latitude elsewhere.
    pub metres_per_pixel: f64,
}

/// A dataset served as `{z}/{x}/{y}` tiles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct XyzTiles {
    /// `https://…/{z}/{x}/{y}.png`, without a query.
    pub template: String,
    pub encoding: XyzEncoding,
    /// Pixels per tile side.
    pub tile_size: u32,
    pub min_zoom: u8,
    pub max_zoom: u8,
    /// The zoom a plan uses when the request names none.
    pub default_zoom: u8,
    /// `EPSG:3857`.
    pub crs: String,
    /// The pixel size of every zoom from `min_zoom` to `max_zoom`.
    pub levels: Vec<XyzLevel>,
}

impl XyzTiles {
    /// Metres per pixel at the equator at `zoom`: the bundled level when
    /// there is one, else the formula.
    pub fn metres_per_pixel(&self, zoom: u8) -> f64 {
        self.levels
            .iter()
            .find(|l| l.zoom == zoom)
            .map(|l| l.metres_per_pixel)
            .unwrap_or_else(|| metres_per_pixel_at_equator(zoom, self.tile_size))
    }

    /// The requested detail of a plan at `zoom` for an area centred at
    /// `latitude`: `z13 · 19.11 m per pixel at the equator, ≈13.2 m at
    /// 46.2° N (Web Mercator, 256-px tiles); source data resolution varies
    /// by region`. What the tiles' pixels measure, never what the sources
    /// under them resolve.
    pub fn detail_at(&self, zoom: u8, latitude: f64) -> String {
        let equator = self.metres_per_pixel(zoom);
        let latitude = latitude.clamp(-MERCATOR_MAX_LATITUDE, MERCATOR_MAX_LATITUDE);
        let local = equator * latitude.to_radians().cos();
        let hemisphere = if latitude < 0.0 { "S" } else { "N" };
        format!(
            "z{zoom} · {} m per pixel at the equator, ≈{} m at {:.1}° {hemisphere} (Web \
             Mercator, {}-px tiles); source data resolution varies by region",
            two_decimals(equator),
            metres(local),
            latitude.abs(),
            self.tile_size
        )
    }
}

fn two_decimals(v: f64) -> String {
    format!("{v:.2}")
}

/// A ground length rounded to what it can mean: `13.2`, `153`, `4.78`.
fn metres(v: f64) -> String {
    if v >= 100.0 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

/// An inclusive rectangle of tiles at one zoom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XyzRange {
    pub zoom: u8,
    pub min_x: u32,
    pub min_y: u32,
    pub max_x: u32,
    pub max_y: u32,
}

impl XyzRange {
    pub fn count(&self) -> u64 {
        (u64::from(self.max_x - self.min_x) + 1) * (u64::from(self.max_y - self.min_y) + 1)
    }

    /// Every `(x, y)`, row by row from the north, west to east in a row.
    pub fn tiles(&self) -> impl Iterator<Item = (u32, u32)> {
        let (min_x, max_x) = (self.min_x, self.max_x);
        (self.min_y..=self.max_y).flat_map(move |y| (min_x..=max_x).map(move |x| (x, y)))
    }
}

/// The fractional tile column of `lon` at `n` tiles per axis.
fn tile_x(lon: f64, n: f64) -> f64 {
    (lon.clamp(-180.0, 180.0) + 180.0) / 360.0 * n
}

/// The fractional tile row of `lat` at `n` tiles per axis (0 at the north).
fn tile_y(lat: f64, n: f64) -> f64 {
    let phi = lat
        .clamp(-MERCATOR_MAX_LATITUDE, MERCATOR_MAX_LATITUDE)
        .to_radians();
    (1.0 - (phi.tan() + 1.0 / phi.cos()).ln() / std::f64::consts::PI) / 2.0 * n
}

/// The first and last whole index a half-open span `[lo, hi)` of fractional
/// indices touches, inside `0..n`.
fn span(lo: f64, hi: f64, n: u32) -> (u32, u32) {
    let last = n.saturating_sub(1);
    let first = (lo.floor().max(0.0) as u32).min(last);
    // A bound on a tile edge touches only the tile on its inner side.
    let end = ((hi.ceil() - 1.0).max(0.0) as u32).clamp(first, last);
    (first, end)
}

/// The tiles `bounds` (EPSG:4326, lon/lat) touch at `zoom`, latitudes
/// clamped to ±85.0511287798°.
pub fn xyz_range(bounds: &GeographicBounds, zoom: u8) -> XyzRange {
    let n_tiles = 1u32 << zoom.min(31);
    let n = f64::from(n_tiles);
    let (min_x, max_x) = span(tile_x(bounds.west, n), tile_x(bounds.east, n), n_tiles);
    let (min_y, max_y) = span(tile_y(bounds.north, n), tile_y(bounds.south, n), n_tiles);
    XyzRange {
        zoom,
        min_x,
        min_y,
        max_x,
        max_y,
    }
}

/// The pixel width and height `bounds` covers at `zoom`, pixel-aligned
/// outward: what a crop of the tiles to the area keeps.
pub fn xyz_area_pixels(bounds: &GeographicBounds, zoom: u8, tile_size: u32) -> (u64, u64) {
    let n = f64::from(1u32 << zoom.min(31)) * f64::from(tile_size);
    let total = n as u32;
    let (x0, x1) = span(tile_x(bounds.west, n), tile_x(bounds.east, n), total);
    let (y0, y1) = span(tile_y(bounds.north, n), tile_y(bounds.south, n), total);
    (u64::from(x1 - x0) + 1, u64::from(y1 - y0) + 1)
}

/// Metres per pixel at the equator of `tile_size`-pixel tiles at `zoom`:
/// `40075016.68557849 / (tile_size · 2^zoom)`.
pub fn metres_per_pixel_at_equator(zoom: u8, tile_size: u32) -> f64 {
    WORLD_M / (f64::from(tile_size) * 2f64.powi(i32::from(zoom)))
}

/// The bundled tiled descriptors (`aws.terrain-tiles`) with their tiles
/// read from `<base_url>/{z}/{x}/{y}.png` instead, and, with `tile_size`,
/// tiles of that size (the committed fixture tiles are 16 px): tests and
/// `carto catalog add --terrain-tiles-base-url` serve tiles from a loopback
/// server. Release, licence and zoom range are kept; the network
/// disclosure names the base URL's host. Never a default.
pub fn terrain_tiles_rebased(
    base_url: &str,
    tile_size: Option<u32>,
) -> Result<BundledProvider, CatalogError> {
    let base = base_url.trim_end_matches('/');
    let Some((scheme, rest)) = base.split_once("://") else {
        return Err(CatalogError::InvalidRequest(format!(
            "the terrain tiles base URL {base_url:?} is not an http(s) URL"
        )));
    };
    let host = rest.split('/').next().unwrap_or_default();
    if !matches!(scheme, "http" | "https") || host.is_empty() || base.contains(['?', '#']) {
        return Err(CatalogError::InvalidRequest(format!(
            "the terrain tiles base URL {base_url:?} is not an http(s) URL without a query"
        )));
    }
    if let Some(size) = tile_size
        && (!size.is_power_of_two() || size > 4096)
    {
        return Err(CatalogError::InvalidRequest(format!(
            "a tile size of {size} px is not a power of two up to 4096"
        )));
    }
    let descriptors: Vec<DatasetDescriptor> = Catalog::bundled()
        .descriptors()
        .filter(|d| d.provider_id == TERRAIN_TILES_PROVIDER_ID)
        .cloned()
        .map(|mut d| {
            if let Some(xyz) = &mut d.xyz {
                xyz.template = format!("{base}/{{z}}/{{x}}/{{y}}.png");
                if let Some(size) = tile_size {
                    xyz.tile_size = size;
                    for level in &mut xyz.levels {
                        level.metres_per_pixel =
                            (metres_per_pixel_at_equator(level.zoom, size) * 100.0).round() / 100.0;
                    }
                }
                d.source_location = format!("{base}/");
            }
            d.network.destination_host = host.to_string();
            d
        })
        .collect();
    BundledProvider::new(TERRAIN_TILES_PROVIDER_ID.into(), descriptors).ok_or_else(|| {
        CatalogError::InvalidRequest("no AWS Terrain Tiles provider in this build".into())
    })
}

/// The provider id of AWS Terrain Tiles.
pub const TERRAIN_TILES_PROVIDER_ID: &str = "aws";

/// The Terrarium tile URL template on S3 (HTTPS, no credentials).
pub const TERRAIN_TILES_TEMPLATE: &str =
    "https://elevation-tiles-prod.s3.amazonaws.com/terrarium/{z}/{x}/{y}.png";

/// `template` with `z`, `x` and `y` filled in.
pub fn xyz_tile_url(template: &str, zoom: u8, x: u32, y: u32) -> String {
    template
        .replace("{z}", &zoom.to_string())
        .replace("{x}", &x.to_string())
        .replace("{y}", &y.to_string())
}
