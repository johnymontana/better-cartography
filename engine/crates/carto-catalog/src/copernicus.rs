//! Copernicus DEM (#353, #1155). The AWS GLO-30 and GLO-90 products have
//! different native grids and coverage. Each index is compacted offline from
//! its own published tileList.txt by scripts/catalog/copernicus_tile_index.py.
//! Unlisted cells include open ocean and gaps in publication. An unavailable
//! listed object fails acquisition, even when the surrounding cells have data.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use crate::CatalogError;
use crate::area::GeographicBounds;
use crate::catalog::Catalog;
use crate::descriptor::DatasetDescriptor;
use crate::provider::BundledProvider;

/// The provider id, the first segment of every Copernicus dataset id.
pub const COPERNICUS_PROVIDER_ID: &str = "copernicus";

/// Where the GLO-30 tiles are read from: `<base>/<name>/<name>.tif`.
pub const COPERNICUS_GLO30_BASE: &str = "https://copernicus-dem-30m.s3.amazonaws.com";

pub const COPERNICUS_GLO90_BASE: &str = "https://copernicus-dem-90m.s3.amazonaws.com";

/// Maximum listed tiles per Add. Body, scratch and request budgets also apply.
pub const COPERNICUS_MAX_TILES: u64 = 16;

/// The release the bundled index lists.
pub const COPERNICUS_INDEX_RELEASE: &str = "2021";

/// The bundled tile index, as embedded.
pub const COPERNICUS_TILE_INDEX: &str = include_str!("../assets/copernicus-glo30-tiles.txt");

/// The two public AWS COG layouts. The GLO-90 listing does not establish
/// a release year. Its live objects must be validated independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopernicusProduct {
    Glo30,
    Glo90,
}

impl CopernicusProduct {
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "copernicus.glo-30" => Some(Self::Glo30),
            "copernicus.glo-90" => Some(Self::Glo90),
            _ => None,
        }
    }

    pub fn release(self) -> &'static str {
        match self {
            Self::Glo30 => COPERNICUS_INDEX_RELEASE,
            Self::Glo90 => "unpinned",
        }
    }

    pub fn tile_name(self, cell: TileCell) -> String {
        let code = if self == Self::Glo30 { 10 } else { 30 };
        format!("Copernicus_DSM_COG_{code}_{}_DEM", cell.short_name())
    }

    pub fn tile_url(self, base: &str, cell: TileCell) -> String {
        let name = self.tile_name(cell);
        format!("{}/{name}/{name}.tif", base.trim_end_matches('/'))
    }

    /// Native pixel dimensions, with a point at the northwest degree corner.
    /// S50 has its midpoint at −49.5°, S51 at −50.5°.
    pub fn size(self, cell: TileCell) -> [u32; 2] {
        let width = match (2 * cell.lat + 1).unsigned_abs() / 2 {
            0..=49 => 3600,
            50..=59 => 2400,
            60..=69 => 1800,
            70..=79 => 1200,
            80..=84 => 720,
            _ => 360,
        };
        let divisor = if self == Self::Glo30 { 1 } else { 3 };
        [width / divisor, 3600 / divisor]
    }

    /// Distinct post spacings, not an equatorial nominal resolution.
    pub fn spacing(self, cells: &[TileCell]) -> String {
        let mut widths: Vec<_> = cells.iter().map(|&c| self.size(c)[0]).collect();
        widths.sort_unstable_by(|a, b| b.cmp(a));
        widths.dedup();
        let longitude = widths
            .iter()
            .map(|&w| format!("{}″", 3600. / f64::from(w)))
            .collect::<Vec<_>>()
            .join(", ");
        let latitude = if self == Self::Glo30 { 1 } else { 3 };
        format!("longitude {longitude} × latitude {latitude}″")
    }

    pub fn index(self) -> &'static Arc<CopernicusTileIndex> {
        match self {
            Self::Glo30 => CopernicusTileIndex::shared(),
            Self::Glo90 => {
                static INDEX: OnceLock<Arc<CopernicusTileIndex>> = OnceLock::new();
                INDEX.get_or_init(|| {
                    Arc::new(
                        CopernicusTileIndex::parse(include_str!(
                            "../assets/copernicus-glo90-tiles.txt"
                        ))
                        .expect("bundled GLO-90 index"),
                    )
                })
            }
        }
    }
}

