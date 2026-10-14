//! One process-wide bounded worker, with independent document/layer channels.
//! Session captures only immutable metadata. I/O, native preparation, execution
//! and reprojection happen on the terrain worker. Preview closure is not export
//! cancellation: #315 captures its own immutable lifetime and explicit token.
#[cfg(test)]
mod bounds_tests;
#[cfg(test)]
mod quality_tests;
mod reporting;
#[cfg(test)]
mod scene_tests;
mod snapshot;
pub use reporting::{SubmittedTerrainImage, TerrainCanvasReport};
#[cfg(test)]
mod source_verification_tests;
#[cfg(test)]
mod submitted_quality_tests;
#[cfg(test)]
mod tests;
mod warp;
pub use snapshot::{
    ImmutableTerrainImage, ImmutableTerrainRender, PreparedTerrainRenderCandidate,
    TerrainRenderCapture, TerrainRenderCapturePolicy, TerrainRenderPublication,
    TerrainRenderRevalidation, TerrainRenderWorker,
};
pub use warp::{WarpStats, WarpTimings};

use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use crate::{
    DataVersion, Session, SessionError,
    terrain::TerrainReadGuard,
    terrain_assets::{PreparedTerrainSources, TerrainAssetStore, TerrainSourceCheck},
    terrain_masks::describe_terrain_masks,
};
use carto_core::{
    Crs, Layer, LayerId, LayerKind, Project,
    display_list::{DisplayList, Group, ImageItem, Item, TerrainImageOrigin},
    terrain::*,
};
use carto_data::terrain::{
    NativeElevationProvider, TerrainDisplayTransform,
    vector_masks::{PreparedVectorMasks, VectorMaskRequest, prepare_vector_masks},
};
use carto_render::{
    SceneObserver,
    terrain_scene::{
        TerrainDatabaseFactory, TerrainDatabaseVersion, TerrainOutputGrid, TerrainSceneReply,
        TerrainSceneSource,
    },
};
use carto_terrain::{
    TerrainMemoryReservation, TerrainReadError,
    executor::{
        Backend,
        scheduler::{PreviewChannel, TerrainScheduler, TerrainTaskHandle, TerrainTaskOutput},
    },
};
use serde::Serialize;
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, TerrainReadError>;
const DEFAULT_BYTES: u64 = 512 * 1024 * 1024;
const MAX_LAYERS: usize = 256;
static PROCESS_SCHEDULER: OnceLock<Result<Arc<TerrainScheduler>>> = OnceLock::new();
fn scheduler() -> Result<Arc<TerrainScheduler>> {
    PROCESS_SCHEDULER
        .get_or_init(|| {
            TerrainScheduler::with_budget(
                Backend::Auto,
                carto_terrain::process_terrain_budget()?,
                64,
                DEFAULT_BYTES / 4,
            )
            .map(Arc::new)
        })
        .clone()
}
fn invalid(message: impl Into<String>) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}
fn session_error(error: SessionError) -> TerrainReadError {
    match error {
        SessionError::Terrain(error) => error,
        SessionError::Cancelled => TerrainReadError::Cancelled,
        other => TerrainReadError::InvalidSource(other.to_string()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TerrainRenderStage {
    Idle,
    Queued,
    WaitingForCapacity,
    Preparing,
    Executing,
    Ready,
    Failed,
    Cancelled,
}
#[derive(Debug, Clone, Serialize)]
pub struct TerrainRenderStatus {
    pub layer: LayerId,
    pub generation: u64,
    /// Opaque channel + generation identity; generation alone is not unique.
    pub request_id: String,
    pub quality: TerrainQuality,
    /// Latest compatible completed image, which may not be in the canvas yet.
    pub available_quality: Option<TerrainQuality>,
    /// Quality in the last successfully submitted canvas display list.
    pub displayed_quality: Option<TerrainQuality>,
    pub stage: TerrainRenderStage,
    pub compatible_fallback: bool,
    pub diagnostic: Option<String>,
    pub statistics: Option<WarpStats>,
}
struct Snapshot {
    instance: u64,
    durable: TerrainDocument,
    document: TerrainDocument,
    crs: Crs,
    eligibility: [u8; 32],
    requests: Vec<VectorMaskRequest>,
    capture_error: Option<String>,
    prepared: Arc<Mutex<Option<Arc<PreparedTerrainSources>>>>,
    masks: Arc<Mutex<Option<CachedMasks>>>,
    data: Option<DataVersion>,
    store: TerrainAssetStore,
    alive: TerrainReadGuard,
    quality: TerrainQuality,
    _metadata: TerrainMemoryReservation,
}
struct CachedMasks {
    data: Option<DataVersion>,
    inputs: PreparedVectorMasks,
}
#[derive(Clone)]
struct Rendered {
    mask_identity: [u8; 32],
    display_identity: [u8; 32],
    quality: TerrainQuality,
    image: ImageItem,
    grid: TerrainOutputGrid,
    // Statistics/diagnostics are captured on the worker, not reconstructed from
    // a nominal backend or requested quality on the UI thread.
    stats: warp::WarpStats,
}
struct Entry {
    channel: PreviewChannel,
    generation: u64,
    user_cancelled: bool,
    version: u64,
    snapshot: Arc<Snapshot>,
    stale_model: bool,
    // Verified bad input retires the whole preparation generation, including
    // stores made by detached workers after invalidation.
    prepared_invalid: bool,
    stale_dependencies: bool,
    blocked_capacity_epoch: Option<u64>,
    blocked_resource_epoch: Option<(u64, u64)>,
    requested: Option<TerrainOutputGrid>,
    handle: Option<TerrainTaskHandle<Rendered>>,
    ready: Option<Arc<TerrainTaskOutput<Rendered>>>,
    submitted_quality: Option<TerrainQuality>,
    submitted_image: Option<u64>,
    stage: TerrainRenderStage,
    error: Option<String>,
}
struct State {
    entries: HashMap<LayerId, Entry>,
    observer: Option<SceneObserver>,
    closed: bool,
}
pub(crate) struct TerrainSceneController {
    scheduler: Arc<TerrainScheduler>,
    state: Mutex<State>,
    wake: Condvar,
    version: AtomicU64,
    compatibility: AtomicU64,
    weak: Weak<Self>,
    _metadata: TerrainMemoryReservation,
}
impl TerrainSceneController {
    /// Injection makes independent-document and tight-budget tests use the same
    /// production controller without initializing the process singleton.
    pub(crate) fn new(scheduler: Arc<TerrainScheduler>) -> Result<Arc<Self>> {
        let metadata = scheduler
            .budget()
            .control()
            .reserve_bytes(64 * 1024 + MAX_LAYERS as u64 * size_of::<Entry>() as u64 * 2)?;
        let controller = Arc::new_cyclic(|weak| Self {
            scheduler,
            state: Mutex::new(State {
                entries: HashMap::new(),
                observer: None,
                closed: false,
            }),
            wake: Condvar::new(),
            version: AtomicU64::new(1),
            compatibility: AtomicU64::new(1),
            weak: weak.clone(),
            _metadata: metadata,
        });
        let listener: Arc<dyn carto_terrain::NativeResourceCapacityListener> = controller.clone();
        controller
            .scheduler
            .budget()
            .add_capacity_listener(Arc::downgrade(&listener))?;
        Ok(controller)
    }
    fn notify(&self) {
        self.wake.notify_all();
        let observer = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .observer
            .clone();
        if let Some(observer) = observer {
            // UI/client callbacks cannot poison source caches or terminate the
            // shared worker. All native/cache guards are dropped before here.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| observer()));
        }
    }
    fn changed(&self, entry: &mut Entry) {
        entry.version = entry.version.wrapping_add(1);
        self.version.fetch_add(1, Ordering::AcqRel);
    }
    /// Metadata-only model proof. It runs while Session is locked, before a
    /// scene can collect old results. Hashing/opening source files is forbidden.
    fn synchronize(&self, session: &Session, quality: TerrainQuality) -> Result<()> {
        let mut layers = Vec::new();
        fn visit<'a>(layers: &'a [Layer], out: &mut Vec<&'a Layer>) -> Result<()> {
            for layer in layers {
                match &layer.kind {
                    LayerKind::Terrain { .. } => {
                        if out.len() == MAX_LAYERS {
                            return Err(invalid("a terrain preview supports at most 256 layers"));
                        }
                        out.push(layer);
                    }
                    LayerKind::Group { children } => visit(children, out)?,
                    _ => (),
                }
            }
            Ok(())
        }
        visit(&session.project.layers, &mut layers)?;
        let current: HashSet<_> = layers.iter().map(|layer| layer.id).collect();
        // All potentially reentrant handles/resources are retired only after
        // dropping the controller lock. Never acquire the scheduler beneath it.
        let mut retired = Vec::new();
        let mut cancellations = Vec::new();
        let mut state = self
            .state
            .lock()
            .map_err(|_| invalid("terrain scene state poisoned"))?;
        if state.closed {
            return Err(TerrainReadError::Cancelled);
        }
        let mut replacements = Vec::new();
        for layer in layers {
            let LayerKind::Terrain { document: durable } = &layer.kind else {
                unreachable!()
            };
            let document = session.terrain_render_document(layer.id, durable);
            let quality = session.terrain_render_quality(layer.id, durable, quality);
            let eligibility = eligibility(&session.project, layer.id);
            // Admit request/model clones before metadata traversal can allocate
            // table/CRS/filter strings. Keep this lease across every error path.
            let control = self.scheduler.budget().control();
            let metadata_bound = snapshot_bytes(document, durable, &[])?
                .checked_add(snapshot::request_metadata_bound(
                    &session.project,
                    document,
                )?)
                .ok_or_else(|| invalid("terrain snapshot metadata overflow"))?;
            let metadata = control.reserve_bytes(metadata_bound)?;
            // Requests are compared as metadata; no connection is opened here.
            let (requests, mut capture_error) =
                match describe_terrain_masks(&session.project, document) {
                    Ok(requests) => (requests, None),
                    Err(error) => (Vec::new(), Some(error.to_string())),
                };
            if session.project.view.rotation_deg != 0. {
                capture_error = Some("Terrain canvas rendering currently requires zero view rotation (M2 limitation; #171 tracks rotated views)".into());
            }
            let data = if requests.is_empty() {
                None
            } else {
                session.db.as_ref().map(|db| DataVersion {
                    database_id: db.id(),
                    revision: session.data_revision,
                })
            };
            let compatible = state.entries.get(&layer.id).filter(|e| {
                (!e.stale_model || e.stale_dependencies)
                    && e.snapshot.instance == session.terrain_instance()
                    && e.snapshot.document == *document
                    && e.snapshot.durable == *durable
                    && e.snapshot.crs == session.project.crs
                    && e.snapshot.eligibility == eligibility
                    && e.snapshot.requests == requests
                    && e.snapshot.capture_error == capture_error
            });
            let stale_dependencies =
                compatible.is_some_and(|e| e.stale_dependencies || e.snapshot.data != data);
            if compatible.is_some_and(|e| {
                !e.stale_model && e.snapshot.quality == quality && e.snapshot.data == data
            }) {
                continue;
            }
            // Quality changes alter the requested computation, not the world
            // meaning of an already rendered image. Keep it as an explicitly
            // labelled fallback; the fresh channel still requires new work.
            let ready = compatible.and_then(|e| e.ready.clone());
            let version = state
                .entries
                .get(&layer.id)
                .map_or(1, |e| e.version.wrapping_add(1));
            let quality_only = compatible.is_some() && !stale_dependencies;
            let user_cancelled =
                quality_only && compatible.is_some_and(|entry| entry.user_cancelled);
            let submitted_quality = if quality_only {
                compatible.and_then(|e| e.submitted_quality)
            } else {
                None
            };
            let submitted_image = if quality_only {
                compatible.and_then(|e| e.submitted_image)
            } else {
                None
            };
            let retained = snapshot_bytes(document, durable, &requests)?;
            if retained > metadata.bytes() {
                return Err(TerrainReadError::BudgetExceeded {
                    requested: retained,
                    available: metadata.bytes(),
                });
            }
            let previous_entry = state.entries.get(&layer.id);
            let previous = previous_entry.map(|e| &e.snapshot);
            let prepared = previous
                .filter(|_| !previous_entry.is_some_and(|entry| entry.prepared_invalid))
                .filter(|p| {
                    p.instance == session.terrain_instance()
                        && p.document.sources == document.sources
                        && p.document.processing == document.processing
                        && p.document.preprocessing == document.preprocessing
                        && p.document.managed_files == document.managed_files
                })
                .map_or_else(|| Arc::new(Mutex::new(None)), |p| p.prepared.clone());
            let masks = previous
                .filter(|p| {
                    p.instance == session.terrain_instance()
                        && p.requests == requests
                        && p.document.processing == document.processing
                })
                .map_or_else(|| Arc::new(Mutex::new(None)), |p| p.masks.clone());
            let snapshot = Arc::new(Snapshot {
                instance: session.terrain_instance(),
                durable: durable.clone(),
                document: document.clone(),
                crs: session.project.crs.clone(),
                eligibility,
                requests,
                capture_error,
                prepared,
                masks,
                data,
                store: session.terrain_assets.clone(),
                alive: session.terrain_read_guard().map_err(session_error)?,
                quality,
                _metadata: metadata,
            });
            let channel = PreviewChannel::unique()?;
            replacements.push((
                layer.id,
                Entry {
                    channel,
                    generation: 0,
                    user_cancelled,
                    version,
                    snapshot,
                    stale_model: false,
                    prepared_invalid: false,
                    stale_dependencies,
                    blocked_capacity_epoch: None,
                    blocked_resource_epoch: None,
                    requested: None,
                    handle: None,
                    ready,
                    submitted_quality,
                    submitted_image,
                    stage: if user_cancelled {
                        TerrainRenderStage::Cancelled
                    } else {
                        TerrainRenderStage::Idle
                    },
                    error: None,
                },
                quality_only,
            ));
        }
        let removed: Vec<_> = state
            .entries
            .keys()
            .filter(|id| !current.contains(id))
            .copied()
            .collect();
        for id in removed {
            if let Some(entry) = state.entries.remove(&id) {
                cancellations.push(entry.channel);
                retired.push(entry);
                self.compatibility.fetch_add(1, Ordering::AcqRel);
                self.version.fetch_add(1, Ordering::AcqRel);
            }
        }
        for (id, replacement, quality_only) in replacements {
            if let Some(old) = state.entries.insert(id, replacement) {
                cancellations.push(old.channel);
                retired.push(old);
            }
            if !quality_only {
                self.compatibility.fetch_add(1, Ordering::AcqRel);
            }
            self.version.fetch_add(1, Ordering::AcqRel);
        }
        drop(state);
        for channel in cancellations {
            self.scheduler.release_channel(channel)?;
        }
        drop(retired);
        Ok(())
    }
    fn set_stage(
        &self,
        layer: LayerId,
        channel: PreviewChannel,
        generation: u64,
        stage: TerrainRenderStage,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state.entries.get_mut(&layer)
            && entry.channel == channel
            && entry.generation == generation
            && !entry.stale_model
            && entry.snapshot.alive.check().is_ok()
        {
            entry.stage = stage;
            self.changed(entry);
            drop(state);
            self.notify();
        }
    }
    fn finish_error(
        &self,
        layer: LayerId,
        channel: PreviewChannel,
        generation: u64,
        error: TerrainReadError,
    ) {
        let mut retired = None;
        let busy = match error {
            TerrainReadError::SchedulerBusy { capacity_epoch } => Some(capacity_epoch),
            _ => None,
        };
        let resource = match error {
            TerrainReadError::ResourceRefused {
                scope_id,
                capacity_epoch,
                ..
            } => Some((scope_id, capacity_epoch)),
            _ => None,
        };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let live_channel = state
            .entries
            .get(&layer)
            .is_some_and(|e| e.channel == channel && !e.stale_model);
        if let Some(entry) = state.entries.get_mut(&layer)
            && entry.channel == channel
            && entry.generation == generation
            && !entry.stale_model
        {
            entry.blocked_capacity_epoch = busy;
            entry.blocked_resource_epoch = resource;
            entry.stage = if busy.is_some() || resource.is_some() {
                TerrainRenderStage::WaitingForCapacity
            } else if error == TerrainReadError::Cancelled {
                TerrainRenderStage::Cancelled
            } else {
                TerrainRenderStage::Failed
            };
            if matches!(
                error,
                TerrainReadError::SourceChanged(_) | TerrainReadError::InvalidSource(_)
            ) {
                retired = entry.ready.take();
            }
            entry.error = Some(error.to_string());
            self.changed(entry);
        }
        drop(state);
        if !live_channel {
            let _ = self.scheduler.release_channel(channel);
        }
        drop(retired);
        // Full-queue retries are driven by its one-shot capacity notification,
        // never a self-notification loop. Cover capacity advancing before this
        // failure was installed, too.
        if resource
            .is_some_and(|(scope, epoch)| self.scheduler.budget().resource_epoch(scope) != epoch)
            || (resource.is_none()
                && busy.is_none_or(|epoch| self.scheduler.capacity_epoch() != epoch))
        {
            self.notify();
        } else {
            self.wake.notify_all();
        }
    }
    fn install_handle(
        &self,
        layer: LayerId,
        channel: PreviewChannel,
        generation: u64,
        handle: TerrainTaskHandle<Rendered>,
    ) {
        let mut pending = Some(handle);
        let mut displaced = None;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let live_channel = state
            .entries
            .get(&layer)
            .is_some_and(|e| e.channel == channel && !e.stale_model);
        if let Some(entry) = state.entries.get_mut(&layer)
            && !entry.stale_model
            && entry.channel == channel
            && entry.generation == generation
        {
            displaced = std::mem::replace(&mut entry.handle, pending.take());
        }
        drop(state);
        // Late admission after close/model replacement must not recreate a
        // retired registry entry. A newer pan still using this same channel
        // owns its registry: only cancel this stale handle in that case.
        if !live_channel {
            let _ = self.scheduler.release_channel(channel);
        }
        drop(displaced);
        drop(pending);
    }
    fn collect(&self) {
        let handles: Vec<_> = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .entries
                .iter_mut()
                .filter_map(|(&id, entry)| {
                    entry
                        .handle
                        .take()
                        .map(|h| (id, entry.channel, entry.generation, h))
                })
                .collect()
        };
        for (id, channel, generation, mut handle) in handles {
            match handle.try_take() {
                Ok(Some(delivery)) => {
                    let mut retired = None;
                    let published = delivery.publish(|value| {
                        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(entry) = state.entries.get_mut(&id)
                            && entry.channel == channel
                            && entry.generation == generation
                            && !entry.stale_model
                            && entry.snapshot.alive.check().is_ok()
                        {
                            retired = entry.ready.replace(value);
                            entry.stale_dependencies = false;
                            entry.stage = TerrainRenderStage::Ready;
                            entry.error = None;
                            self.changed(entry);
                        }
                    });
                    drop(retired);
                    if let Err(error) = published {
                        self.finish_error(id, channel, generation, error);
                    } else {
                        self.notify();
                    }
                }
                Ok(None) => {
                    let mut displaced = None;
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = state.entries.get_mut(&id)
                        && entry.channel == channel
                        && entry.generation == generation
                        && !entry.stale_model
                        && entry.snapshot.alive.check().is_ok()
                    {
                        displaced = entry.handle.replace(handle);
                    }
                    drop(state);
                    drop(displaced);
                }
                Err(error) => self.finish_error(id, channel, generation, error),
            }
        }
    }
    fn invalidate_model(&self, session: &Session) {
        let mut retired = Vec::new();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for (&id, entry) in &mut state.entries {
            if entry.stale_model {
                continue;
            }
            let current = session.project.layer(id).is_some_and(|layer| {
                let LayerKind::Terrain { document } = &layer.kind else { return false };
                let mut visible = layer.visible;
                let mut parent = session.project.locate(id).and_then(|(parent, _)| parent);
                while let Some(id) = parent {
                    visible &= session.project.layer(id).is_some_and(|p| p.visible);
                    parent = session.project.locate(id).and_then(|(parent, _)| parent);
                }
                visible && entry.snapshot.instance == session.terrain_instance()
                    && entry.snapshot.document == *session.terrain_render_document(id, document)
                    && entry.snapshot.durable == *document && entry.snapshot.crs == session.project.crs
                    && entry.snapshot.eligibility == eligibility(&session.project, id)
                    && session.project.view.rotation_deg == 0.
                    && entry.snapshot.requests.iter().all(|request| session.project.layer(request.layer).is_some_and(|layer|
                        matches!(&layer.kind, LayerKind::Vector { source: carto_core::VectorSource::Table {
                            table, geometry_column, crs, .. }, .. }
                            if *table == request.table && *geometry_column == request.geometry_column && *crs == request.source_crs)))
            });
            let dependencies_current = entry.snapshot.requests.is_empty()
                || entry.snapshot.data
                    == session.db.as_ref().map(|db| DataVersion {
                        database_id: db.id(),
                        revision: session.data_revision,
                    });
            if current && dependencies_current {
                continue;
            }
            entry.stale_dependencies = current && !dependencies_current;
            entry.stale_model = true;
            entry.requested = None;
            entry.stage = TerrainRenderStage::Idle;
            entry.error = None;
            // This old channel is never admitted again: stale_model refuses
            // requests until synchronize atomically installs a fresh entry.
            let ready = if entry.stale_dependencies {
                None
            } else {
                entry.ready.take()
            };
            retired.push((entry.channel, entry.handle.take(), ready));
            self.changed(entry);
            self.compatibility.fetch_add(1, Ordering::AcqRel);
        }
        drop(state);
        for (channel, _, _) in &retired {
            let _ = self.scheduler.release_channel(*channel);
        }
        drop(retired);
        self.wake.notify_all();
    }
    pub(crate) fn close(&self) {
        let retired = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closed = true;
            std::mem::take(&mut state.entries)
        };
        for entry in retired.values() {
            let _ = self.scheduler.release_channel(entry.channel);
        }
        drop(retired);
        self.compatibility.fetch_add(1, Ordering::AcqRel);
        self.version.fetch_add(1, Ordering::AcqRel);
        self.wake.notify_all();
    }
    /// Called only after the renderer successfully submitted this exact list.
    /// Skip vector feature trees; only layer/group structure is inspected, with
    /// no allocations or native work under the controller lock.
    pub(crate) fn record_submitted(&self, project: &Project, list: &DisplayList) {
        fn walk(group: &Group, project: &Project, entries: &mut HashMap<LayerId, Entry>) {
            for item in &group.items {
                let Item::Group(group) = item else { continue };
                let Some(id) = group.id.as_ref().and_then(|id| id.parse::<LayerId>().ok()) else {
                    continue;
                };
                match project.layer(id).map(|layer| &layer.kind) {
                    Some(LayerKind::Terrain { .. }) => {
                        if let Some(entry) = entries.get_mut(&id)
                            && !entry.stale_model
                            && !entry.stale_dependencies
                            && let Some(image) = group.items.iter().find_map(|item| match item {
                                Item::Image(image) if image.rgba.terrain_quality().is_some() => {
                                    Some(image)
                                }
                                _ => None,
                            })
                        {
                            entry.submitted_quality = image.rgba.terrain_quality();
                            entry.submitted_image = Some(image.rgba.cache_identity());
                        }
                    }
                    Some(LayerKind::Group { .. }) => walk(group, project, entries),
                    _ => {}
                }
            }
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for entry in state.entries.values_mut() {
            entry.submitted_quality = None;
            entry.submitted_image = None;
        }
        walk(&list.root, project, &mut state.entries);
    }

    pub(crate) fn verified_sources(
        &self,
        project: &Project,
        layer: LayerId,
        diagnostic: Option<String>,
        dependency: Option<&carto_data::terrain::TerrainInputIdentity>,
    ) -> Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return Err(TerrainReadError::Cancelled);
        }
        let mut retired = Vec::new();
        for (id, entry) in &mut state.entries {
            let selected = *id == layer;
            let mut shared = false;
            let mut unqualified = false;
            if !selected && let Some(dependency) = dependency {
                let Some(current) = project.layer(*id).and_then(|layer| match &layer.kind {
                    LayerKind::Terrain { document } => Some(document),
                    _ => None,
                }) else {
                    continue;
                };
                // A corrected/replaced layer is not governed by an obsolete
                // ready snapshot, even if its old source shared this failure.
                if !crate::terrain_assets::same_source_inputs(current, &entry.snapshot.document) {
                    continue;
                }
                shared = dependency_in_document(current, dependency);
                if !shared
                    && matches!(
                        dependency,
                        carto_data::terrain::TerrainInputIdentity::LocalFile { .. }
                    )
                {
                    let prepared = entry
                        .snapshot
                        .prepared
                        .lock()
                        .map_err(|_| invalid("terrain source cache poisoned"))?;
                    if let Some(prepared) = prepared.as_ref() {
                        shared = prepared.sources.manifests().iter().any(|manifest| {
                            manifest
                                .members
                                .iter()
                                .any(|member| dependency_in_member(member, dependency))
                        });
                    } else {
                        // The existing supported VRT inventory is not available
                        // until preparation finishes. Retire only unqualified
                        // pending work; do not diagnose an unrelated source as
                        // failed or read a manifest beneath the Session lock.
                        unqualified = entry.ready.is_none()
                            && (entry.handle.is_some()
                                || matches!(
                                    entry.stage,
                                    TerrainRenderStage::Queued
                                        | TerrainRenderStage::Preparing
                                        | TerrainRenderStage::Executing
                                ));
                    }
                }
            }
            if !selected && !shared && !unqualified {
                continue;
            }
            let next_channel = PreviewChannel::unique()?;
            let old_channel = std::mem::replace(&mut entry.channel, next_channel);
            let old_handle = entry.handle.take();
            let old_ready = entry.ready.take();
            entry.prepared_invalid = true;
            entry.stale_model = true;
            entry.stale_dependencies = false;
            entry.generation = 0;
            entry.user_cancelled = false;
            entry.requested = None;
            entry.blocked_capacity_epoch = None;
            entry.blocked_resource_epoch = None;
            entry.submitted_quality = None;
            entry.submitted_image = None;
            entry.error = if selected || shared {
                diagnostic.clone()
            } else {
                None
            };
            entry.stage = if entry.error.is_some() {
                TerrainRenderStage::Failed
            } else {
                TerrainRenderStage::Idle
            };
            self.changed(entry);
            retired.push((old_channel, old_handle, old_ready));
        }
        if !retired.is_empty() {
            self.compatibility.fetch_add(1, Ordering::AcqRel);
        }
        drop(state);
        // This method is called under Session. No client callback is invoked;
        // adapters request their normal redraw after releasing Session.
        for (channel, handle, ready) in retired {
            let _ = self.scheduler.release_channel(channel);
            drop((handle, ready));
        }
        self.wake.notify_all();
        Ok(())
    }

    fn set_user_cancelled(&self, layer: LayerId, expected: &str, cancelled: bool) -> Result<bool> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return Err(TerrainReadError::Cancelled);
        }
        let entry = state
            .entries
            .get_mut(&layer)
            .ok_or_else(|| invalid("terrain render request no longer exists"))?;
        if request_id(entry) != expected {
            return Err(invalid(
                "terrain render request changed; reload its current status",
            ));
        }
        if cancelled && entry.user_cancelled {
            return Ok(false);
        }
        let next_channel = PreviewChannel::unique()?;
        let previous_channel = entry.channel;
        let handle = entry.handle.take();
        entry.channel = next_channel;
        entry.generation = 0;
        entry.user_cancelled = cancelled;
        entry.blocked_capacity_epoch = None;
        entry.blocked_resource_epoch = None;
        entry.stage = if cancelled {
            TerrainRenderStage::Cancelled
        } else {
            TerrainRenderStage::Idle
        };
        entry.error = None;
        if !cancelled {
            entry.requested = None;
        }
        self.changed(entry);
        drop(state);
        // Neither scheduler cleanup nor captured result destruction occurs with
        // the controller state locked. A new channel rejects old late delivery.
        let _ = self.scheduler.release_channel(previous_channel);
        drop(handle);
        self.wake.notify_all();
        Ok(true)
    }
    pub(crate) fn statuses(&self) -> Vec<TerrainRenderStatus> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut statuses: Vec<_> = state
            .entries
            .iter()
            .map(|(&layer, e)| TerrainRenderStatus {
                layer,
                generation: e.generation,
                request_id: request_id(e),
                quality: e.snapshot.quality,
                available_quality: e
                    .ready
                    .as_ref()
                    .filter(|_| !e.stale_dependencies)
                    .map(|ready| ready.quality),
                displayed_quality: if e.stale_model || e.stale_dependencies {
                    None
                } else {
                    e.submitted_quality
                },
                stage: e.stage,
                compatible_fallback: !e.stale_model
                    && !e.stale_dependencies
                    && e.submitted_quality.is_some()
                    && (e.stage != TerrainRenderStage::Ready
                        || e.submitted_quality != Some(e.snapshot.quality)
                        || e.submitted_image
                            != e.ready
                                .as_ref()
                                .map(|ready| ready.image.rgba.cache_identity())),
                diagnostic: e.error.clone(),
                statistics: e
                    .ready
                    .as_ref()
                    .filter(|_| !e.stale_dependencies)
                    .map(|r| r.stats.clone()),
            })
            .collect();
        statuses.sort_by_key(|status| status.layer.0);
        statuses
    }
}
fn request_id(entry: &Entry) -> String {
    format!("{:032x}:{:016x}", entry.channel.0, entry.generation)
}

