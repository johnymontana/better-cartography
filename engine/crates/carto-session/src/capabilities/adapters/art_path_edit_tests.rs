//! Conformance for the #861 adapters: `art.path_node.*` and
//! `art.subpath.*` through `invoke` do what the direct `Session` calls do,
//! as one undo step, read every argument they declare, and refuse bad
//! nodes and locks without a change.
use serde_json::{Value, json};

use carto_core::art::path_edit::NodePart;
use carto_core::art::{NodeMode, PageSize};

use crate::capabilities::conformance::{assert_reads_every_argument, invoke_approved};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, PageSpec, PathSpec, Session};

const OPEN_D: &str = "M0 0 C10 -10 20 -10 30 0 L60 0 L90 10";

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// A session with one A4 page holding the four-node path `d` at (100,
/// 100): (session, art).
fn session(d: &str) -> (Session, String) {
    let mut s = Session::new("Nodes");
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
    let art = s
        .add_path(
            &page,
            PathSpec {
                name: Some("Trail".into()),
                subpaths: None,
                svg_d: Some(d.into()),
                at_pt: Some([100.0, 100.0]),
                fill_rule: None,
                fill: None,
                stroke: Some(Color::BLACK.into()),
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, art)
}

/// The direct call and the row give the same document and result, as one
/// step that undoes back to where it started.
fn assert_row_matches(
    operation: &str,
    args: impl Fn(&str) -> Value,
    direct: impl Fn(&mut Session, &str) -> Value,
) {
    let (mut s, art) = session(OPEN_D);
    let before = state(&s);
    let expected = direct(&mut s, &art);
    let after = state(&s);
    assert_ne!(
        after, before,
        "{operation}: the direct call changed nothing"
    );
    s.undo().unwrap();
    let revision = s.revision();
    let result = match invoke_approved(&mut s, InvokeRequest::new(operation, args(&art))) {
        Outcome::Success { result, .. } => result,
        other => panic!("{operation}: {}", other.to_json()),
    };
    assert_eq!(result, expected, "{operation}: the result");
    assert_eq!(s.revision(), revision + 1, "{operation}: one commit");
    assert_eq!(s.undo_label(), Some("Edit “Trail”"));
    assert_eq!(
        state(&s),
        after,
        "{operation}: invoke and the direct call differ"
    );
    s.undo().unwrap();
    assert_eq!(state(&s), before, "{operation}: one undo step");
}

#[test]
fn art_path_edit_adapters_match_session_and_one_history_step() {
    assert_row_matches(
        "art.path_node.move",
        |art| json!({"art_id": art, "node_id": 2, "part": "out", "x_pt": 150.0, "y_pt": 80.0}),
        |s, art| {
            json!(
                s.path_node_move(art, 2, NodePart::Out, Some(150.0), Some(80.0))
                    .unwrap()
            )
        },
    );
    assert_row_matches(
        "art.path_node.move",
        |art| json!({"art_id": art, "node_id": 3, "x_pt": 170.0}),
        |s, art| {
            json!(
                s.path_node_move(art, 3, NodePart::Anchor, Some(170.0), None)
                    .unwrap()
            )
        },
    );
    assert_row_matches(
        "art.path_node.set_mode",
        |art| json!({"art_id": art, "node_id": 3, "mode": "symmetric"}),
        |s, art| json!(s.path_node_set_mode(art, 3, NodeMode::Symmetric).unwrap()),
    );
    assert_row_matches(
        "art.path_node.add",
        |art| json!({"art_id": art, "node_id": 1, "t": 0.25}),
        |s, art| json!(s.path_node_insert(art, 1, 0.25).unwrap()),
    );
    assert_row_matches(
        "art.path_node.remove",
        |art| json!({"art_id": art, "node_id": 2}),
        |s, art| json!(s.path_node_delete(art, 2).unwrap()),
    );
    assert_row_matches(
        "art.subpath.close",
        |art| json!({"art_id": art, "node_id": 4}),
        |s, art| json!(s.path_close(art, 4).unwrap()),
    );
    let path = |s: &Session, art: &str| result_json(&s.path_get(art).unwrap()).unwrap();
    assert_row_matches(
        "art.subpath.apply",
        |art| json!({"op": "split", "art_id": art, "node_id": 3}),
        |s, art| {
            assert_eq!(s.path_split(art, 3).unwrap(), 5);
            path(s, art)
        },
    );
    assert_row_matches(
        "art.subpath.apply",
        |art| json!({"op": "join", "art_id": art, "node_id": 4, "other_node_id": 1}),
        |s, art| {
            s.path_join(art, 4, 1).unwrap();
            path(s, art)
        },
    );
    assert_row_matches(
        "art.subpath.apply",
        |art| json!({"op": "reverse", "art_id": art}),
        |s, art| {
            s.path_reverse(art, None).unwrap();
            path(s, art)
        },
    );
    // art.subpath.open on a closed path; unchanged on an open one.
    let (mut s, art) = session(&format!("{OPEN_D} Z"));
    let revision = s.revision();
    assert!(matches!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("art.subpath.open", json!({"art_id": art, "node_id": 1}))
        ),
        Outcome::Success { .. }
    ));
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.path_get(&art).unwrap().closed, [false]);
    let revision = s.revision();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("art.subpath.open", json!({"art_id": art, "node_id": 1}))
        ),
        Outcome::Unchanged { revision }
    );

    // Each handler reads every argument it declares.
    let (mut s, art) = session(OPEN_D);
    for (operation, args) in [
        (
            "art.path_node.move",
            json!({"art_id": art, "node_id": 2, "part": "anchor", "x_pt": 120.0, "y_pt": 90.0}),
        ),
        (
            "art.path_node.set_mode",
            json!({"art_id": art, "node_id": 2, "mode": "smooth"}),
        ),
        (
            "art.path_node.add",
            json!({"art_id": art, "node_id": 1, "t": 0.5}),
        ),
        ("art.path_node.remove", json!({"art_id": art, "node_id": 2})),
        ("art.subpath.close", json!({"art_id": art, "node_id": 1})),
        ("art.subpath.open", json!({"art_id": art, "node_id": 1})),
        (
            "art.subpath.apply",
            json!({"op": "join", "art_id": art, "node_id": 1, "other_node_id": 4}),
        ),
    ] {
        assert_reads_every_argument(&mut s, operation, args);
    }
}

