//! Shared terrain authoring, prepared elevation imports, and transient gestures.
//!
//! Inspect and prepare outside the session lock. Prepared sources own immutable
//! metadata and staging leases; open the native provider on its execution worker.
//! Preparation does not insert a layer or change document history. Session
//! commands commit prepared snapshots and validated edits in one undoable step.

pub use carto_data::terrain::{
    HeightStatistics, NativeElevationProvider, PreparedElevationSources, StatsMode,
    TerrainPrepareRequest, TerrainResolver, TerrainSourceInfo, TerrainSourceRequest,
    TerrainTileSelection, TerrainUrlResolver, inspect_elevation_source, prepare_elevation_sources,
};
pub use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainMemoryReservation, TerrainReadControl,
    TerrainReadError,
};

pub use crate::TerrainSourceOwnership;
use crate::{
    JobHandle, JobId, JobRequest, JobSpec, JobTicket, LayerSummary, Session, SessionError, Started,
    TerrainAssetStore,
};
mod catalog;
mod editor;
pub(crate) mod group_child;
mod prepare;
mod presets;
#[cfg(test)]
pub(crate) mod test_support;
pub use carto_core::Crs;
pub use carto_core::LayerId as MaskLayerId;
use carto_core::command::{AddLayer, ApplyTerrainEdit, MoveLayer, SetTerrainPreset};
pub use carto_core::terrain::*;
use carto_core::{Layer, LayerId, LayerKind};
pub use carto_data::terrain::fit_processing_grid;
pub use catalog::*;
pub use editor::*;
pub(crate) use presets::builtin_terrain_preset;
pub use presets::{builtin_generalization_presets, builtin_terrain_presets};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

