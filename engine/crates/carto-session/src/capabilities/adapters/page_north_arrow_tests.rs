//! Conformance for the `page.north_arrow.*` adapters (#865): each row's path
//! through `invoke` does what the direct `Session` call does, as one undo
//! step, reads every argument it declares, and refuses a bad link or value
//! at the argument that holds it without a change; removing a frame an
//! arrow is linked to takes `art.tree.remove`'s `linked` choice.
use serde_json::{Value, json};

use carto_core::art::{FontSpec, NorthArrowStyle, NorthMode, PageSize};
use carto_core::command::FontPatch;

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{
    Color, FramePatch, FrameSpec, NorthArrowPatch, NorthArrowSpec, NorthReferenceSpec, PageSpec,
    Session,
};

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
        scale_denominator: Some(25_000.0),
        rotation_deg: None,
        clip: None,
        fill: None,
        stroke: Some(Color::BLACK.into()),
        stroke_width_pt: None,
        index: None,
    }
}

/// An Equal Earth session with one A4 page holding a 1:25 000 UTM 32N frame
/// at 9° E 47° N, a geographic frame and an arrow on the UTM frame:
/// (session, page, utm, geographic, arrow).
fn session() -> (Session, String, String, String, String) {
    let mut s = Session::new("Arrows");
    s.set_crs("EPSG:8857").unwrap();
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
    let add = |s: &mut Session, name: &str, at, crs: &str, center| {
        let id = s
            .add_frame(&page, frame(name, at))
            .unwrap()
            .node
            .id
            .to_string();
        s.set_frame(
            &id,
            FramePatch {
                crs: Some(Some(crs.into())),
                center: Some(center),
                ..FramePatch::default()
            },
        )
        .unwrap();
        id
    };
    let utm = add(
        &mut s,
        "UTM",
        [40.0, 40.0],
        "EPSG:32632",
        [500_000.0, 5_205_000.0],
    );
    let geographic = add(
        &mut s,
        "Geographic",
        [40.0, 500.0],
        "EPSG:4326",
        [11.0, 47.0],
    );
    let arrow = s
        .add_north_arrow(&page, spec(&utm))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, page, utm, geographic, arrow)
}

fn spec(frame: &str) -> NorthArrowSpec {
    NorthArrowSpec {
        name: None,
        frame: frame.into(),
        at_pt: [400.0, 60.0],
        mode: None,
        reference: None,
        style: None,
        size_pt: None,
        font: None,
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
fn page_north_arrow_adapters_match_session_and_one_history_step() {
    // An arrow with every optional argument.
    let (mut s, page, utm, _, _) = session();
    let args = json!({"page_id": page, "frame": utm, "at_pt": [60.0, 280.0],
        "mode": "grid", "reference": {"point": {"x": 11, "y": 47, "crs": "EPSG:4326"}},
        "style": "split", "size_pt": 60, "font": {"family": "Georgia", "size_pt": 12},
        "name": "Grid", "fill": "#333333", "index": 0});
    fn add(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        let utm = s.art_list(None).unwrap()[0].node.id.to_string();
        s.add_north_arrow(
            &page,
            NorthArrowSpec {
                name: Some("Grid".into()),
                at_pt: [60.0, 280.0],
                mode: Some(NorthMode::Grid),
                reference: Some(NorthReferenceSpec::Point {
                    x: 11.0,
                    y: 47.0,
                    crs: Some("EPSG:4326".into()),
                }),
                style: Some(NorthArrowStyle::Split),
                size_pt: Some(60.0),
                font: Some(FontSpec::new("Georgia", 12.0)),
                fill: Some(Color::rgb(0x33, 0x33, 0x33).into()),
                index: Some(0),
                ..spec(&utm)
            },
        )
        .unwrap();
    }
    assert_edit_matches(
        &mut s,
        "page.north_arrow.add",
        args.clone(),
        add,
        state_renumbered,
    );
    assert_eq!(s.undo_label(), Some("Add north arrow “Grid”"));
    s.undo().unwrap();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("page.north_arrow.add", args.clone()),
    ));
    let made = s.art_list(None).unwrap()[0].node.id.to_string();
    assert_eq!(
        result,
        result_json(&s.north_arrow_get(&made).unwrap()).unwrap(),
        "the result is the record"
    );
    assert_eq!(result["mode"], "grid");
    let gamma = result["convergence_deg"].as_f64().unwrap();
    assert!((gamma - 1.463).abs() < 0.05, "{gamma}");
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "page.north_arrow.add", args);

    // Reading an arrow matches north_arrow_get; art.node.get reports its
    // node.
    let (mut s, _, _, _, arrow) = session();
    let direct = result_json(&s.north_arrow_get(&arrow).unwrap()).unwrap();
    assert_eq!(direct["node"]["kind"]["type"], "north_arrow");
    assert_eq!(direct["crs"], "EPSG:32632");
    assert!(direct["convergence_deg"].as_f64().unwrap().abs() < 0.05);
    assert_inspect_matches(
        &mut s,
        "page.north_arrow.get",
        json!({"art_id": arrow}),
        direct.clone(),
    );
    assert_reads_every_argument(&mut s, "page.north_arrow.get", json!({"art_id": arrow}));
    let node = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.node.get", json!({"art_id": arrow})),
    ));
    assert_eq!(node["node"], direct["node"]);

    // Changing it, one step; the same again is unchanged.
    let (mut s, _, _, geographic, arrow) = session();
    let args = json!({"art_id": arrow, "frame": geographic, "mode": "grid",
        "reference": {"point": {"x": 12, "y": 46}}, "style": "split", "size_pt": 50,
        "font": {"size_pt": 11}});
    assert_edit_matches(
        &mut s,
        "page.north_arrow.set",
        args.clone(),
        |s| {
            let items = s.art_list(None).unwrap();
            let (geographic, arrow) = (items[1].node.id.to_string(), items[2].node.id.to_string());
            assert!(
                s.set_north_arrow(
                    &arrow,
                    NorthArrowPatch {
                        frame: Some(geographic),
                        mode: Some(NorthMode::Grid),
                        reference: Some(NorthReferenceSpec::Point {
                            x: 12.0,
                            y: 46.0,
                            crs: None,
                        }),
                        style: Some(NorthArrowStyle::Split),
                        size_pt: Some(50.0),
                        font: Some(FontPatch {
                            size_pt: Some(11.0),
                            ..Default::default()
                        }),
                    }
                )
                .unwrap()
            );
        },
        state,
    );
    let revision = s.revision();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("page.north_arrow.set", args.clone())
        ),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "page.north_arrow.set", args);
    assert_eq!(s.revision(), revision);
}

