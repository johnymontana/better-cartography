//! Conformance for the `color.swatch.*` adapters (#854): each row's path
//! through `invoke` does what the direct `Session` call does, as one undo
//! step, and reads every argument it declares.
use serde_json::{Value, json};

use carto_core::art::{PT_PER_MM, PageSize};
use carto_core::color::{ColorValue, PaintRef};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::find;
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::policy::{Rule, rule_for};
use crate::{Color, PageSpec, RectSpec, Session, SwatchPatch, SwatchSpec};

/// The project without revisions, with swatch ids renumbered in order (an
/// add makes a fresh id each time), and the paints' links to match.
fn state(s: &Session) -> Value {
    let mut v = crate::revision::content_json(&s.project_json().unwrap());
    let Some(swatches) = v.get_mut("swatches").and_then(Value::as_array_mut) else {
        return v;
    };
    let ids: Vec<Value> = swatches.iter().map(|s| s["id"].clone()).collect();
    for (n, swatch) in swatches.iter_mut().enumerate() {
        swatch["id"] = json!(n);
    }
    let text = serde_json::to_string(&v).unwrap();
    let text = ids.iter().enumerate().fold(text, |t, (n, id)| {
        t.replace(&format!("\"swatch\":{id}"), &format!("\"swatch\":{n}"))
    });
    serde_json::from_str(&text).unwrap()
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

fn reflex_blue() -> Value {
    json!({"model": "spot", "name": "Reflex Blue", "tint": 100.0, "alternate": "#001489"})
}

/// A session with one A4 page holding a rectangle filled from a global
/// Reflex Blue swatch: (session, swatch id, art id).
fn session() -> (Session, String, String) {
    let mut s = Session::new("Colour");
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
    let blue = s
        .swatch_add(SwatchSpec {
            name: "Reflex Blue".into(),
            value: serde_json::from_value(reflex_blue()).unwrap(),
            global: true,
        })
        .unwrap();
    let art = s
        .add_rect(
            &page,
            RectSpec {
                name: Some("Box".into()),
                at_pt: [20.0 * PT_PER_MM, 20.0 * PT_PER_MM],
                size_pt: [50.0 * PT_PER_MM, 30.0 * PT_PER_MM],
                corner_pt: None,
                fill: Some(PaintRef::Swatch { swatch: blue.id }),
                stroke: Some(Color::BLACK.into()),
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, blue.id.to_string(), art)
}

/// The edit `direct` makes, made through `invoke` instead: the same state
/// after, the same undo label, one undo step and one revision.
fn assert_edit_matches(s: &mut Session, operation: &str, args: Value, direct: fn(&mut Session)) {
    let before = state(s);
    direct(s);
    let after = state(s);
    assert_ne!(
        after, before,
        "{operation}: the direct call changed nothing"
    );
    let label = s.undo_label().unwrap().to_string();
    s.undo().unwrap();
    assert_eq!(state(s), before, "{operation}");
    let revision = s.revision();
    successful(invoke_approved(s, InvokeRequest::new(operation, args)));
    assert_eq!(s.revision(), revision + 1, "{operation}: one commit");
    assert_eq!(s.undo_label(), Some(label.as_str()), "{operation}");
    assert_eq!(
        state(s),
        after,
        "{operation}: invoke and the direct call differ"
    );
    s.undo().unwrap();
    assert_eq!(state(s), before, "{operation}: one undo step");
    s.redo().unwrap();
    assert_eq!(state(s), after, "{operation}");
}

fn first_swatch(s: &Session) -> String {
    s.swatch_list()[0].id.to_string()
}

#[test]
fn color_swatch_list_matches_session() {
    let (mut s, id, _) = session();
    let direct = result_json(&s.swatch_list()).unwrap();
    assert_eq!(direct[0]["id"], id);
    assert_eq!(direct[0]["value"], reflex_blue());
    assert_inspect_matches(&mut s, "color.swatch.list", json!({}), direct);
    assert_reads_every_argument(&mut s, "color.swatch.list", json!({}));
}

#[test]
fn color_adapters_match_session_and_one_history_step() {
    // Add, with every argument.
    let (mut s, _, _) = session();
    let navy = json!({"model": "cmyk", "c": 100.0, "m": 72.0, "y": 0.0, "k": 6.0,
        "profile": "Coated FOGRA39"});
    let args = json!({"name": " Navy ", "value": navy, "global": false});
    assert_edit_matches(&mut s, "color.swatch.add", args.clone(), |s| {
        s.swatch_add(SwatchSpec {
            name: " Navy ".into(),
            value: ColorValue::Cmyk {
                c: 100.0,
                m: 72.0,
                y: 0.0,
                k: 6.0,
                profile: Some("Coated FOGRA39".into()),
            },
            global: false,
        })
        .unwrap();
    });
    assert_eq!(s.undo_label(), Some("Add swatch"));
    s.undo().unwrap();
    let result = successful(s.invoke(InvokeRequest::new("color.swatch.add", args.clone())));
    assert_eq!(result, result_json(&s.swatch_list()[1]).unwrap());
    assert_eq!(result["name"], "Navy");
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "color.swatch.add", args);
    // Set: the linked rectangle is repainted in the same step.
    let (mut s, id, art) = session();
    let lighter = json!({"model": "spot", "name": "Reflex Blue", "tint": 40.0,
        "alternate": "#001489"});
    let args = json!({"swatch_id": id, "name": "Blue", "value": lighter, "global": true});
    assert_edit_matches(&mut s, "color.swatch.set", args.clone(), |s| {
        let id = first_swatch(s);
        let patch: SwatchPatch = serde_json::from_value(json!({"name": "Blue",
            "value": {"model": "spot", "name": "Reflex Blue", "tint": 40.0,
            "alternate": "#001489"}, "global": true}))
        .unwrap();
        assert!(s.swatch_set(&id, patch).unwrap());
    });
    assert_eq!(s.undo_label(), Some("Edit swatch"));
    let fill = s
        .art_get(&art)
        .unwrap()
        .node
        .appearance
        .fill_paint()
        .cloned();
    assert_eq!(fill.unwrap().color(), Color::rgb(153, 161, 208));
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new("color.swatch.set", args.clone())),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "color.swatch.set", args);
    // Remove: staged, one step that unlinks the rectangle.
    let (mut s, id, art) = session();
    let args = json!({"swatch_id": id});
    assert!(matches!(
        rule_for(find("color.swatch.remove").unwrap()),
        Rule::Approve { .. }
    ));
    assert_edit_matches(&mut s, "color.swatch.remove", args.clone(), |s| {
        let id = first_swatch(s);
        s.swatch_remove(&id).unwrap();
    });
    assert_eq!(s.undo_label(), Some("Remove swatch"));
    let fill = s
        .art_get(&art)
        .unwrap()
        .node
        .appearance
        .fill_paint()
        .cloned();
    assert_eq!(fill.unwrap().swatch(), None, "unlinked");
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "color.swatch.remove", args);
}

