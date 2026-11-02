//! Conformance for the `art.appearance.*` adapters (#866): each row's path
//! through `invoke` does what the direct `Session` call does, as one undo
//! step, reads every argument it declares, and reports a missing node or
//! slot as `missing_target`, a locked node as the unmet `unlocked`
//! prerequisite and a bad slot value at the argument that holds it,
//! without a change.
use serde_json::{Value, json};

use carto_core::art::PageSize;
use carto_core::color::PaintRef;
use carto_core::display_list::{BlendMode, LineCap, LineJoin};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{
    Color, PageSpec, PathSpec, Session, SlotKindName, SlotPatch, SlotSpec, StrokeAlignRequest,
};

/// The project without revisions, with every appearance slot id the
/// session did not start with replaced by `"new"` (an add makes a fresh id
/// each time).
fn state(s: &Session, known: &[String]) -> Value {
    let mut v = crate::revision::content_json(&s.project_json().unwrap());
    for page in v["pages"].as_array_mut().unwrap() {
        for item in page["items"].as_array_mut().unwrap() {
            let Some(slots) = item["appearance"]
                .get_mut("slots")
                .and_then(Value::as_array_mut)
            else {
                continue;
            };
            for slot in slots {
                if !known.iter().any(|k| slot["id"] == k.as_str()) {
                    slot["id"] = json!("new");
                }
            }
        }
    }
    v
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// A session with one A4 page holding an open line stroked 4 pt white,
/// cased with a 2 pt #333 stroke on top: (session, art id, slot ids).
fn session() -> (Session, String, Vec<String>) {
    let mut s = Session::new("Appearance");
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
                name: Some("Road".into()),
                subpaths: None,
                svg_d: Some("M20 100 L190 100".into()),
                at_pt: None,
                fill_rule: None,
                fill: None,
                stroke: Some(Color::WHITE.into()),
                stroke_width_pt: Some(4.0),
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    s.art_appearance_add(
        &art,
        SlotSpec {
            width_pt: Some(2.0),
            ..SlotSpec::new(SlotKindName::Stroke, Color::rgb(0x33, 0x33, 0x33).into())
        },
    )
    .unwrap();
    let slots = slot_ids(&s, &art);
    s.take_change_events();
    (s, art, slots)
}

fn slot_ids(s: &Session, art: &str) -> Vec<String> {
    s.art_appearance_get(art)
        .unwrap()
        .slots
        .iter()
        .map(|slot| slot.id.to_string())
        .collect()
}

/// The edit `direct` makes, made through `invoke` instead: the same state
/// after, the same undo label, one undo step and one revision.
fn assert_edit_matches(
    s: &mut Session,
    known: &[String],
    operation: &str,
    args: Value,
    direct: &dyn Fn(&mut Session),
) {
    let before = state(s, known);
    direct(s);
    let after = state(s, known);
    assert_ne!(
        after, before,
        "{operation}: the direct call changed nothing"
    );
    let label = s.undo_label().unwrap().to_string();
    assert_eq!(label, "Edit appearance of “Road”", "{operation}");
    s.undo().unwrap();
    assert_eq!(state(s, known), before, "{operation}");
    let revision = s.revision();
    successful(invoke_approved(s, InvokeRequest::new(operation, args)));
    assert_eq!(s.revision(), revision + 1, "{operation}: one commit");
    assert_eq!(s.undo_label(), Some(label.as_str()), "{operation}");
    assert_eq!(
        state(s, known),
        after,
        "{operation}: invoke and the direct call differ"
    );
    s.undo().unwrap();
    assert_eq!(state(s, known), before, "{operation}: one undo step");
    s.redo().unwrap();
    assert_eq!(state(s, known), after, "{operation}");
    s.undo().unwrap();
}

#[test]
fn art_appearance_get_matches_session() {
    let (mut s, art, slots) = session();
    let direct = result_json(&s.art_appearance_get(&art).unwrap()).unwrap();
    assert_eq!(direct["name"], "Road");
    assert_eq!(direct["slots"][0]["id"], slots[0]);
    assert_eq!(direct["slots"][1]["kind"]["width_pt"], 2.0);
    assert_inspect_matches(&mut s, "art.appearance.get", json!({"art_id": art}), direct);
    assert_reads_every_argument(&mut s, "art.appearance.get", json!({"art_id": art}));
}

#[test]
fn art_appearance_adapters_match_session_and_one_history_step() {
    let (mut s, art, slots) = session();
    // Add, with every argument.
    let args = json!({"art_id": art, "kind": "stroke", "paint": "#ff000080",
        "width_pt": 6.0, "cap": "round", "join": "bevel", "dash": [6.0, 2.0],
        "align": "center", "width_profile": [[0,0],[0.5,6],[1,0]],
        "markers":{"end":{"shape":"triangle","size_pt":8}},
        "opacity": 0.5, "blend": "multiply", "enabled": false,
        "overprint": true, "index": 0});
    let id = art.clone();
    assert_edit_matches(
        &mut s,
        &slots,
        "art.appearance.add",
        args.clone(),
        &move |s| {
            s.art_appearance_add(
                &id,
                SlotSpec {
                    width_pt: Some(6.0),
                    cap: Some(LineCap::Round),
                    join: Some(LineJoin::Bevel),
                    dash: Some(vec![6.0, 2.0]),
                    align: Some(StrokeAlignRequest::Center),
                    width_profile: Some(vec![[0., 0.], [0.5, 6.], [1., 0.]]),
                    markers: Some(carto_core::art::stroke_detail::StrokeMarkers {
                        start: None,
                        end: Some(carto_core::art::stroke_detail::StrokeMarker {
                            shape: carto_core::MarkerShape::Triangle,
                            size_pt: 8.,
                        }),
                    }),
                    opacity: Some(0.5),
                    blend: Some(BlendMode::Multiply),
                    enabled: Some(false),
                    overprint: Some(true),
                    index: Some(0),
                    ..SlotSpec::new(
                        SlotKindName::Stroke,
                        PaintRef::Value(serde_json::from_value(json!("#ff000080")).unwrap()),
                    )
                },
            )
            .unwrap();
        },
    );
    let added = successful(s.invoke(InvokeRequest::new("art.appearance.add", args.clone())));
    assert_eq!(
        added,
        result_json(&s.art_appearance_get(&art).unwrap().slots[0]).unwrap()
    );
    assert_eq!(added["kind"]["dash"], json!([6.0, 2.0]));
    assert_eq!(added["kind"]["width_profile"][1], json!([0.5, 6.0]));
    assert_eq!(added["kind"]["markers"]["end"]["shape"], "triangle");
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.appearance.add", args);
    s.undo().unwrap();
    // Set, with every argument.
    let args = json!({"art_id": art, "slot_id": slots[1], "paint": "#000000",
        "width_pt": 1.5, "cap": "square", "join": "round", "dash": [3.0, 1.0],
        "align": "center", "width_profile": [[0,2],[1,3]],
        "markers": {"start":{"shape":"diamond","size_pt":5}},
        "opacity": 0.75, "blend": "screen", "enabled": true,
        "overprint": true});
    let (id, slot) = (art.clone(), slots[1].clone());
    assert_edit_matches(
        &mut s,
        &slots,
        "art.appearance.set",
        args.clone(),
        &move |s| {
            let patch: SlotPatch = serde_json::from_value(json!({"paint": "#000000",
            "width_pt": 1.5, "cap": "square", "join": "round", "dash": [3.0, 1.0],
            "align": "center", "width_profile": [[0,2],[1,3]],
        "markers": {"start":{"shape":"diamond","size_pt":5}},
        "opacity": 0.75, "blend": "screen", "enabled": true,
            "overprint": true}))
            .unwrap();
            assert!(s.art_appearance_set(&id, &slot, patch).unwrap());
        },
    );
    assert_reads_every_argument(&mut s, "art.appearance.set", args.clone());
    // The same edit again changes nothing; a null dash clears it.
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new("art.appearance.set", args)),
        Outcome::Unchanged { revision }
    );
    successful(s.invoke(InvokeRequest::new(
        "art.appearance.set",
        json!({"art_id": art, "slot_id": slots[1], "dash": null}),
    )));
    let record = s.art_appearance_get(&art).unwrap();
    let kind = serde_json::to_value(&record.slots[1].kind).unwrap();
    assert!(kind.get("dash").is_none(), "{kind}");
    s.undo().unwrap();
    s.undo().unwrap();
    // Remove.
    let args = json!({"art_id": art, "slot_id": slots[0]});
    let (id, slot) = (art.clone(), slots[0].clone());
    assert_edit_matches(
        &mut s,
        &slots,
        "art.appearance.remove",
        args.clone(),
        &move |s| {
            assert!(s.art_appearance_remove(&id, &slot).unwrap());
        },
    );
    assert_reads_every_argument(&mut s, "art.appearance.remove", args);
    s.undo().unwrap();
    // Reorder, and back.
    let args = json!({"art_id": art, "slot_ids": [slots[1], slots[0]]});
    let (id, order) = (art.clone(), [slots[1].clone(), slots[0].clone()]);
    assert_edit_matches(
        &mut s,
        &slots,
        "art.appearance.set_order",
        args.clone(),
        &move |s| {
            assert!(
                s.art_appearance_reorder(&id, &[&order[0], &order[1]])
                    .unwrap()
            );
        },
    );
    assert_reads_every_argument(&mut s, "art.appearance.set_order", args);
    assert_eq!(slot_ids(&s, &art), [slots[1].clone(), slots[0].clone()]);
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new(
            "art.appearance.set_order",
            json!({"art_id": art, "slot_ids": [slots[1], slots[0]]})
        )),
        Outcome::Unchanged { revision }
    );
}

