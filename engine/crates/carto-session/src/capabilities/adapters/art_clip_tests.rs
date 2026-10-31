//! Conformance for the #879 adapters: `art.clip.add` and `art.clip.remove`
//! through `invoke` do what the direct `Session` calls do, as one undo
//! step, read every argument they declare, and refuse bad input and locks
//! without a change.
use serde_json::{Value, json};

use carto_core::art::PageSize;

use crate::capabilities::conformance::{assert_reads_every_argument, invoke_approved};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, PageSpec, PathSpec, RectSpec, Session};

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// A session with one A4 page holding group “Group 1” of a rectangle and
/// an ellipse path, and a rectangle outside it: (session, group, [rect,
/// ellipse, outside]).
fn session() -> (Session, String, [String; 3]) {
    let mut s = Session::new("Clips");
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
    let mut rect = |x: f64| {
        s.add_rect(
            &page,
            RectSpec {
                name: None,
                at_pt: [x, 100.0],
                size_pt: [120.0, 80.0],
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
    let (r, outside) = (rect(100.0), rect(400.0));
    let ellipse = s
        .add_path(
            &page,
            PathSpec {
                name: Some("Ellipse".into()),
                subpaths: None,
                svg_d: Some(
                    "M 100 30 C 100 46.57 77.61 60 50 60 C 22.39 60 0 46.57 0 30 \
                     C 0 13.43 22.39 0 50 0 C 77.61 0 100 13.43 100 30 Z"
                        .into(),
                ),
                at_pt: Some([110.0, 110.0]),
                fill_rule: None,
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
    let g = s
        .art_group(&[r.clone(), ellipse.clone()], None)
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, g, [r, ellipse, outside])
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
fn art_clip_adapters_match_session_and_one_history_step() {
    let (mut s, g, [_, ellipse, _]) = session();
    // art.clip.add: the same tree and record as art_clip_make.
    let flat = state(&s);
    let direct = s.art_clip_make(&g, Some(&ellipse)).unwrap();
    let clipped = state(&s);
    s.undo().unwrap();
    let args = json!({"art_id": g, "by": ellipse});
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.clip.add", args.clone()),
    ));
    assert_eq!(result, result_json(&direct).unwrap());
    assert_eq!(state(&s), clipped);
    assert_one_step(&mut s, revision, "Clip “Group 1”", &flat);

    // art.clip.remove.
    let direct = s.art_clip_release(&g).unwrap();
    assert_eq!(state(&s), flat);
    s.undo().unwrap();
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.clip.remove", json!({"art_id": g})),
    ));
    assert_eq!(result, result_json(&direct).unwrap());
    assert_eq!(state(&s), flat);
    assert_one_step(&mut s, revision, "Release clip of “Group 1”", &clipped);
    assert_reads_every_argument(&mut s, "art.clip.remove", json!({"art_id": g}));
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.clip.add", args);
}

#[test]
fn art_clip_rows_refuse_bad_input_and_locks_without_a_change() {
    let (mut s, g, [r, _, outside]) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.clip.add",
            json!({"art_id": g, "by": outside}),
            "/by",
            "range",
        ),
        (
            "art.clip.add",
            json!({"art_id": g, "by": g}),
            "/by",
            "range",
        ),
        ("art.clip.add", json!({"art_id": r}), "/art_id", "range"),
        (
            "art.clip.add",
            json!({"art_id": g, "by": missing}),
            "/by",
            "missing_target",
        ),
        ("art.clip.remove", json!({"art_id": r}), "/art_id", "range"),
        (
            "art.clip.remove",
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
        ("art.clip.add", json!({"art_id": g})),
        ("art.clip.remove", json!({"art_id": g})),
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