/// A 1° cell by its lower-left (south-west) corner, in whole degrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileCell {
    pub lat: i32,
    pub lon: i32,
}

impl TileCell {
    /// The cell's lon/lat rectangle.
    pub fn bounds(&self) -> GeographicBounds {
        GeographicBounds {
            west: f64::from(self.lon),
            south: f64::from(self.lat),
            east: f64::from(self.lon + 1),
            north: f64::from(self.lat + 1),
        }
    }

    /// `N46_00_E007_00`: the part of the tile name that names the cell.
    pub fn short_name(&self) -> String {
        let ns = if self.lat < 0 { 'S' } else { 'N' };
        let ew = if self.lon < 0 { 'W' } else { 'E' };
        format!(
            "{ns}{:02}_00_{ew}{:03}_00",
            self.lat.unsigned_abs(),
            self.lon.unsigned_abs()
        )
    }
}

/// `Copernicus_DSM_COG_10_N46_00_E007_00_DEM` for the cell whose lower-left
/// corner is 46° N 7° E; the cell [-1, 0) is `S01` / `W001`.
pub fn copernicus_tile_name(cell: TileCell) -> String {
    CopernicusProduct::Glo30.tile_name(cell)
}

/// `{base}/{name}/{name}.tif`.
pub fn copernicus_tile_url(base: &str, cell: TileCell) -> String {
    CopernicusProduct::Glo30.tile_url(base, cell)
}

/// Which 1° cells have a tile of the chosen product.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CopernicusTileIndex {
    /// Per latitude, sorted inclusive longitude runs.
    rows: BTreeMap<i32, Vec<(i32, i32)>>,
    count: u64,
}

impl CopernicusTileIndex {
    /// The bundled index, parsed once per process. It is part of the build,
    /// so a malformed one is a build defect its tests catch.
    pub fn bundled() -> &'static CopernicusTileIndex {
        Self::shared()
    }

    /// The bundled index, shared.
    pub(crate) fn shared() -> &'static Arc<CopernicusTileIndex> {
        static BUNDLED: OnceLock<Arc<CopernicusTileIndex>> = OnceLock::new();
        BUNDLED.get_or_init(|| {
            Arc::new(
                CopernicusTileIndex::parse(COPERNICUS_TILE_INDEX)
                    .unwrap_or_else(|e| panic!("assets/copernicus-glo30-tiles.txt: {e}")),
            )
        })
    }

    /// Parse the index format: `#` comments, then `<lat> <lon>|<a>..<b>,…`.
    pub fn parse(text: &str) -> Result<CopernicusTileIndex, CatalogError> {
        let bad = |line: &str| CatalogError::InvalidRequest(format!("tile index line {line:?}"));
        let mut index = CopernicusTileIndex::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (lat, runs) = line.split_once(' ').ok_or_else(|| bad(line))?;
            let lat: i32 = lat.parse().map_err(|_| bad(line))?;
            if !(-90..90).contains(&lat) || index.rows.contains_key(&lat) {
                return Err(bad(line));
            }
            let mut row = Vec::new();
            for run in runs.split(',') {
                let (a, b) = match run.split_once("..") {
                    Some((a, b)) => (a.parse::<i32>(), b.parse::<i32>()),
                    None => (run.parse::<i32>(), run.parse::<i32>()),
                };
                let (Ok(a), Ok(b)) = (a, b) else {
                    return Err(bad(line));
                };
                let ordered = row.last().is_none_or(|&(_, last)| a > last + 1);
                if a > b || a < -180 || b > 179 || !ordered {
                    return Err(bad(line));
                }
                index.count += (b - a + 1) as u64;
                row.push((a, b));
            }
            index.rows.insert(lat, row);
        }
        Ok(index)
    }

    /// An index of exactly `cells` (tests: an ocean cell where the release
    /// has land).
    #[doc(hidden)]
    pub fn from_cells(cells: impl IntoIterator<Item = TileCell>) -> CopernicusTileIndex {
        let mut by_lat: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
        for c in cells {
            by_lat.entry(c.lat).or_default().push(c.lon);
        }
        let mut index = CopernicusTileIndex::default();
        for (lat, mut lons) in by_lat {
            lons.sort_unstable();
            lons.dedup();
            index.count += lons.len() as u64;
            let mut row: Vec<(i32, i32)> = Vec::new();
            for lon in lons {
                match row.last_mut() {
                    Some((_, last)) if *last + 1 == lon => *last = lon,
                    _ => row.push((lon, lon)),
                }
            }
            index.rows.insert(lat, row);
        }
        index
    }

    /// How many tiles the index lists.
    pub fn len(&self) -> u64 {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Whether the release has a tile for `cell`.
    pub fn contains(&self, cell: TileCell) -> bool {
        self.rows.get(&cell.lat).is_some_and(|row| {
            row.iter()
                .any(|&(west, east)| west <= cell.lon && cell.lon <= east)
        })
    }

    /// The 1° cells `bounds` touches, split into those with a tile and those
    /// without, each south to north, then west to east. A bound
    /// on a whole degree touches the cell on its inner side only, as
    /// [`GeographicBounds::degree_cells`] counts. Invalid bounds touch none.
    pub fn tiles_for(&self, bounds: &GeographicBounds) -> (Vec<TileCell>, Vec<TileCell>) {
        let (mut present, mut no_tile) = (Vec::new(), Vec::new());
        if !bounds.is_valid() {
            return (present, no_tile);
        }
        let span = |lo: f64, hi: f64, min: i32, max: i32| {
            let first = (lo.floor() as i32).clamp(min, max);
            let last = ((hi.ceil() as i32) - 1).clamp(first, max);
            first..=last
        };
        for lat in span(bounds.south, bounds.north, -90, 89) {
            for lon in span(bounds.west, bounds.east, -180, 179) {
                let cell = TileCell { lat, lon };
                if self.contains(cell) {
                    present.push(cell);
                } else {
                    no_tile.push(cell);
                }
            }
        }
        (present, no_tile)
    }
}

