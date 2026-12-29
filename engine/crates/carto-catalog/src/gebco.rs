//! One reviewed GEBCO edition. Variant and source-type choices are part of
//! the dataset id, so a paused job, recipe or saved layer cannot switch grids.
use crate::{Blocker, DatasetDescriptor, Estimate, Estimates, GeographicBounds};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const EDITION: &str = "GEBCO_2026";
pub const DOI: &str = "10.5285/4f68d5c7-45eb-f999-e063-7086abc036fa";
/// The published TID metadata omits the last character. Never match by prefix.
pub const TID_DOI: &str = "10.5285/4f68d5c7-45eb-f999-e063-7086abc036f";
pub const WARNING: &str = "Never use for navigation or safety at sea. Elevation sign does not establish a shoreline or water mask.";
pub const COLUMNS: u32 = 86_400;
pub const ROWS: u32 = 43_200;
pub const CELLS_PER_DEGREE: f64 = 240.;
pub const MISSING: i16 = -32767;
pub const MISSING_TID: i8 = 127;

/// Bounded extract in the published south-to-north storage order.
pub const SOLENT: Window = Window {
    col: 42_768,
    row: 33_768,
    width: 144,
    height: 8,
};
pub const SOLENT_ELEVATION: &[u8] = include_bytes!("../assets/gebco/ice-solent.i16le");
pub const SOLENT_SUB_ICE: &[u8] = include_bytes!("../assets/gebco/sub-solent.i16le");
pub const SOLENT_TID: &[u8] = include_bytes!("../assets/gebco/tid-solent.i8");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Variant {
    Surface,
    SubIce,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Product {
    pub variant: Variant,
    pub include_tid: bool,
}

impl Product {
    pub fn for_id(id: &str) -> Option<Self> {
        let (variant, include_tid) = match id {
            "gebco.2026-surface" => (Variant::Surface, false),
            "gebco.2026-surface-tid" => (Variant::Surface, true),
            "gebco.2026-sub-ice" => (Variant::SubIce, false),
            "gebco.2026-sub-ice-tid" => (Variant::SubIce, true),
            _ => return None,
        };
        Some(Self {
            variant,
            include_tid,
        })
    }

    pub fn archive_bytes(self) -> u64 {
        let elevation = match self.variant {
            Variant::Surface => 4_241_629_269,
            Variant::SubIce => 4_394_854_287,
        };
        elevation + if self.include_tid { 96_150_976 } else { 0 }
    }
}

/// Native pixel edges, measured east and north from (−180°, −90°).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename = "GebcoWindow")]
pub struct Window {
    pub col: u32,
    pub row: u32,
    pub width: u32,
    pub height: u32,
}

impl Window {
    pub fn covering(bounds: GeographicBounds) -> Option<Self> {
        if !bounds.is_valid() {
            return None;
        }
        // Avoid an extra row on edges expressed in decimal degrees. Do not
        // turn a very narrow valid rectangle into an empty window.
        fn span(a: f64, b: f64, origin: f64, n: u32) -> (u32, u32) {
            let start = (((a + origin) * CELLS_PER_DEGREE + 1e-9).floor() as u32).min(n - 1);
            let end = (((b + origin) * CELLS_PER_DEGREE - 1e-9).ceil() as u32).clamp(start + 1, n);
            (start, end - start)
        }
        let (col, width) = span(bounds.west, bounds.east, 180., COLUMNS);
        let (row, height) = span(bounds.south, bounds.north, 90., ROWS);
        Some(Self {
            col,
            row,
            width,
            height,
        })
    }

    pub fn bounds(self) -> GeographicBounds {
        GeographicBounds {
            west: f64::from(self.col) / CELLS_PER_DEGREE - 180.,
            east: (f64::from(self.col) + f64::from(self.width)) / CELLS_PER_DEGREE - 180.,
            south: f64::from(self.row) / CELLS_PER_DEGREE - 90.,
            north: (f64::from(self.row) + f64::from(self.height)) / CELLS_PER_DEGREE - 90.,
        }
    }
    pub fn cells(self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
    pub fn supported(self) -> bool {
        (1..=8192).contains(&self.width)
            && (1..=1024).contains(&self.height)
            && self.col <= COLUMNS - self.width
            && self.row <= ROWS - self.height
            && self.cells() <= 1_048_576
    }
    pub fn cached(self) -> bool {
        self.supported()
            && self.col >= SOLENT.col
            && self.row >= SOLENT.row
            && self.col + self.width <= SOLENT.col + SOLENT.width
            && self.row + self.height <= SOLENT.row + SOLENT.height
    }

    /// One header, two requested coordinate arrays and four boundary centres
    /// per source. Each complete sample row fits in a single 256 KiB interval.
    pub fn transfer(self, product: Product) -> (u64, u64) {
        if self.cached() {
            return (0, 0);
        }
        let tid = u64::from(product.include_tid);
        let axes = 8 * (u64::from(self.width) + u64::from(self.height) + 4);
        let headers = 21_596 + tid * 6_940;
        (
            (1 + tid) * (7 + u64::from(self.height)),
            headers + (1 + tid) * axes + (2 + tid) * self.cells(),
        )
    }

    /// Uncompressed Int16 bands plus a conservative allowance for GeoTIFF
    /// keys, strip directories and metadata. No world-sized scratch file.
    pub fn staging_bytes(self, product: Product) -> u64 {
        2 * self.cells() * (1 + u64::from(product.include_tid)) + 64 * 1024
    }
}

pub(crate) fn estimate(d: &DatasetDescriptor, bounds: GeographicBounds) -> Estimates {
    let (Some(w), Some(p)) = (Window::covering(bounds), Product::for_id(&d.id)) else {
        return Estimates::unknown("No reviewed GEBCO window");
    };
    let (requests, bytes) = w.transfer(p);
    let scratch = w.staging_bytes(p);
    let origin = if w.cached() {
        "Bundled Solent cells, no network"
    } else {
        "Conditional NetCDF ranges including headers and axes, before retries"
    };
    Estimates {
        area_km2: None,
        tiles: None,
        features: Estimate::unknown(format!(
            "{} × {} cells on the 15 arc-second grid",
            w.width, w.height
        )),
        download_bytes: Estimate::known_with(
            bytes,
            format!(
                "{origin}. No fallback to the {}-byte GeoTIFF archive download.",
                p.archive_bytes()
            ),
        ),
        requests: Estimate::known_with(requests, origin),
        disk_bytes: Estimate::known_with(
            scratch,
            format!(
                "Upper bound for one native GeoTIFF. Allow {} additional bytes for staging and checked ranges.",
                scratch + bytes
            ),
        ),
    }
}

pub(crate) fn blockers(d: &DatasetDescriptor, bounds: GeographicBounds) -> Vec<Blocker> {
    if Product::for_id(&d.id).is_none()
        || d.release.id != EDITION
        || !Window::covering(bounds).is_some_and(Window::supported)
    {
        vec![Blocker::AreaUnsupported {
            reason: "Choose a GEBCO 2026 window up to 8,192 columns, 1,024 rows and 1,048,576 cells. No archive or WMS fallback.".into(),
        }]
    } else {
        Vec::new()
    }
}

/// Report only the complete native window. No file path, source URL,
/// project-authored text, selected coordinates or inference from height sign.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GebcoEvidence {
    pub edition: Option<String>,
    pub variant: Option<Variant>,
    pub matched: bool,
    pub cells: u64,
    pub missing_elevations: u64,
    pub source_types: Vec<SourceTypeCount>,
    pub interpretation: String,
    pub warning: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceTypeCount {
    pub code: Option<i8>,
    pub label: String,
    pub category: String,
    pub cells: u64,
}

fn category(code: i16, cells: u64) -> SourceTypeCount {
    let label = match code {
        0 => "Land",
        10 => "Singlebeam",
        11 => "Multibeam",
        12 => "Seismic",
        13 => "Isolated sounding",
        14 => "ENC sounding",
        15 => "Bathymetric lidar",
        16 => "Optical light sensor",
        17 => "Combination of direct methods",
        40 => "Satellite gravity prediction",
        41 => "Algorithmic interpolation",
        42 => "Chart contours",
        43 => "ENC contours",
        44 => "Multiple sources with gravity-guided interpolation",
        45 => "Airborne gravity prediction",
        46 => "Grounded iceberg draft estimate",
        47 => "Grounded Argo float",
        48 => "Animal-borne logger",
        70 => "Mixed pre-generated grid",
        71 => "Unknown source",
        72 => "Steering point",
        MISSING => "No source type",
        _ => "Unrecognised source type",
    };
    let category = match code {
        0 => "land",
        10..=17 => "direct",
        40..=48 => "indirect",
        70 => "mixed",
        72 => "constraint",
        _ => "unknown",
    };
    SourceTypeCount {
        code: i8::try_from(code).ok(),
        label: label.into(),
        category: category.into(),
        cells,
    }
}

impl GebcoEvidence {
    pub fn unknown() -> Self {
        Self {
            edition: None,
            variant: None,
            matched: false,
            cells: 0,
            missing_elevations: 0,
            source_types: vec![],
            interpretation: "Unknown. No verified GEBCO elevation window with matching source types is available for this layer.".into(),
            warning: WARNING.into(),
        }
    }

    /// Summarise a window only after verifying the managed file and source
    /// identity. Missing elevations cannot support measured-depth claims.
    pub fn from_verified(product: Product, heights: &[i16], codes: Option<&[i16]>) -> Self {
        let mut report = Self {
            edition: Some(EDITION.into()),
            variant: Some(product.variant),
            cells: heights.len() as u64,
            missing_elevations: heights.iter().filter(|v| **v == MISSING).count() as u64,
            ..Self::unknown()
        };
        let Some(tid) =
            codes.filter(|v| product.include_tid && v.len() == heights.len() && !v.is_empty())
        else {
            return report;
        };
        let mut histogram = std::collections::BTreeMap::new();
        for (&metres, &code) in heights.iter().zip(tid) {
            if metres != MISSING {
                *histogram.entry(code).or_default() += 1u64;
            }
        }
        report.source_types = histogram
            .into_iter()
            .map(|(code, n)| category(code, n))
            .collect();
        report.matched = true;
        report.interpretation = "Counts cover the imported window, excluding missing elevations. Only TID 10–17 identify direct source methods. This compilation cannot certify an individual depth or measured sub-ice bed. Land, missing and unrecognised codes give no depth evidence.".into();
        report
    }
}
