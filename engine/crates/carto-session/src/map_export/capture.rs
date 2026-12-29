use super::{ExportLayout, MapExportControl, MapExportOptions, timing::Phase};
use crate::{
    DataVersion, JobHandle, JobId, JobRequest, JobSpec, JobTicket, Session, SessionError, Started,
    terrain::TerrainReadGuard,
    terrain_render::{
        ImmutableTerrainRender, PreparedTerrainRenderCandidate, TerrainRenderCapture,
        TerrainRenderCapturePolicy,
    },
};
use carto_core::{
    Layer, LayerId, LayerKind, Project, display_list::DisplayList, terrain::TerrainQuality,
};
use carto_data::{DatabaseReadCapture, DatabaseReadSnapshot};
use carto_render::{
    SceneOptions,
    export_admission::ExportSceneAdmission,
    scene::{build_export_scene, map_scale_denominator},
};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl};
use std::sync::Arc;

/// Own the existing 32 MiB scene allowance's twofold workspace until its IR
/// drops. Native Final exports keep their fixed grant; legacy callers back
/// only admitted growth, through the same shared counter and hard ceiling.
pub(crate) struct SceneMemory {
    _fixed: Option<TerrainMemoryReservation>,
    _retained: Option<Arc<ExportSceneAdmission>>,
}
impl SceneMemory {
    pub(crate) fn new(
        control: &TerrainReadControl,
        incremental: bool,
    ) -> Result<(Self, Arc<ExportSceneAdmission>), SessionError> {
        let fixed = if incremental {
            None
        } else {
            const GRANT: u64 = 64 << 20;
            // A sheet can trigger a final Retina frame during snapshot
            // preparation. Give Skia a bounded opportunity to deliver its
            // finished callback on this worker. Never refund work in flight.
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
            while control.max_bytes().saturating_sub(control.used_bytes()) < GRANT
                && carto_render::metal::terrain_submission_stats().used_bytes > 0
            {
                control.check_cancelled()?;
                carto_render::metal::poll_completed_canvas_work();
                if control.max_bytes().saturating_sub(control.used_bytes()) >= GRANT
                    || std::time::Instant::now() >= deadline
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
            Some(control.reserve_bytes(GRANT)?)
        };
        let admission = Arc::new(if incremental {
            ExportSceneAdmission::with_retained_memory(control.clone(), 32 << 20)?
        } else {
            ExportSceneAdmission::new(control.clone(), 32 << 20)
        });
        Ok((
            Self {
                _fixed: fixed,
                _retained: incremental.then(|| admission.clone()),
            },
            admission,
        ))
    }
}

pub struct MapExportCapture {
    agent: Option<crate::publication::AgentExportBinding>,
    pub(super) bounds_context: Option<super::MapExportCoordinateContext>,
    proof: Project,
    project: Project,
    instance: u64,
    alive: TerrainReadGuard,
    data: Option<DataVersion>,
    database: Option<DatabaseReadCapture>,
    options: MapExportOptions,
    layout: ExportLayout,
    scene: SceneOptions,
    terrain: Vec<(LayerId, TerrainRenderCapture)>,
    legacy_preview_sources: bool,
    preview_only: bool,
    control: TerrainReadControl,
    cancellation: MapExportControl,
    metadata: TerrainMemoryReservation,
    /// The export's job (#497), queued until `prepare` starts it; it rides
    /// into the prepared export and the job, which records the outcome.
    pub(super) job: Option<JobHandle>,
}

/// The same exact source proof used by file exports, retained through a
/// preview's worker and final outcome publication. Its extra model copy owns
/// an additional metadata grant rather than borrowing the capture's lifetime.
pub(crate) struct MapPreviewSource {
    proof: Project,
    instance: u64,
    alive: TerrainReadGuard,
    data: Option<DataVersion>,
    _metadata: TerrainMemoryReservation,
}
impl MapPreviewSource {
    pub(crate) fn register(
        &self,
        control: &TerrainReadControl,
    ) -> Result<crate::terrain::TerrainReadLease, SessionError> {
        self.alive.register(control)
    }
    pub(crate) fn check(&self, session: &Session) -> Result<(), SessionError> {
        session.check_map_export_source(&self.proof, self.instance, &self.alive, self.data)
    }
}

pub struct PreparedMapExport {
    capture: MapExportCapture,
    terrain: Vec<(LayerId, PreparedTerrainRenderCandidate)>,
    pub(super) scene: DisplayList,
    // Reserved before query/IR construction. Kept until the immutable IR drops.
    pub(super) scene_memory: SceneMemory,
}

pub struct MapExportJob {
    pub(super) preview_only: bool,
    pub(super) agent: Option<crate::publication::AgentExportBinding>,
    pub(super) options: MapExportOptions,
    pub(super) layout: ExportLayout,
    pub(super) scene: DisplayList,
    pub(super) terrain: Vec<(LayerId, ImmutableTerrainRender)>,
    pub(super) control: TerrainReadControl,
    pub(super) crs: carto_core::Crs,
    pub(super) measurement: MapExportControl,
    pub(super) _metadata: TerrainMemoryReservation,
    pub(super) _scene_memory: SceneMemory,
    pub(super) job: Option<JobHandle>,
}

fn changed() -> SessionError {
    SessionError::Other("Map changed during export preparation; try again".into())
}
fn data(session: &Session) -> Option<DataVersion> {
    session.db.as_ref().map(|db| DataVersion {
        database_id: db.id(),
        revision: session.data_revision,
    })
}

pub(super) fn model_bytes(project: &Project) -> Result<u64, SessionError> {
    struct Counter(u64);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len() as u64)
                .filter(|n| *n <= 16 << 20)
                .ok_or_else(|| std::io::Error::other("export document metadata exceeds 16 MiB"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Counter(0);
    serde_json::to_writer(&mut count, project).map_err(|e| SessionError::Other(e.to_string()))?;
    Ok(count.0 * 8 + (1 << 20))
}

impl Session {
    pub(crate) fn map_output_source(
        &self,
        control: &MapExportControl,
    ) -> Result<MapPreviewSource, SessionError> {
        Ok(MapPreviewSource {
            proof: self.project.clone(),
            instance: self.terrain_instance(),
            alive: self.terrain_read_guard()?,
            data: data(self),
            _metadata: control
                .terrain()
                .reserve_bytes(model_bytes(&self.project)?)?,
        })
    }

    /// Short durable capture, usable for read-only documents. No history or
    /// gesture/compare state is changed. Native reads and SQL run in prepare().
    pub fn capture_map_export(
        &self,
        options: MapExportOptions,
        cancellation: &MapExportControl,
    ) -> Result<MapExportCapture, SessionError> {
        self.capture_map_export_job(options, cancellation, JobRequest::default())?
            .into_new()
    }

    /// [`capture_map_export`](Self::capture_map_export) as an export job
    /// (#497): registered `queued` before the capture, started by
    /// `prepare`, its progress the rows `MapExportJob::run` writes and its
    /// outcome the publication's. Cancelling the job cancels `cancellation`.
    /// A retried idempotency key returns the existing job and captures
    /// nothing.
    pub fn capture_map_export_job(
        &self,
        options: MapExportOptions,
        cancellation: &MapExportControl,
        request: JobRequest,
    ) -> Result<Started<MapExportCapture>, SessionError> {
        let (operation, label) = match options.format {
            super::MapExportFormat::Svg(_) => ("export.svg.run", "Export map as SVG"),
            super::MapExportFormat::Raster { .. } => ("export.raster.run", "Export map"),
        };
        let control = cancellation.clone();
        let spec = JobSpec::export(operation, request)
            .labelled(label)
            .on_cancel(move || control.cancel());
        let handle = match self.register_job(spec)? {
            JobTicket::New(handle) => handle,
            JobTicket::Existing(record) => return Ok(Started::Existing(record)),
        };
        match self.capture_map_export_unrecorded(options, cancellation) {
            Ok(mut capture) => {
                capture.job = Some(handle);
                Ok(Started::New(capture))
            }
            Err(error) => handle.finish(Err(error), Vec::new(), None),
        }
    }

    pub(crate) fn capture_map_export_attached(
        &self,
        options: MapExportOptions,
        cancellation: &MapExportControl,
        context: &super::MapExportCoordinateContext,
        mode: super::MapExportExtentMode,
        handle: JobHandle,
        binding: Option<crate::publication::AgentExportBinding>,
    ) -> Result<MapExportCapture, SessionError> {
        match self.capture_map_export_with_context_unrecorded(options, cancellation, context, mode)
        {
            Ok(mut capture) => {
                capture.job = Some(handle);
                capture.agent = binding;
                Ok(capture)
            }
            Err(error) => handle.finish(Err(error), Vec::new(), None),
        }
    }

    pub(super) fn capture_map_export_unrecorded(
        &self,
        options: MapExportOptions,
        cancellation: &MapExportControl,
    ) -> Result<MapExportCapture, SessionError> {
        self.capture_map_for_use(
            options,
            cancellation,
            crate::catalog_rights::CatalogUse::Printing(&[]),
        )
    }

    pub(super) fn capture_map_for_use(
        &self,
        options: MapExportOptions,
        cancellation: &MapExportControl,
        intended: crate::catalog_rights::CatalogUse<'_>,
    ) -> Result<MapExportCapture, SessionError> {
        let _span = cancellation.phase(Phase::Capture);
        let control = cancellation.terrain();
        control.check_cancelled()?;
        options.validate()?;
        if self.project.view.rotation_deg != 0. {
            return Err(SessionError::Other("Export of a rotated map is not supported yet (#171); set map rotation to 0° before exporting".into()));
        }
        let alive = self.terrain_read_guard()?;
        let assets_bytes = self
            .assets
            .iter()
            .try_fold(0u64, |n, (_, a)| n.checked_add(a.bytes.len() as u64))
            .ok_or_else(|| SessionError::Other("export asset size overflow".into()))?;
        let metadata = control.reserve_bytes(
            model_bytes(&self.project)?
                .checked_add(assets_bytes)
                .ok_or_else(|| SessionError::Other("export metadata size overflow".into()))?,
        )?;
        let mut project = self.project.clone();
        if let Some(id) = options.terrain_layer {
            let mut layer = project
                .layer(id)
                .ok_or_else(|| SessionError::Other("selected relief layer does not exist".into()))?
                .clone();
            if !matches!(layer.kind, LayerKind::Terrain { .. }) {
                return Err(SessionError::Other(
                    "standalone relief export requires a terrain layer".into(),
                ));
            }
            // Standalone color relief has no map backdrop/group compositing.
            layer.visible = true;
            layer.opacity = 1.;
            layer.blend = carto_core::display_list::BlendMode::Normal;
            layer.min_scale = None;
            layer.max_scale = None;
            project.replace_layers(vec![layer]);
        }
        let layout =
            ExportLayout::new(options.size, options.extent.unwrap_or(project.view.extent))?;
        let scale = map_scale_denominator(&project, &layout.viewport());
        self.require_layer_uses(&project.layers, Some(scale), intended)?;
        fn ids(layers: &[Layer], scale: f64, out: &mut Vec<LayerId>) {
            for layer in layers {
                if !layer.visible || !layer.shows_at_scale(scale) {
                    continue;
                }
                match &layer.kind {
                    LayerKind::Terrain { .. } => out.push(layer.id),
                    LayerKind::Group { children } => ids(children, scale, out),
                    _ => (),
                }
            }
        }
        let mut terrain_ids = Vec::new();
        ids(&project.layers, scale, &mut terrain_ids);
        if terrain_ids.len() > 256 {
            return Err(SessionError::Other(
                "export supports at most 256 visible terrain layers".into(),
            ));
        }
        let mut terrain = Vec::new();
        terrain
            .try_reserve_exact(terrain_ids.len())
            .map_err(|e| SessionError::Other(e.to_string()))?;
        for id in terrain_ids {
            terrain.push((
                id,
                self.capture_terrain_render_with_policy(
                    &id.to_string(),
                    TerrainQuality::Final,
                    TerrainRenderCapturePolicy::Durable,
                    control,
                )?,
            ));
        }
        Ok(MapExportCapture {
            agent: self.agent_export_binding(),
            bounds_context: None,
            proof: self.project.clone(),
            project,
            instance: self.terrain_instance(),
            alive,
            data: data(self),
            database: self
                .db
                .as_ref()
                .map(|db| db.capture_read_snapshot())
                .transpose()?,
            options,
            layout,
            scene: self.export_scene_options(),
            terrain,
            legacy_preview_sources: false,
            preview_only: matches!(intended, crate::catalog_rights::CatalogUse::Viewing),
            control: control.clone(),
            cancellation: cancellation.clone(),
            metadata,
            job: None,
        })
    }

    /// One combined barrier publishes overlays and all terrain/mask snapshots.
    /// An epoch change never accepts a mask-only proof for vector overlay data.
    pub fn finish_map_export(
        &self,
        mut candidate: PreparedMapExport,
    ) -> Result<MapExportJob, SessionError> {
        let job = candidate.capture.job.take();
        match (self.publish_map_export(candidate), job) {
            (Ok(mut published), job) => {
                published.job = job;
                Ok(published)
            }
            (Err(error), Some(job)) => job.finish(Err(error), Vec::new(), None),
            (Err(error), None) => Err(error),
        }
    }

    fn check_map_export_source(
        &self,
        proof: &Project,
        instance: u64,
        alive: &TerrainReadGuard,
        captured_data: Option<DataVersion>,
    ) -> Result<(), SessionError> {
        alive.check()?;
        if self.terrain_instance() != instance
            || self.project != *proof
            || data(self) != captured_data
        {
            return Err(changed());
        }
        Ok(())
    }

    fn publish_map_export(
        &self,
        candidate: PreparedMapExport,
    ) -> Result<MapExportJob, SessionError> {
        let _span = candidate.capture.cancellation.phase(Phase::SnapshotFinish);
        candidate.capture.control.check_cancelled()?;
        if candidate
            .capture
            .agent
            .as_ref()
            .is_some_and(crate::publication::AgentExportBinding::stopped)
        {
            return Err(SessionError::Cancelled);
        }
        self.check_map_export_source(
            &candidate.capture.proof,
            candidate.capture.instance,
            &candidate.capture.alive,
            candidate.capture.data,
        )?;
        // Read-transaction validation already ran off-lock after the last SQL;
        // the connection is private and performs no further queries here.
        let mut terrain = Vec::new();
        terrain
            .try_reserve_exact(candidate.terrain.len())
            .map_err(|e| SessionError::Other(e.to_string()))?;
        for (id, value) in candidate.terrain {
            terrain.push((id, self.finish_terrain_render(value)?));
        }
        let capture = candidate.capture;
        Ok(MapExportJob {
            preview_only: capture.preview_only,
            agent: capture.agent,
            options: capture.options,
            layout: capture.layout,
            scene: candidate.scene,
            terrain,
            control: capture.control,
            crs: capture.project.crs,
            measurement: capture.cancellation,
            _metadata: capture.metadata,
            _scene_memory: candidate.scene_memory,
            job: None,
        })
    }
}

impl MapExportCapture {
    pub(super) fn for_preview(mut self) -> Self {
        self.legacy_preview_sources = self.terrain.is_empty();
        self
    }
    pub(crate) fn with_url_resolver(
        mut self,
        resolver: std::sync::Arc<carto_data::terrain::TerrainUrlResolver>,
    ) -> Self {
        self.terrain = self
            .terrain
            .into_iter()
            .map(|(id, capture)| (id, capture.with_url_resolver(resolver.clone())))
            .collect();
        self
    }
    pub(crate) fn preview_source(&self) -> Result<MapPreviewSource, SessionError> {
        let metadata = self.control.reserve_bytes(model_bytes(&self.proof)?)?;
        Ok(MapPreviewSource {
            proof: self.proof.clone(),
            instance: self.instance,
            alive: self.alive.clone(),
            data: self.data,
            _metadata: metadata,
        })
    }

    /// The export's job.
    pub fn job_id(&self) -> Option<&JobId> {
        self.job.as_ref().map(JobHandle::id)
    }

    /// Starts the export's job (blocking while #325's admission holds it;
    /// `Err(Cancelled)` when it was cancelled while queued), with stage
    /// `prepare`. A failure ends the job.
    pub fn prepare(mut self) -> Result<PreparedMapExport, SessionError> {
        let job = self.job.take();
        if self
            .agent
            .as_ref()
            .is_some_and(crate::publication::AgentExportBinding::stopped)
        {
            return match job {
                Some(job) => job.finish(Err(SessionError::Cancelled), Vec::new(), None),
                None => Err(SessionError::Cancelled),
            };
        }
        if let Some(job) = &job {
            // The control is the UI's cancel: while #325 holds the job it
            // cancels the queued job (`start_unless_cancelled`).
            let control = &self.control;
            if let Err(error) = job.start_unless_cancelled(&|| control.check_cancelled().is_err()) {
                return Err(control.check_cancelled().err().map_or(error, Into::into));
            }
            job.progress("prepare", 0, None);
        }
        // An interrupted snapshot statement is DuckDB's error; while the
        // export is cancelled it is the cancel (#532), so the job records
        // `cancelled` rather than `failed`.
        let control = self.cancellation.clone();
        match (control.cancelled_or(self.prepare_unrecorded()), job) {
            (Ok(mut prepared), job) => {
                prepared.capture.job = job;
                Ok(prepared)
            }
            (Err(error), Some(job)) => job.finish(Err(error), Vec::new(), None),
            (Err(error), None) => Err(error),
        }
    }

    fn prepare_unrecorded(mut self) -> Result<PreparedMapExport, SessionError> {
        let _span = self.cancellation.phase(Phase::Prepare);
        self.control.check_cancelled()?;
        let guard = self.alive.register(&self.control)?;
        if let Some(context) = &self.bounds_context {
            context.verify_raster_bounds(&self.proof, Some(&self.control))?;
        }
        let _lease = self
            .database
            .as_ref()
            .map(|_| self.cancellation.register())
            .transpose()?;
        let legacy_resources = if self.legacy_preview_sources {
            Some(SceneMemory::new(&self.control, true)?)
        } else {
            None
        };
        let mut source_warnings = Vec::new();
        // The snapshot's guard is armed before its first statement and lives
        // until `drop(database)` below: terrain masks, the overlay and style
        // queries of the scene build and validation all run under it (#532).
        let mut database = self
            .database
            .take()
            .map(|database| {
                if let Some((_, admission)) = &legacy_resources {
                    database.prepare_cancellable_with(
                        &self.control,
                        "map-preview-snapshot-cancel",
                        |db| {
                            source_warnings = carto_render::scene::prepare_legacy_export_sources(
                                db,
                                &self.project,
                                &self.layout.viewport(),
                                admission,
                            )
                            .map_err(|error| carto_data::DataError::Other(error.to_string()))?;
                            Ok(())
                        },
                    )
                } else {
                    database.prepare_cancellable(&self.control, "map-export-snapshot-cancel")
                }
            })
            .transpose()?;
        if let Some(database) = &mut database {
            database.set_export_row_limit(self.control.clone(), 32 << 20);
        }
        let db = database.as_ref().map(DatabaseReadSnapshot::database);
        let mut terrain = Vec::new();
        terrain
            .try_reserve_exact(self.terrain.len())
            .map_err(|e| SessionError::Other(e.to_string()))?;
        let terrain_span = self.cancellation.phase(Phase::TerrainPrepare);
        for (id, capture) in std::mem::take(&mut self.terrain) {
            terrain.push((
                id,
                capture.prepare_in_snapshot(database.as_ref(), &self.control)?,
            ));
        }
        drop(terrain_span);
        // One bounded retained IR, independent of output DPI/tile count. Scene
        // admission validates the geometry/result bound before constructing it.
        let (scene_memory, admission) = match legacy_resources {
            Some(resources) => resources,
            None => SceneMemory::new(&self.control, false)?,
        };
        let scene_span = self.cancellation.phase(Phase::SceneBuild);
        let mut scene = if self.legacy_preview_sources
            && let Some(db) = db
        {
            carto_render::scene::build_legacy_export_scene(
                db,
                &self.project,
                &self.layout.viewport(),
                self.scene.clone(),
                admission,
            )?
        } else {
            build_export_scene(
                db,
                &self.project,
                &self.layout.viewport(),
                self.scene.clone(),
                admission,
            )?
        };
        for warning in source_warnings {
            if !scene.warnings.contains(&warning) {
                scene.warnings.push(warning);
            }
        }
        drop(scene_span);
        if let Some(snapshot) = &database {
            snapshot.validate()?;
        }
        // End the private read transaction on the worker, before returning the
        // short publication value. All queried geometry is now immutable IR.
        drop(database);
        guard.check()?;
        self.control.check_cancelled()?;
        if let Some(context) = &self.bounds_context {
            context.verify_raster_bounds(&self.proof, Some(&self.control))?;
        }
        Ok(PreparedMapExport {
            capture: self,
            terrain,
            scene,
            scene_memory,
        })
    }
}

impl PreparedMapExport {
    pub(crate) fn abort(mut self, error: SessionError) {
        let job = self.capture.job.take();
        let timing = self.capture.cancellation.timings();
        drop(self);
        if let Some(job) = job {
            let _ = job.finish::<()>(
                Err(error),
                Vec::new(),
                Some(serde_json::json!({"timings":timing})),
            );
        }
    }
    /// The export's job.
    pub fn job_id(&self) -> Option<&JobId> {
        self.capture.job_id()
    }
}

impl MapExportJob {
    /// The export's job.
    pub fn job_id(&self) -> Option<&JobId> {
        self.job.as_ref().map(JobHandle::id)
    }
    pub fn layout(&self) -> ExportLayout {
        self.layout
    }
    pub fn warnings(&self) -> &[String] {
        &self.scene.warnings
    }
}

impl MapExportJob {
    /// The actual immutable Final IR consumed by the CPU preview writer.
    pub(crate) fn display_list(&self) -> &DisplayList {
        &self.scene
    }
    pub(crate) fn label_preview_layout(&self) -> super::ExportLayout {
        self.layout
    }
}
