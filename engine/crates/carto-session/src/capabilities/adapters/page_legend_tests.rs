//! Conformance for the `page.legend.*` adapters (#856): each row's path
//! through `invoke` does what the direct `Session` call does, as one undo
//! step, reads every argument it declares, and refuses a bad link or value
//! at the argument that holds it without a change; `art.node.set` refuses a
//! legend's own fields.
use serde_json::{Value, json};

use carto_core::art::{FontSpec, LegendPolicy, PageSize, TextAlign};
use carto_core::{Crs, Layer, VectorSource, VectorStyle};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, FrameSpec, LegendPatch, LegendSpec, PageSpec, Session};

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// [`state`] with page and artwork ids renumbered in order, for adds.
fn state_renumbered(s: &Session) -> Value {
    let mut v = state(s);
    let mut n = 0;
    for page in v["pages"].as_array_mut().unwrap() {
        page["id"] = json!(n);
        n += 1;
        for item in page["items"].as_array_mut().unwrap() {
            item["id"] = json!(n);
            n += 1;
            if let Some(frame) = item["kind"].get_mut("frame")
                && frame.is_string()
            {
                *frame = json!("linked");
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

fn frame(name: &str, at: [f64; 2]) -> FrameSpec {
    FrameSpec {
        name: Some(name.into()),
        at_pt: Some(at),
        size_pt: Some([300.0, 200.0]),
        center: Some([0.0, 0.0]),
        scale_denominator: Some(50_000_000.0),
        rotation_deg: None,
        clip: None,
        fill: None,
        stroke: Some(Color::BLACK.into()),
        stroke_width_pt: None,
        index: None,
    }
}

/// A synthetic countries layer (no data: a legend reads styles) with three
/// rules.
fn countries() -> Layer {
    let style = json!({"rules": [
        {"name": "Small", "symbol": {"layers": [{"type": "fill", "color": "#c7e9c0"}]}},
        {"name": "Medium", "symbol": {"layers": [{"type": "fill", "color": "#74c476"}]}},
        {"name": "Large", "symbol": {"layers": [{"type": "fill", "color": "#238b45"}]}}]});
    Layer::vector(
        "countries",
        VectorSource::Table {
            table: "countries".into(),
            geometry_column: "geom".into(),
            crs: Crs::WGS84,
            derived: None,
        },
        VectorStyle::from_json(&style.to_string()).unwrap(),
    )
}

/// An Equal Earth session with the countries layer and one A4 page holding
/// two map frames and a legend on the first: (session, page, main, other,
/// legend).
fn session() -> (Session, String, String, String, String) {
    let mut s = Session::new("Legends");
    s.set_crs("EPSG:8857").unwrap();
    s.project.layers.push(countries());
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
    let main = s
        .add_frame(&page, frame("Main", [40.0, 40.0]))
        .unwrap()
        .node
        .id
        .to_string();
    let other = s
        .add_frame(&page, frame("Other", [40.0, 500.0]))
        .unwrap()
        .node
        .id
        .to_string();
    let legend = s
        .add_legend(&page, spec(&main))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, page, main, other, legend)
}

fn spec(frame: &str) -> LegendSpec {
    LegendSpec {
        name: None,
        frame: frame.into(),
        at_pt: [360.0, 40.0],
        entries_policy: None,
        columns: None,
        max_height_pt: None,
        heading: None,
        font: None,
        align: None,
        tracking_pt: None,
        fill: None,
        index: None,
    }
}

fn assert_edit_matches(
    s: &mut Session,
    operation: &str,
    args: Value,
    direct: fn(&mut Session),
    state: fn(&Session) -> Value,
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
fn page_legend_adapters_match_session_and_one_history_step() {
    // A legend with every optional argument.
    let (mut s, page, main, _, _) = session();
    let args = json!({"page_id": page, "frame": main, "at_pt": [60.0, 280.0],
        "entries_policy": "visible_in_frame", "columns": 2, "max_height_pt": 120,
        "heading": "Population\n2026", "font": {"family": "Georgia", "size_pt": 9},
        "align": "center", "tracking_pt": 0.25, "name": "Key", "fill": "#333333",
        "index": 0});
    fn add(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        let main = s.art_list(None).unwrap()[0].node.id.to_string();
        s.add_legend(
            &page,
            LegendSpec {
                name: Some("Key".into()),
                at_pt: [60.0, 280.0],
                entries_policy: Some(LegendPolicy::VisibleInFrame),
                columns: Some(2),
                max_height_pt: Some(120.0),
                heading: Some("Population\n2026".into()),
                font: Some(FontSpec::new("Georgia", 9.0)),
                align: Some(TextAlign::Center),
                tracking_pt: Some(0.25),
                fill: Some(Color::rgb(0x33, 0x33, 0x33).into()),
                index: Some(0),
                ..spec(&main)
            },
        )
        .unwrap();
    }
    assert_edit_matches(
        &mut s,
        "page.legend.add",
        args.clone(),
        add,
        state_renumbered,
    );
    assert_eq!(s.undo_label(), Some("Add legend “Key”"));
    s.undo().unwrap();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("page.legend.add", args.clone()),
    ));
    let made = s.art_list(None).unwrap()[0].node.id.to_string();
    assert_eq!(
        result,
        result_json(&s.legend_get(&made).unwrap()).unwrap(),
        "the result is the record"
    );
    assert_eq!(result["entry_count"], 3);
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "page.legend.add", args);

    // Reading a legend matches legend_get; art.node.get reports its node.
    let (mut s, _, _, _, legend) = session();
    let direct = result_json(&s.legend_get(&legend).unwrap()).unwrap();
    assert_eq!(direct["node"]["kind"]["type"], "legend");
    assert_eq!(direct["entries"].as_array().unwrap().len(), 3);
    assert_eq!(direct["entries"][0]["id"]["rule_name"], "Small");
    assert_eq!(direct["entries"][0]["sample_kind"], "fill");
    assert_inspect_matches(
        &mut s,
        "page.legend.get",
        json!({"art_id": legend}),
        direct.clone(),
    );
    assert_reads_every_argument(&mut s, "page.legend.get", json!({"art_id": legend}));
    let node = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.node.get", json!({"art_id": legend})),
    ));
    assert_eq!(node["node"], direct["node"]);
    // Its record's bounds are its laid-out box on the page.
    let [x0, y0, x1, y1]: [f64; 4] = serde_json::from_value(node["bounds_pt"].clone()).unwrap();
    assert_eq!((x0, y0), (360.0, 40.0));
    let box_pt: [f64; 4] = serde_json::from_value(direct["local_bounds_pt"].clone()).unwrap();
    assert!((x1 - 360.0 - box_pt[2]).abs() < 1e-9 && (y1 - 40.0 - box_pt[3]).abs() < 1e-9);

    // Changing it, one step; the same again is unchanged.
    let (mut s, _, _, other, legend) = session();
    let args = json!({"art_id": legend, "frame": other, "entries_policy": "visible_in_frame",
        "columns": 3, "max_height_pt": 80, "heading": "Key", "font": {"size_pt": 10},
        "align": "right", "tracking_pt": 0.5});
    assert_edit_matches(
        &mut s,
        "page.legend.set",
        args.clone(),
        |s| {
            let items = s.art_list(None).unwrap();
            let (other, legend) = (items[1].node.id.to_string(), items[2].node.id.to_string());
            assert!(
                s.set_legend(
                    &legend,
                    LegendPatch {
                        frame: Some(other),
                        entries_policy: Some(LegendPolicy::VisibleInFrame),
                        columns: Some(3),
                        max_height_pt: Some(Some(80.0)),
                        heading: Some(Some("Key".into())),
                        font: Some(carto_core::command::FontPatch {
                            size_pt: Some(10.0),
                            ..Default::default()
                        }),
                        align: Some(TextAlign::Right),
                        tracking_pt: Some(0.5),
                    }
                )
                .unwrap()
            );
        },
        state,
    );
    let revision = s.revision();
    assert_eq!(
        invoke_approved(&mut s, InvokeRequest::new("page.legend.set", args.clone())),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "page.legend.set", args);
    assert_eq!(s.revision(), revision);
    // null clears the limit and the heading.
    successful(invoke_approved(
        &mut s,
        InvokeRequest::new(
            "page.legend.set",
            json!({"art_id": legend, "max_height_pt": null, "heading": null}),
        ),
    ));
    let kind = &s.art_get(&legend).unwrap().node.kind;
    let carto_core::ArtKind::Legend {
        max_height_pt,
        heading,
        ..
    } = kind
    else {
        panic!("{kind:?}")
    };
    assert_eq!((max_height_pt, heading), (&None, &None));
}

