//! One job registry per session (#497, ADR 0012 "Jobs and cancellation").
//!
//! Exports, prepared imports and canvas terrain renders each run as a job
//! with an id, a kind, the manifest row that started it, a state, counted
//! progress and, once terminal, its outputs and outcome. The registry is
//! Rust-owned: the FFI and the CLI read it, Swift keeps no second list.
//!
//! - Cancel is acknowledged at once (`cancelling`, or `cancelled` for a job
//!   that never started); the end of teardown is a later terminal event.
//! - A terminal record never changes again: late progress or a late finish
//!   is ignored.
//! - A retried idempotency key returns the live job or its recorded
//!   outcome ([`JobTicket::Existing`]) and starts nothing.
//! - Progress is counts and stage names, never an invented percentage.
//! - [`JobAdmission`] is #325's hook to refuse or hold a job; there is no
//!   policy here.
//!
//! The registry has its own mutex and never takes the engine lock, so
//! workers report through their [`JobHandle`] while the session (and the
//! app's engine lock) is free. Records are kept in memory only: the live
//! jobs and the last [`TERMINAL_RECORDS`] terminal ones of each class:
//! keyed jobs, unkeyed jobs, and unkeyed canvas terrain renders. Unkeyed
//! imports and canvas churn never evict an idempotency key's outcome;
//! later keyed completions can expire that bounded retry window.
//! With a journal ([`JobRegistry::set_journal`], #538) the events are also
//! appended to a file other processes read, and the registry's list, record
//! lookups, keys and cancel answer for other processes' jobs of the same
//! document too (see [`crate::JobJournal`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use carto_core::LayerId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::job_journal::{JobJournal, JournalHeader};
mod agent_cancel;
use crate::terrain_render::{TerrainRenderStage, TerrainRenderStatus};
use crate::{Session, SessionError};

/// How many terminal records a registry keeps of each class (keyed jobs,
/// unkeyed jobs, unkeyed terrain renders), oldest of its class dropped first.
pub const TERMINAL_RECORDS: usize = 64;

/// The same retention classes govern the registry and journal listings.
/// Keys take precedence over kind: the public terrain-render constructor
/// accepts a key too, although actual mirrored canvas renders have none.
#[derive(Clone, Copy)]
pub(crate) enum TerminalClass {
    Keyed,
    Unkeyed,
    TerrainRender,
}

impl TerminalClass {
    pub(crate) const COUNT: usize = 3;
}

/// A job's identity: a UUID v4 string.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct JobId(String);

#[cfg(test)]
thread_local! {
    /// Deterministic UUID-collision input only. Production allocation has no
    /// environment variable, CLI flag, public setter or alternate authority.
    static NEXT_TEST_JOB_ID: std::cell::RefCell<Option<JobId>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_test_job_id<T>(id: JobId, body: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            NEXT_TEST_JOB_ID.with(|next| *next.borrow_mut() = None);
        }
    }
    NEXT_TEST_JOB_ID.with(|next| {
        assert!(next.borrow().is_none());
        *next.borrow_mut() = Some(id);
    });
    let _reset = Reset;
    body()
}

impl JobId {
    fn new() -> Self {
        #[cfg(test)]
        if let Some(id) = NEXT_TEST_JOB_ID.with(|next| next.borrow_mut().take()) {
            return id;
        }
        JobId(uuid::Uuid::new_v4().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `id` as given, unchecked: a lookup key (an unknown id finds nothing).
    pub(crate) fn from_raw(id: &str) -> Self {
        JobId(id.to_string())
    }
}

impl std::fmt::Display for JobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::str::FromStr for JobId {
    type Err = SessionError;

    /// A job id is a UUID; anything else is no job of any registry.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        uuid::Uuid::parse_str(s)
            .map(|id| JobId(id.to_string()))
            .map_err(|_| SessionError::JobNotFound(s.to_string()))
    }
}

/// What a job does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Analysis,
    Export,
    TerrainRender,
    Import,
    /// Contour/class generation, mask/source verification, pipeline runs and
    /// benchmarks. Elevation-source imports remain `Import`, canvas terrain
    /// renders remain `TerrainRender`, and map output remains `Export` (#612).
    Terrain,
    /// Local model verification owned by a typed host worker.
    Model,
}

/// Where a job is. Terminal: `completed`, `failed`, `cancelled`,
/// `unknown_effect`. Transitions: queued → running | cancelled | failed;
/// running → cancelling | completed | failed | cancelled | unknown_effect;
/// cancelling → cancelled | completed | failed | unknown_effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    /// Cancel was acknowledged; teardown has not finished yet.
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    /// The job's external effect cannot be proven absent (a failed
    /// rollback, or the session closed while it ran).
    UnknownEffect,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            JobState::Completed | JobState::Failed | JobState::Cancelled | JobState::UnknownEffect
        )
    }

    /// Whether `self → next` is a transition of the state machine above.
    /// The registry refuses any other change of state: in particular
    /// `queued → completed` (a job completes only after it ran) and any
    /// change out of a terminal state.
    pub fn can_become(self, next: JobState) -> bool {
        use JobState::*;
        match self {
            Queued => matches!(next, Running | Cancelled | Failed),
            Running => matches!(
                next,
                Cancelling | Completed | Failed | Cancelled | UnknownEffect
            ),
            Cancelling => matches!(next, Cancelled | Completed | Failed | UnknownEffect),
            Completed | Failed | Cancelled | UnknownEffect => false,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::Cancelling => "cancelling",
            JobState::Completed => "completed",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
            JobState::UnknownEffect => "unknown_effect",
        }
    }
}

impl JobKind {
    pub fn as_str(self) -> &'static str {
        match self {
            JobKind::Analysis => "analysis",
            JobKind::Export => "export",
            JobKind::TerrainRender => "terrain_render",
            JobKind::Import => "import",
            JobKind::Terrain => "terrain",
            JobKind::Model => "model",
        }
    }
}

/// How far a job is: `done` of `total` units of the named stage (`total`
/// is `None` when unknown). Counts only, never a percentage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobProgress {
    pub stage: String,
    pub done: u64,
    pub total: Option<u64>,
}

/// A file a job wrote; reported on its terminal event. `published` is
/// whether it is at its destination (for an unknown effect: a target the
/// failed rollback may have left changed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobOutput {
    pub path: PathBuf,
    pub published: bool,
}

/// One job as the registry knows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobRecord {
    pub id: JobId,
    pub kind: JobKind,
    /// The manifest row that started the job (`export.raster.run`); `None`
    /// for a canvas terrain render.
    pub operation_id: Option<String>,
    pub idempotency_key: Option<String>,
    /// A bound filesystem effect can only replay the same reviewed request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) request_sha256: Option<String>,
    pub label: String,
    pub state: JobState,
    pub cancel_requested: bool,
    pub progress: Option<JobProgress>,
    pub outputs: Vec<JobOutput>,
    /// The job's result value once completed (an import's `{"layer_id"}`).
    pub result: Option<serde_json::Value>,
    pub diagnostic: Option<String>,
    /// A map export whose companion rollback failed keeps its recovery
    /// files here.
    pub recovery_directory: Option<PathBuf>,
}

impl JobRecord {
    pub(crate) fn terminal_class(&self) -> TerminalClass {
        if self.idempotency_key.is_some() {
            TerminalClass::Keyed
        } else if self.kind == JobKind::TerrainRender {
            TerminalClass::TerrainRender
        } else {
            TerminalClass::Unkeyed
        }
    }
}

/// A change of one job: the full record after it, stamped with the
/// registry's monotonic sequence number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobEvent {
    pub sequence: u64,
    #[serde(flatten)]
    pub job: JobRecord,
}

/// Bounded capability transport, distinct from the complete native event wire.
/// When details are omitted, absent result/output/key fields are not evidence
/// that the underlying record had none. Identity, state and progress counts stay
/// exact; display strings may be clipped. Native observers keep full records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobInspection {
    pub record: JobRecord,
    pub details_omitted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobObservation {
    pub sequence: u64,
    pub inspection: JobInspection,
}

/// Polling never installs or replaces a native observer. The cursor is scoped
/// to this exact registry, and a gap requires a fresh job snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobObservationPage {
    pub document_id: String,
    pub registry_id: String,
    pub events: Vec<JobObservation>,
    pub next_sequence: u64,
    pub latest_sequence: u64,
    pub gap: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobInspectionPage {
    pub document_id: String,
    pub registry_id: String,
    pub jobs: Vec<JobInspection>,
    pub next_after_job_id: Option<String>,
}

pub(crate) const OBSERVATION_RECORDS: usize = 128;
pub(crate) const INSPECTION_RECORD_BYTES: usize = 16 * 1024;

/// Count serialization without allocating an unbounded intermediate JSON value.
struct InspectionSize(usize);
impl std::io::Write for InspectionSize {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        if self.0 > INSPECTION_RECORD_BYTES {
            return Err(std::io::Error::other(
                "job detail exceeds capability budget",
            ));
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl JobInspection {
    pub(crate) fn capture(record: &JobRecord) -> Self {
        if serde_json::to_writer(InspectionSize(0), record).is_ok() {
            return Self {
                record: record.clone(),
                details_omitted: false,
            };
        }
        fn clipped(text: &str, limit: usize) -> String {
            text.chars().take(limit).collect()
        }
        Self {
            record: JobRecord {
                id: record.id.clone(),
                kind: record.kind,
                operation_id: record.operation_id.as_ref().map(|s| clipped(s, 128)),
                idempotency_key: None,
                request_sha256: None,
                label: clipped(&record.label, 512),
                state: record.state,
                cancel_requested: record.cancel_requested,
                progress: record.progress.as_ref().map(|p| JobProgress {
                    stage: clipped(&p.stage, 128),
                    done: p.done,
                    total: p.total,
                }),
                outputs: Vec::new(),
                result: None,
                diagnostic: record.diagnostic.as_ref().map(|s| clipped(s, 512)),
                recovery_directory: None,
            },
            details_omitted: true,
        }
    }
}

/// What a caller asks of a new job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobRequest {
    /// Scoped to the registry (one session): the same key while a job with
    /// it is live or recorded returns that job and starts nothing.
    pub idempotency_key: Option<String>,
    /// Replaces the default label.
    pub label: Option<String>,
}

type CancelHook = Arc<dyn Fn() + Send + Sync>;

/// A job to register.
#[derive(Clone)]
pub struct JobSpec {
    pub kind: JobKind,
    pub operation_id: Option<&'static str>,
    pub request: JobRequest,
    pub(crate) request_sha256: Option<String>,
    pub label: String,
    /// Called (outside the registry lock) when cancel is acknowledged, to
    /// stop the work: an export's control, a terrain read control.
    pub on_cancel: Option<CancelHook>,
    /// The job runs on the caller's thread inside a `&mut Session` call
    /// (the app's engine lock is held), so it cannot wait: an admission
    /// [`Admission::Hold`] is refused instead (`JobRefused`).
    pub inline: bool,
    /// The layer the job works on, when it works on one layer (Prepare
    /// Offline): the registry answers [`JobRegistry::job_layer`] from it,
    /// so a host matches the job to its layer by id, never by label.
    pub layer: Option<LayerId>,
}

impl JobSpec {
    pub(crate) fn verify_replay(&self, record: &JobRecord) -> Result<(), SessionError> {
        if self.request_sha256 != record.request_sha256 {
            return Err(SessionError::JobRefused {reason:"This job key already belongs to a different operation, result generation or destination. Choose a new key for another export.".into()});
        }
        Ok(())
    }
    fn with(kind: JobKind, operation_id: Option<&'static str>, request: JobRequest) -> Self {
        let label = request
            .label
            .clone()
            .unwrap_or_else(|| default_label(kind, operation_id));
        JobSpec {
            kind,
            operation_id,
            request,
            request_sha256: None,
            label,
            on_cancel: None,
            inline: false,
            layer: None,
        }
    }

    pub fn export(operation_id: &'static str, request: JobRequest) -> Self {
        Self::with(JobKind::Export, Some(operation_id), request)
    }

