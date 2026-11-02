use carto_core::Color;
use carto_core::art::{FillRule, PageSize, Paint, SlotId};
use carto_testkit::tolerance::{self, Geometry};

use super::*;
use crate::art_boolean::tests::circle_d;
use crate::{PageSpec, PathSpec, TransformOp, TransformRequest};

fn content(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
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

fn add(
    s: &mut Session,
    page: &str,
    name: &str,
    d: &str,
    fill: Option<Color>,
    stroke: f64,
) -> String {
    s.add_path(
        page,
        PathSpec {
            name: Some(name.into()),
            subpaths: None,
            svg_d: Some(d.into()),
            at_pt: None,
            fill_rule: None,
            fill: fill.map(Into::into),
            stroke: (stroke > 0.0).then(|| Color::BLACK.into()),
            stroke_width_pt: (stroke > 0.0).then_some(stroke),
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
const STROKE: &str = "00000000-0000-4000-8000-000000000002";

/// The acceptance through the session: the r50 circle offset by +2 pt is
/// one undo step that keeps the node's id, name and style; undo restores
/// it byte for byte; redo the offset.
#[test]
fn art_offset_is_one_step_and_undo_restores_the_node_exactly() {
    let mut s = Session::new("Offset");
    let p = page(&mut s);
    let circle = add(
        &mut s,
        &p,
        "Circle",
        &circle_d([400.0, 200.0], 50.0),
        Some(RED),
        1.5,
    );
    let before = content(&s);
    let appearance = s.art_get(&circle).unwrap().node.appearance;
    let revision = s.revision();
    let records = s
        .art_offset_apply(&circle, OffsetOptions::new(2.0), None)
        .unwrap();
    assert_eq!(s.revision(), revision + 1, "one step");
    assert_eq!(s.undo_label(), Some("Offset “Circle” by 2 pt"));
    assert_eq!(records.len(), 1);
    let r = &records[0];
    assert_eq!(r.node.id.to_string(), circle, "keeps its id");
    assert_eq!(r.node.name, "Circle");
    assert_eq!(r.node.appearance, appearance, "keeps its style");
    assert!(matches!(
        r.node.kind,
        ArtKind::Path {
            fill_rule: FillRule::Evenodd,
            ..
        }
    ));
    tolerance::bounds([348.0, 148.0, 452.0, 252.0], r.bounds_pt, Geometry::Derived)
        .assert("offset bounds");
    let after = content(&s);
    s.undo().unwrap();
    assert_eq!(content(&s), before, "the operand is back byte for byte");
    s.redo().unwrap();
    assert_eq!(content(&s), after);
    // Inward by 2 pt, with round joins (a circle has no corner).
    let options = OffsetOptions {
        distance_pt: -4.0,
        join: carto_core::display_list::LineJoin::Round,
        miter_limit: 4.0,
    };
    let r = s.art_offset_apply(&circle, options, None).unwrap();
    assert_eq!(s.undo_label(), Some("Offset “Circle” by −4 pt"));
    tolerance::bounds(
        [352.0, 152.0, 448.0, 248.0],
        r[0].bounds_pt,
        Geometry::Derived,
    )
    .assert("inset bounds");
}

/// A preview changes nothing and applying it commits exactly its nodes;
/// one made before the document moved is refused as `stale_revision`,
/// at preview and at apply; cancel drops one.
#[test]
fn previews_apply_exactly_and_stale_ones_are_refused() {
    let mut s = Session::new("Previews");
    let p = page(&mut s);
    let circle = add(
        &mut s,
        &p,
        "Circle",
        &circle_d([200.0, 200.0], 40.0),
        Some(RED),
        0.0,
    );
    let other = add(
        &mut s,
        &p,
        "Other",
        &circle_d([400.0, 400.0], 10.0),
        Some(RED),
        0.0,
    );
    let before = content(&s);
    let revision = s.revision();
    let preview = s
        .art_offset_preview(&circle, OffsetOptions::new(3.0))
        .unwrap();
    assert_eq!(
        (s.revision(), content(&s)),
        (revision, before.clone()),
        "nothing changed"
    );
    assert_eq!(preview.revision, revision);
    assert_eq!(preview.operation, PathEditKind::Offset);
    assert_eq!(preview.art_id.to_string(), circle);
    assert!(preview.error_pt <= 0.05);
    // Applied with other arguments, it is refused and kept.
    assert_eq!(
        refused(s.art_offset_apply(&circle, OffsetOptions::new(4.0), Some(&preview.preview_id))),
        ("/preview_id".into(), "range".into())
    );
    assert_eq!(
        refused(s.art_offset_apply(&other, OffsetOptions::new(3.0), Some(&preview.preview_id))),
        ("/preview_id".into(), "range".into())
    );
    let records = s
        .art_offset_apply(&circle, OffsetOptions::new(3.0), Some(&preview.preview_id))
        .unwrap();
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(records[0].node, preview.nodes[0], "exactly the preview");
    // Used up.
    assert_eq!(
        refused(s.art_offset_apply(&circle, OffsetOptions::new(3.0), Some(&preview.preview_id))),
        ("/preview_id".into(), "missing_target".into())
    );
    s.undo().unwrap();

    // Stale: the document moved after the preview.
    let stale = s
        .art_offset_preview(&circle, OffsetOptions::new(3.0))
        .unwrap();
    s.set_art_locked(&other, true).unwrap();
    let moved = content(&s);
    let actual = s.revision();
    match s.art_offset_apply(&circle, OffsetOptions::new(3.0), Some(&stale.preview_id)) {
        Err(SessionError::StaleRevision {
            expected,
            actual: now,
        }) => {
            assert_eq!((expected, now), (stale.revision, actual));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(content(&s), moved, "nothing changed");
    // Prepared, then the document moved, then finished: refused too.
    let work = s
        .art_offset_prepare(&circle, OffsetOptions::new(1.0))
        .unwrap();
    s.set_art_locked(&other, false).unwrap();
    let done = work.run().unwrap();
    assert!(matches!(
        s.art_path_preview_finish(done),
        Err(SessionError::StaleRevision { .. })
    ));

    // Cancel drops a preview; a second cancel finds none.
    let dropped = s
        .art_offset_preview(&circle, OffsetOptions::new(2.0))
        .unwrap();
    assert!(s.art_path_preview_cancel(&dropped.preview_id));
    assert!(!s.art_path_preview_cancel(&dropped.preview_id));
    assert_eq!(
        refused(s.art_offset_apply(&circle, OffsetOptions::new(2.0), Some(&dropped.preview_id))),
        ("/preview_id".into(), "missing_target".into())
    );
    // At most MAX_PATH_PREVIEWS are kept: the oldest goes.
    let first = s
        .art_offset_preview(&circle, OffsetOptions::new(1.0))
        .unwrap();
    for _ in 0..MAX_PATH_PREVIEWS {
        s.art_offset_preview(&circle, OffsetOptions::new(1.0))
            .unwrap();
    }
    assert!(!s.art_path_preview_cancel(&first.preview_id));
}

/// Outlining the stroke of a filled circle keeps the circle without it
/// and puts the outline above, filled with the stroke's paint; a node
/// whose only slot is the stroke is replaced and keeps its id. Each is one
/// undo step, and save and reopen keep the outline's evenodd rule.
#[test]
fn outline_stroke_splits_or_replaces_the_node_and_survives_save() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("o.bcarto");
    let mut s = Session::new("Outline");
    let p = page(&mut s);
    let circle = add(
        &mut s,
        &p,
        "Circle",
        &circle_d([200.0, 200.0], 40.0),
        Some(RED),
        4.0,
    );
    let line = add(&mut s, &p, "Line", "M50 400 L150 400", None, 4.0);
    let before = content(&s);

    let records = s.art_outline_stroke_apply(&circle, STROKE, None).unwrap();
    assert_eq!(s.undo_label(), Some("Outline stroke of “Circle”"));
    assert_eq!(records.len(), 2);
    let (kept, outline) = (&records[0], &records[1]);
    assert_eq!(kept.node.id.to_string(), circle);
    assert_eq!(kept.node.appearance.slots().len(), 1, "the fill alone");
    assert!(kept.node.appearance.slots()[0].kind.is_fill());
    assert_ne!(outline.node.id.to_string(), circle);
    assert_eq!(outline.node.name, "Circle outline");
    assert_eq!(outline.index, kept.index + 1, "directly above");
    let slots = outline.node.appearance.slots();
    assert_eq!(slots.len(), 1);
    assert!(slots[0].kind.is_fill());
    assert_eq!(
        slots[0].paint,
        Paint::solid(Color::BLACK),
        "the stroke's paint"
    );
    let ArtKind::Path {
        subpaths,
        fill_rule,
    } = &outline.node.kind
    else {
        panic!("{:?}", outline.node.kind);
    };
    assert_eq!(
        (subpaths.len(), *fill_rule),
        (2, FillRule::Evenodd),
        "a ring"
    );
    tolerance::bounds(
        [158.0, 158.0, 242.0, 242.0],
        outline.bounds_pt,
        Geometry::Derived,
    )
    .assert("outline bounds");
    let outlined = content(&s);
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    s.redo().unwrap();
    assert_eq!(content(&s), outlined);

    let records = s.art_outline_stroke_apply(&line, STROKE, None).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].node.id.to_string(), line, "replaced, same id");
    tolerance::bounds(
        [50.0, 398.0, 150.0, 402.0],
        records[0].bounds_pt,
        Geometry::Derived,
    )
    .assert("line outline bounds");

    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.art_list(None).unwrap(), s.art_list(None).unwrap());
    let outline = reopened.art_get(&outline.node.id.to_string()).unwrap();
    assert!(matches!(
        outline.node.kind,
        ArtKind::Path {
            fill_rule: FillRule::Evenodd,
            ..
        }
    ));
}

/// A scaled node outlines as it draws: its 4 pt stroke is 8 pt wide on
/// the page at scale 2, and the outline keeps the node's transform.
#[test]
fn a_scaled_node_outlines_as_it_draws() {
    let mut s = Session::new("Scaled");
    let p = page(&mut s);
    let line = add(&mut s, &p, "Line", "M0 0 L100 0", None, 4.0);
    s.art_transform(TransformRequest {
        art_ids: vec![line.clone()],
        op: TransformOp::Set {
            transform: [2.0, 0.0, 0.0, 2.0, 100.0, 300.0],
        },
        origin_pt: None,
    })
    .unwrap();
    let r = s.art_outline_stroke_apply(&line, STROKE, None).unwrap();
    assert_eq!(r[0].node.transform, [2.0, 0.0, 0.0, 2.0, 100.0, 300.0]);
    tolerance::bounds(
        [100.0, 296.0, 300.0, 304.0],
        r[0].bounds_pt,
        Geometry::Derived,
    )
    .assert("scaled outline on the page");
}

#[test]
fn bad_targets_and_values_are_refused_without_a_change() {
    let mut s = Session::new("Refusals");
    let p = page(&mut s);
    let circle = add(
        &mut s,
        &p,
        "Circle",
        &circle_d([200.0, 200.0], 40.0),
        Some(RED),
        1.0,
    );
    let open = add(&mut s, &p, "Open", "M0 0 L10 0 L10 10", None, 1.0);
    let thin = add(
        &mut s,
        &p,
        "Fill only",
        &circle_d([400.0, 400.0], 10.0),
        Some(RED),
        0.0,
    );
    let before = content(&s);
    let revision = s.revision();
    let fill = SlotId::LEGACY_FILL.to_string();
    let missing = "00000000-0000-0000-0000-000000000000";
    for (got, want) in [
        (
            refused(s.art_offset_apply(&open, OffsetOptions::new(2.0), None)),
            ("/art_id", "range"),
        ),
        (
            refused(s.art_offset_apply(&circle, OffsetOptions::new(0.0), None)),
            ("/distance_pt", "range"),
        ),
        (
            refused(s.art_offset_apply(&circle, OffsetOptions::new(-40.0), None)),
            ("/distance_pt", "empty_result"),
        ),
        (
            refused(s.art_offset_preview(
                &circle,
                OffsetOptions {
                    miter_limit: 0.5,
                    ..OffsetOptions::new(1.0)
                },
            )),
            ("/miter_limit", "range"),
        ),
        (
            refused(s.art_outline_stroke_apply(&circle, &fill, None)),
            ("/slot_id", "type"),
        ),
        (
            refused(s.art_outline_stroke_apply(&thin, STROKE, None)),
            ("/slot_id", "missing_target"),
        ),
        (
            refused(s.art_outline_stroke_preview(&circle, "nope")),
            ("/slot_id", "missing_target"),
        ),
    ] {
        assert_eq!((got.0.as_str(), got.1.as_str()), want);
    }
    let e = s
        .art_offset_apply(&circle, OffsetOptions::new(-40.0), None)
        .unwrap_err();
    assert!(e.to_string().contains("collapses") || format!("{e:?}").contains("collapses"));
    assert!(matches!(
        s.art_offset_apply(missing, OffsetOptions::new(1.0), None),
        Err(SessionError::ArtNotFound(_))
    ));
    assert_eq!((s.revision(), content(&s)), (revision, before));
    s.set_art_locked(&circle, true).unwrap();
    assert!(matches!(
        s.art_offset_apply(&circle, OffsetOptions::new(1.0), None),
        Err(SessionError::Locked(_))
    ));
    assert!(matches!(
        s.art_outline_stroke_preview(&circle, STROKE),
        Err(SessionError::Locked(_))
    ));
}

#[test]
fn stroke_detail_outlined_open_endpoints_keep_the_ink_and_undo_on_transformed_paths() {
    for affine in [[1., 0., 0., 1., 0., 0.], [1.5, 0.25, 0.5, 2., 20., 40.]] {
        let mut s = Session::new("Illustrated route");
        let page = page(&mut s);
        let line = add(&mut s, &page, "Azimuth", "M0 0 L40 10", None, 2.);
        s.set_art(
            &line,
            serde_json::from_value(serde_json::json!({"transform":affine})).unwrap(),
        )
        .unwrap();
        s.art_appearance_set(
            &line,
            STROKE,
            serde_json::from_value(serde_json::json!({
                "markers":{"end":{"shape":"triangle","size_pt":8.0}},
                "width_profile":[[0,0],[1,4]]
            }))
            .unwrap(),
        )
        .unwrap();
        let before = content(&s);
        let bounds = s.art_get(&line).unwrap().bounds_pt;
        let outlined = s.art_outline_stroke_apply(&line, STROKE, None).unwrap();
        assert_eq!(outlined.len(), 1);
        let node = &outlined[0].node;
        assert_eq!(node.transform, affine);
        assert!(
            node.appearance
                .slots()
                .iter()
                .all(|slot| slot.kind.is_fill())
        );
        assert!(
            matches!(&node.kind,ArtKind::Path {subpaths,..} if subpaths.iter().all(|path| path.closed))
        );
        tolerance::bounds(bounds, outlined[0].bounds_pt, Geometry::Derived)
            .assert("Detailed stroke ink");
        assert_eq!(s.project.schema_version, 6);
        s.undo().unwrap();
        assert_eq!(content(&s), before);
        assert_eq!(s.project.schema_version, 15);
    }
}
