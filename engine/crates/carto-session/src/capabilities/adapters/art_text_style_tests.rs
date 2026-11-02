//! Conformance for the text style adapters (#867): each row's path through
//! `invoke` does what the direct `Session` call does, as one undo step,
//! reads every argument it declares, and refuses bad input at the argument
//! that holds it without a change.
use serde_json::{Value, json};

use carto_core::art::{FontSpec, PageSize, TextProp, TextStyleKind};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{PageSpec, Session, TextSpec, TextStyleProps, TextStyleSpec, TextStyleUpdate};

/// The document, its text style ids renumbered in order (a style added
/// through `invoke` and directly gets a fresh id each time).
fn state(s: &Session) -> Value {
    let v = crate::revision::content_json(&s.project_json().unwrap());
    let mut text = v.to_string();
    for (i, style) in s.text_style_list().iter().enumerate() {
        text = text.replace(&style.style.id.to_string(), &format!("style-{i}"));
    }
    serde_json::from_str(&text).unwrap()
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// An A4 page with two titles and the style "Heading" (36 pt):
/// (session, first title, second title).
fn session() -> (Session, String, String) {
    let mut s = Session::new("Styles");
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
    let mut title = |content: &str, y: f64| {
        s.add_text(
            &page,
            TextSpec {
                name: None,
                at_pt: [60.0, y],
                content: content.into(),
                font: FontSpec::new("Georgia", 24.0),
                align: None,
                tracking_pt: None,
                fill: None,
                index: None,
                frame: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string()
    };
    let a = title("Larkspur Range", 120.0);
    let b = title("Pinnacle Peak", 240.0);
    s.text_style_add(TextStyleSpec {
        name: "Heading".into(),
        size_pt: Some(36.0),
        ..TextStyleSpec::default()
    })
    .unwrap();
    s.take_change_events();
    (s, a, b)
}

fn assert_edit_matches(
    s: &mut Session,
    operation: &str,
    args: Value,
    direct: &dyn Fn(&mut Session),
) {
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

#[test]
fn text_style_list_matches_session() {
    let (mut s, a, _) = session();
    s.text_apply_style(&a, Some("Heading"), None).unwrap();
    s.take_change_events();
    let direct = result_json(&s.text_style_list()).unwrap();
    assert_eq!(direct[0]["style"]["name"], "Heading");
    assert_eq!(direct[0]["resolved"]["size_pt"], 36.0);
    assert_eq!(direct[0]["text_count"], 1);
    assert_inspect_matches(&mut s, "art.text_style.list", json!({}), direct);
    assert_reads_every_argument(&mut s, "art.text_style.list", json!({}));
}

#[test]
fn text_style_adapters_match_session_and_one_history_step() {
    // Add, every argument.
    let (mut s, _, _) = session();
    let args = json!({"name": "Body", "kind": "paragraph", "based_on": "Heading",
        "font": "Helvetica", "size_pt": 11.0, "weight": 400, "italic": false,
        "tracking_pt": 0.25, "fill": "#333333", "leading_pt": 14.0, "align": "left",
        "space_before_pt": 2.0, "space_after_pt": 4.0, "indent_pt": 6.0});
    let add = |s: &mut Session| {
        s.text_style_add(TextStyleSpec {
            name: "Body".into(),
            kind: Some(TextStyleKind::Paragraph),
            based_on: Some("Heading".into()),
            font: Some("Helvetica".into()),
            size_pt: Some(11.0),
            weight: Some(400),
            italic: Some(false),
            tracking_pt: Some(0.25),
            fill: Some(crate::Color::rgb(0x33, 0x33, 0x33).into()),
            leading_pt: Some(14.0),
            align: Some(carto_core::art::TextAlign::Left),
            space_before_pt: Some(2.0),
            space_after_pt: Some(4.0),
            indent_pt: Some(6.0),
        })
        .unwrap();
    };
    assert_edit_matches(&mut s, "art.text_style.add", args.clone(), &add);
    assert_eq!(s.undo_label(), Some("Add text style “Body”"));
    s.undo().unwrap();
    let revision = s.revision();
    assert_reads_every_argument(&mut s, "art.text_style.add", args);
    assert_eq!(s.revision(), revision + 1);

    // Apply a paragraph style; set a range; reset an override.
    let (mut s, a2, _) = session();
    let apply = json!({"art_id": a2, "style_id": "Heading"});
    let id = a2.clone();
    assert_edit_matches(&mut s, "art.text.apply_style", apply, &move |s| {
        assert!(s.text_apply_style(&id, Some("Heading"), None).unwrap());
    });
    s.text_style_add(TextStyleSpec {
        name: "Emphasis".into(),
        kind: Some(TextStyleKind::Character),
        italic: Some(true),
        ..TextStyleSpec::default()
    })
    .unwrap();
    let id = a2.clone();
    let apply =
        json!({"art_id": a2, "style_id": "Emphasis", "range": [9, 14], "keep_overrides": true});
    assert_edit_matches(&mut s, "art.text.apply_style", apply.clone(), &move |s| {
        assert!(
            s.text_apply_style_with_overrides(&id, Some("Emphasis"), Some([9, 14]), true)
                .unwrap()
        );
    });
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.text.apply_style", apply);
    let range = json!({"art_id": a2, "range": [0, 8], "size_pt": 30.0, "weight": 700});
    let id = a2.clone();
    assert_edit_matches(&mut s, "art.text.set_range", range, &move |s| {
        let props = TextStyleProps {
            size_pt: Some(30.0),
            weight: Some(700),
            ..TextStyleProps::default()
        };
        assert!(s.text_set_range(&id, Some([0, 8]), props).unwrap());
    });
    // Every argument of set_range: a whole-text edit without a range
    // cannot take one, so the full call gives the character values only on
    // a range and is refused at its first paragraph value.
    let full = json!({"art_id": a2, "range": [0, 8], "font": "Georgia", "size_pt": 20.0,
        "weight": 500, "italic": true, "tracking_pt": 1.0, "fill": "#cc0000",
        "leading_pt": 30.0, "align": "center", "space_before_pt": 1.0,
        "space_after_pt": 1.0, "indent_pt": 1.0});
    let revision = s.revision();
    assert_reads_every_argument(&mut s, "art.text.set_range", full);
    assert_eq!(
        s.revision(),
        revision,
        "refused: a paragraph value with a range"
    );
    // The size of the whole text by hand, then reset to Heading's.
    let id = a2.clone();
    s.text_set_range(
        &id,
        None,
        TextStyleProps {
            size_pt: Some(48.0),
            ..TextStyleProps::default()
        },
    )
    .unwrap();
    let reset = json!({"art_id": a2, "property": "size_pt"});
    assert_edit_matches(&mut s, "art.text.remove_override", reset, &move |s| {
        assert!(s.text_reset_override(&id, TextProp::SizePt, None).unwrap());
    });
    let full = json!({"art_id": a2, "property": "size_pt", "range": [0, 8]});
    assert_reads_every_argument(&mut s, "art.text.remove_override", full);

    // Set: the style and both titles in one step; unset clears a property.
    let (mut s, a, b) = session();
    s.text_apply_style(&a, Some("Heading"), None).unwrap();
    s.text_apply_style(&b, Some("Heading"), None).unwrap();
    let set = json!({"style_id": "Heading", "size_pt": 60.0, "unset": ["align"]});
    assert_edit_matches(&mut s, "art.text_style.set", set, &|s| {
        let update = TextStyleUpdate {
            size_pt: Some(Some(60.0)),
            align: Some(None),
            ..TextStyleUpdate::default()
        };
        assert!(s.text_style_set("Heading", update).unwrap());
    });
    // Every argument: based on itself is refused, but every one is read.
    let full = json!({"style_id": "Heading", "name": "Title", "based_on": "Heading",
        "font": "Georgia", "size_pt": 40.0, "weight": 700, "italic": false,
        "tracking_pt": 0.5, "fill": "#112233", "leading_pt": 44.0, "align": "center",
        "space_before_pt": 0.0, "space_after_pt": 0.0, "indent_pt": 0.0,
        "unset": ["weight"]});
    let revision = s.revision();
    assert_reads_every_argument(&mut s, "art.text_style.set", full);
    assert_eq!(s.revision(), revision, "refused: based on itself");

    // Remove: both titles unlinked, keeping their values, in one step.
    assert_edit_matches(
        &mut s,
        "art.text_style.remove",
        json!({"style_id": "Heading"}),
        &|s| s.text_style_remove("Heading").unwrap(),
    );
    s.undo().unwrap();
    s.text_style_add(TextStyleSpec {
        name: "Replacement".into(),
        ..TextStyleSpec::default()
    })
    .unwrap();
    let replace =
        json!({"style_id": "Heading", "replacement": "Replacement", "only_if_unused": false});
    assert_edit_matches(&mut s, "art.text_style.remove", replace.clone(), &|s| {
        s.text_style_delete("Heading", Some("Replacement")).unwrap();
    });
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.text_style.remove", replace);
}

#[test]
fn text_style_rows_refuse_bad_input_without_a_change() {
    let (mut s, a, _) = session();
    s.text_apply_style(&a, Some("Heading"), None).unwrap();
    let rect = s
        .add_rect(
            &s.page_list()[0].id.to_string(),
            crate::RectSpec {
                name: None,
                at_pt: [0.0, 0.0],
                size_pt: [10.0, 10.0],
                corner_pt: None,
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
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.text_style.add",
            json!({"name": "heading"}),
            "/name",
            "range",
        ),
        (
            "art.text_style.add",
            json!({"name": "X", "size_pt": 0.0}),
            "/size_pt",
            "range",
        ),
        (
            "art.text_style.add",
            json!({"name": "X", "kind": "character", "leading_pt": 12.0}),
            "/leading_pt",
            "range",
        ),
        (
            "art.text_style.add",
            json!({"name": "X", "based_on": "Nope"}),
            "/based_on",
            "missing_target",
        ),
        (
            "art.text_style.add",
            json!({"name": "X", "kind": "character", "based_on": "Heading"}),
            "/based_on",
            "range",
        ),
        (
            "art.text_style.add",
            json!({"name": "X", "kind": "word"}),
            "/kind",
            "enum",
        ),
        (
            "art.text_style.set",
            json!({"style_id": missing, "size_pt": 9.0}),
            "/style_id",
            "missing_target",
        ),
        (
            "art.text_style.set",
            json!({"style_id": "Heading", "based_on": "Heading"}),
            "/based_on",
            "range",
        ),
        (
            "art.text_style.set",
            json!({"style_id": "Heading", "weight": 2000}),
            "/weight",
            "range",
        ),
        (
            "art.text_style.remove",
            json!({"style_id": "Nope"}),
            "/style_id",
            "missing_target",
        ),
        (
            "art.text.apply_style",
            json!({"art_id": a, "style_id": "Heading", "range": [0, 3]}),
            "/range",
            "range",
        ),
        (
            "art.text.apply_style",
            json!({"art_id": rect, "style_id": "Heading"}),
            "/art_id",
            "type",
        ),
        (
            "art.text.set_range",
            json!({"art_id": a, "range": [0, 99], "italic": true}),
            "/range",
            "range",
        ),
        (
            "art.text.set_range",
            json!({"art_id": a, "range": [3, 1], "italic": true}),
            "/range",
            "range",
        ),
        (
            "art.text.set_range",
            json!({"art_id": a, "range": [0, 3], "align": "center"}),
            "/align",
            "range",
        ),
        (
            "art.text.set_range",
            json!({"art_id": a, "size_pt": -3.0}),
            "/size_pt",
            "range",
        ),
        (
            "art.text.remove_override",
            json!({"art_id": a, "property": "leading_pt", "range": [0, 3]}),
            "/property",
            "range",
        ),
        (
            "art.text.remove_override",
            json!({"art_id": a, "property": "kerning"}),
            "/property",
            "enum",
        ),
        (
            "art.node.set",
            json!({"art_id": a, "name": "x", "transform": [0.0, 0.0, 0.0, 0.0, 0.0, 0.0]}),
            "/transform",
            "range",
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
    // A combining mark: the end at byte 1 of "é" is refused, never rounded.
    let page = s.page_list()[0].id.to_string();
    let accent = s
        .add_text(
            &page,
            TextSpec {
                name: None,
                at_pt: [60.0, 400.0],
                content: "e\u{301}tude".into(),
                font: FontSpec::new("Georgia", 24.0),
                align: None,
                tracking_pt: None,
                fill: None,
                index: None,
                frame: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let before = state(&s);
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new(
            "art.text.set_range",
            json!({"art_id": accent, "range": [0, 1], "italic": true}),
        ),
    );
    let Outcome::ValidationError { errors } = &outcome else {
        panic!("{}", outcome.to_json());
    };
    assert_eq!(errors[0].path, "/range");
    assert!(
        errors[0].message.contains("use 0 or 3"),
        "{}",
        errors[0].message
    );
    assert_eq!(state(&s), before);
    // A locked text is denied for `unlocked`.
    s.set_art_locked(&a, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new(
                "art.text.set_range",
                json!({"art_id": a, "range": [0, 3], "italic": true})
            )
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "art.text.set_range".into(),
        }
    );
}
