//! Host-owned agent execution identity and revocable commit admission (#44).
//! Neither run controls nor their replacement epoch are model arguments.

use std::sync::{Arc, Mutex, Weak};

use carto_core::command::{CommitControl, RevisionClock, RevisionVersion};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::capabilities::{Capability, Kind};
use crate::jobs::JobRegistry;
#[cfg(test)]
use crate::jobs::JobTicket;
use crate::{InvokeRequest, Outcome, Session, SessionError};

mod reads;
pub(crate) use reads::AgentReadCancellationLease;
mod model;
mod native;
mod native_context;
pub use model::{ModelVerificationJob, ModelVerificationPreparation};
pub use native::NativeSaveEffectPreparation;
mod scope;
use scope::AgentDispatchScope;

#[derive(Debug)]
pub(crate) struct AgentEpoch {
    incarnation: uuid::Uuid,
    controls: Mutex<Vec<Weak<RunState>>>,
    native_commits: Mutex<Vec<Weak<CommitControl>>>,
    publication: Mutex<()>,
    invalidated: AtomicBool,
}

impl Default for AgentEpoch {
    fn default() -> Self {
        Self {
            incarnation: uuid::Uuid::new_v4(),
            controls: Default::default(),
            native_commits: Default::default(),
            publication: Default::default(),
            invalidated: Default::default(),
        }
    }
}

/// Captured native document lifecycle, independent of Engine.session. It carries
/// no model authority and cannot select or invalidate a replacement incarnation.
#[derive(Debug, Clone)]
pub struct AgentDocumentControl {
    epoch: Arc<AgentEpoch>,
    document_id: carto_core::DocumentId,
    history: carto_core::command::NativeHistoryControl,
}
impl AgentDocumentControl {
    pub fn native_history_control(&self) -> carto_core::command::NativeHistoryControl {
        self.history.clone()
    }
    /// Host-only native Close admission; never model arguments or Engine.session.
    pub fn native_commit_control(&self) -> Result<Arc<CommitControl>, SessionError> {
        let mut controls = self
            .epoch
            .native_commits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.is_closed() {
            return Err(SessionError::Other(
                "Native document was closed or replaced".into(),
            ));
        }
        controls.retain(|weak| weak.strong_count() != 0);
        if controls.len() >= 64 {
            return Err(SessionError::Other(
                "Too many active native edit admissions".into(),
            ));
        }
        let control = Arc::new(CommitControl::native_edit());
        controls.push(Arc::downgrade(&control));
        Ok(control)
    }
    pub fn document_id(&self) -> carto_core::DocumentId {
        self.document_id
    }
    pub fn incarnation_id(&self) -> uuid::Uuid {
        self.epoch.incarnation
    }
    pub fn is_closed(&self) -> bool {
        self.epoch.invalidated.load(Ordering::Acquire)
    }
    pub fn invalidate(&self) {
        self.epoch.invalidate();
    }
    pub fn same_document(&self, other: &Self) -> bool {
        self.document_id == other.document_id && Arc::ptr_eq(&self.epoch, &other.epoch)
    }
}
#[derive(Debug, Clone, Copy)]
pub(crate) enum NativeEffectRefusal {
    Replaced,
    NotIssued,
    Scope,
    StateChanged,
    Stale { expected: u64, actual: u64 },
}
impl NativeEffectRefusal {
    pub(crate) fn outcome(self, scope: &str) -> Outcome {
        match self {
            Self::Stale { expected, actual } => Outcome::StaleRevision { expected, actual },
            Self::StateChanged => Outcome::Denied {
                diagnostic: None,
                reason_code: "host.native_effect_state_changed".into(),
                scope: scope.into(),
            },
            other => Outcome::Denied {
                diagnostic: None,
                reason_code: match other {
                    Self::Replaced => "host.document_closed_or_replaced",
                    Self::NotIssued => "host.native_effect_not_issued",
                    Self::Scope => "host.native_effect_scope_mismatch",
                    Self::Stale { .. } | Self::StateChanged => unreachable!(),
                }
                .into(),
                scope: scope.into(),
            },
        }
    }
}

#[derive(Debug)]
struct RunState {
    commit: CommitControl,
    dispatch_scope: AgentDispatchScope,
    jobs: Mutex<Vec<(Weak<JobRegistry>, String)>>,
    read_cancellations: Mutex<reads::ReadCancellationSlots>,
    cancel: std::sync::mpsc::Sender<Vec<(Weak<JobRegistry>, String)>>,
    invalidated: AtomicBool,
    native_effects: Mutex<std::collections::HashMap<[u8; 32], Arc<NativeEffectState>>>,
}

impl RunState {
    fn new(dispatch_scope: AgentDispatchScope) -> Result<Self, SessionError> {
        let (cancel, cancelled) = std::sync::mpsc::channel::<Vec<(Weak<JobRegistry>, String)>>();
        // Prepare the cancellation worker before inference can start. Stop must
        // not silently lose scheduling because native thread creation failed.
        std::thread::Builder::new()
            .name("agent-job-cancel".into())
            .spawn(move || {
                if let Ok(jobs) = cancelled.recv() {
                    for (registry, id) in jobs {
                        if let Some(registry) = registry.upgrade() {
                            // One failing observer must not prevent requests to
                            // the other owned jobs. Registry state stays actual.
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                let _ = registry.cancel(&id);
                            }));
                        }
                    }
                }
            })
            .map_err(|error| {
                SessionError::Other(format!("Cannot create agent cancellation worker: {error}"))
            })?;
        Ok(Self {
            commit: CommitControl::default(),
            dispatch_scope,
            jobs: Mutex::new(Vec::new()),
            read_cancellations: Mutex::new(reads::empty()),
            cancel,
            invalidated: AtomicBool::new(false),
            native_effects: Mutex::new(Default::default()),
        })
    }
    fn stop(&self, invalidated: bool) -> bool {
        if invalidated {
            self.invalidated.store(true, Ordering::Release);
        }
        let first = self.commit.stop();
        reads::stop(&self.read_cancellations);
        if first {
            let jobs = self
                .jobs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let _ = self.cancel.send(jobs);
        }
        first
    }
}

