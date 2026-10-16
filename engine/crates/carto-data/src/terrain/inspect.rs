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

/// Validate actual source descriptors with the acquisition parser and no network
/// authority. Recorded dependency manifests are not authority for current linked
/// VRT contents. Traversal inherits acquisition's XML size/depth/member limits,
/// rejects unsupported GDAL constructs and checks ordinary TIFF scratch bounds.
/// This does not verify recorded source revisions; explicit source verification
/// and worker reopening still perform that separate integrity check.
pub fn validate_local_elevation_sources(
    sources: &[carto_core::terrain::TerrainSource],
    package_dir: Option<std::path::PathBuf>,
    control: &TerrainReadControl,
) -> Result<()> {
    control.check_cancelled()?;
    if sources.is_empty() || sources.len() > 256 {
        return Err(invalid(
            "validate between 1 and 256 ordered elevation sources",
        ));
    }
    // Fail remote roots without resolving credentials, enumerating tile coverage
    // or opening even a local descriptor.
    if sources.iter().any(|source| {
        matches!(
            source.location,
            TerrainLocation::Https { .. } | TerrainLocation::TerrainTiles { .. }
        )
    }) {
        return Err(carto_terrain::TerrainReadError::NetworkRequired);
    }
    let resolver = TerrainResolver::local_only(package_dir);
    let staging = tempfile::Builder::new()
        .prefix("carto-terrain-local-check-")
        .tempdir()
        .map_err(|_| invalid("could not create local source validation staging"))?;
    for source in sources {
        control.check_cancelled()?;
        // Check local descriptor structure, without hashing an entire managed DEM
        // merely to decide whether this operation requires network authority.
        let path = acquire::local_path(&source.location, &resolver)?;
        let request = TerrainSourceRequest {
            location: TerrainLocation::LinkedFile {
                path: path.to_string_lossy().into_owned(),
            },
            band: source.band.band,
            horizontal_crs: source.horizontal_crs.clone(),
            vertical_unit: Some(source.band.vertical_unit),
            provenance: source.provenance.clone(),
            expected_revision: None,
            tile_selection: None,
        };
        let acquired = acquire::acquire(&request, &resolver, staging.path(), false, control)?;
        acquired.check()?;
    }
    control.check_cancelled()
}
