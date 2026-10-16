//! Replacement keeps historical facts without retaining edit authority or
//! resources from another incarnation. These use real saved packages and SQL.
use super::*;
use crate::capabilities::conformance::session_with_layer;

fn spec(id: &str, operation: &str, arguments: Value) -> ChangeSetSpec {
    ChangeSetSpec {
        operation_id: id.into(),
        label: id.into(),
        expected_revision: None,
        reads: Vec::new(),
        steps: vec![ChangeStep {
            operation: operation.into(),
            arguments,
        }],
    }
}

fn fade(id: &str, layer: &str) -> ChangeSetSpec {
    spec(
        id,
        "layer.opacity.set",
        json!({"layer_id":layer,"opacity":0.5}),
    )
}

fn assert_replaced(outcome: ChangeSetOutcome, id: &str, state: ChangeSetState) {
    let ChangeSetOutcome::Conflict(record) = outcome else {
        panic!("{id} must report the replaced incarnation: {outcome:?}");
    };
    assert_eq!(record.operation_id, id);
    assert_eq!(record.state, state, "historical effects keep their state");
    assert_eq!(record.conflicts.len(), 1);
    assert_eq!(record.conflicts[0].kind, ConflictKind::DocumentReplaced);
}

#[test]
fn real_package_replacement_keeps_records_but_invalidates_every_old_state() {
    let (mut session, dir, layer) = session_with_layer();
    let package = dir.path().join("saved.bcarto");
    session.save_package(&package).unwrap();
    let document = session.document_id();
    session.begin_change_set(fade("committed", &layer)).unwrap();
    session.commit_change_set("committed").unwrap();
    session
        .begin_change_set(spec(
            "reverted",
            "layer.name.set",
            json!({"layer_id":layer,"name":"Agent"}),
        ))
        .unwrap();
    session.commit_change_set("reverted").unwrap();
    session.revert_change_set("reverted").unwrap();
    session.begin_change_set(fade("prepared", &layer)).unwrap();
    session.begin_change_set(fade("cancelled", &layer)).unwrap();
    session.cancel_change_set("cancelled").unwrap();
    let records = session.change_sets();
    let revision = session.revision();
    session
        .replace_document(Session::open_package(&package).unwrap())
        .unwrap();
    assert_eq!(session.document_id(), document);
    assert!(session.revision() > revision);
    assert!(!session.can_undo());
    assert!(!session.can_redo());
    assert_eq!(session.change_sets(), records);
    let project = session.project_json().unwrap();
    let expected_states = [
        ("committed", ChangeSetState::Committed),
        ("reverted", ChangeSetState::Reverted),
        ("prepared", ChangeSetState::Conflict),
        ("cancelled", ChangeSetState::Cancelled),
    ];
    for (id, state) in expected_states {
        assert_replaced(session.commit_change_set(id).unwrap(), id, state);
        assert_replaced(session.revert_change_set(id).unwrap(), id, state);
        assert_eq!(session.project_json().unwrap(), project);
        assert!(!session.can_undo());
        assert!(!session.can_redo());
        assert_eq!(
            session.change_set(id).unwrap().observed_revision,
            session.revision()
        );
    }
    // Repeated Begin remains a retry of the retained record, never fresh work.
    let retry = session.begin_change_set(fade("committed", &layer)).unwrap();
    assert_eq!(retry.state, ChangeSetState::Committed);
    assert_eq!(retry.conflicts[0].kind, ConflictKind::DocumentReplaced);
    assert_eq!(session.project_json().unwrap(), project);
    // New edits belong to the replacement's generation and remain undoable;
    // the old record cannot consume or compensate the fresh edit's history.
    session.begin_change_set(fade("fresh", &layer)).unwrap();
    session.commit_change_set("fresh").unwrap();
    assert_eq!(session.layer(&layer).unwrap().opacity, 0.5);
    assert_replaced(
        session.revert_change_set("committed").unwrap(),
        "committed",
        ChangeSetState::Committed,
    );
    assert_eq!(session.undo_label(), Some("fresh"));
    session.undo().unwrap();
    assert_eq!(session.layer(&layer).unwrap().opacity, 1.0);
    session.redo().unwrap();
    assert_eq!(session.layer(&layer).unwrap().opacity, 0.5);
}

