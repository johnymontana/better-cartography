//! Conformance for the #846 adapters: `art.hit.query`,
//! `art.transform.apply`, `art.align.apply` and `art.order.set` through
//! `invoke` do what the direct `Session` calls do, as one undo step, read
//! every argument they declare, and refuse bad input at the argument that
//! holds it without a change.
use serde_json::{Value, json};

use carto_core::art::PageSize;
use carto_core::command::ArtOrder;

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{
    AlignEdge, AlignRequest, AlignTo, Color, PageSpec, RectSpec, Session, TransformOp,
    TransformRequest,
};

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// A session with one A4 page holding three overlapping rectangles:
/// (session, page, [ids bottom first]).
fn session() -> (Session, String, Vec<String>) {
    let mut s = Session::new("Select");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: Some([36.0, 36.0, 36.0, 36.0]),
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let ids = (0..3)
        .map(|i| {
            s.add_rect(
                &page,
                RectSpec {
                    name: None,
                    at_pt: [100.0 + 30.0 * f64::from(i), 100.0 + 50.0 * f64::from(i)],
                    size_pt: [60.0, 40.0],
                    corner_pt: None,
                    fill: Some(Color::rgb(0x33, 0x66, 0x99).into()),
                    stroke: Some(Color::BLACK.into()),
                    stroke_width_pt: Some(1.0),
                    index: None,
                },
            )
            .unwrap()
            .node
            .id
            .to_string()
        })
        .collect();
    s.take_change_events();
    (s, page, ids)
}

/// `operation` with `args` through `invoke` equals `direct` on the same
/// state: the same project, the same undo label, one commit, one undo step;
/// the result is the records `direct` returned.
fn assert_edit_matches(
    operation: &str,
    args: impl Fn(&[String]) -> Value,
    direct: impl Fn(&mut Session, &[String]) -> Vec<crate::ArtRecord>,
) {
    let (mut s, _, ids) = session();
    let before = state(&s);
    let records = direct(&mut s, &ids);
    let after = state(&s);
    assert_ne!(
        after, before,
        "{operation}: the direct call changed nothing"
    );
    let label = s.undo_label().unwrap().to_string();
    s.undo().unwrap();
    assert_eq!(state(&s), before, "{operation}");
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new(operation, args(&ids)),
    ));
    assert_eq!(s.revision(), revision + 1, "{operation}: one commit");
    assert_eq!(s.undo_label(), Some(label.as_str()), "{operation}");
    assert_eq!(
        state(&s),
        after,
        "{operation}: invoke and the direct call differ"
    );
    assert_eq!(
        result,
        result_json(&records).unwrap(),
        "{operation}: the records"
    );
    s.undo().unwrap();
    assert_eq!(state(&s), before, "{operation}: one undo step");
    s.redo().unwrap();
    assert_eq!(state(&s), after, "{operation}");
}