impl Drop for TerrainSceneController {
    fn drop(&mut self) {
        self.close();
    }
}

impl TerrainSceneSource for TerrainSceneController {
    fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }
    fn layer_version(&self, layer: LayerId) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .get(&layer)
            .map_or(0, |e| e.version)
    }
    fn compatibility(&self) -> u64 {
        self.compatibility.load(Ordering::Acquire)
    }
    fn request(
        &self,
        project: &Project,
        layer: &Layer,
        grid: TerrainOutputGrid,
        database: Option<TerrainDatabaseFactory>,
    ) -> TerrainSceneReply {
        self.collect();
        if let Err(error) = grid.validate() {
            return TerrainSceneReply {
                warnings: vec![error.to_string()],
                ..Default::default()
            };
        }
        let retired;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = state.entries.get_mut(&layer.id) else {
            return TerrainSceneReply::default();
        };
        let LayerKind::Terrain { document } = &layer.kind else {
            return TerrainSceneReply::default();
        };
        // An already-building old scene cannot schedule work for its old model.
        if entry.stale_model
            || entry.snapshot.durable != *document
            || entry.snapshot.crs != project.crs
            || entry.snapshot.eligibility != eligibility(project, layer.id)
            || !visible_lineage(project, layer.id)
            || entry.snapshot.alive.check().is_err()
        {
            return TerrainSceneReply::default();
        }
        if !entry.snapshot.requests.is_empty()
            && database.as_ref().and_then(|d| d.version)
                != entry.snapshot.data.map(|v| TerrainDatabaseVersion {
                    database_id: v.database_id,
                    revision: v.revision,
                })
        {
            return TerrainSceneReply::default();
        }
        if entry.user_cancelled {
            return reply(entry, grid);
        }
        let capacity_released = entry
            .blocked_capacity_epoch
            .is_some_and(|epoch| self.scheduler.capacity_epoch() != epoch);
        let resource_released = entry
            .blocked_resource_epoch
            .is_some_and(|(scope, epoch)| self.scheduler.budget().resource_epoch(scope) != epoch);
        if entry.requested == Some(grid)
            && !capacity_released
            && !resource_released
            && !matches!(
                entry.stage,
                TerrainRenderStage::Idle | TerrainRenderStage::Cancelled
            )
        {
            return reply(entry, grid);
        }
        let Some(generation) = entry.generation.checked_add(1) else {
            return TerrainSceneReply {
                warnings: vec!["terrain preview generation exhausted".into()],
                ..Default::default()
            };
        };
        entry.generation = generation;
        let requested_at = Instant::now();
        entry.requested = Some(grid);
        entry.stage = TerrainRenderStage::Queued;
        entry.blocked_capacity_epoch = None;
        entry.blocked_resource_epoch = None;
        entry.error = None;
        retired = entry.handle.take();
        self.changed(entry);
        let snapshot = entry.snapshot.clone();
        let reusable = entry
            .stale_dependencies
            .then(|| entry.ready.clone())
            .flatten();
        let channel = entry.channel;
        let layer_id = layer.id;
        let weak = self.weak.clone();
        let notify_weak = self.weak.clone();
        let initial_reply = reply(entry, grid);
        drop(state);
        drop(retired);
        let context = if snapshot.quality == TerrainQuality::Preview {
            carto_terrain::NativeResourceContext::preview()
        } else {
            carto_terrain::NativeResourceContext::default()
        };
        let submitted = self.scheduler.submit_preview_task_with_context(
            channel,
            generation,
            context,
            move |executor, control| {
                let worker_started = Instant::now();
                let queue_ns = worker_started
                    .duration_since(requested_at)
                    .as_nanos()
                    .min(u128::from(u64::MAX)) as u64;
                let lease = snapshot.alive.register(control).map_err(session_error)?;
                lease.check().map_err(session_error)?;
                if let Some(controller) = weak.upgrade() {
                    controller.set_stage(
                        layer_id,
                        channel,
                        generation,
                        TerrainRenderStage::Preparing,
                    );
                }
                // This additional lease covers the temporary source/pipeline
                // clones and compilation graph; retained source metadata has its
                // own native-provider accounting. No source reads occur on UI.
                let _scratch = control.reserve_bytes(snapshot._metadata.bytes())?;
                if let Some(error) = &snapshot.capture_error {
                    return Err(invalid(error.clone()));
                }
                let prepared = snapshot
                    .prepared
                    .lock()
                    .map_err(|_| invalid("terrain source cache poisoned"))?
                    .clone();
                let prepared = match prepared {
                    Some(prepared) => prepared,
                    None => {
                        let prepared = Arc::new(
                            TerrainSourceCheck::new(
                                snapshot.document.clone(),
                                snapshot.store.clone(),
                            )
                            .prepare(control)
                            .map_err(session_error)?,
                        );
                        control.check_cancelled()?;
                        *snapshot
                            .prepared
                            .lock()
                            .map_err(|_| invalid("terrain source cache poisoned"))? =
                            Some(prepared.clone());
                        prepared
                    }
                };
                let map_scale = snapshot
                    .document
                    .map_scale_denominator
                    .ok_or_else(|| invalid("terrain map scale is unresolved"))?;
                let plan = crate::terrain_execution::compile_prepared(
                    &prepared.sources,
                    snapshot.document.pipeline.clone(),
                    map_scale,
                    snapshot.quality,
                )?;
                // Detach the worker value before native work/notifications.
                // Observer callbacks must never run beneath this cache mutex.
                let cached_masks = snapshot
                    .masks
                    .lock()
                    .map_err(|_| invalid("terrain mask cache poisoned"))?
                    .take();
                let mut masks = match cached_masks {
                    Some(cached) if cached.data == snapshot.data => cached.inputs,
                    previous => {
                        let current = if snapshot.requests.is_empty() {
                            PreparedVectorMasks::default()
                        } else {
                            let make_database = database.as_ref().ok_or_else(|| {
                                invalid("vector terrain masks require a project database")
                            })?;
                            let db = make_database
                                .open()
                                .map_err(|e| TerrainReadError::Io(e.to_string()))?;
                            prepare_vector_masks(
                                &db,
                                snapshot.requests.clone(),
                                plan.grid().clone(),
                                control,
                            )?
                        };
                        match previous {
                            Some(previous)
                                if mask_identity(&previous.inputs) == mask_identity(&current) =>
                            {
                                previous.inputs
                            }
                            _ => current,
                        }
                    }
                };
                let mask_identity = mask_identity(&masks);
                let transform =
                    TerrainDisplayTransform::prepare(plan.grid(), &snapshot.crs, control)?;
                let display_identity = display_identity(transform.operation())?;
                let mut provider = NativeElevationProvider::open(&prepared.sources, control)?;
                lease.check().map_err(session_error)?;
                if let Some(controller) = weak.upgrade() {
                    controller.set_stage(
                        layer_id,
                        channel,
                        generation,
                        TerrainRenderStage::Executing,
                    );
                }
                // An epoch is not a numeric dependency. After selected-mask
                // fingerprints and current source revisions are verified on the
                // worker, retain the exact completed image when its grid and
                // display operation still match. Final publication below still
                // rejects any newer model/data epoch via immediate invalidation.
                let reusable = reusable.as_ref().filter(|ready| {
                    ready.grid == grid
                        && ready.quality == snapshot.quality
                        && ready.mask_identity == mask_identity
                        && ready.display_identity == display_identity
                });
                let prepare_ns = warp::elapsed_ns(worker_started);
                let result = match reusable {
                    Some(ready) => Ok((***ready).clone()),
                    None => warp::render(
                        &plan,
                        &mut provider,
                        &mut masks,
                        executor,
                        &transform,
                        grid,
                        control,
                    )
                    .map(|result| Rendered {
                        mask_identity,
                        display_identity,
                        quality: snapshot.quality,
                        image: ImageItem {
                            width: grid.width,
                            height: grid.height,
                            rgba: result.pixels.with_terrain_origin(TerrainImageOrigin {
                                channel: channel.0,
                                generation,
                                requested_at,
                                queue_ns,
                                prepare_ns,
                                worker_ns: warp::elapsed_ns(worker_started),
                            }),
                            dest: grid.dest.map(|v| v as f32),
                        },
                        grid,
                        stats: result.stats,
                    }),
                };
                // Retain verified masks after ordinary failures/cancellation;
                // a panic simply drops the detached value and later rebuilds.
                let displaced = snapshot
                    .masks
                    .lock()
                    .map_err(|_| invalid("terrain mask cache poisoned"))?
                    .replace(CachedMasks {
                        data: snapshot.data,
                        inputs: masks,
                    });
                drop(displaced);
                let result = result?;
                lease.check().map_err(session_error)?;
                Ok(result)
            },
            Arc::new(move || {
                if let Some(controller) = notify_weak.upgrade() {
                    controller.collect();
                    // Also wakes this document when a different document's
                    // queued work releases capacity for its rejected request.
                    controller.notify();
                }
            }),
        );
        match submitted {
            Ok(handle) => {
                self.install_handle(layer_id, channel, generation, handle);
                // The worker may finish before this handle is installed. That
                // notification must not be the only chance to collect it.
                self.collect();
            }
            Err(error) => self.finish_error(layer_id, channel, generation, error),
        }
        initial_reply
    }
    fn retain_visible(&self, layers: &HashSet<LayerId>) {
        let mut handles = Vec::new();
        let mut channels = Vec::new();
        let mut ready = Vec::new();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for (id, entry) in &mut state.entries {
            if !layers.contains(id) && entry.requested.is_some() {
                if let Some(handle) = entry.handle.take() {
                    handles.push(handle);
                }
                if let Some(image) = entry.ready.take() {
                    ready.push(image);
                }
                entry.requested = None;
                entry.submitted_quality = None;
                entry.submitted_image = None;
                entry.stage = TerrainRenderStage::Idle;
                entry.error = None;
                channels.push(entry.channel);
                match PreviewChannel::unique() {
                    Ok(channel) => {
                        entry.channel = channel;
                        entry.generation = 0;
                    }
                    Err(error) => {
                        entry.error = Some(error.to_string());
                        entry.stage = TerrainRenderStage::Failed;
                        entry.stale_model = true;
                    }
                }
                self.changed(entry);
            }
        }
        drop(state);
        // Removing the registry cancels delivered work too. The next request
        // uses a larger generation and a fresh internal scheduler ticket.
        for channel in channels {
            let _ = self.scheduler.release_channel(channel);
        }
        drop(handles);
        drop(ready);
        self.wake.notify_all();
    }
    fn wait(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while !state.closed
            && state.entries.values().any(|e| {
                matches!(
                    e.stage,
                    TerrainRenderStage::Queued
                        | TerrainRenderStage::Preparing
                        | TerrainRenderStage::Executing
                ) || (e.stage == TerrainRenderStage::WaitingForCapacity
                    && e.blocked_capacity_epoch
                        .is_some_and(|epoch| self.scheduler.capacity_epoch() == epoch))
            })
        {
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
    fn set_observer(&self, observer: Option<SceneObserver>) {
        let retired = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut state.observer, observer)
        };
        drop(retired);
    }
}