#[test]
fn same_document_json_replacement_invalidates_even_already_reverted_records() {
    let (mut session, _dir, layer) = session_with_layer();
    let saved = session.project_json().unwrap();
    session.begin_change_set(fade("reverted", &layer)).unwrap();
    session.commit_change_set("reverted").unwrap();
    session.revert_change_set("reverted").unwrap();
    session.load_project_json(&saved).unwrap();
    let project = session.project_json().unwrap();
    assert_replaced(
        session.revert_change_set("reverted").unwrap(),
        "reverted",
        ChangeSetState::Reverted,
    );
    assert_eq!(session.project_json().unwrap(), project);
    assert!(!session.can_undo());
}

#[test]
fn replacement_retains_evicted_retry_keys_only_for_the_same_document() {
    for through_json in [false, true] {
        let (mut session, dir, layer) = session_with_layer();
        let package = dir.path().join("saved.bcarto");
        session.save_package(&package).unwrap();
        let saved = session.project_json().unwrap();
        session.begin_change_set(fade("evicted", &layer)).unwrap();
        session.commit_change_set("evicted").unwrap();
        for index in 0..LEDGER_CAPACITY {
            let id = format!("pending-{index}");
            session.begin_change_set(fade(&id, &layer)).unwrap();
        }
        assert!(session.change_set("evicted").is_none());
        if through_json {
            session.load_project_json(&saved).unwrap();
        } else {
            session
                .replace_document(Session::open_package(&package).unwrap())
                .unwrap();
        }
        let before = session.project_json().unwrap();
        let Err(ChangeSetError::Invalid(problems)) =
            session.begin_change_set(fade("evicted", &layer))
        else {
            panic!("same-document retry key was lost");
        };
        assert_eq!(problems[0].code, "operation_id_reused");
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.change_sets().len(), LEDGER_CAPACITY);

        let other = Session::new("Another document");
        if through_json {
            session
                .load_project_json(&other.project_json().unwrap())
                .unwrap();
        } else {
            session.replace_document(other).unwrap();
        }
        assert!(session.change_sets().is_empty(), "no foreign-map metadata");
        assert!(session.change_set("pending-0").is_none());
        assert!(
            session.changesets.evicted.is_empty(),
            "keys are document scoped"
        );
        // The old key is ordinary unused input in this other document.
        session
            .begin_change_set(spec(
                "evicted",
                "view.extent.set",
                json!({"extent":{"min_x":0.0,"min_y":0.0,"max_x":2.0,"max_y":2.0}}),
            ))
            .unwrap();
    }
}

#[test]
fn unknown_recorded_row_refuses_the_whole_compensation_without_effects() {
    let (mut session, _dir, layer) = session_with_layer();
    let extent = session.view_extent();
    let mut change = fade("future", &layer);
    change.steps.push(ChangeStep {
        operation: "view.extent.set".into(),
        arguments: json!({"extent":{"min_x":0.0,"min_y":0.0,"max_x":2.0,"max_y":2.0}}),
    });
    session.begin_change_set(change).unwrap();
    session.commit_change_set("future").unwrap();
    // Simulate a future step being admitted without registering its inverse.
    // The first step can prepare a real command; neither command may apply.
    session.changesets.entries[0].record.steps[1].operation = "future.row".into();
    let before = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let error = session.revert_change_set("future").unwrap_err();
    assert!(error.to_string().contains("no supported inverse"));
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.undo_label(), undo.as_deref());
    assert_eq!(
        session.change_set("future").unwrap().state,
        ChangeSetState::Committed
    );
    session.undo().unwrap();
    assert_eq!(session.layer(&layer).unwrap().opacity, 1.0);
    assert_eq!(session.view_extent(), extent);
}

