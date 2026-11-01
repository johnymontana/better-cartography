//! Conformance for the `art.frame.*` adapters (#844, #850): each row's path
//! through `invoke` does what the direct `Session` call does, as one undo
//! step, reads every argument it declares, turns a frame (#895) as the
//! direct call does, refuses bad values (an unknown CRS, a degenerate fit
//! extent, a scaled box) at the argument that holds them without a change,
//! and never moves the project's map view.
use serde_json::{Value, json};

use carto_core::art::PageSize;

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, FramePatch, FrameSpec, PageSpec, Session};

const CENTER: [f64; 2] = [652_049.037, 5_207_105.327];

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

fn spec() -> FrameSpec {
    FrameSpec {
        name: Some("Map".into()),
        at_pt: Some([56.0, 56.0]),
        size_pt: Some([288.0, 216.0]),
        center: Some(CENTER),
        scale_denominator: Some(25_000.0),
        rotation_deg: None,
        clip: None,
        fill: None,
        stroke: Some(Color::BLACK.into()),
        stroke_width_pt: None,
        index: None,
    }
}

/// A session in EPSG:32632 with one A4 page holding one frame: (session,
/// page, art).
fn session() -> (Session, String, String) {
    let mut s = Session::new("Frames");
    s.set_crs("EPSG:32632").unwrap();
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
    let art = s.add_frame(&page, spec()).unwrap().node.id.to_string();
    s.take_change_events();
    (s, page, art)
}

fn assert_edit_matches(
    s: &mut Session,
    operation: &str,
    args: Value,
    direct: fn(&mut Session),
    state: fn(&Session) -> Value,
) {
    let view = s.view_extent();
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
    s.undo().unwrap();
    assert_eq!(state(s), before, "{operation}: one undo step");
    s.redo().unwrap();
    assert_eq!(state(s), after, "{operation}");
}

#[test]
fn art_frame_adapters_match_session_and_one_history_step() {
    // A frame with every optional argument.
    let (mut s, page, _) = session();
    let args = json!({"page_id": page, "at_pt": [40.0, 300.0], "size_pt": [200.0, 150.0],
        "center": CENTER, "scale_denominator": 250_000.0, "rotation_deg": 0.0, "clip": false,
        "name": "Overview", "fill": "#ffffff", "stroke": "#000000", "stroke_width_pt": 0.5,
        "index": 0});
    fn add(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        s.add_frame(
            &page,
            FrameSpec {
                name: Some("Overview".into()),
                at_pt: Some([40.0, 300.0]),
                size_pt: Some([200.0, 150.0]),
                scale_denominator: Some(250_000.0),
                rotation_deg: Some(0.0),
                clip: Some(false),
                fill: Some(Color::WHITE.into()),
                stroke_width_pt: Some(0.5),
                index: Some(0),
                ..spec()
            },
        )
        .unwrap();
    }
    assert_edit_matches(&mut s, "art.frame.add", args.clone(), add, state_renumbered);
    assert_eq!(s.undo_label(), Some("Add map frame “Overview”"));
    s.undo().unwrap();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.frame.add", args.clone()),
    ));
    let made = s.art_list(None).unwrap()[0].clone();
    assert_eq!(
        result,
        result_json(&made).unwrap(),
        "the result is the record"
    );
    assert_eq!(result["node"]["kind"]["clip"], false);
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.frame.add", args);
    assert_eq!(
        s.art_list(None).unwrap().len(),
        2,
        "the read added one frame"
    );

    // Reading a frame matches frame_get; art.node.get and art.tree.list
    // report the same node.
    let (mut s, _, art) = session();
    let direct = result_json(&s.frame_get(&art).unwrap()).unwrap();
    assert_eq!(direct["node"]["kind"]["type"], "frame");
    assert_eq!(direct["crs"], "EPSG:32632");
    assert_inspect_matches(
        &mut s,
        "art.frame.get",
        json!({"art_id": art}),
        direct.clone(),
    );
    assert_reads_every_argument(&mut s, "art.frame.get", json!({"art_id": art}));
    let node = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.node.get", json!({"art_id": art})),
    ));
    assert_eq!(node["node"], direct["node"]);
    let tree = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.tree.list", json!({})),
    ));
    assert_eq!(tree[0]["node"], direct["node"]);

    // Changing the view, one step; the same again is unchanged.
    let (mut s, _, art) = session();
    let args = json!({"art_id": art, "center": [652_000.0, 5_207_000.0],
        "scale_denominator": 10_000.0, "rotation_deg": 0.0, "clip": false, "crs": null,
        "fit_extent": null});
    assert_edit_matches(
        &mut s,
        "art.frame.set",
        args.clone(),
        |s| {
            let art = s.art_list(None).unwrap()[0].node.id.to_string();
            assert!(
                s.set_frame(
                    &art,
                    FramePatch {
                        center: Some([652_000.0, 5_207_000.0]),
                        scale_denominator: Some(10_000.0),
                        rotation_deg: Some(0.0),
                        clip: Some(false),
                        crs: Some(None),
                        fit_extent: Some(None),
                    }
                )
                .unwrap()
            );
        },
        state,
    );
    let revision = s.revision();
    assert_eq!(
        invoke_approved(&mut s, InvokeRequest::new("art.frame.set", args.clone())),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "art.frame.set", args);
    assert_eq!(s.revision(), revision);
}

