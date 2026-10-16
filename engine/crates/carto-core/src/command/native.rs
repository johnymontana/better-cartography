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
    next: Option<Arc<PreparedNativeReceipt>>,
}

impl Drop for PreparedNativeReceipt {
    fn drop(&mut self) {
        // A document may accumulate receipts while its UI is suspended. Drop
        // that ownership iteratively, never recursively through a long chain.
        let mut next = self.next.take();
        while let Some(node) = next {
            // into_inner consumes a failed shared owner without dropping an
            // Err(Arc). A concurrent reader releasing its last owner therefore
            // cannot make that failed attempt recurse into the next node.
            match Arc::into_inner(node) {
                Some(mut node) => next = node.next.take(),
                None => break,
            }
        }
    }
}

#[derive(Debug)]
struct State {
    incarnation: uuid::Uuid,
    sequence: u64,
    receipts: Option<Arc<PreparedNativeReceipt>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            incarnation: uuid::Uuid::new_v4(),
            sequence: 0,
            receipts: None,
        }
    }
}

/// Cached host-only publication mirror. It carries no engine/session lock or
/// serialized model authority. Each History owns a separate mirror.
#[derive(Debug, Default, Clone)]
pub struct NativeHistoryControl {
    queue: Arc<Mutex<State>>,
    edits: Arc<Mutex<std::collections::BTreeSet<uuid::Uuid>>>,
}

pub(super) struct NativePublication<'a> {
    state: MutexGuard<'a, State>,
    _edits: MutexGuard<'a, std::collections::BTreeSet<uuid::Uuid>>,
}

impl NativeHistoryControl {
    pub(super) fn with_ordering_of(&self, other: &Self) -> Self {
        Self {
            queue: self.queue.clone(),
            edits: other.edits.clone(),
        }
    }
    pub fn same_history(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.queue, &other.queue)
    }
    pub fn publication_sequence(&self, incarnation: uuid::Uuid) -> Option<u64> {
        let state = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (state.incarnation == incarnation).then_some(state.sequence)
    }
    pub fn set_incarnation(&self, incarnation: uuid::Uuid) {
        let mut state = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.incarnation != incarnation {
            state.incarnation = incarnation;
            // Identity adoption retains this actual History and caller-owned
            // native groups. Ordering follows History; mutation authority stays
            // bound to the separate old document epoch/CommitControl.
        }
    }

    pub fn take_receipts(&self, incarnation: uuid::Uuid) -> Vec<NativeHistoryReceipt> {
        let detached = {
            let state = self
                .queue
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.incarnation != incarnation {
                return Vec::new();
            }
            state.receipts.clone()
        };
        Self::decode(detached)
    }

    /// Begin before the native command/group, and drain earlier commits at that
    /// same boundary. Agent publication cannot pass this lease until it ends.
    pub fn begin_native_edit(
        &self,
        incarnation: uuid::Uuid,
    ) -> Result<NativeEditLease, CommandError> {
        let scope = uuid::Uuid::new_v4();
        let prior = {
            let mut edits = self
                .edits
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = self
                .queue
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.incarnation != incarnation {
                return Err(CommandError::NativeDocumentReplaced);
            }
            if edits.len() >= 64 {
                return Err(CommandError::Other("Too many native edit scopes".into()));
            }
            edits.insert(scope);
            state.receipts.clone()
        };
        Ok(NativeEditLease {
            edits: self.edits.clone(),
            scope,
            prior: Mutex::new(prior),
            active: true,
        })
    }

    fn decode(mut detached: Option<Arc<PreparedNativeReceipt>>) -> Vec<NativeHistoryReceipt> {
        let mut receipts = Vec::new();
        while let Some(node) = detached {
            detached = node.next.clone();
            // Committed metadata leaves its box after the bridge mutex released.
            receipts.push(node.receipt.clone());
        }
        receipts.reverse();
        receipts
    }

    /// Acknowledge only after the native ordered inbox adopted the snapshot.
    /// A concurrent newer publication keeps the prefix available for the next
    /// read; no traversal or caller-owned destructor runs under this mutex.
    pub fn acknowledge(&self, incarnation: uuid::Uuid, sequence: u64) {
        let displaced = {
            let mut state = self
                .queue
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.incarnation != incarnation {
                return;
            }
            if state
                .receipts
                .as_ref()
                .is_some_and(|head| head.receipt.sequence <= sequence)
            {
                state.receipts.take()
            } else {
                None
            }
        };
        drop(displaced);
    }

    pub(super) fn prepare_receipt(
        &self,
        record: &Committed,
        origin: HistoryOrigin,
    ) -> Arc<PreparedNativeReceipt> {
        // Identity is stamped at publication (Save As can adopt it after this
        // preparation). These placeholders own no native or model authority.
        Arc::new(PreparedNativeReceipt {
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
        let edits = self
            .edits
            .lock()
            .map_err(|_| CommandError::NativeEditActive)?;
        if origin == HistoryOrigin::Agent && !edits.is_empty() {
            return Err(CommandError::NativeEditActive);
        }
        let state = self
            .queue
            .lock()
            .map_err(|_| CommandError::NativeEditActive)?;
        Ok(NativePublication {
            state,
            _edits: edits,
        })
    }

    pub(super) fn integrity_publication(&self) -> NativePublication<'_> {
        let edits = self
            .edits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        NativePublication {
            state,
            _edits: edits,
        }
    }
}

