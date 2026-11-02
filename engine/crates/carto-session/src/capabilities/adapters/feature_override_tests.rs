//! Conformance for the `feature.override.*` adapters (#876): each row's
//! path through `invoke` does what the direct `Session` call does, as one
//! undo step, reads every argument it declares, and reports a missing layer
//! or frame as `missing_target`, a locked layer as the unmet `unlocked`
//! prerequisite and a bad key or offset at the argument that holds it,
//! without a change.
use serde_json::{Value, json};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{
    Color, FeatureOverrideField, FeatureOverridePatch, PageSize, PageSpec, Session, SessionError,
};

const SQUARES: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"code":"A"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[4,0],[4,4],[0,4],[0,0]]]}},
  {"type":"Feature","properties":{"code":"B"},"geometry":{"type":"Polygon","coordinates":[[[6,0],[10,0],[10,4],[6,4],[6,0]]]}}
]}"#;

/// A session with two imported squares (keyed by rowid) and a page with a
/// map frame: (session, its directory, layer id, frame id).
fn session() -> Option<(Session, tempfile::TempDir, String, String)> {
    if let Err(e) = carto_data::Database::open_in_memory() {
        eprintln!("skipped: spatial extension unavailable ({e})");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("squares.geojson");
    std::fs::write(&path, SQUARES).unwrap();
    let mut s = Session::new("Overrides");
    let layer = s.import_vector(&path, None).unwrap().id;
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let spec = serde_json::from_value(json!({"at_pt": [20.0, 20.0], "size_pt": [288.0, 216.0],
        "center": [500000.0, 200000.0], "scale_denominator": 50000000.0}))
    .unwrap();
    let frame = s.add_frame(&page, spec).unwrap().node.id.to_string();
    s.take_change_events();
    Some((s, dir, layer, frame))
}

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// The edit `direct` makes, made through `invoke` instead: the same state
/// after, the same undo label, one undo step and one revision.
fn assert_edit_matches(
    s: &mut Session,
    operation: &str,
    args: Value,
    label: &str,
    direct: &dyn Fn(&mut Session) -> Value,
) {
    let before = state(s);
    let direct_result = direct(s);
    let after = state(s);
    assert_ne!(
        after, before,
        "{operation}: the direct call changed nothing"
    );
    assert_eq!(s.undo_label(), Some(label), "{operation}");
    s.undo().unwrap();
    assert_eq!(state(s), before, "{operation}");
    let revision = s.revision();
    let result = successful(invoke_approved(s, InvokeRequest::new(operation, args)));
    assert_eq!(result, direct_result, "{operation}: results differ");
    assert_eq!(s.revision(), revision + 1, "{operation}: one commit");
    assert_eq!(s.undo_label(), Some(label), "{operation}");
    assert_eq!(
        state(s),
        after,
        "{operation}: invoke and the direct call differ"
    );
    s.undo().unwrap();
    assert_eq!(state(s), before, "{operation}: one undo step");
    s.redo().unwrap();
    assert_eq!(state(s), after, "{operation}");
}

#[test]
fn feature_override_get_matches_session() {
    let Some((mut s, _dir, layer, frame)) = session() else {
        return;
    };
    s.feature_override_set(
        &layer,
        "1",
        Some(&frame),
        FeatureOverridePatch {
            hidden: Some(true),
            ..FeatureOverridePatch::default()
        },
    )
    .unwrap();
    s.take_change_events();
    let direct = result_json(&s.feature_override_get(&layer, "1", Some(&frame)).unwrap()).unwrap();
    assert_eq!(
        direct["fields"]["hidden"],
        json!({"value": true, "origin": "frame"})
    );
    assert_eq!(direct["fields"]["fill"]["origin"], "rule");
    let args = json!({"layer_id": layer, "key": "1", "frame_id": frame});
    assert_inspect_matches(&mut s, "feature.override.get", args.clone(), direct);
    assert_reads_every_argument(&mut s, "feature.override.get", args);
}

#[test]
fn feature_override_list_matches_session() {
    let Some((mut s, _dir, layer, _frame)) = session() else {
        return;
    };
    s.feature_override_set(
        &layer,
        "0",
        None,
        FeatureOverridePatch {
            stroke: Some(Color::BLACK),
            ..FeatureOverridePatch::default()
        },
    )
    .unwrap();
    s.take_change_events();
    let direct = result_json(&s.feature_override_list(&layer).unwrap()).unwrap();
    assert_eq!(
        direct["overrides"][0]["override"],
        json!({"stroke": "#000000"})
    );
    let args = json!({"layer_id": layer});
    assert_inspect_matches(&mut s, "feature.override.list", args.clone(), direct);
    assert_reads_every_argument(&mut s, "feature.override.list", args);
}

#[test]
fn feature_override_adapters_match_session_and_one_history_step() {
    let Some((mut s, _dir, layer, frame)) = session() else {
        return;
    };
    let args = json!({"layer_id": layer, "key": "0", "frame_id": frame,
        "fill": "#cc0000", "stroke": "#0000ff", "hidden": false, "offset_pt": [3.0, -2.0],
        "clear": []});
    let (l, f) = (layer.clone(), frame.clone());
    assert_edit_matches(
        &mut s,
        "feature.override.set",
        args.clone(),
        "Override feature",
        &move |s| {
            let patch = FeatureOverridePatch {
                fill: Some(Color::rgb(0xcc, 0, 0)),
                stroke: Some(Color::rgb(0, 0, 0xff)),
                hidden: Some(false),
                offset_pt: Some([3.0, -2.0]),
                clear: Vec::<FeatureOverrideField>::new(),
            };
            result_json(&s.feature_override_set(&l, "0", Some(&f), patch).unwrap()).unwrap()
        },
    );
    assert_reads_every_argument(&mut s, "feature.override.set", args.clone());
    // The same edit again changes nothing.
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new("feature.override.set", args)),
        Outcome::Unchanged { revision }
    );
    // Clearing a field through `clear`.
    let cleared = successful(s.invoke(InvokeRequest::new(
        "feature.override.set",
        json!({"layer_id": layer, "key": "0", "frame_id": frame, "clear": ["offset_pt"]}),
    )));
    assert!(cleared["override"].get("offset_pt").is_none(), "{cleared}");
    s.undo().unwrap();
    // Remove.
    let args = json!({"layer_id": layer, "key": "0", "frame_id": frame});
    let (l, f) = (layer.clone(), frame.clone());
    assert_edit_matches(
        &mut s,
        "feature.override.remove",
        args.clone(),
        "Reset feature",
        &move |s| result_json(&s.feature_override_remove(&l, "0", Some(&f)).unwrap()).unwrap(),
    );
    assert_reads_every_argument(&mut s, "feature.override.remove", args.clone());
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new("feature.override.remove", args)),
        Outcome::Unchanged { revision }
    );
}

