//! Conformance of the `label.*` rows and `view.feature.query` (#327).

use serde_json::{Value, json};

use crate::capabilities::adapters::style::tests::{
    STALE, invoke, overrides, problems, session_with_complex_styles,
};
use crate::capabilities::conformance::{assert_inspect_matches, assert_reads_every_argument};
use crate::capabilities::registry::result_json;
use crate::invoke::Outcome;
use crate::{LabelOverride, Session};

fn listed(s: &Session, id: &str) -> Value {
    Value::Array(
        s.label_overrides(id)
            .unwrap()
            .iter()
            .map(|(f, o)| json!({"feature_id": f, "override": result_json(o).unwrap()}))
            .collect(),
    )
}

/// A layer whose first rule is a marker and a 9 pt label with SQL text,
/// as the Tetons sample's Towns layer is styled (#731).
fn session_with_labels() -> (Session, tempfile::TempDir, String) {
    let (mut s, dir, layer) = crate::capabilities::conformance::session_with_layer();
    s.set_style_json(
        &layer,
        r##"{"rules":[{"name":"towns","symbol":{"layers":[
            {"type":"marker","shape":"circle","size":4,"fill":"#333333"},
            {"type":"label","text":{"sql":"name"},"size":9,"color":"#222222"}]}}]}"##,
    )
    .unwrap();
    s.take_change_events();
    (s, dir, layer)
}

#[test]
fn label_simple_get_matches_session() {
    let (mut s, _dir, layer) = session_with_labels();
    let direct = result_json(&s.simple_label(&layer).unwrap()).unwrap();
    assert_eq!(
        direct,
        json!({"size": 9.0, "color": "#222222", "halo_width": null})
    );
    assert_inspect_matches(
        &mut s,
        "label.simple.get",
        json!({"layer_id": layer}),
        direct,
    );
    assert_reads_every_argument(&mut s, "label.simple.get", json!({"layer_id": layer}));
    // The complex fixture's first rule has no label layer: null.
    let (mut c, _dir, a, _) = session_with_complex_styles();
    assert!(c.simple_label(&a).unwrap().is_none());
    assert_inspect_matches(
        &mut c,
        "label.simple.get",
        json!({"layer_id": a}),
        Value::Null,
    );
}

#[test]
fn label_simple_set_matches_session_and_undoes() {
    let (mut s, _dir, layer) = session_with_labels();
    let (mut direct, _dir2, other) = session_with_labels();
    let before = s.style_json(&layer).unwrap();
    let start = s.revision();
    let args = json!({"layer_id": layer, "size": 12});
    let Outcome::Success { revision, .. } = invoke(&mut s, "label.simple.set", args.clone()) else {
        panic!("label.simple.set succeeds")
    };
    assert_eq!(revision, start + 1);
    assert!(
        direct
            .set_simple_label(
                &other,
                &crate::SimpleLabel {
                    size: Some(12.0),
                    ..Default::default()
                }
            )
            .unwrap()
    );
    let style = |s: &Session, id: &str| -> Value {
        serde_json::from_str(&s.style_json(id).unwrap()).unwrap()
    };
    assert_eq!(style(&s, &layer), style(&direct, &other));
    assert_eq!(
        style(&s, &layer)["rules"][0]["symbol"]["layers"][1]["size"],
        12.0
    );
    assert_eq!(s.take_change_events().len(), 1);
    let revision = s.revision();
    assert_eq!(
        invoke(&mut s, "label.simple.set", args.clone()),
        Outcome::Unchanged { revision }
    );
    s.undo().unwrap();
    assert_eq!(
        s.style_json(&layer).unwrap(),
        before,
        "one undo step restores 9 pt"
    );
    let revision = s.revision();
    for (arguments, expected) in [
        (
            json!({"layer_id": layer}),
            ("".to_string(), "missing_required".to_string()),
        ),
        (
            json!({"layer_id": layer, "size": 0}),
            ("/size".into(), "range".into()),
        ),
        (
            json!({"layer_id": layer, "halo_width": -1}),
            ("/halo_width".into(), "range".into()),
        ),
        (
            json!({"layer_id": layer, "text_size": 12}),
            ("/text_size".into(), "unknown_field".into()),
        ),
    ] {
        assert_eq!(
            problems(&invoke(&mut s, "label.simple.set", arguments)),
            [expected]
        );
    }
    let (mut c, _dir, a, _) = session_with_complex_styles();
    let no_label = invoke(
        &mut c,
        "label.simple.set",
        json!({"layer_id": a, "size": 12}),
    );
    assert_eq!(
        problems(&no_label),
        [("/layer_id".to_string(), "missing_target".to_string())]
    );
    assert_eq!(s.revision(), revision);
    assert_reads_every_argument(
        &mut s,
        "label.simple.set",
        json!({"layer_id": layer, "size": 11, "color": "#1d4e89", "halo_width": 1}),
    );
}

