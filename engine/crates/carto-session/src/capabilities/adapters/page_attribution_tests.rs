//! Conformance for the `page.attribution.*` adapters (#884): each row's
//! path through `invoke` does what the direct `Session` call does, as one
//! undo step, reads every argument it declares, and refuses bad blocks and
//! edits at the argument that holds them without a change. The layers carry
//! synthetic catalog source records (D-3); nothing makes a request.
use serde_json::{Value, json};

use carto_core::art::AttributionScope;
use carto_core::command::FontPatch;

use crate::art::attribution_tests::{catalog_layer, session, spec};
use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{AttributionPatch, AttributionSpec, Session};

const OVERTURE_OSM: &str = "© OpenStreetMap contributors, Overture Maps Foundation";
const NATURAL_EARTH: &str = "Made with Natural Earth";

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

fn assert_edit_matches(
    s: &mut Session,
    operation: &str,
    args: Value,
    direct: fn(&mut Session),
    state: fn(&Session) -> Value,
) -> Value {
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
    let result = successful(invoke_approved(s, InvokeRequest::new(operation, args)));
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
    result
}

/// The id of the session's first attribution block.
fn first_block(s: &Session) -> String {
    s.art_list(None)
        .unwrap()
        .into_iter()
        .find(|r| r.node.kind.kind_name() == "attribution")
        .unwrap()
        .node
        .id
        .to_string()
}

#[test]
fn page_attribution_adapters_match_session_and_one_history_step() {
    // A block with every optional argument, over two Overture layers that
    // share one credit.
    let (mut s, dir, page, frame) = session();
    catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    catalog_layer(&mut s, dir.path(), "Paths", "overture.transportation");
    s.take_change_events();
    let args = json!({"page_id": page, "at_pt": [40.0, 800.0],
        "font": {"family": "Helvetica", "size_pt": 7.0},
        "scope": {"type": "frame", "id": frame}, "align": "right", "tracking_pt": 0.5,
        "separator": " · ", "prefix": "Sources: ", "suffix": ".", "name": "Credits",
        "fill": "#333333", "index": 0});
    fn add(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        let frame = s.art_list(None).unwrap()[0].node.id;
        s.add_attribution(
            &page,
            AttributionSpec {
                scope: Some(AttributionScope::Frame { id: frame }),
                align: Some(carto_core::art::TextAlign::Right),
                tracking_pt: Some(0.5),
                separator: Some(" · ".into()),
                prefix: Some("Sources: ".into()),
                suffix: Some(".".into()),
                fill: Some(carto_core::Color::rgb(0x33, 0x33, 0x33).into()),
                index: Some(0),
                ..spec()
            },
        )
        .unwrap();
    }
    let result = assert_edit_matches(
        &mut s,
        "page.attribution.add",
        args.clone(),
        add,
        state_renumbered,
    );
    assert_eq!(s.undo_label(), Some("Add attribution “Credits”"));
    let art = first_block(&s);
    assert_eq!(
        result,
        result_json(&s.art_get(&art).unwrap()).unwrap(),
        "the result is the record"
    );
    assert_eq!(result["node"]["kind"]["credits"], json!([OVERTURE_OSM]));
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "page.attribution.add", args);

    // Reading a block matches attribution_get; art.node.get reports the
    // same node.
    let art = first_block(&s);
    s.take_change_events();
    let direct = result_json(&s.attribution_get(&art).unwrap()).unwrap();
    assert_eq!(direct["node"]["kind"]["type"], "attribution");
    assert_eq!(direct["current"], json!([OVERTURE_OSM]));
    assert_eq!(direct["stale"], false);
    assert_eq!(direct["sources"].as_array().unwrap().len(), 2);
    assert_inspect_matches(
        &mut s,
        "page.attribution.get",
        json!({"art_id": art}),
        direct.clone(),
    );
    assert_reads_every_argument(&mut s, "page.attribution.get", json!({"art_id": art}));
    let node = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.node.get", json!({"art_id": art})),
    ));
    assert_eq!(node["node"], direct["node"]);

    // Changing the typography, affixes and scope, one step; the same again
    // is unchanged.
    let args = json!({"art_id": art, "scope": {"type": "page"},
        "font": {"size_pt": 8.0, "italic": true}, "align": "left", "tracking_pt": 0.0,
        "separator": "\n", "prefix": "Data: ", "suffix": ""});
    assert_edit_matches(
        &mut s,
        "page.attribution.set",
        args.clone(),
        |s| {
            let art = first_block(s);
            assert!(
                s.set_attribution(
                    &art,
                    AttributionPatch {
                        scope: Some(AttributionScope::Page),
                        font: Some(FontPatch {
                            size_pt: Some(8.0),
                            italic: Some(true),
                            ..FontPatch::default()
                        }),
                        align: Some(carto_core::art::TextAlign::Left),
                        tracking_pt: Some(0.0),
                        separator: Some("\n".into()),
                        prefix: Some("Data: ".into()),
                        suffix: Some(String::new()),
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
            InvokeRequest::new("page.attribution.set", args.clone())
        ),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "page.attribution.set", args);
    assert_eq!(s.revision(), revision);

    // Applying: unchanged while current; one step once a Natural Earth
    // layer is drawn, with the before and after credits.
    let args = json!({"art_id": art});
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("page.attribution.apply", args.clone())
        ),
        Outcome::Unchanged { revision }
    );
    catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    let result = assert_edit_matches(
        &mut s,
        "page.attribution.apply",
        args.clone(),
        |s| {
            let art = first_block(s);
            assert!(s.regenerate_attribution(&art).unwrap().changed);
        },
        state,
    );
    assert_eq!(result["before"], json!([OVERTURE_OSM]));
    assert_eq!(result["after"], json!([OVERTURE_OSM, NATURAL_EARTH]));
    assert_eq!(result["changed"], true);
    assert_reads_every_argument(&mut s, "page.attribution.apply", args);
}

