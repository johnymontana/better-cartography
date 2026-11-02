//! The session's job registry for Swift (#497): records, the observer and
//! cancel. All behaviour is `carto_session`'s (`Session::job_list`,
//! `Session::cancel_job`, `JobRegistry`); this only adapts the types.

use std::path::Path;
use std::sync::Arc;

use carto_session as core;

use crate::{Engine, EngineError, ExportListener, RasterExport, SvgExport};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum JobState {
    Queued,
    Running,
    /// Cancel was acknowledged; teardown has not finished.
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    /// The job's external effect cannot be proven absent.
    UnknownEffect,
}

impl From<core::JobState> for JobState {
    fn from(state: core::JobState) -> Self {
        match state {
            core::JobState::Queued => JobState::Queued,
            core::JobState::Running => JobState::Running,
            core::JobState::Cancelling => JobState::Cancelling,
            core::JobState::Completed => JobState::Completed,
            core::JobState::Failed => JobState::Failed,
            core::JobState::Cancelled => JobState::Cancelled,
            core::JobState::UnknownEffect => JobState::UnknownEffect,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum JobKind {
    Analysis,
    Export,
    TerrainRender,
    Import,
    /// Contour/class generation, verification, pipeline runs and benchmarks.
    /// Elevation-source imports remain `Import`; canvas rendering is `TerrainRender`.
    Terrain,
    Model,
}

impl From<core::JobKind> for JobKind {
    fn from(kind: core::JobKind) -> Self {
        match kind {
            core::JobKind::Export => JobKind::Export,
            core::JobKind::TerrainRender => JobKind::TerrainRender,
            core::JobKind::Import => JobKind::Import,
            core::JobKind::Terrain => JobKind::Terrain,
            core::JobKind::Analysis => JobKind::Analysis,
            core::JobKind::Model => JobKind::Model,
        }
    }
}

/// `done` of `total` units of `stage`; `total` is `None` when unknown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct JobProgress {
    pub stage: String,
    pub done: u64,
    pub total: Option<u64>,
}

/// A file a job wrote, reported on its terminal event.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct JobOutput {
    pub path: String,
    pub published: bool,
}

/// One job as the engine's registry knows it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct JobRecord {
    pub id: String,
    pub kind: JobKind,
    /// The manifest row that started it (`export.raster.run`); `None` for a
    /// canvas terrain render.
    pub operation_id: Option<String>,
    pub idempotency_key: Option<String>,
    pub label: String,
    pub state: JobState,
    pub cancel_requested: bool,
    pub progress: Option<JobProgress>,
    pub outputs: Vec<JobOutput>,
    /// The result value as JSON (an import's `{"layer_id": …}`).
    pub result_json: Option<String>,
    pub diagnostic: Option<String>,
    pub recovery_directory: Option<String>,
}

impl From<core::JobRecord> for JobRecord {
    fn from(r: core::JobRecord) -> Self {
        let path = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
        JobRecord {
            id: r.id.to_string(),
            kind: r.kind.into(),
            operation_id: r.operation_id,
            idempotency_key: r.idempotency_key,
            label: r.label,
            state: r.state.into(),
            cancel_requested: r.cancel_requested,
            progress: r.progress.map(|p| JobProgress {
                stage: p.stage,
                done: p.done,
                total: p.total,
            }),
            outputs: r
                .outputs
                .into_iter()
                .map(|o| JobOutput {
                    path: path(o.path),
                    published: o.published,
                })
                .collect(),
            result_json: r.result.map(|v| v.to_string()),
            diagnostic: r.diagnostic,
            recovery_directory: r.recovery_directory.map(path),
        }
    }
}

/// A change of one job: its full record, with the registry's monotonic
/// sequence number.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct JobEvent {
    pub sequence: u64,
    pub job: JobRecord,
}

/// Hears every job change; see `Engine.set_job_observer`.
#[uniffi::export(with_foreign)]
pub trait JobObserver: Send + Sync {
    /// Called on the thread that changed the job (an export worker, or the
    /// thread of an engine call, possibly while the engine lock is held),
    /// in sequence order. It must not call into the engine synchronously:
    /// hand the event to a queue of its own (`Task { @MainActor in … }`).
    /// Terrain render jobs change when the engine reconciles the render
    /// controller (`terrain_render_status`, `job_list`).
    fn job_changed(&self, event: JobEvent);
}