/// #847: `art.frame.add` with only a page takes the margin box, the map
/// view's centre and a round scale fitting the view, as `add_frame` does;
/// the map view is byte-identical after.
#[test]
fn art_frame_add_without_a_box_or_view_takes_the_defaults() {
    let (mut s, page, _) = session();
    s.set_view_extent(carto_core::Bbox::new(
        640_000.0,
        5_200_000.0,
        660_000.0,
        5_212_000.0,
    ))
    .unwrap();
    let before_view = s.view_extent();
    fn add(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        s.add_frame(
            &page,
            FrameSpec {
                name: None,
                at_pt: None,
                size_pt: None,
                center: None,
                scale_denominator: None,
                rotation_deg: None,
                clip: None,
                fill: None,
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap();
    }
    let args = json!({"page_id": page});
    assert_edit_matches(&mut s, "art.frame.add", args.clone(), add, state_renumbered);
    let added = s.art_list(None).unwrap().last().unwrap().clone();
    let carto_core::art::ArtKind::Frame { view: v, .. } = added.node.kind else {
        panic!()
    };
    assert_eq!(v.center, [650_000.0, 5_206_000.0]);
    assert_eq!(v.scale_denominator, 100_000.0);
    assert_eq!(s.view_extent(), before_view, "the map view");
}

#[test]
fn art_frame_rows_turn_the_map_and_refuse_bad_values_without_a_change() {
    let (mut s, page, art) = session();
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
    let missing = "00000000-0000-0000-0000-000000000000";
    let add = |extra: Value| {
        let mut args = json!({"page_id": page, "at_pt": [0, 0], "size_pt": [100, 100],
            "center": CENTER, "scale_denominator": 25_000});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    };
    let (c, sn) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let before = state(&s);
    let view = s.view_extent();
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.frame.set",
            json!({"art_id": art, "rotation_deg": "thirty"}),
            "/rotation_deg",
            "type",
        ),
        (
            "art.node.set",
            json!({"art_id": art, "transform": [2, 0, 0, 1, 0, 0]}),
            "/transform",
            "range",
        ),
        (
            "art.node.set",
            json!({"art_id": art, "transform": [2.0 * c, 2.0 * sn, -2.0 * sn, 2.0 * c, 50, 50]}),
            "/transform",
            "range",
        ),
        (
            "art.frame.add",
            add(json!({"scale_denominator": 0.5})),
            "/scale_denominator",
            "range",
        ),
        (
            "art.frame.add",
            add(json!({"size_pt": [0, 100]})),
            "/size_pt",
            "range",
        ),
        (
            "art.frame.add",
            add(json!({"center": [1e13, 0]})),
            "/center",
            "range",
        ),
        (
            "art.frame.add",
            add(json!({"stroke_width_pt": 1})),
            "/stroke_width_pt",
            "range",
        ),
        (
            "art.frame.add",
            add(json!({"scale_denominator": "big"})),
            "/scale_denominator",
            "type",
        ),
        (
            "art.frame.add",
            add(json!({"page_id": missing})),
            "/page_id",
            "missing_target",
        ),
        (
            "art.frame.get",
            json!({"art_id": missing}),
            "/art_id",
            "missing_target",
        ),
        ("art.frame.get", json!({"art_id": rect}), "/art_id", "type"),
        (
            "art.frame.set",
            json!({"art_id": rect, "clip": false}),
            "/art_id",
            "type",
        ),
        (
            "art.frame.set",
            json!({"art_id": art, "scale_denominator": -1}),
            "/scale_denominator",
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
        assert_ne!(code, "unavailable", "a turned frame is available (#895)");
    }
    assert_eq!(state(&s), before, "nothing changed");
    assert_eq!(s.view_extent(), view);
    assert_eq!(s.revision(), revision);
    // A locked frame is denied for `unlocked`.
    s.set_art_locked(&art, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("art.frame.set", json!({"art_id": art, "clip": false}))
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "art.frame.set".into(),
        }
    );
    // #895: the rows turn the map in the box (kept as given) and the box on
    // the page as the direct calls do, each one undo step, and
    // art.frame.get reports the rotation; a frame is added turned.
    s.set_art_locked(&art, false).unwrap();
    assert_edit_matches(
        &mut s,
        "art.frame.set",
        json!({"art_id": art, "rotation_deg": 390}),
        |s| {
            let art = s.art_list(None).unwrap()[0].node.id.to_string();
            let patch = FramePatch {
                rotation_deg: Some(390.0),
                ..FramePatch::default()
            };
            assert!(s.set_frame(&art, patch).unwrap());
        },
        state,
    );
    let got = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.frame.get", json!({"art_id": art})),
    ));
    assert_eq!(got["rotation_deg"], 390.0);
    assert_eq!(got["node"]["kind"]["view"]["rotation_deg"], 390.0);
    assert_edit_matches(
        &mut s,
        "art.node.set",
        json!({"art_id": art, "transform": [c, sn, -sn, c, 50, 50]}),
        |s| {
            let art = s.art_list(None).unwrap()[0].node.id.to_string();
            let (c, sn) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
            let patch = carto_core::command::ArtPatch {
                transform: Some([c, sn, -sn, c, 50.0, 50.0]),
                ..carto_core::command::ArtPatch::default()
            };
            assert!(s.set_art(&art, patch).unwrap());
        },
        state,
    );
    let added = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.frame.add", add(json!({"rotation_deg": 30}))),
    ));
    assert_eq!(added["node"]["kind"]["view"]["rotation_deg"], 30.0);
}