#[test]
fn page_north_arrow_rows_refuse_bad_links_and_values_without_a_change() {
    let (mut s, page, utm, geographic, arrow) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let add = |extra: Value| {
        let mut args = json!({"page_id": page, "frame": utm, "at_pt": [0, 300]});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    };
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "page.north_arrow.add",
            add(json!({"frame": arrow})),
            "/frame",
            "range",
        ),
        (
            "page.north_arrow.add",
            add(json!({"frame": missing})),
            "/frame",
            "range",
        ),
        (
            "page.north_arrow.add",
            add(json!({"size_pt": 0})),
            "/size_pt",
            "range",
        ),
        (
            "page.north_arrow.add",
            add(json!({"mode": "magnetic"})),
            "/mode",
            "enum",
        ),
        (
            "page.north_arrow.add",
            add(json!({"font": {"family": "Helvetica", "size_pt": 40}})),
            "/font/size_pt",
            "range",
        ),
        (
            "page.north_arrow.add",
            add(json!({"page_id": missing})),
            "/page_id",
            "missing_target",
        ),
        (
            "page.north_arrow.get",
            json!({"art_id": utm}),
            "/art_id",
            "type",
        ),
        (
            "page.north_arrow.set",
            json!({"art_id": utm, "mode": "grid"}),
            "/art_id",
            "type",
        ),
        (
            "page.north_arrow.set",
            json!({"art_id": arrow, "frame": arrow}),
            "/frame",
            "range",
        ),
        (
            "page.north_arrow.set",
            json!({"art_id": arrow, "reference": {"point": {"x": 0, "y": 0,
                "crs": "EPSG:999999"}}}),
            "/reference",
            "range",
        ),
        (
            "art.transform.apply",
            json!({"art_ids": [arrow], "op": {"type": "scale", "sx": 2, "sy": 2}}),
            "/op",
            "range",
        ),
        (
            "art.tree.remove",
            json!({"art_ids": [utm]}),
            "/art_ids",
            "linked",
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
    // Retargeting the arrow keeps it, one step.
    successful(invoke_approved(
        &mut s,
        InvokeRequest::new(
            "art.tree.remove",
            json!({"art_ids": [utm], "linked": {"retarget": geographic}}),
        ),
    ));
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(
        s.north_arrow_get(&arrow).unwrap().frame_id.to_string(),
        geographic
    );
    s.undo().unwrap();
    assert_eq!(state(&s), before);
    // A locked arrow is denied for `unlocked`.
    s.set_art_locked(&arrow, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new(
                "page.north_arrow.set",
                json!({"art_id": arrow, "mode": "grid"})
            )
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "page.north_arrow.set".into(),
        }
    );
}