impl carto_terrain::NativeResourceCapacityListener for TerrainSceneController {
    fn capacity_changed(&self) {
        let interested = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            !state.closed
                && state.entries.values().any(|entry| {
                    entry.blocked_resource_epoch.is_some_and(|(scope, epoch)| {
                        self.scheduler.budget().resource_epoch(scope) != epoch
                    })
                })
        };
        if !interested {
            return;
        }
        self.notify();
    }
}
fn dependency_in_document(
    document: &TerrainDocument,
    dependency: &carto_data::terrain::TerrainInputIdentity,
) -> bool {
    use carto_data::terrain::TerrainInputIdentity;
    match dependency {
        TerrainInputIdentity::ManagedFile(file) => document.managed_files.contains(file),
        TerrainInputIdentity::LocalFile { location, revision } => {
            document.sources.iter().any(|source| {
                &source.location == location && source.revision.as_ref() == Some(revision)
            })
        }
        TerrainInputIdentity::ProjectionResource {
            version,
            name,
            sha256,
        } => document.sources.iter().any(|source| {
            source.preparation.as_ref().is_some_and(|prepared| {
                let operation = &prepared.horizontal_operation;
                &operation.proj_version == version
                    && if name == "proj.db" {
                        operation.proj_db_sha256.eq_ignore_ascii_case(sha256)
                    } else {
                        operation.grids.iter().any(|grid| {
                            &grid.name == name && grid.sha256.eq_ignore_ascii_case(sha256)
                        })
                    }
            })
        }),
    }
}
fn dependency_in_member(
    member: &carto_core::terrain::TerrainDependency,
    dependency: &carto_data::terrain::TerrainInputIdentity,
) -> bool {
    match dependency {
        carto_data::terrain::TerrainInputIdentity::LocalFile { location, revision } => {
            &member.location == location
                && matches!(&member.state,
                carto_core::terrain::TerrainDependencyState::Present { revision: actual, .. } if actual == revision)
        }
        _ => false,
    }
}

