use std::sync::{
    Arc, Barrier, Mutex,
    atomic::{AtomicBool, Ordering},
};

use super::*;

#[derive(Debug)]
struct HeldRename {
    inner: RenameLayer,
    gate: Arc<Barrier>,
    fail_revert: bool,
}
impl Command for HeldRename {
    fn label(&self) -> String {
        self.inner.label()
    }
    fn changes(&self) -> ChangeSet {
        self.inner.changes()
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.inner.apply(project)?;
        // The actual value is applied, but no revision/undo/event exists yet.
        self.gate.wait();
        self.gate.wait();
        Ok(())
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if self.fail_revert {
            return Err(CommandError::Other("injected rollback failure".into()));
        }
        self.inner.revert(project)
    }
}

fn fixture() -> (Project, History, LayerId) {
    let mut project = Project::new("Cancellation");
    let mut history = History::new();
    let layer = Layer::vector(
        "Manual blue",
        crate::project::VectorSource::Table {
            table: "manual".into(),
            geometry_column: "geom".into(),
            crs: crate::Crs::WGS84,
            derived: None,
        },
        VectorStyle::default_polygon(),
    );
    let id = layer.id;
    history
        .execute(&mut project, Box::new(AddLayer { layer, index: None }))
        .unwrap();
    history.take_committed();
    (project, history, id)
}

#[test]
fn native_revision_clock_updates_at_real_apply_undo_redo_and_external_publication() {
    let (mut project, mut history, id) = fixture();
    let clock = history.revision_clock();
    let before = clock.version();
    assert_eq!(before.revision, project.revision);
    history
        .execute(&mut project, Box::new(RenameLayer::new(id, "Manual green")))
        .unwrap();
    let applied = clock.version();
    assert_eq!(applied.revision, before.revision + 1);
    assert!(applied.generation > before.generation);
    assert_eq!(
        clock.claim_once(before, &AtomicBool::new(false)),
        Err(applied)
    );
    // No committed events have been drained since the actual apply.
    history.undo(&mut project).unwrap();
    let undone = clock.version();
    assert_eq!(undone.revision, applied.revision + 1);
    history.redo(&mut project).unwrap();
    let redone = clock.version();
    assert_eq!(redone.revision, undone.revision + 1);
    history.note_external_change(
        &mut project,
        "Identity",
        ChangeSet::document(ChangeFacet::Document),
    );
    let external = clock.version();
    assert_eq!(external.revision, redone.revision + 1);
    assert_eq!(history.take_committed().len(), 4);
    let once = AtomicBool::new(false);
    assert_eq!(clock.claim_once(external, &once), Ok(true));
    assert_eq!(clock.claim_once(external, &once), Ok(false));
    clock.publish(external.revision);
    let short_state = clock.version();
    assert_eq!(short_state.revision, external.revision);
    assert!(short_state.generation > external.generation);
    assert_eq!(
        clock.claim_once(external, &AtomicBool::new(false)),
        Err(short_state)
    );
}

#[derive(Debug)]
struct PublisherSlotProbe {
    inner: RenameLayer,
    slot: Arc<Mutex<()>>,
    fail_revert: bool,
}
impl Command for PublisherSlotProbe {
    fn label(&self) -> String {
        self.inner.label()
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.inner.apply(project)
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        assert!(
            self.slot.try_lock().is_ok(),
            "unused publisher must release the slot before compensation"
        );
        if self.fail_revert {
            Err(CommandError::Other("rollback failure".into()))
        } else {
            self.inner.revert(project)
        }
    }
}
impl Drop for PublisherSlotProbe {
    fn drop(&mut self) {
        assert!(
            self.slot.try_lock().is_ok(),
            "unused publisher must release the slot before backup Drop"
        );
    }
}

