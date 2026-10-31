//! Conformance for `art.frame_override.*` and `art.frame_locator.add`
//! (#859): each row's path through `invoke` does what the direct `Session`
//! call does, as one undo step, reads every argument it declares, refuses
//! bad input at the argument that holds it without a change, and never
//! moves the project's map view or shared layers.
use serde_json::{Value, json};

use carto_core::art::{FrameLayerOverride, PageSize};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved, session_with_layer,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{FrameSpec, PageSpec, Session};

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// [`state`] with artwork ids renumbered, for adds.
fn state_renumbered(s: &Session) -> Value {
    let mut v = state(s);
    let mut n = 0;
    for page in v["pages"].as_array_mut().unwrap() {
        for item in page["items"].as_array_mut().unwrap() {
            item["id"] = json!(n);
            n += 1;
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

/// A session with one imported polygon layer, an A4 page and a frame on
/// it: (session, dir, page, frame, layer).
fn session() -> (Session, tempfile::TempDir, String, String, String) {
    let (mut s, dir, layer) = session_with_layer();
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: Some([20.0; 4]),
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let frame = s
        .add_frame(
            &page,
            FrameSpec {
                name: Some("Main".into()),
                at_pt: Some([20.0, 20.0]),
                size_pt: Some([300.0, 200.0]),
                center: Some([0.5, 0.5]),
                scale_denominator: Some(1e6),
                rotation_deg: None,
                clip: None,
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
    s.take_change_events();
    (s, dir, page, frame, layer)
}

fn assert_edit_matches(
    s: &mut Session,
    operation: &str,
    args: Value,
    direct: &dyn Fn(&mut Session),
    state: fn(&Session) -> Value,
) {
    let view = s.view_extent();
    let layers = s.list_layers();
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
    assert_eq!(s.view_extent(), view, "{operation}: the map view moved");
    assert_eq!(
        s.list_layers(),
        layers,
        "{operation}: the shared layers changed"
    );
    s.undo().unwrap();
    assert_eq!(state(s), before, "{operation}: one undo step");
    s.redo().unwrap();
    assert_eq!(state(s), after, "{operation}");
}

#[test]
fn art_frame_override_adapters_match_session_and_one_history_step() {
    // Setting an override.
    let (mut s, _dir, _page, frame, layer) = session();
    let args = json!({"art_id": frame, "layer_id": layer, "visible": false, "labels": false,
        "clear": false});
    let (f, l) = (frame.clone(), layer.clone());
    assert_edit_matches(
        &mut s,
        "art.frame_override.set",
        args.clone(),
        &move |s| {
            let next = FrameLayerOverride {
                visible: Some(false),
                labels: Some(false),
            };
            assert!(s.set_frame_override(&f, &l, Some(next)).unwrap());
        },
        state,
    );
    let revision = s.revision();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("art.frame_override.set", args.clone())
        ),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "art.frame_override.set", args);
    // Neither field changes nothing; clear removes it.
    let revision = s.revision();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new(
                "art.frame_override.set",
                json!({"art_id": frame, "layer_id": layer}),
            ),
        ),
        Outcome::Unchanged { revision }
    );
    successful(invoke_approved(
        &mut s,
        InvokeRequest::new(
            "art.frame_override.set",
            json!({"art_id": frame, "layer_id": layer, "clear": true}),
        ),
    ));
    assert!(!s.frame_overrides(&frame).unwrap().layers[0].overridden);

    // Listing matches frame_overrides.
    s.set_frame_override(
        &frame,
        &layer,
        Some(FrameLayerOverride {
            visible: Some(false),
            labels: None,
        }),
    )
    .unwrap();
    s.take_change_events();
    let direct = result_json(&s.frame_overrides(&frame).unwrap()).unwrap();
    assert_eq!(direct["layers"][0]["frame_visible"], false);
    assert_eq!(direct["layers"][0]["overridden"], true);
    assert_inspect_matches(
        &mut s,
        "art.frame_override.list",
        json!({"art_id": frame}),
        direct,
    );
    assert_reads_every_argument(&mut s, "art.frame_override.list", json!({"art_id": frame}));

    // Adding a locator.
    let (mut s, _dir, page, frame, _) = session();
    let args = json!({"page_id": page, "main_art_id": frame});
    let (p, f) = (page.clone(), frame.clone());
    assert_edit_matches(
        &mut s,
        "art.frame_locator.add",
        args.clone(),
        &move |s| {
            s.add_locator_frame(&p, Some(&f)).unwrap();
        },
        state_renumbered,
    );
    assert_eq!(s.undo_label(), Some("Add Locator Frame"));
    s.undo().unwrap();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.frame_locator.add", json!({"page_id": page})),
    ));
    let made = s.art_list(None).unwrap()[1].clone();
    assert_eq!(
        result,
        result_json(&made).unwrap(),
        "the result is the record"
    );
    assert_eq!(result["node"]["name"], "Locator");
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.frame_locator.add", args);
}

#[test]
fn art_frame_override_rows_refuse_bad_input_without_a_change() {
    let (mut s, _dir, page, frame, layer) = session();
    let rect = s
        .add_rect(
            &page,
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
    let empty_page = s
        .add_page(PageSpec {
            name: None,
            size_pt: [400.0, 400.0],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let view = s.view_extent();
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.frame_override.set",
            json!({"art_id": frame, "layer_id": missing, "visible": false}),
            "/layer_id",
            "missing_target",
        ),
        (
            "art.frame_override.set",
            json!({"art_id": frame, "layer_id": "x", "visible": false}),
            "/layer_id",
            "format",
        ),
        (
            "art.frame_override.set",
            json!({"art_id": rect, "layer_id": layer, "visible": false}),
            "/art_id",
            "type",
        ),
        (
            "art.frame_override.set",
            json!({"art_id": frame, "layer_id": layer, "visible": "no"}),
            "/visible",
            "type",
        ),
        (
            "art.frame_override.set",
            json!({"art_id": frame, "layer_id": layer, "visible": false, "clear": true}),
            "/clear",
            "range",
        ),
        (
            "art.frame_override.list",
            json!({"art_id": missing}),
            "/art_id",
            "missing_target",
        ),
        (
            "art.frame_override.list",
            json!({"art_id": rect}),
            "/art_id",
            "type",
        ),
        (
            "art.frame_locator.add",
            json!({"page_id": empty_page}),
            "/main_art_id",
            "missing_target",
        ),
        (
            "art.frame_locator.add",
            json!({"page_id": page, "main_art_id": rect}),
            "/main_art_id",
            "type",
        ),
        (
            "art.frame_locator.add",
            json!({"page_id": missing}),
            "/page_id",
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
    assert_eq!(s.view_extent(), view);
    assert_eq!(s.revision(), revision);
    // A locked frame is denied for `unlocked`.
    s.set_art_locked(&frame, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new(
                "art.frame_override.set",
                json!({"art_id": frame, "layer_id": layer, "visible": false})
            )
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "art.frame_override.set".into(),
        }
    );
}
