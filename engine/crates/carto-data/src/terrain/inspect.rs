use super::{
    Result, StatsMode, TerrainResolver, TerrainSourceInfo, TerrainSourceRequest, acquire, invalid,
    native::NativeRaster,
};
use carto_core::terrain::{TerrainLocation, TerrainSampleType, VerticalUnit};
use carto_terrain::TerrainReadControl;

/// Default stats read deterministic native positions, never coarse cubic pixels.
/// Missing unit metadata produces warnings and no misleading metre statistics.
pub fn inspect_elevation_source(
    request: &TerrainSourceRequest,
    resolver: &TerrainResolver,
    statistics: StatsMode,
    control: &TerrainReadControl,
) -> Result<TerrainSourceInfo> {
    control.check_cancelled()?;
    let staging = tempfile::Builder::new()
        .prefix("carto-terrain-inspect-")
        .tempdir()
        .map_err(|_| invalid("could not create terrain inspection staging"))?;
    let acquired = acquire::acquire(request, resolver, staging.path(), false, control)?;
    let mut effective = request.clone();
    if matches!(request.location, TerrainLocation::TerrainTiles { .. }) {
        effective.vertical_unit = Some(VerticalUnit::Metres);
    }
    let mut native = NativeRaster::open(
        &acquired.path,
        acquired.root_remote(),
        &effective,
        acquired.native_scratch_bytes,
        control,
    )?;
    let stats = native.statistics(statistics);
    acquired.check()?;
    native.info.statistics = stats?;
    if matches!(request.location, TerrainLocation::TerrainTiles { .. }) {
        native.info.source.band.sample_type = Some(TerrainSampleType::PackedRgb);
        native.info.source.band.nodata = carto_core::terrain::TerrainNodata::None;
    }
    // Inspection reports observed origin identity but never a prepared manifest.
    native.info.source.revision = acquired.revision.clone();
    acquired.check()?;
    control.check_cancelled()?;
    Ok(native.info.clone())
}
