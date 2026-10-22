//! Strict physical elevation sources. Imagery continues to use `RasterReader`.
//!
//! Preparation owns immutable source identities and bounded staging leases;
//! native datasets and horizontal transforms are opened on their execution worker.
mod acquire;
mod dependency;
pub use dependency::{TerrainInputIdentity, TerrainRestoreFailure};
mod bounds;
pub use bounds::processing_grid_extent;
mod display;
pub use display::TerrainDisplayTransform;
mod grid;
mod http;
pub use grid::fit_processing_grid;
mod inspect;
mod native;
mod projection;
mod provider;
mod range_vsi;
mod terrain_png;
pub use bounds::{horizontal_crs_label, same_horizontal_crs};
pub use terrain_png::{
    TerrariumMosaic, TerrariumTile, decode_terrain_tile, decode_terrarium_tile,
    write_terrarium_mosaic,
};
mod util;
pub mod vector_masks;

use std::path::PathBuf;
use std::sync::Arc;

use carto_core::Crs;
use carto_core::terrain::{
    ProcessingGrid, SourceRevision, TerrainLocation, TerrainPreprocessing, TerrainProvenance,
    TerrainSource, VerticalUnit,
};
use carto_terrain::{TerrainReadControl, TerrainReadError};
use serde::{Deserialize, Serialize};

pub use inspect::{inspect_elevation_source, validate_local_elevation_sources};
pub use provider::{
    NativeElevationProvider, PreparedElevationSources, prepare_elevation_sources,
    reopen_elevation_sources, reopen_elevation_sources_detailed,
};

/// Explicit inclusive XYZ coverage. A global template is never an implicit scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerrainTileSelection {
    pub zoom: u8,
    pub min_x: u32,
    pub min_y: u32,
    pub max_x: u32,
    pub max_y: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainSourceRequest {
    pub location: TerrainLocation,
    /// One-based numeric band. Packed terrain encodings ignore this scalar
    /// selection and require 1; their RGB channels are a single height sample.
    pub band: u32,
    pub horizontal_crs: Option<Crs>,
    pub vertical_unit: Option<VerticalUnit>,
    #[serde(default)]
    pub provenance: TerrainProvenance,
    pub expected_revision: Option<SourceRevision>,
    pub tile_selection: Option<TerrainTileSelection>,
}
impl TerrainSourceRequest {
    pub fn linked(path: impl Into<String>) -> Self {
        Self {
            location: TerrainLocation::LinkedFile { path: path.into() },
            band: 1,
            horizontal_crs: None,
            vertical_unit: None,
            provenance: TerrainProvenance::default(),
            expected_revision: None,
            tile_selection: None,
        }
    }
}

/// Ephemeral credentials/URL signatures belong here, never in serializable info.
/// The resolver may map a durable HTTPS source to a local test HTTP server.
pub type TerrainUrlResolver =
    dyn Fn(&str) -> std::result::Result<String, TerrainReadError> + Send + Sync;
#[derive(Clone, Default)]
pub struct TerrainResolver {
    pub package_dir: Option<PathBuf>,
    pub url_resolver: Option<Arc<TerrainUrlResolver>>,
}

impl TerrainResolver {
    /// Restrict acquisition, including every nested VRT member, to local files.
    /// Keep this resolver through worker preparation; a preflight alone cannot
    /// authorize the later contents of a linked descriptor.
    pub fn local_only(package_dir: Option<PathBuf>) -> Self {
        Self {
            package_dir,
            url_resolver: Some(Arc::new(|_| Err(TerrainReadError::NetworkRequired))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum StatsMode {
    None,
    Sampled { max_samples: u32 },
    Full,
}
impl Default for StatsMode {
    fn default() -> Self {
        Self::Sampled { max_samples: 1024 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeightStatistics {
    pub mode: StatsMode,
    /// Number of native positions actually visited, including missing samples.
    pub sampled_positions: u64,
    pub valid_samples: u64,
    pub minimum_metres: Option<f64>,
    pub maximum_metres: Option<f64>,
    pub mean_metres: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainSourceInfo {
    /// Inspection can have unresolved CRS/units and no prepared identity. Only
    /// successful preparation establishes an executable immutable snapshot.
    pub source: TerrainSource,
    pub driver: String,
    pub raw_unit: String,
    pub statistics: Option<HeightStatistics>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainPrepareRequest {
    pub sources: Vec<TerrainSourceRequest>,
    pub grid: ProcessingGrid,
    pub preprocessing: TerrainPreprocessing,
}

pub(crate) type Result<T> = std::result::Result<T, TerrainReadError>;

pub(crate) fn invalid(message: impl Into<String>) -> TerrainReadError {
    TerrainReadError::InvalidSource(message.into())
}

/// Validate a size before allocation, including platforms with smaller usize.
pub(crate) fn checked_len(
    width: u64,
    height: u64,
    bytes: u64,
    control: &TerrainReadControl,
) -> Result<usize> {
    let count = width
        .checked_mul(height)
        .ok_or_else(|| invalid("terrain dimensions overflow"))?;
    let total = count
        .checked_mul(bytes)
        .ok_or_else(|| invalid("terrain byte count overflows"))?;
    control.check_bytes(total)?;
    usize::try_from(count).map_err(|_| invalid("terrain window is not addressable"))
}

/// Reserve caller-accounted buffers fallibly; allocation pressure is a job
/// failure, never a validity mask change or a process abort.
pub(crate) fn buffer<T>(count: usize) -> Result<Vec<T>> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(count)
        .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
    Ok(result)
}
pub(crate) fn filled_buffer<T: Clone>(count: usize, value: T) -> Result<Vec<T>> {
    let mut result = buffer(count)?;
    result.resize(count, value);
    Ok(result)
}