#[test]
fn unused_prepared_publisher_releases_its_slot_before_failed_compensation_and_backup_cleanup() {
    let (mut project, mut history, id) = fixture();
    let slot = Arc::new(Mutex::new(()));
    history
        .execute(
            &mut project,
            Box::new(PublisherSlotProbe {
                inner: RenameLayer::new(id, "Previous redo"),
                slot: slot.clone(),
                fail_revert: false,
            }),
        )
        .unwrap();
    history.undo(&mut project).unwrap();
    let control = CommitControl::default();
    history.set_commit_control(Some(control));
    let guard = slot.lock().unwrap();
    let result: Result<((), ()), CommandError> = history.transaction_for_with_publication(
        &mut project,
        "Failed import",
        Some("run/failing-import".into()),
        |history, project| {
            history.execute(
                project,
                Box::new(PublisherSlotProbe {
                    inner: RenameLayer::new(id, "Partially applied"),
                    slot: slot.clone(),
                    fail_revert: true,
                }),
            )?;
            Err(CommandError::Other("apply group failed".into()))
        },
        move || drop(guard),
    );
    assert!(
        matches!(result, Err(CommandError::Other(ref message)) if message.contains("rollback failed"))
    );
    assert_eq!(project.layers[0].name, "Partially applied");
    assert!(!history.is_open());
    assert!(slot.try_lock().is_ok());
}

#[test]
fn stop_storm_wins_during_real_applied_command_before_commit() {
    for grouped in [false, true] {
        let (project, mut history, id) = fixture();
        let before = project.clone();
        let control = CommitControl::default();
        history.set_commit_control(Some(control.clone()));
        let gate = Arc::new(Barrier::new(2));
        let worker = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                let mut project = project;
                let command = Box::new(HeldRename {
                    inner: RenameLayer::new(id, "Agent red"),
                    gate,
                    fail_revert: false,
                });
                let result = if grouped {
                    history.transaction_for(
                        &mut project,
                        "Agent group",
                        Some("run/1".into()),
                        |h, p| h.execute(p, command),
                    )
                } else {
                    history.execute(&mut project, command)
                };
                (project, history, result)
            })
        };
        gate.wait();
        let first = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..32)
                .map(|_| {
                    let control = &control;
                    scope.spawn(move || control.stop())
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .filter(|first| *first)
                .count()
        });
        // All Stop calls returned while the actual Rust apply is still gated.
        assert_eq!(first, 1);
        gate.wait();
        let (mut project, mut history, result) = worker.join().unwrap();
        assert!(matches!(result, Err(CommandError::Cancelled)));
        assert_eq!(project.to_json().unwrap(), before.to_json().unwrap());
        assert_eq!(history.undo_label(), Some("Add layer “Manual blue”"));
        assert!(!history.can_redo());
        assert!(!history.is_open());
        assert!(history.take_committed().is_empty());
        // The stopped guard cannot bleed into a subsequent native edit.
        history.set_commit_control(None);
        history
            .execute(&mut project, Box::new(RenameLayer::new(id, "Manual green")))
            .unwrap();
    }
}

#[test]
fn stop_after_publication_preserves_actual_commit_and_blocks_the_next_one() {
    let (mut project, mut history, id) = fixture();
    let control = CommitControl::default();
    history.set_commit_control(Some(control.clone()));
    history
        .execute(&mut project, Box::new(RenameLayer::new(id, "Agent red")))
        .unwrap();
    let revision = project.revision;
    assert!(control.stop());
    assert!(matches!(
        history.execute(&mut project, Box::new(RenameLayer::new(id, "Late blue"))),
        Err(CommandError::Cancelled)
    ));
    assert_eq!(project.revision, revision);
    assert_eq!(project.layers[0].name, "Agent red");
    assert_eq!(history.take_committed().len(), 1);
    history.set_commit_control(None);
    history.undo(&mut project).unwrap();
    assert_eq!(project.layers[0].name, "Manual blue");
}

#[test]
fn failed_cancellation_compensation_keeps_revision_and_effect_evidence() {
    let (project, mut history, id) = fixture();
    let control = CommitControl::default();
    history.set_commit_control(Some(control.clone()));
    let gate = Arc::new(Barrier::new(2));
    let worker = {
        let gate = gate.clone();
        std::thread::spawn(move || {
            let mut project = project;
            let result = history.execute(
                &mut project,
                Box::new(HeldRename {
                    inner: RenameLayer::new(id, "Stuck red"),
                    gate,
                    fail_revert: true,
                }),
            );
            (project, history, result)
        })
    };
    gate.wait();
    control.stop();
    gate.wait();
    let (project, mut history, result) = worker.join().unwrap();
    assert!(
        matches!(result,Err(CommandError::Other(ref text)) if text.contains("rollback failed"))
    );
    assert_eq!(project.layers[0].name, "Stuck red");
    assert_eq!(project.revision, 2);
    assert_eq!(history.take_committed().len(), 1);
    assert!(!history.is_open());
}