#[test]
fn page_legend_rows_refuse_bad_links_and_values_without_a_change() {
    let (mut s, page, main, _, legend) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let add = |extra: Value| {
        let mut args = json!({"page_id": page, "frame": main, "at_pt": [0, 300]});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    };
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "page.legend.add",
            add(json!({"frame": legend})),
            "/frame",
            "range",
        ),
        (
            "page.legend.add",
            add(json!({"frame": missing})),
            "/frame",
            "range",
        ),
        (
            "page.legend.add",
            add(json!({"columns": 7})),
            "/columns",
            "range",
        ),
        (
            "page.legend.add",
            add(json!({"max_height_pt": 0})),
            "/max_height_pt",
            "range",
        ),
        (
            "page.legend.add",
            add(json!({"entries_policy": "some"})),
            "/entries_policy",
            "enum",
        ),
        (
            "page.legend.add",
            add(json!({"page_id": missing})),
            "/page_id",
            "missing_target",
        ),
        (
            "page.legend.get",
            json!({"art_id": main}),
            "/art_id",
            "type",
        ),
        (
            "page.legend.set",
            json!({"art_id": main, "columns": 2}),
            "/art_id",
            "type",
        ),
        (
            "page.legend.set",
            json!({"art_id": legend, "frame": legend}),
            "/frame",
            "range",
        ),
        (
            "page.legend.set",
            json!({"art_id": legend, "font": {"size_pt": -1}}),
            "/font/size_pt",
            "range",
        ),
        (
            "page.legend.set",
            json!({"art_id": legend, "heading": "a\u{7}b"}),
            "/heading",
            "range",
        ),
        (
            "art.transform.apply",
            json!({"art_ids": [legend], "op": {"type": "scale", "sx": 2, "sy": 2}}),
            "/op",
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
    // A locked legend is denied for `unlocked`.
    s.set_art_locked(&legend, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("page.legend.set", json!({"art_id": legend, "columns": 2}))
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "page.legend.set".into(),
        }
    );
}