#[test]
fn feature_override_rows_report_missing_targets_locks_and_bad_keys() {
    let Some((mut s, _dir, layer, _frame)) = session() else {
        return;
    };
    let missing = "00000000-0000-0000-0000-000000000000";
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "feature.override.set",
            json!({"layer_id": missing, "key": "0", "fill": "#ff0000"}),
            "/layer_id",
            "missing_target",
        ),
        (
            "feature.override.get",
            json!({"layer_id": layer, "key": "0", "frame_id": missing}),
            "/frame_id",
            "missing_target",
        ),
        (
            "feature.override.set",
            json!({"layer_id": layer, "key": "9", "fill": "#ff0000"}),
            "/key",
            "range",
        ),
        (
            "feature.override.set",
            json!({"layer_id": layer, "key": "Italy", "fill": "#ff0000"}),
            "/key",
            "range",
        ),
        (
            "feature.override.set",
            json!({"layer_id": layer, "key": "0", "offset_pt": [1.0, 1e9]}),
            "/offset_pt",
            "range",
        ),
        (
            "feature.override.set",
            json!({"layer_id": layer, "key": "0", "fill": "#ff0000", "clear": ["fill"]}),
            "/clear",
            "range",
        ),
        (
            "feature.override.remove",
            json!({"layer_id": layer, "key": ""}),
            "/key",
            "range",
        ),
    ] {
        let outcome = invoke_approved(&mut s, InvokeRequest::new(operation, args));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{operation}: {}", outcome.to_json());
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            (path, code),
            "{operation}: {}",
            errors[0].message
        );
    }
    assert_eq!(s.revision(), revision, "nothing was committed");
    // A locked layer refuses every edit, and its overrides can be read.
    s.set_layer_locked(&layer, true).unwrap();
    let revision = s.revision();
    for (operation, args) in [
        (
            "feature.override.set",
            json!({"layer_id": layer, "key": "0", "fill": "#ff0000"}),
        ),
        (
            "feature.override.remove",
            json!({"layer_id": layer, "key": "0"}),
        ),
    ] {
        assert_eq!(
            invoke_approved(&mut s, InvokeRequest::new(operation, args)),
            Outcome::Denied {
                diagnostic: None,
                reason_code: "prerequisite.unlocked".into(),
                scope: operation.into(),
            },
            "{operation}"
        );
    }
    assert_eq!(s.revision(), revision);
    successful(s.invoke(InvokeRequest::new(
        "feature.override.list",
        json!({"layer_id": layer}),
    )));
}

