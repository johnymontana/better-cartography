use super::tests::{fixture, options, proposal_test_guard, spec};
use super::*;
fn retry(s: &Session, replacement: &str) -> ProposalRetrySpec {
    ProposalRetrySpec {
        operation_id: "proposal-1".into(),
        replacement_operation_id: replacement.into(),
        base_revision: s.revision(),
        preview: options(),
    }
}
fn revert(s: &Session, id: &str, row_id: u32) -> ProposalRowRevertSpec {
    ProposalRowRevertSpec {
        operation_id: id.into(),
        proposal_operation_id: "proposal-1".into(),
        row_id,
        expected_revision: s.revision(),
    }
}
#[test]
fn proposal_validity_tracks_objects_dependencies_and_aba() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    s.begin_proposal(spec(&s, &id)).unwrap();
    assert_eq!(
        s.check_proposal("proposal-1").unwrap().validity,
        ProposalValidity::Current
    );
    s.rename_layer(&id, "Manual trail").unwrap();
    s.rename_layer(&id, "Trail").unwrap(); // Same value cannot erase an actual write.
    s.take_change_events();
    assert_eq!(
        s.check_proposal("proposal-1").unwrap().validity,
        ProposalValidity::OutOfDate
    );
    let before = s.project_json().unwrap();
    assert!(s.retry_proposal(retry(&s, "must-refuse")).is_err());
    assert!(s.apply_proposal("proposal-1").is_err());
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(
        s.proposal("proposal-1").unwrap().base_revision + 2,
        s.revision()
    );
}
#[test]
fn proposal_retry_renders_current_base_without_relabeling() {
    let _serial = proposal_test_guard();
    let (mut s, dir, id) = fixture();
    let other = s
        .import_vector(&dir.path().join("trail.geojson"), Some("Other"))
        .unwrap()
        .id;
    let original = s.begin_proposal(spec(&s, &id)).unwrap();
    s.set_layer_opacity(&other, 0.2).unwrap();
    let current = s.project_json().unwrap();
    let revision = s.revision();
    assert_eq!(
        s.check_proposal("proposal-1").unwrap().validity,
        ProposalValidity::RefreshRequired
    );
    let request = retry(&s, "current-comparison");
    let replacement = s.retry_proposal(request.clone()).unwrap();
    assert_ne!(replacement.operation_id, original.operation_id);
    assert_eq!(replacement.base_revision, revision);
    assert_eq!(
        s.proposal("proposal-1").unwrap().base_revision,
        original.base_revision
    );
    assert_eq!(
        s.proposal("proposal-1").unwrap().state,
        ProposalState::Discarded
    );
    assert_eq!(s.project_json().unwrap(), current);
    assert_eq!(s.retry_proposal(request.clone()).unwrap(), replacement);
    let mut changed = request;
    changed.preview.width += 1;
    assert!(s.retry_proposal(changed).is_err());
    let pixels = s.preview_proposal("current-comparison", options()).unwrap();
    assert_ne!(pixels.before_png, pixels.after_png);
    assert!(matches!(
        s.apply_proposal("current-comparison").unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(s.layer(&other).unwrap().opacity, 0.2);
    s.undo().unwrap();
    assert_eq!(s.layer(&other).unwrap().opacity, 0.2);
    drop((pixels, s)); // Release paired render grants before serial guard.
}
#[test]
fn proposal_retry_refuses_stopped_closed_changed_source_and_replaced_slot() {
    let _serial = proposal_test_guard();
    for boundary in ["stop", "close", "revision", "discard", "replacement"] {
        let (mut s, dir, id) = fixture();
        let other = s
            .import_vector(&dir.path().join("trail.geojson"), Some("Other"))
            .unwrap()
            .id;
        s.begin_proposal(spec(&s, &id)).unwrap();
        s.rename_layer(&other, "Unrelated").unwrap();
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let request = crate::InvokeRequest::new(
            "agent.proposal.retry",
            serde_json::to_value(retry(&s, "replacement")).unwrap(),
        );
        let crate::PreparedInvocation::ProposalRetry(work) =
            s.prepare_agent_invocation(&control, request)
        else {
            panic!("controlled split worker")
        };
        // A second reservation cannot create another concurrent replacement.
        assert!(s.capture_proposal_retry(retry(&s, "parallel")).is_err());
        let complete = work.run().unwrap();
        match boundary {
            "stop" => {
                control.stop();
            }
            "close" => s.agent_document_control().invalidate(),
            "revision" => {
                s.rename_layer(&other, "Later").unwrap();
            }
            "discard" => {
                s.cancel_proposal("proposal-1").unwrap();
            }
            "replacement" => {
                s.load_project_json(&s.project_json().unwrap()).unwrap();
            }
            _ => unreachable!(),
        }
        let before = s.project_json().unwrap();
        assert!(s.finish_proposal_retry(complete).is_err(), "{boundary}");
        assert_eq!(s.project_json().unwrap(), before);
        assert!(s.proposal("replacement").is_none());
        if ["stop", "revision"].contains(&boundary) {
            assert_eq!(
                s.proposal("proposal-1").unwrap().state,
                ProposalState::Previewing
            );
        }
        drop(s);
    }
}
#[test]
fn proposal_row_compensation_preserves_manual_edits_and_native_history() {
    let _serial = proposal_test_guard();
    let (mut s, _dir, id) = fixture();
    let mut request = spec(&s, &id);
    request.steps.push(ChangeStep {
        operation: "layer.opacity.set".into(),
        arguments: json!({"layer_id":id,"opacity":0.5}),
    });
    s.begin_proposal(request).unwrap();
    drop(s.preview_proposal("proposal-1", options()).unwrap());
    s.apply_proposal("proposal-1").unwrap();
    s.rename_layer(&id, "Manual name").unwrap();
    let status = s.check_proposal("proposal-1").unwrap();
    assert!(
        status
            .rows
            .iter()
            .all(|row| row.revert_state == ProposalRowRevertState::Available)
    );
    let original_style = status.rows[0].before.clone();
    let apply_revision = s.revision();
    let key = revert(&s, "revert-style", 0);
    assert!(matches!(
        s.revert_proposal_row(key.clone()).unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(s.revision(), apply_revision + 1);
    assert_eq!(s.layer(&id).unwrap().name, "Manual name");
    assert_eq!(s.layer(&id).unwrap().opacity, 0.5);
    assert_eq!(
        s.proposal_row_value(&s.proposal("proposal-1").unwrap().steps[0])
            .unwrap(),
        original_style
    );
    let status = s.check_proposal("proposal-1").unwrap();
    assert_eq!(status.rows[0].row_id, 0);
    assert_eq!(
        status.rows[0].revert_state,
        ProposalRowRevertState::Reverted
    );
    assert_eq!(
        status.rows[1].revert_state,
        ProposalRowRevertState::Available
    );
    assert!(matches!(
        s.revert_proposal_row(key).unwrap(),
        ChangeSetOutcome::AlreadyCommitted(_)
    ));
    assert_eq!(s.revision(), apply_revision + 1);
    assert_eq!(s.undo_label(), Some("Assistant: Revert proposal change"));
    s.undo().unwrap();
    assert_eq!(s.layer(&id).unwrap().name, "Manual name");
    assert_eq!(
        s.check_proposal("proposal-1").unwrap().rows[0].revert_state,
        ProposalRowRevertState::Conflict
    );
    s.redo().unwrap();
    assert_eq!(
        s.check_proposal("proposal-1").unwrap().rows[0].revert_state,
        ProposalRowRevertState::Reverted
    );
    // A disjoint row can still be compensated without rolling back this row.
    assert!(matches!(
        s.revert_proposal_row(revert(&s, "revert-opacity", 1))
            .unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(s.layer(&id).unwrap().name, "Manual name");
    assert_eq!(s.layer(&id).unwrap().opacity, 1.0);
}
#[test]
fn proposal_row_compensation_refuses_same_value_aba_unknown_history_and_foreign_receipts() {
    let _serial = proposal_test_guard();
    for boundary in ["aba", "undo_redo", "truncated", "external", "replaced"] {
        let (mut s, _dir, id) = fixture();
        let mut request = spec(&s, &id);
        request.steps = vec![ChangeStep {
            operation: "layer.opacity.set".into(),
            arguments: json!({"layer_id":id,"opacity":0.5}),
        }];
        s.begin_proposal(request).unwrap();
        drop(s.preview_proposal("proposal-1", options()).unwrap());
        s.apply_proposal("proposal-1").unwrap();
        match boundary {
            "aba" => {
                s.set_layer_opacity(&id, 0.3).unwrap();
                s.set_layer_opacity(&id, 0.5).unwrap();
            }
            "undo_redo" => {
                s.undo().unwrap();
                s.redo().unwrap();
            }
            "truncated" => {
                for i in 0..=carto_core::command::WRITE_JOURNAL_LIMIT {
                    s.rename_layer(&id, &format!("Name{i}")).unwrap();
                }
            }
            "external" => s.history.note_external_change(
                &mut s.project,
                "Unknown",
                carto_core::command::ChangeSet::whole_document(),
            ),
            "replaced" => {
                s.load_project_json(&s.project_json().unwrap()).unwrap();
            }
            _ => unreachable!(),
        }
        s.take_change_events();
        let before = s.project_json().unwrap();
        let undo = s.undo_label().map(str::to_owned);
        let result = s.revert_proposal_row(revert(&s, "refuse", 0));
        assert!(
            !matches!(result, Ok(ChangeSetOutcome::Committed(_))),
            "{boundary}"
        );
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(s.undo_label(), undo.as_deref());
        assert!(s.take_change_events().is_empty());
        drop(s);
    }
}

#[test]
fn proposal_bulk_label_inverse_is_atomic_and_later_label_writes_conflict() {
    let _serial = proposal_test_guard();
    for conflict in [false, true] {
        let (mut s, _dir, id) = fixture();
        for feature in [1, 10] {
            s.set_label_override(
                &id,
                feature,
                carto_core::project::LabelOverride {
                    text: Some(format!("Label {feature}")),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let mut request = spec(&s, &id);
        request.steps = vec![ChangeStep {
            operation: "label.layer_overrides.remove".into(),
            arguments: json!({"layer_id":id}),
        }];
        s.begin_proposal(request).unwrap();
        drop(s.preview_proposal("proposal-1", options()).unwrap());
        s.apply_proposal("proposal-1").unwrap();
        s.rename_layer(&id, "Manual name").unwrap();
        if conflict {
            s.set_label_override(
                &id,
                10,
                carto_core::project::LabelOverride {
                    text: Some("Later manual".into()),
                    ..Default::default()
                },
            )
            .unwrap();
            s.clear_label_override(&id, 10).unwrap(); // Empty again, but not untouched.
        }
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let result = s.revert_proposal_row(revert(&s, "bulk-row", 0)).unwrap();
        if conflict {
            assert!(matches!(result, ChangeSetOutcome::Conflict(_)));
            assert_eq!(s.project_json().unwrap(), before);
        } else {
            assert!(matches!(result, ChangeSetOutcome::Committed(_)));
            let overrides = s
                .project
                .layer(id.parse().unwrap())
                .unwrap()
                .kind
                .label_overrides()
                .unwrap();
            assert_eq!(overrides.len(), 2);
            assert_eq!(overrides[&10].text.as_deref(), Some("Label 10"));
            assert_eq!(s.layer(&id).unwrap().name, "Manual name");
            assert_eq!(s.revision(), revision + 1);
            s.undo().unwrap();
            assert!(
                s.project
                    .layer(id.parse().unwrap())
                    .unwrap()
                    .kind
                    .label_overrides()
                    .unwrap()
                    .is_empty()
            );
        }
        drop(s);
    }
}

#[test]
fn proposal_retry_holds_off_lock_work_and_final_stop_keeps_original_slot() {
    let _serial = proposal_test_guard();
    use std::sync::mpsc;
    let (mut s, dir, id) = fixture();
    let other = s
        .import_vector(&dir.path().join("trail.geojson"), Some("Other"))
        .unwrap()
        .id;
    s.begin_proposal(spec(&s, &id)).unwrap();
    s.rename_layer(&other, "Unrelated").unwrap();
    let (entered, reached) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    s.terrain_job_before_publication = Some(Arc::new(crate::jobs::TerrainJobPublicationGate {
        entered,
        release: Mutex::new(resume),
    }));
    let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let crate::PreparedInvocation::ProposalRetry(work) = s.prepare_agent_invocation(
        &control,
        crate::InvokeRequest::new(
            "agent.proposal.retry",
            serde_json::to_value(retry(&s, "held-replacement")).unwrap(),
        ),
    ) else {
        panic!("split worker")
    };
    let worker = std::thread::spawn(move || work.run());
    reached
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("actual copy/stage/render reaches held worker boundary");
    let before = s.project_json().unwrap(); // Session remains usable, no open History.
    assert!(!s.history.is_open());
    control.stop();
    release.send(()).unwrap();
    let complete = worker.join().unwrap().unwrap();
    assert!(s.finish_proposal_retry(complete).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(
        s.proposal("proposal-1").unwrap().state,
        ProposalState::Previewing
    );
    assert!(s.proposal("held-replacement").is_none());
    assert!(
        !s.proposals
            .retry_busy
            .load(std::sync::atomic::Ordering::Acquire)
    );
}

#[test]
fn proposal_changed_constraints_refuse_status_retry_and_row_compensation() {
    let _serial = proposal_test_guard();
    for applied in [false, true] {
        let (mut s, _dir, id) = fixture();
        s.begin_proposal(spec(&s, &id)).unwrap();
        if applied {
            drop(s.preview_proposal("proposal-1", options()).unwrap());
            s.apply_proposal("proposal-1").unwrap();
        }
        let constraint = serde_json::from_value(json!({"id":"","kind":"restrict_region","text":"Keep edits inside region","value":null,"scope":{"document_id":s.document_id().to_string(),"layer_ids":[id],"region":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},"stale_layer_ids":[]},"provenance":{"source":"user_explicit","event_id":1,"stated_at_revision":s.revision()},"lifetime":{"kind":"document","expires_at_revision":null},"active":true})).unwrap();
        s.add_constraint(constraint).unwrap();
        let before = s.project_json().unwrap();
        let status = s.check_proposal("proposal-1").unwrap();
        if applied {
            assert_eq!(
                status.rows[0].revert_state,
                ProposalRowRevertState::Conflict
            );
            assert!(matches!(
                s.revert_proposal_row(revert(&s, "constraint-refusal", 0))
                    .unwrap(),
                ChangeSetOutcome::Conflict(_)
            ));
        } else {
            assert_eq!(status.validity, ProposalValidity::OutOfDate);
            assert!(s.retry_proposal(retry(&s, "constraint-refusal")).is_err());
        }
        assert_eq!(s.project_json().unwrap(), before);
        drop(s);
    }
}