/// Adapts the Swift observer to the session's.
struct Relay(Arc<dyn JobObserver>);

impl core::JobObserver for Relay {
    fn job_event(&self, event: &core::JobEvent) {
        self.0.job_changed(JobEvent {
            sequence: event.sequence,
            job: event.job.clone().into(),
        });
    }
}

pub(crate) fn relay(observer: Option<Arc<dyn JobObserver>>) -> Option<Arc<dyn core::JobObserver>> {
    observer.map(|o| Arc::new(Relay(o)) as Arc<dyn core::JobObserver>)
}

#[uniffi::export]
impl Engine {
    /// The live jobs in registration order, then the finished ones in the
    /// order they ended: the last 64 exports and imports and the last 64
    /// terrain renders.
    pub fn job_list(&self) -> Vec<JobRecord> {
        self.with_infallible(|s| s.job_list())
            .into_iter()
            .map(Into::into)
            .collect()
    }

    pub fn job_record(&self, job_id: String) -> Option<JobRecord> {
        self.with_infallible(|s| s.job_record(&job_id))
            .map(Into::into)
    }

    /// Ask a job to stop: `true` once acknowledged (a queued job is then
    /// cancelled, a running one cancelling until its teardown ends),
    /// `false` for a finished job; an error for an unknown id. Exports,
    /// imports and terrain computation are cancelled through the registry alone,
    /// without the engine lock, so acknowledgement never waits behind a long
    /// engine call; only a live terrain render takes the lock, to reach
    /// its render controller.
    pub fn cancel_job(&self, job_id: String) -> Result<bool, EngineError> {
        let jobs = self.job_registry();
        if jobs.is_live_terrain_render(&job_id) {
            return self.with(|s| s.cancel_job(&job_id));
        }
        Ok(jobs.cancel(&job_id)?)
    }

    /// Call `observer.job_changed` for every job event; `None` stops it.
    /// Kept when a new project is opened in this engine, like
    /// `set_change_observer`.
    pub fn set_job_observer(&self, observer: Option<Arc<dyn JobObserver>>) {
        self.with_infallible(|s| {
            self.jobs.supersede_registration();
            s.set_job_observer(relay(observer));
        });
    }
}

impl Engine {
    /// The current session's registry (without the engine lock), for
    /// cancel and for export jobs that register when they run.
    pub(crate) fn job_registry(&self) -> Arc<core::JobRegistry> {
        self.jobs.get()
    }
}

