//! Conformance for the `art.path.*` adapters (#842): each row's path
//! through `invoke` does what the direct `Session` call does, as one undo
//! step, reads every argument it declares, and refuses bad nodes at the
//! argument that holds them without a change.
use serde_json::{Value, json};

use carto_core::art::PageSize;

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, PageSpec, PathNodes, PathSpec, Session};

const CURVE: &str = "M10 10 C40 0 60 40 90 10";
const RING: &str = "M0 0 C0 -10 10 -10 10 0 C10 10 0 10 0 0 Z";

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

fn spec(d: &str) -> PathSpec {
    PathSpec {
        name: Some("Curve".into()),
        subpaths: None,
        svg_d: Some(d.into()),
        at_pt: None,
        fill_rule: None,
        fill: None,
        stroke: Some(Color::BLACK.into()),
        stroke_width_pt: None,
        index: None,
    }
}

/// A session with one A4 page holding one path: (session, page, art).
fn session() -> (Session, String, String) {
    let mut s = Session::new("Paths");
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
    let art = s.add_path(&page, spec(CURVE)).unwrap().node.id.to_string();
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
fn art_path_adapters_match_session_and_one_history_step() {
    // A path from SVG path data with every optional argument but subpaths.
    let (mut s, page, _) = session();
    let args = json!({"page_id": page, "svg_d": RING, "at_pt": [100.0, 200.0],
        "fill_rule": "evenodd", "name": "Lens", "fill": "#336699", "stroke": "#000000",
        "stroke_width_pt": 0.5, "index": 0});
    fn add(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        s.add_path(
            &page,
            PathSpec {
                name: Some("Lens".into()),
                subpaths: None,
                svg_d: Some(RING.into()),
                at_pt: Some([100.0, 200.0]),
                fill_rule: Some(carto_core::art::FillRule::Evenodd),
                fill: Some(Color::rgb(0x33, 0x66, 0x99).into()),
                stroke: Some(Color::BLACK.into()),
                stroke_width_pt: Some(0.5),
                index: Some(0),
            },
        )
        .unwrap();
    }
    assert_edit_matches(&mut s, "art.path.add", args.clone(), add, state_renumbered);
    assert_eq!(s.undo_label(), Some("Add path “Lens”"));
    let made = s.art_list(None).unwrap()[0].clone();
    s.undo().unwrap();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.path.add", args.clone()),
    ));
    let again = s.art_list(None).unwrap()[0].clone();
    assert_eq!(
        result,
        result_json(&again).unwrap(),
        "the result is the record"
    );
    assert_eq!(again.bounds_pt, made.bounds_pt);
    s.undo().unwrap();
    // The handler reads every argument; subpaths and svg_d together are
    // refused at /svg_d, having read both.
    let mut all = args.clone();
    let subpaths = serde_json::to_value(carto_core::art::path::parse_svg_d(RING).unwrap()).unwrap();
    all["subpaths"] = subpaths.clone();
    let revision = s.revision();
    assert_reads_every_argument(&mut s, "art.path.add", all);
    assert_eq!(s.revision(), revision);
    // The same path given as subpaths JSON.
    assert_edit_matches(
        &mut s,
        "art.path.add",
        json!({"page_id": page, "subpaths": subpaths, "stroke": "#000000", "name": "Ring"}),
        |s| {
            let page = s.page_list()[0].id.to_string();
            s.add_path(
                &page,
                PathSpec {
                    name: Some("Ring".into()),
                    ..spec(RING)
                },
            )
            .unwrap();
        },
        state_renumbered,
    );

    // Reading a path matches path_get.
    let (mut s, _, art) = session();
    let direct = result_json(&s.path_get(&art).unwrap()).unwrap();
    assert_eq!(direct["svg_d"], CURVE);
    assert_eq!(
        direct["node"]["kind"]["subpaths"][0]["nodes"][0]["out"],
        json!([40.0, 0.0])
    );
    assert_inspect_matches(&mut s, "art.path.get", json!({"art_id": art}), direct);
    assert_reads_every_argument(&mut s, "art.path.get", json!({"art_id": art}));

    // Replacing the nodes, one step; the same again is unchanged.
    let (mut s, _, art) = session();
    let args = json!({"art_id": art, "svg_d": RING, "fill_rule": "evenodd"});
    assert_edit_matches(
        &mut s,
        "art.path.set_nodes",
        args.clone(),
        |s| {
            let art = s.art_list(None).unwrap()[0].node.id.to_string();
            assert!(
                s.set_path_nodes(
                    &art,
                    PathNodes {
                        svg_d: Some(RING.into()),
                        fill_rule: Some(carto_core::art::FillRule::Evenodd),
                        ..PathNodes::default()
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
            InvokeRequest::new("art.path.set_nodes", args.clone())
        ),
        Outcome::Unchanged { revision }
    );
    let mut all = args;
    all["subpaths"] = json!([]);
    assert_reads_every_argument(&mut s, "art.path.set_nodes", all);
    assert_eq!(s.revision(), revision);
}

#[test]
fn art_path_rows_refuse_bad_nodes_without_a_change() {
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
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.path.add",
            json!({"page_id": page}),
            "/subpaths",
            "missing_required",
        ),
        (
            "art.path.add",
            json!({"page_id": page, "svg_d": "M10 10"}),
            "/svg_d",
            "range",
        ),
        (
            "art.path.add",
            json!({"page_id": page, "svg_d": "M0 0 A5 5 0 0 1 10 0"}),
            "/svg_d",
            "range",
        ),
        (
            "art.path.add",
            json!({"page_id": page, "svg_d": CURVE, "subpaths": []}),
            "/svg_d",
            "format",
        ),
        (
            "art.path.add",
            json!({"page_id": page, "subpaths": [{"closed": false,
                "nodes": [{"id": 1, "p": [0, 0]}, {"id": 1, "p": [1, 1]}]}]}),
            "/subpaths",
            "range",
        ),
        (
            "art.path.add",
            json!({"page_id": page, "subpaths": [{"closed": false,
                "nodes": [{"id": 1, "p": [0, 0], "handle": [1, 1]}]}]}),
            "/subpaths/0/nodes/0/handle",
            "unknown_field",
        ),
        (
            "art.path.add",
            json!({"page_id": page, "svg_d": CURVE, "fill_rule": "winding"}),
            "/fill_rule",
            "enum",
        ),
        (
            "art.path.add",
            json!({"page_id": missing, "svg_d": CURVE}),
            "/page_id",
            "missing_target",
        ),
        (
            "art.path.get",
            json!({"art_id": missing}),
            "/art_id",
            "missing_target",
        ),
        ("art.path.get", json!({"art_id": rect}), "/art_id", "type"),
        (
            "art.path.set_nodes",
            json!({"art_id": rect, "svg_d": CURVE}),
            "/art_id",
            "type",
        ),
        (
            "art.path.set_nodes",
            json!({"art_id": art, "svg_d": "M0 0 L1"}),
            "/svg_d",
            "range",
        ),
        (
            "art.path.set_nodes",
            json!({"art_id": art}),
            "/subpaths",
            "missing_required",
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
    // A locked path is denied for `unlocked`.
    s.set_art_locked(&art, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("art.path.set_nodes", json!({"art_id": art, "svg_d": RING}))
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "art.path.set_nodes".into(),
        }
    );
}