#[test]
fn art_appearance_rows_report_missing_targets_locks_and_bad_slots() {
    let (mut s, art, slots) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.appearance.get",
            json!({"art_id": missing}),
            "/art_id",
            "missing_target",
        ),
        (
            "art.appearance.add",
            json!({"art_id": missing, "kind": "fill", "paint": "#ffffff"}),
            "/art_id",
            "missing_target",
        ),
        (
            "art.appearance.set",
            json!({"art_id": art, "slot_id": missing, "opacity": 0.5}),
            "/slot_id",
            "missing_target",
        ),
        (
            "art.appearance.remove",
            json!({"art_id": art, "slot_id": "not a uuid"}),
            "/slot_id",
            "missing_target",
        ),
        (
            "art.appearance.add",
            json!({"art_id": art, "kind": "stroke", "paint": "#ffffff", "opacity": 1.5}),
            "/opacity",
            "range",
        ),
        (
            "art.appearance.add",
            json!({"art_id": art, "kind": "stroke", "paint": "#ffffff", "dash": [1.0]}),
            "/dash",
            "range",
        ),
        (
            "art.appearance.add",
            json!({"art_id": art, "kind": "fill", "paint": "#ffffff", "width_pt": 2.0}),
            "/width_pt",
            "range",
        ),
        (
            "art.appearance.add",
            json!({"art_id": art, "kind": "stroke", "paint": {"swatch": missing}}),
            "/paint",
            "range",
        ),
        (
            "art.appearance.add",
            json!({"art_id": art, "kind": "stroke", "paint": "#ffffff", "width_profile": [[0,0],[0.5,6]]}),
            "/width_profile",
            "range",
        ),
        (
            "art.appearance.set",
            json!({"art_id": art, "slot_id": slots[0], "width_pt": -1.0}),
            "/width_pt",
            "range",
        ),
        (
            "art.appearance.set_order",
            json!({"art_id": art, "slot_ids": [slots[0]]}),
            "/slot_ids",
            "range",
        ),
        (
            "art.appearance.set_order",
            json!({"art_id": art, "slot_ids": [slots[0], slots[0]]}),
            "/slot_ids",
            "range",
        ),
    ] {
        let outcome = invoke_approved(&mut s, InvokeRequest::new(operation, args));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{operation}: {}", outcome.to_json());
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            (path, code),
            "{operation}: {}",
            errors[0].message
        );
    }
    assert_eq!(s.revision(), revision, "nothing was committed");
    // A locked node refuses every edit, and its appearance can be read.
    s.set_art_locked(&art, true).unwrap();
    let revision = s.revision();
    for (operation, args) in [
        (
            "art.appearance.add",
            json!({"art_id": art, "kind": "fill", "paint": "#ffffff"}),
        ),
        (
            "art.appearance.set",
            json!({"art_id": art, "slot_id": slots[0], "opacity": 0.5}),
        ),
        (
            "art.appearance.remove",
            json!({"art_id": art, "slot_id": slots[0]}),
        ),
        (
            "art.appearance.set_order",
            json!({"art_id": art, "slot_ids": [slots[1], slots[0]]}),
        ),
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
    assert_eq!(s.revision(), revision);
    successful(s.invoke(InvokeRequest::new(
        "art.appearance.get",
        json!({"art_id": art}),
    )));
}