/// Current registry and the active native hook registration. This mirror is
/// only changed at Session's common replacement boundary; close never waits on
/// that lock or retargets a captured registration.
#[derive(Clone)]
pub(crate) struct CurrentRegistry(Arc<std::sync::Mutex<RegistryMirror>>);
struct RegistryMirror {
    current: Arc<core::JobRegistry>,
    registration: Option<Arc<RegistrationState>>,
}
#[derive(Clone)]
struct RegisteredRegistry {
    registry: Arc<core::JobRegistry>,
    lifecycle: core::AgentDocumentControl,
}
struct RegistrationState {
    owner: Arc<core::JobHookRegistration>,
    registries: std::sync::Mutex<Vec<RegisteredRegistry>>,
    session: std::sync::Weak<std::sync::Mutex<core::Session>>,
}
impl RegistrationState {
    fn registries(&self) -> Vec<RegisteredRegistry> {
        self.registries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    /// Probe outside the mirror/owner gates, then move proven quiescent old
    /// registry owners out for Drop after the metadata mutex. Current survives.
    fn prune_quiescent(&self) {
        let captured = self.registries();
        let obsolete: Vec<_> = captured
            .iter()
            .take(captured.len().saturating_sub(1))
            .filter(|item| {
                let snapshot = item.registry.retirement_snapshot_for(&self.owner);
                snapshot.settled && snapshot.physical_live_job_ids.is_empty()
            })
            .map(|item| item.registry.clone())
            .collect();
        let mut displaced = Vec::with_capacity(obsolete.len());
        {
            let mut retained = self
                .registries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut index = 0;
            while index + 1 < retained.len() {
                if obsolete
                    .iter()
                    .any(|registry| Arc::ptr_eq(registry, &retained[index].registry))
                {
                    displaced.push(retained.remove(index));
                } else {
                    index += 1;
                }
            }
        }
        drop(displaced);
    }
    fn current(&self) -> Arc<core::JobRegistry> {
        self.registries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last()
            .expect("registration retains its initial registry")
            .registry
            .clone()
    }
}
impl CurrentRegistry {
    pub(crate) fn new(jobs: Arc<core::JobRegistry>) -> Self {
        Self(Arc::new(std::sync::Mutex::new(RegistryMirror {
            current: jobs,
            registration: None,
        })))
    }
    pub(crate) fn get(&self) -> Arc<core::JobRegistry> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .current
            .clone()
    }
    pub(crate) fn set(&self, jobs: Arc<core::JobRegistry>, lifecycle: core::AgentDocumentControl) {
        let registration = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .registration
            .clone();
        if let Some(registration) = registration {
            registration.prune_quiescent();
        }
        let prepared_registry = RegisteredRegistry {
            registry: jobs.clone(),
            lifecycle,
        };
        let mut displaced_lifecycle = None;
        let displaced = {
            let mut mirror = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(registration) = &mirror.registration {
                let mut retained = registration
                    .registries
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let missing = !retained
                    .iter()
                    .any(|registry| Arc::ptr_eq(&registry.registry, &jobs));
                if missing {
                    retained.reserve(1);
                }
                if let Some(_publication) = registration.owner.admit_publication() {
                    if missing {
                        retained.push(prepared_registry);
                    } else if let Some(current) = retained
                        .iter_mut()
                        .find(|entry| Arc::ptr_eq(&entry.registry, &jobs))
                    {
                        displaced_lifecycle = Some(std::mem::replace(
                            &mut current.lifecycle,
                            prepared_registry.lifecycle,
                        ));
                    }
                }
            }
            std::mem::replace(&mut mirror.current, jobs.clone())
        };
        // Even if retirement already cleared its mirror entry before this late
        // replacement, the inherited private owner remains a refusal tombstone.
        jobs.clear_retired_host_hooks();
        drop(displaced);
        drop(displaced_lifecycle);
        let registration = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .registration
            .clone();
        if let Some(registration) = registration {
            registration.prune_quiescent();
        }
    }
    fn install(&self, registration: Arc<RegistrationState>) {
        let displaced = {
            let mut mirror = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(previous) = &mirror.registration {
                previous.owner.retire();
            }
            mirror.registration.replace(registration)
        };
        drop(displaced);
    }
    fn supersede_registration(&self) {
        let displaced = {
            let mut mirror = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(previous) = &mirror.registration {
                previous.owner.retire();
            }
            mirror.registration.take()
        };
        drop(displaced);
    }
    fn clear(&self, registration: &Arc<RegistrationState>) {
        let displaced = {
            let mut mirror = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if mirror
                .registration
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, registration))
            {
                mirror.registration.take()
            } else {
                None
            }
        };
        drop(displaced);
    }
}

