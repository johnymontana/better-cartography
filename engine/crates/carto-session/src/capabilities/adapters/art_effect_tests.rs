//! Conformance for the `art.effect.*` adapters (#885): each row's path
//! through `invoke` does what the direct `Session` call does, as one undo
//! step, reads every argument it declares, and reports a missing node or
//! effect as `missing_target`, a locked node as the unmet `unlocked`
//! prerequisite and a bad value at the argument that holds it, without a
//! change.
use serde_json::{Value, json};

use carto_core::art::PageSize;
use carto_core::color::ColorValue;

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, EffectKindName, EffectPatch, EffectSpec, PageSpec, RectSpec, Session};

/// The project without revisions, with every effect id the session did not
/// start with replaced by `"new"` (an add makes a fresh id each time).
fn state(s: &Session, known: &[String]) -> Value {
    let mut v = crate::revision::content_json(&s.project_json().unwrap());
    for page in v["pages"].as_array_mut().unwrap() {
        for item in page["items"].as_array_mut().unwrap() {
            let Some(effects) = item["appearance"]
                .get_mut("effects")
                .and_then(Value::as_array_mut)
            else {
                continue;
            };
            for effect in effects {
                if !known.iter().any(|k| effect["id"] == k.as_str()) {
                    effect["id"] = json!("new");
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

/// A session with one A4 page holding a 72 pt square with a drop shadow
/// and a blur: (session, art id, effect ids).
fn session() -> (Session, String, Vec<String>) {
    let mut s = Session::new("Effects");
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
        .add_rect(
            &page,
            RectSpec {
                name: Some("Box".into()),
                at_pt: [100.0, 100.0],
                size_pt: [72.0, 72.0],
                corner_pt: None,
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
    s.art_effect_add(&art, EffectSpec::new(EffectKindName::DropShadow))
        .unwrap();
    s.art_effect_add(&art, EffectSpec::new(EffectKindName::Blur))
        .unwrap();
    let ids = effect_ids(&s, &art);
    s.take_change_events();
    (s, art, ids)
}

fn effect_ids(s: &Session, art: &str) -> Vec<String> {
    s.art_effect_get(art)
        .unwrap()
        .effects
        .iter()
        .map(|e| e.id().to_string())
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
    assert_eq!(label, "Edit appearance of “Box”", "{operation}");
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
fn art_effect_get_matches_session() {
    let (mut s, art, ids) = session();
    let direct = result_json(&s.art_effect_get(&art).unwrap()).unwrap();
    assert_eq!(direct["name"], "Box");
    assert_eq!(direct["effects"][0]["id"], ids[0]);
    assert_eq!(direct["effects"][0]["kind"]["type"], "drop_shadow");
    assert_eq!(direct["effects"][1]["kind"]["radius_pt"], 4.0);
    assert_inspect_matches(&mut s, "art.effect.get", json!({"art_id": art}), direct);
    assert_reads_every_argument(&mut s, "art.effect.get", json!({"art_id": art}));
}

#[test]
fn art_effect_adapters_match_session_and_one_history_step() {
    let (mut s, art, ids) = session();
    // Add a shadow, with every argument.
    let args = json!({"art_id": art, "kind": "drop_shadow", "dx_pt": 6.0, "dy_pt": -3.0,
        "blur_pt": 8.0, "color": "#ff0000", "opacity": 0.75, "enabled": false, "index": 0});
    let id = art.clone();
    assert_edit_matches(&mut s, &ids, "art.effect.add", args.clone(), &move |s| {
        s.art_effect_add(
            &id,
            EffectSpec {
                dx_pt: Some(6.0),
                dy_pt: Some(-3.0),
                blur_pt: Some(8.0),
                color: Some(ColorValue::rgb(Color::rgb(0xff, 0, 0))),
                opacity: Some(0.75),
                enabled: Some(false),
                index: Some(0),
                ..EffectSpec::new(EffectKindName::DropShadow)
            },
        )
        .unwrap();
    });
    let added = successful(s.invoke(InvokeRequest::new("art.effect.add", args.clone())));
    assert_eq!(
        added,
        result_json(&s.art_effect_get(&art).unwrap().effects[0]).unwrap()
    );
    assert_eq!(added["enabled"], false);
    s.undo().unwrap();
    // Every declared argument is read, even when the kind refuses one.
    let mut every = args;
    every["radius_pt"] = json!(3.0);
    every["size_pt"] = json!(6.0);
    every["choke"] = json!(0.5);
    every["blend"] = json!("multiply");
    assert_reads_every_argument(&mut s, "art.effect.add", every);
    // Add a blur, with its arguments.
    let args = json!({"art_id": art, "kind": "blur", "radius_pt": 3.0});
    let id = art.clone();
    assert_edit_matches(&mut s, &ids, "art.effect.add", args.clone(), &move |s| {
        s.art_effect_add(
            &id,
            EffectSpec {
                radius_pt: Some(3.0),
                ..EffectSpec::new(EffectKindName::Blur)
            },
        )
        .unwrap();
    });
    // Set a shadow, with every argument but the blur's.
    let args = json!({"art_id": art, "effect_id": ids[0], "dx_pt": 1.0, "dy_pt": 1.5,
        "blur_pt": 0.0, "color": "#0000ff", "opacity": 1.0, "enabled": false});
    let (id, effect) = (art.clone(), ids[0].clone());
    assert_edit_matches(&mut s, &ids, "art.effect.set", args.clone(), &move |s| {
        let patch: EffectPatch = serde_json::from_value(json!({"dx_pt": 1.0, "dy_pt": 1.5,
            "blur_pt": 0.0, "color": "#0000ff", "opacity": 1.0, "enabled": false}))
        .unwrap();
        assert!(s.art_effect_set(&id, &effect, patch).unwrap());
    });
    let mut every = args.clone();
    every["radius_pt"] = json!(3.0);
    every["size_pt"] = json!(6.0);
    every["choke"] = json!(0.5);
    every["blend"] = json!("multiply");
    assert_reads_every_argument(&mut s, "art.effect.set", every);
    // Made, the same edit again changes nothing.
    successful(s.invoke(InvokeRequest::new("art.effect.set", args.clone())));
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new("art.effect.set", args)),
        Outcome::Unchanged { revision }
    );
    s.undo().unwrap();
    // A blur's radius.
    let args = json!({"art_id": art, "effect_id": ids[1], "radius_pt": 10.0});
    let (id, effect) = (art.clone(), ids[1].clone());
    assert_edit_matches(&mut s, &ids, "art.effect.set", args.clone(), &move |s| {
        let patch = EffectPatch {
            radius_pt: Some(10.0),
            ..EffectPatch::default()
        };
        assert!(s.art_effect_set(&id, &effect, patch).unwrap());
    });
    // Remove.
    let args = json!({"art_id": art, "effect_id": ids[0]});
    let (id, effect) = (art.clone(), ids[0].clone());
    assert_edit_matches(&mut s, &ids, "art.effect.remove", args.clone(), &move |s| {
        assert!(s.art_effect_remove(&id, &effect).unwrap());
    });
    assert_reads_every_argument(&mut s, "art.effect.remove", args);
    assert_eq!(effect_ids(&s, &art), [ids[1].clone()]);
}

#[test]
fn art_effect_rows_report_missing_targets_locks_and_bad_values() {
    let (mut s, art, ids) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.effect.get",
            json!({"art_id": missing}),
            "/art_id",
            "missing_target",
        ),
        (
            "art.effect.add",
            json!({"art_id": missing, "kind": "blur"}),
            "/art_id",
            "missing_target",
        ),
        (
            "art.effect.set",
            json!({"art_id": art, "effect_id": missing, "enabled": false}),
            "/effect_id",
            "missing_target",
        ),
        (
            "art.effect.remove",
            json!({"art_id": art, "effect_id": "not a uuid"}),
            "/effect_id",
            "missing_target",
        ),
        (
            "art.effect.add",
            json!({"art_id": art, "kind": "drop_shadow", "dx_pt": 200.0}),
            "/dx_pt",
            "range",
        ),
        (
            "art.effect.add",
            json!({"art_id": art, "kind": "drop_shadow", "opacity": -0.5}),
            "/opacity",
            "range",
        ),
        (
            "art.effect.add",
            json!({"art_id": art, "kind": "drop_shadow", "radius_pt": 2.0}),
            "/radius_pt",
            "range",
        ),
        (
            "art.effect.add",
            json!({"art_id": art, "kind": "blur", "blur_pt": 2.0}),
            "/blur_pt",
            "range",
        ),
        (
            "art.effect.add",
            json!({"art_id": art, "kind": "drop_shadow",
                "color": {"model": "cmyk", "c": 0, "m": 0, "y": 0, "k": 200}}),
            // The row's schema refuses it before the session does.
            "/color/k",
            "range",
        ),
        (
            "art.effect.set",
            json!({"art_id": art, "effect_id": ids[1], "radius_pt": -1.0}),
            "/radius_pt",
            "range",
        ),
        (
            "art.effect.set",
            json!({"art_id": art, "effect_id": ids[1], "dx_pt": 1.0}),
            "/dx_pt",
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
    // A locked node refuses every edit, and its effects can be read.
    s.set_art_locked(&art, true).unwrap();
    let revision = s.revision();
    for (operation, args) in [
        ("art.effect.add", json!({"art_id": art, "kind": "blur"})),
        (
            "art.effect.set",
            json!({"art_id": art, "effect_id": ids[0], "enabled": false}),
        ),
        (
            "art.effect.remove",
            json!({"art_id": art, "effect_id": ids[0]}),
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
    successful(s.invoke(InvokeRequest::new("art.effect.get", json!({"art_id": art}))));
}

#[test]
fn layer_edge_effects_preserve_original_style_and_undo() {
    use carto_core::{Crs, Layer, Project, VectorSource, VectorStyle};
    let mut project = Project::new("Atlas");
    let coast = Layer::vector(
        "Coast",
        VectorSource::Table {
            table: "coast".into(),
            geometry_column: "geom".into(),
            crs: Crs::WGS84,
            derived: None,
        },
        VectorStyle::default(),
    );
    let id = coast.id.to_string();
    let mut session = Session::new("Atlas");
    project.replace_layers(vec![coast]);
    session
        .load_project_json(&project.to_json().unwrap())
        .unwrap();
    let content = |s: &Session| crate::revision::content_json(&s.project_json().unwrap());
    let before = content(&session);
    let inspect = json!({"layer_id":id});
    let record = result_json(&session.layer_effect_get(&id).unwrap()).unwrap();
    assert_inspect_matches(&mut session, "layer.effect.get", inspect.clone(), record);
    assert_reads_every_argument(&mut session, "layer.effect.get", inspect);
    let args = json!({"layer_id":id, "expected_revision": session.revision(),
        "edit":{"op":"add", "spec":{"kind":"inner_glow","choke":0.5,"size_pt":9,"blend":"screen"}}});
    assert_eq!(
        successful(session.invoke(InvokeRequest::new("layer.effect.set", args.clone()))),
        true
    );
    let after = content(&session);
    assert_eq!(after["layers"][0]["style"], before["layers"][0]["style"]);
    assert_eq!(after["layers"][0]["effects"][0]["kind"]["size_pt"], 9.0);
    assert_eq!(after["schema_version"], 11);
    session.undo().unwrap();
    assert_eq!(content(&session), before);
    session.redo().unwrap();
    assert_eq!(content(&session), after);
    // The registry checks every argument, including a revision that is now stale.
    assert_reads_every_argument(&mut session, "layer.effect.set", args);
}
