//! #47 acceptance on the Tetons sample: a forced overlap between a pinned
//! river label and the pinned Jackson town label, with Towns locked. Skips
//! (and passes) when the pinned DEM window has not been fetched.
#[path = "../examples/support/tetons_map.rs"]
mod tetons_map;
use carto_session::{
    ChangeOrigin, InvokeRequest, LabelOverride, Outcome, PreparedInvocation, Session, TableQuery,
};
use serde_json::{Value, json};
fn invoke(
    s: &mut Session,
    control: &carto_session::AgentRunControl,
    id: &str,
    args: Value,
) -> Outcome {
    match s.prepare_agent_invocation(control, InvokeRequest::new(id, args)) {
        PreparedInvocation::Complete(result) => result.into_outcome(),
        PreparedInvocation::LabelPreview(work) => {
            match work.run().and_then(|done| s.finish_label_preview(done)) {
                Ok(preview) => carto_session::InvokeTransport::from(preview).into_outcome(),
                Err(error) => error.into_outcome(),
            }
        }
        PreparedInvocation::LabelOverlap(work) => {
            match work.run().and_then(|done| s.finish_label_overlap(done)) {
                Ok(report) => Outcome::Success {
                    revision: s.revision(),
                    result: serde_json::to_value(report).unwrap(),
                    summary: "Measured report".into(),
                },
                Err(error) => error.into_outcome(),
            }
        }
        PreparedInvocation::ProposalBegin(work) => {
            match work.run().and_then(|done| s.finish_proposal_begin(done)) {
                Ok(record) => Outcome::Success {
                    revision: s.revision(),
                    result: serde_json::to_value(record).unwrap(),
                    summary: "Proposal record".into(),
                },
                Err(error) => error.into_outcome(),
            }
        }
        _ => panic!("Unexpected split worker for {id}"),
    }
}
fn value(outcome: Outcome) -> Value {
    let Outcome::Success { result, .. } = outcome else {
        panic!("{}", outcome.to_json())
    };
    result
}
fn native_apply(s: &mut Session, id: &str) {
    let document = s.agent_document_control();
    let native = document.native_commit_control().unwrap();
    let ordering = document.native_history_control();
    let lease = ordering
        .begin_native_edit(document.incarnation_id())
        .unwrap();
    let prior = s.change_origin();
    s.set_change_origin(ChangeOrigin::Agent);
    let result = s
        .with_native_edit(&document, &native, |s| Ok(s.apply_proposal(id)))
        .unwrap()
        .unwrap();
    s.set_change_origin(prior);
    drop(lease);
    assert!(matches!(
        result,
        carto_session::ChangeSetOutcome::Committed(_)
    ));
}
fn model(s: &Session) -> Value {
    let mut model: Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
    model.as_object_mut().unwrap().remove("revision");
    model
}
fn feature(s: &Session, layer: &str, name: &str) -> i64 {
    s.query_table(
        layer,
        &TableQuery {
            filter: Some(format!("name = '{name}'")),
            ..TableQuery::default()
        },
    )
    .unwrap()
    .rows
    .first()
    .unwrap_or_else(|| panic!("{name} is missing"))
    .feature_id
}
fn layer(s: &Session, name: &str) -> String {
    s.list_layers()
        .into_iter()
        .find(|layer| layer.name == name)
        .unwrap()
        .id
}
/// The Tetons sample with the Snake River label pinned onto Jackson's.
fn forced_overlap() -> Option<(Session, String, String)> {
    let Some(mut s) = tetons_map::build().unwrap() else {
        eprintln!("{}", tetons_map::SKIP);
        return None;
    };
    let towns = layer(&s, "Towns");
    let rivers = layer(&s, "Rivers");
    // Jackson's label is pinned where the user dragged it; the river label is
    // then dragged onto it. Automatic labels never overlap pinned ones, so
    // both must be pinned for a collision to exist.
    let jackson = [-110.762432, 43.479932];
    let at = |position| LabelOverride {
        position: Some(position),
        ..LabelOverride::default()
    };
    s.set_label_override(&towns, feature(&s, &towns, "Jackson"), at(jackson))
        .unwrap();
    s.set_label_override(&rivers, feature(&s, &rivers, "Snake River"), at(jackson))
        .unwrap();
    s.set_layer_locked(&towns, true).unwrap();
    s.take_change_events();
    Some((s, towns, rivers))
}
fn preview(s: &mut Session, control: &carto_session::AgentRunControl) -> Value {
    value(invoke(
        s,
        control,
        "label.preview.render",
        json!({"width": tetons_map::WIDTH, "height": tetons_map::HEIGHT}),
    ))["preview"]
        .clone()
}
#[test]
fn label_overlap_tetons_fixes_forced_overlap_and_keeps_locked_towns_as_one_undo() {
    let Some((mut s, towns, rivers)) = forced_overlap() else {
        return;
    };
    let towns_before = s.label_overrides(&towns).unwrap();
    let constraints = s.constraints().to_vec();
    let before = model(&s);
    let revision = s.revision();
    let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let record = preview(&mut s, &control);
    let initial = record["collision_count"].as_u64().unwrap();
    assert!(initial >= 1, "the forced overlap is measured: {record}");
    let diagnostics = value(invoke(
        &mut s,
        &control,
        "label.placed.list",
        json!({"preview_id": record["preview_id"]}),
    ));
    let pairs = diagnostics["collisions"].as_array().unwrap();
    assert!(pairs.iter().any(|pair| {
        [&pair["a"], &pair["b"]]
            .iter()
            .any(|side| side["layer_id"] == rivers.as_str())
            && [&pair["a"], &pair["b"]]
                .iter()
                .any(|side| side["layer_id"] == towns.as_str())
    }));
    let report = value(invoke(
        &mut s,
        &control,
        "agent.proposal.begin_labels",
        json!({"operation_id": "tetons-repair", "preview_id": record["preview_id"],
            "layer_ids": [rivers]}),
    ));
    assert_eq!(report["state"], "proposal_ready", "{report}");
    let remaining = report["remaining_collisions"].as_u64().unwrap();
    assert!(remaining < initial);
    let steps = report["proposal"]["steps"].as_array().unwrap();
    assert!(!steps.is_empty());
    assert!(
        steps
            .iter()
            .all(|step| step["operation"] == "label.override.set"
                && step["arguments"]["layer_id"] == rivers.as_str())
    );
    assert_eq!(model(&s), before, "staged only");
    let comparison = s
        .preview_proposal(
            "tetons-repair",
            carto_session::ProposalPreviewOptions {
                width: tetons_map::WIDTH,
                height: tetons_map::HEIGHT,
                extent: None,
            },
        )
        .unwrap();
    assert_ne!(comparison.before_png, comparison.after_png);
    drop(comparison);
    native_apply(&mut s, "tetons-repair");
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Assistant: Reduce overlapping labels"));
    let after = model(&s);
    let fresh = preview(&mut s, &control);
    assert_eq!(fresh["collision_count"].as_u64().unwrap(), remaining);
    assert_eq!(s.label_overrides(&towns).unwrap(), towns_before);
    assert_eq!(s.constraints().to_vec(), constraints);
    assert!(
        s.list_layers()
            .iter()
            .any(|layer| layer.id == towns && layer.locked),
        "the Towns lock stays on"
    );
    s.undo().unwrap();
    assert_eq!(model(&s), before, "one Undo restores the overlap");
    s.redo().unwrap();
    assert_eq!(model(&s), after);
    eprintln!(
        "#47 Tetons: collision pairs {initial} -> {remaining}; {} step(s): {}",
        steps.len(),
        report["proposal"]["rationale"]
    );
}
#[test]
fn label_overlap_tetons_keep_my_labels_constraint_stages_nothing() {
    let Some((mut s, _towns, rivers)) = forced_overlap() else {
        return;
    };
    let record: carto_session::ConstraintRecord = serde_json::from_value(json!({"id":"",
        "kind":"preserve_manual_labels","text":"Keep my labels where I put them","value":null,
        "scope":{"document_id":s.document_id().to_string(),"layer_ids":[],"region":null,"stale_layer_ids":[]},
        "provenance":{"source":"user_explicit","event_id":1,"stated_at_revision":s.revision()},
        "lifetime":{"kind":"document","expires_at_revision":null},"active":true}))
    .unwrap();
    s.add_constraint(record).unwrap();
    let before = model(&s);
    let revision = s.revision();
    let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let preview = preview(&mut s, &control);
    let report = value(invoke(
        &mut s,
        &control,
        "agent.proposal.begin_labels",
        json!({"operation_id": "tetons-protected", "preview_id": preview["preview_id"],
            "layer_ids": [rivers]}),
    ));
    assert_eq!(report["state"], "unresolved", "{report}");
    assert_eq!(report["stop_reason"], "no_eligible_label");
    assert!(report["proposal"].is_null());
    assert!(s.proposal("tetons-protected").is_none());
    assert_eq!(model(&s), before);
    assert_eq!(s.revision(), revision);
}