    pub fn import(operation_id: &'static str, request: JobRequest) -> Self {
        Self::with(JobKind::Import, Some(operation_id), request)
    }

    pub(crate) fn model_verification(request: JobRequest) -> Self {
        Self::with(JobKind::Model, Some("model.weights.verify"), request)
    }

    pub fn terrain_render(request: JobRequest) -> Self {
        Self::with(JobKind::TerrainRender, None, request)
    }

    /// The label, unless the request names one.
    pub fn labelled(mut self, label: impl Into<String>) -> Self {
        if self.request.label.is_none() {
            self.label = label.into();
        }
        self
    }

    pub fn on_cancel(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_cancel = Some(Arc::new(hook));
        self
    }

    /// Names the layer the job works on (see [`JobSpec::layer`]).
    pub fn for_layer(mut self, layer: LayerId) -> Self {
        self.layer = Some(layer);
        self
    }

    /// Marks the job inline (see [`JobSpec::inline`]).
    pub fn run_inline(mut self) -> Self {
        self.inline = true;
        self
    }

    /// An export job of `operation_id` writing `path`, labelled
    /// `Export <file name>` unless the request names a label. The one
    /// place the session, the FFI and the CLI build an export job.
    pub fn export_to(operation_id: &'static str, path: &Path, request: JobRequest) -> Self {
        Self::export(operation_id, request).labelled(format!("Export {}", file_label(path)))
    }
}

/// The file name of `path` (the whole path when it has none, and without a
/// URL's query or fragment), for a label.
pub(crate) fn file_label(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let raw = raw.split(['?', '#']).next().unwrap_or(&raw);
    Path::new(raw)
        .file_name()
        .map_or_else(|| raw.to_string(), |n| n.to_string_lossy().into_owned())
}

fn default_label(kind: JobKind, operation_id: Option<&str>) -> String {
    match (kind, operation_id) {
        (_, Some(id)) => id.to_string(),
        (JobKind::TerrainRender, None) => "Terrain render".into(),
        (kind, None) => kind.as_str().into(),
    }
}

/// What [`JobRegistry::register`] gives back.
// The record is returned by value, as #43 consumes it; a ticket is short-lived.
#[allow(clippy::large_enum_variant)]
pub enum JobTicket {
    /// A new job: the caller runs it through the handle.
    New(JobHandle),
    /// A job with the same idempotency key, live or recorded; nothing new
    /// was started.
    Existing(JobRecord),
}

/// A job-aware operation's result: the started value, or the job an
/// earlier call with the same idempotency key started.
#[allow(clippy::large_enum_variant)]
pub enum Started<T> {
    New(T),
    Existing(JobRecord),
}

fn already(record: &JobRecord) -> SessionError {
    SessionError::Other(format!(
        "job {} with this idempotency key is already {}",
        record.id,
        record.state.as_str()
    ))
}

impl<T> Started<T> {
    pub fn map<U>(self, convert: impl FnOnce(T) -> U) -> Started<U> {
        match self {
            Self::New(value) => Started::New(convert(value)),
            Self::Existing(record) => Started::Existing(record),
        }
    }
    /// The new value; `Err` naming the existing job when there is none.
    pub fn into_new(self) -> Result<T, SessionError> {
        match self {
            Started::New(value) => Ok(value),
            Started::Existing(record) => Err(already(&record)),
        }
    }
}

/// #325's answer to a new job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Admit,
    Refuse {
        reason: String,
    },
    /// Registered but kept `queued` (its `start` blocks) until
    /// [`JobRegistry::release`].
    Hold,
}

/// Decides whether a job may start. Called with the registry locked: it
/// must not call the registry.
///
/// [`Admission::Hold`] keeps the job `queued` and makes its
/// [`JobHandle::start`] block until [`JobRegistry::release`] or a cancel.
/// That is only safe for a job started off the engine lock (an export or
/// terrain import worker). A job with [`JobSpec::inline`] set runs inside a
/// `&mut Session` call, under the app's engine lock: holding it would block
/// ordinary session access, so the registry refuses it (`JobRefused`, naming
/// the hold) rather than wait. Host registry cancellation remains available
/// outside that lock. #325 should decide inline jobs with `Admit` or `Refuse`.
///
/// `live` is this registry's live jobs only, never another process's
/// journaled ones (#538).
pub trait JobAdmission: Send + Sync {
    fn admit(
        &self,
        spec: &JobSpec,
        live: &[JobRecord],
        identity: &JobAdmissionIdentity,
    ) -> Admission;
    /// A provisional admission never published. Invoked after releasing the
    /// registry/cancellation locks; no terminal record is fabricated for it.
    fn registration_aborted(&self, _spec: &JobSpec, _identity: &JobAdmissionIdentity) {}
}

/// Allocated by the registry before asking its admission hook. A granted
/// registration uses this exact job id; request metadata is not an identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobAdmissionIdentity {
    pub registry_id: String,
    pub job_id: JobId,
}

/// One registry's coherent admission bookkeeping. No journal, render-controller
/// reconciliation or observer callback runs while taking this snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct JobAdmissionSnapshot {
    pub registry_id: String,
    /// Latest event sequence, not a revision for hold releases. Consumers
    /// must prevent stale snapshots overwriting their local release state.
    pub sequence: u64,
    pub closed: bool,
    pub jobs: Vec<JobAdmissionEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JobAdmissionEntry {
    pub job: JobRecord,
    pub held: bool,
}

/// Physical runner ownership is distinct from a terminal/unknown job record.
/// `settled` includes entered registration and its initial callback delivery.
#[derive(Debug, Clone, PartialEq)]
pub struct JobRetirementSnapshot {
    pub registry_id: String,
    pub jobs: Vec<JobAdmissionEntry>,
    pub sequence: u64,
    pub physical_live_job_ids: Vec<String>,
    pub settled: bool,
}

/// Native registration identity. Retirement never takes the registry mutex.
#[derive(Debug)]
pub struct JobHookRegistration {
    id: uuid::Uuid,
    retired: std::sync::atomic::AtomicBool,
    publication: Mutex<()>,
    pending: std::sync::atomic::AtomicUsize,
}
impl Default for JobHookRegistration {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4(),
            retired: Default::default(),
            publication: Mutex::new(()),
            pending: Default::default(),
        }
    }
}
pub struct JobHookPublication<'a>(#[allow(dead_code)] MutexGuard<'a, ()>);
impl JobHookRegistration {
    /// Prepared registry-owner moves only; no IO/callback/Drop in this section.
    pub fn admit_publication(&self) -> Option<JobHookPublication<'_>> {
        let permit = self
            .publication
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.is_retired() {
            None
        } else {
            Some(JobHookPublication(permit))
        }
    }
    pub fn retire(&self) {
        let _publication = self
            .publication
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.retired
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub fn is_retired(&self) -> bool {
        self.retired.load(std::sync::atomic::Ordering::Acquire)
    }
}

#[derive(Clone)]
pub struct NativeJobHooks {
    pub registration: Option<Arc<JobHookRegistration>>,
    pub observer: Option<Arc<dyn JobObserver>>,
    pub admission: Option<Arc<dyn JobAdmission>>,
}

/// Hears every job change.
///
/// Called on the thread that changed the job (an export worker, or the
/// thread of an engine call, possibly with the engine lock held), or on
/// the thread already delivering an earlier event, which then delivers
/// this one too, in sequence order. It must not call into the engine
/// synchronously: hand the event to a queue of its own (Swift: a
/// `Task { @MainActor in … }`). Terrain render jobs mirror the render
/// controller: their events are emitted when the session reconciles its
/// statuses (`Session::terrain_render_status`, `Session::job_list`), not
/// when the render thread moves. With no observer the events are dropped;
/// the records stay truthful.
pub trait JobObserver: Send + Sync {
    fn job_event(&self, event: &JobEvent);
}

/// Which records [`JobRegistry::list_in`] returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobListScope {
    /// This registry's jobs only; no journal is read.
    Own,
    /// This registry's jobs, then other processes' live ones.
    ForeignLive,
    /// [`JobRegistry::list`]: also other processes' terminal records.
    All,
}

struct Entry {
    record: JobRecord,
    on_cancel: Option<CancelHook>,
    held: bool,
    /// The (layer, request id) a mirrored terrain render is.
    terrain: Option<(LayerId, String)>,
    /// [`JobSpec::layer`].
    layer: Option<LayerId>,
    registration_id: Option<uuid::Uuid>,
    /// Original immutable journal/session/registration binding. This is never
    /// resolved from whichever journal or native hook happens to be current.
    cancel_target: Option<crate::job_cancel::JobCancelTarget>,
}

#[derive(Default)]
struct Table {
    jobs: HashMap<JobId, Entry>,
    /// Live jobs in registration order.
    live: Vec<JobId>,
    /// Terminal keyed jobs, oldest first, with their terminal event sequence.
    /// Only later keyed completions can displace an idempotency outcome.
    keyed_terminal: VecDeque<(u64, JobId)>,
    /// Terminal unkeyed non-canvas jobs, oldest first.
    terminal: VecDeque<(u64, JobId)>,
    /// Terminal unkeyed terrain renders, oldest first: canvas churn cannot
    /// displace either keyed jobs or recent unkeyed imports/exports.
    terrain_terminal: VecDeque<(u64, JobId)>,
    // Ring eviction cannot discard the original record of an issued callback
    // which is still physically owned. Its final result is reconciled once;
    // the actual handle Drop removes this exceptional retention.
    physically_retained_terminal: VecDeque<(u64, JobId)>,
    sequence: u64,
    observations: VecDeque<JobObservation>,
    observations_dropped_through: u64,
    /// Mirrored terrain renders by (layer, request id).
    terrain: HashMap<(LayerId, String), JobId>,
    observer: Option<Arc<dyn JobObserver>>,
    /// Where the events also go for other processes (#538); see
    /// [`JobRegistry::set_journal`].
    journal: Option<Arc<JobJournal>>,
    /// Journals replaced while jobs that started in them were live (#563),
    /// with those jobs: their events, the terminal one included, still go
    /// there, and an entry is dropped once its last job ended.
    retired: Vec<(Arc<JobJournal>, HashSet<JobId>)>,
    admission: Option<Arc<dyn JobAdmission>>,
    hook_registration: Option<Arc<JobHookRegistration>>,
    physical_live: HashMap<JobId, Option<uuid::Uuid>>,
    outbox: VecDeque<(Arc<dyn JobObserver>, JobEvent)>,
    delivering: bool,
    /// The session closed: no job registers, no terrain render is mirrored
    /// and the observer is gone (see [`JobRegistry::close`]).
    closed: bool,
}

/// All variable-sized copies and observer ownership are prepared before final
/// run admission. Publication moves these values into pre-reserved containers.
struct PreparedRegistration {
    id: JobId,
    map_id: JobId,
    live_id: JobId,
    physical_id: JobId,
    entry: Entry,
    event: PreparedJobEvent,
}

struct PreparedJobEvent {
    sequence: u64,
    targets: [Option<(Arc<dyn JobObserver>, JobEvent)>; 2],
    observation: JobObservation,
}

impl Table {
    /// Evictions, allocations and caller-sized copies happen before final Stop
    /// admission. An abandoned preparation may expire old polling history, but
    /// never publishes an event for a job that did not start.
    fn prepare_observation_slot(&mut self) {
        if self.observations.len() >= OBSERVATION_RECORDS
            && let Some(old) = self.observations.pop_front()
        {
            self.observations_dropped_through = old.sequence;
        }
        self.observations.reserve(1);
    }

    fn retain_observation(&mut self, observation: JobObservation) {
        self.prepare_observation_slot();
        self.observations.push_back(observation);
    }