#[test]
fn label_override_list_matches_session() {
    let (mut s, _dir, a, b) = session_with_complex_styles();
    let direct = listed(&s, &a);
    let ids: Vec<i64> = direct
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["feature_id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [0, 1, 2], "feature-id order");
    assert_eq!(direct[0]["override"], json!({"position": [0.5, 0.25]}));
    assert_eq!(direct[2]["override"], json!({"hidden": true}));
    assert_inspect_matches(
        &mut s,
        "label.override.list",
        json!({"layer_id": a}),
        direct,
    );
    // A locked layer is read like any other.
    let locked = listed(&s, &b);
    assert_inspect_matches(
        &mut s,
        "label.override.list",
        json!({"layer_id": b}),
        locked,
    );
    assert_reads_every_argument(&mut s, "label.override.list", json!({"layer_id": a}));
}

/// Move, hide and reset one label by its feature id, as the canvas label
/// tool does through the same `Session` calls: one undo step each.
#[test]
fn label_override_set_and_remove_match_session() {
    let (mut s, _dir, a, _) = session_with_complex_styles();
    let (mut direct, _dir2, other, _) = session_with_complex_styles();
    let start = s.revision();
    let moved = json!({"position": [2.5, 0.75], "rotation_deg": 10.0});
    let set = json!({"layer_id": a, "feature_id": 1, "override": moved});
    assert!(matches!(
        invoke(&mut s, "label.override.set", set.clone()),
        Outcome::Success { revision, .. } if revision == start + 1
    ));
    let hide = json!({"layer_id": a, "feature_id": 0, "override": {"hidden": true}});
    assert!(invoke(&mut s, "label.override.set", hide).is_ok());
    let reset = json!({"layer_id": a, "feature_id": 2});
    assert!(invoke(&mut s, "label.override.remove", reset.clone()).is_ok());
    assert_eq!(s.revision(), start + 3);
    // The same edits through the Session calls the app makes.
    assert!(
        direct
            .set_label_override(
                &other,
                1,
                LabelOverride {
                    position: Some([2.5, 0.75]),
                    rotation_deg: Some(10.0),
                    ..LabelOverride::default()
                },
            )
            .unwrap()
    );
    assert!(
        direct
            .set_label_override(
                &other,
                0,
                LabelOverride {
                    hidden: true,
                    ..LabelOverride::default()
                },
            )
            .unwrap()
    );
    assert!(direct.clear_label_override(&other, 2).unwrap());
    assert_eq!(listed(&s, &a), listed(&direct, &other));
    assert_eq!(s.take_change_events().len(), 3);
    // Unchanged when already so; an all-default override removes it.
    let revision = s.revision();
    assert_eq!(
        invoke(&mut s, "label.override.remove", reset.clone()),
        Outcome::Unchanged { revision }
    );
    let cleared = json!({"layer_id": a, "feature_id": 1, "override": {}});
    assert!(invoke(&mut s, "label.override.set", cleared).is_ok());
    assert_eq!(s.label_overrides(&a).unwrap().len(), 1);
    // Every edit undoes one step at a time, back to the fixture's.
    for _ in 0..4 {
        s.undo().unwrap();
    }
    assert_eq!(s.label_overrides(&a).unwrap(), overrides());
    assert_reads_every_argument(&mut s, "label.override.set", set);
    assert_reads_every_argument(&mut s, "label.override.remove", reset);
}

#[test]
fn label_layer_overrides_remove_matches_session() {
    let (mut s, _dir, a, _) = session_with_complex_styles();
    let (mut direct, _dir2, other, _) = session_with_complex_styles();
    let args = json!({"layer_id": a});
    let start = s.revision();
    assert!(matches!(
        invoke(&mut s, "label.layer_overrides.remove", args.clone()),
        Outcome::Success { revision, .. } if revision == start + 1
    ));
    assert!(direct.clear_label_overrides(&other).unwrap());
    assert_eq!(listed(&s, &a), listed(&direct, &other));
    assert!(s.label_overrides(&a).unwrap().is_empty());
    let revision = s.revision();
    assert_eq!(
        invoke(&mut s, "label.layer_overrides.remove", args.clone()),
        Outcome::Unchanged { revision }
    );
    s.undo().unwrap();
    assert_eq!(s.label_overrides(&a).unwrap(), overrides(), "one undo step");
    assert_reads_every_argument(&mut s, "label.layer_overrides.remove", args);
}

/// Without a drawn frame (as in `cargo test` without a GPU), the placed
/// labels are empty and an anchor is refused for want of the canvas; the
/// drawn-frame path is `placed_labels_and_anchors_come_from_the_last_canvas_frame`.
#[test]
fn label_placed_and_anchor_need_a_drawn_frame() {
    let (mut s, _dir, a, _) = session_with_complex_styles();
    assert!(!s.canvas_frame_drawn());
    let direct = result_json(&s.placed_labels()).unwrap();
    assert_eq!(direct, json!([]));
    assert_inspect_matches(&mut s, "label.placed.list", json!({}), direct);
    assert_reads_every_argument(&mut s, "label.placed.list", json!({"preview_id":null}));
    let args = json!({"layer_id": a, "x": 10.0, "y": 20.0});
    assert_eq!(
        invoke(&mut s, "label.anchor.get", args.clone()),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.metal_device".into(),
            scope: "label.anchor.get".into()
        }
    );
    let stale = invoke(
        &mut s,
        "label.anchor.get",
        json!({"layer_id": STALE, "x": 0, "y": 0}),
    );
    assert_eq!(
        problems(&stale),
        [("/layer_id".into(), "missing_target".into())]
    );
    assert_reads_every_argument(&mut s, "label.anchor.get", args);
}

