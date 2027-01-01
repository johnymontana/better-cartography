//! The three global elevation choices. Local inspection only. Split parts
//! remain ordinary, independently reviewed requests with valid lon/lat bounds.

use crate::{AreaKind, CopernicusProduct, Estimate, GeographicBounds, Surface, TileCell};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const GLOBAL_DEMS: [&str; 3] = [
    "copernicus.glo-30",
    "copernicus.glo-90",
    "aws.terrain-tiles",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainOptionsRequest {
    pub area: AreaKind,
    #[serde(default)]
    pub max_download_bytes: Option<u64>,
    /// None chooses the finest Terrarium zoom within the tile and byte budgets.
    #[serde(default)]
    pub zoom: Option<u8>,
    #[serde(default)]
    pub bare_earth: bool,
    #[serde(default)]
    pub require_known_datum: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainOptions {
    pub frozen_at_revision: u64,
    pub max_download_bytes: u64,
    /// A crossing yields two separately reviewable rectangles.
    pub parts: Vec<GeographicBounds>,
    pub choices: Vec<TerrainChoice>,
    pub recommended_dataset_id: Option<String>,
    pub notice: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainChoice {
    pub dataset_id: String,
    pub title: String,
    pub surface: Surface,
    pub vertical_reference: String,
    pub spacing: String,
    pub zoom: Option<u8>,
    pub tiles: u64,
    pub missing_cells: u64,
    pub download_bytes: Estimate<u64>,
    pub eligible: bool,
    pub reasons: Vec<String>,
}

/// Date-line support for typed, local selections. No world-spanning envelope
/// and no invented common grid. Each part passes normal plan validation.
pub fn split_degree_bounds(b: GeographicBounds) -> Result<Vec<GeographicBounds>, &'static str> {
    if b.is_valid() {
        return Ok(vec![b]);
    }
    let east = GeographicBounds { east: 180., ..b };
    let west = GeographicBounds { west: -180., ..b };
    if b.west <= b.east || !east.is_valid() || !west.is_valid() {
        return Err("use finite, nonempty bounds in −180…180 longitude and −90…90 latitude");
    }
    if east.degree_cells() + west.degree_cells() > crate::COPERNICUS_MAX_TILES {
        return Err(
            "this date-line crossing touches more than 16 degree cells. Choose a smaller area or plan each side of 180° separately",
        );
    }
    Ok(vec![east, west])
}

/// Offline planning allowance, not a measured compressed size or a guarantee.
/// Count intersected native blocks including GDAL's half-post edge shift and
/// the processing margin. Budget the uncompressed block plus alignment slop
/// at each end and one header interval per file. Add enforces the actual cap.
pub fn window_allowance(product: CopernicusProduct, cell: TileCell, area: GeographicBounds) -> u64 {
    let [width, height] = product.size(cell);
    let c = cell.bounds();
    let block = match product {
        CopernicusProduct::Glo30 => 1024u64,
        CopernicusProduct::Glo90 => 2048,
    };
    let blocks = |lo: f64, hi: f64, n: u32| {
        let n = f64::from(n);
        let begin = ((lo * n + 0.5).floor() - 2.).clamp(0., n) as u64;
        let end = ((hi * n + 0.5).ceil() + 2.).clamp(0., n) as u64;
        end.div_ceil(block).saturating_sub(begin / block)
    };
    let x = blocks(area.west - c.west, area.east - c.west, width);
    let y = blocks(c.north - area.north, c.north - area.south, height);
    crate::DOWNLOAD_CHUNK_BYTES + x * y * (4 * block * block + 2 * crate::DOWNLOAD_CHUNK_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn global_dem_date_line_and_native_block_allowance() {
        let b = GeographicBounds {
            west: 179.98,
            east: -179.98,
            south: 65.02,
            north: 65.03,
        };
        let parts = split_degree_bounds(b).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].east, 180.);
        assert_eq!(parts[1].west, -180.);
        for part in parts {
            let (cells, gaps) = CopernicusProduct::Glo30.index().tiles_for(&part);
            assert_eq!(cells.len(), 1);
            assert!(gaps.is_empty());
            assert_eq!(
                window_allowance(CopernicusProduct::Glo30, cells[0], part),
                19 * 262144
            );
            assert_eq!(
                window_allowance(CopernicusProduct::Glo90, cells[0], part),
                67 * 262144
            );
        }
        assert!(split_degree_bounds(GeographicBounds { west: 130., ..b }).is_err());
        assert!(split_degree_bounds(GeographicBounds { west: 180., ..b }).is_err());
    }
}