#[test]
fn color_rows_report_missing_swatches_and_bad_values() {
    let (mut s, id, art) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "color.swatch.set",
            json!({"swatch_id": missing, "name": "x"}),
            "/swatch_id",
            "missing_target",
        ),
        (
            "color.swatch.remove",
            json!({"swatch_id": missing}),
            "/swatch_id",
            "missing_target",
        ),
        (
            "color.swatch.add",
            json!({"name": "Bad", "value": {"model": "cmyk", "c": 101.0, "m": 0.0,
                "y": 0.0, "k": 0.0}}),
            "/value/c",
            "range",
        ),
        (
            "color.swatch.add",
            json!({"name": "Blue again", "value": reflex_blue()}),
            "/value/name",
            "range",
        ),
        (
            "color.swatch.set",
            json!({"swatch_id": id, "global": false}),
            "/global",
            "range",
        ),
        (
            "art.node.set",
            json!({"art_id": art, "fill": {"swatch": missing}}),
            "/fill",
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
            "{operation}"
        );
    }
    assert_eq!(s.revision(), revision, "nothing was committed");
    // A fill given as a swatch or as CMYK, through art.node.set.
    successful(s.invoke(InvokeRequest::new(
        "art.node.set",
        json!({"art_id": art, "fill": {"model": "cmyk", "c": 100.0, "m": 72.0, "y": 0.0,
            "k": 6.0}, "stroke": {"swatch": id}}),
    )));
    let node = s.art_get(&art).unwrap().node;
    assert_eq!(
        node.appearance.fill_paint().unwrap().value(),
        &ColorValue::cmyk(100.0, 72.0, 0.0, 6.0)
    );
    assert_eq!(
        node.appearance.stroke().unwrap().paint().swatch(),
        Some(id.parse().unwrap())
    );
}