#[test]
fn art_select_adapters_match_session_and_one_history_step() {
    // art.hit.query matches art_hit.
    let (mut s, page, ids) = session();
    let args = json!({"page_id": page, "point_pt": [140.0, 120.0], "tolerance_pt": 2.0});
    let direct = s.art_hit(&page, [140.0, 120.0], 2.0).unwrap();
    assert_eq!(direct.hits[0].art_id.to_string(), ids[0]);
    assert_inspect_matches(
        &mut s,
        "art.hit.query",
        args.clone(),
        result_json(&direct).unwrap(),
    );
    // Its `within` and `include_locked` need a group: art_group_tests reads
    // every argument (#855).
    let _ = args;

    // art.transform.apply: a rotation about the selection's centre and a
    // scale about an origin.
    assert_edit_matches(
        "art.transform.apply",
        |ids| json!({"art_ids": [ids[0], ids[2]], "op": {"type": "rotate", "angle_deg": 30.0}}),
        |s, ids| {
            s.art_transform(TransformRequest {
                art_ids: vec![ids[0].clone(), ids[2].clone()],
                op: TransformOp::Rotate { angle_deg: 30.0 },
                origin_pt: None,
            })
            .unwrap()
        },
    );
    let scale = |ids: &[String]| {
        json!({"art_ids": [ids[1]], "origin_pt": [0.0, 0.0],
            "op": {"type": "scale", "sx": 2.0, "sy": 2.0, "keep_stroke_width": true}})
    };
    assert_edit_matches("art.transform.apply", scale, |s, ids| {
        s.art_transform(TransformRequest {
            art_ids: vec![ids[1].clone()],
            op: TransformOp::Scale {
                sx: 2.0,
                sy: 2.0,
                keep_stroke_width: true,
            },
            origin_pt: Some([0.0, 0.0]),
        })
        .unwrap()
    });
    let (mut s, _, ids) = session();
    assert_reads_every_argument(&mut s, "art.transform.apply", scale(&ids));

    // art.align.apply: aligned left to the selection, and distributed.
    assert_edit_matches(
        "art.align.apply",
        |ids| json!({"art_ids": ids, "edge": "left", "to": "selection"}),
        |s, ids| {
            s.art_align(AlignRequest {
                art_ids: ids.to_vec(),
                edge: AlignEdge::Left,
                to: AlignTo::Selection,
                distribute: false,
            })
            .unwrap()
        },
    );
    let distribute = |ids: &[String]| json!({"art_ids": ids, "edge": "center", "to": "margins", "distribute": true});
    assert_edit_matches("art.align.apply", distribute, |s, ids| {
        s.art_align(AlignRequest {
            art_ids: ids.to_vec(),
            edge: AlignEdge::Center,
            to: AlignTo::Margins,
            distribute: true,
        })
        .unwrap()
    });
    let (mut s, _, ids) = session();
    assert_reads_every_argument(&mut s, "art.align.apply", distribute(&ids));

    // art.order.set.
    let order = |ids: &[String]| json!({"art_ids": [ids[0]], "order": "front"});
    assert_edit_matches("art.order.set", order, |s, ids| {
        s.art_order(&ids[..1], ArtOrder::Front).unwrap()
    });
    let (mut s, _, ids) = session();
    assert_reads_every_argument(&mut s, "art.order.set", order(&ids));
    // ids[0] is in front now: the same again is unchanged.
    let revision = s.revision();
    assert_eq!(
        invoke_approved(&mut s, InvokeRequest::new("art.order.set", order(&ids))),
        Outcome::Unchanged { revision }
    );
}

