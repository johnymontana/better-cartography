//! Conformance for `feature.override_conflict.list` and `.set_resolution` (#883):
//! each row's path through `invoke` does what the direct `Session` call
//! does, as one undo step, reads every argument it declares, and reports a
//! missing layer as `missing_target`, a locked layer as the unmet
//! `unlocked` prerequisite and a missing conflict or bad relink key at the
//! argument that holds it, without a change. The refresh that holds
//! overrides back is tested in `acquisition::refresh_tests`; here the
//! conflicts are written into the document directly.
use carto_core::feature_override::{
    FeatureOverrideConflict, FeatureOverrideConflictReason, FeatureScope,
};
use carto_core::{Color, FeatureOverride, LayerId};
use serde_json::{Value, json};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{FeatureOverrideResolution, PageSize, PageSpec, Session};

const SQUARES: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"code":"A"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[4,0],[4,4],[0,4],[0,0]]]}},
  {"type":"Feature","properties":{"code":"B"},"geometry":{"type":"Polygon","coordinates":[[[6,0],[10,0],[10,4],[6,4],[6,0]]]}}
]}"#;

fn held(scope: FeatureScope, key: &str) -> FeatureOverrideConflict {
    FeatureOverrideConflict {
        scope,
        key: key.into(),
        reason: FeatureOverrideConflictReason::Orphaned,
        from_release: "v1".into(),
        feature_override: FeatureOverride {
            fill: Some(Color::rgb(0xcc, 0, 0)),
            ..FeatureOverride::default()
        },
        kept: false,
    }
}

/// Two imported squares keyed by rowid, a page with a map frame, an
/// active override on rowid 1 and held-back overrides of rowid 7
/// (layer-wide) and 8 (in the frame): (session, directory, layer, frame).
fn session() -> Option<(Session, tempfile::TempDir, String, String)> {
    if let Err(e) = carto_data::Database::open_in_memory() {
        eprintln!("skipped: spatial extension unavailable ({e})");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("squares.geojson");
    std::fs::write(&path, SQUARES).unwrap();
    let mut s = Session::new("Conflicts");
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
    let id: LayerId = layer.parse().unwrap();
    let art = frame.parse().unwrap();
    let o = &mut s.project.layer_mut(id).unwrap().feature_overrides;
    o.set(FeatureScope::Layer, "1", Some(FeatureOverride::default()));
    o.push_conflict(held(FeatureScope::Layer, "7"));
    o.push_conflict(held(FeatureScope::Frame(art), "8"));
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
    args: Value,
    label: &str,
    direct: &dyn Fn(&mut Session) -> Value,
) {
    let operation = "feature.override_conflict.set_resolution";
    let before = state(s);
    let direct_result = direct(s);
    let after = state(s);
    assert_ne!(after, before, "{label}: the direct call changed nothing");
    assert_eq!(s.undo_label(), Some(label));
    s.undo().unwrap();
    assert_eq!(state(s), before, "{label}");
    let revision = s.revision();
    let result = successful(invoke_approved(s, InvokeRequest::new(operation, args)));
    assert_eq!(result, direct_result, "{label}: results differ");
    assert_eq!(s.revision(), revision + 1, "{label}: one commit");
    assert_eq!(s.undo_label(), Some(label));
    assert_eq!(
        state(s),
        after,
        "{label}: invoke and the direct call differ"
    );
    s.undo().unwrap();
    assert_eq!(state(s), before, "{label}: one undo step");
    s.redo().unwrap();
    assert_eq!(state(s), after, "{label}");
    s.undo().unwrap();
}

#[test]
fn feature_override_conflict_adapters_match_session_and_one_history_step() {
    let Some((mut s, _dir, layer, frame)) = session() else {
        return;
    };
    let direct = result_json(&s.feature_override_conflicts(&layer).unwrap()).unwrap();
    assert_eq!(direct["conflicts"].as_array().unwrap().len(), 2);
    assert_eq!(direct["conflicts"][1]["scope"], format!("frame:{frame}"));
    assert_eq!(direct["conflicts"][1]["frame_id"], frame.as_str());
    assert_eq!(direct["conflicts"][0]["reason"], "orphaned");
    let args = json!({"layer_id": layer});
    assert_inspect_matches(
        &mut s,
        "feature.override_conflict.list",
        args.clone(),
        direct,
    );
    assert_reads_every_argument(&mut s, "feature.override_conflict.list", args);
    // Keep, relink (in the frame) and reset.
    let l = layer.clone();
    assert_edit_matches(
        &mut s,
        json!({"layer_id": layer, "key": "7", "action": "keep"}),
        "Keep feature override",
        &move |s| {
            let edit = s
                .feature_override_resolve(&l, "7", None, FeatureOverrideResolution::Keep)
                .unwrap();
            assert!(edit.conflict.as_ref().unwrap().kept);
            result_json(&edit).unwrap()
        },
    );
    let args = json!({"layer_id": layer, "key": "8", "frame_id": frame, "action": "relink",
        "to": "0"});
    let (l, f) = (layer.clone(), frame.clone());
    assert_edit_matches(&mut s, args.clone(), "Relink feature override", &move |s| {
        let relink = FeatureOverrideResolution::Relink { to: "0".into() };
        let edit = s
            .feature_override_resolve(&l, "8", Some(&f), relink)
            .unwrap();
        assert_eq!(edit.conflict, None);
        assert!(edit.feature_override.as_ref().unwrap().fill.is_some());
        let list = s.feature_override_list(&l).unwrap();
        assert_eq!(list.overrides[1].scope, format!("frame:{f}"));
        assert_eq!(list.overrides[1].key, "0");
        assert_eq!(s.feature_override_conflicts(&l).unwrap().conflicts.len(), 1);
        result_json(&edit).unwrap()
    });
    assert_reads_every_argument(&mut s, "feature.override_conflict.set_resolution", args);
    s.undo().unwrap();
    let l = layer.clone();
    assert_edit_matches(
        &mut s,
        json!({"layer_id": layer, "key": "7", "action": "reset"}),
        "Reset feature override",
        &move |s| {
            let edit = s
                .feature_override_resolve(&l, "7", None, FeatureOverrideResolution::Reset)
                .unwrap();
            assert!(edit.changed && edit.conflict.is_none());
            result_json(&edit).unwrap()
        },
    );
    // Keeping a kept conflict changes nothing.
    s.feature_override_resolve(&layer, "7", None, FeatureOverrideResolution::Keep)
        .unwrap();
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new(
            "feature.override_conflict.set_resolution",
            json!({"layer_id": layer, "key": "7", "action": "keep"})
        )),
        Outcome::Unchanged { revision }
    );
}