impl Drop for RunState {
    fn drop(&mut self) {
        reads::stop(&self.read_cancellations);
        if self.commit.stop() {
            let jobs = std::mem::take(
                self.jobs
                    .get_mut()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            let _ = self.cancel.send(jobs);
        }
    }
}

#[derive(Debug)]
struct NativeEffectState {
    request: String,
    operation_id: String,
    issued: AtomicBool,
    applied: AtomicBool,
    checkpoint: std::sync::OnceLock<Arc<native::NativeSaveCheckpoint>>,
    owner_cancel: Option<native::NativeOwnerCancellationSnapshot>,
}

/// Native-only proof prepared away from MainActor. Issuance is a one-use logical
/// ownership point; AppKit and actual completion are always outside its gate.
#[derive(Debug, Clone)]
pub struct AgentNativeEffectProof {
    control: AgentRunControl,
    state: Arc<NativeEffectState>,
    clock: RevisionClock,
    version: RevisionVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeEffectAdmission {
    Issued,
    Stopped,
    Replaced,
    StaleRevision { expected: u64, actual: u64 },
    StateChanged { revision: u64 },
    AlreadyIssued,
}

impl AgentNativeEffectProof {
    /// Final native Close binds its receiver token and revision without the
    /// engine lock. Only this captured epoch is revoked; cleanup is separate.
    pub fn close_document(&self, control: &AgentDocumentControl) -> NativeEffectAdmission {
        let publication = self.control.epoch.publication();
        if self.state.operation_id != "host.document.close"
            || !self.state.issued.load(Ordering::Acquire)
            || control.document_id != self.control.document_uuid
            || !Arc::ptr_eq(&control.epoch, &self.control.epoch)
            || self.control.epoch.invalidated.load(Ordering::Acquire)
        {
            return NativeEffectAdmission::Replaced;
        }
        let actual = self.clock.version();
        if actual.revision != self.version.revision {
            return NativeEffectAdmission::StaleRevision {
                expected: self.version.revision,
                actual: actual.revision,
            };
        }
        if actual != self.version {
            return NativeEffectAdmission::StateChanged {
                revision: actual.revision,
            };
        }
        if self
            .state
            .applied
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return NativeEffectAdmission::AlreadyIssued;
        }
        self.control
            .epoch
            .invalidated
            .store(true, Ordering::Release);
        drop(publication);
        self.control.epoch.finish_invalidation();
        NativeEffectAdmission::Issued
    }
    pub(crate) fn operation_id(&self) -> &str {
        &self.state.operation_id
    }
    /// Only tiny run/clock locks, no Engine.session. The clock linearizes this
    /// claim against actual manual publication, before delayed observers.
    pub fn claim(&self) -> NativeEffectAdmission {
        let _epoch = self.control.epoch.publication();
        if self.control.epoch.invalidated.load(Ordering::Acquire) {
            return NativeEffectAdmission::Replaced;
        }
        let mut permit = match self.control.state.commit.admit() {
            Ok(permit) => permit,
            Err(_) => {
                return if self.control.state.invalidated.load(Ordering::Acquire) {
                    NativeEffectAdmission::Replaced
                } else {
                    NativeEffectAdmission::Stopped
                };
            }
        };
        if self.control.state.invalidated.load(Ordering::Acquire) {
            return NativeEffectAdmission::Replaced;
        }
        match self.clock.claim_once(self.version, &self.state.issued) {
            Ok(true) => {
                if let Some(checkpoint) = self.state.checkpoint.get()
                    && !checkpoint.initial_package
                {
                    checkpoint.mark_issued();
                }
                permit.published();
                NativeEffectAdmission::Issued
            }
            Ok(false) => NativeEffectAdmission::AlreadyIssued,
            Err(actual) if actual.revision != self.version.revision => {
                NativeEffectAdmission::StaleRevision {
                    expected: self.version.revision,
                    actual: actual.revision,
                }
            }
            Err(actual) => NativeEffectAdmission::StateChanged {
                revision: actual.revision,
            },
        }
    }
}

/// Private policy ownership. A stable payload hash cannot select or transfer a
/// run owner, and keeping a pending approval does not keep a run alive.
#[derive(Debug, Clone)]
pub(crate) struct AgentApprovalOwner(Weak<RunState>);

impl AgentApprovalOwner {
    pub(crate) fn matches(&self, control: &AgentRunControl) -> bool {
        self.0
            .upgrade()
            .is_some_and(|state| Arc::ptr_eq(&state, &control.state))
    }
}

/// An opaque native run, bound to one actual session incarnation. A reopened
/// document's UUID and revision cannot resurrect this control.
#[derive(Debug, Clone)]
pub struct AgentRunControl {
    document_id: String,
    document_uuid: carto_core::DocumentId,
    epoch: Arc<AgentEpoch>,
    state: Arc<RunState>,
}

impl AgentRunControl {
    /// Does not acquire Session/Engine. Only the tiny publication gate is shared
    /// with commits; job cancellation/journal/observer callbacks happen after it.
    pub fn stop(&self) -> bool {
        // The pre-created worker owns delivery; acknowledgement never waits for
        // a journal or observer callback. It consumes exactly this first batch.
        self.state.stop(false)
    }

    /// Host document close revokes only this captured incarnation, never a
    /// replacement engine session. No Engine.session lock is acquired.
    pub fn invalidate_document(&self) {
        self.epoch.invalidate();
    }

    pub fn is_stopped(&self) -> bool {
        self.state.commit.is_stopped()
    }
    pub fn document_id(&self) -> &str {
        &self.document_id
    }
    /// Cancellation cleanup may outlive replacement/Stop, but selects only a
    /// registry/identity this exact run actually published. No Session lookup or
    /// fallback to a newer document's current registry is permitted.
    pub fn cancel_job(&self, job_id: &str) -> Result<bool, SessionError> {
        let registry = self.owned_job_registry(job_id)?;
        // Actual journal/observer/cancellation callbacks run after metadata unlock.
        registry.cancel(job_id)
    }
    pub(crate) fn owned_job_registry(
        &self,
        job_id: &str,
    ) -> Result<Arc<JobRegistry>, SessionError> {
        let registry = {
            let jobs = self
                .state
                .jobs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            jobs.iter()
                .find(|(_, id)| id == job_id)
                .and_then(|(registry, _)| registry.upgrade())
        };
        registry.ok_or_else(|| SessionError::JobNotFound(job_id.into()))
    }
    pub(crate) fn commit(&self) -> CommitControl {
        self.state.commit.clone()
    }
    /// A settled native read has an actual result. Publish only that bounded
    /// receipt claim, so a later Stop preserves it through synchronous dispatch.
    pub(crate) fn accept_read_completion(&self) -> Result<(), SessionError> {
        let mut permit = self.state.commit.admit()?;
        permit.published();
        Ok(())
    }
    pub(crate) fn approval_owner(&self) -> AgentApprovalOwner {
        AgentApprovalOwner(Arc::downgrade(&self.state))
    }

    pub(crate) fn prepare_owned_job<'a>(
        &'a self,
        registry: &Arc<JobRegistry>,
        id: &str,
    ) -> Result<PreparedOwnedJob<'a>, SessionError> {
        let ownership = (Arc::downgrade(registry), id.to_string());
        let mut jobs = self
            .state
            .jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if jobs.len() >= 256 {
            return Err(SessionError::Other(
                "Agent run reached its owned-job limit".into(),
            ));
        }
        jobs.reserve(1);
        Ok(PreparedOwnedJob {
            control: &self.state.commit,
            jobs,
            ownership,
        })
    }
}

pub(crate) struct PreparedOwnedJob<'a> {
    control: &'a CommitControl,
    jobs: std::sync::MutexGuard<'a, Vec<(Weak<JobRegistry>, String)>>,
    ownership: (Weak<JobRegistry>, String),
}
impl PreparedOwnedJob<'_> {
    pub(crate) fn publish<T>(mut self, publish: impl FnOnce() -> T) -> Result<T, SessionError> {
        let mut permit = self.control.admit()?;
        let result = publish();
        self.jobs.push(self.ownership);
        permit.published();
        Ok(result)
    }
}