#[test]
fn art_select_rows_refuse_bad_input_without_a_change() {
    let (mut s, page, ids) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.hit.query",
            json!({"page_id": page, "point_pt": [1.0, 1.0], "tolerance_pt": -1.0}),
            "/tolerance_pt",
            "range",
        ),
        (
            "art.hit.query",
            json!({"page_id": missing, "point_pt": [1.0, 1.0], "tolerance_pt": 1.0}),
            "/page_id",
            "missing_target",
        ),
        (
            "art.hit.query",
            json!({"page_id": page, "point_pt": [1.0], "tolerance_pt": 1.0}),
            "/point_pt",
            "type",
        ),
        (
            "art.transform.apply",
            json!({"art_ids": [ids[0]], "op": {"type": "scale", "sx": 0.0, "sy": 1.0}}),
            "/op/sx",
            "range",
        ),
        (
            "art.transform.apply",
            json!({"art_ids": [ids[0]],
                "op": {"type": "set", "transform": [1.0, 2.0, 2.0, 4.0, 0.0, 0.0]}}),
            "/op/transform",
            "range",
        ),
        (
            "art.transform.apply",
            json!({"art_ids": [ids[0]], "op": {"type": "spin", "turns": 1}}),
            "/op",
            "type",
        ),
        (
            "art.transform.apply",
            json!({"art_ids": [ids[0], missing], "op": {"type": "rotate", "angle_deg": 5.0}}),
            "/art_ids/1",
            "missing_target",
        ),
        (
            "art.transform.apply",
            json!({"art_ids": [], "op": {"type": "rotate", "angle_deg": 5.0}}),
            "/art_ids",
            "range",
        ),
        (
            "art.align.apply",
            json!({"art_ids": [ids[0], ids[1]], "edge": "left", "distribute": true}),
            "/art_ids",
            "range",
        ),
        (
            "art.align.apply",
            json!({"art_ids": [ids[0]], "edge": "diagonal"}),
            "/edge",
            "enum",
        ),
        (
            "art.order.set",
            json!({"art_ids": [ids[0]], "order": "up"}),
            "/order",
            "enum",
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
    assert_eq!(state(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision);
    // A locked node in the selection is denied for `unlocked`, whole.
    s.set_art_locked(&ids[1], true).unwrap();
    let locked = state(&s);
    for (operation, args) in [
        (
            "art.transform.apply",
            json!({"art_ids": [ids[0], ids[1]], "op": {"type": "move", "dx_pt": 5.0, "dy_pt": 0.0}}),
        ),
        (
            "art.align.apply",
            json!({"art_ids": [ids[0], ids[1]], "edge": "top"}),
        ),
        (
            "art.order.set",
            json!({"art_ids": [ids[0], ids[1]], "order": "back"}),
        ),
    ] {
        assert_eq!(
            invoke_approved(&mut s, InvokeRequest::new(operation, args)),
            Outcome::Denied {
                diagnostic: None,
                reason_code: "prerequisite.unlocked".into(),
                scope: operation.into(),
            }
        );
    }
    assert_eq!(state(&s), locked);
}

#[test]
fn snap_and_guide_adapters_share_the_page_and_one_undo() {
    use crate::{GuideEdit, SnapRequest};
    let (mut s, page, ids) = session();
    let before = state(&s);
    let revision = s.revision();
    let guide = json!({"type":"add","guide":{"axis":"horizontal","position_pt":85.03937}});
    assert_eq!(
        successful(invoke_approved(
            &mut s,
            InvokeRequest::new(
                "page.guide.set",
                json!({"page_id":page,"expected_revision":revision,"edit":guide})
            )
        )),
        json!(true)
    );
    let pages = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("page.tree.list", json!({})),
    ));
    assert_eq!(pages[0]["id"], page);
    assert_eq!(pages[0]["guides"], json!([guide["guide"]]));
    let with_guide = state(&s);
    for zoom in [0.25, 1., 4.] {
        let query = json!({"point_pt":[100.,85.03937+5./zoom],
            "exclude":ids,"settings":{"zoom":zoom,"grid_spacing_pt":2.}});
        let expected = s
            .snap(
                &page,
                serde_json::from_value::<SnapRequest>(query.clone()).unwrap(),
            )
            .unwrap();
        assert_eq!(expected.point_pt, [100., 85.03937]);
        assert_eq!(
            expected.y.unwrap().source,
            crate::SnapSource::Guide { index: 0 }
        );
        assert_eq!(
            successful(invoke_approved(
                &mut s,
                InvokeRequest::new("art.snap.query", json!({"page_id":page,"request":query}))
            )),
            result_json(&expected).unwrap()
        );
        let outside = s.snap(&page,serde_json::from_value(json!({"point_pt":[50.,85.03937+7./zoom],"settings":{"zoom":zoom,"items":false}})).unwrap()).unwrap();
        assert!(outside.y.is_none());
    }
    assert_eq!(state(&s), with_guide);
    let moved = GuideEdit::Move {
        index: 0,
        position_pt: 120.,
    };
    assert!(s.edit_page_guide(&page, revision, moved.clone()).is_err());
    assert!(s.edit_page_guide(&page, s.revision(), moved).unwrap());
    assert!(
        s.edit_page_guide(&page, s.revision(), GuideEdit::Remove { index: 0 })
            .unwrap()
    );
    assert_eq!(state(&s), before);
    s.undo().unwrap();
    assert_eq!(s.page_list()[0].guides[0].position_pt, 120.);
    s.undo().unwrap();
    assert_eq!(state(&s), with_guide);
    s.undo().unwrap();
    assert_eq!(state(&s), before);
}