fn mask_identity(masks: &PreparedVectorMasks) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update((masks.masks.len() as u64).to_le_bytes());
    for mask in &masks.masks {
        hash.update(mask.fingerprint());
    }
    hash.finalize().into()
}
fn display_identity(operation: &ResolvedHorizontalOperation) -> Result<[u8; 32]> {
    struct Writer(Sha256);
    impl Write for Writer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Writer(Sha256::new());
    serde_json::to_writer(&mut writer, operation).map_err(|e| invalid(e.to_string()))?;
    Ok(writer.0.finalize().into())
}

fn reply(entry: &Entry, requested: TerrainOutputGrid) -> TerrainSceneReply {
    let image = entry
        .ready
        .as_ref()
        .filter(|_| !entry.stale_dependencies && !entry.stale_model)
        .and_then(|ready| {
            // Keep the old image at its original world extent, not stretched to the
            // new view. Scene assembly applies its normal group/layer opacity once.
            let grid = ready.grid;
            let points = [
                requested.dest[2] / f64::from(requested.width),
                requested.dest[3] / f64::from(requested.height),
            ];
            let left = requested.dest[0]
                + (grid.corner(0, 0)[0] - requested.corner(0, 0)[0]) / requested.step[0]
                    * points[0];
            let top = requested.dest[1]
                + (requested.corner(0, 0)[1] - grid.corner(0, 0)[1]) / requested.step[1]
                    * points[1];
            let right = left + f64::from(grid.width) * grid.step[0] / requested.step[0] * points[0];
            let bottom =
                top + f64::from(grid.height) * grid.step[1] / requested.step[1] * points[1];
            if [left, top, right, bottom]
                .iter()
                .any(|v| !v.is_finite() || !(*v as f32).is_finite())
                || right <= requested.dest[0]
                || bottom <= requested.dest[1]
                || left >= requested.dest[0] + requested.dest[2]
                || top >= requested.dest[1] + requested.dest[3]
            {
                return None;
            }
            let mut image = ready.image.clone();
            image.dest = [left, top, right - left, bottom - top].map(|v| v as f32);
            Some(image)
        });
    TerrainSceneReply {
        image,
        pending: matches!(
            entry.stage,
            TerrainRenderStage::Queued
                | TerrainRenderStage::WaitingForCapacity
                | TerrainRenderStage::Preparing
                | TerrainRenderStage::Executing
        ),
        warnings: entry.error.iter().cloned().collect(),
    }
}