    /// Queue the event of `id`'s current record.
    fn emit(&mut self, id: &JobId) {
        let Some(entry) = self.jobs.get(id) else {
            return;
        };
        self.sequence += 1;
        let observation = JobObservation {
            sequence: self.sequence,
            inspection: JobInspection::capture(&entry.record),
        };
        self.retain_observation(observation);
        // A job's events go to the journal it started in, never to two.
        let retired = self.retired.iter().position(|(_, ids)| ids.contains(id));
        let journal = match retired {
            Some(index) => Some(self.retired[index].0.clone()),
            None => self.journal.clone(),
        };
        if self.observer.is_none() && journal.is_none() {
            return;
        }
        let event = JobEvent {
            sequence: self.sequence,
            job: self
                .jobs
                .get(id)
                .expect("the emitting job remains registered")
                .record
                .clone(),
        };
        if let Some(index) = retired
            && event.job.state.is_terminal()
        {
            // The outbox keeps the journal (and its file lock) until this
            // last event is written.
            let ids = &mut self.retired[index].1;
            ids.remove(id);
            if ids.is_empty() {
                self.retired.swap_remove(index);
            }
        }
        if let Some(observer) = &self.observer {
            self.outbox.push_back((observer.clone(), event.clone()));
        }
        if let Some(journal) = journal {
            self.outbox
                .push_back((journal as Arc<dyn JobObserver>, event));
        }
    }

    /// Change a live job's record and emit it; `false` (and nothing
    /// changes) when the job is unknown or already terminal, or when the
    /// change of state is no transition of the state machine
    /// ([`JobState::can_become`]).
    fn update(&mut self, id: &JobId, change: impl FnOnce(&mut JobRecord)) -> bool {
        let Some(entry) = self.jobs.get_mut(id) else {
            return false;
        };
        if entry.record.state.is_terminal() {
            return false;
        }
        let before = entry.record.clone();
        change(&mut entry.record);
        if entry.record == before {
            return true;
        }
        if entry.record.state != before.state && !before.state.can_become(entry.record.state) {
            entry.record = before;
            return false;
        }
        if entry.record.state.is_terminal() {
            entry.on_cancel = None;
            let ring = match entry.record.terminal_class() {
                TerminalClass::Keyed => &mut self.keyed_terminal,
                TerminalClass::Unkeyed => &mut self.terminal,
                TerminalClass::TerrainRender => &mut self.terrain_terminal,
            };
            // The sequence `emit` below gives the terminal event.
            ring.push_back((self.sequence + 1, id.clone()));
            let evicted = if ring.len() > TERMINAL_RECORDS {
                ring.pop_front()
            } else {
                None
            };
            self.live.retain(|live| live != id);
            if let Some((sequence, old)) = evicted {
                if self.physical_live.contains_key(&old) {
                    self.physically_retained_terminal.push_back((sequence, old));
                } else {
                    self.jobs.remove(&old);
                }
            }
        }
        self.emit(id);
        true
    }

    /// [`update`](Self::update), but a queued job whose change would end
    /// it in a state only a running job reaches (`completed`,
    /// `unknown_effect`) passes through `running` first, with its own
    /// event: a mirrored terrain render that went from queued to ready
    /// between two reconciles, or a handle finished without `start`.
    fn advance(&mut self, id: &JobId, change: impl FnOnce(&mut JobRecord)) -> bool {
        let Some(entry) = self.jobs.get(id) else {
            return false;
        };
        let from = entry.record.state;
        let mut next = entry.record.clone();
        change(&mut next);
        if from != next.state
            && !from.can_become(next.state)
            && from.can_become(JobState::Running)
            && JobState::Running.can_become(next.state)
        {
            self.update(id, |r| r.state = JobState::Running);
        }
        self.update(id, move |r| *r = next)
    }

    /// Terminal records of every ring, in the order they ended.
    fn terminal_records(&self) -> Vec<JobRecord> {
        let mut ended: Vec<&(u64, JobId)> = self
            .terminal
            .iter()
            .chain(self.keyed_terminal.iter())
            .chain(self.terrain_terminal.iter())
            .chain(self.physically_retained_terminal.iter())
            .collect();
        ended.sort_by_key(|(sequence, _)| *sequence);
        ended
            .into_iter()
            .filter_map(|(_, id)| self.jobs.get(id).map(|e| e.record.clone()))
            .collect()
    }

    fn live_records(&self) -> Vec<JobRecord> {
        self.live
            .iter()
            .filter_map(|id| self.jobs.get(id).map(|e| e.record.clone()))
            .collect()
    }

    #[cfg(test)]
    fn insert(&mut self, record: JobRecord, entry: (Option<CancelHook>, bool)) -> JobId {
        let id = record.id.clone();
        self.jobs.insert(
            id.clone(),
            Entry {
                cancel_target: self.journal.as_ref().and_then(|journal| {
                    journal
                        .cancel_target(&id, self.hook_registration.as_ref().map(|owner| owner.id))
                }),
                record,
                on_cancel: entry.0,
                held: entry.1,
                terrain: None,
                layer: None,
                registration_id: self.hook_registration.as_ref().map(|owner| owner.id),
            },
        );
        self.live.push(id.clone());
        self.emit(&id);
        id
    }

    fn prepare_registration(
        &mut self,
        record: JobRecord,
        on_cancel: Option<CancelHook>,
        held: bool,
    ) -> PreparedRegistration {
        let id = record.id.clone();
        // A newly-created UUID is not in a retired journal's identity set.
        // Hold Table throughout preparation and publication: sequence and
        // observer/journal targets cannot change between these two phases.
        let event = self.prepare_job_event(record.clone());
        self.jobs.reserve(1);
        self.live.reserve(1);
        self.physical_live.reserve(1);
        let cancel_target = self.journal.as_ref().and_then(|journal| {
            journal.cancel_target(&id, self.hook_registration.as_ref().map(|owner| owner.id))
        });
        PreparedRegistration {
            map_id: id.clone(),
            live_id: id.clone(),
            physical_id: id.clone(),
            id,
            entry: Entry {
                cancel_target,
                record,
                on_cancel,
                held,
                terrain: None,
                layer: None,
                registration_id: self.hook_registration.as_ref().map(|owner| owner.id),
            },
            event,
        }
    }

    /// Registration and queued-to-running are nonterminal. Their original
    /// journal remains retained, so preparation never drops a retired owner.
    fn prepare_job_event(&mut self, record: JobRecord) -> PreparedJobEvent {
        debug_assert!(!record.state.is_terminal());
        let sequence = self.sequence + 1;
        let observation = JobObservation {
            sequence,
            inspection: JobInspection::capture(&record),
        };
        self.prepare_observation_slot();
        let journal = self
            .retired
            .iter()
            .find(|(_, ids)| ids.contains(&record.id))
            .map(|(journal, _)| journal.clone())
            .or_else(|| self.journal.clone());
        let event = JobEvent {
            sequence,
            job: record,
        };
        let observer = self
            .observer
            .as_ref()
            .map(|observer| (observer.clone(), event.clone()));
        let journal = journal.map(|journal| (journal as Arc<dyn JobObserver>, event));
        self.outbox.reserve(2);
        PreparedJobEvent {
            sequence,
            targets: [observer, journal],
            observation,
        }
    }

    fn publish_job_event(&mut self, event: PreparedJobEvent) {
        self.sequence = event.sequence;
        self.observations.push_back(event.observation);
        for target in event.targets.into_iter().flatten() {
            self.outbox.push_back(target);
        }
    }

    fn publish_registration(&mut self, prepared: PreparedRegistration) -> JobId {
        // The id was checked while this same table lock was held. No displaced
        // record, string copy, callback, journal I/O or allocation runs here.
        debug_assert!(!self.jobs.contains_key(&prepared.map_id));
        let registration_id = prepared.entry.registration_id;
        self.jobs.insert(prepared.map_id, prepared.entry);
        self.live.push(prepared.live_id);
        self.physical_live
            .insert(prepared.physical_id, registration_id);
        self.publish_job_event(prepared.event);
        prepared.id
    }
}

pub(crate) struct Shared {
    /// Stable for this registry, including when an engine replaces its session.
    registry_id: String,
    table: Mutex<Table>,
    /// Wakes `start` when a held job is released or cancelled.
    changed: Condvar,
    pending_registration: std::sync::atomic::AtomicUsize,
    /// Journals/physical leases own the one listener; the registry mirror is
    /// weak so it cannot keep a dead document or endpoint alive by itself.
    cancel_endpoint: Mutex<std::sync::Weak<crate::job_cancel::Endpoint>>,
}

/// The one local state transition used by ordinary and exact-owner transport
/// cancellation. Caller validates ownership while holding Table; effects/hooks
/// run only after that lock is released.
fn request_cancel(table: &mut Table, id: &JobId) -> (bool, Option<CancelHook>) {
    let entry = &table.jobs[id];
    let hook = entry.on_cancel.clone();
    match entry.record.state {
        JobState::Queued => {
            table.update(id, |record| {
                record.cancel_requested = true;
                record.state = JobState::Cancelled;
            });
        }
        JobState::Running => {
            table.update(id, |record| {
                record.cancel_requested = true;
                record.state = JobState::Cancelling;
            });
        }
        JobState::Cancelling => return (true, None),
        _ => return (false, None),
    }
    (true, hook)
}

fn cancellation_receipt(
    record: &JobRecord,
    target: Option<crate::job_cancel::JobCancelTarget>,
    acknowledged: bool,
    physical: bool,
) -> crate::job_cancel::JobCancellationReceipt {
    crate::job_cancel::JobCancellationReceipt {
        job_id: record.id.clone(),
        target,
        acknowledged,
        state: record.state,
        physical_completion: if physical {
            crate::job_cancel::JobPhysicalCompletion::Pending
        } else {
            crate::job_cancel::JobPhysicalCompletion::Settled
        },
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn cancel_endpoint(
        self: &Arc<Self>,
    ) -> std::io::Result<Arc<crate::job_cancel::Endpoint>> {
        let mut endpoint = self
            .cancel_endpoint
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(current) = endpoint.upgrade() {
            return Ok(current);
        }
        let current = crate::job_cancel::Endpoint::start(Arc::downgrade(self))?;
        *endpoint = Arc::downgrade(&current);
        Ok(current)
    }

    pub(crate) fn inspect_cancel_target(
        &self,
        address: &crate::job_cancel::JobCancelAddress,
        id: &str,
    ) -> Result<crate::job_cancel::JobCancelTarget, crate::job_cancel::Refusal> {
        let table = self.lock();
        let target = table
            .jobs
            .get(&JobId::from_raw(id))
            .and_then(|entry| entry.cancel_target.as_ref())
            .ok_or(crate::job_cancel::Refusal::StaleTarget)?;
        if address.protocol != crate::job_cancel::PROTOCOL
            || address.registry_id != self.registry_id
            || address.document_id != target.document_id
            || address.incarnation_id != target.incarnation_id
            || address.owner_nonce != target.owner_nonce
        {
            return Err(crate::job_cancel::Refusal::StaleTarget);
        }
        Ok(target.clone())
    }

    pub(crate) fn cancel_exact(
        &self,
        target: &crate::job_cancel::JobCancelTarget,
    ) -> Result<crate::job_cancel::ExactCancellation, crate::job_cancel::Refusal> {
        let (receipt, hook, sequence) = {
            let mut table = self.lock();
            let entry = table
                .jobs
                .get(&target.job_id)
                .ok_or(crate::job_cancel::Refusal::StaleTarget)?;
            if target.registry_id != self.registry_id
                || entry.cancel_target.as_ref() != Some(target)
            {
                return Err(crate::job_cancel::Refusal::StaleTarget);
            }
            if entry.terrain.is_some() {
                return Err(crate::job_cancel::Refusal::Unsupported);
            }
            // Target validation and logical cancellation share this critical
            // section. No lookup can retarget a new registration between them.
            let (acknowledged, hook) = request_cancel(&mut table, &target.job_id);
            let record = &table.jobs[&target.job_id].record;
            let receipt = cancellation_receipt(
                record,
                Some(target.clone()),
                acknowledged,
                table.physical_live.contains_key(&target.job_id),
            );
            (receipt, hook, table.sequence)
        };
        self.changed.notify_all();
        // A faulty observer cannot skip the actual cancellation hook. Contained
        // delivery still drains later journal events; ordinary delivery retains
        // its existing unwind behavior outside this external request boundary.
        let observer_panicked =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.deliver_in(true)))
                .unwrap_or(true);
        let hook_panicked = hook.is_some_and(|hook| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hook())).is_err()
        });
        Ok(crate::job_cancel::ExactCancellation {
            receipt,
            sequence,
            callback_panicked: observer_panicked || hook_panicked,
        })
    }

    /// Deliver queued events in sequence order, unless another thread is
    /// delivering: that one delivers these too. No lock is held while an
    /// observer runs.
    fn deliver(&self) {
        self.deliver_in(false);
    }

    /// Returns whether any observer unwound when this exact-owner boundary
    /// contains callbacks. In-memory delivery does not prove journal durability.
    fn deliver_in(&self, contain_panics: bool) -> bool {
        /// Lets another call deliver if an observer panics.
        struct Unwinding<'a>(&'a Shared);
        impl Drop for Unwinding<'_> {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    self.0.lock().delivering = false;
                }
            }
        }
        {
            let mut table = self.lock();
            if table.delivering || table.outbox.is_empty() {
                return false;
            }
            table.delivering = true;
        }
        let _unwinding = Unwinding(self);
        let mut panicked = false;
        loop {
            let next = {
                let mut table = self.lock();
                match table.outbox.pop_front() {
                    Some(next) => next,
                    None => {
                        table.delivering = false;
                        return panicked;
                    }
                }
            };
            if contain_panics {
                panicked |= std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    next.0.job_event(&next.1)
                }))
                .is_err();
            } else {
                next.0.job_event(&next.1);
            }
        }
    }
}

