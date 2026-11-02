//! Build the shaded relief and original-support contours privately, then use
//! the existing derived-vector publication transaction for the whole group.
use super::*;
use crate::terrain_execution::{
    Backend, TerrainExecutionOptions, execute_prepared_pipeline_with_options,
};
use carto_core::TerrainSurfaceRecipe;
use carto_core::terrain::{
    BoundedIdwV1, ClassicAlgorithm, TerrainDocument, TerrainInput, TerrainOperation, TerrainValues,
};
use carto_terrain::TerrainReadError;

pub struct TerrainSurfaceSnapshot {
    derived: DerivedSnapshot,
    relief: TerrainDocument,
    recipe: TerrainSurfaceRecipe,
}
pub struct PreparedTerrainSurface {
    vectors: PreparedVectors,
    sources: carto_data::terrain::PreparedElevationSources,
    // The captured file stamps can refer to this private package root.
    _source_root: Arc<tempfile::TempDir>,
    pub preview_width: u32,
    pub preview_height: u32,
    /// Linear-sRGB, premultiplied RGBA8 sampled from the actual final relief.
    pub preview_rgba: Vec<u8>,
    _preview_memory: carto_terrain::TerrainMemoryReservation,
}
impl PreparedTerrainSurface {
    /// Called by the native adapter before waiting for the Session lock. The
    /// transaction checks again directly before final publication admission.
    pub fn verify_for_publication(mut self) -> Result<Self, SessionError> {
        let snapshot = &mut self.vectors.snapshot;
        if let Err(failure) = self.sources.check_source_revisions(&snapshot.job.control) {
            let error = cancellation_or(&snapshot.job.control, failure.into());
            let job = snapshot.record.take().expect("surface jobs are registered");
            drop(self);
            return job.finish(Err(error), Vec::new(), None);
        }
        Ok(self)
    }
    /// CLI and controlled preview-only runs finish their job and drop all
    /// private vectors. Native review retains the handle until Add or Stop.
    pub fn finish_preview(mut self) -> Result<(), SessionError> {
        let record = self
            .vectors
            .snapshot
            .record
            .take()
            .expect("surface jobs are registered");
        let summary =
            serde_json::json!({ "contour_count": self.contour_count(), "published": false });
        let check = self.vectors.snapshot.job.check();
        drop(self);
        record.finish(check, Vec::new(), Some(summary))
    }
    pub fn contour_count(&self) -> u64 {
        self.vectors.generation.descriptor().feature_count
    }
}

impl Session {
    pub fn terrain_surface_recipe(
        &self,
        id: &str,
    ) -> Result<Option<&TerrainSurfaceRecipe>, SessionError> {
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| SessionError::LayerNotFound(id.into()))?;
        Ok(match &layer.source {
            Some(carto_core::LayerSource::TerrainSurfaceV1 { recipe }) => Some(recipe),
            _ => None,
        })
    }

    pub fn snapshot_terrain_surface(
        &self,
        recipe: TerrainSurfaceRecipe,
        control: TerrainReadControl,
    ) -> Result<TerrainSurfaceSnapshot, SessionError> {
        self.snapshot_terrain_surface_registered(recipe, control, JobRequest::default(), false)?
            .into_new()
    }

    pub(crate) fn snapshot_terrain_surface_registered(
        &self,
        recipe: TerrainSurfaceRecipe,
        control: TerrainReadControl,
        request: JobRequest,
        inline: bool,
    ) -> Result<Started<TerrainSurfaceSnapshot>, SessionError> {
        recipe.validate().map_err(error)?;
        let mut relief = self.terrain_document(&recipe.source_layer.to_string())?;
        let spacing = relief
            .processing
            .as_ref()
            .ok_or_else(|| error("Resolve the DEM processing grid first"))?
            .grid
            .resolution_m;
        let preprocessing = relief
            .preprocessing
            .as_mut()
            .ok_or_else(|| error("Prepare the DEM before building relief"))?;
        // Small interior holes only, with a physical limit tied to the grid.
        preprocessing.void_fill = recipe.fill_small_voids.then_some(BoundedIdwV1 {
            max_hole_area_m2: 4. * spacing * spacing,
            max_hole_radius_m: 2. * spacing,
            search_radius_m: 3. * spacing,
            power: 2.,
            min_neighbors: 3,
            max_neighbors: 8,
        });
        relief.pipeline = crate::terrain::initial_pipeline();
        let shade = relief
            .pipeline
            .nodes
            .first_mut()
            .ok_or_else(|| error("Missing initial relief node"))?;
        shade.operation = TerrainOperation::Classic {
            elevation: TerrainInput::OriginalElevation,
            algorithm: ClassicAlgorithm::HornLambertV1,
            azimuth_deg: recipe.azimuth_deg,
            altitude_deg: recipe.altitude_deg,
            z_factor: recipe.z_factor,
        };
        relief
            .validate_storage()
            .map_err(|e| error(format!("Invalid terrain recipe: {e:?}")))?;
        let mut derived = match self.snapshot_derived_job(
            ("terrain.surface.run", "Build Terrain Surface"),
            GenerationSpec {
                source: recipe.source_layer,
                aoi: None,
                parent: None,
                replace: None,
                product: DerivedTerrainProduct::Contours(ContourSettings {
                    interval: recipe.contour_interval_m,
                    base: 0.,
                    unit: ContourUnit::Metres,
                    index_every: 5,
                    index_offset: 0,
                    simplification: ContourSimplification::None,
                }),
            },
            control,
            request,
            inline,
        )? {
            Started::New(derived) => derived,
            Started::Existing(record) => return Ok(Started::Existing(record)),
        };
        // This workspace recipe operates on local DEMs, including nested VRT members.
        derived.url_resolver = TerrainResolver::local_only(None).url_resolver;
        Ok(Started::New(TerrainSurfaceSnapshot {
            derived,
            relief,
            recipe,
        }))
    }

    pub fn commit_terrain_surface(
        &mut self,
        prepared: PreparedTerrainSurface,
        name: &str,
    ) -> Result<LayerSummary, SessionError> {
        self.commit_derived(prepared.vectors, name, Some(&prepared.sources))
    }
}