/// A live `restrict_region` constraint on the layer refuses the agent's
/// `feature.override.set` and `.remove` (through `invoke` as the
/// `policy.constraint` denial, from the session call as
/// `SessionError::Constraint`) with nothing changed, while the user's own
/// edits through `Session` still go through with ordinary Undo.
#[test]
fn a_region_constraint_refuses_the_agents_feature_overrides_only() {
    let Some((mut s, _dir, layer, _frame)) = session() else {
        return;
    };
    s.feature_override_set(
        &layer,
        "1",
        None,
        FeatureOverridePatch {
            fill: Some(Color::rgb(0, 0, 0xff)),
            ..FeatureOverridePatch::default()
        },
    )
    .unwrap();
    let record = serde_json::from_value(json!({"id":"", "kind":"restrict_region",
        "text":"Only touch the west", "scope":{"document_id":s.document_id().to_string(),
        "layer_ids":[layer], "region":{"min_x":-1.0,"min_y":-1.0,"max_x":1.0,"max_y":1.0}},
        "provenance":{"source":"user_explicit", "event_id":1},
        "lifetime":{"kind":"until_revoked"}, "active":true}))
    .unwrap();
    s.add_constraint(record).unwrap();
    let before = state(&s);
    let revision = s.revision();
    for (operation, args) in [
        (
            "feature.override.set",
            json!({"layer_id": layer, "key": "0", "fill": "#ff0000"}),
        ),
        (
            "feature.override.remove",
            json!({"layer_id": layer, "key": "1"}),
        ),
    ] {
        let outcome = invoke_approved(&mut s, InvokeRequest::new(operation, args.clone()));
        let Outcome::Denied { reason_code, .. } = &outcome else {
            panic!("{operation}: {}", outcome.to_json());
        };
        assert_eq!(reason_code, "policy.constraint", "{operation}");
    }
    // The session call the rows make, as the agent's.
    let staged = s.feature_override_set_for(
        &layer,
        "0",
        None,
        FeatureOverridePatch {
            fill: Some(Color::rgb(0xff, 0, 0)),
            ..FeatureOverridePatch::default()
        },
        crate::constraint_edits::EditIntent::Capability,
    );
    assert!(
        matches!(staged, Err(SessionError::Constraint(_))),
        "{staged:?}"
    );
    let staged = s.feature_override_remove_for(
        &layer,
        "1",
        None,
        crate::constraint_edits::EditIntent::Capability,
    );
    assert!(
        matches!(staged, Err(SessionError::Constraint(_))),
        "{staged:?}"
    );
    assert_eq!(state(&s), before);
    assert_eq!(s.revision(), revision);
    // The user's own edits are not the agent's.
    let edit = s.feature_override_set(
        &layer,
        "0",
        None,
        FeatureOverridePatch {
            fill: Some(Color::rgb(0xff, 0, 0)),
            ..FeatureOverridePatch::default()
        },
    );
    assert!(edit.unwrap().changed);
    assert!(
        s.feature_override_remove(&layer, "1", None)
            .unwrap()
            .changed
    );
    assert_eq!(s.revision(), revision + 2);
}

