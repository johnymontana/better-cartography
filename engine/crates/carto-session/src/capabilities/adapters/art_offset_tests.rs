//! Conformance for the #889 adapters: `art.offset.preview|apply`,
//! `art.outline_stroke.preview|apply` and `art.path_preview.cancel`
//! through `invoke` do what the direct `Session` calls do, apply as one
//! undo step, read every argument they declare, and refuse bad input,
//! stale previews and locks without a change.
use serde_json::{Value, json};

use carto_core::art::PageSize;
use carto_core::art::offset::OffsetOptions;
use carto_core::display_list::LineJoin;

use crate::capabilities::conformance::{assert_reads_every_argument, invoke_approved};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, PageSpec, PathSpec, Session};

const STROKE: &str = "00000000-0000-4000-8000-000000000002";
const FILL: &str = "00000000-0000-4000-8000-000000000001";

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

fn invoke(s: &mut Session, id: &str, args: Value) -> Outcome {
    invoke_approved(s, InvokeRequest::new(id, args))
}

/// An r40 circle filled red with a 4 pt black stroke, an open line and a
/// far circle: (session, [circle, line, far]).
fn session() -> (Session, [String; 3]) {
    let mut s = Session::new("Offsets");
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
    let mut add = |name: &str, d: String, fill: bool| {
        s.add_path(
            &page,
            PathSpec {
                name: Some(name.into()),
                subpaths: None,
                svg_d: Some(d),
                at_pt: None,
                fill_rule: None,
                fill: fill.then(|| Color::rgb(0xcc, 0x33, 0x33).into()),
                stroke: Some(Color::BLACK.into()),
                stroke_width_pt: Some(4.0),
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string()
    };
    let circle = add(
        "Circle",
        crate::art_boolean::tests::circle_d([200.0, 200.0], 40.0),
        true,
    );
    let line = add("Line", "M50 400 L150 400".into(), false);
    let far = add(
        "Far",
        crate::art_boolean::tests::circle_d([400.0, 600.0], 10.0),
        true,
    );
    s.take_change_events();
    (s, [circle, line, far])
}

/// One commit, the undo label `label`, and undo back to `before`.
fn assert_one_step(s: &mut Session, revision: u64, label: &str, before: &Value) {
    assert_eq!(s.revision(), revision + 1, "{label}: one commit");
    assert_eq!(s.undo_label(), Some(label));
    s.undo().unwrap();
    assert_eq!(&state(s), before, "{label}: one undo step");
    s.redo().unwrap();
}

/// `text` with every id of a node `ids` does not hold written `NEW`.
fn without_new_ids(mut text: String, keep: &[&String], records: &Value) -> String {
    for r in records.as_array().unwrap() {
        let id = r["node"]["id"].as_str().unwrap().to_string();
        if !keep.contains(&&id) {
            text = text.replace(&id, "NEW");
        }
    }
    text
}

#[test]
fn art_offset_adapters_match_session_and_one_history_step() {
    let (mut s, [circle, line, _]) = session();
    let flat = state(&s);
    let options = OffsetOptions {
        distance_pt: 2.5,
        join: LineJoin::Round,
        miter_limit: 4.0,
    };
    let args = json!({"art_id": circle, "distance_pt": 2.5, "join": "round", "miter_limit": 4.0});

    // art.offset.preview: what the session previews, nothing changed.
    let direct = s.art_offset_preview(&circle, options).unwrap();
    let revision = s.revision();
    let preview = successful(invoke(&mut s, "art.offset.preview", args.clone()));
    assert_eq!(state(&s), flat, "a preview changes nothing");
    assert_eq!(s.revision(), revision);
    assert_eq!(preview["nodes"], result_json(&direct.nodes).unwrap());
    assert_eq!(preview["operation"], "offset");
    let preview_id = preview["preview_id"].as_str().unwrap().to_string();

    // art.offset.apply with it: exactly the preview, one step.
    let mut with_preview = args.clone();
    with_preview["preview_id"] = json!(preview_id);
    let result = successful(invoke(&mut s, "art.offset.apply", with_preview.clone()));
    assert_eq!(result[0]["node"], preview["nodes"][0]);
    assert_one_step(&mut s, revision, "Offset “Circle” by 2.5 pt", &flat);
    s.undo().unwrap();
    // Without one, the same as the direct call.
    let direct = s.art_offset_apply(&circle, options, None).unwrap();
    let direct_state = state(&s);
    s.undo().unwrap();
    let revision = s.revision();
    let result = successful(invoke(&mut s, "art.offset.apply", args.clone()));
    assert_eq!(result, result_json(&direct).unwrap());
    assert_eq!(state(&s), direct_state);
    assert_one_step(&mut s, revision, "Offset “Circle” by 2.5 pt", &flat);
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.offset.preview", args.clone());
    assert_reads_every_argument(&mut s, "art.offset.apply", with_preview);
    assert_eq!(state(&s), flat, "a used-up preview_id changed nothing");

    // art.outline_stroke.preview and apply: the stroke becomes a ring above
    // the circle, which keeps its fill.
    let args = json!({"art_id": circle, "slot_id": STROKE});
    let direct = s.art_outline_stroke_preview(&circle, STROKE).unwrap();
    let preview = successful(invoke(&mut s, "art.outline_stroke.preview", args.clone()));
    assert_eq!(state(&s), flat);
    assert_eq!(preview["operation"], "outline_stroke");
    assert_eq!(preview["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(preview["nodes"][0], result_json(&direct.nodes[0]).unwrap());
    let mut with_preview = args.clone();
    with_preview["preview_id"] = preview["preview_id"].clone();
    let revision = s.revision();
    let result = successful(invoke(
        &mut s,
        "art.outline_stroke.apply",
        with_preview.clone(),
    ));
    assert_eq!(result[1]["node"], preview["nodes"][1]);
    assert_one_step(&mut s, revision, "Outline stroke of “Circle”", &flat);
    s.undo().unwrap();
    let direct = s.art_outline_stroke_apply(&circle, STROKE, None).unwrap();
    let direct_state = state(&s).to_string();
    let direct_json = result_json(&direct).unwrap();
    s.undo().unwrap();
    let result = successful(invoke(&mut s, "art.outline_stroke.apply", args.clone()));
    assert_eq!(
        without_new_ids(state(&s).to_string(), &[&circle], &result),
        without_new_ids(direct_state, &[&circle], &direct_json)
    );
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.outline_stroke.preview", args.clone());
    assert_reads_every_argument(&mut s, "art.outline_stroke.apply", with_preview);
    assert_eq!(state(&s), flat);

    // The open line's only slot is its stroke: replaced, same id.
    let result = successful(invoke(
        &mut s,
        "art.outline_stroke.apply",
        json!({"art_id": line, "slot_id": STROKE}),
    ));
    assert_eq!(result.as_array().unwrap().len(), 1);
    assert_eq!(result[0]["node"]["id"], json!(line));
    s.undo().unwrap();

    // art.path_preview.cancel drops a preview once.
    let preview = successful(invoke(
        &mut s,
        "art.offset.preview",
        json!({"art_id": circle, "distance_pt": 1.0}),
    ));
    let cancel = json!({"preview_id": preview["preview_id"]});
    // No revision moves, so invoke reports it unchanged; the preview is
    // gone after it.
    assert!(matches!(
        invoke(&mut s, "art.path_preview.cancel", cancel.clone()),
        Outcome::Unchanged { .. }
    ));
    assert!(!s.art_path_preview_cancel(preview["preview_id"].as_str().unwrap()));
    assert_reads_every_argument(&mut s, "art.path_preview.cancel", cancel);
    assert_eq!(state(&s), flat);
}

#[test]
fn art_offset_rows_refuse_bad_input_stale_previews_and_locks_without_a_change() {
    let (mut s, [circle, line, far]) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.offset.apply",
            json!({"art_id": line, "distance_pt": 2.0}),
            "/art_id",
            "range",
        ),
        (
            "art.offset.apply",
            json!({"art_id": circle, "distance_pt": 0.0}),
            "/distance_pt",
            "range",
        ),
        (
            "art.offset.preview",
            json!({"art_id": circle, "distance_pt": -40.0}),
            "/distance_pt",
            "empty_result",
        ),
        (
            "art.offset.apply",
            json!({"art_id": circle, "distance_pt": 1.0, "miter_limit": 0.5}),
            "/miter_limit",
            "range",
        ),
        (
            "art.offset.apply",
            json!({"art_id": missing, "distance_pt": 1.0}),
            "/art_id",
            "missing_target",
        ),
        (
            "art.outline_stroke.apply",
            json!({"art_id": circle, "slot_id": FILL}),
            "/slot_id",
            "type",
        ),
        (
            "art.outline_stroke.preview",
            json!({"art_id": circle, "slot_id": missing}),
            "/slot_id",
            "missing_target",
        ),
        (
            "art.offset.apply",
            json!({"art_id": circle, "distance_pt": 1.0, "preview_id": "nope"}),
            "/preview_id",
            "missing_target",
        ),
    ] {
        let outcome = invoke(&mut s, operation, args.clone());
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
    // An unknown join is refused before anything runs.
    let outcome = invoke(
        &mut s,
        "art.offset.apply",
        json!({"art_id": circle, "distance_pt": 1.0, "join": "mitre"}),
    );
    assert!(
        matches!(outcome, Outcome::ValidationError { .. }),
        "{}",
        outcome.to_json()
    );
    assert_eq!(state(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision);

    // A preview the document moved past is stale_revision at apply.
    let preview = successful(invoke(
        &mut s,
        "art.offset.preview",
        json!({"art_id": circle, "distance_pt": 2.0}),
    ));
    s.set_art_locked(&far, true).unwrap();
    let moved = state(&s);
    let outcome = invoke(
        &mut s,
        "art.offset.apply",
        json!({"art_id": circle, "distance_pt": 2.0, "preview_id": preview["preview_id"]}),
    );
    assert_eq!(
        outcome,
        Outcome::StaleRevision {
            expected: revision,
            actual: s.revision(),
        }
    );
    assert_eq!(state(&s), moved);

    // A locked node is denied for `unlocked`.
    s.set_art_locked(&circle, true).unwrap();
    let locked = state(&s);
    for (operation, args) in [
        (
            "art.offset.apply",
            json!({"art_id": circle, "distance_pt": 1.0}),
        ),
        (
            "art.outline_stroke.apply",
            json!({"art_id": circle, "slot_id": STROKE}),
        ),
    ] {
        assert_eq!(
            invoke(&mut s, operation, args),
            Outcome::Denied {
                diagnostic: None,
                reason_code: "prerequisite.unlocked".into(),
                scope: operation.into(),
            }
        );
    }
    assert_eq!(state(&s), locked);
}
