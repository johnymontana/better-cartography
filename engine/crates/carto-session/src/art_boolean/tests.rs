use carto_core::Color;
use carto_core::art::boolean::KAPPA;
use carto_core::art::{ArtKind, PageSize};
use carto_testkit::tolerance::{self, Geometry};
use serde_json::json;

use super::*;
use crate::{PageSpec, PathSpec, RectSpec, TextSpec};

fn content(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// The fixture pack's four-cubic circle of radius `r` at `c`.
pub(crate) fn circle_d(c: [f64; 2], r: f64) -> String {
    let k = KAPPA * r;
    let [x, y] = c;
    format!(
        "M{} {y} C{} {} {} {} {x} {} C{} {} {} {} {} {y} C{} {} {} {} {x} {} C{} {} {} {} {} {y} Z",
        x + r,
        x + r,
        y + k,
        x + k,
        y + r,
        y + r,
        x - k,
        y + r,
        x - r,
        y + k,
        x - r,
        x - r,
        y - k,
        x - k,
        y - r,
        y - r,
        x + k,
        y - r,
        x + r,
        y - k,
        x + r,
    )
}

fn page(s: &mut Session) -> String {
    s.add_page(PageSpec {
        name: None,
        size_pt: PageSize::A4.size_pt(false),
        margins_pt: None,
        bleed_pt: None,
        index: None,
    })
    .unwrap()
    .id
    .to_string()
}

fn add_circle(s: &mut Session, page: &str, name: &str, c: [f64; 2], r: f64, fill: Color) -> String {
    s.add_path(
        page,
        PathSpec {
            name: Some(name.into()),
            subpaths: None,
            svg_d: Some(circle_d(c, r)),
            at_pt: None,
            fill_rule: None,
            fill: Some(fill.into()),
            stroke: Some(Color::BLACK.into()),
            stroke_width_pt: Some(1.5),
            index: None,
        },
    )
    .unwrap()
    .node
    .id
    .to_string()
}

fn add_rect(s: &mut Session, page: &str, at: [f64; 2], size: [f64; 2]) -> String {
    s.add_rect(
        page,
        RectSpec {
            name: None,
            at_pt: at,
            size_pt: size,
            corner_pt: None,
            fill: Some(Color::rgb(0x33, 0x66, 0x99).into()),
            stroke: None,
            stroke_width_pt: None,
            index: None,
        },
    )
    .unwrap()
    .node
    .id
    .to_string()
}

fn refused<T: std::fmt::Debug>(result: Result<T, SessionError>) -> (String, String) {
    match result {
        Err(SessionError::Validation(problems)) => {
            (problems[0].path.clone(), problems[0].code.clone())
        }
        other => panic!("{other:?}"),
    }
}

const RED: Color = Color::rgb(0xcc, 0x33, 0x33);
const BLUE: Color = Color::rgb(0x33, 0x66, 0x99);

/// The acceptance through the session: an r25 circle subtracted from an
/// r60 one is the fixture ring, `evenodd`, in the topmost operand's style;
/// undo puts both circles back byte for byte, redo the ring.
#[test]
fn subtract_makes_the_ring_and_undo_restores_the_operands_exactly() {
    let mut s = Session::new("Booleans");
    let p = page(&mut s);
    let outer = add_circle(&mut s, &p, "Outer", [200.0, 500.0], 60.0, RED);
    let inner = add_circle(&mut s, &p, "Inner", [200.0, 500.0], 25.0, BLUE);
    let above = add_rect(&mut s, &p, [400.0, 400.0], [20.0, 20.0]);
    let before = content(&s);
    let inner_appearance = s.art_get(&inner).unwrap().node.appearance;
    let revision = s.revision();

    let ring = s
        .art_boolean(BooleanOp::Subtract, &[inner.clone(), outer.clone()])
        .unwrap();
    assert_eq!(s.revision(), revision + 1, "one step");
    assert_eq!(s.undo_label(), Some("Subtract “Inner”"));
    let ArtKind::Path {
        subpaths,
        fill_rule,
    } = &ring.node.kind
    else {
        panic!("{:?}", ring.node.kind);
    };
    assert_eq!(*fill_rule, FillRule::Evenodd, "the hole uses evenodd");
    assert_eq!(subpaths.len(), 2);
    assert_eq!(ring.node.transform, IDENTITY);
    assert_eq!(
        ring.node.appearance, inner_appearance,
        "the top operand's style"
    );
    assert_eq!(ring.node.name, "Inner");
    // At the topmost operand's place: under the rectangle.
    let items: Vec<String> = s
        .art_list(Some(&p))
        .unwrap()
        .iter()
        .map(|r| r.node.id.to_string())
        .collect();
    assert_eq!(items, [ring.node.id.to_string(), above.clone()]);
    tolerance::bounds(
        [140.0, 440.0, 260.0, 560.0],
        ring.bounds_pt,
        Geometry::Derived,
    )
    .assert("ring bounds");

    // Undo: both circles back exactly; redo: the same ring.
    let after = content(&s);
    s.undo().unwrap();
    assert_eq!(content(&s), before, "operands restored byte for byte");
    s.redo().unwrap();
    assert_eq!(content(&s), after);
    assert!(s.art_get(&outer).is_err() && s.art_get(&inner).is_err());
}

/// Five operations, each on the last result, through the session; saved
/// and reopened, every rule and subpath is kept.
#[test]
fn a_chain_of_five_keeps_the_circle_and_survives_save_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("b.bcarto");
    let mut s = Session::new("Chain");
    let p = page(&mut s);
    let c = [400.0, 200.0];
    let base = add_circle(&mut s, &p, "Circle", c, 50.0, RED);
    let r = add_rect(&mut s, &p, [400.0, 150.0], [70.0, 100.0]);
    let x1 = s.art_boolean(BooleanOp::Union, &[base, r]).unwrap();
    let cut = add_rect(&mut s, &p, [452.0, 100.0], [60.0, 200.0]);
    let x2 = s
        .art_boolean(BooleanOp::Subtract, &[x1.node.id.to_string(), cut])
        .unwrap();
    let again = add_circle(&mut s, &p, "Circle", c, 50.0, RED);
    let x3 = s
        .art_boolean(BooleanOp::Intersect, &[x2.node.id.to_string(), again])
        .unwrap();
    let hole = add_circle(&mut s, &p, "Hole", c, 10.0, BLUE);
    let x4 = s
        .art_boolean(BooleanOp::Exclude, &[x3.node.id.to_string(), hole])
        .unwrap();
    let plug = add_circle(&mut s, &p, "Plug", c, 12.0, BLUE);
    let x5 = s
        .art_boolean(BooleanOp::Union, &[x4.node.id.to_string(), plug])
        .unwrap();
    tolerance::bounds(
        [350.0, 150.0, 450.0, 250.0],
        x5.bounds_pt,
        Geometry::Derived,
    )
    .assert("chain bounds");
    assert_eq!(
        s.art_list(Some(&p)).unwrap().len(),
        1,
        "only the result is left"
    );

    // A compound of a ring and a disc under nonzero, beside it.
    let ring_outer = add_circle(&mut s, &p, "O", [150.0, 600.0], 40.0, RED);
    let ring_inner = add_circle(&mut s, &p, "I", [150.0, 600.0], 20.0, RED);
    let compound = s
        .art_compound_make(&[ring_outer, ring_inner], FillRule::Nonzero)
        .unwrap();
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    let saved = s.art_list(None).unwrap();
    assert_eq!(reopened.art_list(None).unwrap(), saved);
    let rules: Vec<(usize, FillRule)> = saved
        .iter()
        .map(|r| match &r.node.kind {
            ArtKind::Path {
                subpaths,
                fill_rule,
            } => (subpaths.len(), *fill_rule),
            k => panic!("{k:?}"),
        })
        .collect();
    assert_eq!(rules, [(1, FillRule::Evenodd), (2, FillRule::Nonzero)]);
    assert_eq!(saved[1].node.id, compound.node.id);
}

