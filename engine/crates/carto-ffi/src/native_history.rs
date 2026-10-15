//! Thin cached native history and edit-admission forwarding (#504).
//! No model JSON can create a receipt, lifecycle token or native edit admission.

use crate::{
    ChangeFacet, ChangeKind, ChangeOrigin, ChangedLayer, DocumentLifecycleControl, Engine,
    EngineError,
};
use carto_core::command::{CommitControl, HistoryOrigin, HistoryStackChange};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NativeHistoryStackChange {
    Added,
    Undone,
    Redone,
    RemovedUndo,
    RemovedRedo,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativeHistoryReceipt {
    pub document_id: String,
    pub incarnation_id: String,
    pub sequence: u64,
    pub revision: u64,
    pub origin: ChangeOrigin,
    pub kind: ChangeKind,
    pub label: String,
    pub operation_id: Option<String>,
    pub document: Vec<ChangeFacet>,
    pub layers: Vec<ChangedLayer>,
    pub stack_change: NativeHistoryStackChange,
    pub step_id: Option<String>,
    pub undo_depth: u64,
    pub redo_depth: u64,
    pub integrity_failure: bool,
}

impl From<carto_core::command::NativeHistoryReceipt> for NativeHistoryReceipt {
    fn from(receipt: carto_core::command::NativeHistoryReceipt) -> Self {
        let committed = receipt.committed;
        Self {
            document_id: receipt.document_id.to_string(),
            incarnation_id: receipt.incarnation.to_string(),
            sequence: receipt.sequence,
            revision: committed.revision,
            origin: match receipt.origin {
                HistoryOrigin::Manual => ChangeOrigin::Manual,
                HistoryOrigin::Agent => ChangeOrigin::Agent,
                HistoryOrigin::Cli => ChangeOrigin::Cli,
            },
            kind: carto_session::ChangeKind::from(committed.kind).into(),
            label: committed.label,
            operation_id: committed.operation_id,
            document: committed
                .changes
                .document
                .into_iter()
                .map(Into::into)
                .collect(),
            layers: committed
                .changes
                .layers
                .into_iter()
                .map(|(id, facets)| ChangedLayer {
                    id: id.to_string(),
                    revision: committed.revision,
                    facets: facets.into_iter().map(Into::into).collect(),
                })
                .collect(),
            stack_change: match committed.history.change {
                HistoryStackChange::Added => NativeHistoryStackChange::Added,
                HistoryStackChange::Undone => NativeHistoryStackChange::Undone,
                HistoryStackChange::Redone => NativeHistoryStackChange::Redone,
                HistoryStackChange::RemovedUndo => NativeHistoryStackChange::RemovedUndo,
                HistoryStackChange::RemovedRedo => NativeHistoryStackChange::RemovedRedo,
                HistoryStackChange::Unchanged => NativeHistoryStackChange::Unchanged,
            },
            step_id: committed.history.step_id.map(|id| id.to_string()),
            undo_depth: committed.history.undo_depth as u64,
            redo_depth: committed.history.redo_depth as u64,
            integrity_failure: committed.history.integrity_failure,
        }
    }
}

#[derive(uniffi::Object)]
pub struct NativeEditAdmission {
    pub(crate) document: carto_session::AgentDocumentControl,
    pub(crate) commit: Arc<CommitControl>,
    lease: Mutex<Option<Arc<carto_core::command::NativeEditLease>>>,
}

#[uniffi::export]
impl NativeEditAdmission {
    pub fn take_prior_receipts(&self) -> Vec<NativeHistoryReceipt> {
        let lease = self
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        // Detach the exact lease under the outer mutex, then decode its queue
        // without blocking finish() on caller-sized receipt metadata.
        let receipts = lease
            .map(|lease| lease.take_prior_receipts())
            .unwrap_or_default();
        receipts.into_iter().map(Into::into).collect()
    }
    /// Retire only this exact scope. Original native workers retain it through
    /// their real completion; UI Cancel does not manufacture an early release.
    pub fn finish(&self) {
        self.commit.stop();
        let lease = self
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        drop(lease);
    }
}

#[uniffi::export]
impl DocumentLifecycleControl {
    pub fn acknowledge_history_receipts(&self, sequence: u64) {
        self.control
            .native_history_control()
            .acknowledge(self.control.incarnation_id(), sequence);
    }
    pub fn shares_history_with(&self, other: Arc<DocumentLifecycleControl>) -> bool {
        self.control
            .native_history_control()
            .same_history(&other.control.native_history_control())
    }
    pub fn take_history_receipts(&self) -> Vec<NativeHistoryReceipt> {
        self.control
            .native_history_control()
            .take_receipts(self.control.incarnation_id())
            .into_iter()
            .map(Into::into)
            .collect()
    }
    /// Cached identity and native publication mutexes only; never Engine.session.
    pub fn begin_native_edit(&self) -> Result<Arc<NativeEditAdmission>, EngineError> {
        let commit = self.control.native_commit_control()?;
        let lease = self
            .control
            .native_history_control()
            .begin_native_edit(self.control.incarnation_id())
            .map_err(|error| EngineError::Failed(error.to_string()))?;
        Ok(Arc::new(NativeEditAdmission {
            document: self.control.clone(),
            commit,
            lease: Mutex::new(Some(Arc::new(lease))),
        }))
    }
}

/// A signal only. The consumer obtains actual immutable receipts from the
/// captured control, independently of model change-event drains. It may reenter.
#[uniffi::export(with_foreign)]
pub trait NativeHistoryObserver: Send + Sync {
    fn history_available(&self, control: Arc<DocumentLifecycleControl>);
}

#[uniffi::export]
impl Engine {
    pub fn undo_native_step(
        &self,
        admission: Arc<NativeEditAdmission>,
        step_id: String,
    ) -> Result<Option<String>, EngineError> {
        let step =
            uuid::Uuid::parse_str(&step_id).map_err(|e| EngineError::Failed(e.to_string()))?;
        self.with_native_edit(&admission, |s| s.undo_native_step(step))
    }
    pub fn redo_native_step(
        &self,
        admission: Arc<NativeEditAdmission>,
        step_id: String,
    ) -> Result<Option<String>, EngineError> {
        let step =
            uuid::Uuid::parse_str(&step_id).map_err(|e| EngineError::Failed(e.to_string()))?;
        self.with_native_edit(&admission, |s| s.redo_native_step(step))
    }
    pub fn set_native_history_observer(&self, observer: Option<Arc<dyn NativeHistoryObserver>>) {
        let displaced = {
            let mut slot = self
                .native_history_observer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::replace(&mut *slot, observer)
        };
        drop(displaced);
    }
}

impl Engine {
    pub(crate) fn with_native_edit<T>(
        &self,
        admission: &NativeEditAdmission,
        apply: impl FnOnce(&mut carto_session::Session) -> Result<T, carto_session::SessionError>,
    ) -> Result<T, EngineError> {
        self.with(|session| {
            let origin = session.change_origin();
            session.set_change_origin(carto_session::ChangeOrigin::Manual);
            let result = session.with_native_edit(&admission.document, &admission.commit, apply);
            self.queue_events(session);
            session.set_change_origin(origin);
            result
        })
    }
}
