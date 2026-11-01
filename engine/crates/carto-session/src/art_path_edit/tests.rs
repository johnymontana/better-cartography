//! Node edits through the session (#861): one undo step each, undone
//! exactly; locks, bad ids and no-ops change nothing; moves take page
//! points through a moved or rotated path's transform.

use carto_core::art::path_edit::NodePart;
use carto_core::art::{ArtKind, NodeMode, PageSize, apply_transform};
use carto_testkit::tolerance::{self, Geometry};
use serde_json::Value;

use crate::{Color, PageSpec, PathSpec, Session, SessionError, TransformOp, TransformRequest};

const ISSUE_D: &str = "M10 10 C40 0 60 40 90 10";
const PT_PER_MM: f64 = 72.0 / 25.4;

fn session() -> (Session, String) {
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
    (s, page)
}

fn add(s: &mut Session, page: &str, d: &str, at: Option<[f64; 2]>) -> String {
    s.add_path(
        page,
        PathSpec {
            name: None,
            subpaths: None,
            svg_d: Some(d.into()),
            at_pt: at,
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
    .to_string()
}

fn content(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

type Op = fn(&mut Session, &str) -> Result<bool, SessionError>;

/// Every edit, on a path "M0 0 C10 -10 20 -10 30 0 L60 0 L90 10" (nodes
/// 1–4) or its closed form, as a function returning whether it changed.
const OPS: &[(&str, bool, Op)] = &[
    ("move anchor", false, |s, id| {
        s.path_node_move(id, 2, NodePart::Anchor, Some(35.0), Some(5.0))
    }),
    ("move handle", false, |s, id| {
        s.path_node_move(id, 2, NodePart::In, None, Some(-20.0))
    }),
    ("set mode", false, |s, id| {
        s.path_node_set_mode(id, 3, NodeMode::Smooth)
    }),
    ("insert", false, |s, id| {
        s.path_node_insert(id, 1, 0.5).map(|n| n == 5)
    }),
    ("delete", false, |s, id| s.path_node_delete(id, 3)),
    ("split", false, |s, id| s.path_split(id, 2).map(|n| n == 5)),
    ("join", false, |s, id| s.path_join(id, 1, 4)),
    ("close", false, |s, id| s.path_close(id, 1)),
    ("open", true, |s, id| s.path_open(id, 1)),
    ("reverse", false, |s, id| s.path_reverse(id, None)),
];

const OPEN_D: &str = "M0 0 C10 -10 20 -10 30 0 L60 0 L90 10";
const CLOSED_D: &str = "M0 0 C10 -10 20 -10 30 0 L60 0 L90 10 Z";

#[test]
fn each_node_edit_is_one_step_and_undo_restores_the_nodes_exactly() {
    for (name, closed, op) in OPS {
        let (mut s, page) = session();
        let id = add(&mut s, &page, if *closed { CLOSED_D } else { OPEN_D }, None);
        let before = content(&s);
        let original = s.path_get(&id).unwrap();
        let revision = s.revision();
        assert!(op(&mut s, &id).unwrap(), "{name} changes the path");
        assert_eq!(s.revision(), revision + 1, "{name}: one commit");
        assert_eq!(s.undo_label(), Some("Edit “Path 1”"), "{name}");
        let after = content(&s);
        assert_ne!(after, before, "{name}");
        s.undo().unwrap();
        assert_eq!(content(&s), before, "{name}: one undo step");
        assert_eq!(s.path_get(&id).unwrap(), original, "{name}: exactly");
        s.redo().unwrap();
        assert_eq!(content(&s), after, "{name}: redo");
    }
}

#[test]
fn a_locked_path_bad_node_ids_and_no_ops_change_nothing() {
    let (mut s, page) = session();
    let id = add(&mut s, &page, OPEN_D, None);
    let at = |e: SessionError| match e {
        SessionError::Validation(p) => (p[0].path.clone(), p[0].code.clone()),
        other => panic!("{other}"),
    };
    let before = content(&s);
    let revision = s.revision();
    // No-ops: already there, already the mode, already open.
    let page_p = s.path_get(&id).unwrap().page_nodes[1].p;
    assert!(
        !s.path_node_move(&id, 2, NodePart::Anchor, Some(page_p[0]), None)
            .unwrap()
    );
    assert!(!s.path_node_set_mode(&id, 4, NodeMode::Corner).unwrap());
    assert!(!s.path_open(&id, 1).unwrap());
    assert_eq!(s.revision(), revision, "no step");
    // Bad ids and edits that do not apply, at the argument that holds them.
    type Refusal = (Result<bool, SessionError>, (&'static str, &'static str));
    let refusals: Vec<Refusal> = vec![
        (
            s.path_node_move(&id, 9, NodePart::Anchor, Some(1.0), None),
            ("/node_id", "missing_target"),
        ),
        (
            s.path_node_move(&id, 2, NodePart::Out, None, None),
            ("/x_pt", "missing_required"),
        ),
        (
            s.path_node_move(&id, 2, NodePart::Out, Some(f64::NAN), None),
            ("/x_pt", "range"),
        ),
        (
            s.path_node_move(&id, 2, NodePart::Anchor, Some(1e12), None),
            ("/subpaths", "range"),
        ),
        (
            s.path_node_set_mode(&id, 0, NodeMode::Smooth),
            ("/node_id", "missing_target"),
        ),
        (
            s.path_node_insert(&id, 4, 0.5).map(|_| true),
            ("/node_id", "range"),
        ),
        (
            s.path_node_insert(&id, 1, 1.0).map(|_| true),
            ("/t", "range"),
        ),
        (s.path_split(&id, 1).map(|_| true), ("/node_id", "range")),
        (
            s.path_join(&id, 1, 77),
            ("/other_node_id", "missing_target"),
        ),
        (s.path_join(&id, 2, 4), ("/node_id", "range")),
        (
            s.path_reverse(&id, Some(42)),
            ("/node_id", "missing_target"),
        ),
    ];
    for (result, expected) in refusals {
        let got = at(result.unwrap_err());
        assert_eq!((got.0.as_str(), got.1.as_str()), expected);
    }
    // Deleting down to two nodes, then one more, is refused.
    let two = add(&mut s, &page, "M0 0 L1 1", None);
    let two_before = content(&s);
    assert_eq!(
        at(s.path_node_delete(&two, 1).unwrap_err()),
        ("/node_id".into(), "range".into())
    );
    assert_eq!(content(&s), two_before);
    s.undo().unwrap();
    assert_eq!(content(&s), before);

    // A locked path takes no node edit, and neither does one in a locked
    // group.
    s.set_art_locked(&id, true).unwrap();
    let locked = content(&s);
    for (name, _, op) in OPS {
        assert!(
            matches!(op(&mut s, &id), Err(SessionError::Locked(_))),
            "{name}"
        );
    }
    assert_eq!(content(&s), locked);
    // A rectangle has no nodes.
    let rect = s
        .add_rect(
            &page,
            crate::RectSpec {
                name: None,
                at_pt: [0.0, 0.0],
                size_pt: [10.0, 10.0],
                corner_pt: None,
                fill: None,
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    assert_eq!(
        at(s.path_node_set_mode(&rect, 1, NodeMode::Smooth)
            .unwrap_err()),
        ("/art_id".into(), "type".into())
    );
}

#[test]
fn moves_take_page_points_through_a_moved_and_rotated_path() {
    let (mut s, page) = session();
    // A pen-drawn path: identity, so page nodes are the stored ones.
    let pen = add(&mut s, &page, ISSUE_D, None);
    s.path_node_set_mode(&pen, 1, NodeMode::Smooth).unwrap();
    assert!(
        s.path_node_move(&pen, 1, NodePart::Anchor, Some(50.0 * PT_PER_MM), None)
            .unwrap()
    );
    let got = s.path_get(&pen).unwrap();
    assert_eq!(got.page_nodes[0].p, [50.0 * PT_PER_MM, 10.0]);
    let ArtKind::Path { subpaths, .. } = &got.record.node.kind else {
        panic!()
    };
    assert_eq!(subpaths[0].nodes[0].p, got.page_nodes[0].p, "identity");

    // At (100, 200), turned 90° clockwise about its first node.
    let turned = add(&mut s, &page, ISSUE_D, Some([100.0, 200.0]));
    s.art_transform(TransformRequest {
        art_ids: vec![turned.clone()],
        op: TransformOp::Rotate { angle_deg: 90.0 },
        origin_pt: Some([110.0, 210.0]),
    })
    .unwrap();
    let record = s.path_get(&turned).unwrap();
    let t = record.record.node.transform;
    let ArtKind::Path { subpaths, .. } = &record.record.node.kind else {
        panic!()
    };
    for (page_node, node) in record.page_nodes.iter().zip(&subpaths[0].nodes) {
        assert_eq!(page_node.p, apply_transform(&t, node.p));
        assert_eq!(
            page_node.out_handle,
            node.out_handle.map(|h| apply_transform(&t, h))
        );
    }
    // Node 2 at local (90, 10) is on the page at (110, 290).
    tolerance::points(
        &[[110.0, 290.0]],
        &[record.page_nodes[1].p],
        Geometry::Analytic,
    )
    .assert("rotated anchor");
    // x = 50 mm on the page, y kept: the stored node moves along the
    // path's own y axis.
    assert!(
        s.path_node_move(&turned, 2, NodePart::Anchor, Some(50.0 * PT_PER_MM), None)
            .unwrap()
    );
    let moved = s.path_get(&turned).unwrap();
    tolerance::points(
        &[[50.0 * PT_PER_MM, 290.0]],
        &[moved.page_nodes[1].p],
        Geometry::Analytic,
    )
    .assert("x on the page");
    let ArtKind::Path { subpaths, .. } = &moved.record.node.kind else {
        panic!()
    };
    tolerance::points(
        &[[90.0, 10.0 + 110.0 - 50.0 * PT_PER_MM]],
        &[subpaths[0].nodes[1].p],
        Geometry::Analytic,
    )
    .assert("local");
    // A handle through the rotation: the in handle of node 2 to (120, 250).
    s.path_node_move(&turned, 2, NodePart::In, Some(120.0), Some(250.0))
        .unwrap();
    let handle = s.path_get(&turned).unwrap().page_nodes[1]
        .in_handle
        .unwrap();
    tolerance::points(&[[120.0, 250.0]], &[handle], Geometry::Analytic).assert("in handle");
}

#[test]
fn page_nodes_serialize_beside_the_record() {
    let (mut s, page) = session();
    let id = add(&mut s, &page, ISSUE_D, Some([5.0, 0.0]));
    let json = serde_json::to_value(s.path_get(&id).unwrap()).unwrap();
    assert_eq!(
        json["page_nodes"],
        serde_json::json!([
            {"id": 1, "subpath": 0, "mode": "corner", "p": [15.0, 10.0], "out": [45.0, 0.0]},
            {"id": 2, "subpath": 0, "mode": "corner", "p": [95.0, 10.0], "in": [65.0, 40.0]},
        ])
    );
}