#[test]
fn compound_make_and_release_are_one_step_each_and_undo_exactly() {
    let mut s = Session::new("Compound");
    let p = page(&mut s);
    let a = add_circle(&mut s, &p, "A", [100.0, 100.0], 40.0, RED);
    let b = add_rect(&mut s, &p, [80.0, 80.0], [40.0, 40.0]);
    let before = content(&s);
    let rect_appearance = s.art_get(&b).unwrap().node.appearance;
    let made = s
        .art_compound_make(&[a.clone(), b.clone()], FillRule::Evenodd)
        .unwrap();
    assert_eq!(s.undo_label(), Some("Make compound path “Rectangle 1”"));
    assert_eq!(made.node.appearance, rect_appearance);
    let ArtKind::Path {
        subpaths,
        fill_rule,
    } = &made.node.kind
    else {
        panic!();
    };
    assert_eq!((subpaths.len(), *fill_rule), (2, FillRule::Evenodd));
    // The rectangle became its outline in page space.
    assert_eq!(subpaths[1].nodes[0].p, [80.0, 80.0]);
    tolerance::bounds(
        [60.0, 60.0, 140.0, 140.0],
        made.bounds_pt,
        Geometry::Analytic,
    )
    .assert("compound bounds");
    let compounded = content(&s);
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    s.redo().unwrap();
    assert_eq!(content(&s), compounded);

    let id = made.node.id.to_string();
    let pieces = s.art_compound_release(&id).unwrap();
    assert_eq!(s.undo_label(), Some("Release compound path “Rectangle 1”"));
    assert_eq!(pieces.len(), 2);
    for (piece, want) in pieces.iter().zip(subpaths) {
        assert_eq!(
            piece.node.kind,
            ArtKind::Path {
                subpaths: vec![want.clone()],
                fill_rule: FillRule::Evenodd
            }
        );
        assert_eq!(piece.node.appearance, rect_appearance);
    }
    assert_eq!((pieces[0].index, pieces[1].index), (0, 1));
    s.undo().unwrap();
    assert_eq!(content(&s), compounded);
    s.redo().unwrap();
    // A path of one subpath is not a compound.
    assert_eq!(
        refused(s.art_compound_release(&pieces[0].node.id.to_string())),
        ("/art_id".into(), "range".into())
    );
}

