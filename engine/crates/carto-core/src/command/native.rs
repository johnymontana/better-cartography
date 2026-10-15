//! Native history bookkeeping at the actual publication point (#504).
//!
//! Queue nodes and their caller-sized metadata are prepared before publication.
//! The mutex protects only pointer movement, scalar stamps and native-edit leases.
//! Consumers detach the queue in one move and decode/drop it after unlocking.

use std::sync::{Arc, Mutex, MutexGuard};

use crate::DocumentId;

use super::{CommandError, Committed};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum HistoryOrigin {
    #[default]
    Manual,
    Agent,
    Cli,
}

#[derive(Debug, Clone)]
pub struct NativeHistoryReceipt {
    pub document_id: DocumentId,
    pub incarnation: uuid::Uuid,
    pub sequence: u64,
    pub origin: HistoryOrigin,
    pub committed: Committed,
}

#[derive(Debug)]
pub(super) struct PreparedNativeReceipt {
    receipt: NativeHistoryReceipt,
    next: Option<Box<PreparedNativeReceipt>>,
}

impl Drop for PreparedNativeReceipt {
    fn drop(&mut self) {
        // A document may accumulate receipts while its UI is suspended. Drop
        // that ownership iteratively, never recursively through a long chain.
        let mut next = self.next.take();
        while let Some(mut node) = next {
            next = node.next.take();
        }
    }
}

#[derive(Debug)]
struct State {
    incarnation: uuid::Uuid,
    sequence: u64,
    native_edits: usize,
    receipts: Option<Box<PreparedNativeReceipt>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            incarnation: uuid::Uuid::new_v4(),
            sequence: 0,
            native_edits: 0,
            receipts: None,
        }
    }
}

/// Cached host-only publication mirror. It carries no engine/session lock or
/// serialized model authority. Each History owns a separate mirror.
#[derive(Debug, Default, Clone)]
pub struct NativeHistoryControl(Arc<Mutex<State>>);

pub(super) struct NativePublication<'a>(MutexGuard<'a, State>);

impl NativeHistoryControl {
    pub fn set_incarnation(&self, incarnation: uuid::Uuid) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.incarnation != incarnation {
            state.incarnation = incarnation;
            state.native_edits = 0;
        }
    }

    pub fn take_receipts(&self, incarnation: uuid::Uuid) -> Vec<NativeHistoryReceipt> {
        let detached = {
            let mut state = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.incarnation != incarnation {
                return Vec::new();
            }
            state.receipts.take()
        };
        Self::decode(detached)
    }

    /// Begin before the native command/group, and drain earlier commits at that
    /// same boundary. Agent publication cannot pass this lease until it ends.
    pub fn begin_native_edit(
        &self,
        incarnation: uuid::Uuid,
    ) -> Result<NativeEditLease, CommandError> {
        let prior = {
            let mut state = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.incarnation != incarnation {
                return Err(CommandError::NativeDocumentReplaced);
            }
            state.native_edits = state.native_edits.saturating_add(1);
            state.receipts.take()
        };
        Ok(NativeEditLease {
            control: self.clone(),
            incarnation,
            prior: Mutex::new(prior),
            active: true,
        })
    }

    fn decode(mut detached: Option<Box<PreparedNativeReceipt>>) -> Vec<NativeHistoryReceipt> {
        let mut receipts = Vec::new();
        while let Some(mut node) = detached {
            detached = node.next.take();
            // Committed metadata leaves its box after the bridge mutex released.
            receipts.push(node.receipt.clone());
        }
        receipts.reverse();
        receipts
    }

    pub(super) fn prepare_receipt(
        &self,
        record: &Committed,
        origin: HistoryOrigin,
    ) -> Box<PreparedNativeReceipt> {
        // Identity is stamped at publication (Save As can adopt it after this
        // preparation). These placeholders own no native or model authority.
        Box::new(PreparedNativeReceipt {
            receipt: NativeHistoryReceipt {
                document_id: DocumentId(uuid::Uuid::nil()),
                incarnation: uuid::Uuid::nil(),
                sequence: 0,
                origin,
                committed: record.clone(),
            },
            next: None,
        })
    }

    pub(super) fn admit(
        &self,
        origin: HistoryOrigin,
    ) -> Result<NativePublication<'_>, CommandError> {
        let state = self.0.lock().map_err(|_| CommandError::NativeEditActive)?;
        if origin == HistoryOrigin::Agent && state.native_edits != 0 {
            return Err(CommandError::NativeEditActive);
        }
        Ok(NativePublication(state))
    }

    pub(super) fn integrity_publication(&self) -> NativePublication<'_> {
        NativePublication(
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

impl NativePublication<'_> {
    pub(super) fn publish(
        &mut self,
        document_id: DocumentId,
        mut node: Box<PreparedNativeReceipt>,
    ) {
        self.0.sequence = self.0.sequence.saturating_add(1);
        node.receipt.document_id = document_id;
        node.receipt.incarnation = self.0.incarnation;
        node.receipt.sequence = self.0.sequence;
        node.next = self.0.receipts.take();
        self.0.receipts = Some(node);
    }
}

/// One host-owned native command/group window. Release after its actual Undo
/// registration/group closure; neither Stop nor model JSON can mint this lease.
#[derive(Debug)]
pub struct NativeEditLease {
    control: NativeHistoryControl,
    incarnation: uuid::Uuid,
    prior: Mutex<Option<Box<PreparedNativeReceipt>>>,
    active: bool,
}

impl NativeEditLease {
    pub fn take_prior_receipts(&self) -> Vec<NativeHistoryReceipt> {
        let detached = self
            .prior
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        NativeHistoryControl::decode(detached)
    }
}