#[derive(Debug)]
struct StopOnce {
    inner: RenameLayer,
    control: CommitControl,
    armed: Arc<AtomicBool>,
    on_revert: bool,
}
impl Command for StopOnce {
    fn label(&self) -> String {
        self.inner.label()
    }
    fn changes(&self) -> ChangeSet {
        self.inner.changes()
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.inner.apply(p)?;
        if !self.on_revert && self.armed.swap(false, Ordering::AcqRel) {
            self.control.stop();
        }
        Ok(())
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.inner.revert(p)?;
        if self.on_revert && self.armed.swap(false, Ordering::AcqRel) {
            self.control.stop();
        }
        Ok(())
    }
}

#[test]
fn cancelled_undo_and_redo_restore_both_stack_directions() {
    for undo in [true, false] {
        let (mut project, mut history, id) = fixture();
        let control = CommitControl::default();
        let armed = Arc::new(AtomicBool::new(false));
        history
            .transaction(&mut project, "Two commands", |h, p| {
                h.execute(
                    p,
                    Box::new(StopOnce {
                        inner: RenameLayer::new(id, "Agent red"),
                        control: control.clone(),
                        armed: armed.clone(),
                        on_revert: undo,
                    }),
                )?;
                h.execute(p, Box::new(SetLayerVisibility::new(id, false)))
            })
            .unwrap();
        if !undo {
            history.undo(&mut project).unwrap();
        }
        let before = project.to_json().unwrap();
        let stacks = (
            history.undo_label().map(str::to_string),
            history.redo_label().map(str::to_string),
        );
        history.take_committed();
        armed.store(true, Ordering::Release);
        history.set_commit_control(Some(control));
        let result = if undo {
            history.undo(&mut project)
        } else {
            history.redo(&mut project)
        };
        assert!(matches!(result, Err(CommandError::Cancelled)));
        assert_eq!(project.to_json().unwrap(), before);
        assert_eq!(
            (
                history.undo_label().map(str::to_string),
                history.redo_label().map(str::to_string)
            ),
            stacks
        );
        assert!(history.take_committed().is_empty());
        history.set_commit_control(None);
        if undo {
            history.undo(&mut project).unwrap();
            history.redo(&mut project).unwrap();
        } else {
            history.redo(&mut project).unwrap();
            history.undo(&mut project).unwrap();
        }
    }
}

#[derive(Debug)]
struct StopOnDrop {
    inner: RenameLayer,
    control: CommitControl,
}
impl Command for StopOnDrop {
    fn label(&self) -> String {
        self.inner.label()
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.inner.apply(p)
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.inner.revert(p)
    }
}
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.control.stop();
    }
}

#[test]
fn dropping_redo_backups_occurs_after_commit_admission_is_released() {
    let (mut project, mut history, id) = fixture();
    let control = CommitControl::default();
    history
        .execute(
            &mut project,
            Box::new(StopOnDrop {
                inner: RenameLayer::new(id, "Discarded redo"),
                control: control.clone(),
            }),
        )
        .unwrap();
    history.undo(&mut project).unwrap();
    history.set_commit_control(Some(control.clone()));
    // Reentrant Stop from Drop deadlocks if redo cleanup owns the permit.
    history
        .execute(
            &mut project,
            Box::new(RenameLayer::new(id, "Actual committed red")),
        )
        .unwrap();
    assert!(control.is_stopped());
    assert_eq!(project.layers[0].name, "Actual committed red");
}