/// The session's jobs. Shared (`Arc`), with its own mutex: never the
/// engine lock.
pub struct JobRegistry {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for JobRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobRegistry")
            .field("registry_id", &self.shared.registry_id)
            .finish_non_exhaustive()
    }
}

impl Default for JobRegistry {
    fn default() -> Self {
        JobRegistry {
            shared: Arc::new(Shared {
                registry_id: uuid::Uuid::new_v4().to_string(),
                table: Mutex::new(Table::default()),
                changed: Condvar::new(),
                pending_registration: Default::default(),
                cancel_endpoint: Default::default(),
            }),
        }
    }
}

impl JobRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn registry_id(&self) -> &str {
        &self.shared.registry_id
    }

    pub(crate) fn inspection_page(
        &self,
        document_id: String,
        job_id: Option<&str>,
        after_job_id: Option<&str>,
        limit: usize,
    ) -> Result<JobInspectionPage, SessionError> {
        if !(1..=32).contains(&limit) {
            return Err(SessionError::Other(
                "job inspection limit must be 1..32".into(),
            ));
        }
        let capacity = limit + 1;
        let (mut selected, own, journal) = {
            let table = self.shared.lock();
            let own: HashSet<_> = table.jobs.keys().cloned().collect();
            let mut selected = std::collections::BTreeMap::new();
            // Borrow native records, then capture only the bounded candidates.
            // Never clone full result/output payloads merely to sort or page.
            for entry in table.jobs.values() {
                let record = &entry.record;
                if job_id.is_some_and(|wanted| record.id.as_str() != wanted)
                    || after_job_id.is_some_and(|after| record.id.as_str() <= after)
                    || (selected.len() >= capacity
                        && selected
                            .last_key_value()
                            .is_some_and(|(last, _)| &record.id > last))
                {
                    continue;
                }
                selected.insert(record.id.clone(), JobInspection::capture(record));
                if selected.len() > capacity {
                    selected.pop_last();
                }
            }
            (selected, own, table.journal.clone())
        };
        // Journal refresh takes no registry lock. Its projection borrows cached
        // records before clipping, preserving foreign inspection without cloning
        // full payloads. Own records win; repeated foreign UUIDs use the newest
        // journal, as exact native record lookup does.
        if let Some(journal) = journal {
            selected.extend(journal.inspection_page(&own, job_id, after_job_id, capacity));
        }
        if let Some(id) = job_id
            && selected.is_empty()
        {
            return Err(SessionError::JobNotFound(id.into()));
        }
        // A key cursor survives progress updates and terminal/live reordering.
        // New jobs sort by their UUID; pages are current reads, not one frozen
        // registry snapshot. Native list/CLI registration ordering is unchanged.
        let more = selected.len() > limit;
        let jobs: Vec<_> = selected.into_values().take(limit).collect();
        let next_after_job_id = if more {
            jobs.last()
                .map(|inspection| inspection.record.id.to_string())
        } else {
            None
        };
        Ok(JobInspectionPage {
            document_id,
            registry_id: self.registry_id().into(),
            jobs,
            next_after_job_id,
        })
    }

    pub(crate) fn observation_page(
        &self,
        document_id: String,
        after_sequence: u64,
        limit: usize,
    ) -> JobObservationPage {
        let table = self.shared.lock();
        let mut matching = table
            .observations
            .iter()
            .filter(|e| e.sequence > after_sequence);
        let events: Vec<_> = matching.by_ref().take(limit).cloned().collect();
        let more = matching.next().is_some();
        let next_sequence = if more {
            events.last().map_or(after_sequence, |e| e.sequence)
        } else {
            table.sequence
        };
        JobObservationPage {
            document_id,
            registry_id: self.registry_id().into(),
            events,
            next_sequence,
            latest_sequence: table.sequence,
            gap: after_sequence < table.observations_dropped_through,
        }
    }

    pub(crate) fn bind_cancel_journal(
        &self,
        journal: &JobJournal,
        lifecycle: crate::AgentDocumentControl,
    ) {
        journal.bind_cancel_owner(
            Arc::downgrade(&self.shared),
            self.shared.registry_id.clone(),
            lifecycle,
        );
    }

    pub(crate) fn own_cancellation_receipt(
        &self,
        id: &str,
    ) -> Option<crate::job_cancel::JobCancellationReceipt> {
        let table = self.shared.lock();
        let id = JobId::from_raw(id);
        let entry = table.jobs.get(&id)?;
        Some(cancellation_receipt(
            &entry.record,
            entry.cancel_target.clone(),
            false,
            table.physical_live.contains_key(&id),
        ))
    }

    /// Off-Session-lock trusted native preparation. The resulting object pins
    /// the actual owner/entry; execution never re-resolves a replacement job.
    pub(crate) fn prepare_owner_cancellation(
        &self,
        document_id: carto_core::DocumentId,
        id: &str,
    ) -> Result<crate::job_cancel::PreparedOwnerCancellation, SessionError> {
        let id: JobId = id.parse()?;
        if let Some(receipt) = self.own_cancellation_receipt(id.as_str()) {
            let target = receipt.target.ok_or_else(|| SessionError::JobRefused {
                reason: "this job has no authenticated owner target; use its originating local job control".into(),
            })?;
            if target.document_id != document_id {
                return Err(SessionError::JobRefused {
                    reason: "job owner belongs to another document".into(),
                });
            }
            return Ok(crate::job_cancel::PreparedOwnerCancellation::Local {
                owner: self.shared.clone(),
                target,
            });
        }
        let journal = self
            .journal()
            .ok_or_else(|| SessionError::JobNotFound(id.to_string()))?;
        if journal.document_id() != document_id {
            return Err(SessionError::JobRefused {
                reason: "job journal belongs to another document".into(),
            });
        }
        journal.prepare_cancel_from_local_host(id.as_str())
    }

    /// Register a job: `queued`, or the existing job of the same
    /// idempotency key. `Err(JobRefused)` when the admission hook refuses.
    pub(crate) fn same_registry(&self, other: &JobRegistry) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }

    pub fn register(&self, spec: JobSpec) -> Result<JobTicket, SessionError> {
        self.register_in(spec, None)
    }

    pub(crate) fn register_for_agent(
        self: &Arc<Self>,
        spec: JobSpec,
        control: &crate::AgentRunControl,
    ) -> Result<JobTicket, SessionError> {
        control.commit().check()?;
        self.register_in(spec, Some((self, control)))
    }

    fn register_in(
        &self,
        spec: JobSpec,
        owner: Option<(&Arc<Self>, &crate::AgentRunControl)>,
    ) -> Result<JobTicket, SessionError> {
        // Includes provisional admission and first observer delivery, even on
        // unwind: retirement cannot mistake an entered grant for absence.
        struct RegistrationLease<'a>(&'a std::sync::atomic::AtomicUsize);
        impl Drop for RegistrationLease<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            }
        }
        self.shared
            .pending_registration
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let _registration = RegistrationLease(&self.shared.pending_registration);
        if let Some(key) = &spec.request.idempotency_key
            && let Some(record) = self.journaled_key(key)
        {
            spec.verify_replay(&record)?;
            return Ok(JobTicket::Existing(record));
        }
        let ticket = {
            let mut table = self.shared.lock();
            if table.closed
                || table
                    .hook_registration
                    .as_ref()
                    .is_some_and(|owner| owner.is_retired())
            {
                return Err(SessionError::JobRefused {
                    reason: "session closed".into(),
                });
            }
            if let Some(key) = &spec.request.idempotency_key
                && let Some(entry) = table
                    .jobs
                    .values()
                    .find(|e| e.record.idempotency_key.as_deref() == Some(key))
            {
                spec.verify_replay(&entry.record)?;
                return Ok(JobTicket::Existing(entry.record.clone()));
            }
            struct OwnerLease(Option<Arc<JobHookRegistration>>);
            impl Drop for OwnerLease {
                fn drop(&mut self) {
                    if let Some(owner) = &self.0 {
                        owner
                            .pending
                            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                    }
                }
            }
            let callback_owner = table.hook_registration.clone();
            if let Some(owner) = &callback_owner {
                owner
                    .pending
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            }
            // Move the lease out with the new handle; it spans initial delivery.
            let owner_lease = OwnerLease(callback_owner);
            let mut identity = JobAdmissionIdentity {
                registry_id: self.shared.registry_id.clone(),
                job_id: JobId::new(),
            };
            while table.jobs.contains_key(&identity.job_id) {
                identity.job_id = JobId::new();
            }
            let abort = table
                .admission
                .clone()
                .map(|hook| (hook, spec.clone(), identity.clone()));
            let held = match table.admission.clone() {
                None => false,
                Some(admission) => match admission.admit(&spec, &table.live_records(), &identity) {
                    Admission::Admit => false,
                    Admission::Hold if spec.inline => {
                        drop(table);
                        if let Some((hook, spec, identity)) = abort {
                            hook.registration_aborted(&spec, &identity);
                        }
                        return Err(SessionError::JobRefused {
                            reason: "admission held an inline job, which cannot wait while it holds the session".into(),
                        });
                    }
                    Admission::Hold => true,
                    Admission::Refuse { reason } => {
                        return Err(SessionError::JobRefused { reason });
                    }
                },
            };
            if table
                .hook_registration
                .as_ref()
                .is_some_and(|owner| owner.is_retired())
            {
                drop(table);
                if let Some((hook, spec, identity)) = abort {
                    hook.registration_aborted(&spec, &identity);
                }
                return Err(SessionError::JobRefused {
                    reason: "native registration retired".into(),
                });
            }
            let record = JobRecord {
                id: identity.job_id,
                kind: spec.kind,
                operation_id: spec.operation_id.map(str::to_string),
                idempotency_key: spec.request.idempotency_key,
                request_sha256: spec.request_sha256,
                label: spec.label,
                state: JobState::Queued,
                cancel_requested: false,
                progress: None,
                outputs: Vec::new(),
                result: None,
                diagnostic: None,
                recovery_directory: None,
            };
            let id_string = record.id.to_string();
            let mut registration = table.prepare_registration(record, spec.on_cancel, held);
            registration.entry.layer = spec.layer;
            let mut prepared = Some(registration);
            let owned_job = match owner {
                Some((registry, control)) => {
                    match control.prepare_owned_job(registry, &id_string) {
                        Ok(prepared) => Some(prepared),
                        Err(error) => {
                            drop(table);
                            drop(prepared);
                            if let Some((hook, spec, identity)) = abort {
                                hook.registration_aborted(&spec, &identity);
                            }
                            return Err(error);
                        }
                    }
                }
                None => None,
            };
            let registration_owner = table.hook_registration.clone();
            let registration_permit = registration_owner.as_ref().map(|owner| {
                owner
                    .publication
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
            });
            if registration_owner
                .as_ref()
                .is_some_and(|owner| owner.is_retired())
            {
                drop(registration_permit);
                drop(table);
                drop(owned_job);
                drop(prepared);
                if let Some((hook, spec, identity)) = abort {
                    hook.registration_aborted(&spec, &identity);
                }
                return Err(SessionError::JobRefused {
                    reason: "native registration retired".into(),
                });
            }
            let published = match owned_job {
                Some(owned_job) => owned_job.publish(|| {
                    table.publish_registration(
                        prepared
                            .take()
                            .expect("prepared registration is published once"),
                    )
                }),
                None => Ok(table.publish_registration(
                    prepared
                        .take()
                        .expect("prepared registration is published once"),
                )),
            };
            drop(registration_permit);
            let id = match published {
                Ok(id) => id,
                Err(error) => {
                    drop(table);
                    drop(prepared);
                    if let Some((hook, spec, identity)) = abort {
                        hook.registration_aborted(&spec, &identity);
                    }
                    return Err(error);
                }
            };
            (
                JobTicket::New(JobHandle {
                    physical: PhysicalJobLease {
                        shared: self.shared.clone(),
                        id: id.clone(),
                        _journal: table.journal.clone(),
                    },
                    shared: self.shared.clone(),
                    id,
                    finished: false,
                    external_issued: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    agent_control: owner.map(|(_, control)| control.commit()),
                    hook_owner: registration_owner,
                    original_journal: table.journal.clone(),
                    original_observer: table.observer.clone(),
                    publication_progress: Mutex::new(None),
                    agent_read_cancellation: None,
                }),
                owner_lease,
            )
        };
        self.shared.deliver();
        Ok(ticket.0)
    }

    /// Live jobs in registration order, then the terminal ones in the
    /// order they ended: the last [`TERMINAL_RECORDS`] of each retention
    /// class (keyed jobs, unkeyed jobs, unkeyed terrain renders).
    ///
    /// With a journal, then the records of other processes' jobs of the
    /// same document (see [`JobJournal::read_others`]), read outside the
    /// registry lock; an id this registry holds is listed once, as its own.
    pub fn list(&self) -> Vec<JobRecord> {
        self.list_in(JobListScope::All)
    }

    /// Read only this registry under its lock. Live records are in registration
    /// order, followed by retained terminal records in terminal order. A snapshot
    /// can prove absence only for its own `registry_id`, never a replaced registry.
    /// `unknown_effect` retains the existing close semantics: it does not prove
    /// that an export which outlives its session stopped working.
    pub fn admission_snapshot(&self) -> JobAdmissionSnapshot {
        let table = self.shared.lock();
        let jobs = table
            .live_records()
            .into_iter()
            .chain(table.terminal_records())
            .map(|job| {
                let held = table
                    .jobs
                    .get(&job.id)
                    .is_some_and(|entry| entry.held && entry.record.state == JobState::Queued);
                JobAdmissionEntry { job, held }
            })
            .collect();
        JobAdmissionSnapshot {
            registry_id: self.shared.registry_id.clone(),
            sequence: table.sequence,
            closed: table.closed,
            jobs,
        }
    }

    /// [`list`](Self::list) narrowed to `scope`: [`JobListScope::Own`]
    /// reads no journal; [`JobListScope::ForeignLive`] adds only other
    /// processes' live jobs (#563).
    pub(crate) fn list_in(&self, scope: JobListScope) -> Vec<JobRecord> {
        let (mut out, journal) = {
            let table = self.shared.lock();
            let mut out = table.live_records();
            out.extend(table.terminal_records());
            (out, table.journal.clone())
        };
        if scope == JobListScope::Own {
            return out;
        }
        if let Some(journal) = journal {
            let own: HashSet<JobId> = out.iter().map(|r| r.id.clone()).collect();
            out.extend(journal.read_others().into_iter().filter(|r| {
                !own.contains(&r.id) && (scope == JobListScope::All || !r.state.is_terminal())
            }));
        }
        out
    }

    /// Whether `id` is a live mirrored terrain render, which only
    /// `Session::cancel_job` can cancel (it needs the render controller).
    /// The FFI cancels every other job through the registry alone, off the
    /// engine lock.
    pub fn is_live_terrain_render(&self, id: &str) -> bool {
        self.shared
            .lock()
            .jobs
            .get(&JobId(id.to_string()))
            .is_some_and(|e| e.terrain.is_some() && !e.record.state.is_terminal())
    }

    /// The layer job `id` works on ([`JobSpec::for_layer`], or a mirrored
    /// terrain render's layer); `None` for any other job or one this
    /// registry no longer holds. Never takes the session lock.
    pub fn job_layer(&self, id: &str) -> Option<LayerId> {
        self.shared
            .lock()
            .jobs
            .get(&JobId(id.to_string()))
            .and_then(|e| e.layer)
    }

    /// Register an export job of `operation_id` writing `path` (see
    /// [`JobSpec::export_to`]).
    pub fn register_export(
        &self,
        operation_id: &'static str,
        path: &Path,
        request: JobRequest,
    ) -> Result<JobTicket, SessionError> {
        self.register(JobSpec::export_to(operation_id, path, request))
    }

    /// This registry's record of `id`, else another process's journaled one.
    pub fn record(&self, id: &str) -> Option<JobRecord> {
        let journal = {
            let table = self.shared.lock();
            if let Some(entry) = table.jobs.get(&JobId(id.to_string())) {
                return Some(entry.record.clone());
            }
            table.journal.clone()
        };
        journal.and_then(|journal| journal.record(id))
    }

    /// Ask a job to stop. A queued job is `cancelled` at once; a running
    /// one becomes `cancelling` and its `on_cancel` runs; either way `true`
    /// (also for a job already cancelling). `false` for a terminal job;
    /// `Err(JobNotFound)` for an unknown id. A terrain render is cancelled
    /// through `Session::cancel_job`, which routes it to the controller.
    ///
    /// A job of another process (in the journal) is not cancelled from
    /// here (#538): `false` once it is terminal, else an error naming the
    /// process that runs it.
    pub fn cancel(&self, id: &str) -> Result<bool, SessionError> {
        let id = JobId(id.to_string());
        let hook = {
            let mut table = self.shared.lock();
            let Some(entry) = table.jobs.get(&id) else {
                let journal = table.journal.clone();
                drop(table);
                return match journal {
                    Some(journal) => journal.cancel(id.as_str()),
                    None => Err(SessionError::JobNotFound(id.to_string())),
                };
            };
            if entry.terrain.is_some() && !entry.record.state.is_terminal() {
                return Err(SessionError::Other(
                    "a terrain render job is cancelled through the session".into(),
                ));
            }
            let (acknowledged, hook) = request_cancel(&mut table, &id);
            if !acknowledged {
                return Ok(false);
            }
            hook
        };
        self.shared.changed.notify_all();
        self.shared.deliver();
        if let Some(hook) = hook {
            hook();
        }
        Ok(true)
    }

    /// Let a held job start; `false` when it is not held (or unknown, or
    /// cancelled while held).
    pub fn release(&self, id: &str) -> bool {
        let released = {
            let mut table = self.shared.lock();
            match table.jobs.get_mut(&JobId(id.to_string())) {
                Some(entry) if entry.held && entry.record.state == JobState::Queued => {
                    entry.held = false;
                    true
                }
                _ => false,
            }
        };
        if released {
            self.shared.changed.notify_all();
        }
        released
    }

    /// Native hooks retain their private registration owner on replacement.
    pub(crate) fn host_hooks(&self) -> NativeJobHooks {
        let table = self.shared.lock();
        NativeJobHooks {
            registration: table.hook_registration.clone(),
            observer: table.observer.clone(),
            admission: table.admission.clone(),
        }
    }

    /// Install a prepared pair together; callback owners drop after Table.
    /// A retired inherited owner remains an admission tombstone.
    pub fn set_host_hooks(&self, hooks: NativeJobHooks) {
        let displaced = {
            let mut table = self.shared.lock();
            let retired = hooks
                .registration
                .as_ref()
                .is_some_and(|owner| owner.is_retired());
            let observer = if table.closed || retired {
                None
            } else {
                hooks.observer.clone()
            };
            let admission = if retired {
                None
            } else {
                hooks.admission.clone()
            };
            (
                std::mem::replace(&mut table.hook_registration, hooks.registration.clone()),
                std::mem::replace(&mut table.observer, observer),
                std::mem::replace(&mut table.admission, admission),
            )
        };
        drop(displaced);
    }

    /// Compare owner identity before clearing; never clear a newer attachment.
    /// Call off MainActor: admission may be entered while holding Table.
    pub fn clear_host_hooks(&self, owner: &JobHookRegistration) {
        let displaced = {
            let mut table = self.shared.lock();
            if !table
                .hook_registration
                .as_ref()
                .is_some_and(|current| current.id == owner.id)
            {
                return;
            }
            // Retain the retired tombstone; late registration still refuses.
            (table.observer.take(), table.admission.take())
        };
        drop(displaced);
    }

    /// Late replacement must not keep callbacks from a retired inherited pair.
    pub fn clear_retired_host_hooks(&self) {
        let displaced = {
            let mut table = self.shared.lock();
            if !table
                .hook_registration
                .as_ref()
                .is_some_and(|owner| owner.is_retired())
            {
                return;
            }
            (table.observer.take(), table.admission.take())
        };
        drop(displaced);
    }

    pub fn retirement_snapshot(&self) -> JobRetirementSnapshot {
        self.retirement_snapshot_in(None)
    }
    pub fn retirement_snapshot_for(&self, owner: &JobHookRegistration) -> JobRetirementSnapshot {
        self.retirement_snapshot_in(Some(owner))
    }
    pub fn admission_snapshot_for(&self, owner: &JobHookRegistration) -> JobAdmissionSnapshot {
        let table = self.shared.lock();
        let jobs = table
            .live_records()
            .into_iter()
            .chain(table.terminal_records())
            .filter(|job| {
                table
                    .jobs
                    .get(&job.id)
                    .is_some_and(|entry| entry.registration_id == Some(owner.id))
            })
            .map(|job| {
                let held = table
                    .jobs
                    .get(&job.id)
                    .is_some_and(|entry| entry.held && entry.record.state == JobState::Queued);
                JobAdmissionEntry { job, held }
            })
            .collect();
        JobAdmissionSnapshot {
            registry_id: self.shared.registry_id.clone(),
            sequence: table.sequence,
            jobs,
            closed: table.closed,
        }
    }
    pub fn owns_job(&self, owner: &JobHookRegistration, id: &str) -> bool {
        self.shared
            .lock()
            .jobs
            .get(&JobId(id.into()))
            .is_some_and(|entry| entry.registration_id == Some(owner.id))
    }
    fn retirement_snapshot_in(&self, owner: Option<&JobHookRegistration>) -> JobRetirementSnapshot {
        let table = self.shared.lock();
        let jobs = table
            .live_records()
            .into_iter()
            .chain(table.terminal_records())
            .filter(|job| {
                owner.is_none_or(|owner| {
                    table
                        .jobs
                        .get(&job.id)
                        .is_some_and(|entry| entry.registration_id == Some(owner.id))
                })
            })
            .map(|job| {
                let held = table
                    .jobs
                    .get(&job.id)
                    .is_some_and(|entry| entry.held && entry.record.state == JobState::Queued);
                JobAdmissionEntry { job, held }
            })
            .collect();
        let mut physical_live_job_ids: Vec<_> = table
            .physical_live
            .iter()
            .filter(|(_, registration)| owner.is_none_or(|owner| **registration == Some(owner.id)))
            .map(|(id, _)| id.to_string())
            .collect();
        physical_live_job_ids.sort();
        JobRetirementSnapshot {
            registry_id: self.shared.registry_id.clone(),
            jobs,
            sequence: table.sequence,
            physical_live_job_ids,
            settled: owner.map_or_else(
                || {
                    self.shared
                        .pending_registration
                        .load(std::sync::atomic::Ordering::Acquire)
                },
                |owner| owner.pending.load(std::sync::atomic::Ordering::Acquire),
            ) == 0,
        }
    }

    pub(crate) fn require_quiescent_except(
        &self,
        owned_checkpoint: Option<&str>,
    ) -> Result<(), SessionError> {
        let table = self.shared.lock();
        if table
            .live
            .iter()
            .any(|id| Some(id.as_str()) != owned_checkpoint)
            || table
                .physical_live
                .keys()
                .any(|id| Some(id.as_str()) != owned_checkpoint)
            || self
                .shared
                .pending_registration
                .load(std::sync::atomic::Ordering::Acquire)
                != 0
        {
            return Err(SessionError::JobRefused {
                reason: "document replacement needs other jobs to finish before initial output"
                    .into(),
            });
        }
        Ok(())
    }

    /// Replacement may retire this registry only when no work remains live.
    /// Checking and closing admission share the registration mutex: an export
    /// prepared earlier cannot register after the check and escape accounting.
    pub(crate) fn retire_if_quiescent(&self) -> Result<(), SessionError> {
        let mut table = self.shared.lock();
        if !table.live.is_empty()
            || !table.physical_live.is_empty()
            || self
                .shared
                .pending_registration
                .load(std::sync::atomic::Ordering::Acquire)
                != 0
        {
            return Err(SessionError::JobRefused {
                reason:
                    "document replacement needs all queued, running and cancelling jobs to finish"
                        .into(),
            });
        }
        table.closed = true;
        Ok(())
    }

    /// Only a failed replacement's optional initial package write uses this;
    /// the unchanged old session is still its owner and has not been dropped.
    pub(crate) fn resume_after_failed_replacement(&self) {
        self.shared.lock().closed = false;
    }

    /// Legacy native setters supersede a scoped registration.
    pub fn set_observer(&self, observer: Option<Arc<dyn JobObserver>>) {
        let displaced = {
            let mut table = self.shared.lock();
            let owner = table.hook_registration.take();
            let observer = if table.closed { None } else { observer };
            (owner, std::mem::replace(&mut table.observer, observer))
        };
        if let Some(owner) = &displaced.0 {
            owner.retire();
        }
        drop(displaced);
    }
    pub fn set_admission(&self, admission: Option<Arc<dyn JobAdmission>>) {
        let displaced = {
            let mut table = self.shared.lock();
            (
                table.hook_registration.take(),
                std::mem::replace(&mut table.admission, admission),
            )
        };
        if let Some(owner) = &displaced.0 {
            owner.retire();
        }
        drop(displaced);
    }

    /// The session is closing or being replaced: every job it still knows
    /// is given a terminal record. Queued jobs are `cancelled` (they never
    /// started); running and cancelling ones `unknown_effect`, since the
    /// registry will not hear how they end. Mirrored terrain renders, which
    /// write nothing, are `cancelled`. The work itself is not stopped: an
    /// export already published from a session outlives it, as before.
    pub(crate) fn close(&self) {
        let displaced = {
            let mut table = self.shared.lock();
            for id in table.live.clone() {
                let Some(entry) = table.jobs.get_mut(&id) else {
                    continue;
                };
                entry.held = false;
                let terrain = entry.terrain.is_some();
                table.update(&id, |r| {
                    if r.state == JobState::Queued || terrain {
                        r.state = JobState::Cancelled;
                    } else {
                        r.state = JobState::UnknownEffect;
                    }
                    r.diagnostic = Some("the session closed before the job finished".into());
                });
            }
            table.terrain.clear();
            // The terminal events above are queued with the observer they
            // go to; after them this registry, unreachable from the engine
            // once its session is replaced, emits nothing more.
            table.closed = true;
            let observer = table.observer.take();
            // The outbox keeps the journal (and its file lock) until the
            // close events above are written; retired journals too, the
            // events above having gone to the one each job started in.
            (
                observer,
                table.journal.take(),
                std::mem::take(&mut table.retired),
                table.admission.take(),
            )
        };
        drop(displaced);
        self.shared.changed.notify_all();
        self.shared.deliver();
    }

    /// Mirror the terrain render controller's statuses as jobs, emitting an
    /// event only for what changed. One job per (layer, request id): a
    /// status first seen in a terminal stage is no job (the registry never
    /// saw it run), and a request that runs again after a terminal record
    /// (a retry) is a new job. When a live job's request disappears, a
    /// `cancelled` status of the same layer under a request id no job has
    /// (the controller renames only a request it cancels) ends it as
    /// cancelled; otherwise it was superseded (or the renderer stopped, when
    /// there is no status) and is `cancelled` too, never `completed` from a
    /// newer request's result. A live job whose request goes idle under the
    /// same id was retired and is `cancelled`. O(statuses) under the
    /// registry lock.
    pub(crate) fn reconcile_terrain_jobs(
        &self,
        statuses: &[TerrainRenderStatus],
        layer_name: impl Fn(LayerId) -> String,
    ) {
        {
            let mut table = self.shared.lock();
            if table.closed || (statuses.is_empty() && table.terrain.is_empty()) {
                return;
            }
            let mut seen = HashSet::with_capacity(statuses.len());
            let mut missing_live = Vec::new();
            for status in statuses {
                seen.insert((status.layer, status.request_id.clone()));
            }
            for (key, id) in &table.terrain {
                if !seen.contains(key)
                    && table
                        .jobs
                        .get(id)
                        .is_some_and(|e| !e.record.state.is_terminal())
                {
                    missing_live.push((key.clone(), id.clone()));
                }
            }
            // Requests the controller renamed or replaced.
            for ((layer, _), id) in &missing_live {
                let renamed = statuses.iter().find(|s| {
                    s.layer == *layer
                        && s.stage == TerrainRenderStage::Cancelled
                        && !table.terrain.contains_key(&(s.layer, s.request_id.clone()))
                });
                match renamed {
                    Some(status) => {
                        table.advance(id, |r| mirror(r, status));
                        table
                            .terrain
                            .insert((status.layer, status.request_id.clone()), id.clone());
                    }
                    None => {
                        let diagnostic = if statuses.iter().any(|s| s.layer == *layer) {
                            "superseded by a newer terrain render request"
                        } else {
                            "the terrain renderer stopped before the render finished"
                        };
                        table.update(id, |r| {
                            r.state = JobState::Cancelled;
                            r.diagnostic = Some(diagnostic.into());
                        });
                    }
                }
            }
            for status in statuses {
                let key = (status.layer, status.request_id.clone());
                let current = table.terrain.get(&key).cloned();
                let live = current.as_ref().filter(|id| {
                    table
                        .jobs
                        .get(*id)
                        .is_some_and(|e| !e.record.state.is_terminal())
                });
                if status.stage == TerrainRenderStage::Idle {
                    // An idle request is no job; a live job's request going
                    // idle under the same id was retired by the controller
                    // (a model, visibility or CRS change mid-render), which
                    // never resumes it.
                    if let Some(id) = live.cloned() {
                        table.update(&id, |r| {
                            r.state = JobState::Cancelled;
                            r.progress = Some(JobProgress {
                                stage: stage_name(status.stage).into(),
                                done: r.progress.as_ref().map_or(0, |p| p.done),
                                total: None,
                            });
                            r.diagnostic = Some("the terrain render was retired".into());
                        });
                    }
                    continue;
                }
                match live {
                    Some(id) => {
                        let id = id.clone();
                        table.advance(&id, |r| mirror(r, status));
                    }
                    None if is_terminal_stage(status.stage) => {}
                    None => {
                        let spec = JobSpec::terrain_render(JobRequest::default())
                            .labelled(format!("Terrain render {}", layer_name(status.layer)));
                        let mut record = JobRecord {
                            id: JobId::new(),
                            kind: JobKind::TerrainRender,
                            operation_id: None,
                            idempotency_key: None,
                            request_sha256: None,
                            label: spec.label,
                            state: JobState::Queued,
                            cancel_requested: false,
                            progress: None,
                            outputs: Vec::new(),
                            result: None,
                            diagnostic: None,
                            recovery_directory: None,
                        };
                        mirror(&mut record, status);
                        let id = record.id.clone();
                        let registration_id =
                            table.hook_registration.as_ref().map(|owner| owner.id);
                        table.jobs.insert(
                            id.clone(),
                            Entry {
                                cancel_target: None,
                                record,
                                on_cancel: None,
                                held: false,
                                terrain: Some(key.clone()),
                                layer: Some(key.0),
                                registration_id,
                            },
                        );
                        table.live.push(id.clone());
                        table.emit(&id);
                        table.terrain.insert(key, id);
                    }
                }
            }
            let jobs = &table.jobs;
            let keep: HashMap<_, _> = table
                .terrain
                .iter()
                .filter(|(key, id)| seen.contains(*key) && jobs.contains_key(*id))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            table.terrain = keep;
        }
        self.shared.deliver();
    }

    /// The (layer, request id) of a live terrain render job; `Ok(None)` for
    /// any other job or a finished one.
    pub(crate) fn terrain_target(
        &self,
        id: &str,
    ) -> Result<Option<(LayerId, String)>, SessionError> {
        let table = self.shared.lock();
        let entry = table
            .jobs
            .get(&JobId(id.to_string()))
            .ok_or_else(|| SessionError::JobNotFound(id.to_string()))?;
        Ok(entry
            .terrain
            .clone()
            .filter(|_| !entry.record.state.is_terminal()))
    }

    /// The controller acknowledged a terrain cancel. A queued job is
    /// `cancelled` at once (queued→cancelling is no transition of the job
    /// state machine); a running one is `cancelling` until a reconcile sees
    /// the cancelled status.
    pub(crate) fn mark_cancelling(&self, id: &str) {
        {
            let mut table = self.shared.lock();
            table.update(&JobId(id.to_string()), |r| {
                r.cancel_requested = true;
                match r.state {
                    JobState::Queued => r.state = JobState::Cancelled,
                    JobState::Running => r.state = JobState::Cancelling,
                    _ => {}
                }
            });
        }
        self.shared.deliver();
    }

    /// `schemas/jobs.schema.json`: a job list (`carto job list --json`),
    /// with `$defs` `JobRecord` and `JobEvent`.
    pub(crate) fn schema_file_contents() -> String {
        let mut generator = schemars::generate::SchemaSettings::draft2020_12().into_generator();
        let record = generator.subschema_for::<JobRecord>();
        generator.subschema_for::<JobEvent>();
        generator.subschema_for::<JobInspectionPage>();
        generator.subschema_for::<JobObservationPage>();
        generator.subschema_for::<JournalHeader>();
        generator.subschema_for::<crate::job_cancel::JobCancellationReceipt>();
        generator.subschema_for::<crate::job_cancel::JobCancelTarget>();
        let mut defs = serde_json::Map::new();
        for (name, schema) in generator.take_definitions(true) {
            defs.insert(name, schema);
        }
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": "Jobs",
            "description": "The records of a session's job registry (#497): what `carto job list --json` and `Session::job_list` return. `JobEvent` is one event of `carto --events export` and of the job observer. `JournalHeader` is line 1 of a job journal file (#538), whose later lines are `JobEvent`s.",
            "type": "array",
            "items": record,
            "$defs": defs,
        });
        let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
        s.push('\n');
        s
    }

    /// Append every later event to `journal` too, for other processes
    /// (#538); `None` stops it. A closed registry keeps none.
    ///
    /// Replacing the journal (Save As, adopt, another project or same-UUID
    /// JSON replacement: a new document identity/incarnation) while exports or imports are live retires the old one
    /// for exactly those jobs (#563): their later events, the terminal one
    /// included, are still written to the file they started in, which stays
    /// locked until the last of them is written, so other processes keep
    /// seeing them live under the original document id and then read their
    /// real outcome. Jobs registered afterwards go to `journal` only. The
    /// same journal passed back is a no-op.
    pub fn set_journal(&self, journal: Option<Arc<JobJournal>>) {
        let mut table = self.shared.lock();
        if table.closed {
            return;
        }
        if let Some(old) = table.journal.clone()
            && !journal.as_ref().is_some_and(|new| Arc::ptr_eq(&old, new))
        {
            let ids: HashSet<JobId> = table
                .live
                .iter()
                .filter(|id| {
                    table.jobs.get(*id).is_some_and(|e| e.terrain.is_none())
                        && !table.retired.iter().any(|(_, ids)| ids.contains(*id))
                })
                .cloned()
                .collect();
            if !ids.is_empty() {
                table.retired.push((old, ids));
            }
        }
        table.journal = journal;
    }

    pub(crate) fn journal(&self) -> Option<Arc<JobJournal>> {
        self.shared.lock().journal.clone()
    }

    /// The job of idempotency key `key`: consult `journaled_key` first,
    /// then this registry, as `register` does. `journaled_key` skips the
    /// journal when this registry already owns the key.
    pub(crate) fn existing_key(&self, key: &str) -> Option<JobRecord> {
        if let Some(record) = self.journaled_key(key) {
            return Some(record);
        }
        let table = self.shared.lock();
        table
            .jobs
            .values()
            .find(|e| e.record.idempotency_key.as_deref() == Some(key))
            .map(|e| e.record.clone())
    }

    /// Another process's job with idempotency key `key`, when this registry
    /// has none (its own job wins, in `register`); read outside the lock.
    fn journaled_key(&self, key: &str) -> Option<JobRecord> {
        let journal = {
            let table = self.shared.lock();
            if table.closed
                || table
                    .jobs
                    .values()
                    .any(|e| e.record.idempotency_key.as_deref() == Some(key))
            {
                return None;
            }
            table.journal.clone()
        }?;
        journal.find_key(key)
    }
}

