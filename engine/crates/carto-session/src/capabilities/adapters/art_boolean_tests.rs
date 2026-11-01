//! Conformance for the #873 adapters: `art.boolean.apply`,
//! `art.compound.group` and `art.compound.ungroup` through `invoke` do what
//! the direct `Session` calls do, as one undo step, read every argument
//! they declare, and refuse bad input and locks without a change.
use serde_json::{Value, json};

use carto_core::art::boolean::BooleanOp;
use carto_core::art::{FillRule, PageSize};

use crate::capabilities::conformance::{assert_reads_every_argument, invoke_approved};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, PageSpec, PathSpec, RectSpec, Session};

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// `state` with each of `ids` (new nodes) written as `NEW<i>`, so two
/// results made the same way compare equal.
fn state_as(s: &Session, ids: &[String]) -> String {
    let mut text = state(s).to_string();
    for (i, id) in ids.iter().enumerate() {
        text = text.replace(id, &format!("NEW{i}"));
    }
    text
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// An r40 circle at (100, 100) and a 60 × 40 rectangle over its right
/// side, and a rectangle far away: (session, [circle, rect, far]).
fn session() -> (Session, [String; 3]) {
    let mut s = Session::new("Booleans");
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
    let circle = s
        .add_path(
            &page,
            PathSpec {
                name: Some("Circle".into()),
                subpaths: None,
                svg_d: Some(crate::art_boolean::tests::circle_d([100.0, 100.0], 40.0)),
                at_pt: None,
                fill_rule: None,
                fill: Some(Color::rgb(0xcc, 0x33, 0x33).into()),
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let mut rect = |at: [f64; 2]| {
        s.add_rect(
            &page,
            RectSpec {
                name: None,
                at_pt: at,
                size_pt: [60.0, 40.0],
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
    };
    let (r, far) = (rect([110.0, 80.0]), rect([400.0, 400.0]));
    s.take_change_events();
    (s, [circle, r, far])
}

/// One commit, the undo label `label`, and undo back to `before`.
fn assert_one_step(s: &mut Session, revision: u64, label: &str, before: &Value) {
    assert_eq!(s.revision(), revision + 1, "{label}: one commit");
    assert_eq!(s.undo_label(), Some(label));
    s.undo().unwrap();
    assert_eq!(&state(s), before, "{label}: one undo step");
    s.redo().unwrap();
}

fn new_id(result: &Value) -> String {
    result["node"]["id"].as_str().unwrap().to_string()
}

#[test]
fn art_boolean_adapters_match_session_and_one_history_step() {
    let (mut s, [circle, r, _]) = session();
    let flat = state(&s);
    for op in BooleanOp::ALL {
        // art.boolean.apply: the same tree and record as art_boolean.
        let ids = vec![circle.clone(), r.clone()];
        let direct = s.art_boolean(op, &ids).unwrap();
        let direct_state = state_as(&s, &[direct.node.id.to_string()]);
        s.undo().unwrap();
        let args = json!({"op": op.name(), "art_ids": ids});
        let revision = s.revision();
        let result = successful(invoke_approved(
            &mut s,
            InvokeRequest::new("art.boolean.apply", args.clone()),
        ));
        let id = new_id(&result);
        assert_eq!(
            state_as(&s, std::slice::from_ref(&id)),
            direct_state,
            "{op:?}"
        );
        let mut record = direct;
        record.node.id = id.parse().unwrap();
        assert_eq!(result, result_json(&record).unwrap(), "{op:?} record");
        let label = format!("{} “Rectangle 1”", op.verb());
        assert_one_step(&mut s, revision, &label, &flat);
        s.undo().unwrap();
        assert_reads_every_argument(&mut s, "art.boolean.apply", args);
        s.undo().unwrap();
        assert_eq!(state(&s), flat);
    }

    // art.compound.group.
    let ids = vec![r.clone(), circle.clone()];
    let direct = s.art_compound_make(&ids, FillRule::Evenodd).unwrap();
    let direct_state = state_as(&s, &[direct.node.id.to_string()]);
    s.undo().unwrap();
    let args = json!({"art_ids": ids, "fill_rule": "evenodd"});
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.compound.group", args.clone()),
    ));
    let compound = new_id(&result);
    assert_eq!(state_as(&s, std::slice::from_ref(&compound)), direct_state);
    assert_eq!(result["node"]["kind"]["fill_rule"], "evenodd");
    assert_one_step(&mut s, revision, "Make compound path “Rectangle 1”", &flat);
    let made = state(&s);

    // art.compound.ungroup.
    let direct = s.art_compound_release(&compound).unwrap();
    let pieces: Vec<String> = direct.iter().map(|r| r.node.id.to_string()).collect();
    let direct_state = state_as(&s, &pieces);
    s.undo().unwrap();
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.compound.ungroup", json!({"art_id": compound})),
    ));
    let got: Vec<String> = result.as_array().unwrap().iter().map(new_id).collect();
    assert_eq!(got.len(), 2);
    assert_eq!(state_as(&s, &got), direct_state);
    assert_one_step(
        &mut s,
        revision,
        "Release compound path “Rectangle 1”",
        &made,
    );
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.compound.ungroup", json!({"art_id": compound}));
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(state(&s), flat);
    assert_reads_every_argument(&mut s, "art.compound.group", args);
}

#[test]
fn art_boolean_rows_refuse_bad_input_and_locks_without_a_change() {
    let (mut s, [circle, r, far]) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.boolean.apply",
            json!({"op": "intersect", "art_ids": [circle, far]}),
            "/art_ids",
            "empty_result",
        ),
        (
            "art.boolean.apply",
            json!({"op": "union", "art_ids": [circle]}),
            "/art_ids",
            "range",
        ),
        (
            "art.boolean.apply",
            json!({"op": "union", "art_ids": [circle, missing]}),
            "/art_ids/1",
            "missing_target",
        ),
        (
            "art.compound.group",
            json!({"art_ids": [r], "fill_rule": "nonzero"}),
            "/art_ids",
            "range",
        ),
        (
            "art.compound.ungroup",
            json!({"art_id": circle}),
            "/art_id",
            "range",
        ),
        (
            "art.compound.ungroup",
            json!({"art_id": r}),
            "/art_id",
            "type",
        ),
        (
            "art.compound.ungroup",
            json!({"art_id": missing}),
            "/art_id",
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
    // An unknown op or fill rule is refused before anything runs.
    for (operation, args) in [
        (
            "art.boolean.apply",
            json!({"op": "minus", "art_ids": [circle, r]}),
        ),
        (
            "art.compound.group",
            json!({"art_ids": [circle, r], "fill_rule": "winding"}),
        ),
    ] {
        let outcome = invoke_approved(&mut s, InvokeRequest::new(operation, args.clone()));
        assert!(
            matches!(outcome, Outcome::ValidationError { .. }),
            "{operation} {args}: {}",
            outcome.to_json()
        );
    }
    assert_eq!(state(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision);
    // A locked operand is denied for `unlocked`.
    s.set_art_locked(&r, true).unwrap();
    let locked = state(&s);
    for (operation, args) in [
        (
            "art.boolean.apply",
            json!({"op": "union", "art_ids": [circle, r]}),
        ),
        (
            "art.compound.group",
            json!({"art_ids": [circle, r], "fill_rule": "evenodd"}),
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