#[test]
fn page_attribution_rows_refuse_bad_blocks_without_a_change() {
    let (mut s, dir, page, _) = session();
    catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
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
        let mut args = json!({"page_id": page, "at_pt": [40, 800],
            "font": {"family": "Helvetica", "size_pt": 7}});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    };
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "page.attribution.add",
            add(json!({"separator": ""})),
            "/separator",
            "range",
        ),
        (
            "page.attribution.add",
            add(json!({"prefix": "\u{7}"})),
            "/prefix",
            "range",
        ),
        (
            "page.attribution.add",
            add(json!({"font": {"family": "Helvetica", "size_pt": 0}})),
            "/font/size_pt",
            "range",
        ),
        (
            "page.attribution.add",
            add(json!({"scope": {"type": "frame", "id": rect}})),
            "/scope",
            "type",
        ),
        (
            "page.attribution.add",
            add(json!({"scope": {"type": "frame", "id": missing}})),
            "/scope",
            "missing_target",
        ),
        (
            "page.attribution.add",
            add(json!({"scope": {"type": "layer"}})),
            "/scope",
            "type",
        ),
        (
            "page.attribution.add",
            add(json!({"page_id": missing})),
            "/page_id",
            "missing_target",
        ),
        (
            "page.attribution.get",
            json!({"art_id": missing}),
            "/art_id",
            "missing_target",
        ),
        (
            "page.attribution.get",
            json!({"art_id": rect}),
            "/art_id",
            "type",
        ),
        (
            "page.attribution.set",
            json!({"art_id": rect, "prefix": "x"}),
            "/art_id",
            "type",
        ),
        (
            "page.attribution.set",
            json!({"art_id": art, "suffix": "x".repeat(1025)}),
            "/suffix",
            "range",
        ),
        (
            "page.attribution.apply",
            json!({"art_id": rect}),
            "/art_id",
            "type",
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

    // A locked block refuses set and apply; reading it still works.
    s.set_art_locked(&art, true).unwrap();
    let locked = state(&s);
    let revision = s.revision();
    for (operation, args) in [
        (
            "page.attribution.set",
            json!({"art_id": art, "prefix": "x"}),
        ),
        ("page.attribution.apply", json!({"art_id": art})),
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
    successful(invoke_approved(
        &mut s,
        InvokeRequest::new("page.attribution.get", json!({"art_id": art})),
    ));
    assert_eq!(state(&s), locked);
    assert_eq!(s.revision(), revision);
}