/// Exact native observer/admission attachment. Retirement is a bounded gate,
/// while snapshots and cleanup must run off MainActor. Prior registries remain
/// accounted for until their actual runner/callback handles have dropped.
#[derive(uniffi::Object)]
pub struct JobRegistrationControl {
    mirror: CurrentRegistry,
    registration: Arc<RegistrationState>,
}
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct JobRetirementSnapshot {
    pub registry_id: String,
    pub jobs: Vec<JobAdmissionEntry>,
    pub sequence: u64,
    pub physical_live_job_ids: Vec<String>,
    pub settled: bool,
}
impl From<core::JobRetirementSnapshot> for JobRetirementSnapshot {
    fn from(snapshot: core::JobRetirementSnapshot) -> Self {
        Self {
            registry_id: snapshot.registry_id,
            sequence: snapshot.sequence,
            jobs: snapshot
                .jobs
                .into_iter()
                .map(|entry| JobAdmissionEntry {
                    job: entry.job.into(),
                    held: entry.held,
                })
                .collect(),
            physical_live_job_ids: snapshot.physical_live_job_ids,
            settled: snapshot.settled,
        }
    }
}
#[uniffi::export]
impl JobRegistrationControl {
    /// Does not acquire Engine.session or registry Table, even during admission.
    pub fn retire(&self) {
        self.registration.owner.retire();
    }
    pub fn job_admission_snapshot(&self) -> JobAdmissionSnapshot {
        self.registration
            .current()
            .admission_snapshot_for(&self.registration.owner)
            .into()
    }
    pub fn job_retirement_snapshots(&self) -> Vec<JobRetirementSnapshot> {
        self.registration
            .registries()
            .into_iter()
            .map(|registry| {
                registry
                    .registry
                    .retirement_snapshot_for(&self.registration.owner)
                    .into()
            })
            .collect()
    }
    pub fn release_job(&self, job_id: String) -> bool {
        self.registration.registries().iter().rev().any(|registry| {
            registry
                .registry
                .owns_job(&self.registration.owner, &job_id)
                && registry.registry.release(&job_id)
        })
    }
    /// Never resolves a different registration or a replacement's new jobs.
    /// Non-terrain jobs use their captured registry only. Terrain cancellation
    /// reaches the actual original controller off MainActor, after rechecking
    /// the captured registry and incarnation under that Session. No retargeting.
    pub fn cancel_job(&self, job_id: String) -> Result<bool, EngineError> {
        for captured in self.registration.registries().iter().rev() {
            let registry = &captured.registry;
            if !registry.owns_job(&self.registration.owner, &job_id) {
                continue;
            }
            if registry.is_live_terrain_render(&job_id) {
                let session = self
                    .registration
                    .session
                    .upgrade()
                    .ok_or_else(|| core::SessionError::JobNotFound(job_id.clone()))?;
                let mut session = session
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !captured
                    .lifecycle
                    .same_document(&session.agent_document_control())
                    || !Arc::ptr_eq(registry, &session.jobs())
                {
                    return Err(core::SessionError::JobNotFound(job_id).into());
                }
                return session.cancel_job(&job_id).map_err(Into::into);
            }
            return registry.cancel(&job_id).map_err(Into::into);
        }
        Err(core::SessionError::JobNotFound(job_id).into())
    }
    /// Safe only after all captured snapshots are settled and physically empty.
    /// An older cleanup cannot clear a newer same-registry attachment. Retired
    /// owner tombstones continue refusing uncoordinated late registration.
    pub fn clear_hooks(&self) -> bool {
        self.retire();
        let registries = self.registration.registries();
        if registries.iter().any(|registry| {
            let snapshot = registry
                .registry
                .retirement_snapshot_for(&self.registration.owner);
            !snapshot.settled || !snapshot.physical_live_job_ids.is_empty()
        }) {
            return false;
        }
        self.mirror.clear(&self.registration);
        for registry in registries {
            registry.registry.clear_host_hooks(&self.registration.owner);
        }
        true
    }
}

#[uniffi::export]
impl Engine {
    /// Native pair attachment is serialized with actual Session replacement.
    /// The returned receipt is the only authority for late hook cleanup.
    pub fn attach_job_registration(
        &self,
        observer: Option<Arc<dyn JobObserver>>,
        admission: Option<Arc<dyn JobAdmission>>,
    ) -> Arc<JobRegistrationControl> {
        self.with_infallible(|session| {
            let owner = Arc::new(core::JobHookRegistration::default());
            let registration = Arc::new(RegistrationState {
                owner: owner.clone(),
                registries: std::sync::Mutex::new(vec![RegisteredRegistry {
                    registry: session.jobs(),
                    lifecycle: session.agent_document_control(),
                }]),
                session: Arc::downgrade(&self.session),
            });
            self.jobs.install(registration.clone());
            session.jobs().set_host_hooks(core::NativeJobHooks {
                registration: Some(owner),
                observer: relay(observer),
                admission: admission_relay(admission),
            });
            Arc::new(JobRegistrationControl {
                mirror: self.jobs.clone(),
                registration,
            })
        })
    }
}

fn listen(
    listener: &Option<Arc<dyn ExportListener>>,
) -> impl FnMut(core::ExportProgress) -> bool + '_ {
    move |p| {
        listener
            .as_ref()
            .is_none_or(|l| l.progress(p.done_rows, p.total_rows))
    }
}