fn error(message: impl Into<String>) -> SessionError {
    SessionError::Other(message.into())
}
fn diagnostics(errors: Vec<TerrainDiagnostic>) -> SessionError {
    error(
        errors
            .into_iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
            .join("; "),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TerrainGridRequest {
    Explicit { grid: ProcessingGrid },
    SourceExtent { crs: Crs, resolution_m: f64 },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainImportSpec {
    pub sources: Vec<TerrainSourceRequest>,
    pub ownership: TerrainSourceOwnership,
    pub processing: TerrainGridRequest,
    pub preprocessing: TerrainPreprocessing,
    pub map_scale_denominator: f64,
    /// None selects the versioned initial Classic + ShadeToColor descriptor.
    pub pipeline: Option<TerrainPipeline>,
    pub parent: Option<LayerId>,
    pub index: Option<usize>,
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TerrainSettings {
    pub map_scale_denominator: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainSummary {
    pub layer_id: String,
    pub document: TerrainDocument,
    pub diagnostics: Vec<TerrainDiagnostic>,
    pub source_details: Vec<String>,
    pub generation: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerrainEditToken {
    instance: u64,
    id: u64,
}
struct Preview {
    layer: LayerId,
    expected: TerrainDocument,
    replacement: TerrainDocument,
}
struct Lifecycle {
    alive: AtomicBool,
    writable: AtomicBool,
    jobs: Mutex<Vec<Weak<TerrainReadControl>>>,
}
/// Read-only worker snapshots remain usable for locked documents but must not
/// publish after their owning document closes or its session is replaced.
#[derive(Clone)]
pub(crate) struct TerrainReadGuard(Arc<Lifecycle>);
pub(crate) struct TerrainReadLease {
    guard: TerrainReadGuard,
    control: Arc<TerrainReadControl>,
}
impl TerrainReadLease {
    pub(crate) fn check(&self) -> Result<(), SessionError> {
        self.guard.check()?;
        self.control.check_cancelled()?;
        Ok(())
    }
}
impl TerrainReadGuard {
    /// Register preview work from its worker, without requiring an editable
    /// document or acquiring Session. Closing/replacing this document cancels
    /// the same shared token; immutable export snapshots use a separate lease.
    pub(crate) fn register(
        &self,
        control: &TerrainReadControl,
    ) -> Result<TerrainReadLease, SessionError> {
        self.check()?;
        control.check_cancelled()?;
        let control = Arc::new(control.clone());
        let mut jobs = self
            .0
            .jobs
            .lock()
            .map_err(|_| error("terrain job registry unavailable"))?;
        jobs.retain(|job| job.strong_count() > 0);
        if jobs.len() >= 4096 {
            return Err(error("too many terrain jobs for one document"));
        }
        // Close sets alive=false before acquiring this registry; either the
        // close cancels our registered token, or this second check refuses it.
        self.check()?;
        jobs.push(Arc::downgrade(&control));
        Ok(TerrainReadLease {
            guard: self.clone(),
            control,
        })
    }
    pub(crate) fn check(&self) -> Result<(), SessionError> {
        if self.0.alive.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(SessionError::Cancelled)
        }
    }
}
impl Default for Lifecycle {
    fn default() -> Self {
        Self {
            alive: AtomicBool::new(true),
            writable: AtomicBool::new(true),
            jobs: Mutex::new(Vec::new()),
        }
    }
}
impl Lifecycle {
    fn check(&self) -> Result<(), SessionError> {
        if !self.alive.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        if !self.writable.load(Ordering::Acquire) {
            return Err(SessionError::TerrainReadOnly);
        }
        Ok(())
    }
    fn cancel_jobs(&self) {
        for job in self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .filter_map(|w| w.upgrade())
        {
            job.cancel();
        }
    }
}
impl Drop for Lifecycle {
    fn drop(&mut self) {
        self.cancel_jobs();
    }
}
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);
pub(crate) struct TerrainAuthoringState {
    instance: u64,
    lifecycle: Arc<Lifecycle>,
    pub(crate) source_verifications: crate::terrain_assets::TerrainVerificationRegistry,
    generation: u64,
    next_token: u64,
    previews: BTreeMap<u64, Preview>,
    comparisons: std::collections::HashMap<LayerId, TerrainEditorBaseline>,
    /// The originals `terrain.compare.toggle` captured for the agent (#328),
    /// per layer: kept across edits (unlike `comparisons`), checked against
    /// the current document whenever used, dropped when authoring closes.
    editor_baselines: std::collections::HashMap<LayerId, TerrainEditorBaseline>,
}
impl Default for TerrainAuthoringState {
    fn default() -> Self {
        Self {
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            lifecycle: Arc::default(),
            source_verifications: Default::default(),
            generation: 0,
            next_token: 0,
            previews: BTreeMap::new(),
            comparisons: std::collections::HashMap::new(),
            editor_baselines: std::collections::HashMap::new(),
        }
    }
}
impl Drop for TerrainAuthoringState {
    fn drop(&mut self) {
        self.lifecycle.alive.store(false, Ordering::Release);
        self.lifecycle.cancel_jobs();
    }
}

/// Read-only durable input/dependency inventory. No filesystem, database or
/// projection resolution is performed while presenting these recorded values.
pub fn terrain_source_details(document: &TerrainDocument) -> Vec<String> {
    let mut details = vec!["Offline support: managed local DEM copies and already-local linked files, with the recorded PROJ installation and grids available. Remote acquisition, replacement/relinking and automatic projection-grid downloads are outside this contract.".into()];
    if let Some(processing) = &document.processing {
        let grid = &processing.grid;
        details.push(format!(
            "Fixed processing grid: {} · {} × {} cells · {} m · origin [{}, {}]",
            grid.crs.to_auth_string(),
            grid.width,
            grid.height,
            grid.resolution_m,
            grid.origin[0],
            grid.origin[1]
        ));
    }
    for source in &document.sources {
        let location = match &source.location {
            TerrainLocation::Managed { file } => format!(
                "Managed package asset {} ({} bytes); portable with this map package",
                file.path, file.bytes
            ),
            TerrainLocation::LinkedFile { path } => format!(
                "Linked local file {path}; not portable — retain this exact file at this path"
            ),
            TerrainLocation::Https { .. } | TerrainLocation::TerrainTiles { .. } => {
                "Remote source; cold offline use is not qualified by the local-input contract"
                    .into()
            }
            TerrainLocation::LegacyRaster { .. } => {
                "Unresolved legacy source; import a new terrain layer to compute relief".into()
            }
        };
        details.push(format!("{location}\nSource ID: {}", source.id.0));
        let units = match source.band.vertical_unit {
            VerticalUnit::Metres => "metres",
            VerticalUnit::InternationalFeet => "international feet",
            VerticalUnit::UsSurveyFeet => "US survey feet",
            VerticalUnit::Unknown => "unknown units",
        };
        details.push(format!(
            "Band {} · {units} · scale {} · offset {}",
            source.band.band, source.band.scale, source.band.offset
        ));
        if let Some(SourceRevision::Sha256 { value }) = &source.revision {
            details.push(format!("Recorded source SHA-256: {value}"));
        }
        if let Some(prepared) = &source.preparation {
            let operation = &prepared.horizontal_operation;
            details.push(format!(
                "Dependency manifest: {} · SHA-256 {}",
                prepared.dependency_manifest.path, prepared.dependency_manifest.sha256
            ));
            details.push(format!(
                "Recorded PROJ {} · proj.db SHA-256 {} · {} required grid(s)",
                operation.proj_version,
                operation.proj_db_sha256,
                operation.grids.len()
            ));
            for grid in &operation.grids {
                details.push(format!(
                    "Required projection grid: {} · SHA-256 {}",
                    grid.name, grid.sha256
                ));
            }
        }
    }
    details
}

/// Captured under the session mutex, consumed on a worker. Owns no Session or native dataset.
pub struct TerrainImportSnapshot {
    instance: u64,
    lifecycle: Arc<Lifecycle>,
    control: Arc<TerrainReadControl>,
    destination: Vec<LayerId>,
    store: TerrainAssetStore,
    source_store: TerrainAssetStore,
    resolver: TerrainResolver,
    spec: TerrainImportSpec,
    /// The import's job (#497), queued until `prepare` starts it.
    job: Option<JobHandle>,
}
pub struct PreparedTerrainImport {
    instance: u64,
    lifecycle: Arc<Lifecycle>,
    control: Arc<TerrainReadControl>,
    destination: Vec<LayerId>,
    parent: Option<LayerId>,
    index: Option<usize>,
    document: TerrainDocument,
    /// Keeps temporary immutable acquired data alive until commit or discard.
    _sources: PreparedElevationSources,
    _store: TerrainAssetStore,
    _source_store: Option<TerrainAssetStore>,
    warnings: Vec<String>,
    /// Ended by `commit_terrain_import`; dropping an uncommitted import
    /// ends it through the handle's `Drop`.
    job: Option<JobHandle>,
}
impl PreparedTerrainImport {
    /// The import's job.
    pub fn job_id(&self) -> Option<&JobId> {
        self.job.as_ref().map(JobHandle::id)
    }
    pub fn document(&self) -> &TerrainDocument {
        &self.document
    }
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
    /// The import's job, for a caller that ends it itself (#318's source
    /// changes commit through [`Session::commit_terrain_source_change`]).
    pub(crate) fn take_job(&mut self) -> Option<JobHandle> {
        self.job.take()
    }
    /// Whether the import's read control was cancelled.
    pub(crate) fn is_cancelled(&self) -> bool {
        self.control.check_cancelled().is_err()
    }
}

/// The shared local-only resolver, retained for callers configuring a snapshot.
pub(crate) fn local_only_url_resolver() -> Arc<TerrainUrlResolver> {
    TerrainResolver::local_only(None)
        .url_resolver
        .expect("local-only resolver")
}

/// Typed refusal from the source resolver; source diagnostics cannot invent it.
pub(crate) fn is_remote_refusal(error: &SessionError) -> bool {
    matches!(
        error,
        SessionError::Terrain(TerrainReadError::NetworkRequired)
    )
}

impl TerrainImportSnapshot {
    /// An ephemeral authenticated/test resolver; never serialized into the project.
    pub fn with_url_resolver(mut self, resolver: Arc<TerrainUrlResolver>) -> Self {
        self.resolver.url_resolver = Some(resolver);
        self
    }
    /// The import's job.
    pub fn job_id(&self) -> Option<&JobId> {
        self.job.as_ref().map(JobHandle::id)
    }
    /// Replace the sources (#353): a catalog acquisition captures the
    /// snapshot under the lock before its tiles are downloaded, and fills
    /// them in off the lock.
    pub(crate) fn set_sources(&mut self, sources: Vec<TerrainSourceRequest>) {
        self.spec.sources = sources;
    }
    /// Replace the processing grid request (#352): a tiled acquisition
    /// knows its exact pixel grid only after the mosaic is written.
    pub(crate) fn set_processing(&mut self, processing: TerrainGridRequest) {
        self.spec.processing = processing;
    }
    /// Starts the import's job (stage `prepare`); a failure ends it.
    pub fn prepare(mut self) -> Result<PreparedTerrainImport, SessionError> {
        let job = self.job.take();
        if let Some(job) = &job {
            // The control is the UI's cancel: while #325 holds the job it
            // cancels the queued job (`start_unless_cancelled`).
            let control = &self.control;
            if let Err(error) = job.start_unless_cancelled(&|| control.check_cancelled().is_err()) {
                return Err(control.check_cancelled().err().map_or(error, Into::into));
            }
            job.progress("prepare", 0, None);
        }
        let control = self.control.clone();
        match (self.prepare_unrecorded(), job) {
            (Ok(mut prepared), job) => {
                prepared.job = job;
                Ok(prepared)
            }
            // A cancel ends the job `cancelled` whatever error the read
            // turned it into.
            (Err(error), Some(job)) => {
                let error = if control.check_cancelled().is_err() {
                    SessionError::Cancelled
                } else {
                    error
                };
                job.finish(Err(error), Vec::new(), None)
            }
            (Err(error), None) => Err(error),
        }
    }
    fn prepare_unrecorded(mut self) -> Result<PreparedTerrainImport, SessionError> {
        self.lifecycle.check()?;
        self.control.check_cancelled()?;
        let managed = self
            .spec
            .sources
            .iter()
            .filter_map(|r| match &r.location {
                TerrainLocation::Managed { file } => Some(file.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let source_store = if managed.is_empty() {
            None
        } else {
            let store = self.source_store.materialize(&managed, &self.control)?;
            self.resolver.package_dir = Some(store.root()?.path().to_path_buf());
            Some(store)
        };
        let grid = match &self.spec.processing {
            TerrainGridRequest::Explicit { grid } => grid.clone(),
            TerrainGridRequest::SourceExtent { crs, resolution_m } => {
                let infos = self
                    .spec
                    .sources
                    .iter()
                    .map(|source| {
                        inspect_elevation_source(
                            source,
                            &self.resolver,
                            StatsMode::None,
                            &self.control,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                fit_processing_grid(&infos, crs, *resolution_m, &self.control)?
            }
        };
        let prepared = prepare_elevation_sources(
            &TerrainPrepareRequest {
                sources: self.spec.sources,
                grid: grid.clone(),
                preprocessing: self.spec.preprocessing.clone(),
            },
            &self.resolver,
            &self.control,
        )?;
        if let TerrainGridRequest::SourceExtent { crs, resolution_m } = &self.spec.processing
            && fit_processing_grid(prepared.sources(), crs, *resolution_m, &self.control)? != grid
        {
            return Err(error(
                "source extent changed during preparation; inspect and prepare again",
            ));
        }
        let (sources, managed_files) = self.store.persist_prepared(
            &prepared,
            &self.resolver,
            self.spec.ownership,
            &self.control,
        )?;
        let document = TerrainDocument {
            version: TERRAIN_VERSION,
            sources,
            processing: Some(TerrainProcessing {
                grid,
                selection: ProcessingSelection::Explicit,
            }),
            preprocessing: Some(self.spec.preprocessing),
            map_scale_denominator: Some(self.spec.map_scale_denominator),
            pipeline: self.spec.pipeline.unwrap_or_else(initial_pipeline),
            managed_files,
            legacy_notes: vec![],
            legacy: None,
        };
        document.validate_storage().map_err(diagnostics)?;
        self.lifecycle.check()?;
        self.control.check_cancelled()?;
        let warnings = prepared
            .sources()
            .iter()
            .flat_map(|s| s.warnings.iter().cloned())
            .collect();
        Ok(PreparedTerrainImport {
            instance: self.instance,
            lifecycle: self.lifecycle,
            control: self.control,
            destination: self.destination,
            parent: self.spec.parent,
            index: self.spec.index,
            document,
            _sources: prepared,
            _store: self.store,
            _source_store: source_store,
            warnings,
            job: None,
        })
    }
}

pub fn initial_pipeline() -> TerrainPipeline {
    let shade = TerrainNodeId::new();
    let color = TerrainNodeId::new();
    TerrainPipeline {
        version: PIPELINE_VERSION,
        nodes: vec![
            TerrainNode {
                id: shade,
                enabled: true,
                bypass: None,
                operation: TerrainOperation::Classic {
                    elevation: TerrainInput::OriginalElevation,
                    algorithm: ClassicAlgorithm::LegacyHornLambertV0,
                    azimuth_deg: 315.,
                    altitude_deg: 45.,
                    z_factor: 1.,
                },
            },
            TerrainNode {
                id: color,
                enabled: true,
                bypass: None,
                operation: TerrainOperation::ShadeToColorV1 {
                    shade: TerrainInput::Node { id: shade },
                },
            },
        ],
        output: TerrainInput::Node { id: color },
    }
}

impl Session {
    pub fn terrain_document(&self, id: &str) -> Result<TerrainDocument, SessionError> {
        let id = self.existing_layer(id)?;
        match &self
            .project
            .layer(id)
            .ok_or_else(|| error("terrain layer disappeared"))?
            .kind
        {
            LayerKind::Terrain { document } => Ok(document.clone()),
            _ => Err(error("layer is not terrain")),
        }
    }
    fn active_terrain_preview(
        &self,
        layer: LayerId,
        durable: &TerrainDocument,
    ) -> Option<&Preview> {
        self.terrain_authoring.previews.values().rev().find(|p| {
            p.layer == layer && &p.expected == durable && self.project.lock_holder(layer).is_none()
        })
    }
    /// Latest still-valid transient authoring state, without cloning or I/O.
    pub(crate) fn terrain_render_document<'a>(
        &'a self,
        layer: LayerId,
        durable: &'a TerrainDocument,
    ) -> &'a TerrainDocument {
        if let Some(baseline) = self.terrain_authoring.comparisons.get(&layer)
            && baseline.matches(self, layer, durable)
        {
            return &baseline.document;
        }
        self.active_terrain_preview(layer, durable)
            .map_or(durable, |p| &p.replacement)
    }
    /// Editing quality belongs to the shared session, independently of canvas
    /// gestures. An active token affects only its layer; immutable exports keep
    /// the quality explicitly supplied by their own capture policy.
    pub(crate) fn terrain_render_quality(
        &self,
        layer: LayerId,
        durable: &TerrainDocument,
        requested: TerrainQuality,
    ) -> TerrainQuality {
        if self.terrain_authoring.comparisons.contains_key(&layer) {
            TerrainQuality::Final
        } else if self.active_terrain_preview(layer, durable).is_some() {
            TerrainQuality::Preview
        } else {
            requested
        }
    }
    /// Lock/model changes revoke affected gestures immediately, including when
    /// no canvas draw follows the command. Unlocking cannot resurrect a preview.
    pub(crate) fn revoke_invalid_terrain_previews(&mut self) {
        let comparisons = std::mem::take(&mut self.terrain_authoring.comparisons);
        self.terrain_authoring.comparisons = comparisons
            .into_iter()
            .filter(|(id, baseline)| {
                self.project.layer(*id).is_some_and(|layer| {
                    matches!(&layer.kind,
                LayerKind::Terrain { document } if baseline.matches(self, *id, document))
                })
            })
            .collect();
        let before = self.terrain_authoring.previews.len();
        let project = &self.project;
        self.terrain_authoring.previews.retain(|_, preview| {
            project.lock_holder(preview.layer).is_none()
                && project.layer(preview.layer).is_some_and(|layer| {
                    matches!(&layer.kind, LayerKind::Terrain { document } if document == &preview.expected)
                })
        });
        if before != self.terrain_authoring.previews.len() {
            self.terrain_authoring.generation = self.terrain_authoring.generation.wrapping_add(1);
        }
    }
    pub fn validate_terrain_document(document: &TerrainDocument) -> Vec<TerrainDiagnostic> {
        document.validate_storage().err().unwrap_or_default()
    }
    pub fn terrain_summary(&self, id: &str) -> Result<TerrainSummary, SessionError> {
        let document = self.terrain_document(id)?;
        let mut diagnostics = Self::validate_terrain_document(&document);
        for file in &document.managed_files {
            if let Err(e) = self.terrain_assets.require(std::slice::from_ref(file)) {
                diagnostics.push(TerrainDiagnostic {
                    code: TerrainErrorCode::MissingSourceMetadata,
                    path: file.path.clone(),
                    message: e.to_string(),
                });
            }
        }
        for mask in self.terrain_mask_metadata(id)? {
            if let Some(message) = mask.diagnostic {
                diagnostics.push(TerrainDiagnostic {
                    code: TerrainErrorCode::DanglingInput,
                    path: format!("pipeline.nodes.{}", mask.node.0),
                    message,
                });
            }
        }
        Ok(TerrainSummary {
            source_details: terrain_source_details(&document),
            layer_id: id.into(),
            document,
            diagnostics,
            generation: self.terrain_generation(),
        })
    }
    pub fn terrain_settings(&self, id: &str) -> Result<TerrainSettings, SessionError> {
        Ok(TerrainSettings {
            map_scale_denominator: self
                .terrain_document(id)?
                .map_scale_denominator
                .ok_or_else(|| error("legacy terrain map scale is unresolved"))?,
        })
    }
    pub(crate) fn terrain_read_guard(&self) -> Result<TerrainReadGuard, SessionError> {
        let guard = TerrainReadGuard(self.terrain_authoring.lifecycle.clone());
        guard.check()?;
        Ok(guard)
    }
    pub(crate) fn terrain_instance(&self) -> u64 {
        self.terrain_authoring.instance
    }
    pub fn terrain_generation(&self) -> u64 {
        self.terrain_authoring.generation
    }
    pub(crate) fn invalidate_terrain_edits(&mut self) {
        self.terrain_authoring.previews.clear();
        self.terrain_authoring.comparisons.clear();
        self.terrain_authoring.generation = self.terrain_authoring.generation.wrapping_add(1);
        self.terrain_model_changed();
    }
    pub fn set_terrain_edit_permission(&mut self, writable: bool) {
        self.terrain_authoring
            .lifecycle
            .writable
            .store(writable, Ordering::Release);
        if !writable {
            self.terrain_authoring.lifecycle.cancel_jobs();
            self.invalidate_terrain_edits();
        }
    }
    pub fn close_terrain_authoring(&mut self) {
        if let Some(controller) = self.terrain_scene.take() {
            controller.close();
            self.scene.set_terrain_source(None);
        }
        self.terrain_authoring
            .lifecycle
            .alive
            .store(false, Ordering::Release);
        self.terrain_authoring.lifecycle.cancel_jobs();
        self.terrain_authoring.editor_baselines.clear();
        self.invalidate_terrain_edits();
    }
    pub(crate) fn terrain_writable(&self) -> Result<(), SessionError> {
        self.terrain_authoring.lifecycle.check()
    }
    /// Require local physical inputs for terrain or generated terrain vectors.
    /// Traverses the actual linked VRT descriptors with the shared acquisition
    /// parser. A saved dependency manifest is evidence of a previous preparation,
    /// not authority for descriptor contents now. Missing/malformed inputs fail
    /// closed. Workers must also retain a local-only resolver against races.
    pub fn validate_local_terrain_input(
        &self,
        id: &str,
        control: &TerrainReadControl,
    ) -> Result<(), SessionError> {
        let layer = self.existing_layer(id)?;
        let (sources, files) = match &self
            .project
            .layer(layer)
            .ok_or_else(|| error("terrain source layer disappeared"))?
            .kind
        {
            LayerKind::Terrain { document } => (&document.sources, &document.managed_files),
            LayerKind::Vector {
                source:
                    carto_core::VectorSource::Table {
                        derived: Some(derived),
                        ..
                    },
                ..
            } => (&derived.input.sources, &derived.input.managed_files),
            _ => return Err(error("select a terrain or generated terrain-vector layer")),
        };
        let materialized = self.terrain_assets.materialize(files, control)?;
        let root = materialized.root()?;
        carto_data::terrain::validate_local_elevation_sources(
            sources,
            Some(root.path().to_path_buf()),
            control,
        )?;
        Ok(())
    }
    pub(crate) fn terrain_destination(
        &self,
        parent: Option<LayerId>,
    ) -> Result<Vec<LayerId>, SessionError> {
        if let Some(parent) = parent {
            let layer = self
                .project
                .layer(parent)
                .ok_or_else(|| error("terrain destination group no longer exists"))?;
            if !layer.is_group() {
                return Err(error("terrain destination is not a group"));
            }
            self.check_unlocked(parent)?;
            return Ok(self
                .project
                .lineage(parent)
                .into_iter()
                .map(|l| l.id)
                .collect());
        }
        Ok(vec![])
    }
    pub fn snapshot_terrain_import(
        &self,
        spec: TerrainImportSpec,
        control: TerrainReadControl,
    ) -> Result<TerrainImportSnapshot, SessionError> {
        self.snapshot_terrain_import_job(spec, control, JobRequest::default())?
            .into_new()
    }
    /// [`snapshot_terrain_import`](Self::snapshot_terrain_import) as an
    /// import job (#497, `terrain.layer.import`): queued here, started by
    /// `prepare` and ended by `commit_terrain_import` (result
    /// `{"layer_id": …}`). Cancelling the job cancels `control`. A retried
    /// idempotency key returns the existing job and captures nothing.
    pub fn snapshot_terrain_import_job(
        &self,
        spec: TerrainImportSpec,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<TerrainImportSnapshot>, SessionError> {
        self.snapshot_terrain_import_registered(
            "terrain.layer.import",
            spec,
            control,
            request,
            false,
        )
    }
    /// [`snapshot_terrain_import_job`](Self::snapshot_terrain_import_job)
    /// under `operation` (`terrain.layer.import` or `terrain.layer_url.import`),
    /// marked inline when the caller prepares and commits inside one session
    /// call (#328's capability handlers).
    pub(crate) fn snapshot_terrain_import_registered(
        &self,
        operation: &'static str,
        spec: TerrainImportSpec,
        control: TerrainReadControl,
        request: JobRequest,
        inline: bool,
    ) -> Result<Started<TerrainImportSnapshot>, SessionError> {
        let cancel = control.clone();
        let mut spec_job = JobSpec::import(operation, request)
            .labelled("Import terrain")
            .on_cancel(move || cancel.cancel());
        if inline {
            spec_job = spec_job.run_inline();
        }
        let handle = match self
            .register_job_with_read_cancellation(spec_job, control.cancellation_token())?
        {
            JobTicket::New(handle) => handle,
            JobTicket::Existing(record) => return Ok(Started::Existing(record)),
        };
        match self.snapshot_terrain_import_unrecorded(spec, control) {
            Ok(mut snapshot) => {
                snapshot.job = Some(handle);
                Ok(Started::New(snapshot))
            }
            // This phase has not prepared files or applied any Command yet.
            // Return the typed cancellation already recorded by JobHandle.
            Err(SessionError::Terrain(TerrainReadError::Cancelled)) => {
                handle.finish(Err(SessionError::Cancelled), Vec::new(), None)
            }
            Err(error) => handle.finish(Err(error), Vec::new(), None),
        }
    }
    pub(crate) fn snapshot_terrain_import_unrecorded(
        &self,
        spec: TerrainImportSpec,
        control: TerrainReadControl,
    ) -> Result<TerrainImportSnapshot, SessionError> {
        self.terrain_writable()?;
        control.check_cancelled()?;
        if !spec.map_scale_denominator.is_finite() || spec.map_scale_denominator <= 0. {
            return Err(error("map scale must be positive and finite"));
        }
        if let Some(pipeline) = &spec.pipeline {
            pipeline.validate().map_err(diagnostics)?;
        }
        let destination = self.terrain_destination(spec.parent)?;
        let control = Arc::new(control);
        let mut jobs = self
            .terrain_authoring
            .lifecycle
            .jobs
            .lock()
            .map_err(|_| error("terrain job registry unavailable"))?;
        jobs.retain(|job| job.strong_count() > 0);
        jobs.push(Arc::downgrade(&control));
        Ok(TerrainImportSnapshot {
            instance: self.terrain_authoring.instance,
            lifecycle: self.terrain_authoring.lifecycle.clone(),
            control,
            destination,
            store: TerrainAssetStore::default(),
            source_store: self.terrain_assets.clone(),
            resolver: TerrainResolver {
                package_dir: self.package_dir.clone(),
                url_resolver: None,
            },
            spec,
            job: None,
        })
    }
    pub fn commit_terrain_import(
        &mut self,
        mut prepared: PreparedTerrainImport,
        name: &str,
    ) -> Result<LayerSummary, SessionError> {
        let Some(job) = prepared.job.take() else {
            return self.commit_terrain_import_unrecorded(
                prepared,
                name,
                "Add terrain",
                None,
                None,
            );
        };
        job.progress("commit", 0, None);
        let result =
            self.commit_terrain_import_unrecorded(prepared, name, "Add terrain", None, None);
        let value = result
            .as_ref()
            .ok()
            .map(|layer| serde_json::json!({ "layer_id": layer.id }));
        job.finish(result, Vec::new(), value)
    }
    /// Commit `prepared` as one Undo step named `label`, the new layer
    /// carrying `source` (#57; a catalog acquisition's snapshot, #353) in
    /// the same step. The caller ends any job itself.
    pub(crate) fn commit_terrain_import_as(
        &mut self,
        prepared: PreparedTerrainImport,
        name: &str,
        label: &str,
        source: Option<carto_core::LayerSource>,
        publication: Option<&carto_core::command::CommitControl>,
    ) -> Result<LayerSummary, SessionError> {
        self.commit_terrain_import_unrecorded(prepared, name, label, source, publication)
    }
    fn commit_terrain_import_unrecorded(
        &mut self,
        prepared: PreparedTerrainImport,
        name: &str,
        label: &str,
        source: Option<carto_core::LayerSource>,
        publication: Option<&carto_core::command::CommitControl>,
    ) -> Result<LayerSummary, SessionError> {
        self.terrain_writable()?;
        prepared.lifecycle.check()?;
        prepared.control.check_cancelled()?;
        if self.terrain_authoring.instance != prepared.instance
            || !Arc::ptr_eq(&self.terrain_authoring.lifecycle, &prepared.lifecycle)
        {
            return Err(error("prepared terrain belongs to a different document"));
        }
        if self.terrain_destination(prepared.parent)? != prepared.destination {
            return Err(error("terrain destination changed during preparation"));
        }
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return Err(error("terrain layer needs a nonempty printable name"));
        }
        prepared.document.validate_storage().map_err(diagnostics)?;
        let mut assets = Some(
            self.terrain_assets
                .prepare_adoption(&prepared._store, &prepared.document.managed_files)?,
        );
        let mut layer = Layer::new(
            name,
            LayerKind::Terrain {
                document: prepared.document,
            },
        );
        layer.source = source;
        let id = layer.id;
        #[cfg(test)]
        let gate = self.terrain_job_before_publication.take();
        let current_assets = &mut self.terrain_assets;
        let result = self.history.transaction_for_with_job_publication(
            &mut self.project,
            label,
            None,
            publication,
            |h, p| {
                h.execute(
                    p,
                    Box::new(AddLayer {
                        layer,
                        index: prepared.index,
                    }),
                )?;
                if prepared.parent.is_some() {
                    h.execute(
                        p,
                        Box::new(MoveLayer::new(
                            id,
                            prepared.parent,
                            prepared.index.unwrap_or(usize::MAX),
                        )),
                    )?;
                }
                #[cfg(test)]
                if let Some(gate) = gate {
                    gate.hold();
                }
                Ok::<_, SessionError>(())
            },
            || {
                assets
                    .take()
                    .map(|assets| std::mem::replace(current_assets, assets))
            },
        );
        if result.is_err() && self.project.layer(id).is_some() {
            // Keep actual partial publication recoverable if compensation
            // failed. The error/History integrity revision remain factual;
            // retaining its referenced data is not a successful completion.
            if let Some(assets) = assets.take() {
                self.terrain_assets = assets;
            }
        }
        let (_, displaced_assets) = result?;
        drop(displaced_assets);
        self.invalidate_terrain_edits();
        self.list_layers()
            .into_iter()
            .find(|l| l.id == id.to_string())
            .ok_or_else(|| error("new terrain layer unavailable"))
    }
    /// Swap terrain layer `layer`'s sources and managed files for those of
    /// `prepared` (#318: replace, relink, copy into the map, prepare
    /// offline) as one Undo step named by `kind`, with the layer's source
    /// record going from `old_source` to `new_source` in the same step. The
    /// replacement is `expected` with only `sources` and `managed_files`
    /// taken from the prepared document: pipeline, processing grid,
    /// preprocessing, map scale and legacy notes carry over. Refused, with
    /// nothing changed, when the document closed or was replaced, the layer
    /// is locked or its terrain document is no longer `expected` (edits
    /// elsewhere are kept). The caller ends any job itself. Returns the new
    /// document.
    pub(crate) fn commit_terrain_source_change(
        &mut self,
        prepared: PreparedTerrainImport,
        layer: LayerId,
        kind: carto_core::command::TerrainSourceChangeKind,
        expected: TerrainDocument,
        old_source: Option<carto_core::LayerSource>,
        new_source: Option<carto_core::LayerSource>,
    ) -> Result<TerrainDocument, SessionError> {
        self.terrain_writable()?;
        prepared.lifecycle.check()?;
        prepared.control.check_cancelled()?;
        if self.terrain_authoring.instance != prepared.instance
            || !Arc::ptr_eq(&self.terrain_authoring.lifecycle, &prepared.lifecycle)
        {
            return Err(error("prepared terrain belongs to a different document"));
        }
        self.check_unlocked(layer)?;
        let name = self
            .project
            .layer(layer)
            .map(|l| l.name.clone())
            .ok_or_else(|| SessionError::LayerNotFound(layer.to_string()))?;
        if self.terrain_document(&layer.to_string())? != expected {
            return Err(error(
                "the terrain layer changed while its new source was prepared; prepare again",
            ));
        }
        let mut replacement = expected.clone();
        replacement.sources = prepared.document.sources.clone();
        replacement.managed_files = prepared.document.managed_files.clone();
        replacement.validate_storage().map_err(diagnostics)?;
        let mut assets = Some(
            self.terrain_assets
                .prepare_adoption(&prepared._store, &replacement.managed_files)?,
        );
        let command = carto_core::command::SetTerrainSource::new(
            layer,
            kind,
            expected,
            replacement.clone(),
            old_source,
            new_source,
        );
        let current_assets = &mut self.terrain_assets;
        let result = self.history.transaction_for_with_publication(
            &mut self.project,
            kind.label(&name),
            None,
            |h, p| {
                h.execute(p, Box::new(command))?;
                Ok::<_, SessionError>(())
            },
            || {
                assets
                    .take()
                    .map(|assets| std::mem::replace(current_assets, assets))
            },
        );
        if result.is_err()
            && self
                .terrain_document(&layer.to_string())
                .is_ok_and(|d| d == replacement)
            && let Some(assets) = assets.take()
        {
            // Keep a partial publication's referenced data recoverable.
            self.terrain_assets = assets;
        }
        let (_, displaced_assets) = result?;
        drop(displaced_assets);
        drop(prepared);
        self.invalidate_terrain_edits();
        Ok(replacement)
    }
    pub fn apply_terrain_edit(&mut self, edit: TerrainEdit) -> Result<bool, SessionError> {
        let command = self.prepare_terrain_replacement(edit)?;
        self.execute_terrain_command(command)
    }
    fn edit_terrain(
        &mut self,
        id: &str,
        edit: impl FnOnce(&mut TerrainDocument) -> Result<(), SessionError>,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_terrain_edit(id, edit)?;
        self.execute_terrain_command(command)
    }
    pub fn set_terrain_pipeline(
        &mut self,
        id: &str,
        pipeline: TerrainPipeline,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_terrain_pipeline(id, pipeline, None)?;
        self.execute_terrain_command(command)
    }
    pub fn set_terrain_node(&mut self, id: &str, node: TerrainNode) -> Result<bool, SessionError> {
        let command = self.prepare_terrain_node(id, node)?;
        self.execute_terrain_command(command)
    }
    pub fn reorder_terrain_nodes(
        &mut self,
        id: &str,
        order: &[TerrainNodeId],
    ) -> Result<bool, SessionError> {
        let command = self.prepare_terrain_node_order(id, order)?;
        self.execute_terrain_command(command)
    }
    pub fn set_terrain_node_enabled(
        &mut self,
        id: &str,
        node: TerrainNodeId,
        enabled: bool,
        bypass: Option<TerrainInput>,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_terrain_node_enabled(id, node, enabled, bypass)?;
        self.execute_terrain_command(command)
    }
    pub fn set_terrain_settings(
        &mut self,
        id: &str,
        settings: TerrainSettings,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_terrain_scale(id, settings.map_scale_denominator)?;
        self.execute_terrain_command(command)
    }
    pub fn remove_terrain_layer(&mut self, id: &str) -> Result<(), SessionError> {
        self.terrain_writable()?;
        self.terrain_document(id)?;
        self.remove_layer(id)
    }

    pub fn begin_terrain_edit(&mut self, id: &str) -> Result<TerrainEditToken, SessionError> {
        self.terrain_writable()?;
        let layer = self.existing_layer(id)?;
        self.check_unlocked(layer)?;
        let expected = self.terrain_document(id)?;
        self.terrain_authoring
            .previews
            .retain(|_, p| p.layer != layer);
        self.terrain_authoring.next_token = self.terrain_authoring.next_token.wrapping_add(1);
        let token = TerrainEditToken {
            instance: self.terrain_authoring.instance,
            id: self.terrain_authoring.next_token,
        };
        self.terrain_authoring.previews.insert(
            token.id,
            Preview {
                layer,
                replacement: expected.clone(),
                expected,
            },
        );
        self.terrain_model_changed();
        Ok(token)
    }
    fn check_token(&self, token: TerrainEditToken) -> Result<&Preview, SessionError> {
        self.terrain_writable()?;
        if token.instance != self.terrain_authoring.instance {
            return Err(error("terrain gesture belongs to a different document"));
        }
        let p = self
            .terrain_authoring
            .previews
            .get(&token.id)
            .ok_or_else(|| error("terrain gesture has ended"))?;
        self.check_unlocked(p.layer)?;
        if self.terrain_document(&p.layer.to_string())? != p.expected {
            return Err(error("terrain changed during the gesture"));
        }
        Ok(p)
    }
    pub fn preview_terrain_settings(
        &mut self,
        token: TerrainEditToken,
        settings: TerrainSettings,
    ) -> Result<(), SessionError> {
        let p = self.check_token(token)?;
        let mut candidate = p.replacement.clone();
        candidate.map_scale_denominator = Some(settings.map_scale_denominator);
        candidate.validate_storage().map_err(diagnostics)?;
        self.terrain_authoring
            .previews
            .get_mut(&token.id)
            .ok_or_else(|| error("terrain gesture has ended"))?
            .replacement = candidate;
        self.terrain_authoring.generation = self.terrain_authoring.generation.wrapping_add(1);
        self.terrain_model_changed();
        Ok(())
    }
    pub fn terrain_preview(
        &self,
        token: TerrainEditToken,
    ) -> Result<TerrainDocument, SessionError> {
        Ok(self.check_token(token)?.replacement.clone())
    }
    pub fn commit_terrain_edit(&mut self, token: TerrainEditToken) -> Result<bool, SessionError> {
        if let Err(e) = self.check_token(token) {
            if token.instance == self.terrain_authoring.instance {
                self.terrain_authoring.previews.remove(&token.id);
                self.terrain_model_changed();
            }
            return Err(e);
        }
        let p = self
            .terrain_authoring
            .previews
            .remove(&token.id)
            .ok_or_else(|| error("terrain gesture has ended"))?;
        self.apply_terrain_edit(TerrainEdit {
            layer: p.layer,
            expected: p.expected,
            replacement: p.replacement,
        })
    }
    pub fn cancel_terrain_edit(&mut self, token: TerrainEditToken) {
        if token.instance == self.terrain_authoring.instance
            && self.terrain_authoring.previews.remove(&token.id).is_some()
        {
            self.terrain_authoring.generation = self.terrain_authoring.generation.wrapping_add(1);
            self.terrain_model_changed();
        }
    }
    pub fn list_terrain_presets(&self) -> Vec<TerrainPreset> {
        self.project.terrain_presets.values().cloned().collect()
    }
    pub fn put_terrain_preset(&mut self, preset: TerrainPreset) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        preset.validate().map_err(diagnostics)?;
        let expected = self.project.terrain_presets.get(&preset.id).cloned();
        if expected.as_ref() == Some(&preset) {
            return Ok(false);
        }
        let revision = expected
            .as_ref()
            .map_or(Some(1), |p| p.revision.checked_add(1))
            .ok_or_else(|| error("terrain preset revision exhausted"))?;
        if preset.revision != revision {
            return Err(error(
                "terrain preset revision is stale; reload the current preset",
            ));
        }
        self.history.execute(
            &mut self.project,
            Box::new(SetTerrainPreset {
                name: preset.id.clone(),
                expected,
                replacement: Some(preset),
            }),
        )?;
        Ok(true)
    }
    pub fn save_terrain_preset(&mut self, id: &str, name: &str) -> Result<bool, SessionError> {
        let document = self.terrain_document(id)?;
        let revision = self
            .project
            .terrain_presets
            .get(name)
            .map_or(Some(1), |p| p.revision.checked_add(1))
            .ok_or_else(|| error("terrain preset revision exhausted"))?;
        if self.project.terrain_presets.get(name).is_some_and(|p| {
            p.pipeline == document.pipeline
                && Some(p.map_scale_denominator) == document.map_scale_denominator
        }) {
            self.terrain_writable()?;
            return Ok(false);
        }
        self.put_terrain_preset(TerrainPreset {
            version: PRESET_VERSION,
            id: name.into(),
            revision,
            pipeline: document.pipeline,
            map_scale_denominator: document
                .map_scale_denominator
                .ok_or_else(|| error("terrain map scale is unresolved"))?,
        })
    }
    pub fn remove_terrain_preset(&mut self, name: &str) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        let expected = self.project.terrain_presets.get(name).cloned();
        if expected.is_none() {
            return Ok(false);
        }
        self.history.execute(
            &mut self.project,
            Box::new(SetTerrainPreset {
                name: name.into(),
                expected,
                replacement: None,
            }),
        )?;
        Ok(true)
    }
    pub fn apply_named_terrain_preset(
        &mut self,
        id: &str,
        name: &str,
    ) -> Result<bool, SessionError> {
        let preset = self.terrain_preset(name)?;
        self.apply_terrain_preset(id, &preset)
    }
    /// The project preset `name`.
    pub(crate) fn terrain_preset(&self, name: &str) -> Result<TerrainPreset, SessionError> {
        self.project
            .terrain_presets
            .get(name)
            .cloned()
            .ok_or_else(|| error("terrain preset not found"))
    }
    pub fn apply_terrain_preset(
        &mut self,
        id: &str,
        preset: &TerrainPreset,
    ) -> Result<bool, SessionError> {
        let command = self.prepare_terrain_preset_apply(id, preset)?;
        self.execute_terrain_command(command)
    }
}
fn remap_input(input: &mut TerrainInput, ids: &BTreeMap<TerrainNodeId, TerrainNodeId>) {
    if let TerrainInput::Node { id } = input {
        *id = ids[id];
    }
}
fn remap_operation(operation: &mut TerrainOperation, ids: &BTreeMap<TerrainNodeId, TerrainNodeId>) {
    use TerrainOperation::*;
    match operation {
        GaussianV1 { elevation, .. }
        | BilateralV1 { elevation, .. }
        | PeronaMalikV1 { elevation, .. }
        | Classic { elevation, .. }
        | Multidirectional { elevation, .. }
        | LocalCurvatureLightV1 { elevation, .. }
        | HorizonSkyViewV1 { elevation, .. }
        | SlopeDegreesV1 { elevation }
        | AspectDegreesV1 { elevation }
        | ElevationMaskV1 { elevation, .. }
        | TintV1 { elevation, .. } => remap_input(elevation, ids),
        ScaleBlendShadeV1 { fine, coarse, .. } => {
            remap_input(fine, ids);
            remap_input(coarse, ids);
        }
        VectorMaskV1 { .. } => {}
        SlopeMaskV1 { slope, .. } => remap_input(slope, ids),
        AspectMaskV1 { slope, aspect, .. } => {
            remap_input(slope, ids);
            remap_input(aspect, ids);
        }
        InvertMaskV1 { mask } | FeatherMaskV1 { mask, .. } => remap_input(mask, ids),
        CombineMaskV1 { left, right, .. } => {
            remap_input(left, ids);
            remap_input(right, ids);
        }
        FlattenShadeV1 { shade, mask } => {
            remap_input(shade, ids);
            remap_input(mask, ids);
        }
        CombineShadeV1 { inputs } => {
            for input in inputs {
                remap_input(&mut input.input, ids);
            }
        }
        AerialPerspectiveV1 {
            shade, elevation, ..
        } => {
            remap_input(shade, ids);
            remap_input(elevation, ids);
        }
        CurveV1 { shade, .. }
        | LevelsV1 { shade, .. }
        | ClampShadeV1 { shade, .. }
        | BlurShadeV1 { shade, .. }
        | UnsharpShadeV1 { shade, .. }
        | ShadeToColorV1 { shade } => remap_input(shade, ids),
        ModulateColorV1 { color, shade, .. } => {
            remap_input(color, ids);
            remap_input(shade, ids);
        }
        BlendV1 {
            bottom, top, mask, ..
        } => {
            remap_input(bottom, ids);
            remap_input(top, ids);
            if let Some(mask) = mask {
                remap_input(mask, ids);
            }
        }
        LegacyUnresolved { input, .. } => remap_input(input, ids),
        LegacyUnresolvedPipeline { .. } => {}
    }
}

/// Explicit default used by every adapter, versioned in durable preprocessing.
pub fn initial_preprocessing() -> TerrainPreprocessing {
    TerrainPreprocessing {
        resampling: TerrainResampling::FootprintCubicV1(FootprintCubicV1 {
            max_axis_samples: 256,
            max_contributors: 65_536,
            max_stencil_residual_px: 0.01,
        }),
        void_fill: None,
    }
}
pub const INITIAL_MAP_SCALE_DENOMINATOR: f64 = 25_000.;

#[cfg(test)]
mod tests;

/// Shared lifecycle lease for derived work. Cancel/Close/read-only transitions
/// use the same registry as prepared terrain imports.
pub(crate) struct TerrainJobLease {
    instance: u64,
    lifecycle: Arc<Lifecycle>,
    pub(crate) control: Arc<TerrainReadControl>,
}
impl TerrainJobLease {
    pub(crate) fn check(&self) -> Result<(), SessionError> {
        self.lifecycle.check()?;
        self.control.check_cancelled()?;
        Ok(())
    }
    pub(crate) fn check_session(&self, session: &Session) -> Result<(), SessionError> {
        self.check()?;
        if self.instance != session.terrain_authoring.instance
            || !Arc::ptr_eq(&self.lifecycle, &session.terrain_authoring.lifecycle)
        {
            return Err(error("prepared terrain belongs to a different document"));
        }
        Ok(())
    }
}
impl Session {
    pub(crate) fn terrain_job(
        &self,
        control: TerrainReadControl,
    ) -> Result<TerrainJobLease, SessionError> {
        self.terrain_writable()?;
        control.check_cancelled()?;
        let control = Arc::new(control);
        let mut jobs = self
            .terrain_authoring
            .lifecycle
            .jobs
            .lock()
            .map_err(|_| error("terrain job registry unavailable"))?;
        jobs.retain(|job| job.strong_count() > 0);
        jobs.push(Arc::downgrade(&control));
        Ok(TerrainJobLease {
            instance: self.terrain_authoring.instance,
            lifecycle: self.terrain_authoring.lifecycle.clone(),
            control,
        })
    }
}

#[cfg(test)]
mod modulation_remap_tests {
    use super::*;

    #[test]
    fn modulation_preset_remaps_both_branches_at_zero_strength() {
        let before = [TerrainNodeId::new(), TerrainNodeId::new()];
        let after = [TerrainNodeId::new(), TerrainNodeId::new()];
        let ids = BTreeMap::from([(before[0], after[0]), (before[1], after[1])]);
        let mut op = TerrainOperation::ModulateColorV1 {
            color: TerrainInput::Node { id: before[0] },
            shade: TerrainInput::Node { id: before[1] },
            strength: 0.,
        };
        remap_operation(&mut op, &ids);
        assert_eq!(
            op,
            TerrainOperation::ModulateColorV1 {
                color: TerrainInput::Node { id: after[0] },
                shade: TerrainInput::Node { id: after[1] },
                strength: 0.,
            }
        );
    }
}

#[cfg(test)]
mod read_job_tests {
    use super::*;
    #[test]
    fn locked_documents_render_but_close_and_replacement_cancel_read_jobs() {
        let mut session = Session::new("read only");
        session.set_terrain_edit_permission(false);
        let control = TerrainReadControl::new(1 << 20).unwrap();
        let guard = session.terrain_read_guard().unwrap();
        let lease = guard.register(&control).unwrap();
        lease.check().unwrap();
        assert!(
            session.terrain_job(control.clone()).is_err(),
            "edits remain locked"
        );
        session.close_terrain_authoring();
        assert!(lease.check().is_err());
        assert!(control.check_cancelled().is_err());
        assert!(
            guard
                .register(&TerrainReadControl::new(1 << 20).unwrap())
                .is_err()
        );
    }
}
