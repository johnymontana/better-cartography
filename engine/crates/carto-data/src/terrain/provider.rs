use super::{Result, TerrainPrepareRequest, TerrainResolver, TerrainSourceInfo, acquire, invalid};
use super::{
    acquire::AcquiredSource,
    native::NativeRaster,
    projection::{self, Projection},
};
use carto_core::terrain::{
    GridWindow, ManagedTerrainFile, PreparedTerrainSource, ProcessingGrid,
    TerrainDependencyManifest, TerrainDependencyState, TerrainLocation, TerrainPreprocessing,
    TerrainResampling, TerrainSampleType, TerrainSource, TerrainTile, TerrainValues, VerticalUnit,
};
use carto_terrain::sampling::FootprintCubicSampler;
use carto_terrain::{BudgetedTerrainTile, ElevationProvider, TerrainReadControl, TerrainReadError};
use std::{fs, path::Path, sync::Arc};

/// Session manifests persist canonical local paths. A VRT may still spell
/// its child through a directory alias; the acquired SHA-256 and the
/// retained stamps on both paths bind the read to the same physical member.
fn same_member_location(actual: &TerrainLocation, recorded: &TerrainLocation) -> bool {
    actual == recorded
        || matches!((actual, recorded),
        (TerrainLocation::LinkedFile { path }, TerrainLocation::LinkedFile { path: expected })
            if fs::canonicalize(path).ok().as_deref() == Some(Path::new(expected)))
}