/// The listener's own cancel, polled while #325's admission holds the job.
fn cancel_requested(listener: &Option<Arc<dyn ExportListener>>) -> impl Fn() -> bool + '_ {
    move || listener.as_ref().is_some_and(|l| l.cancel_requested())
}

pub(crate) fn run_raster(
    job: &core::RasterExportJob,
    jobs: &core::JobRegistry,
    path: String,
    listener: Option<Arc<dyn ExportListener>>,
) -> Result<RasterExport, EngineError> {
    Ok(job
        .run_registered_unless_cancelled(
            jobs,
            core::JobRequest::default(),
            Path::new(&path),
            &mut listen(&listener),
            &cancel_requested(&listener),
        )?
        .into_new()?
        .into())
}

pub(crate) fn run_svg(
    job: &core::SvgExportJob,
    jobs: &core::JobRegistry,
    path: String,
    listener: Option<Arc<dyn ExportListener>>,
) -> Result<SvgExport, EngineError> {
    Ok(job
        .run_registered_unless_cancelled(
            jobs,
            core::JobRequest::default(),
            Path::new(&path),
            &mut listen(&listener),
            &cancel_requested(&listener),
        )?
        .into_new()?
        .into())
}

#[uniffi::export]
impl Engine {
    /// Journal this engine's jobs, and read other processes' jobs of the
    /// same document, under a job journal root (#538): `None` is this Mac's
    /// default (`~/Library/Application Support/Better Cartography/Jobs`, or
    /// `$CARTO_JOB_JOURNAL_DIR`), `Some` that directory. Applied to the
    /// current session and every later one (open, revert, new). Never
    /// called: no journal. `job_list`, `job_record` and `cancel_job` then
    /// also see the jobs `carto` and other app processes run on the same
    /// document; a job of another process is not cancelled from here.
    pub fn set_job_journal_directory(&self, path: Option<String>) {
        let root = match path {
            Some(path) => Some(std::path::PathBuf::from(path)),
            None => core::default_job_journal_directory(),
        };
        if let Ok(mut current) = self.job_journal_directory.lock() {
            current.clone_from(&root);
        }
        self.with_infallible(|s| s.set_job_journal_directory(root));
    }
}

/// A job the admission hook is asked about (#325): what `carto_session`'s
/// `JobSpec` says, without its cancel hook.
///
/// Only jobs that register through the registry reach the hook: exports,
/// imports. Mirrored canvas terrain renders are inserted by the session's
/// `reconcile_terrain_jobs` without `admit` (the render controller's own
/// `WaitingForCapacity` scheduling decides when they run); the coordinator
/// sees them only as `JobEvent`s (`kind == TerrainRender`) through the job
/// observer and cancels them with `Engine.cancel_job`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct JobAdmissionRequest {
    /// Exact registration identity allocated before this callback. It must be
    /// matched with a snapshot of the same registry, not request metadata.
    pub registry_id: String,
    pub job_id: String,
    pub kind: JobKind,
    pub operation_id: Option<String>,
    pub idempotency_key: Option<String>,
    pub label: String,
    /// The job runs inside an engine call, under the engine lock: it must
    /// get `Admit` or `Refuse` (the registry refuses a `Hold` of it).
    pub inline: bool,
}

impl From<(&core::JobSpec, &core::JobAdmissionIdentity)> for JobAdmissionRequest {
    fn from((spec, identity): (&core::JobSpec, &core::JobAdmissionIdentity)) -> Self {
        JobAdmissionRequest {
            registry_id: identity.registry_id.clone(),
            job_id: identity.job_id.as_str().into(),
            kind: spec.kind.into(),
            operation_id: spec.operation_id.map(str::to_string),
            idempotency_key: spec.request.idempotency_key.clone(),
            label: spec.label.clone(),
            inline: spec.inline,
        }
    }
}

/// The hook's answer; mirrors `carto_session::Admission`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Admission {
    Admit,
    /// The registration fails with `JobRefused { reason }`.
    Refuse {
        reason: String,
    },
    /// Registered but kept `queued` until `Engine.release_job` (or a
    /// cancel). Never for an inline job.
    Hold,
}

