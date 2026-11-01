//! Conformance for the #882 adapters: `art.mask.add`, `art.mask.set` and
//! `art.mask.remove` through `invoke` do what the direct `Session` calls
//! do, as one undo step, read every argument they declare, and refuse bad
//! input, cycles and locks without a change.
use serde_json::{Value, json};

use carto_core::art::{MaskKind, PageSize};

use crate::capabilities::conformance::{assert_reads_every_argument, invoke_approved};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, PageSpec, RectSpec, Session};

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// A session with one A4 page holding group “Group 1” of a blue and a
/// grey rectangle, and a rectangle outside it: (session, group, [blue,
/// grey, outside]).
fn session() -> (Session, String, [String; 3]) {
    let mut s = Session::new("Masks");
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
    let mut rect = |x: f64, color: Color| {
        s.add_rect(
            &page,
            RectSpec {
                name: None,
                at_pt: [x, 100.0],
                size_pt: [120.0, 80.0],
                corner_pt: None,
                fill: Some(color.into()),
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
    let blue = rect(100.0, Color::rgb(0x33, 0x66, 0x99));
    let grey = rect(100.0, Color::rgb(0x80, 0x80, 0x80));
    let outside = rect(400.0, Color::BLACK);
    let g = s
        .art_group(&[blue.clone(), grey.clone()], None)
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, g, [blue, grey, outside])
}

/// One commit, the undo label `label`, and undo back to `before`.
fn assert_one_step(s: &mut Session, revision: u64, label: &str, before: &Value) {
    assert_eq!(s.revision(), revision + 1, "{label}: one commit");
    assert_eq!(s.undo_label(), Some(label));
    s.undo().unwrap();
    assert_eq!(&state(s), before, "{label}: one undo step");
    s.redo().unwrap();
}

#[test]
fn art_mask_adapters_match_session_and_one_history_step() {
    let (mut s, g, [_, grey, _]) = session();
    // art.mask.add: the same tree and record as art_mask_make.
    let flat = state(&s);
    let direct = s
        .art_mask_make(&g, Some(&grey), MaskKind::Luminance, true, true)
        .unwrap();
    let masked = state(&s);
    s.undo().unwrap();
    let args = json!({"art_id": g, "by": grey, "kind": "luminance", "invert": true, "clip": true});
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.mask.add", args.clone()),
    ));
    assert_eq!(result, result_json(&direct).unwrap());
    assert_eq!(state(&s), masked);
    assert_one_step(&mut s, revision, "Mask “Group 1”", &flat);

    // art.mask.set.
    let direct = s
        .art_mask_set(&g, Some(MaskKind::Alpha), Some(false), Some(true))
        .unwrap();
    let changed = state(&s);
    s.undo().unwrap();
    let set = json!({"art_id": g, "kind": "alpha", "invert": false, "clip": true});
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.mask.set", set.clone()),
    ));
    assert_eq!(result, result_json(&direct).unwrap());
    assert_eq!(state(&s), changed);
    assert_one_step(&mut s, revision, "Change mask of “Group 1”", &masked);
    assert_reads_every_argument(&mut s, "art.mask.set", set);
    s.undo().unwrap();
    assert_eq!(state(&s), masked);

    // art.mask.remove.
    let direct = s.art_mask_release(&g).unwrap();
    assert_eq!(state(&s), flat);
    s.undo().unwrap();
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.mask.remove", json!({"art_id": g})),
    ));
    assert_eq!(result, result_json(&direct).unwrap());
    assert_eq!(state(&s), flat);
    assert_one_step(&mut s, revision, "Release mask of “Group 1”", &masked);
    assert_reads_every_argument(&mut s, "art.mask.remove", json!({"art_id": g}));
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.mask.add", args);
}

#[test]
fn art_mask_rows_refuse_bad_input_and_locks_without_a_change() {
    let (mut s, g, [blue, _, outside]) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.mask.add",
            json!({"art_id": g, "by": outside}),
            "/by",
            "range",
        ),
        // The group itself: a cycle.
        (
            "art.mask.add",
            json!({"art_id": g, "by": g}),
            "/by",
            "range",
        ),
        ("art.mask.add", json!({"art_id": blue}), "/art_id", "range"),
        (
            "art.mask.add",
            json!({"art_id": g, "by": missing}),
            "/by",
            "missing_target",
        ),
        (
            "art.mask.add",
            json!({"art_id": g, "kind": "colour"}),
            "/kind",
            "enum",
        ),
        ("art.mask.set", json!({"art_id": g}), "/art_id", "range"),
        (
            "art.mask.remove",
            json!({"art_id": blue}),
            "/art_id",
            "range",
        ),
        (
            "art.mask.remove",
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
    assert_eq!(state(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision);
    // A locked group is denied for `unlocked`.
    s.set_art_locked(&g, true).unwrap();
    let locked = state(&s);
    for (operation, args) in [
        ("art.mask.add", json!({"art_id": g})),
        ("art.mask.set", json!({"art_id": g, "invert": true})),
        ("art.mask.remove", json!({"art_id": g})),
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