#[test]
fn controlled_geometry_inspect_edit_reset_and_stale_guard() {
    let Some((mut s, _dir, layer, frame)) = session() else {
        return;
    };
    let inspect = s.feature_geometry_get(&layer, "0", Some(&frame)).unwrap();
    let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let mut args = json!({"layer_id":layer,"frame_id":frame,"key":"0"});
    assert_inspect_matches(
        &mut s,
        "feature.override_geometry.get",
        args.clone(),
        result_json(&inspect).unwrap(),
    );
    args["document_id"] = inspect.document_id.into();
    args["expected_revision"] = inspect.revision.into();
    args["base_hash"] = inspect.base_hash.into();
    args["path"] = json!({"type":"Polygon","coordinates":[[[1.,1.],[4.,1.],[4.,4.],[1.,1.]]]});
    let edit = |args: Value| InvokeRequest::new("feature.override_geometry.set", args);
    let mut invalid = args.clone();
    invalid["path"]["coordinates"][0][1] = json!([4., 1., 2.]);
    let before = s.revision();
    assert!(!s.invoke_agent_controlled(&control, edit(invalid)).is_ok());
    assert_eq!(s.revision(), before);
    let applied = s.invoke_agent_controlled(&control, edit(args.clone()));
    assert!(applied.is_ok(), "{applied:?}");
    assert_eq!(s.revision(), before + 1);
    assert!(
        !s.invoke_agent_controlled(&control, edit(args.clone()))
            .is_ok()
    );
    args.as_object_mut().unwrap().remove("path");
    args["expected_revision"] = s.revision().into();
    let reset = s.invoke_agent_controlled(
        &control,
        InvokeRequest::new("feature.override_geometry.remove", args.clone()),
    );
    assert!(reset.is_ok(), "{reset:?}");
    assert!(
        s.feature_geometry_get(&layer, "0", Some(&frame))
            .unwrap()
            .representation
            .is_none()
    );
    s.undo().unwrap();
    assert!(
        s.feature_geometry_get(&layer, "0", Some(&frame))
            .unwrap()
            .representation
            .is_some()
    );
    args["expected_revision"] = s.revision().into();
    let revision = s.revision();
    control.stop();
    assert!(matches!(
        s.invoke_agent_controlled(
            &control,
            InvokeRequest::new("feature.override_geometry.remove", args)
        ),
        Outcome::Cancelled { .. }
    ));
    assert_eq!(s.revision(), revision);
}

#[test]
fn controlled_anchor_edits_are_guarded_and_undoable() {
    let Some((mut s, _dir, layer, _frame)) = session() else {
        return;
    };
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(carto_core::Bbox::new(0., 0., 10., 10.))
        .unwrap();
    s.take_change_events(); // discard setup changes before proving inspection is read-only
    let surface = json!({"type":"map","width":100,"height":100});
    let query = json!({"surface":surface,"selector":{"type":"feature","layer_id":layer,"key":"0"}});
    let result = s
        .feature_anchor_inspect(serde_json::from_value(query.clone()).unwrap())
        .unwrap()
        .unwrap();
    assert_inspect_matches(
        &mut s,
        "feature.anchor.get",
        json!({"request":query}),
        json!({"selection":result}),
    );
    let old = state(&s);
    let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let edit = |action| {
        InvokeRequest::new(
            "feature.anchor.set",
            json!({
                "layer_id":layer, "key":"0", "surface":surface, "document_id":result.geometry.document_id,
                "expected_revision":result.geometry.revision, "base_hash":result.geometry.base_hash, "action":action
            }),
        )
    };
    assert!(
        !s.invoke_agent_controlled(
            &control,
            edit(json!({"type":"move","vertex":99,"point":[10,85],"snap_radius":0}))
        )
        .is_ok()
    );
    assert_eq!(s.revision(), result.geometry.revision);
    let valid = json!({"type":"move","vertex":0,"point":[10,85],"snap_radius":0});
    let outcome = s.invoke_agent_controlled(&control, edit(valid.clone()));
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(s.revision(), result.geometry.revision + 1);
    assert!(!s.invoke_agent_controlled(&control, edit(valid)).is_ok());
    s.undo().unwrap();
    assert_eq!(state(&s), old);
}