fn is_terminal_stage(stage: TerrainRenderStage) -> bool {
    matches!(
        stage,
        TerrainRenderStage::Ready | TerrainRenderStage::Failed | TerrainRenderStage::Cancelled
    )
}

fn stage_name(stage: TerrainRenderStage) -> &'static str {
    match stage {
        TerrainRenderStage::Idle => "idle",
        TerrainRenderStage::Queued => "queued",
        TerrainRenderStage::WaitingForCapacity => "waiting_for_capacity",
        TerrainRenderStage::Preparing => "preparing",
        TerrainRenderStage::Executing => "executing",
        TerrainRenderStage::Ready => "ready",
        TerrainRenderStage::Failed => "failed",
        TerrainRenderStage::Cancelled => "cancelled",
    }
}

/// A terrain job's record from the controller's status.
fn mirror(record: &mut JobRecord, status: &TerrainRenderStatus) {
    let cancelling = record.state == JobState::Cancelling;
    let state = match status.stage {
        TerrainRenderStage::Idle
        | TerrainRenderStage::Queued
        | TerrainRenderStage::WaitingForCapacity => JobState::Queued,
        TerrainRenderStage::Preparing | TerrainRenderStage::Executing => JobState::Running,
        TerrainRenderStage::Ready => JobState::Completed,
        TerrainRenderStage::Failed => JobState::Failed,
        TerrainRenderStage::Cancelled => JobState::Cancelled,
    };
    // An acknowledged cancel stays `cancelling` until the controller ends it.
    record.state = if cancelling && !state.is_terminal() {
        JobState::Cancelling
    } else if record.state == JobState::Running && state == JobState::Queued {
        // Waiting for capacity again mid-render is still running.
        JobState::Running
    } else {
        state
    };
    record.progress = Some(JobProgress {
        stage: stage_name(status.stage).into(),
        done: status
            .statistics
            .as_ref()
            .map_or(0, |stats| stats.executed_windows),
        total: None,
    });
    record.diagnostic = status.diagnostic.clone();
}