fn hits(outcome: &Outcome) -> (Vec<(String, i64)>, bool) {
    let Outcome::Success { result, .. } = outcome else {
        panic!("{}", outcome.to_json());
    };
    let features = result["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["layer_id"].as_str().unwrap().to_string(),
                f["feature_id"].as_i64().unwrap(),
            )
        })
        .collect();
    (features, result["truncated"].as_bool().unwrap())
}

/// Hits in the map CRS: the top-most layer first (the locked twin, imported
/// second), then by feature id; the same ids the label rows take.
#[test]
fn view_feature_query_finds_features_in_tree_order() {
    let (mut s, _dir, a, b) = session_with_complex_styles();
    let square = s.features_extent(&a, &[1]).unwrap().unwrap();
    let all = s.features_extent(&a, &[0, 1, 2]).unwrap().unwrap();
    let (cx, cy) = (
        (square.min_x + square.max_x) / 2.0,
        (square.min_y + square.max_y) / 2.0,
    );
    let point = json!({"point": [cx, cy]});
    let found = invoke(&mut s, "view.feature.query", point.clone());
    assert_eq!(hits(&found), (vec![(b.clone(), 1), (a.clone(), 1)], false));
    let direct = result_json(
        &s.features_at(
            None,
            crate::FeatureProbe::Point {
                x: cx,
                y: cy,
                tolerance: 0.0,
            },
            100,
        )
        .unwrap(),
    )
    .unwrap();
    assert_inspect_matches(&mut s, "view.feature.query", point, direct);
    // A rectangle over every square, and a limit below what it finds.
    let rect = json!({"rect": all, "limit": 4});
    let found = invoke(&mut s, "view.feature.query", rect);
    assert_eq!(
        hits(&found),
        (
            vec![
                (b.clone(), 0),
                (b.clone(), 1),
                (b.clone(), 2),
                (a.clone(), 0)
            ],
            true
        )
    );
    // Named layers come back in tree order, whatever order they are given.
    let named = json!({"layer_ids": [a, b], "rect": all, "limit": 6});
    assert!(
        !hits(&invoke(&mut s, "view.feature.query", named)).1,
        "exactly six"
    );
    let named = json!({"layer_ids": [a], "point": [cx, cy]});
    assert_eq!(
        hits(&invoke(&mut s, "view.feature.query", named)),
        (vec![(a.clone(), 1)], false)
    );
    // A hidden layer is skipped unless named.
    s.set_layer_locked(&b, false).unwrap();
    s.set_layer_visibility(&b, false).unwrap();
    let found = invoke(&mut s, "view.feature.query", json!({"point": [cx, cy]}));
    assert_eq!(hits(&found), (vec![(a.clone(), 1)], false));
    // Within a tolerance of a point between two squares.
    let gap = (square.min_x - (square.max_x - square.min_x) / 2.0, cy);
    let none = invoke(
        &mut s,
        "view.feature.query",
        json!({"point": [gap.0, gap.1]}),
    );
    assert_eq!(hits(&none), (vec![], false));
    let near = invoke(
        &mut s,
        "view.feature.query",
        json!({"point": [gap.0, gap.1], "tolerance": square.max_x - square.min_x}),
    );
    assert_eq!(hits(&near), (vec![(a.clone(), 0), (a.clone(), 1)], false));
    // Refusals at their pointers.
    for (args, expected) in [
        (json!({}), ("/point", "missing_required")),
        (
            json!({"point": [cx, cy], "rect": all}),
            ("/point", "missing_required"),
        ),
        (json!({"point": [cx]}), ("/point", "range")),
        (
            json!({"point": [cx, cy], "tolerance": -1}),
            ("/tolerance", "range"),
        ),
        (json!({"point": [cx, cy], "limit": 0}), ("/limit", "range")),
        (
            json!({"point": [cx, cy], "limit": 1001}),
            ("/limit", "range"),
        ),
        (
            json!({"layer_ids": [STALE], "point": [cx, cy]}),
            ("/layer_ids/0", "missing_target"),
        ),
        (
            json!({"rect": {"min_x": 1, "min_y": 0, "max_x": 0, "max_y": 1}}),
            ("/rect", "range"),
        ),
    ] {
        let outcome = invoke(&mut s, "view.feature.query", args.clone());
        assert_eq!(
            problems(&outcome),
            [(expected.0.to_string(), expected.1.to_string())],
            "{args}"
        );
    }
    let group = s
        .group_layers(std::slice::from_ref(&a), "Group")
        .unwrap()
        .id;
    let denied = invoke(
        &mut s,
        "view.feature.query",
        json!({"layer_ids": [group], "point": [cx, cy]}),
    );
    assert_eq!(
        denied,
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.vector_layer".into(),
            scope: "view.feature.query".into()
        }
    );
    // A feature id found is one the label rows take.
    let found = invoke(&mut s, "view.feature.query", json!({"point": [cx, cy]}));
    let (features, _) = hits(&found);
    let (layer, feature) = &features[0];
    let reset = json!({"layer_id": layer, "feature_id": feature});
    assert!(invoke(&mut s, "label.override.remove", reset).is_ok());
    assert!(
        s.label_overrides(&a)
            .unwrap()
            .iter()
            .all(|(f, _)| f != feature)
    );
    assert_reads_every_argument(
        &mut s,
        "view.feature.query",
        json!({"layer_ids": [a], "point": [cx, cy], "tolerance": 0,
               "rect": all, "limit": 10}),
    );
}