impl From<Admission> for core::Admission {
    fn from(admission: Admission) -> Self {
        match admission {
            Admission::Admit => core::Admission::Admit,
            Admission::Refuse { reason } => core::Admission::Refuse { reason },
            Admission::Hold => core::Admission::Hold,
        }
    }
}

/// #325's admission hook for Swift; see `Engine.set_job_admission`. The
/// policy lives in the app's resource coordinator (CartoAgent), the single
/// policy owner; the engine has none.
#[uniffi::export(with_foreign)]
pub trait JobAdmission: Send + Sync {
    /// Under the registry lock, on the registering thread, possibly with the
    /// engine lock held: decide from a snapshot, never call the engine.
    /// `request.inline` must get Admit or Refuse (a Hold is refused by the
    /// registry). `live` is the registry's live jobs in registration order.
    fn admit(&self, request: JobAdmissionRequest, live: Vec<JobRecord>) -> Admission;
    fn registration_aborted(&self, request: JobAdmissionRequest);
}

/// Adapts the Swift hook to the session's, like `Relay` for the observer.
struct AdmissionRelay(Arc<dyn JobAdmission>);

impl core::JobAdmission for AdmissionRelay {
    fn registration_aborted(&self, spec: &core::JobSpec, identity: &core::JobAdmissionIdentity) {
        self.0.registration_aborted((spec, identity).into());
    }
    fn admit(
        &self,
        spec: &core::JobSpec,
        live: &[core::JobRecord],
        identity: &core::JobAdmissionIdentity,
    ) -> core::Admission {
        self.0
            .admit(
                (spec, identity).into(),
                live.iter().cloned().map(Into::into).collect(),
            )
            .into()
    }
}

/// Host admission reconciliation, read coherently from one own registry.
/// This record contains no foreign journal records and does not reconcile
/// terrain-controller status. `registry_id` must match the pending request;
/// a replaced registry cannot prove that an old request is absent.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct JobAdmissionSnapshot {
    pub registry_id: String,
    /// Latest event sequence. Releasing a hold changes `held` without an
    /// event, so consumers must also revalidate their local mutation epoch.
    pub sequence: u64,
    pub closed: bool,
    pub jobs: Vec<JobAdmissionEntry>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct JobAdmissionEntry {
    pub job: JobRecord,
    pub held: bool,
}

impl From<core::JobAdmissionSnapshot> for JobAdmissionSnapshot {
    fn from(snapshot: core::JobAdmissionSnapshot) -> Self {
        JobAdmissionSnapshot {
            registry_id: snapshot.registry_id,
            sequence: snapshot.sequence,
            closed: snapshot.closed,
            jobs: snapshot
                .jobs
                .into_iter()
                .map(|entry| JobAdmissionEntry {
                    job: entry.job.into(),
                    held: entry.held,
                })
                .collect(),
        }
    }
}

pub(crate) fn admission_relay(
    admission: Option<Arc<dyn JobAdmission>>,
) -> Option<Arc<dyn core::JobAdmission>> {
    admission.map(|a| Arc::new(AdmissionRelay(a)) as Arc<dyn core::JobAdmission>)
}

#[uniffi::export]
impl Engine {
    /// Host-only, registry-only admission reconciliation. No engine lock,
    /// journal IO or observer delivery is involved. Call outside bridge locks:
    /// the registry lock may wait for an in-progress admission callback.
    pub fn job_admission_snapshot(&self) -> JobAdmissionSnapshot {
        self.job_registry().admission_snapshot().into()
    }

    /// `None` admits every job. Kept across sessions like
    /// `set_job_observer`: open, new and revert install it on the new
    /// session's registry. Mirrored terrain renders never pass through it.
    pub fn set_job_admission(&self, admission: Option<Arc<dyn JobAdmission>>) {
        self.with_infallible(|s| {
            self.jobs.supersede_registration();
            s.set_job_admission(admission_relay(admission));
        });
    }

    /// Let a held job start; `true` when it was held. No engine lock: the
    /// registry alone, like `cancel_job` for an export.
    pub fn release_job(&self, job_id: String) -> bool {
        self.job_registry().release(&job_id)
    }
}

#[cfg(test)]
mod tests;
