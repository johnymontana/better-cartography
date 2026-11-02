//! Qualified local dataset intake. A frozen collection is private to an
//! inspection or preparation and retains the exact bytes of its sidecars.
mod geojson;
mod gpkg;
mod inspect;
mod raster;
pub mod workbook;
pub use raster::*;
mod offline;
mod pam;
mod parquet;
mod refresh;
mod save_table;
pub use refresh::IntakeKeyChanges;
mod table;
pub mod tabular;
pub use inspect::*;
pub use table::*;
mod source;
pub use source::{FrozenIntake, FrozenMember, IntakeLimits};

use crate::DataError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IntakeFormat {
    GeoPackage,
    GeoJson,
    Shapefile,
    Csv,
    Tsv,
    Xlsx,
    GeoParquet,
    GeoTiff,
    WorldImage,
}

impl IntakeFormat {
    pub fn is_raster(self) -> bool {
        matches!(self, Self::GeoTiff | Self::WorldImage)
    }
    pub fn of(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "gpkg" => Some(Self::GeoPackage),
            "geojson" | "json" => Some(Self::GeoJson),
            "shp" => Some(Self::Shapefile),
            "csv" => Some(Self::Csv),
            "tsv" => Some(Self::Tsv),
            "xlsx" => Some(Self::Xlsx),
            "parquet" | "geoparquet" => Some(Self::GeoParquet),
            "tif" | "tiff" => Some(Self::GeoTiff),
            "png" | "jpg" | "jpeg" => Some(Self::WorldImage),
            _ => None,
        }
    }

    fn driver(self, path: &Path) -> &'static str {
        match self {
            Self::GeoPackage => "GPKG",
            Self::Xlsx => "SpreadsheetML",
            Self::GeoJson => "GeoJSON",
            Self::Shapefile => "ESRI Shapefile",
            Self::Csv | Self::Tsv => "CSV",
            Self::GeoParquet => "Parquet",
            Self::GeoTiff => "GTiff",
            Self::WorldImage
                if path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("png")) =>
            {
                "PNG"
            }
            Self::WorldImage => "JPEG",
        }
    }
}

fn problem(message: impl ToString) -> DataError {
    DataError::Other(message.to_string())
}

#[cfg(test)]
mod tests;