#[test]
fn art_path_edit_rows_refuse_bad_nodes_and_locks_without_a_change() {
    let (mut s, art) = session(OPEN_D);
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.path_node.move",
            json!({"art_id": art, "node_id": 9, "x_pt": 1.0}),
            "/node_id",
            "missing_target",
        ),
        (
            "art.path_node.move",
            json!({"art_id": art, "node_id": 2}),
            "/x_pt",
            "missing_required",
        ),
        (
            "art.path_node.move",
            json!({"art_id": art, "node_id": -1, "x_pt": 1.0}),
            "/node_id",
            "range",
        ),
        (
            "art.path_node.move",
            json!({"art_id": art, "node_id": 2, "part": "handle", "x_pt": 1.0}),
            "/part",
            "enum",
        ),
        (
            "art.path_node.set_mode",
            json!({"art_id": art, "node_id": 2, "mode": "curvy"}),
            "/mode",
            "enum",
        ),
        (
            "art.path_node.add",
            json!({"art_id": art, "node_id": 4, "t": 0.5}),
            "/node_id",
            "range",
        ),
        (
            "art.path_node.add",
            json!({"art_id": art, "node_id": 1, "t": 0.0}),
            "/t",
            "range",
        ),
        (
            "art.subpath.apply",
            json!({"op": "split", "art_id": art}),
            "/node_id",
            "missing_required",
        ),
        (
            "art.subpath.apply",
            json!({"op": "split", "art_id": art, "node_id": 2, "other_node_id": 3}),
            "/other_node_id",
            "range",
        ),
        (
            "art.subpath.apply",
            json!({"op": "join", "art_id": art, "node_id": 1, "other_node_id": 3}),
            "/other_node_id",
            "range",
        ),
        (
            "art.subpath.apply",
            json!({"op": "split", "art_id": art, "node_id": 4}),
            "/node_id",
            "range",
        ),
        (
            "art.subpath.close",
            json!({"art_id": art, "node_id": 17}),
            "/node_id",
            "missing_target",
        ),
    ] {
        let outcome = invoke_approved(&mut s, InvokeRequest::new(operation, args.clone()));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{operation} {args}: {}", outcome.to_json());
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            (path, code),
            "{operation} {args}: {}",
            errors[0].message
        );
    }
    // Two-node subpaths keep their nodes.
    s.path_node_delete(&art, 2).unwrap();
    s.path_node_delete(&art, 3).unwrap();
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new("art.path_node.remove", json!({"art_id": art, "node_id": 1})),
    );
    assert!(
        matches!(outcome, Outcome::ValidationError { .. }),
        "{}",
        outcome.to_json()
    );
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(state(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision + 4);
    // A locked path is denied for `unlocked`.
    s.set_art_locked(&art, true).unwrap();
    for (operation, args) in [
        (
            "art.path_node.move",
            json!({"art_id": art, "node_id": 2, "x_pt": 1.0}),
        ),
        (
            "art.path_node.set_mode",
            json!({"art_id": art, "node_id": 2, "mode": "smooth"}),
        ),
        (
            "art.path_node.add",
            json!({"art_id": art, "node_id": 1, "t": 0.5}),
        ),
        ("art.path_node.remove", json!({"art_id": art, "node_id": 2})),
        ("art.subpath.close", json!({"art_id": art, "node_id": 2})),
        ("art.subpath.open", json!({"art_id": art, "node_id": 2})),
        ("art.subpath.apply", json!({"op": "reverse", "art_id": art})),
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
}