/// How often a held job's runner checks its own cancel
/// ([`JobHandle::start_unless_cancelled`]).
pub const HELD_CANCEL_POLL: std::time::Duration = std::time::Duration::from_millis(5);

/// Owns the registry's physical-work marker. Dropped last by [`JobHandle`],
/// after its callback and journal owners.
struct PhysicalJobLease {
    shared: Arc<Shared>,
    id: JobId,
    /// Retains the original endpoint even after Close/logical terminal state.
    /// Fields drop only after Drop removes this exact physical lease.
    _journal: Option<Arc<JobJournal>>,
}
impl Drop for PhysicalJobLease {
    fn drop(&mut self) {
        let mut table = self.shared.lock();
        table.physical_live.remove(&self.id);
        let retained = table
            .physically_retained_terminal
            .iter()
            .any(|(_, id)| id == &self.id);
        let displaced = if retained {
            table
                .physically_retained_terminal
                .retain(|(_, id)| id != &self.id);
            table.jobs.remove(&self.id)
        } else {
            None
        };
        drop(table);
        drop(displaced);
    }
}

/// A job, as its runner holds it: reports progress and the outcome. One
/// per job; dropped before [`finish`](Self::finish) it records `cancelled`
/// when cancel was requested, else `failed`.
pub struct JobHandle {
    shared: Arc<Shared>,
    id: JobId,
    finished: bool,
    external_issued: Arc<std::sync::atomic::AtomicBool>,
    agent_control: Option<carto_core::command::CommitControl>,
    hook_owner: Option<Arc<JobHookRegistration>>,
    original_journal: Option<Arc<JobJournal>>,
    original_observer: Option<Arc<dyn JobObserver>>,
    publication_progress: Mutex<Option<JobProgress>>,
    /// Atomic read cancellation stays attached through native work and its
    /// final observer/journal callbacks, independently of registry delivery.
    agent_read_cancellation: Option<crate::agent_control::AgentReadCancellationLease>,
    // Drop last, after callback/journal owners; also runs during unwinding.
    #[allow(dead_code)]
    physical: PhysicalJobLease,
}