/// Immutable plain metadata and staging leases; no native handles cross threads.
#[derive(Clone)]
pub struct PreparedElevationSources {
    infos: Arc<Vec<TerrainSourceInfo>>,
    manifests: Arc<Vec<TerrainDependencyManifest>>,
    sources: Arc<Vec<AcquiredSource>>,
    staging: Arc<tempfile::TempDir>,
    grid: ProcessingGrid,
    preprocessing: TerrainPreprocessing,
    // Restored manifest/source metadata has a lifetime independent of its
    // bounded read buffer. Keep that accounting while any snapshot retains it.
    _restored_metadata: Arc<Vec<carto_terrain::TerrainMemoryReservation>>,
}
impl std::fmt::Debug for PreparedElevationSources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedElevationSources")
            .field("sources", &self.infos)
            .field("grid", &self.grid)
            .finish_non_exhaustive()
    }
}
impl PreparedElevationSources {
    pub fn sources(&self) -> &[TerrainSourceInfo] {
        &self.infos
    }
    /// Recheck the file identities captured alongside the verified hashes,
    /// including the root and every nested VRT member, without opening GDAL.
    pub fn check_source_revisions(&self, control: &TerrainReadControl) -> Result<()> {
        for source in self.sources.iter() {
            control.check_cancelled()?;
            source.check()?;
        }
        Ok(())
    }
    pub fn manifests(&self) -> &[TerrainDependencyManifest] {
        &self.manifests
    }
    pub fn staging_root(&self) -> &Path {
        self.staging.path()
    }
    /// A verified acquired file retained by this preparation, without copying
    /// raster bytes into the document's in-memory marker assets.
    pub fn managed_file_path(&self, file: &ManagedTerrainFile) -> Option<std::path::PathBuf> {
        file.validate().ok()?;
        std::iter::once(self.staging.path().join(&file.path))
            .chain((0..self.sources.len()).map(|i| {
                self.staging
                    .path()
                    .join(format!("source-{i}"))
                    .join(&file.path)
            }))
            .find(|p| p.is_file())
    }
    pub fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
    pub fn preprocessing(&self) -> &TerrainPreprocessing {
        &self.preprocessing
    }
}
pub fn prepare_elevation_sources(
    request: &TerrainPrepareRequest,
    resolver: &TerrainResolver,
    control: &TerrainReadControl,
) -> Result<PreparedElevationSources> {
    control.check_cancelled()?;
    projection::validate_grid(&request.grid)?;
    request
        .preprocessing
        .validate()
        .map_err(|e| TerrainReadError::InvalidConfiguration(e.to_string()))?;
    if request.sources.is_empty() || request.sources.len() > 256 {
        return Err(invalid(
            "prepare between 1 and 256 ordered elevation sources",
        ));
    }
    let staging = Arc::new(
        tempfile::Builder::new()
            .prefix("carto-terrain-prepared-")
            .tempdir()
            .map_err(|_| invalid("cannot create terrain preparation staging"))?,
    );
    fs::create_dir_all(staging.path().join("assets/terrain"))
        .map_err(|_| invalid("cannot create managed terrain staging"))?;
    let mut result = PreparedElevationSources {
        infos: Arc::new(Vec::new()),
        manifests: Arc::new(Vec::new()),
        sources: Arc::new(Vec::new()),
        staging,
        grid: request.grid.clone(),
        preprocessing: request.preprocessing.clone(),
        _restored_metadata: Arc::new(Vec::new()),
    };
    for (index, specification) in request.sources.iter().enumerate() {
        control.check_cancelled()?;
        let source_stage = result.staging.path().join(format!("source-{index}"));
        fs::create_dir(&source_stage)
            .map_err(|_| TerrainReadError::Io("cannot create source staging".into()))?;
        let acquired = acquire::acquire(specification, resolver, &source_stage, true, control)?;
        let mut effective = specification.clone();
        let packed = matches!(effective.location, TerrainLocation::TerrainTiles { .. });
        if packed {
            effective.vertical_unit = Some(VerticalUnit::Metres);
        }
        let native = NativeRaster::open(
            &acquired.path,
            acquired.root_remote(),
            &effective,
            acquired.native_scratch_bytes,
            control,
        )?;
        let mut info = native.info.clone();
        drop(native);
        if info.source.band.vertical_unit == VerticalUnit::Unknown {
            return Err(invalid(
                "source vertical unit is unknown; approve it explicitly before preparation",
            ));
        }
        let original = info.source.horizontal_crs.as_ref().ok_or_else(|| {
            invalid("source CRS is unknown; approve it explicitly before preparation")
        })?;
        let horizontal = projection::horizontal(original)?;
        if gdal::spatial_ref::SpatialRef::from_definition(&original.to_auth_string())
            .is_ok_and(|s| s.is_compound() || s.is_vertical())
        {
            info.warnings.push("Only horizontal coordinates are transformed; no vertical datum correction is applied.".into());
        }
        info.source.horizontal_crs = Some(horizontal.clone());
        let affine = info
            .source
            .geo_transform
            .ok_or_else(|| invalid("source lacks affine georeferencing"))?;
        let operation = projection::resolve_raster(&request.grid, &horizontal, affine, control)?;
        let transform = Projection::open(&operation, affine, control)?;
        for y in [
            0,
            (request.grid.height / 2) as i64,
            request.grid.height as i64 - 1,
        ] {
            for x in [
                0,
                (request.grid.width / 2) as i64,
                request.grid.width as i64 - 1,
            ] {
                transform.footprint(&request.grid, x, y)?;
            }
        }
        let revision = acquired
            .revision
            .clone()
            .ok_or_else(|| invalid("prepared source has no immutable revision"))?;
        info.source.revision = Some(revision.clone());
        if packed {
            info.source.band.sample_type = Some(TerrainSampleType::PackedRgb);
            info.source.band.nodata = carto_core::terrain::TerrainNodata::None;
        }
        let manifest = TerrainDependencyManifest {
            version: 1,
            source_id: info.source.id,
            root_revision: revision,
            members: acquired.members.as_ref().clone(),
        };
        manifest.validate().map_err(|e| invalid(e.to_string()))?;
        let manifest_bytes = acquire::encoded_size(&manifest, 16 * 1024 * 1024)?;
        let _manifest_memory = control.reserve_bytes(manifest_bytes)?;
        let mut encoded = super::buffer(manifest_bytes as usize)?;
        serde_json::to_writer(&mut encoded, &manifest)
            .map_err(|_| invalid("cannot serialize terrain dependency manifest"))?;
        let hash = acquire::sha_bytes(&encoded);
        let relative = format!("assets/terrain/{hash}.json");
        fs::write(result.staging.path().join(&relative), &encoded)
            .map_err(|_| invalid("cannot publish terrain manifest"))?;
        let file = ManagedTerrainFile {
            path: relative,
            sha256: hash,
            bytes: encoded.len() as u64,
        };
        info.source.preparation = Some(PreparedTerrainSource {
            dependency_manifest: file.clone(),
            horizontal_operation: operation,
            acquisition_zoom: specification.tile_selection.map(|s| s.zoom),
        });
        let mut inventory = vec![file];
        if let TerrainLocation::Managed { file } = &info.source.location {
            inventory.push(file.clone());
        }
        for resource in &info
            .source
            .preparation
            .as_ref()
            .expect("prepared source")
            .horizontal_operation
            .grids
        {
            if let Some(file) = &resource.managed_file {
                inventory.push(file.clone());
            }
        }
        info.source
            .validate_prepared(&request.grid, &inventory)
            .map_err(|errors| {
                invalid(
                    errors
                        .into_iter()
                        .map(|e| e.to_string())
                        .collect::<Vec<_>>()
                        .join("; "),
                )
            })?;
        acquired.check()?;
        for remote in &acquired.remotes {
            remote.clear_cache();
        }
        Arc::get_mut(&mut result.infos)
            .expect("unique preparation")
            .push(info);
        Arc::get_mut(&mut result.manifests)
            .expect("unique preparation")
            .push(manifest);
        Arc::get_mut(&mut result.sources)
            .expect("unique preparation")
            .push(acquired);
    }
    control.check_cancelled()?;
    Ok(result)
}
/// Restore a previously prepared document without choosing a new operation or
/// source revision. Stored dependency order/identities must match exactly.
pub fn reopen_elevation_sources(
    sources: &[TerrainSource],
    grid: &ProcessingGrid,
    preprocessing: &TerrainPreprocessing,
    resolver: &TerrainResolver,
    control: &TerrainReadControl,
) -> Result<PreparedElevationSources> {
    reopen_elevation_sources_detailed(sources, grid, preprocessing, resolver, control)
        .map_err(|failure| failure.error)
}
/// The same restoration work, with runtime-only evidence for an invalid shared
/// dependency. Cancellation, resource pressure and operational errors carry no identity.
pub fn reopen_elevation_sources_detailed(
    sources: &[TerrainSource],
    grid: &ProcessingGrid,
    preprocessing: &TerrainPreprocessing,
    resolver: &TerrainResolver,
    control: &TerrainReadControl,
) -> std::result::Result<PreparedElevationSources, Box<super::TerrainRestoreFailure>> {
    let mut dependency = None;
    let result = reopen_elevation_sources_observed(
        sources,
        grid,
        preprocessing,
        resolver,
        control,
        &mut dependency,
    );
    result.map_err(|error| Box::new(super::TerrainRestoreFailure { error, dependency }))
}
fn reopen_elevation_sources_observed(
    sources: &[TerrainSource],
    grid: &ProcessingGrid,
    preprocessing: &TerrainPreprocessing,
    resolver: &TerrainResolver,
    control: &TerrainReadControl,
    failure: &mut Option<super::TerrainInputIdentity>,
) -> Result<PreparedElevationSources> {
    if sources.is_empty() || sources.len() > 256 {
        return Err(invalid("restore between 1 and 256 terrain sources"));
    }
    // The recorded resources must be checked before native CRS parsing. A
    // missing proj.db must not become a generic invalid-CRS diagnosis. This
    // moves the existing reopen operation, without adding another hash pass.
    for source in sources {
        control.check_cancelled()?;
        let preparation = source
            .preparation
            .as_ref()
            .ok_or_else(|| invalid("terrain source has no prepared operation"))?;
        drop(
            Projection::open_detailed(
                &preparation.horizontal_operation,
                source
                    .geo_transform
                    .ok_or_else(|| invalid("source affine missing"))?,
                control,
            )
            .map_err(|error| {
                *failure = error.dependency;
                error.error
            })?,
        );
    }
    projection::validate_grid(grid)?;
    preprocessing
        .validate()
        .map_err(|e| invalid(e.to_string()))?;
    let staging = Arc::new(
        tempfile::Builder::new()
            .prefix("carto-terrain-restored-")
            .tempdir()
            .map_err(|_| TerrainReadError::Io("cannot create terrain staging".into()))?,
    );
    let mut infos = Vec::new();
    let mut manifests = Vec::new();
    let mut acquired_sources = Vec::new();
    let mut restored_metadata = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        control.check_cancelled()?;
        let restored = (|| -> Result<()> {
            let preparation = source
                .preparation
                .as_ref()
                .ok_or_else(|| invalid("terrain source has no prepared operation"))?;
            let path = acquire::local_path(
                &TerrainLocation::Managed {
                    file: preparation.dependency_manifest.clone(),
                },
                resolver,
            )
            .inspect_err(|error| {
                *failure = super::TerrainRestoreFailure::at(
                    error.clone(),
                    super::TerrainInputIdentity::ManagedFile(
                        preparation.dependency_manifest.clone(),
                    ),
                )
                .dependency;
            })?;
            if preparation.dependency_manifest.bytes > 16 * 1024 * 1024 {
                return Err(invalid("terrain manifest exceeds 16 MiB"));
            }
            let source_bytes = acquire::encoded_size(source, 1024 * 1024)?;
            restored_metadata.push(control.reserve_bytes(
                preparation.dependency_manifest.bytes.saturating_mul(8) + source_bytes * 4,
            )?);
            let bytes = acquire::read_pinned_file(&path, &preparation.dependency_manifest, control)
                .inspect_err(|error| {
                    *failure = super::TerrainRestoreFailure::at(
                        error.clone(),
                        super::TerrainInputIdentity::ManagedFile(
                            preparation.dependency_manifest.clone(),
                        ),
                    )
                    .dependency;
                })?;
            let manifest: TerrainDependencyManifest = serde_json::from_slice(&bytes)
                .map_err(|_| invalid("invalid terrain dependency manifest"))?;
            manifest.validate().map_err(|e| invalid(e.to_string()))?;
            if manifest.source_id != source.id
                || Some(&manifest.root_revision) != source.revision.as_ref()
            {
                return Err(invalid(
                    "terrain manifest belongs to another source revision",
                ));
            }
            let mut inventory = vec![preparation.dependency_manifest.clone()];
            if let TerrainLocation::Managed { file } = &source.location {
                inventory.push(file.clone());
            }
            for member in &manifest.members {
                if let TerrainDependencyState::Present {
                    managed_file: Some(file),
                    ..
                } = &member.state
                {
                    inventory.push(file.clone());
                }
                if let TerrainLocation::Managed { file } = &member.location {
                    inventory.push(file.clone());
                }
            }
            inventory.extend(
                preparation
                    .horizontal_operation
                    .grids
                    .iter()
                    .filter_map(|r| r.managed_file.clone()),
            );
            inventory.sort_by(|a, b| a.path.cmp(&b.path));
            inventory.dedup();
            source
                .validate_prepared(grid, &inventory)
                .map_err(|errors| {
                    invalid(
                        errors
                            .into_iter()
                            .map(|e| e.to_string())
                            .collect::<Vec<_>>()
                            .join("; "),
                    )
                })?;
            let tile_selection = if matches!(source.location, TerrainLocation::TerrainTiles { .. })
            {
                let mut tiles = manifest.members.iter().filter_map(|m| m.tile);
                let first = tiles
                    .next()
                    .ok_or_else(|| invalid("terrain tile manifest has no coverage"))?;
                let mut bounds = super::TerrainTileSelection {
                    zoom: first.zoom,
                    min_x: first.x,
                    max_x: first.x,
                    min_y: first.y,
                    max_y: first.y,
                };
                for tile in tiles {
                    if tile.zoom != bounds.zoom {
                        return Err(invalid("terrain tile manifest has mixed zooms"));
                    }
                    bounds.min_x = bounds.min_x.min(tile.x);
                    bounds.max_x = bounds.max_x.max(tile.x);
                    bounds.min_y = bounds.min_y.min(tile.y);
                    bounds.max_y = bounds.max_y.max(tile.y);
                }
                Some(bounds)
            } else {
                None
            };
            let request = super::TerrainSourceRequest {
                location: source.location.clone(),
                band: source.band.band,
                horizontal_crs: source.horizontal_crs.clone(),
                vertical_unit: Some(source.band.vertical_unit),
                provenance: source.provenance.clone(),
                expected_revision: source.revision.clone(),
                tile_selection,
            };
            let source_stage = staging.path().join(format!("source-{index}"));
            fs::create_dir(&source_stage)
                .map_err(|_| TerrainReadError::Io("cannot create source staging".into()))?;
            let acquired = if tile_selection.is_some() {
                super::terrain_png::acquire_tiles_pinned(
                    &request,
                    resolver,
                    &source_stage,
                    control,
                    Some(&manifest),
                )?
            } else {
                acquire::acquire_detailed(&request, resolver, &source_stage, true, control)
                    .map_err(|error| {
                        if let Some(member) = error.member.as_ref().and_then(|failed| {
                            // A changed nested VRT can reuse a traversal key for
                            // a different child. Only the actual failed location
                            // can establish which recorded input is invalid.
                            manifest.members.iter().find(|member| {
                                member.key == failed.key && member.location == failed.location
                            })
                        }) && let TerrainDependencyState::Present { revision, .. } =
                            &member.state
                        {
                            *failure =
                                super::TerrainInputIdentity::local(&member.location, revision);
                        }
                        error.error
                    })?
            };
            let same = acquired.members.len() == manifest.members.len()
                && acquired
                    .members
                    .iter()
                    .zip(&manifest.members)
                    .all(|(a, b)| {
                        let state = match (&a.state, &b.state) {
                            (
                                TerrainDependencyState::Present { revision: a, .. },
                                TerrainDependencyState::Present { revision: b, .. },
                            ) => a == b,
                            (a, b) => a == b,
                        };
                        a.key == b.key
                            && a.parent == b.parent
                            && same_member_location(&a.location, &b.location)
                            && a.tile == b.tile
                            && state
                    });
            if !same {
                for (actual, expected) in acquired.members.iter().zip(&manifest.members) {
                    if actual.key == expected.key
                        && same_member_location(&actual.location, &expected.location)
                        && let TerrainDependencyState::Present { revision, .. } = &expected.state
                        && !matches!(&actual.state, TerrainDependencyState::Present { revision: actual, .. } if actual == revision)
                    {
                        *failure = super::TerrainInputIdentity::local(&expected.location, revision);
                        if failure.is_some() {
                            break;
                        }
                    }
                }
                return Err(TerrainReadError::SourceChanged("terrain dependencies changed; restore the exact recorded files or import a new terrain layer with the replacement DEM".into()));
            }
            let mut effective = request.clone();
            if tile_selection.is_some() {
                effective.band = 1;
            }
            let native = NativeRaster::open(
                &acquired.path,
                acquired.root_remote(),
                &effective,
                acquired.native_scratch_bytes,
                control,
            )?;
            let mut info = native.info.clone();
            drop(native);
            let native_band = &info.source.band;
            let band_matches = if tile_selection.is_some() {
                source.band.sample_type == Some(TerrainSampleType::PackedRgb)
                    && source.band.nodata == carto_core::terrain::TerrainNodata::None
                    && source.band.scale == native_band.scale
                    && source.band.offset == native_band.offset
                    && source.band.vertical_unit == native_band.vertical_unit
            } else {
                source.band.band == native_band.band
                    && source.band.sample_type == native_band.sample_type
                    && source.band.scale == native_band.scale
                    && source.band.offset == native_band.offset
                    && source.band.nodata == native_band.nodata
                    && source.band.vertical_unit == native_band.vertical_unit
            };
            if !band_matches
                || info.source.size != source.size
                || info.source.geo_transform != source.geo_transform
            {
                return Err(invalid(
                    "restored terrain metadata differs from its prepared identity",
                ));
            }
            info.source = source.clone();
            infos.push(info);
            manifests.push(manifest);
            acquired_sources.push(acquired);
            Ok(())
        })();
        restored.map_err(|error| {
            let location = match &source.location {
                TerrainLocation::LinkedFile { path } => format!("linked file {path}"),
                TerrainLocation::Managed { file } => format!("package asset {}", file.path),
                _ => "remote or unresolved source".into(),
            };
            let context =
                |message: String| format!("Terrain source {} ({location}): {message}", source.id.0);
            match error {
                TerrainReadError::InvalidSource(message) => {
                    TerrainReadError::InvalidSource(context(message))
                }
                TerrainReadError::SourceChanged(message) => {
                    TerrainReadError::SourceChanged(context(message))
                }
                TerrainReadError::InvalidTransform(message) => {
                    TerrainReadError::InvalidTransform(context(message))
                }
                TerrainReadError::Io(message) => TerrainReadError::Io(context(message)),
                other => other,
            }
        })?;
    }
    Ok(PreparedElevationSources {
        infos: Arc::new(infos),
        manifests: Arc::new(manifests),
        sources: Arc::new(acquired_sources),
        staging,
        grid: grid.clone(),
        preprocessing: preprocessing.clone(),
        _restored_metadata: Arc::new(restored_metadata),
    })
}
struct WorkerSource {
    acquired: AcquiredSource,
    native: NativeRaster,
    projection: Projection,
}
/// Each provider belongs to one execution worker and one accounting/cancel job.
pub struct NativeElevationProvider {
    prepared: PreparedElevationSources,
    sources: Vec<WorkerSource>,
    control: TerrainReadControl,
    _worker_staging: tempfile::TempDir,
}
impl NativeElevationProvider {
    /// Recheck retained source identities even when an executor answers wholly
    /// from optional numeric caches. Export contexts call this at each tile
    /// boundary; a changed linked file is never silently refreshed or ignored.
    pub fn check_sources(&self) -> Result<()> {
        self.control.check_cancelled()?;
        for source in &self.sources {
            source.acquired.check()?;
        }
        Ok(())
    }
    pub fn open(prepared: &PreparedElevationSources, control: &TerrainReadControl) -> Result<Self> {
        control.check_cancelled()?;
        let mut sources = Vec::new();
        let worker_staging = tempfile::Builder::new()
            .prefix("carto-terrain-worker-")
            .tempdir()
            .map_err(|_| invalid("cannot create worker staging"))?;
        for (index, (acquired, info)) in prepared
            .sources
            .iter()
            .zip(prepared.infos.iter())
            .enumerate()
        {
            let stage = worker_staging.path().join(index.to_string());
            fs::create_dir(&stage).map_err(|_| invalid("cannot create worker source staging"))?;
            let acquired = acquired.rebind(control, &stage)?;
            acquired.check()?;
            let source = &info.source;
            let request = super::TerrainSourceRequest {
                location: source.location.clone(),
                band: source.band.band,
                horizontal_crs: source.horizontal_crs.clone(),
                vertical_unit: Some(source.band.vertical_unit),
                provenance: source.provenance.clone(),
                expected_revision: source.revision.clone(),
                tile_selection: None,
            };
            let native = NativeRaster::open(
                &acquired.path,
                acquired.root_remote(),
                &request,
                acquired.native_scratch_bytes,
                control,
            )?;
            let projection = Projection::open(
                &source
                    .preparation
                    .as_ref()
                    .expect("prepared descriptor")
                    .horizontal_operation,
                source.geo_transform.expect("prepared affine"),
                control,
            )?;
            sources.push(WorkerSource {
                acquired: acquired.clone(),
                native,
                projection,
            });
        }
        Ok(Self {
            prepared: prepared.clone(),
            sources,
            control: control.clone(),
            _worker_staging: worker_staging,
        })
    }
    /// Return original, decoded metre samples in row order, before optional
    /// void filling or retouch. Width and height count samples, while x and y
    /// are indices on the original grid. Striding skips centres without
    /// changing the sampling footprint or reading a full-resolution mosaic.
    pub fn read_original_samples(
        &mut self,
        window: GridWindow,
        stride: u32,
        control: &TerrainReadControl,
    ) -> Result<impl ExactSizeIterator<Item = Option<f32>> + use<>> {
        if !self.control.same_job(control) || stride == 0 {
            return Err(invalid(
                "original elevation requires its registered control and positive stride",
            ));
        }
        let tile = self.unfilled_lattice(window, stride, control)?;
        Ok((0..tile.valid.len()).map(move |i| {
            let TerrainValues::Elevation(values) = &tile.values else {
                unreachable!("unfilled lattice contains elevation only")
            };
            tile.valid[i].then_some(values[i])
        }))
    }
    fn unfilled(
        &mut self,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile> {
        self.unfilled_lattice(window, 1, control)
    }
    fn unfilled_lattice(
        &mut self,
        window: GridWindow,
        stride: u32,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile> {
        control.check_cancelled()?;
        window
            .checked_cells()
            .ok_or_else(|| invalid("terrain window dimensions/address overflow"))?;
        let reserve_output = || {
            let count = super::checked_len(window.width as u64, window.height as u64, 6, control)?;
            Ok((count, control.reserve_bytes(count as u64 * 6)?))
        };
        let first = reserve_output();
        // Optional warm blocks must not make an otherwise admissible output
        // fail before sampling has a chance to evict them.
        let (count, memory) = if matches!(first, Err(TerrainReadError::BudgetExceeded { .. })) {
            clear_worker_caches(&mut self.sources);
            reserve_output()?
        } else {
            first?
        };
        let mut values = super::filled_buffer(count, f32::NAN)?;
        let mut valid = super::filled_buffer(count, false)?;
        let mut filled = super::filled_buffer(count, false)?;
        let TerrainResampling::FootprintCubicV1(policy) = self.prepared.preprocessing.resampling;
        let grid = &self.prepared.grid;
        let mut sampler = FootprintCubicSampler::default();
        for source_index in 0..self.sources.len() {
            self.sources[source_index].acquired.check()?;
            for row in 0..window.height {
                control.check_cancelled()?;
                let y = window
                    .y
                    .checked_add(
                        i64::from(row)
                            .checked_mul(i64::from(stride))
                            .ok_or_else(|| invalid("terrain row overflow"))?,
                    )
                    .ok_or_else(|| invalid("terrain row overflow"))?;
                for col in 0..window.width {
                    let x = window
                        .x
                        .checked_add(
                            i64::from(col)
                                .checked_mul(i64::from(stride))
                                .ok_or_else(|| invalid("terrain column overflow"))?,
                        )
                        .ok_or_else(|| invalid("terrain column overflow"))?;
                    if x < 0 || y < 0 || x as u64 >= grid.width || y as u64 >= grid.height {
                        continue;
                    }
                    let mut sample = |source: &mut WorkerSource| {
                        let footprint = source.projection.footprint(grid, x, y)?;
                        let result = sampler.sample(&footprint, &policy, control, |x, y| {
                            source.native.sample(x, y)
                        });
                        if let Err(error) = result {
                            return Err(source.acquired.check().err().unwrap_or(error));
                        }
                        result
                    };
                    let first = sample(&mut self.sources[source_index]);
                    // A previous source/window can retain optional cache bytes.
                    // Retry only a budget failure, after dropping every cache;
                    // no sample has been published or composed on this path.
                    let sampled = if matches!(first, Err(TerrainReadError::BudgetExceeded { .. })) {
                        clear_worker_caches(&mut self.sources);
                        sample(&mut self.sources[source_index])
                    } else {
                        first
                    };
                    if let Some(value) = sampled? {
                        let i = row as usize * window.width as usize + col as usize;
                        carto_terrain::mosaic::compose_last_valid_sample(
                            &mut values[i],
                            &mut valid[i],
                            &mut filled[i],
                            value,
                            true,
                            false,
                        )?;
                    }
                }
                self.sources[source_index].acquired.check()?;
            }
            self.sources[source_index].acquired.check()?;
        }
        control.check_cancelled()?;
        BudgetedTerrainTile::new(
            TerrainTile {
                window,
                values: TerrainValues::Elevation(values),
                valid,
                filled,
            },
            memory,
        )
    }
}
impl ElevationProvider for NativeElevationProvider {
    fn grid(&self) -> &ProcessingGrid {
        &self.prepared.grid
    }
    fn read(
        &mut self,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile> {
        if !self.control.same_job(control) {
            return Err(TerrainReadError::InvalidConfiguration(
                "open a provider with the same control used for its reads".into(),
            ));
        }
        match self.prepared.preprocessing.void_fill {
            None => self.unfilled(window, control),
            Some(policy) => {
                let region =
                    carto_terrain::fill::fill_support_window(&self.prepared.grid, window, &policy)?;
                let support = self.unfilled(region, control)?;
                let fill = || {
                    carto_terrain::fill::fill_bounded_idw_v1(
                        &self.prepared.grid,
                        window,
                        &support,
                        &policy,
                        control,
                    )
                };
                let first = fill();
                if matches!(first, Err(TerrainReadError::BudgetExceeded { .. })) {
                    clear_worker_caches(&mut self.sources);
                    fill()
                } else {
                    first
                }
            }
        }
    }
}

fn clear_worker_caches(sources: &mut [WorkerSource]) {
    for source in sources {
        source.native.clear_cache();
        for remote in &source.acquired.remotes {
            remote.clear_cache();
        }
    }
}
