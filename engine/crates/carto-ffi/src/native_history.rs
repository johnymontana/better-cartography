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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Barrier, Weak};

    struct GatedObserver {
        engine: Weak<Engine>,
        entered: Arc<Barrier>,
        release: Arc<Barrier>,
        receipts: Mutex<Vec<NativeHistoryReceipt>>,
    }
    impl NativeHistoryObserver for GatedObserver {
        fn history_available(&self, control: Arc<DocumentLifecycleControl>) {
            let receipts = control.take_history_receipts();
            if self.receipts.lock().unwrap().is_empty() {
                self.entered.wait();
                self.release.wait();
            }
            let _ = self.engine.upgrade().unwrap().revision();
            if let Some(last) = receipts.last() {
                control.acknowledge_history_receipts(last.sequence);
            }
            self.receipts.lock().unwrap().extend(receipts);
        }
    }

    #[test]
    fn native_barrier_can_adopt_a_prefix_while_observer_delivery_is_paused() {
        let engine = Engine::new();
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let observer = Arc::new(GatedObserver {
            engine: Arc::downgrade(&engine),
            entered: entered.clone(),
            release: release.clone(),
            receipts: Default::default(),
        });
        engine.set_native_history_observer(Some(observer.clone()));
        let worker = {
            let engine = engine.clone();
            std::thread::spawn(move || engine.set_crs("EPSG:4326".into()).unwrap())
        };
        entered.wait();
        let current = engine.document_lifecycle_control();
        let admission = current.begin_native_edit().unwrap();
        let prior = admission.take_prior_receipts();
        assert_eq!(
            prior.len(),
            1,
            "observer decode cannot steal the earlier native Undo step"
        );
        assert_eq!(prior[0].stack_change, NativeHistoryStackChange::Added);
        let step = prior[0].step_id.clone().unwrap();
        assert_eq!(engine.revision(), 1);
        current.acknowledge_history_receipts(prior[0].sequence);
        engine.set_crs("EPSG:32612".into()).unwrap();
        assert_eq!(current.take_history_receipts().len(), 1);
        release.wait();
        assert!(worker.join().unwrap());
        admission.finish();
        assert!(
            observer
                .receipts
                .lock()
                .unwrap()
                .iter()
                .any(|receipt| receipt.step_id.as_ref() == Some(&step))
        );
    }

    #[test]
    fn native_close_rejects_an_entered_mutation_before_revision_or_undo_publication() {
        let engine = Engine::new();
        let current = engine.document_lifecycle_control();
        let admission = current.begin_native_edit().unwrap();
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let worker = {
            let engine = engine.clone();
            let entered = entered.clone();
            let release = release.clone();
            std::thread::spawn(move || {
                engine.with_native_edit(&admission, |session| {
                    entered.wait();
                    release.wait();
                    session.set_crs("EPSG:4326")
                })
            })
        };
        entered.wait();
        current.invalidate();
        release.wait();
        assert!(worker.join().unwrap().is_err());
        assert_eq!(engine.revision(), 0);
        assert_eq!(engine.crs(), "EPSG:3857");
        assert!(!engine.can_undo());
        assert!(current.take_history_receipts().is_empty());
    }

    #[test]
    fn prepared_pmtiles_native_binding_preserves_ticket_when_replacement_or_close_wins() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("native.pmtiles");
        std::fs::write(
            &path,
            carto_data::pmtiles::test_archives::archive(
                carto_data::pmtiles::TileType::Png,
                &[(0, 0, 0, carto_testkit::tiles::png(0, 0, 0, 256))],
                serde_json::json!({}),
            ),
        )
        .unwrap();
        let spec = || crate::tiles::PmtilesSpec {
            name: "Native tiles".into(),
            source_layer: None,
            all_layers: false,
            min_zoom: None,
            max_zoom: None,
            attribution: None,
        };
        let engine = Engine::new();
        let original = engine.document_lifecycle_control();
        let admission = original.begin_native_edit().unwrap();
        let prepared = engine
            .prepare_pmtiles_import(path.to_string_lossy().into())
            .unwrap();
        let json = engine.project_json().unwrap();
        engine.load_project_json(json).unwrap();
        assert!(
            engine
                .add_prepared_pmtiles_native(admission.clone(), prepared.clone(), spec())
                .is_err()
        );
        assert!(engine.list_layers().is_empty());
        admission.finish();
        let current = engine.document_lifecycle_control();
        let admission = current.begin_native_edit().unwrap();
        current.invalidate();
        assert!(
            engine
                .add_prepared_pmtiles_native(admission.clone(), prepared.clone(), spec())
                .is_err()
        );
        assert!(engine.list_layers().is_empty());
        admission.finish();
        // Source-only metadata was never consumed by either rejected target.
        // A fresh explicit host edit can legitimately import into another map.
        let other = Engine::new();
        let current = other
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        let layer = other
            .add_prepared_pmtiles_native(current.clone(), prepared, spec())
            .unwrap();
        assert_eq!(layer.name, "Native tiles");
        assert_eq!(other.list_layers().len(), 1);
        current.finish();
    }

    #[test]
    fn prepared_raster_native_binding_preserves_ticket_on_replacement_and_allows_same_epoch_edits()
    {
        let engine = Engine::new();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&path);
        let original = engine
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        let prepared = engine
            .prepare_raster_import(path.to_string_lossy().into())
            .unwrap();
        let saved = engine.project_json().unwrap();
        engine.load_project_json(saved).unwrap();
        let before = engine.revision();
        assert!(
            engine
                .import_prepared_raster_native(original.clone(), prepared.clone(), None)
                .is_err()
        );
        assert_eq!(engine.revision(), before);
        assert!(engine.list_layers().is_empty());
        original.finish();
        let current = engine
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        engine.set_crs("EPSG:4326".into()).unwrap();
        let layer = engine
            .import_prepared_raster_native(current.clone(), prepared, Some("Native RGB".into()))
            .unwrap();
        assert_eq!(layer.name, "Native RGB");
        assert_eq!(engine.list_layers().len(), 1);
        assert!(engine.can_undo());
        current.finish();
    }

    #[test]
    fn actual_replacement_keeps_only_native_group_ordering_until_exact_finish() {
        let engine = Engine::new();
        let old = engine.document_lifecycle_control();
        let group = old.begin_native_edit().unwrap();
        let json = engine.project_json().unwrap();
        engine.load_project_json(json).unwrap();
        let current = engine.document_lifecycle_control();
        assert!(!old.shares_history_with(current.clone()));
        assert!(old.is_closed());
        let before = engine.revision();
        let control = engine.begin_agent_run(engine.document_id()).unwrap();
        let invoke = |key: &str| {
            engine
                .invoke_agent_controlled(
                    control.clone(),
                    "projection.crs.set".into(),
                    r#"{"crs":"EPSG:4326"}"#.into(),
                    Some(before),
                    Some(key.into()),
                )
                .unwrap()
        };
        let refused: serde_json::Value =
            serde_json::from_str(&invoke("open-caller-group")).unwrap();
        assert_eq!(refused["outcome"], "failed");
        assert_eq!(engine.revision(), before);
        assert!(!engine.can_undo());
        assert!(
            engine
                .with_native_edit(&group, |s| s.set_crs("EPSG:4326"))
                .is_err()
        );
        group.finish();
        let committed: serde_json::Value =
            serde_json::from_str(&invoke("closed-caller-group")).unwrap();
        assert_eq!(committed["outcome"], "success");
        assert_eq!(engine.revision(), before + 1);
        assert!(engine.can_undo());
    }

    #[test]
    fn native_target_rejects_same_uuid_replacement_and_wrong_stack_step() {
        let engine = Engine::new();
        let old = engine.document_lifecycle_control();
        let admission = old.begin_native_edit().unwrap();
        let json = engine.project_json().unwrap();
        engine.load_project_json(json).unwrap();
        assert_eq!(engine.document_id(), old.document_id());
        let before = engine.revision();
        assert!(
            engine
                .with_native_edit(&admission, |s| s.set_crs("EPSG:4326"))
                .is_err()
        );
        assert_eq!(engine.revision(), before);
        assert_eq!(engine.crs(), "EPSG:3857");
        let current = engine.document_lifecycle_control();
        let current_admission = current.begin_native_edit().unwrap();
        engine
            .with_native_edit(&current_admission, |s| s.set_crs("EPSG:4326"))
            .unwrap();
        let first = current
            .take_history_receipts()
            .last()
            .unwrap()
            .step_id
            .clone()
            .unwrap();
        engine
            .with_native_edit(&current_admission, |s| s.set_crs("EPSG:32612"))
            .unwrap();
        let second = current
            .take_history_receipts()
            .last()
            .unwrap()
            .step_id
            .clone()
            .unwrap();
        let before = engine.revision();
        assert!(
            engine
                .undo_native_step(current_admission.clone(), first)
                .is_err()
        );
        assert_eq!(engine.revision(), before);
        assert!(
            engine
                .undo_native_step(current_admission, second)
                .unwrap()
                .is_some()
        );
        assert_eq!(engine.crs(), "EPSG:4326");
    }
}