#[test]
fn stop_before_final_gate_never_publishes_prepared_database_pointer_state() {
    let (project, mut history, id) = fixture();
    let before = project.to_json().unwrap();
    let control = CommitControl::default();
    history.set_commit_control(Some(control.clone()));
    let pointer = Arc::new(Mutex::new("old database"));
    let gate = Arc::new(Barrier::new(2));
    let worker = {
        let pointer = pointer.clone();
        let gate = gate.clone();
        std::thread::spawn(move || {
            let mut project = project;
            // The data slot is acquired before cancellation admission, as the real
            // importer must do. Command application touches only the project here.
            let mut slot = pointer.lock().unwrap();
            let result = history.transaction_for_with_publication(
                &mut project,
                "Prepared import",
                Some("run/import".into()),
                |h, p| {
                    h.execute(
                        p,
                        Box::new(HeldRename {
                            inner: RenameLayer::new(id, "Imported red"),
                            gate,
                            fail_revert: false,
                        }),
                    )
                },
                || std::mem::replace(&mut *slot, "new database"),
            );
            (project, history, result)
        })
    };
    gate.wait();
    control.stop();
    gate.wait();
    let (project, mut history, result) = worker.join().unwrap();
    assert!(matches!(result, Err(CommandError::Cancelled)));
    assert_eq!(project.to_json().unwrap(), before);
    assert_eq!(*pointer.lock().unwrap(), "old database");
    assert!(history.take_committed().is_empty());
    assert!(!history.is_open());
}

#[test]
fn prepared_publication_returns_displaced_owners_after_real_commit_and_refuses_empty_groups() {
    let (mut project, mut history, id) = fixture();
    let control = CommitControl::default();
    history.set_commit_control(Some(control.clone()));
    let pointer = Mutex::new("old database");
    let mut slot = pointer.lock().unwrap();
    let (value, displaced) = history
        .transaction_for_with_publication(
            &mut project,
            "Prepared import",
            Some("run/import".into()),
            |h, p| {
                h.execute(p, Box::new(RenameLayer::new(id, "Imported red")))?;
                Ok::<_, CommandError>(7)
            },
            || std::mem::replace(&mut *slot, "new database"),
        )
        .unwrap();
    assert_eq!(value, 7);
    assert_eq!(displaced, "old database");
    assert_eq!(*slot, "new database");
    assert_eq!(project.revision, 2);
    assert_eq!(
        history.take_committed()[0].operation_id.as_deref(),
        Some("run/import")
    );
    // Stop now follows the actual recorded pointer/project commit.
    assert!(control.stop());
    assert_eq!(project.layers[0].name, "Imported red");
    history.set_commit_control(None);
    let ran = AtomicBool::new(false);
    let empty = history.transaction_for_with_publication(
        &mut project,
        "Hidden mutation",
        None,
        |_, _| Ok::<_, CommandError>(()),
        || ran.store(true, Ordering::Release),
    );
    assert!(matches!(empty, Err(CommandError::Other(_))));
    assert!(!ran.load(Ordering::Acquire));
    assert_eq!(project.revision, 2);
    assert!(!history.is_open());
}

#[test]
fn data_publication_obeys_both_run_and_job_and_counts_an_alias_once() {
    for cancel_job in [false, true] {
        let (mut project, mut history, layer) = fixture();
        let revision = project.revision;
        let undo = history.undo_step_id();
        let run = CommitControl::default();
        let job = CommitControl::native_edit();
        history.set_commit_control(Some(run.clone()));
        let stop = if cancel_job { &job } else { &run };
        let published = std::cell::Cell::new(false);
        let result = history.transaction_for_with_job_publication(
            &mut project,
            "Acquire points",
            None,
            Some(&job),
            |history, project| {
                history.execute(project, Box::new(RenameLayer::new(layer, "GNIS")))?;
                stop.stop();
                Ok::<_, CommandError>(())
            },
            || published.set(true),
        );
        assert!(matches!(result, Err(CommandError::Cancelled)));
        assert!(!published.get());
        assert_eq!(project.revision, revision);
        assert_eq!(project.layer(layer).unwrap().name, "Manual blue");
        assert_eq!(history.undo_step_id(), undo);
        assert!(history.take_committed().is_empty());
        assert_eq!((run.publication_count(), job.publication_count()), (0, 0));
    }
    let (mut project, mut history, layer) = fixture();
    let alias = CommitControl::default();
    history.set_commit_control(Some(alias.clone()));
    history
        .transaction_for_with_job_publication(
            &mut project,
            "Acquire points",
            None,
            Some(&alias),
            |history, project| history.execute(project, Box::new(RenameLayer::new(layer, "GNIS"))),
            || (),
        )
        .unwrap();
    assert_eq!(alias.publication_count(), 1);
}