#[test]
fn bad_operands_are_refused_at_art_ids_without_a_change() {
    let mut s = Session::new("Refusals");
    let p = page(&mut s);
    let a = add_circle(&mut s, &p, "A", [100.0, 100.0], 20.0, RED);
    let far = add_circle(&mut s, &p, "Far", [400.0, 100.0], 20.0, RED);
    let open = s
        .add_path(
            &p,
            PathSpec {
                name: Some("Open".into()),
                subpaths: None,
                svg_d: Some("M90 90 L130 90 L130 130".into()),
                at_pt: None,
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
    let text: TextSpec = serde_json::from_value(json!({
        "at_pt": [100.0, 300.0],
        "content": "Hi",
        "font": {"family": "Helvetica", "size_pt": 12.0}
    }))
    .unwrap();
    let text = s.add_text(&p, text).unwrap().node.id.to_string();
    let r1 = add_rect(&mut s, &p, [300.0, 300.0], [10.0, 10.0]);
    let r2 = add_rect(&mut s, &p, [320.0, 300.0], [10.0, 10.0]);
    let group = s
        .art_group(&[r1.clone(), r2.clone()], None)
        .unwrap()
        .node
        .id
        .to_string();
    let before = content(&s);
    let revision = s.revision();
    let ids = |v: &[&String]| v.iter().map(|s| (*s).clone()).collect::<Vec<_>>();
    for (op, args, want) in [
        (BooleanOp::Intersect, ids(&[&a, &far]), "empty_result"),
        (BooleanOp::Union, ids(&[&a, &open]), "range"),
        (BooleanOp::Union, ids(&[&a, &text]), "type"),
        (BooleanOp::Union, ids(&[&a, &group]), "type"),
        (BooleanOp::Union, ids(&[&a]), "range"),
        (BooleanOp::Union, ids(&[&a, &a]), "range"),
        (BooleanOp::Union, ids(&[&a, &r1]), "range"),
    ] {
        assert_eq!(
            refused(s.art_boolean(op, &args)),
            ("/art_ids".into(), want.into()),
            "{op:?} {args:?}"
        );
    }
    assert_eq!(
        refused(s.art_compound_make(&ids(&[&a, &text]), FillRule::Nonzero)),
        ("/art_ids".into(), "type".into())
    );
    assert_eq!(
        refused(s.art_compound_release(&group)),
        ("/art_id".into(), "type".into())
    );
    assert!(matches!(
        s.art_boolean(BooleanOp::Union, &ids(&[&a, &"nope".to_string()])),
        Err(SessionError::ArtNotFound(_))
    ));
    // Open subpaths may join a compound path, though.
    assert!(
        s.art_compound_make(&ids(&[&a, &open]), FillRule::Nonzero)
            .is_ok()
    );
    s.undo().unwrap();
    assert_eq!(content(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision + 2);
    // A locked operand is refused as locked.
    s.set_art_locked(&far, true).unwrap();
    assert!(matches!(
        s.art_boolean(BooleanOp::Union, &ids(&[&a, &far])),
        Err(SessionError::Locked(_))
    ));
    // Operands inside a group combine in its space.
    let in_group = s.art_boolean(BooleanOp::Union, &ids(&[&r1, &r2])).unwrap();
    assert_eq!(in_group.parent_id.map(|g| g.to_string()), Some(group));
    tolerance::bounds(
        [300.0, 300.0, 330.0, 310.0],
        in_group.bounds_pt,
        Geometry::Analytic,
    )
    .assert("in-group union");
}