impl Drop for NativeEditLease {
    fn drop(&mut self) {
        if self.active {
            let mut state = self
                .control
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.incarnation == self.incarnation {
                state.native_edits = state.native_edits.saturating_sub(1);
            }
            self.active = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, CommitControl, History, HistoryStackChange, SetCrs};
    use crate::{Crs, Project};
    use std::sync::Barrier;

    fn fixture() -> (History, NativeHistoryControl, uuid::Uuid) {
        let history = History::new();
        let control = history.native_history_control();
        let incarnation = uuid::Uuid::new_v4();
        control.set_incarnation(incarnation);
        (history, control, incarnation)
    }

    #[test]
    fn model_event_drain_cannot_consume_native_stack_identity_or_origin() {
        let (mut history, control, incarnation) = fixture();
        let mut project = Project::new("Original");
        history.set_origin(HistoryOrigin::Agent);
        history
            .execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 4326 })),
            )
            .unwrap();
        let step = history.undo_step_id().unwrap();
        assert_eq!(history.take_committed().len(), 1);
        history.set_origin(HistoryOrigin::Manual);
        history.undo(&mut project).unwrap();
        history.redo(&mut project).unwrap();
        let receipts = control.take_receipts(incarnation);
        assert_eq!(
            receipts.iter().map(|r| r.sequence).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(
            receipts.iter().map(|r| r.origin).collect::<Vec<_>>(),
            [
                HistoryOrigin::Agent,
                HistoryOrigin::Manual,
                HistoryOrigin::Manual
            ]
        );
        assert_eq!(
            receipts
                .iter()
                .map(|r| r.committed.history.change)
                .collect::<Vec<_>>(),
            [
                HistoryStackChange::Added,
                HistoryStackChange::Undone,
                HistoryStackChange::Redone
            ]
        );
        assert!(
            receipts
                .iter()
                .all(|r| r.committed.history.step_id == Some(step)
                    && r.document_id == project.document_id
                    && r.incarnation == incarnation)
        );
    }

    #[test]
    fn native_group_refuses_agent_publication_without_a_revision_or_undo_step() {
        let (mut history, control, incarnation) = fixture();
        let mut project = Project::new("Original");
        let group = control.begin_native_edit(incarnation).unwrap();
        history.set_origin(HistoryOrigin::Agent);
        let rejected = history.execute(
            &mut project,
            Box::new(SetCrs::new(Crs::Epsg { code: 4326 })),
        );
        assert!(matches!(rejected, Err(CommandError::NativeEditActive)));
        assert_eq!(project.crs, Crs::WEB_MERCATOR);
        assert_eq!(project.revision, 0);
        assert!(!history.can_undo());
        assert!(history.take_committed().is_empty());
        assert!(control.take_receipts(incarnation).is_empty());
        drop(group);
        history
            .execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 4326 })),
            )
            .unwrap();
        assert_eq!(project.revision, 1);
        assert_eq!(control.take_receipts(incarnation).len(), 1);
    }

    #[test]
    fn old_native_lease_cannot_drain_or_release_a_replacement_group() {
        let (mut history, control, old) = fixture();
        let mut project = Project::new("Original");
        let old_group = control.begin_native_edit(old).unwrap();
        let replacement = uuid::Uuid::new_v4();
        control.set_incarnation(replacement);
        let new_group = control.begin_native_edit(replacement).unwrap();
        drop(old_group);
        history.set_origin(HistoryOrigin::Agent);
        assert!(matches!(
            history.execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 4326 }))
            ),
            Err(CommandError::NativeEditActive)
        ));
        assert!(matches!(
            control.begin_native_edit(old),
            Err(CommandError::NativeDocumentReplaced)
        ));
        drop(new_group);
        history
            .execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 4326 })),
            )
            .unwrap();
        assert!(control.take_receipts(old).is_empty());
        assert_eq!(control.take_receipts(replacement).len(), 1);
    }

    #[derive(Debug)]
    struct GatedName {
        entered: Arc<Barrier>,
        release: Arc<Barrier>,
        old: Option<String>,
    }
    impl Command for GatedName {
        fn label(&self) -> String {
            "Gated native interleave".into()
        }
        fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
            self.old = Some(std::mem::replace(
                &mut project.name,
                "Uncommitted agent change".into(),
            ));
            self.entered.wait();
            self.release.wait();
            Ok(())
        }
        fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
            project.name = self.old.take().unwrap();
            Ok(())
        }
    }

    #[test]
    fn native_edit_and_stop_do_not_wait_for_an_entered_agent_application() {
        let (mut history, control, incarnation) = fixture();
        let cancellation = CommitControl::default();
        history.set_commit_control(Some(cancellation.clone()));
        history.set_origin(HistoryOrigin::Agent);
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let command = GatedName {
            entered: entered.clone(),
            release: release.clone(),
            old: None,
        };
        let worker = std::thread::spawn(move || {
            let mut project = Project::new("Original");
            let result = history.execute(&mut project, Box::new(command));
            (history, project, result)
        });
        entered.wait();
        let group = control.begin_native_edit(incarnation).unwrap();
        // Both gates acknowledge before the entered application is released.
        assert!(cancellation.stop());
        assert!(group.take_prior_receipts().is_empty());
        assert!(control.take_receipts(incarnation).is_empty());
        release.wait();
        let (mut history, project, result) = worker.join().unwrap();
        assert!(matches!(
            result,
            Err(CommandError::NativeEditActive | CommandError::Cancelled)
        ));
        assert_eq!(project.name, "Original");
        assert_eq!(project.revision, 0);
        assert!(!history.can_undo());
        assert!(history.take_committed().is_empty());
        assert!(control.take_receipts(incarnation).is_empty());
    }
}