// Bound owned model clones before copying them. JSON is counted into a capped
// sink, not an intermediate Vec. Eight times serialized size plus typed array
// slots conservatively covers strings/enum payloads and the two snapshot copies.
fn snapshot_bytes(
    document: &TerrainDocument,
    durable: &TerrainDocument,
    requests: &[VectorMaskRequest],
) -> Result<u64> {
    struct Count(u64);
    impl Write for Count {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len() as u64)
                .filter(|&n| n <= 16 * 1024 * 1024)
                .ok_or_else(|| io::Error::other("terrain preview metadata exceeds 16 MiB"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, &(document, durable, requests))
        .map_err(|e| invalid(e.to_string()))?;
    let typed = (document.pipeline.nodes.len() + durable.pipeline.nodes.len()) as u64
        * size_of::<TerrainNode>() as u64
        + (document.sources.len() + durable.sources.len()) as u64
            * size_of::<TerrainSource>() as u64
        + (document.managed_files.len() + durable.managed_files.len()) as u64
            * size_of::<ManagedTerrainFile>() as u64;
    count
        .0
        .checked_mul(8)
        .and_then(|n| n.checked_add(typed))
        .and_then(|n| n.checked_add(16 * 1024))
        .ok_or_else(|| invalid("terrain snapshot size overflow"))
}

fn visible_lineage(project: &Project, id: LayerId) -> bool {
    let mut current = Some(id);
    while let Some(id) = current {
        if !project.layer(id).is_some_and(|layer| layer.visible) {
            return false;
        }
        current = project.locate(id).and_then(|(parent, _)| parent);
    }
    true
}

/// Layer/group visibility and scale ranges are scene eligibility, not numeric
/// terrain inputs. A compact metadata signature conservatively retires old
/// completions when any ancestor changes, even before the next scene draw.
fn eligibility(project: &Project, layer: LayerId) -> [u8; 32] {
    let mut hash = Sha256::new();
    let mut current = Some(layer);
    while let Some(id) = current {
        hash.update(id.0.as_bytes());
        let Some(layer) = project.layer(id) else {
            break;
        };
        hash.update([u8::from(layer.visible)]);
        for range in [layer.min_scale, layer.max_scale] {
            hash.update([u8::from(range.is_some())]);
            hash.update(range.unwrap_or_default().to_bits().to_le_bytes());
        }
        current = project.locate(id).and_then(|(parent, _)| parent);
    }
    hash.finalize().into()
}

impl Session {
    /// Cheap and infallible after a committed Command: retire only affected
    /// previews, never rebuild/allocate model snapshots or make an edit fail.
    pub(crate) fn terrain_model_changed(&mut self) {
        self.revoke_invalid_terrain_previews();
        let Some(controller) = &self.terrain_scene else {
            return;
        };
        controller.invalidate_model(self);
    }
    pub(crate) fn synchronize_terrain_scene(
        &mut self,
        quality: TerrainQuality,
    ) -> std::result::Result<(), SessionError> {
        fn has_terrain(layers: &[Layer]) -> bool {
            layers.iter().any(|l| match &l.kind {
                LayerKind::Terrain { .. } => true,
                LayerKind::Group { children } => has_terrain(children),
                _ => false,
            })
        }
        if self.terrain_scene.is_none() && !has_terrain(&self.project.layers) {
            return Ok(());
        }
        let controller = match &self.terrain_scene {
            Some(controller) => controller.clone(),
            None => {
                let controller = TerrainSceneController::new(scheduler()?)?;
                self.terrain_scene = Some(controller.clone());
                self.scene.set_terrain_source(Some(controller.clone()));
                controller
            }
        };
        controller.synchronize(self, quality)?;
        Ok(())
    }
    /// User cancellation is transient and scoped to one exact request identity.
    /// Redraw/pan cannot restart it; an explicit retry or a semantic model change can.
    pub fn cancel_terrain_render(
        &mut self,
        layer: &str,
        request: &str,
    ) -> std::result::Result<bool, SessionError> {
        self.terrain_read_guard()?.check()?;
        let id = self.existing_layer(layer)?;
        self.terrain_scene
            .as_ref()
            .ok_or_else(|| SessionError::Other("terrain renderer has not started".into()))?
            .set_user_cancelled(id, request, true)
            .map_err(Into::into)
    }
    pub fn retry_terrain_render(
        &mut self,
        layer: &str,
        request: &str,
    ) -> std::result::Result<bool, SessionError> {
        self.terrain_read_guard()?.check()?;
        let id = self.existing_layer(layer)?;
        self.terrain_scene
            .as_ref()
            .ok_or_else(|| SessionError::Other("terrain renderer has not started".into()))?
            .set_user_cancelled(id, request, false)
            .map_err(Into::into)
    }
    /// Read-only progress, including the actual quality of the current request.
    /// Each call also mirrors the statuses as terrain render jobs (#497),
    /// emitting job events only for what changed.
    pub fn terrain_render_status(&self) -> Vec<TerrainRenderStatus> {
        let statuses = self
            .terrain_scene
            .as_ref()
            .map_or_else(Vec::new, |c| c.statuses());
        self.mirror_terrain_jobs(&statuses);
        statuses
    }
}

pub use warp::WarpLimits;