impl AgentEpoch {
    pub(crate) fn mark_invalidated(&self) {
        self.invalidated.store(true, Ordering::Release);
    }
    pub(crate) fn is_invalidated(&self) -> bool {
        self.invalidated.load(Ordering::Acquire)
    }

    pub(crate) fn publication(&self) -> std::sync::MutexGuard<'_, ()> {
        self.publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(crate) fn invalidate(&self) {
        {
            let _publication = self.publication();
            self.invalidated.store(true, Ordering::Release);
        }
        self.finish_invalidation();
    }
    pub(crate) fn finish_invalidation(&self) {
        let native = std::mem::take(
            &mut *self
                .native_commits
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for control in native.into_iter().filter_map(|weak| weak.upgrade()) {
            control.stop();
        }
        let controls = std::mem::take(
            &mut *self
                .controls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for state in controls.into_iter().filter_map(|weak| weak.upgrade()) {
            // Replacement may not wait on callbacks while holding Session.
            // Revoke admission now and queue owned cancellation off that lock.
            state.stop(true);
        }
    }
}

impl Session {
    /// Final native prepared-operation dispatch. Validate the captured incarnation
    /// under Session, then use the same core commit boundary to reject entered Close.
    /// I/O, application and compensation never hold a native/cancellation gate.
    pub fn with_native_edit<T>(
        &mut self,
        document: &AgentDocumentControl,
        commit: &CommitControl,
        apply: impl FnOnce(&mut Session) -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        if document.is_closed() || !document.same_document(&self.agent_document_control()) {
            return Err(SessionError::Other(
                "Native document was closed or replaced".into(),
            ));
        }
        commit.check()?;
        let previous = self.history.set_commit_control(Some(commit.clone()));
        let result = apply(self);
        self.history.set_commit_control(previous);
        result
    }
    /// Exact native stack target; a delayed AppKit callback cannot undo a
    /// newer engine step. The wrapper holds Session across check and traversal.
    pub fn undo_native_step(&mut self, step: uuid::Uuid) -> Result<Option<String>, SessionError> {
        if self.history.undo_step_id() != Some(step) {
            return Err(SessionError::Other(
                "The native Undo step is no longer at the top of this document's history".into(),
            ));
        }
        self.undo()
    }
    pub fn redo_native_step(&mut self, step: uuid::Uuid) -> Result<Option<String>, SessionError> {
        if self.history.redo_step_id() != Some(step) {
            return Err(SessionError::Other(
                "The native Redo step is no longer at the top of this document's history".into(),
            ));
        }
        self.redo()
    }
    pub(crate) fn active_agent_run(&self) -> Option<AgentRunControl> {
        self.active_agent_control.clone()
    }

    pub(crate) fn check_agent_control(
        &self,
        control: &AgentRunControl,
        scope: &str,
    ) -> Result<(), Outcome> {
        if self.agent_epoch.invalidated.load(Ordering::Acquire)
            || !Arc::ptr_eq(&self.agent_epoch, &control.epoch)
            || control.document_id != self.document_id().to_string()
        {
            return Err(Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_replaced".into(),
                scope: scope.into(),
            });
        }
        if control.is_stopped() {
            return Err(Outcome::Cancelled { job_id: None });
        }
        Ok(())
    }

    /// External work uses an owned issued-effect record, then performs its I/O
    /// after this short section. The mark closure must only move in-memory state
    /// and return displaced owners for later Drop. After issue, report the actual
    /// completion even if Stop arrives; this is not a History rollback claim.
    pub(crate) fn claim_agent_external_effect<T>(
        &mut self,
        control: &AgentRunControl,
        scope: &str,
        mark_owned_issued: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, Outcome> {
        self.check_agent_control(control, scope)?;
        let previous = self.active_agent_control.replace(control.clone());
        let result = self
            .publish_agent_state(mark_owned_issued)
            .map_err(|_| Outcome::Cancelled { job_id: None });
        self.active_agent_control = previous;
        result
    }

    pub(crate) fn claim_manual_external_effect<T>(
        &self,
        publish: impl FnOnce() -> T,
    ) -> Result<T, SessionError> {
        let _epoch = self.agent_epoch.publication();
        if self.agent_epoch.invalidated.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        Ok(publish())
    }

    /// Exact native decision, bound atomically to the run's session incarnation.
    /// A precheck followed by generic grant_approval could authorize a replacement.
    pub fn grant_agent_approval(
        &mut self,
        control: &AgentRunControl,
        approval_id: &str,
    ) -> Result<crate::policy::PendingApproval, Outcome> {
        self.check_agent_control(control, "policy.approval.grant")?;
        if !self.approvals.owned_by(approval_id, control) {
            return Err(Outcome::Denied {
                diagnostic: None,
                reason_code: "policy.approval_unknown".into(),
                scope: "policy.approval.grant".into(),
            });
        }
        if let Some(pending) = self
            .pending_approvals()
            .iter()
            .find(|pending| pending.approval_id == approval_id)
        {
            self.check_agent_scope_for_control(control, &pending.operation_id)?;
        }
        let previous = self.active_agent_control.replace(control.clone());
        let result = self
            .grant_approval(approval_id)
            .map_err(|error| match error {
                crate::policy::PolicyError::Cancelled => Outcome::Cancelled { job_id: None },
                other => Outcome::Failed {
                    message: other.to_string(),
                },
            });
        self.active_agent_control = previous;
        result
    }

    /// Cleanup remains allowed after Stop, but cannot touch a replacement's
    /// approval or a newer run's identical payload at the same revision.
    pub fn revoke_agent_approval(&mut self, control: &AgentRunControl, approval_id: &str) -> bool {
        if !Arc::ptr_eq(&self.agent_epoch, &control.epoch)
            || control.document_id != self.document_id().to_string()
            || !self.approvals.owned_by(approval_id, control)
        {
            return false;
        }
        self.revoke_approval(approval_id)
    }

    pub fn revoke_agent_approvals(&mut self, control: &AgentRunControl) -> u64 {
        if !Arc::ptr_eq(&self.agent_epoch, &control.epoch)
            || control.document_id != self.document_id().to_string()
        {
            return 0;
        }
        let ids = self.approvals.owned_ids(control);
        ids.into_iter()
            .filter(|id| self.revoke_approval(id))
            .count() as u64
    }
    /// Host-only, called once per explicit new run under the engine lock.
    pub fn begin_agent_run(&self, document_id: &str) -> Result<AgentRunControl, SessionError> {
        self.begin_agent_run_in(document_id, AgentDispatchScope::default())
    }

    fn begin_agent_run_in(
        &self,
        document_id: &str,
        dispatch_scope: AgentDispatchScope,
    ) -> Result<AgentRunControl, SessionError> {
        if document_id != self.document_id().to_string() {
            return Err(SessionError::Other(
                "Agent run target was closed or replaced".into(),
            ));
        }
        // Thread/worker creation must not hold epoch metadata; actual close
        // acknowledgement cannot wait for this OS operation.
        let state = Arc::new(RunState::new(dispatch_scope)?);
        let mut controls = self
            .agent_epoch
            .controls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.agent_epoch.invalidated.load(Ordering::Acquire) {
            return Err(SessionError::Other(
                "Agent document incarnation is closed".into(),
            ));
        }
        controls.retain(|weak| weak.strong_count() != 0);
        if controls.len() >= 64 {
            return Err(SessionError::Other(
                "Too many live agent run controls for this document".into(),
            ));
        }
        controls.push(Arc::downgrade(&state));
        Ok(AgentRunControl {
            document_id: document_id.into(),
            document_uuid: self.document_id(),
            epoch: self.agent_epoch.clone(),
            state,
        })
    }

    pub(crate) fn invalidate_agent_runs(&mut self) {
        let epoch = self.agent_epoch.clone();
        let next_epoch = Arc::new(AgentEpoch::default());
        let publication = epoch.publication();
        let displaced_epoch = std::mem::replace(&mut self.agent_epoch, next_epoch);
        let displaced_proposals = std::mem::take(&mut self.proposals);
        let displaced_labels = std::mem::take(&mut self.label_visual);
        epoch.mark_invalidated();
        self.history
            .native_history_control()
            .set_incarnation(self.agent_epoch.incarnation);
        drop(publication);
        epoch.finish_invalidation();
        // Shadow databases, render grants and terrain owners can be expensive
        // to release. Only their owner move belongs inside publication.
        drop((displaced_epoch, displaced_proposals, displaced_labels));
    }

    /// The actual dispatcher, with scoped History and commandless-state guards.
    /// A caller must serialize this with the session, as the FFI does.
    pub fn invoke_agent_controlled(
        &mut self,
        control: &AgentRunControl,
        request: InvokeRequest,
    ) -> Outcome {
        if let Err(refused) = self.check_agent_control(control, &request.operation_id) {
            return refused;
        }
        let previous = self.active_agent_control.replace(control.clone());
        let previous_history = self.history.set_commit_control(Some(control.commit()));
        let published = control.state.commit.publication_count();
        let revision = self.revision();
        let outcome = self.invoke(request);
        self.history.set_commit_control(previous_history);
        self.active_agent_control = previous;
        // A late read/no-op has no committed evidence. Already recorded edits,
        // state publications and real job identities keep their actual result.
        if control.is_stopped()
            && self.revision() == revision
            && control.state.commit.publication_count() == published
            && matches!(outcome, Outcome::Success { .. } | Outcome::Unchanged { .. })
        {
            Outcome::Cancelled { job_id: None }
        } else {
            outcome
        }
    }

    /// Same controlled dispatcher with immutable off-lock read/output work.
    /// Immediate edits still commit and drain under the caller's live lock.
    pub fn prepare_agent_invocation(
        &mut self,
        control: &AgentRunControl,
        request: InvokeRequest,
    ) -> crate::PreparedInvocation {
        if let Err(outcome) = self.check_agent_control(control, &request.operation_id) {
            return crate::PreparedInvocation::Complete(outcome.into());
        }
        let previous = self.active_agent_control.replace(control.clone());
        let previous_history = self.history.set_commit_control(Some(control.commit()));
        let published = control.state.commit.publication_count();
        let revision = self.revision();
        let mut prepared = self.prepare_invocation(request);
        self.history.set_commit_control(previous_history);
        self.active_agent_control = previous;
        if control.is_stopped()
            && self.revision() == revision
            && control.state.commit.publication_count() == published
            && matches!(&prepared, crate::PreparedInvocation::Complete(value) if value.outcome().is_ok())
        {
            prepared =
                crate::PreparedInvocation::Complete(Outcome::Cancelled { job_id: None }.into());
        }
        prepared
    }

    /// Guard only a bounded in-memory publication. Construct/validate the value
    /// first; return displaced values so expensive drops occur after the permit.
    pub(crate) fn publish_agent_state<T>(
        &mut self,
        publish: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, SessionError> {
        let epoch = self.agent_epoch.clone();
        let _epoch = epoch.publication();
        if epoch.is_invalidated() {
            return Err(SessionError::Cancelled);
        }
        let control = self
            .active_agent_control
            .as_ref()
            .map(AgentRunControl::commit);
        let mut admission = control.as_ref().map(CommitControl::admit).transpose()?;
        let value = publish(self);
        self.history.revision_clock().publish(self.revision());
        if let Some(admission) = &mut admission {
            admission.published();
        }
        Ok(value)
    }

    /// Publish a prepared runtime change for its captured document/run, never
    /// whichever agent happens to be active when an off-lock worker returns.
    /// The caller prepares locks/storage first and retains refused preparation
    /// outside this call. Only bounded metadata moves belong in `publish`.
    pub(crate) fn publish_captured_runtime_state<T>(
        &self,
        document: &AgentDocumentControl,
        agent: Option<(&AgentRunControl, u64)>,
        publish: impl FnOnce() -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        let epoch = self.agent_epoch.clone();
        let _epoch = epoch.publication();
        if document.is_closed()
            || document.document_id != self.document_id()
            || !Arc::ptr_eq(&document.epoch, &epoch)
        {
            return Err(SessionError::Cancelled);
        }
        if let Some((control, expected)) = agent {
            if !Arc::ptr_eq(&control.epoch, &epoch) {
                return Err(SessionError::Cancelled);
            }
            if self.revision() != expected {
                return Err(SessionError::StaleRevision {
                    expected,
                    actual: self.revision(),
                });
            }
        }
        let control = agent.map(|(control, _)| control.commit());
        let mut admission = control.as_ref().map(CommitControl::admit).transpose()?;
        let value = publish()?;
        self.history.revision_clock().publish(self.revision());
        if let Some(admission) = &mut admission {
            admission.published();
        }
        Ok(value)
    }

    /// Final native engine effects must revalidate under the engine lock even
    /// after issuance. A manual edit after claim cannot be discarded by Open or
    /// Revert. Stop after issuance does not invent rollback of an issued callback.
    pub fn validate_native_effect(
        &self,
        proof: &AgentNativeEffectProof,
        scope: &str,
    ) -> Result<(), Outcome> {
        self.check_agent_scope_for_control(&proof.control, &proof.state.operation_id)?;
        self.probe_native_effect(proof, scope)
            .map_err(|refusal| refusal.outcome(scope))
    }
    /// Typed/scalar probe for the bounded epoch publication section. Format
    /// user diagnostics only after releasing that section.
    pub(crate) fn probe_native_effect(
        &self,
        proof: &AgentNativeEffectProof,
        scope: &str,
    ) -> Result<(), NativeEffectRefusal> {
        if self.agent_epoch.invalidated.load(Ordering::Acquire)
            || !Arc::ptr_eq(&self.agent_epoch, &proof.control.epoch)
            || proof.control.document_uuid != self.document_id()
        {
            return Err(NativeEffectRefusal::Replaced);
        }
        if !proof.state.issued.load(Ordering::Acquire) {
            return Err(NativeEffectRefusal::NotIssued);
        }
        if proof.state.operation_id != scope {
            return Err(NativeEffectRefusal::Scope);
        }
        if self.revision() != proof.version.revision {
            return Err(NativeEffectRefusal::Stale {
                expected: proof.version.revision,
                actual: self.revision(),
            });
        }
        let actual = proof.clock.version();
        if actual != proof.version {
            return Err(NativeEffectRefusal::StateChanged);
        }
        Ok(())
    }
    pub fn agent_document_control(&self) -> AgentDocumentControl {
        let history = self.history.native_history_control();
        history.set_incarnation(self.agent_epoch.incarnation);
        AgentDocumentControl {
            epoch: self.agent_epoch.clone(),
            document_id: self.document_id(),
            history,
        }
    }
    /// Background cleanup may touch only the captured closed incarnation.
    pub fn close_agent_document_resources(&mut self, control: &AgentDocumentControl) -> bool {
        if control.document_id != self.document_id()
            || !Arc::ptr_eq(&control.epoch, &self.agent_epoch)
            || !control.epoch.invalidated.load(Ordering::Acquire)
        {
            return false;
        }
        self.proposals = Default::default();
        self.label_visual = Default::default();
        self.close_terrain_authoring();
        // #336: a catalog download does not outlive its window.
        self.cancel_acquisitions();
        self.cancel_offline_preparations();
        true
    }

    pub(crate) fn guard_agent_dispatch(&self, row: &Capability) -> Result<(), Outcome> {
        let Some(control) = &self.active_agent_control else {
            return Ok(());
        };
        if control.is_stopped() {
            return Err(Outcome::Cancelled { job_id: None });
        }
        let audited = match row.kind {
            Kind::Inspect => true,
            Kind::Action => SAFE_ACTIONS.contains(&row.id),
            Kind::Job => SAFE_JOBS.contains(&row.id),
        };
        if !audited {
            // Temporary until staged/owned external (#579) and presentation/job
            // (#44) effects acquire their own publication contract.
            let owner = if row.id.starts_with("terrain.") || row.id.starts_with("host.settings.") {
                "#44"
            } else {
                "#579"
            };
            return Err(Outcome::Unavailable {
                state: "pending-adapter".into(),
                owner: Some(owner.into()),
                milestone: None,
            });
        }
        Ok(())
    }
}

/// Audited command/short-state paths. New action rows must explicitly acquire
/// commit admission or an owned external-effect contract before joining this list.
const SAFE_ACTIONS: &[&str] = &[
    // #501: bounded shadow publication/discard; never grants model Apply.
    "agent.proposal.begin",
    "agent.proposal.cancel",
    "agent.proposal.retry",
    "agent.changeset.begin",
    "agent.changeset.cancel",
    "agent.changeset.commit",
    "agent.changeset.revert",
    "agent.constraint.add",
    "agent.constraint.remove",
    "agent.constraint.set",
    // #915: reversible document commands only. The page, art, grid and
    // furniture adapters commit via execute_art_command, swatches via
    // History::execute and family replacement via History::transaction.
    // Both dispatch paths install this exact run's commit control.
    "page.tree.add",
    "page.setup.set",
    "art.node.set",
    // Linked profiles publish one reviewed group edit, with unchanged source layers.
    "art.route_profile.apply",
    "art.route_profile.remove_binding",
    "art.path.set_nodes",
    "art.path_node.move",
    "art.path_node.add",
    "art.path_node.set_mode",
    "art.subpath.apply",
    "art.subpath.close",
    "art.text.add",
    "art.text.set",
    "art.text.set_frame",
    "art.text.set_family",
    "art.frame.add",
    "art.frame.set",
    "art.terrain_frame.add",
    "art.terrain_frame.set",
    "art.terrain_frame.set_label",
    "art.terrain_frame.set_requirements",
    "page.frame_grid.set",
    "page.scale_bar.add",
    "page.north_arrow.add",
    "page.legend.add",
    // #1103: validates the entry, lock and revision before one SetArt
    // via execute_art_command, under this run’s History commit admission.
    "page.legend_override.apply",
    // #1104: a frame-checked AddArt through execute_art_command, like a legend.
    "page.attribution.add",
    "color.swatch.add",
    "capability.registry.run",
    "asset.file.import",
    "data.database.import",
    "data.file.import",
    "data.local.import",
    // Explicit destination approval, reviewed bytes, and an absent-only publication stage.
    "data.gpx.export",
    "data.join.apply",
    "data.sheet.apply",
    "data.vector.import",
    "document.package.save",
    "export.job.cancel",
    "job.registry.cancel",
    "data.column.add",
    "data.column.remove",
    "data.column.set",
    // A rechecked, single History publication. Reruns name their protected
    // destination in the report (policy::layer_ids_of).
    "data.coverage.apply",
    "data.derived.apply",
    "data.editable.apply",
    "data.raster.apply",
    "data.raster.export",
    "data.raster.import",
    "data.raster_url.import",
    "document.history.redo",
    "document.history.undo",
    // #902: bounded geometry edits use exact source/document/revision checks
    // and publish only once through History's scoped commit admission.
    "feature.override_geometry.set",
    "feature.anchor.set",
    "feature.override_geometry.remove",
    "host.context.set",
    "label.layer_overrides.remove",
    "label.override.remove",
    "label.override.set",
    "label.simple.set",
    "layer.blend.set",
    "layer.lock.set",
    "layer.name.set",
    "layer.opacity.set",
    "layer.scale_range.set",
    "layer.style.set",
    "layer.style.set_patch",
    "layer.tree.group",
    "layer.tree.move",
    "layer.tree.remove",
    "layer.tree.ungroup",
    "layer.visibility.set",
    "projection.crs.set",
    "style.preset.apply",
    "style.raster.set",
    "style.simple.set",
    // #439: reviewed layer target, constraints and SetStyle commit admission.
    "style.thematic.apply",
    "style.thematic.remove_binding",
    // #720: bounded comparison/render publication and exact-run job cancellation.
    "terrain.compare.toggle",
    "terrain.render.cancel",
    "terrain.render.retry",
    "terrain.operation.cancel",
    // #990: a revision-checked, bounded settings command; no external effect.
    "terrain.visibility.set",
    // #1269: revision-checked scene metadata edits through History only.
    "terrain.scene.add",
    "terrain.scene.add_copy",
    "terrain.scene.remove",
    "terrain.scene.set_surface",
    "terrain.scene_view.remove",
    "terrain.scene_feature.set_link",
    "terrain.scene.rename",
    // Saved views are revision-gated commands. The session refuses agent lock changes.
    "terrain.scene_view.save",
    "terrain.scene_view.add_copy",
    "terrain.scene_view.rename",
    "terrain.scene_view.set",
    "terrain.scene_view.revert",
    "terrain.scene_view.set_default",
    "terrain.scene_view.set_lock",
    "terrain.scene.set_appearance",
    "terrain.scene.set_feature",
    "terrain.scene_profile.set",
    "terrain.editor.preview",
    "terrain.baseline.revert",
    "terrain.builtin_preset.apply",
    "terrain.lake_flattening.add",
    "terrain.layer.remove",
    "terrain.node.add",
    "terrain.node.move",
    "terrain.node.remove",
    "terrain.node.set",
    "terrain.node.set_enabled",
    "terrain.node.set_parameter",
    "terrain.node.set_port",
    "terrain.output.set",
    "terrain.pipeline.set",
    "terrain.preset.add_copy",
    "terrain.preset.apply",
    "terrain.preset.import",
    "terrain.preset.remove",
    "terrain.preset.rename",
    "terrain.preset.save",
    "terrain.preset.set",
    "terrain.scale.set",
    "terrain.tint.add",
    "terrain.tone.add",
    "tile.mvt.add",
    "tile.pmtiles.import",
    "tile.xyz.add",
    "view.extent.set",
    "view.extent.set_to_data",
    "view.extent.set_to_features",
    // #273: the view's own SetView command, like view.extent.set_to_features.
    "tile.selection.set_view",
    // #47: deterministic shadow-only label repair; ordinary native Apply only.
    "agent.proposal.begin_labels",
];

/// External job completion needs its own staged/owned publication contract;
/// queue/start admission by itself does not prove the filesystem effect safe.
const SAFE_JOBS: &[&str] = &[
    // #915: exact file approval, local sources only, AgentExportBinding
    // registration and staged issue_export publication in page_export.
    "export.page.run",
    // #506 attaches the exact run/registry owner through immutable preparation,
    // staged files and #579 issue/completion. File approval grants no network
    // authority; the network-capable variants have their own prerequisite.
    "export.raster.run",
    "export.svg.run",
    "export.raster_remote.run",
    "export.svg_remote.run",
    // #720 audits exact-run native-token ownership and physical settlement for
    // the bounded read-only workers, staged verification state and Command /
    // asset / SQL publication. Remote import still needs Network approval.
    "terrain.benchmark.run",
    "terrain.pipeline.run",
    "terrain.mask.verify",
    "terrain.scene.get_surface",
    "terrain.scene.preview",
    "art.terrain_frame.preview_cameras",
    "art.terrain_frame.check_routes",
    "page.terrain_proof.preview",
    "art.terrain_frame.check_labels",
    "terrain.source.verify",
    "terrain.layer.import",
    "terrain.layer_url.import",
    "terrain.contours.run",
    "terrain.surface.run",
    "terrain.classes.run",
    // #336 registers through read cancellation, checks Stop at every stage and
    // byte report, stages off-document and publishes through History's commit
    // control; Download approval is still required.
    "catalog.acquisition.run",
    // #359 is the same job shape (read cancellation, Stop at every stage and
    // byte, private staging, one History publication); Download approval.
    "catalog.offline.run",
    // #360 registers its preview the same way (read cancellation, Stop at
    // every stage), stages off-document, and publishes the apply through
    // History's commit control; Download approval is still required.
    "catalog.refresh.preview",
    "catalog.refresh.apply",
    // #361 runs each role through the acquisition's own capture and
    // preparation (read cancellation, Stop at every stage and byte, private
    // staging) and publishes the group through one History commit; Download
    // approval is still required.
    "catalog.recipe.run",
    // #318 prepares through terrain.layer.import's registered snapshot (read
    // cancellation, private store) and publishes one History step; the
    // offline job registers its read cancellation and checks Stop at every
    // stage and byte. Download approval is still required for the network.
    "terrain.source.set",
    "terrain.source_link.set",
    "terrain.offline.run",
];

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::command::CommandError;
    use serde_json::json;

    struct GatedJobObserver {
        state: crate::jobs::JobState,
        reached: std::sync::mpsc::Sender<String>,
        released: Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl crate::jobs::JobObserver for GatedJobObserver {
        fn job_event(&self, event: &crate::jobs::JobEvent) {
            if event.job.state == self.state {
                self.reached.send(event.job.id.to_string()).unwrap();
                self.released
                    .lock()
                    .unwrap()
                    .recv_timeout(std::time::Duration::from_secs(30))
                    .unwrap();
            }
        }
    }

    struct GatedJobAdmission {
        gate: Arc<std::sync::Barrier>,
        reserved: std::sync::mpsc::Sender<crate::jobs::JobAdmissionIdentity>,
        aborted: std::sync::mpsc::Sender<()>,
        provisional: AtomicBool,
        registry: Weak<JobRegistry>,
    }
    impl crate::jobs::JobAdmission for GatedJobAdmission {
        fn admit(
            &self,
            _spec: &crate::jobs::JobSpec,
            _live: &[crate::jobs::JobRecord],
            identity: &crate::jobs::JobAdmissionIdentity,
        ) -> crate::jobs::Admission {
            self.provisional.store(true, Ordering::Release);
            self.reserved.send(identity.clone()).unwrap();
            self.gate.wait();
            crate::jobs::Admission::Admit
        }
        fn registration_aborted(
            &self,
            _spec: &crate::jobs::JobSpec,
            identity: &crate::jobs::JobAdmissionIdentity,
        ) {
            // An actual registry read proves this callback holds no table lock.
            assert!(
                self.registry
                    .upgrade()
                    .unwrap()
                    .record(identity.job_id.as_str())
                    .is_none()
            );
            self.provisional.store(false, Ordering::Release);
            self.aborted.send(()).unwrap();
        }
    }

    #[test]
    fn stop_during_actual_admission_publishes_no_job_and_releases_provisional_ownership() {
        let mut session = Session::new("Final job admission");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        let registry = session.jobs();
        let gate = Arc::new(std::sync::Barrier::new(2));
        let (reserved, identity) = std::sync::mpsc::channel();
        let (aborted, cleanup) = std::sync::mpsc::channel();
        let admission = Arc::new(GatedJobAdmission {
            gate: gate.clone(),
            reserved,
            aborted,
            provisional: AtomicBool::new(false),
            registry: Arc::downgrade(&registry),
        });
        registry.set_admission(Some(admission.clone()));
        let worker = std::thread::spawn(move || {
            // Direct Rust requests can carry caller-sized metadata. Stop does
            // not wait for any of its copying/cleanup under the commit permit.
            let mut spec = crate::jobs::JobSpec::import(
                "data.raster.import",
                crate::jobs::JobRequest {
                    idempotency_key: Some("retry".repeat(512 * 1024)),
                    ..Default::default()
                },
            );
            spec.label = "large metadata".repeat(256 * 1024);
            let result = session.register_job(spec);
            (session, result)
        });
        let identity = identity
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        assert!(admission.provisional.load(Ordering::Acquire));
        assert!(control.stop());
        gate.wait();
        cleanup
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        let (_session, result) = worker.join().unwrap();
        assert!(matches!(
            result,
            Err(SessionError::Command(CommandError::Cancelled))
        ));
        assert!(registry.record(identity.job_id.as_str()).is_none());
        assert!(!admission.provisional.load(Ordering::Acquire));
        assert!(control.state.jobs.lock().unwrap().is_empty());
        assert_eq!(control.state.commit.publication_count(), 0);
    }

    #[test]
    fn stop_during_registration_cancels_the_real_new_job_after_observer_returns() {
        let mut session = Session::new("Registration race");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        let registry = session.jobs();
        let (reached, registered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        registry.set_observer(Some(Arc::new(GatedJobObserver {
            state: crate::jobs::JobState::Queued,
            reached,
            released: Mutex::new(released),
        })));
        let worker = std::thread::spawn(move || {
            let result = session.register_job(crate::jobs::JobSpec::import(
                "data.raster.import",
                crate::jobs::JobRequest::default(),
            ));
            (session, result)
        });
        let id = registered
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        // Registration has published real ownership, but delivery is still gated.
        // Stop must revoke the start gate independently of async cancellation.
        assert!(control.stop());
        assert!(control.is_stopped());
        release.send(()).unwrap();
        let (_session, result) = worker.join().unwrap();
        let JobTicket::New(handle) = result.unwrap() else {
            panic!("the already-published real job keeps its identity")
        };
        assert!(matches!(handle.start(), Err(SessionError::Cancelled)));
        let actual = registry.record(&id).unwrap();
        assert_eq!(actual.state, crate::jobs::JobState::Cancelled);
        assert!(actual.cancel_requested);
    }

    #[test]
    fn stop_acknowledges_before_running_job_observer_or_teardown_completes() {
        let mut session = Session::new("Cancellation callback race");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        let JobTicket::New(handle) = session
            .register_job(crate::jobs::JobSpec::import(
                "data.raster.import",
                crate::jobs::JobRequest::default(),
            ))
            .unwrap()
        else {
            panic!("new owned job expected")
        };
        handle.start().unwrap();
        let registry = session.jobs();
        let (reached, cancelling) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        registry.set_observer(Some(Arc::new(GatedJobObserver {
            state: crate::jobs::JobState::Cancelling,
            reached,
            released: Mutex::new(released),
        })));
        assert!(control.stop());
        let id = cancelling
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        // A real cancel callback is now in flight. More Stop requests are local
        // acknowledgements; no synthetic terminal event has been reported.
        assert!(!control.stop());
        assert_eq!(
            registry.record(&id).unwrap().state,
            crate::jobs::JobState::Cancelling
        );
        release.send(()).unwrap();
        assert!(matches!(
            handle.finish::<()>(Err(SessionError::Cancelled), Vec::new(), None),
            Err(SessionError::Cancelled)
        ));
        assert_eq!(
            registry.record(&id).unwrap().state,
            crate::jobs::JobState::Cancelled
        );
    }

    #[test]
    fn old_cleanup_cannot_revoke_a_new_runs_identical_pending_or_granted_request() {
        let mut session = Session::new("Run approval ownership");
        let document = session.document_id().to_string();
        let context = json!({"context": {
            "document_id": document, "revision": 0,
            "selected_layer_ids": [], "selected_feature_ids": [], "selected_label_ids": [],
            "view_extent": {"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1}, "canvas_size": [800, 600],
        }});
        let request = InvokeRequest::new("host.context.set", context);
        let old = session.begin_agent_run(&document).unwrap();
        let Outcome::NeedsApproval { approval_id, .. } =
            session.invoke_agent_controlled(&old, request.clone())
        else {
            panic!("old controlled request must stage")
        };
        session.grant_agent_approval(&old, &approval_id).unwrap();
        old.stop();

        let newer = session.begin_agent_run(&document).unwrap();
        let Outcome::NeedsApproval {
            approval_id: newer_id,
            ..
        } = session.invoke_agent_controlled(&newer, request.clone())
        else {
            panic!("new run needs its own actual user decision")
        };
        assert_eq!(
            approval_id, newer_id,
            "identical payload/revision must exercise the hash collision"
        );
        assert!(!session.revoke_agent_approval(&old, &approval_id));
        assert_eq!(session.revoke_agent_approvals(&old), 0);
        assert_eq!(session.pending_approvals().len(), 1);
        session.grant_agent_approval(&newer, &newer_id).unwrap();
        assert!(!session.revoke_agent_approval(&old, &approval_id));
        assert_eq!(session.revoke_agent_approvals(&old), 0);

        let mut replay = request;
        replay.approval_id = Some(newer_id.clone());
        let other = session.begin_agent_run(&document).unwrap();
        assert!(
            matches!(session.invoke_agent_controlled(&other, replay.clone()),
            Outcome::Denied { ref reason_code, .. } if reason_code == "policy.approval_unknown")
        );
        assert!(session.invoke_agent_controlled(&newer, replay).is_ok());
        assert!(session.host_context().is_some());
        assert_eq!(session.revision(), 0);
        assert_eq!(
            session.revoke_agent_approvals(&newer),
            0,
            "successful replay consumes ownership"
        );
    }

    #[test]
    fn old_run_cannot_grant_an_identical_approval_in_a_same_uuid_replacement() {
        let mut session = Session::new("Approval binding");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let request = || {
            InvokeRequest::new(
                "asset.file.import",
                json!({"path":"/tmp/never-owned-agent-symbol.svg"}),
            )
        };
        let Outcome::NeedsApproval { approval_id, .. } = session.invoke(request()) else {
            panic!("expected pending approval")
        };
        let project = session.project_json().unwrap();
        session.load_project_json(&project).unwrap();
        let Outcome::NeedsApproval {
            approval_id: replacement_id,
            ..
        } = session.invoke(request())
        else {
            panic!("expected replacement approval")
        };
        assert_eq!(
            approval_id, replacement_id,
            "the regression must exercise identical old binding IDs"
        );
        assert_eq!(session.document_id().to_string(), control.document_id());
        assert!(matches!(
            session.grant_agent_approval(&control, &approval_id),
            Err(Outcome::Denied { .. })
        ));
        assert!(
            matches!(session.invoke(request()), Outcome::NeedsApproval { .. }),
            "replacement must not inherit authorization"
        );
    }

    #[test]
    fn stop_at_real_approval_publication_preserves_the_pending_call_without_a_grant() {
        let mut session = Session::new("Stopped approval");
        let request = || {
            InvokeRequest::new(
                "asset.file.import",
                json!({"path":"/tmp/never-owned-agent-symbol.svg"}),
            )
        };
        let Outcome::NeedsApproval { approval_id, .. } = session.invoke(request()) else {
            panic!("expected pending approval")
        };
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        control.stop();
        // Invoke the actual shared grant method with its active run installed:
        // the final swap must refuse even after validation/preparation has run.
        assert!(matches!(
            session.grant_approval(&approval_id),
            Err(crate::policy::PolicyError::Cancelled)
        ));
        session.active_agent_control = None;
        assert!(matches!(
            session.invoke(request()),
            Outcome::NeedsApproval { .. }
        ));
        assert_eq!(session.pending_approvals().len(), 1);
        assert_eq!(session.revision(), 0);
    }

    #[test]
    fn old_controls_cannot_follow_reload_save_as_or_another_engine_with_the_same_uuid() {
        let mut session = Session::new("Bound");
        let document = session.document_id().to_string();
        let reload = session.begin_agent_run(&document).unwrap();
        let json = session.project_json().unwrap();
        session.load_project_json(&json).unwrap();
        assert_eq!(session.document_id().to_string(), document);
        assert!(reload.is_stopped());
        let request = || InvokeRequest::new("projection.crs.set", json!({"crs":"EPSG:4326"}));
        assert!(matches!(
            session.invoke_agent_controlled(&reload, request()),
            Outcome::Denied { .. }
        ));
        let copy = session.begin_agent_run(&document).unwrap();
        session.fork_document_identity();
        assert!(copy.is_stopped());
        assert!(matches!(
            session.invoke_agent_controlled(&copy, request()),
            Outcome::Denied { .. }
        ));
        let current = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let mut other = Session::new("Other");
        other
            .load_project_json(&session.project_json().unwrap())
            .unwrap();
        assert_eq!(other.document_id(), session.document_id());
        assert!(matches!(
            other.invoke_agent_controlled(&current, request()),
            Outcome::Denied { .. }
        ));
        assert!(session.invoke_agent_controlled(&current, request()).is_ok());
        let revision = session.revision();
        current.stop();
        assert!(matches!(
            session.invoke_agent_controlled(
                &current,
                InvokeRequest::new("document.history.undo", json!({}))
            ),
            Outcome::Cancelled { .. }
        ));
        assert_eq!(session.revision(), revision);
        session.undo().unwrap();
        assert!(session.revision() > revision);
    }

    #[test]
    fn live_controls_are_bounded_and_dropped_ones_do_not_leak_the_epoch() {
        let session = Session::new("Controls");
        let document = session.document_id().to_string();
        let held: Vec<_> = (0..64)
            .map(|_| session.begin_agent_run(&document).unwrap())
            .collect();
        assert!(session.begin_agent_run(&document).is_err());
        drop(held);
        assert!(session.begin_agent_run(&document).is_ok());
    }

    #[test]
    fn layout_edits_and_page_exports_require_scope_and_a_live_run() {
        let mut session = Session::new("Layout");
        let document = session.document_id().to_string();
        let preview = session
            .begin_agent_run_scoped(&document, Some(vec!["page.tree.list".into()]), true)
            .unwrap();
        let add = InvokeRequest::new("page.tree.add", json!({"name":"Front","size":"A4"}));
        assert!(matches!(
            session.invoke_agent_controlled(&preview, add.clone()),
            Outcome::Unavailable { state, .. } if state == "outside-interactive-preview"
        ));
        assert!(session.page_list().is_empty());
        let full = session.begin_agent_run(&document).unwrap();
        assert!(session.invoke_agent_controlled(&full, add.clone()).is_ok());
        let page = &session.page_list()[0];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("front.pdf");
        let mut export = InvokeRequest::new(
            "export.page.run",
            json!({
                "page_id":page.id,"format":"pdf","path":path
            }),
        );
        assert!(matches!(
            session.invoke_agent_controlled(&preview, export.clone()),
            Outcome::Unavailable { state, .. } if state == "outside-interactive-preview"
        ));
        assert!(session.pending_approvals().is_empty());
        let Outcome::NeedsApproval { approval_id, .. } =
            session.invoke_agent_controlled(&full, export.clone())
        else {
            panic!("a page export requires approval of its exact destination");
        };
        assert!(!path.exists());
        session.grant_agent_approval(&full, &approval_id).unwrap();
        export.approval_id = Some(approval_id);
        let mut changed = export.clone();
        changed.arguments["path"] = json!(dir.path().join("other.pdf"));
        assert!(matches!(
            session.invoke_agent_controlled(&full, changed),
            Outcome::Denied { .. }
        ));
        full.stop();
        for request in [add, export] {
            assert!(matches!(
                session.invoke_agent_controlled(&full, request),
                Outcome::Cancelled { .. }
            ));
        }
        assert_eq!(session.page_list().len(), 1);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        session.undo().unwrap();
        assert!(session.page_list().is_empty());
    }

    #[test]
    fn remaining_unaudited_external_rows_are_refused_before_policy_staging_or_any_file_effect() {
        let mut session = Session::new("External");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("must-not-exist");
        let request = InvokeRequest::new(
            "agent.eval_fixture.run",
            json!({"recipe": {
                "schema_version":1,"id":"blocked","package":"fixtures/blocked.bcarto",
                "steps":[{"op":"new","name":"Blocked","crs":"EPSG:3857"}],
                "project_sha256":"0".repeat(64)
            },"out":missing}),
        );
        assert!(
            matches!(session.invoke_agent_controlled(&control,request),Outcome::Unavailable {ref owner,..} if owner.as_deref()==Some("#579"))
        );
        assert!(session.pending_approvals().is_empty());
        assert!(!missing.exists());
        assert_eq!(session.revision(), 0);
        for id in SAFE_ACTIONS {
            let row = crate::capabilities::find(id).unwrap();
            assert_eq!(row.kind, Kind::Action, "{id}");
            assert_eq!(
                row.availability,
                crate::capabilities::Availability::Implemented,
                "{id}"
            );
        }
        for row in crate::capabilities::manifest() {
            if row.availability == crate::capabilities::Availability::Implemented {
                match row.kind {
                    Kind::Inspect => assert!(session.guard_agent_dispatch(row).is_ok()),
                    Kind::Action | Kind::Job => {
                        let allowed = SAFE_ACTIONS.contains(&row.id) || SAFE_JOBS.contains(&row.id);
                        session.active_agent_control = Some(control.clone());
                        assert_eq!(
                            session.guard_agent_dispatch(row).is_ok(),
                            allowed,
                            "{}",
                            row.id
                        );
                        session.active_agent_control = None;
                    }
                }
            }
        }
    }

    #[test]
    fn bounded_commandless_publication_checks_stop_at_the_actual_state_swap() {
        let mut session = Session::new("Context");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        let context = crate::HostContext {
            document_id: session.document_id().to_string(),
            revision: session.revision(),
            selected_layer_ids: vec![],
            selected_feature_ids: vec![],
            selected_label_ids: vec![],
            selected_art_ids: Vec::new(),
            active_page_id: None,
            selected_text_range: None,
            view_extent: crate::Bbox::new(0., 0., 1., 1.),
            canvas_size: (800, 600),
        };
        control.stop();
        assert!(matches!(
            session.set_host_context(context),
            Err(SessionError::Command(
                carto_core::command::CommandError::Cancelled
            ))
        ));
        assert!(session.host_context().is_none());
        session.active_agent_control = None;
        assert_eq!(session.revision(), 0);
        assert!(session.take_change_events().is_empty());
    }
}