impl TerrainSurfaceSnapshot {
    pub fn job_id(&self) -> &JobId {
        self.derived
            .record
            .as_ref()
            .expect("surface jobs are always registered")
            .id()
    }
    pub fn prepare(mut self) -> Result<PreparedTerrainSurface, SessionError> {
        let job = self
            .derived
            .record
            .take()
            .expect("surface jobs are always registered");
        let control = self.derived.job.control.clone();
        job.start_unless_cancelled(&|| control.check_cancelled().is_err())?;
        match self.compute(&job) {
            Ok(mut prepared) => {
                job.progress("Awaiting Add to Map", 0, None);
                prepared.vectors.snapshot.record = Some(job);
                Ok(prepared)
            }
            Err(err) => job.finish(Err(cancellation_or(&control, err)), Vec::new(), None),
        }
    }
    fn compute(self, job: &JobHandle) -> Result<PreparedTerrainSurface, SessionError> {
        let control = &self.derived.job.control;
        self.derived.job.check()?;
        job.progress("Opening local DEM", 0, None);
        let grid = &self.derived.input.grid;
        let stride = grid.width.max(grid.height).div_ceil(192).max(1);
        let width = grid.width.div_ceil(stride) as usize;
        let height = grid.height.div_ceil(stride) as usize;
        let byte_count = 4 * width * height;
        let preview_memory = control.reserve_bytes(byte_count as u64)?;
        let mut rgba = vec![0u8; byte_count];
        let (sources, source_root) = {
            let assets = self
                .derived
                .assets
                .materialize(&self.derived.input.managed_files, control)?;
            let root = assets.root()?;
            let resolver = TerrainResolver::local_only(Some(root.path().to_owned()));
            let sources = reopen_elevation_sources(
                &self.relief.sources,
                grid,
                self.relief
                    .preprocessing
                    .as_ref()
                    .ok_or_else(|| error("Missing preprocessing"))?,
                &resolver,
                control,
            )?;
            const TILE: u32 = 128;
            let tile_count =
                grid.width.div_ceil(u64::from(TILE)) * grid.height.div_ceil(u64::from(TILE));
            let mut done = 0;
            job.progress("Shading relief", done, Some(tile_count));
            let options = TerrainExecutionOptions {
                map_scale_denominator: self
                    .relief
                    .map_scale_denominator
                    .ok_or_else(|| error("Choose a terrain map scale first"))?,
                ..Default::default()
            };
            execute_prepared_pipeline_with_options(
                &sources,
                self.relief.pipeline.clone(),
                TILE,
                Backend::Cpu,
                options,
                control,
                |result| {
                    let tile = &result.tile;
                    let window = tile.window;
                    let TerrainValues::Color(colors) = &tile.values else {
                        return Err(TerrainReadError::InvalidConfiguration(
                            "Relief did not produce RGBA".into(),
                        ));
                    };
                    let x0 = window.x as u64;
                    let y0 = window.y as u64;
                    for y in y0.div_ceil(stride)..(y0 + u64::from(window.height)).div_ceil(stride) {
                        for x in
                            x0.div_ceil(stride)..(x0 + u64::from(window.width)).div_ceil(stride)
                        {
                            let i = ((y * stride - y0) * u64::from(window.width) + x * stride - x0)
                                as usize;
                            if tile.valid[i] {
                                let dst = (y as usize * width + x as usize) * 4;
                                rgba[dst..dst + 4].copy_from_slice(
                                    &colors[i].map(|v| (v.clamp(0., 1.) * 255.).round() as u8),
                                );
                            }
                        }
                    }
                    done += 1;
                    job.progress("Shading relief", done, Some(tile_count));
                    Ok(())
                },
            )?;
            (sources, root)
        };
        job.progress("Generating contours from original elevations", 0, None);
        let mut vectors = self
            .derived
            .prepare_unrecorded(WorkLimits::Contours(ContourLimits::default()))?;
        vectors.surface = Some((
            Layer::new(
                "Shaded relief",
                LayerKind::Terrain {
                    document: self.relief,
                },
            ),
            self.recipe,
        ));
        Ok(PreparedTerrainSurface {
            vectors,
            sources,
            _source_root: source_root,
            preview_width: width as u32,
            preview_height: height as u32,
            preview_rgba: rgba,
            _preview_memory: preview_memory,
        })
    }
}
