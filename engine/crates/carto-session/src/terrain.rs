//! Read-only physical elevation access shared by native and command-line clients.
//!
//! Inspect and prepare outside the session lock. Prepared sources own immutable
//! metadata and staging leases; open the native provider on its execution worker.
//! None of these operations inserts a layer or changes document history. The
//! command integration commits a prepared snapshot separately.

pub use carto_data::terrain::{
    HeightStatistics, NativeElevationProvider, PreparedElevationSources, StatsMode,
    TerrainPrepareRequest, TerrainResolver, TerrainSourceInfo, TerrainSourceRequest,
    TerrainTileSelection, TerrainUrlResolver, inspect_elevation_source, prepare_elevation_sources,
};
pub use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainMemoryReservation, TerrainReadControl,
    TerrainReadError,
};
