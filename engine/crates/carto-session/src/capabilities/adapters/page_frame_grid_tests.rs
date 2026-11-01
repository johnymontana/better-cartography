//! Conformance for `page.frame_grid.*` (#872): each row's path through
//! `invoke` does what the direct `Session` call does, as one undo step,
//! reads every argument it declares, refuses bad input at the argument
//! that holds it without a change, and never moves the project's map view
//! or shared layers.
use serde_json::{Value, json};

use carto_core::art::{FrameGrid, GridInterval};

use crate::Session;
use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

fn grids() -> Vec<FrameGrid> {
    vec![
        FrameGrid::projected(None, GridInterval::Value(1000.0)),
        FrameGrid::graticule(GridInterval::Auto),
    ]
}

#[test]
fn page_frame_grid_adapters_match_session_and_one_history_step() {
    let (mut s, _page, frame) = crate::art::frame_grid_tests::utm_frame();
    let args = json!({"art_id": frame, "grids": serde_json::to_value(grids()).unwrap()});
    let view = s.view_extent();
    let layers = s.list_layers();
    let before = state(&s);
    assert!(s.set_frame_grids(&frame, grids()).unwrap());
    let after = state(&s);
    assert_ne!(after, before);
    let label = s.undo_label().unwrap().to_string();
    s.undo().unwrap();
    assert_eq!(state(&s), before);
    let revision = s.revision();
    assert_eq!(
        successful(invoke_approved(
            &mut s,
            InvokeRequest::new("page.frame_grid.set", args.clone())
        )),
        json!(true)
    );
    assert_eq!(s.revision(), revision + 1, "one commit");
    assert_eq!(s.undo_label(), Some(label.as_str()));
    assert_eq!(state(&s), after, "invoke and the direct call differ");
    assert_eq!(s.view_extent(), view, "the map view moved");
    assert_eq!(s.list_layers(), layers, "the shared layers changed");
    s.undo().unwrap();
    assert_eq!(state(&s), before, "one undo step");
    s.redo().unwrap();
    assert_eq!(state(&s), after);
    // The same grids again change nothing.
    let revision = s.revision();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("page.frame_grid.set", args.clone())
        ),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "page.frame_grid.set", args);

    // Listing matches frame_grids.
    s.take_change_events();
    let direct = result_json(&s.frame_grids(&frame).unwrap()).unwrap();
    assert_eq!(direct["grids"][0]["resolved_interval"], 1000.0);
    assert_eq!(direct["grids"][1]["unit"], "degree");
    assert_inspect_matches(
        &mut s,
        "page.frame_grid.list",
        json!({"art_id": frame}),
        direct,
    );
    assert_reads_every_argument(&mut s, "page.frame_grid.list", json!({"art_id": frame}));

    // [] removes them.
    successful(invoke_approved(
        &mut s,
        InvokeRequest::new("page.frame_grid.set", json!({"art_id": frame, "grids": []})),
    ));
    assert!(s.frame_grids(&frame).unwrap().grids.is_empty());
}

#[test]
fn page_frame_grid_rows_refuse_bad_input_without_a_change() {
    let (mut s, page, frame) = crate::art::frame_grid_tests::utm_frame();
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
    s.take_change_events();
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let view = s.view_extent();
    let revision = s.revision();
    let graticule =
        |interval: Value| json!([{"kind": {"type": "graticule"}, "interval": interval}]);
    for (operation, args, path, code) in [
        (
            "page.frame_grid.set",
            json!({"art_id": frame, "grids": graticule(json!({"value": -1}))}),
            "/grids/0/interval",
            "range",
        ),
        (
            "page.frame_grid.set",
            json!({"art_id": frame, "grids": [{"kind": {"type": "projected"},
                "interval": {"value": 1}}]}),
            "/grids/0/interval",
            "range",
        ),
        (
            "page.frame_grid.set",
            json!({"art_id": frame, "grids": [{"kind": {"type": "projected",
                "crs": {"kind": "epsg", "code": 4326}}}]}),
            "/grids/0/kind",
            "range",
        ),
        (
            "page.frame_grid.set",
            json!({"art_id": frame, "grids": [{"kind": {"type": "mgrs"}}]}),
            "/grids/0/kind",
            "type",
        ),
        (
            "page.frame_grid.set",
            json!({"art_id": rect, "grids": graticule(json!("auto"))}),
            "/art_id",
            "type",
        ),
        (
            "page.frame_grid.set",
            json!({"art_id": missing, "grids": []}),
            "/art_id",
            "missing_target",
        ),
        (
            "page.frame_grid.list",
            json!({"art_id": rect}),
            "/art_id",
            "type",
        ),
        (
            "page.frame_grid.list",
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
        assert_eq!(state(&s), before, "{operation} {args}");
        assert_eq!(s.revision(), revision, "{operation} {args}");
        assert_eq!(s.view_extent(), view);
    }
    // A locked frame is denied for `unlocked`.
    s.set_art_locked(&frame, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("page.frame_grid.set", json!({"art_id": frame, "grids": []}))
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "page.frame_grid.set".into(),
        }
    );
}