#[test]
fn replacement_refusal_keeps_the_original_ledger_and_retry_keys() {
    let (mut session, dir, layer) = session_with_layer();
    let package = dir.path().join("saved.bcarto");
    session.save_package(&package).unwrap();
    let change = fade("retained", &layer);
    session.begin_change_set(change.clone()).unwrap();
    let records = session.change_sets();
    let project = session.project_json().unwrap();
    let crate::JobTicket::New(held) = session
        .register_job(crate::JobSpec::import(
            "data.raster.import",
            crate::JobRequest::default(),
        ))
        .unwrap()
    else {
        panic!("a fresh real registry job must be new");
    };
    assert!(matches!(
        session.replace_document(Session::open_package(&package).unwrap()),
        Err(SessionError::JobRefused { .. })
    ));
    assert_eq!(session.change_sets(), records);
    assert_eq!(session.begin_change_set(change).unwrap(), records[0]);
    assert_eq!(session.project_json().unwrap(), project);
    held.finish(Ok(()), Vec::new(), None).unwrap();
    assert!(matches!(
        session.commit_change_set("retained").unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
}

#[test]
fn close_at_final_replacement_gate_never_moves_the_original_ledger() {
    let (mut session, dir, layer) = session_with_layer();
    let package = dir.path().join("saved.bcarto");
    session.save_package(&package).unwrap();
    session.begin_change_set(fade("retained", &layer)).unwrap();
    let records = session.change_sets();
    let project = session.project_json().unwrap();
    let generation = session.changesets.generation;
    let old = session.agent_document_control();
    let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
    session.native_replacement_before_publication = Some(gate.clone());
    let replacement = Session::open_package(&package).unwrap();
    let worker = std::thread::spawn(move || {
        let result = session.replace_document(replacement);
        (session, result)
    });
    gate.wait();
    old.invalidate();
    gate.wait();
    let (session, result) = worker.join().unwrap();
    assert!(result.is_err());
    assert_eq!(session.changesets.generation, generation);
    assert_eq!(session.change_sets(), records);
    assert_eq!(session.project_json().unwrap(), project);
}

#[test]
fn replacement_keeps_column_record_metadata_but_releases_actual_old_sql_snapshots() {
    for through_json in [false, true] {
        let (mut session, dir, layer) = session_with_layer();
        let package = dir.path().join("saved.bcarto");
        session.save_package(&package).unwrap();
        let saved = session.project_json().unwrap();
        session
            .begin_change_set(spec(
                "column",
                "data.column.set",
                json!({"layer_id":layer,"name":"name","expression":"'agent'"}),
            ))
            .unwrap();
        let record = session
            .commit_change_set("column")
            .unwrap()
            .record()
            .clone();
        let snapshot = record.steps[0].column_snapshot.as_ref().unwrap();
        let old_database = session.database().unwrap().try_clone().unwrap();
        assert!(
            old_database
                .list_tables()
                .unwrap()
                .iter()
                .any(|table| &table.name == snapshot)
        );
        if through_json {
            session.load_project_json(&saved).unwrap();
        } else {
            session
                .replace_document(Session::open_package(&package).unwrap())
                .unwrap();
        }
        assert_eq!(session.change_set("column").unwrap(), &record);
        assert!(
            session.changesets.entries[0]
                .snapshots
                .iter()
                .all(Option::is_none)
        );
        assert!(
            !old_database
                .list_tables()
                .unwrap()
                .iter()
                .any(|table| &table.name == snapshot)
        );
        let before = session.project_json().unwrap();
        assert_replaced(
            session.revert_change_set("column").unwrap(),
            "column",
            ChangeSetState::Committed,
        );
        assert_eq!(session.project_json().unwrap(), before);
    }
}

#[test]
fn view_compensation_restores_exact_admitted_values_and_undo_redo() {
    let mut session = Session::new("View compensation");
    let original = Bbox::new(-123.125, -45.0625, 179.5, 80.25);
    let edited = Bbox::new(-22.75, 10.5, 90.125, 77.875);
    session.set_view_extent(original).unwrap();
    session
        .begin_change_set(spec("view", "view.extent.set", json!({"extent":edited})))
        .unwrap();
    let revision = session.revision();
    session.commit_change_set("view").unwrap();
    assert_eq!(session.view_extent(), edited);
    assert_eq!(session.revision(), revision + 1);
    assert!(matches!(
        session.revert_change_set("view").unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(session.view_extent(), original);
    assert_eq!(session.revision(), revision + 2);
    assert_eq!(session.undo_label(), Some("Revert view"));
    session.undo().unwrap();
    assert_eq!(session.view_extent(), edited);
    session.redo().unwrap();
    assert_eq!(session.view_extent(), original);

    // #633 removed the premise of #578's historical invalid-before case:
    // neither native setters nor current package loading can introduce it.
    let before = session.project_json().unwrap();
    for invalid in [
        Bbox::new(1.0, 0.0, 1.0, 2.0),
        Bbox::new(0.0, 2.0, 1.0, 1.0),
        Bbox::new(-1e308, 0.0, 1e308, 1.0),
    ] {
        assert!(session.set_view_extent(invalid).is_err());
        let mut project: Value = serde_json::from_str(&before).unwrap();
        project["view"]["extent"] = json!(invalid);
        assert!(session.load_project_json(&project.to_string()).is_err());
        assert!(matches!(
            session.begin_change_set(spec(
                "invalid",
                "view.extent.set",
                json!({"extent":invalid})
            )),
            Err(ChangeSetError::Invalid(_))
        ));
        assert_eq!(session.project_json().unwrap(), before);
    }
    assert_eq!(session.undo_label(), Some("Revert view"));
}