impl NativePublication<'_> {
    pub(super) fn publish(
        &mut self,
        document_id: DocumentId,
        mut node: Arc<PreparedNativeReceipt>,
    ) {
        self.state.sequence = self.state.sequence.saturating_add(1);
        let prepared = Arc::get_mut(&mut node).expect("unpublished receipt has one owner");
        prepared.receipt.document_id = document_id;
        prepared.receipt.incarnation = self.state.incarnation;
        prepared.receipt.sequence = self.state.sequence;
        prepared.next = self.state.receipts.take();
        self.state.receipts = Some(node);
    }
}

/// One host-owned native command/group window. Release after its actual Undo
/// registration/group closure; neither Stop nor model JSON can mint this lease.
#[derive(Debug)]
pub struct NativeEditLease {
    edits: Arc<Mutex<std::collections::BTreeSet<uuid::Uuid>>>,
    scope: uuid::Uuid,
    prior: Mutex<Option<Arc<PreparedNativeReceipt>>>,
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
            let mut edits = self
                .edits
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            edits.remove(&self.scope);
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
    fn native_acceptance_keeps_agent_attribution_without_leaking_ordering_authority() {
        let (mut history, control, incarnation) = fixture();
        let mut project = Project::new("Native acceptance");
        let group = control.begin_native_edit(incarnation).unwrap();
        history.set_origin(HistoryOrigin::Agent);
        let native = CommitControl::native_edit();
        let previous = history.set_commit_control(Some(native.clone()));
        history
            .execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 4326 })),
            )
            .unwrap();
        history.set_commit_control(previous);
        let receipts = control.take_receipts(incarnation);
        assert_eq!(receipts[0].origin, HistoryOrigin::Agent);
        control.acknowledge(incarnation, receipts[0].sequence);
        let before = project.to_json().unwrap();
        assert!(matches!(
            history.execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 3857 }))
            ),
            Err(CommandError::NativeEditActive)
        ));
        assert_eq!(project.to_json().unwrap(), before);
        let previous = history.set_commit_control(Some(native.clone()));
        native.stop();
        assert!(matches!(
            history.undo(&mut project),
            Err(CommandError::Cancelled)
        ));
        history.set_commit_control(previous);
        assert_eq!(project.to_json().unwrap(), before);
        drop(group);
        history.set_origin(HistoryOrigin::Manual);
        history.undo(&mut project).unwrap();
        history.redo(&mut project).unwrap();
        let receipts = control.take_receipts(incarnation);
        assert_eq!(
            receipts.iter().map(|r| r.origin).collect::<Vec<_>>(),
            [HistoryOrigin::Manual, HistoryOrigin::Manual]
        );
    }

    #[test]
    fn concurrent_queue_acknowledgement_and_snapshot_decode_release_a_long_chain_on_small_stack() {
        let (mut history, control, incarnation) = fixture();
        let mut project = Project::new("Long suspended native history");
        for index in 0..19_999 {
            history
                .execute(
                    &mut project,
                    Box::new(SetCrs::new(Crs::Epsg {
                        code: if index % 2 == 0 { 4326 } else { 3857 },
                    })),
                )
                .unwrap();
        }
        let snapshot = control.queue.lock().unwrap().receipts.clone();
        // A newer commit can publish after the observer captures its prefix.
        history
            .execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 3857 })),
            )
            .unwrap();
        let head = Arc::downgrade(snapshot.as_ref().unwrap());
        let mut tail = snapshot.as_ref().unwrap().clone();
        while let Some(next) = &tail.next {
            tail = next.clone();
        }
        let tail_owner = Arc::downgrade(&tail);
        drop(tail);
        let start = Arc::new(Barrier::new(2));
        let reader = {
            let start = start.clone();
            std::thread::Builder::new()
                .name("native-receipt-small-stack".into())
                .stack_size(64 * 1024)
                .spawn(move || {
                    start.wait();
                    NativeHistoryControl::decode(snapshot)
                })
                .unwrap()
        };
        start.wait();
        // These real queue owners can be the last owner at each successive
        // node while the other thread advances its independently held snapshot.
        control.acknowledge(incarnation, project.revision);
        let decoded = reader.join().unwrap();
        assert_eq!(decoded.len(), 19_999);
        assert_eq!(decoded.first().unwrap().sequence, 1);
        assert_eq!(decoded.last().unwrap().sequence, 19_999);
        assert!(head.upgrade().is_none());
        assert!(tail_owner.upgrade().is_none());
        assert!(control.take_receipts(incarnation).is_empty());
    }

    #[test]
    fn a_fresh_history_inherits_only_the_old_native_ordering_gate() {
        let (old_history, old_control, old_incarnation) = fixture();
        let group = old_control.begin_native_edit(old_incarnation).unwrap();
        let mut fresh = History::new();
        fresh.inherit_native_ordering(&old_history.native_history_control());
        let current = fresh.native_history_control();
        let incarnation = uuid::Uuid::new_v4();
        current.set_incarnation(incarnation);
        assert!(!current.same_history(&old_control));
        let mut project = Project::new("New document");
        fresh.set_origin(HistoryOrigin::Agent);
        assert!(matches!(
            fresh.execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 4326 }))
            ),
            Err(CommandError::NativeEditActive)
        ));
        assert_eq!(project.revision, 0);
        assert!(current.take_receipts(incarnation).is_empty());
        drop(group);
        fresh
            .execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 4326 })),
            )
            .unwrap();
        assert_eq!(current.take_receipts(incarnation).len(), 1);
        assert!(old_control.take_receipts(old_incarnation).is_empty());
    }

    #[test]
    fn identity_adoption_keeps_the_old_native_group_until_its_actual_end() {
        let (mut history, control, old) = fixture();
        let mut project = Project::new("Original");
        let group = control.begin_native_edit(old).unwrap();
        // Save As adopts another identity but keeps the actual History/group.
        project.document_id = crate::DocumentId(uuid::Uuid::new_v4());
        let adopted = uuid::Uuid::new_v4();
        control.set_incarnation(adopted);
        history.set_origin(HistoryOrigin::Agent);
        assert!(matches!(
            history.execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 4326 }))
            ),
            Err(CommandError::NativeEditActive)
        ));
        assert_eq!(project.revision, 0);
        assert!(!history.can_undo());
        assert!(control.take_receipts(adopted).is_empty());
        drop(group);
        history
            .execute(
                &mut project,
                Box::new(SetCrs::new(Crs::Epsg { code: 4326 })),
            )
            .unwrap();
        let receipts = control.take_receipts(adopted);
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].document_id, project.document_id);
        assert_eq!(receipts[0].incarnation, adopted);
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
