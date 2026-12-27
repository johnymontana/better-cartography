//! Synthetic fixtures through the real store, display list, renderer and
//! proposal machinery.
use super::*;
use crate::{ChangeSetOutcome, ChangeStep, InvokeRequest, PreparedInvocation, ProposalSpec};
use serde_json::{Value, json};
use std::sync::Mutex;

fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
/// A point layer of `count` features labelled "X", in a 0..100 × 0..75 view.
fn fixture(count: usize) -> (Session, tempfile::TempDir, String, Vec<i64>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("labels.geojson");
    let features: Vec<_> = (0..count)
        .map(|i| {
            json!({"type":"Feature","properties":{"name":format!("Label {i}")},
        "geometry":{"type":"Point","coordinates":[10.+i as f64*5.,20.]}})
        })
        .collect();
    std::fs::write(
        &path,
        json!({"type":"FeatureCollection","features":features}).to_string(),
    )
    .unwrap();
    let mut s = Session::new("Measured labels");
    s.set_crs("EPSG:4326").unwrap();
    let id = add_layer(&mut s, &path, "Layer A");
    s.set_view_extent(Bbox::new(0., 0., 100., 75.)).unwrap();
    let ids = feature_ids(&s, &id);
    s.take_change_events();
    (s, dir, id, ids)
}
fn add_layer(s: &mut Session, path: &std::path::Path, name: &str) -> String {
    let id = s.import_vector(path, Some(name)).unwrap().id;
    let mut style = serde_json::to_value(carto_core::VectorStyle::default_point()).unwrap();
    style["rules"][0]["symbol"]["layers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"label","text":"X","size":12}));
    s.set_style_json(&id, &style.to_string()).unwrap();
    id
}
fn feature_ids(s: &Session, id: &str) -> Vec<i64> {
    s.query_table(id, &crate::TableQuery::default())
        .unwrap()
        .rows
        .iter()
        .map(|r| r.feature_id)
        .collect()
}
/// A second layer B over the same two points.
fn second_layer(s: &mut Session, dir: &tempfile::TempDir) -> (String, Vec<i64>) {
    let id = add_layer(s, &dir.path().join("labels.geojson"), "Layer B");
    let ids = feature_ids(s, &id);
    s.take_change_events();
    (id, ids)
}
/// Pin a label where the user dragged it (a manual edit).
fn pin(s: &mut Session, layer: &str, feature: i64, at: [f64; 2]) {
    s.set_label_override(
        layer,
        feature,
        LabelOverride {
            position: Some(at),
            ..Default::default()
        },
    )
    .unwrap();
}
/// Pin `pairs` independent overlapping pairs of features on one layer.
fn pin_pairs(s: &mut Session, layer: &str, features: &[i64], pairs: usize) {
    for (index, feature) in features.iter().take(pairs * 2).enumerate() {
        let pair = index / 2;
        let at = [20. + (pair % 2) as f64 * 40., 20. + (pair / 2) as f64 * 30.];
        pin(s, layer, *feature, at);
    }
    s.take_change_events();
}
fn options() -> LabelPreviewOptions {
    LabelPreviewOptions {
        width: 640,
        height: 480,
        extent: None,
    }
}
fn preview(s: &mut Session) -> LabelPreviewRecord {
    let work = s.capture_label_preview(options()).unwrap();
    let completed = work.run().unwrap();
    s.finish_label_preview(completed).unwrap().record
}
fn request(layers: &[&str], record: &LabelPreviewRecord, key: &str) -> LabelOverlapRequest {
    LabelOverlapRequest {
        operation_id: key.into(),
        preview_id: record.preview_id.clone(),
        layer_ids: layers.iter().map(|l| l.to_string()).collect(),
        max_iterations: 3,
    }
}
fn repair(
    s: &mut Session,
    request: LabelOverlapRequest,
) -> Result<LabelOverlapReport, ProposalError> {
    let work = s.capture_label_overlap(request)?;
    let completed = work.run()?;
    s.finish_label_overlap(completed)
}
fn report(s: &mut Session, request: LabelOverlapRequest) -> LabelOverlapReport {
    repair(s, request).unwrap()
}
fn apply(s: &mut Session, key: &str) {
    drop(
        s.preview_proposal(
            key,
            crate::ProposalPreviewOptions {
                width: 640,
                height: 480,
                extent: None,
            },
        )
        .unwrap(),
    );
    assert!(matches!(
        s.apply_proposal(key).unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
}
fn model(s: &Session) -> Value {
    let mut v: Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("revision");
    v
}
fn constraint(s: &mut Session, kind: &str, layers: Vec<String>, region: Option<Bbox>) {
    let record=serde_json::from_value(json!({"id":"","kind":kind,"text":"Keep my labels where I put them","value":null,
        "scope":{"document_id":s.document_id().to_string(),"layer_ids":layers,"region":region,"stale_layer_ids":[]},
        "provenance":{"source":"user_explicit","event_id":1,"stated_at_revision":s.revision()},
        "lifetime":{"kind":"document","expires_at_revision":null},"active":true})).unwrap();
    s.add_constraint(record).unwrap();
}
fn step_targets(report: &LabelOverlapReport) -> Vec<(String, i64)> {
    report
        .proposal
        .as_ref()
        .map(|p| {
            p.steps
                .iter()
                .map(|step| {
                    assert_eq!(step.operation, "label.override.set");
                    (
                        step.arguments["layer_id"].as_str().unwrap().to_string(),
                        step.arguments["feature_id"].as_i64().unwrap(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}
fn is_denied(error: &ProposalError, code: &str) -> bool {
    matches!(error, ProposalError::Outcome(Outcome::Denied { reason_code, .. }) if reason_code == code)
}

#[test]
fn label_preview_is_revision_bound_and_leaves_history_unchanged() {
    let _serial = serial();
    let (mut s, _dir, id, ids) = fixture(4);
    pin_pairs(&mut s, &id, &ids, 2);
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let undo = s.undo_label().map(str::to_owned);
    let history = (s.history.undo_step_id(), s.history.redo_step_id());
    assert!(s.placed_labels().is_empty());
    let record = preview(&mut s);
    assert_eq!(record.revision, s.revision());
    assert_eq!(record.collision_count, 2, "two forced pairs");
    assert_eq!(record.placed_count, 4);
    assert_eq!(record.preserved_count, 0, "every pinned label is eligible");
    assert_eq!(record.png_sha256.len(), 64);
    let [a, b, c, d, e, f] = record.pixel_to_map;
    assert_eq!([b, c], [0., 0.]);
    assert!(a > 0. && d < 0.);
    assert_eq!([e, f], [record.extent.min_x, record.extent.max_y]);
    let diagnostics = s.label_placement_diagnostics(&record.preview_id).unwrap();
    assert_eq!(diagnostics.preview, record);
    assert_eq!(diagnostics.collisions.len(), 2);
    assert!(diagnostics.labels.iter().all(|label| label.layer_id == id));
    let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
        "label.placed.list",
        json!({"preview_id": record.preview_id}),
    )) else {
        panic!("diagnostics")
    };
    let decoded: LabelPlacementDiagnostics = serde_json::from_value(result).unwrap();
    assert_eq!(decoded, diagnostics);
    for args in [json!({}), json!({"preview_id": null})] {
        assert!(
            matches!(s.invoke(InvokeRequest::new("label.placed.list", args)), Outcome::Success { result, .. } if result == json!([])),
            "without preview_id the legacy last-canvas array"
        );
    }
    // The inline row returns the record only, never image bytes.
    let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
        "label.preview.render",
        json!({"width": 320, "height": 240}),
    )) else {
        panic!("inline preview")
    };
    assert_eq!(result.as_object().unwrap().len(), 1);
    assert_eq!(result["preview"]["collision_count"], 2);
    // A newer preview replaces the cached one.
    assert!(s.label_placement_diagnostics(&record.preview_id).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert_eq!(s.undo_label().map(str::to_owned), undo);
    assert_eq!(
        (s.history.undo_step_id(), s.history.redo_step_id()),
        history
    );
    assert!(s.take_change_events().is_empty());
    for (width, height) in [(0, 10), (10, 1025)] {
        assert!(
            s.capture_label_preview(LabelPreviewOptions {
                width,
                height,
                extent: None
            })
            .is_err()
        );
    }
}
#[test]
fn label_overlap_reduces_collisions_and_applies_as_one_undo_step() {
    let _serial = serial();
    let (mut s, _dir, id, ids) = fixture(2);
    pin_pairs(&mut s, &id, &ids, 1);
    let record = preview(&mut s);
    assert_eq!(record.collision_count, 1);
    let before = model(&s);
    let revision = s.revision();
    let history = (s.history.undo_step_id(), s.history.redo_step_id());
    let result = report(&mut s, request(&[&id], &record, "repair"));
    assert_eq!(result.state, LabelOverlapState::ProposalReady);
    assert_eq!(result.remaining_collisions, 0);
    assert_eq!(result.stop_reason, LabelOverlapStop::Resolved);
    assert_eq!(result.iterations.len(), 1);
    let proposal = result.proposal.clone().unwrap();
    assert_eq!(proposal.title, "Reduce overlapping labels");
    assert_eq!(proposal.state, crate::ProposalState::Previewing);
    assert!(
        proposal
            .rationale
            .starts_with("Measured collision pairs: 1 → 0.")
    );
    let targets = step_targets(&result);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].0, id);
    // Staged only: nothing changes until the user applies it.
    assert_eq!(model(&s), before);
    assert_eq!(s.revision(), revision);
    assert_eq!(
        (s.history.undo_step_id(), s.history.redo_step_id()),
        history
    );
    assert!(s.take_change_events().is_empty());
    apply(&mut s, "repair");
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Assistant: Reduce overlapping labels"));
    let after = model(&s);
    assert_ne!(after, before);
    let fresh = preview(&mut s);
    assert_eq!(fresh.collision_count, result.remaining_collisions);
    s.undo().unwrap();
    assert_eq!(model(&s), before, "one Undo restores the overlap");
    s.redo().unwrap();
    assert_eq!(model(&s), after);
}
#[test]
fn label_overlap_iteration_bound_is_three_candidate_renders() {
    let _serial = serial();
    let (mut s, _dir, id, ids) = fixture(8);
    pin_pairs(&mut s, &id, &ids, 4);
    let record = preview(&mut s);
    assert_eq!(record.collision_count, 4, "four independent pairs");
    let before = s.project_json().unwrap();
    let result = report(&mut s, request(&[&id], &record, "three-passes"));
    assert_eq!(result.iterations.len(), 3);
    assert_eq!(result.remaining_collisions, 1);
    assert_eq!(result.stop_reason, LabelOverlapStop::IterationBound);
    assert_eq!(result.state, LabelOverlapState::ProposalReady);
    for (index, step) in result.iterations.iter().enumerate() {
        assert_eq!(step.iteration, index as u8 + 1);
        assert_eq!(step.collisions_before, 4 - index as u32);
        assert_eq!(step.collisions_after, 3 - index as u32);
    }
    assert_eq!(step_targets(&result).len(), 3);
    assert_eq!(s.project_json().unwrap(), before);
    s.cancel_proposal("three-passes").unwrap();
    let mut one = request(&[&id], &record, "one-pass");
    one.max_iterations = 1;
    let result = report(&mut s, one);
    assert_eq!(result.iterations.len(), 1);
    assert_eq!(result.remaining_collisions, 3);
    assert_eq!(result.stop_reason, LabelOverlapStop::IterationBound);
    s.cancel_proposal("one-pass").unwrap();
    for bad in [0, 4] {
        let mut req = request(&[&id], &record, "bad-iterations");
        req.max_iterations = bad;
        assert!(s.capture_label_overlap(req).is_err());
    }
}
#[test]
fn label_overlap_stale_preview_is_refused() {
    let _serial = serial();
    // Any edit after the preview makes it stale.
    for edit in ["rename", "override", "undo"] {
        let (mut s, _dir, id, ids) = fixture(3);
        pin_pairs(&mut s, &id, &ids, 1);
        let record = preview(&mut s);
        match edit {
            "rename" => {
                s.rename_layer(&id, "Renamed").unwrap();
            }
            "override" => pin(&mut s, &id, ids[2], [80., 60.]),
            "undo" => {
                s.undo().unwrap();
            }
            _ => unreachable!(),
        }
        let error = repair(&mut s, request(&[&id], &record, "stale")).unwrap_err();
        assert!(
            matches!(error, ProposalError::Outcome(Outcome::StaleRevision { .. })),
            "{edit}"
        );
        assert!(matches!(
            s.label_placement_diagnostics(&record.preview_id),
            Err(ProposalError::Outcome(Outcome::StaleRevision { .. }))
        ));
        assert!(s.proposal("stale").is_none());
    }
    // An unknown preview.
    let (mut s, _dir, id, ids) = fixture(2);
    pin_pairs(&mut s, &id, &ids, 1);
    let mut record = preview(&mut s);
    record.preview_id = "not-a-preview".into();
    let error = repair(&mut s, request(&[&id], &record, "unknown")).unwrap_err();
    assert!(is_denied(&error, "label.preview_unavailable"));
    // The frozen fork re-renders the base; a different PNG (sources whose
    // bytes moved without a revision) refuses the repair and stages nothing.
    let (mut s, _dir, id, ids) = fixture(2);
    pin_pairs(&mut s, &id, &ids, 1);
    let record = preview(&mut s);
    let cached = s.label_visual.preview.as_mut().unwrap();
    Arc::get_mut(cached).unwrap().rendered.record.png_sha256 = "0".repeat(64);
    let before = model(&s);
    let error = repair(&mut s, request(&[&id], &record, "moved")).unwrap_err();
    let outcome = error.into_outcome().to_json();
    assert!(
        outcome.contains("validation_error") && outcome.contains("Preview source changed"),
        "{outcome}"
    );
    assert!(s.proposal("moved").is_none());
    assert_eq!(model(&s), before);
    // A worker held across an edit, Stop, Close or Replace never publishes.
    for boundary in ["revision", "stop", "close", "replace"] {
        let (mut s, _dir, id, ids) = fixture(2);
        pin_pairs(&mut s, &id, &ids, 1);
        let record = preview(&mut s);
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let args = serde_json::to_value(request(&[&id], &record, "held")).unwrap();
        let PreparedInvocation::LabelOverlap(work) = s.prepare_agent_invocation(
            &control,
            InvokeRequest::new("agent.proposal.begin_labels", args),
        ) else {
            panic!("controlled worker")
        };
        let completed = work.run().unwrap();
        match boundary {
            "revision" => {
                s.rename_layer(&id, "Manual wins").unwrap();
            }
            "stop" => {
                control.stop();
            }
            "close" => s.agent_document_control().invalidate(),
            "replace" => s.load_project_json(&s.project_json().unwrap()).unwrap(),
            _ => unreachable!(),
        }
        let before = s.project_json().unwrap();
        let history = (s.history.undo_step_id(), s.history.redo_step_id());
        assert!(s.finish_label_overlap(completed).is_err(), "{boundary}");
        assert!(s.proposal("held").is_none(), "{boundary}");
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(
            (s.history.undo_step_id(), s.history.redo_step_id()),
            history
        );
    }
}
#[test]
fn label_overlap_respects_locks_and_preserve_manual_labels() {
    let _serial = serial();
    for case in [
        "locked",
        "assistant-protected",
        "locked-ancestor",
        "document-constraint",
        "layer-constraint",
        "region",
    ] {
        let (mut s, dir, a, a_ids) = fixture(2);
        let (b, b_ids) = second_layer(&mut s, &dir);
        // A's and B's first labels overlap; A's second is pinned clear of both.
        pin(&mut s, &a, a_ids[0], [30., 30.]);
        pin(&mut s, &b, b_ids[0], [30., 30.]);
        pin(&mut s, &a, a_ids[1], [80., 60.]);
        match case {
            "locked" => {
                s.set_layer_locked(&a, true).unwrap();
            }
            "assistant-protected" => {
                s.set_layer_assistant_protected(&a, true).unwrap();
            }
            "locked-ancestor" => {
                let group = s.group_layers(&[a.as_str()], "Protected").unwrap();
                s.set_layer_locked(&group.id, true).unwrap();
            }
            "document-constraint" => constraint(&mut s, "preserve_manual_labels", vec![], None),
            "layer-constraint" => {
                constraint(&mut s, "preserve_manual_labels", vec![a.clone()], None)
            }
            "region" => constraint(
                &mut s,
                "restrict_region",
                vec![a.clone(), b.clone()],
                Some(Bbox::new(0., 0., 1., 1.)),
            ),
            _ => unreachable!(),
        }
        let a_before = s.label_overrides(&a).unwrap();
        let constraints = s.constraints().to_vec();
        let record = preview(&mut s);
        assert_eq!(record.collision_count, 1, "{case}");
        let result = report(&mut s, request(&[&a, &b], &record, "protect"));
        match case {
            "locked" | "assistant-protected" | "locked-ancestor" | "layer-constraint" => {
                assert_eq!(result.state, LabelOverlapState::ProposalReady, "{case}");
                assert_eq!(step_targets(&result), vec![(b.clone(), b_ids[0])], "{case}");
                apply(&mut s, "protect");
                assert_eq!(s.undo_label(), Some("Assistant: Reduce overlapping labels"));
            }
            _ => {
                assert_eq!(result.state, LabelOverlapState::Unresolved, "{case}");
                assert_eq!(result.stop_reason, LabelOverlapStop::NoEligibleLabel);
                assert!(result.proposal.is_none());
                assert!(s.proposal("protect").is_none());
            }
        }
        assert_eq!(s.label_overrides(&a).unwrap(), a_before, "{case}");
        assert_eq!(s.constraints().to_vec(), constraints, "{case}");
    }
    // A pinned label that does not collide is never touched.
    let (mut s, dir, a, a_ids) = fixture(2);
    let (b, b_ids) = second_layer(&mut s, &dir);
    pin(&mut s, &a, a_ids[0], [30., 30.]);
    pin(&mut s, &b, b_ids[0], [30., 30.]);
    pin(&mut s, &a, a_ids[1], [80., 60.]);
    let record = preview(&mut s);
    let result = report(&mut s, request(&[&a, &b], &record, "untouched"));
    assert_eq!(result.state, LabelOverlapState::ProposalReady);
    let targets = step_targets(&result);
    assert_eq!(targets.len(), 1);
    assert!(!targets.contains(&(a.clone(), a_ids[1])));
    // Only the requested layers are candidates.
    s.cancel_proposal("untouched").unwrap();
    let record = preview(&mut s);
    let result = report(&mut s, request(&[&b], &record, "only-b"));
    assert_eq!(step_targets(&result), vec![(b.clone(), b_ids[0])]);
}
#[test]
fn label_overlap_oscillation_and_no_improvement_stop() {
    let _serial = serial();
    let (mut s, _dir, id, ids) = fixture(2);
    pin_pairs(&mut s, &id, &ids, 1);
    let live = s.project_json().unwrap();
    let mut fork = s.fork_for_proposal(s.revision()).unwrap();
    let control = MapExportControl::preview().unwrap();
    let render = |session: &Session| {
        measurement::render(session, &options(), &control, "states", s.revision()).unwrap()
    };
    let key = LabelRef {
        layer_id: id.clone(),
        feature_id: ids[0],
    };
    let original = fork.before.overrides_of(&id).unwrap()[&ids[0]].clone();
    let a = render(&fork.before);
    let a_hash = a.record.png_sha256.clone();
    let mut values = BTreeMap::from([(key.clone(), original.clone())]);
    let mut search = search::SearchState::new(a, values.clone()).unwrap();
    let set = |fork: &mut ProposalSession, value: &LabelOverride| {
        let command = fork
            .after
            .prepare_label_override(&id, ids[0], value.clone())
            .unwrap();
        fork.after.execute_command(command).unwrap();
    };
    // B: moved clear of the other label, an improvement.
    let moved = LabelOverride {
        position: Some([70., 60.]),
        ..original.clone()
    };
    set(&mut fork, &moved);
    let b = render(&fork.after);
    let b_hash = b.record.png_sha256.clone();
    values.insert(key.clone(), moved);
    assert_eq!(
        search.consider(b, values.clone()).unwrap().1,
        search::Transition::Improved
    );
    // C: moved elsewhere, still clear: equal count is no improvement.
    let elsewhere = LabelOverride {
        position: Some([75., 65.]),
        ..original.clone()
    };
    set(&mut fork, &elsewhere);
    let c = render(&fork.after);
    assert_eq!(c.collisions.len(), search.best.collisions.len());
    assert_ne!(c.record.png_sha256, b_hash);
    values.insert(key.clone(), elsewhere);
    assert_eq!(
        search.consider(c, values.clone()).unwrap().1,
        search::Transition::NoImprovement
    );
    assert_eq!(search.best.record.png_sha256, b_hash, "best state kept");
    // Back to A: a repeated state is oscillation.
    set(&mut fork, &original);
    let returned = render(&fork.after);
    assert_eq!(returned.record.png_sha256, a_hash);
    values.insert(key, original);
    assert_eq!(
        search.consider(returned, values).unwrap().1,
        search::Transition::Oscillation
    );
    assert_eq!(search.best.record.png_sha256, b_hash, "best state kept");
    assert_eq!(s.project_json().unwrap(), live);
    // End to end: nothing colliding stops with no change.
    let (mut s, _dir, id, _) = fixture(2);
    let record = preview(&mut s);
    assert_eq!(record.collision_count, 0);
    let result = report(&mut s, request(&[&id], &record, "clear"));
    assert_eq!(result.state, LabelOverlapState::NoChange);
    assert_eq!(result.stop_reason, LabelOverlapStop::NoCollisions);
    assert!(result.iterations.is_empty() && result.proposal.is_none());
}
#[test]
fn label_overlap_reused_operation_id_is_refused() {
    let _serial = serial();
    let (mut s, _dir, id, ids) = fixture(2);
    pin_pairs(&mut s, &id, &ids, 1);
    let record = preview(&mut s);
    report(&mut s, request(&[&id], &record, "once"));
    s.cancel_proposal("once").unwrap();
    let record = preview(&mut s);
    let error = repair(&mut s, request(&[&id], &record, "once")).unwrap_err();
    assert_eq!(
        error.into_outcome().name(),
        "validation_error",
        "a reused operation ID is a validation problem"
    );
    for bad in ["", &"x".repeat(129)] {
        assert!(
            s.capture_label_overlap(request(&[&id], &record, bad))
                .is_err()
        );
    }
}
#[test]
fn label_overlap_refuses_while_a_proposal_is_previewing() {
    let _serial = serial();
    let (mut s, _dir, id, ids) = fixture(2);
    pin_pairs(&mut s, &id, &ids, 1);
    let record = preview(&mut s);
    s.begin_proposal(ProposalSpec {
        alternative_steps: None,
        operation_id: "unrelated".into(),
        title: "Unapplied opacity".into(),
        rationale: "Another pending proposal".into(),
        base_revision: s.revision(),
        steps: vec![ChangeStep {
            operation: "layer.opacity.set".into(),
            arguments: json!({"layer_id": id, "opacity": 0.8}),
        }],
    })
    .unwrap();
    let error = repair(&mut s, request(&[&id], &record, "pending")).unwrap_err();
    assert!(is_denied(&error, "label.proposal_pending"));
    assert!(s.proposal("pending").is_none());
}
#[test]
fn label_measurement_uses_real_glyphs_rotation_curves_repeats_and_edge_contact() {
    let _serial = serial();
    use carto_core::display_list::{DisplayList, Group, Item, Path, TextItem};
    let (s, _dir, id, ids) = fixture(1);
    let feature = carto_core::display_list::FeatureRef {
        layer: id.parse().unwrap(),
        feature_id: ids[0],
    };
    let mut text = TextItem::new("Actual glyphs", [60., 80.], 16., carto_core::Color::BLACK);
    text.feature = Some(feature);
    let straight = carto_render::text_quads(&text);
    assert!(!straight.is_empty());
    let a = [[0., 0.], [10., 0.], [10., 10.], [0., 10.]];
    let edge = [[10., 0.], [20., 0.], [20., 10.], [10., 10.]];
    assert!(!measurement::intersects(&a, &edge));
    assert!(measurement::intersects(&a, &a));
    text.path = Some(Path::polyline(&[[20., 20.], [80., 80.], [140., 20.]]));
    text.origin = [20., 0.];
    let curved = carto_render::text_quads(&text);
    assert!(!curved.is_empty());
    assert_ne!(straight, curved);
    let mut group = Group::named("labels");
    group.push(Item::Text(text.clone()));
    group.push(Item::Text(text));
    let list = DisplayList {
        root: {
            let mut root = Group::default();
            root.push(Item::Group(group));
            root
        },
        warnings: vec![],
    };
    let control = MapExportControl::preview().unwrap();
    let (labels, glyphs) = measurement::measure(&s, &list, &control).unwrap();
    let pairs = measurement::collisions(&labels, &glyphs, &control, [640., 480.]).unwrap();
    assert_eq!(pairs.len(), 1);
    assert_eq!(
        pairs[0].a, pairs[0].b,
        "repeated same-feature instances are reported, never individually mutable"
    );
    let mut bad = list;
    let Item::Group(g) = &mut bad.root.items[0] else {
        unreachable!()
    };
    if let Item::Text(t) = &mut g.items[0] {
        t.origin = [f32::INFINITY, 0.];
    }
    assert!(measurement::measure(&s, &bad, &control).is_err());
}

#[test]
fn first_nonblank_name_tracks_refresh_and_keeps_hand_edits_across_reopen() {
    use carto_core::display_list::LabelState;
    let _serial = serial();
    let (mut s, dir, id, ids) = fixture(3);
    s.add_column(&id, "abbr", Some("VARCHAR"), "'Éc.'").unwrap();
    s.add_column(&id, "local_name", Some("VARCHAR"), "'École'")
        .unwrap();
    let style = json!({"rules":[{"name":"Visitor names","symbol":{"layers":[
        {"type":"label","shield":"callout","text":{"sql":"coalesce(nullif(trim(name), ''), nullif(trim(abbr), ''), nullif(trim(local_name), ''))"}}
    ]}}]});
    s.set_style_json(&id, &style.to_string()).unwrap();
    let manual = LabelOverride {
        position: Some([40., 32.]),
        text: Some("山道".into()),
        ..Default::default()
    };
    s.set_label_override(&id, ids[0], manual.clone()).unwrap();
    s.set_label_override(
        &id,
        ids[1],
        LabelOverride {
            hidden: true,
            ..Default::default()
        },
    )
    .unwrap();
    let read = |s: &mut Session| {
        let preview = preview(s);
        let report = s
            .label_placement_diagnostics(&preview.preview_id)
            .unwrap()
            .placement;
        assert_eq!(report.total, 3);
        assert_eq!(report.hidden, 1);
        let row = |i: usize| {
            report
                .decisions
                .iter()
                .find(|r| r.feature_id == ids[i])
                .unwrap()
        };
        assert_eq!(row(0).text, "山道");
        assert_eq!(row(1).state, LabelState::Hidden);
        assert_eq!(s.overrides_of(&id).unwrap()[&ids[0]], manual);
        row(2).clone()
    };
    let before = read(&mut s);
    assert!(before.text.starts_with("Label "));
    s.set_column(&id, "name", "'   '").unwrap();
    assert_eq!(read(&mut s).text, "Éc.");
    s.set_column(&id, "abbr", "NULL").unwrap();
    assert_eq!(read(&mut s).text, "École");
    s.undo().unwrap();
    assert_eq!(read(&mut s).text, "Éc.");
    s.redo().unwrap();
    let package = dir.path().join("Visitor.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    let mut reopened = Session::open_package(&package).unwrap();
    let after = read(&mut reopened);
    assert_eq!(before.id, after.id);
    assert_eq!(after.text, "École");
    // This targeted fix neither alters the other hand edits nor bypasses a lock.
    let edit = || {
        InvokeRequest::new(
            "label.override.set",
            json!({"layer_id":id,"feature_id":after.feature_id,"override":{"position":[60.,30.]}}),
        )
    };
    reopened.set_layer_locked(&id, true).unwrap();
    assert!(!matches!(reopened.invoke(edit()), Outcome::Success { .. }));
    reopened.set_layer_locked(&id, false).unwrap();
    assert!(matches!(reopened.invoke(edit()), Outcome::Success { .. }));
    assert!(read(&mut reopened).overridden);
    reopened.undo().unwrap();
    assert_eq!(read(&mut reopened), after);
}

#[test]
fn proof_warns_about_clipped_map_labels_but_excludes_deliberate_hides() {
    let _serial = serial();
    let (mut s, _dir, id, ids) = fixture(2);
    let page = s
        .add_page(crate::PageSpec {
            name: None,
            size_pt: [500., 400.],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id;
    let frame=s.add_frame(&page.to_string(),serde_json::from_value(json!({
        "at_pt":[25.,25.],"size_pt":[400.,300.],"center":[12.,20.],"scale_denominator":30_000_000.
    })).unwrap()).unwrap().node.id;
    s.set_style_json(
        &id,
        &json!({"rules":[{"name":"Wide names","symbol":{"layers":[
            {"type":"label","text":"A very long visitor name that cannot fit","size":70}
        ]}}]})
        .to_string(),
    )
    .unwrap();
    let hide = |s: &mut Session, f| {
        s.set_label_override(
            &id,
            f,
            LabelOverride {
                hidden: true,
                ..Default::default()
            },
        )
        .unwrap()
    };
    hide(&mut s, ids[0]);
    let inspect = |s: &Session| {
        s.preflight_snapshot()
            .run(&crate::PreflightRequest {
                profile: crate::PreflightProfile::Proof,
                scope: crate::PreflightScope::Document,
                output_intent: None,
                effect_dpi: None,
                include_bleed: false,
            })
            .unwrap()
            .findings
            .into_iter()
            .filter(|r| r.code == crate::FindingCode::Label)
            .collect::<Vec<_>>()
    };
    let warnings = inspect(&s);
    assert_eq!(warnings.len(), 1);
    assert_eq!(
        warnings[0].target,
        crate::FindingTarget::Artwork {
            page_id: page,
            art_id: frame
        }
    );
    assert_eq!(warnings[0].evidence["clipped"], 1);
    assert_eq!(warnings[0].evidence["unplaced"], 0);
    hide(&mut s, ids[1]);
    assert!(inspect(&s).is_empty());
}