impl std::fmt::Debug for JobHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("JobHandle").field(&self.id).finish()
    }
}

impl JobHandle {
    pub fn id(&self) -> &JobId {
        &self.id
    }
    pub(crate) fn belongs_to(&self, registry: &JobRegistry) -> bool {
        Arc::ptr_eq(&self.shared, &registry.shared)
    }
    pub(crate) fn owned_by_agent(&self, control: &crate::AgentRunControl) -> bool {
        self.agent_control
            .as_ref()
            .is_some_and(|owner| owner.same_control(&control.commit()))
    }

    /// Queued → running. Blocks while the admission hook holds the job;
    /// `Err(Cancelled)` when it was cancelled (or its session closed)
    /// before it started. A second call on a running job is `Ok`.
    pub fn start(&self) -> Result<(), SessionError> {
        self.start_held(None)
    }

    /// [`start`](Self::start) for a runner whose own cancel (an export
    /// listener, a map-export or terrain control) is not the registry's:
    /// while the admission hook holds the job, `cancelled` is polled every
    /// [`HELD_CANCEL_POLL`], without the registry lock, and `true` cancels
    /// the job through the registry, exactly as `JobRegistry::cancel` of a
    /// queued job (#325), so a held job's Cancel button is never queued
    /// behind the release. `cancelled` must not call the engine.
    pub fn start_unless_cancelled(&self, cancelled: &dyn Fn() -> bool) -> Result<(), SessionError> {
        self.start_held(Some(cancelled))
    }

    fn start_held(&self, cancelled: Option<&dyn Fn() -> bool>) -> Result<(), SessionError> {
        loop {
            if self
                .hook_owner
                .as_ref()
                .is_some_and(|owner| owner.is_retired())
                || self
                    .agent_control
                    .as_ref()
                    .is_some_and(|control| control.is_stopped())
            {
                let _ = JobRegistry {
                    shared: self.shared.clone(),
                }
                .cancel(&self.id.0);
                return Err(SessionError::Cancelled);
            }
            let mut table = self.shared.lock();
            let Some(entry) = table.jobs.get(&self.id) else {
                return Err(SessionError::Cancelled);
            };
            match entry.record.state {
                JobState::Queued if entry.held => match cancelled {
                    None => {
                        if self.agent_control.is_some() || self.hook_owner.is_some() {
                            drop(
                                self.shared
                                    .changed
                                    .wait_timeout(table, HELD_CANCEL_POLL)
                                    .unwrap_or_else(PoisonError::into_inner),
                            );
                        } else {
                            drop(
                                self.shared
                                    .changed
                                    .wait(table)
                                    .unwrap_or_else(PoisonError::into_inner),
                            );
                        }
                    }
                    Some(cancelled) => {
                        drop(table);
                        if cancelled() {
                            // A release racing this cancel leaves it queued
                            // and not held: `cancel` still ends it. The next
                            // turn sees the terminal state.
                            let _ = JobRegistry {
                                shared: self.shared.clone(),
                            }
                            .cancel(&self.id.0);
                            continue;
                        }
                        let table = self.shared.lock();
                        let still_held = table
                            .jobs
                            .get(&self.id)
                            .is_some_and(|e| e.held && e.record.state == JobState::Queued);
                        if still_held {
                            drop(
                                self.shared
                                    .changed
                                    .wait_timeout(table, HELD_CANCEL_POLL)
                                    .unwrap_or_else(PoisonError::into_inner),
                            );
                        }
                    }
                },
                JobState::Queued => {
                    // Caller-sized strings and both event targets are copied
                    // while Table is held, before acquiring the Stop permit.
                    let mut running = entry.record.clone();
                    running.state = JobState::Running;
                    let event = table.prepare_job_event(running);
                    let registration_permit = self.hook_owner.as_ref().map(|owner| {
                        owner
                            .publication
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                    });
                    if self
                        .hook_owner
                        .as_ref()
                        .is_some_and(|owner| owner.is_retired())
                    {
                        drop(registration_permit);
                        drop(table);
                        drop(event);
                        let _ = JobRegistry {
                            shared: self.shared.clone(),
                        }
                        .cancel(&self.id.0);
                        return Err(SessionError::Cancelled);
                    }
                    let mut permit = match self
                        .agent_control
                        .as_ref()
                        .map(carto_core::command::CommitControl::admit)
                        .transpose()
                    {
                        Ok(permit) => permit,
                        Err(_) => {
                            drop(registration_permit);
                            drop(table);
                            let _ = JobRegistry {
                                shared: self.shared.clone(),
                            }
                            .cancel(&self.id.0);
                            return Err(SessionError::Cancelled);
                        }
                    };
                    if let Some(entry) = table.jobs.get_mut(&self.id) {
                        entry.record.state = JobState::Running;
                    }
                    table.publish_job_event(event);
                    if let Some(permit) = &mut permit {
                        permit.published();
                    }
                    drop(permit);
                    drop(registration_permit);
                    break;
                }
                JobState::Running | JobState::Cancelling => return Ok(()),
                _ => return Err(SessionError::Cancelled),
            }
        }
        self.shared.deliver();
        Ok(())
    }

    pub fn cancel_requested(&self) -> bool {
        if self
            .agent_control
            .as_ref()
            .is_some_and(|control| control.is_stopped())
        {
            return true;
        }
        self.shared
            .lock()
            .jobs
            .get(&self.id)
            .is_none_or(|e| e.record.cancel_requested)
    }

    /// Report `done` of `total` units of `stage`. Returns `false` once
    /// cancel was requested (the runner should stop). Ignored on a terminal
    /// job.
    pub fn progress(&self, stage: &str, done: u64, total: Option<u64>) -> bool {
        if self
            .agent_control
            .as_ref()
            .is_some_and(|control| control.is_stopped())
        {
            return false;
        }
        let go_on = {
            let mut table = self.shared.lock();
            table.update(&self.id, |r| {
                r.progress = Some(JobProgress {
                    stage: stage.to_string(),
                    done,
                    total,
                });
            });
            !table
                .jobs
                .get(&self.id)
                .is_none_or(|e| e.record.cancel_requested)
        };
        self.shared.deliver();
        go_on
    }

    pub(crate) fn external_issued_flag(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.external_issued.clone()
    }
    pub(crate) fn record_native_prepared(
        &self,
        outputs: Vec<JobOutput>,
        binding: serde_json::Value,
    ) {
        self.shared.lock().advance(&self.id, |record| {
            record.outputs = outputs;
            record.result = Some(serde_json::json!({"native_binding":binding}));
            record.progress = Some(JobProgress {
                stage: "native-save-prepared".into(),
                done: 0,
                total: None,
            });
        });
        self.shared.deliver();
    }