/// The bundled Copernicus provider with every tile read from
/// `<base_url>/<name>/<name>.tif` instead (`http://127.0.0.1:PORT`): tests
/// and `carto catalog add --copernicus-base-url` serve committed tiles from
/// a loopback server. Release, licence and elevation facts are kept; the
/// network disclosure names the base URL's host. Never a default.
pub fn copernicus_rebased(base_url: &str) -> Result<BundledProvider, CatalogError> {
    copernicus_rebased_index(base_url, None)
}

/// [`copernicus_rebased`] planning from `index` instead of the bundled one
/// (tests: a cell made ocean).
#[doc(hidden)]
pub fn copernicus_rebased_with_index(
    base_url: &str,
    index: CopernicusTileIndex,
) -> Result<BundledProvider, CatalogError> {
    copernicus_rebased_index(base_url, Some(Arc::new(index)))
}

fn copernicus_rebased_index(
    base_url: &str,
    index: Option<Arc<CopernicusTileIndex>>,
) -> Result<BundledProvider, CatalogError> {
    let base = base_url.trim_end_matches('/');
    let invalid = || {
        CatalogError::InvalidRequest(format!(
            "the Copernicus base URL {base_url:?} is not an http(s) URL without a query"
        ))
    };
    let (scheme, rest) = base.split_once("://").ok_or_else(invalid)?;
    let host = rest.split('/').next().unwrap_or_default();
    if !matches!(scheme, "http" | "https") || host.is_empty() || base.contains(['?', '#']) {
        return Err(invalid());
    }
    let descriptors: Vec<DatasetDescriptor> = Catalog::bundled()
        .descriptors()
        .filter(|d| d.provider_id == COPERNICUS_PROVIDER_ID)
        .cloned()
        .map(|mut d| {
            d.source_location = format!("{base}/");
            d.network.destination_host = host.to_string();
            d
        })
        .collect();
    let mut provider = BundledProvider::new(COPERNICUS_PROVIDER_ID.into(), descriptors)
        .ok_or_else(|| {
            CatalogError::InvalidRequest("no Copernicus provider in this build".into())
        })?;
    provider.set_tile_index(index);
    Ok(provider)
}

/// The rebased test endpoint or the product’s own AWS bucket.
pub fn copernicus_tile_base(descriptor: &DatasetDescriptor) -> String {
    let location = descriptor.source_location.trim_end_matches('/');
    if location.starts_with("http://") || location.starts_with("https://") {
        location.to_string()
    } else if descriptor.id == "copernicus.glo-90" {
        COPERNICUS_GLO90_BASE.to_string()
    } else {
        COPERNICUS_GLO30_BASE.to_string()
    }
}