#[test]
fn feature_override_conflict_rows_report_missing_conflicts_locks_and_bad_keys() {
    let Some((mut s, _dir, layer, frame)) = session() else {
        return;
    };
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    for (args, path, code) in [
        (
            json!({"layer_id": missing, "key": "7", "action": "keep"}),
            "/layer_id",
            "missing_target",
        ),
        (
            json!({"layer_id": layer, "key": "9", "action": "reset"}),
            "/key",
            "range",
        ),
        (
            json!({"layer_id": layer, "key": "7", "action": "relink", "to": "5"}),
            "/to",
            "range",
        ),
        (
            json!({"layer_id": layer, "key": "7", "action": "relink", "to": "A"}),
            "/to",
            "range",
        ),
        (
            json!({"layer_id": layer, "key": "7", "action": "relink", "to": "1"}),
            "/to",
            "conflict",
        ),
        (
            json!({"layer_id": layer, "key": "7", "action": "relink"}),
            "/to",
            "range",
        ),
        (
            json!({"layer_id": layer, "key": "7", "action": "reset", "to": "0"}),
            "/to",
            "range",
        ),
        (
            json!({"layer_id": layer, "key": "8", "frame_id": missing, "action": "reset"}),
            "/key",
            "range",
        ),
    ] {
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new("feature.override_conflict.set_resolution", args.clone()),
        );
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{args}: {}", outcome.to_json());
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            (path, code),
            "{args}: {}",
            errors[0].message
        );
    }
    assert_eq!(s.revision(), revision, "nothing was committed");
    assert_eq!(state(&s), before);
    // A relink in a deleted frame is refused; a reset of its conflict is
    // not.
    s.remove_art(&[&frame]).unwrap();
    let relink = FeatureOverrideResolution::Relink { to: "0".into() };
    assert!(
        s.feature_override_resolve(&layer, "8", Some(&frame), relink)
            .is_err()
    );
    assert!(
        s.feature_override_resolve(&layer, "8", Some(&frame), FeatureOverrideResolution::Reset)
            .unwrap()
            .changed
    );
    // A locked layer refuses a resolve, and its conflicts can be read.
    s.set_layer_locked(&layer, true).unwrap();
    let revision = s.revision();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new(
                "feature.override_conflict.set_resolution",
                json!({"layer_id": layer, "key": "7", "action": "reset"})
            )
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "feature.override_conflict.set_resolution".into(),
        }
    );
    assert_eq!(s.revision(), revision);
    successful(s.invoke(InvokeRequest::new(
        "feature.override_conflict.list",
        json!({"layer_id": layer}),
    )));
}