    pub(crate) fn record_native_callback(
        &self,
        binding: serde_json::Value,
        result: Option<serde_json::Value>,
    ) {
        self.end(|record| {
            record.result =
                Some(serde_json::json!({"native_binding":binding,"native_callback":result}));
        });
    }

    /// Bounded in-memory issuance mark. The owner sets this under its commit
    /// permit, then records the evidence outside that permit before any I/O.
    pub(crate) fn mark_external_issued(&self) {
        self.external_issued
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// Journal/observer work is deliberately outside cancellation admission.
    pub(crate) fn record_external_issued(
        &self,
        outputs: Vec<JobOutput>,
        recovery_directory: Option<PathBuf>,
    ) {
        let mut table = self.shared.lock();
        let previous = table
            .jobs
            .get(&self.id)
            .and_then(|entry| entry.record.progress.clone());
        *self
            .publication_progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = previous;
        table.advance(&self.id, |record| {
            record.progress = Some(JobProgress {
                stage: "external-effect-issued".into(),
                done: 0,
                total: None,
            });
            record.outputs = outputs;
            record.recovery_directory = recovery_directory;
        });
        drop(table);
        self.shared.deliver();
    }

    /// End the job with `result`, which is returned. `Ok` → completed with
    /// `outputs` and `value`; a cancellation error (`Err(Cancelled)` or a
    /// cancelled terrain read) → cancelled, with no diagnostic; any other
    /// error → failed, its text the diagnostic, even after a cancel request
    /// (a disk-full or world-file failure is not a clean cancel). A
    /// cancellation error that still reports a published output is
    /// recorded failed too: `cancelled` always means nothing was published.
    pub fn finish<T>(
        mut self,
        result: Result<T, SessionError>,
        outputs: Vec<JobOutput>,
        value: Option<serde_json::Value>,
    ) -> Result<T, SessionError> {
        self.finished = true;
        let (state, diagnostic) = match &result {
            Ok(_) => (JobState::Completed, None),
            Err(error) if is_cancellation(error) => {
                if outputs.iter().any(|o| o.published) {
                    (
                        JobState::Failed,
                        Some(format!("{error} after an output was published")),
                    )
                } else {
                    (JobState::Cancelled, None)
                }
            }
            Err(error) => (JobState::Failed, Some(error.to_string())),
        };
        let recovery_directory = match &result {
            Err(SessionError::PrivatePreparation {
                recovery_directory, ..
            }) => Some(recovery_directory.clone()),
            _ => None,
        };
        let prior_progress = self
            .publication_progress
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.end(|r| {
            r.state = state;
            if state == JobState::Completed && prior_progress.is_some() {
                r.progress = prior_progress;
            }
            r.diagnostic = diagnostic;
            r.outputs = outputs;
            r.result = value;
            r.recovery_directory = recovery_directory;
        });
        result
    }

    /// End the job as `unknown_effect`: its effect cannot be proven absent.
    pub fn finish_unknown(
        mut self,
        diagnostic: String,
        outputs: Vec<JobOutput>,
        recovery_directory: Option<PathBuf>,
    ) {
        self.finished = true;
        self.end(|r| {
            r.state = JobState::UnknownEffect;
            r.diagnostic = Some(diagnostic);
            r.outputs = outputs;
            r.recovery_directory = recovery_directory;
        });
    }

    fn end(&self, change: impl FnOnce(&mut JobRecord)) {
        let mut table = self.shared.lock();
        let reconcile_issued = table.closed
            && self
                .external_issued
                .load(std::sync::atomic::Ordering::Acquire)
            && table.physical_live.contains_key(&self.id)
            && table
                .jobs
                .get(&self.id)
                .is_some_and(|entry| entry.record.state == JobState::UnknownEffect);
        if reconcile_issued {
            if let Some(entry) = table.jobs.get_mut(&self.id) {
                change(&mut entry.record);
            }
            table.sequence += 1;
            if let Some(entry) = table.jobs.get(&self.id) {
                let event = JobEvent {
                    sequence: table.sequence,
                    job: entry.record.clone(),
                };
                table.retain_observation(JobObservation {
                    sequence: event.sequence,
                    inspection: JobInspection::capture(&event.job),
                });
                if let Some(observer) = &self.original_observer {
                    table.outbox.push_back((observer.clone(), event.clone()));
                }
                if let Some(journal) = &self.original_journal {
                    table
                        .outbox
                        .push_back((journal.clone() as Arc<dyn JobObserver>, event));
                }
            }
        } else {
            table.advance(&self.id, change);
        }
        drop(table);
        self.shared.deliver();
    }
}

impl Drop for JobHandle {
    fn drop(&mut self) {
        if !self.finished {
            self.end(|r| {
            if self.external_issued.load(std::sync::atomic::Ordering::Acquire) {
                r.state = JobState::UnknownEffect;
                r.diagnostic = Some("issued external effect ended without a verified completion; inspect outputs/recovery before retrying with a new key".into());
            } else if r.cancel_requested {
                r.state = JobState::Cancelled;
            } else {
                r.state = JobState::Failed;
                r.diagnostic = Some("job handle dropped before completion".into());
            }
            });
        }
    }
}

/// The errors the lower layers return when a cancel stopped the work.
fn is_cancellation(error: &SessionError) -> bool {
    matches!(
        error,
        SessionError::Cancelled
            | SessionError::Command(carto_core::command::CommandError::Cancelled)
            | SessionError::Terrain(carto_terrain::TerrainReadError::Cancelled)
    )
}

/// The outputs of a finished export: each file at its destination.
pub(crate) fn published(files: &[PathBuf]) -> Vec<JobOutput> {
    files
        .iter()
        .map(|path| JobOutput {
            path: path.clone(),
            published: true,
        })
        .collect()
}

impl Session {
    /// Register a job in this session's registry; see [`JobRegistry::register`].
    pub fn register_job(&self, spec: JobSpec) -> Result<JobTicket, SessionError> {
        match self.active_agent_run() {
            Some(control) => self.jobs.register_for_agent(spec, &control),
            None => self.jobs.register(spec),
        }
    }

    /// Own the actual worker token before registration can enter admission or
    /// observer callbacks. Stop only sets that atomic token; a blocked client
    /// callback cannot delay native cancellation. A new handle retains the
    /// lease until its real worker and completion callbacks have returned.
    pub(crate) fn register_job_with_read_cancellation(
        &self,
        spec: JobSpec,
        token: &Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<JobTicket, SessionError> {
        let agent = self.active_agent_run();
        let lease = agent
            .as_ref()
            .map(|agent| agent.track_read_cancellation(token))
            .transpose()?;
        let mut ticket = self.register_job(spec)?;
        if let JobTicket::New(handle) = &mut ticket {
            handle.agent_read_cancellation = lease;
        }
        Ok(ticket)
    }

    /// The job `request`'s idempotency key already names, this registry's
    /// or a journaled one, as [`register_job`](Self::register_job) would
    /// return it; `None` without a key. An import row asks before reading a
    /// source, so that a retry neither reads it again nor fails where the
    /// first call succeeded (#505).
    pub(crate) fn existing_job(&self, request: &JobRequest) -> Option<JobRecord> {
        let key = request.idempotency_key.as_deref()?;
        self.jobs.existing_key(key)
    }

    /// Cancel a job: acknowledged at once (`true`), its teardown reported
    /// by a later event. A terrain render job is cancelled through the
    /// render controller (`cancel_terrain_render`) and returns its answer.
    pub fn cancel_job(&mut self, id: &str) -> Result<bool, SessionError> {
        self.reconcile_terrain_jobs();
        // An id this registry does not hold may be another process's
        // journaled job: `JobRegistry::cancel` answers for it.
        if let Ok(Some((layer, request))) = self.jobs.terrain_target(id) {
            let acknowledged = self.cancel_terrain_render(&layer.to_string(), &request)?;
            if acknowledged {
                self.jobs.mark_cancelling(id);
                // The controller has already moved the request to
                // `cancelled` under a renamed id: end the job now rather
                // than at the next reconcile.
                self.reconcile_terrain_jobs();
            }
            return Ok(acknowledged);
        }
        self.jobs.cancel(id)
    }

    /// The agent terrain control cannot select another run's jobs or a
    /// journaled/retargeted registration. General native cancellation is unchanged.
    pub(crate) fn cancel_terrain_operation(&mut self, id: &str) -> Result<bool, SessionError> {
        if let Some(control) = self.active_agent_run() {
            // Tool cancellation is scoped to this run's actual registrations.
            // Native/general cancellation and post-Stop cleanup keep their
            // existing broader contracts.
            let registry = control.owned_job_registry(id)?;
            let document = self.agent_document_control();
            let revision = self.revision();
            let mut prepared = Some(registry.prepare_agent_cancellation(id)?);
            #[cfg(test)]
            if let Some(gate) = self.terrain_job_before_publication.take() {
                gate.hold();
            }
            let publication =
                self.publish_captured_runtime_state(&document, Some((&control, revision)), || {
                    Ok(prepared
                        .take()
                        .expect("cancellation publishes once")
                        .publish())
                });
            drop(prepared);
            return Ok(publication?.finish());
        }
        self.cancel_job(id)
    }

    /// The live jobs, then the recent terminal ones; terrain renders are
    /// reconciled with the controller first.
    pub fn job_list(&self) -> Vec<JobRecord> {
        self.reconcile_terrain_jobs();
        self.jobs.list()
    }

    /// [`job_list`](Self::job_list) narrowed to `scope` (see
    /// [`JobRegistry::list_in`]).
    pub(crate) fn job_list_in(&self, scope: JobListScope) -> Vec<JobRecord> {
        self.reconcile_terrain_jobs();
        self.jobs.list_in(scope)
    }

    pub fn job_record(&self, id: &str) -> Option<JobRecord> {
        self.reconcile_terrain_jobs();
        self.jobs.record(id)
    }

    /// Hear every job event; `None` stops them. See [`JobObserver`] for the
    /// thread it is called on.
    pub fn set_job_observer(&self, observer: Option<Arc<dyn JobObserver>>) {
        self.jobs.set_observer(observer);
    }

    /// #325's admission hook; `None` admits every job.
    pub fn set_job_admission(&self, admission: Option<Arc<dyn JobAdmission>>) {
        self.jobs.set_admission(admission);
    }

    /// The registry, for job objects that outlive a call (the FFI's export
    /// jobs register when they run, off the engine lock).
    pub fn jobs(&self) -> Arc<JobRegistry> {
        self.jobs.clone()
    }

    /// Give every job still live a terminal record (see
    /// [`JobRegistry::close`]); called when the session is dropped, which
    /// is also how the FFI's session replacement closes the old one.
    pub(crate) fn close_jobs(&self) {
        self.jobs.close();
    }

    /// Mirror the controller's current statuses. Without a controller (the
    /// terrain renderer closed, or never started) there are none, which
    /// ends every terrain job still live.
    fn reconcile_terrain_jobs(&self) {
        self.terrain_render_status();
    }

    /// Mirror `statuses` as terrain render jobs; see
    /// [`JobRegistry::reconcile_terrain_jobs`].
    pub(crate) fn mirror_terrain_jobs(&self, statuses: &[TerrainRenderStatus]) {
        self.jobs.reconcile_terrain_jobs(statuses, |id| {
            self.project
                .layer(id)
                .map_or_else(|| id.to_string(), |l| l.name.clone())
        });
    }
}

#[cfg(test)]
mod tests;

/// Test-only boundary after actual application/preparation and before final
/// publication. Channels put a finite ceiling on both test and worker waits.
#[cfg(test)]
pub(crate) struct TerrainJobPublicationGate {
    pub(crate) entered: std::sync::mpsc::Sender<()>,
    pub(crate) release: Mutex<std::sync::mpsc::Receiver<()>>,
}
#[cfg(test)]
impl TerrainJobPublicationGate {
    pub(crate) fn hold(&self) {
        self.entered.send(()).unwrap();
        self.release
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("release actual terrain publication boundary");
    }
}