/// #850: `art.frame.set` gives a frame its own CRS and a fit extent as the
/// direct call does, one undo step; `null` clears each; `art.frame.get`
/// reports the policy, the resolved centre and scale and the frame CRS; an
/// unknown CRS and a degenerate, non-finite or mixed fit are refused at
/// their argument with nothing changed.
#[test]
fn art_frame_set_takes_a_crs_and_fit_extent_and_null_clears_them() {
    let (mut s, _, art) = session();
    let fit = [640_000.0, 5_200_000.0, 660_000.0, 5_215_000.0];
    let args = json!({"art_id": art, "crs": "EPSG:32632", "fit_extent": fit});
    assert_edit_matches(
        &mut s,
        "art.frame.set",
        args,
        |s| {
            let art = s.art_list(None).unwrap()[0].node.id.to_string();
            let fit = [640_000.0, 5_200_000.0, 660_000.0, 5_215_000.0];
            assert!(
                s.set_frame(
                    &art,
                    FramePatch {
                        crs: Some(Some("EPSG:32632".into())),
                        fit_extent: Some(Some(fit)),
                        ..FramePatch::default()
                    }
                )
                .unwrap()
            );
        },
        state,
    );
    let got = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.frame.get", json!({"art_id": art})),
    ));
    assert_eq!(got["scale_policy"], "fit_extent");
    assert_eq!(got["crs"], "EPSG:32632");
    assert_eq!(got["fit_extent"], json!(fit));
    assert_eq!(got["center"], json!([650_000.0, 5_207_500.0]));
    // 20 km across 288 pt is the tighter axis: 1 pt = 69.444 m.
    let m = 20_000.0 / 288.0;
    let scale = got["scale_denominator"].as_f64().unwrap();
    assert!((scale - m * 72.0 / 0.0254).abs() < 1e-3, "{scale}");
    assert_eq!(got["node"]["kind"]["view"]["crs"]["code"], 32632);

    // null goes back to the project CRS and a fixed scale.
    let revision = s.revision();
    successful(invoke_approved(
        &mut s,
        InvokeRequest::new(
            "art.frame.set",
            json!({"art_id": art, "crs": null, "fit_extent": null}),
        ),
    ));
    assert_eq!(s.revision(), revision + 1);
    let got = result_json(&s.frame_get(&art).unwrap()).unwrap();
    assert_eq!(got["scale_policy"], "fixed");
    assert_eq!(got["scale_denominator"], 25_000.0);
    assert_eq!(got["center"], json!([650_000.0, 5_207_500.0]));
    assert!(got.get("fit_extent").is_none());
    assert!(got["node"]["kind"]["view"].get("crs").is_none());

    let before = state(&s);
    let revision = s.revision();
    for (args, path) in [
        (json!({"art_id": art, "crs": "EPSG:999999"}), "/crs"),
        (json!({"art_id": art, "crs": "+proj=nonsense"}), "/crs"),
        (
            json!({"art_id": art, "fit_extent": [1, 0, 1, 10]}),
            "/fit_extent",
        ),
        (
            json!({"art_id": art, "fit_extent": [0, 0, 1e13, 10]}),
            "/fit_extent",
        ),
        (
            json!({"art_id": art, "fit_extent": [0, 0, 10, 10], "scale_denominator": 5000}),
            "/fit_extent",
        ),
        (
            json!({"art_id": art, "fit_extent": [0, 0, 1]}),
            "/fit_extent",
        ),
    ] {
        let outcome = invoke_approved(&mut s, InvokeRequest::new("art.frame.set", args.clone()));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{args}: {}", outcome.to_json());
        };
        assert_eq!(errors[0].path, path, "{args}: {}", errors[0].message);
    }
    assert_eq!(state(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision);
}
