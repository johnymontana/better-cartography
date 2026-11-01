//! Conformance for the `page.scale_bar.*` adapters and `art.tree.remove`'s
//! `linked` choice (#853): each row's path through `invoke` does what the
//! direct `Session` call does, as one undo step, reads every argument it
//! declares, and refuses a bad link or value at the argument that holds it
//! without a change; removing a linked frame is refused with `linked` until
//! a choice is given.
use serde_json::{Value, json};

use carto_core::art::{PT_PER_MM, PageSize};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{
    Color, FramePatch, FrameSpec, LinkedArt, PageSpec, ScaleBarPatch, ScaleBarSpec, Session,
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

fn frame(name: &str, at: [f64; 2], scale: f64) -> FrameSpec {
    FrameSpec {
        name: Some(name.into()),
        at_pt: Some(at),
        size_pt: Some([300.0, 200.0]),
        center: Some([0.0, 0.0]),
        scale_denominator: Some(scale),
        rotation_deg: None,
        clip: None,
        fill: None,
        stroke: Some(Color::BLACK.into()),
        stroke_width_pt: None,
        index: None,
    }
}

/// An Equal Earth session with one A4 page holding a 1:25 000 UTM frame, a
/// world locator and a bar on the UTM frame: (session, page, main, locator,
/// bar).
fn session() -> (Session, String, String, String, String) {
    let mut s = Session::new("Bars");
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
    let main = s
        .add_frame(&page, frame("Main", [40.0, 40.0], 25_000.0))
        .unwrap()
        .node
        .id
        .to_string();
    s.set_frame(
        &main,
        FramePatch {
            crs: Some(Some("EPSG:32632".into())),
            center: Some([500_000.0, 5_200_000.0]),
            ..FramePatch::default()
        },
    )
    .unwrap();
    let locator = s
        .add_frame(&page, frame("Locator", [40.0, 500.0], 300_000_000.0))
        .unwrap()
        .node
        .id
        .to_string();
    let bar = s
        .add_scale_bar(&page, spec(&main))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, page, main, locator, bar)
}

fn spec(frame: &str) -> ScaleBarSpec {
    ScaleBarSpec {
        name: None,
        frame: frame.into(),
        at_pt: [40.0, 260.0],
        length_hint_pt: None,
        units: None,
        segments: None,
        style: None,
        font: None,
        show_note: None,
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
fn page_scale_bar_adapters_match_session_and_one_history_step() {
    // A bar with every optional argument.
    let (mut s, page, main, _, _) = session();
    let args = json!({"page_id": page, "frame": main, "at_pt": [60.0, 280.0],
        "length_hint_pt": 30.0 * PT_PER_MM, "units": "imperial", "segments": 2,
        "style": "ticks", "font": {"family": "Georgia", "size_pt": 9},
        "show_note": false, "name": "Feet", "fill": "#333333", "index": 0});
    fn add(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        let main = s.art_list(None).unwrap()[0].node.id.to_string();
        s.add_scale_bar(
            &page,
            ScaleBarSpec {
                name: Some("Feet".into()),
                at_pt: [60.0, 280.0],
                length_hint_pt: Some(30.0 * PT_PER_MM),
                units: Some(carto_core::art::ScaleUnits::Imperial),
                segments: Some(2),
                style: Some(carto_core::art::ScaleBarStyle::Ticks),
                font: Some(carto_core::art::FontSpec::new("Georgia", 9.0)),
                show_note: Some(false),
                fill: Some(Color::rgb(0x33, 0x33, 0x33).into()),
                index: Some(0),
                ..spec(&main)
            },
        )
        .unwrap();
    }
    assert_edit_matches(
        &mut s,
        "page.scale_bar.add",
        args.clone(),
        add,
        state_renumbered,
    );
    assert_eq!(s.undo_label(), Some("Add scale bar “Feet”"));
    s.undo().unwrap();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("page.scale_bar.add", args.clone()),
    ));
    let made = s.art_list(None).unwrap()[0].node.id.to_string();
    assert_eq!(
        result,
        result_json(&s.scale_bar_get(&made).unwrap()).unwrap(),
        "the result is the record"
    );
    assert_eq!(result["unit"], "ft");
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "page.scale_bar.add", args);

    // Reading a bar matches scale_bar_get; art.node.get reports its node.
    let (mut s, _, _, _, bar) = session();
    let direct = result_json(&s.scale_bar_get(&bar).unwrap()).unwrap();
    assert_eq!(direct["node"]["kind"]["type"], "scale_bar");
    assert_eq!(direct["method"], "projected");
    assert_eq!(direct["note"], "measured at frame centre");
    assert_inspect_matches(
        &mut s,
        "page.scale_bar.get",
        json!({"art_id": bar}),
        direct.clone(),
    );
    assert_reads_every_argument(&mut s, "page.scale_bar.get", json!({"art_id": bar}));
    let node = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.node.get", json!({"art_id": bar})),
    ));
    assert_eq!(node["node"], direct["node"]);

    // Changing it, one step; the same again is unchanged.
    let (mut s, _, _, locator, bar) = session();
    let args = json!({"art_id": bar, "frame": locator, "units": "imperial", "segments": 3,
        "length_hint_pt": 100.0, "style": "ticks", "font": {"size_pt": 10},
        "show_note": false});
    assert_edit_matches(
        &mut s,
        "page.scale_bar.set",
        args.clone(),
        |s| {
            let items = s.art_list(None).unwrap();
            let (locator, bar) = (items[1].node.id.to_string(), items[2].node.id.to_string());
            assert!(
                s.set_scale_bar(
                    &bar,
                    ScaleBarPatch {
                        frame: Some(locator),
                        units: Some(carto_core::art::ScaleUnits::Imperial),
                        segments: Some(3),
                        length_hint_pt: Some(100.0),
                        style: Some(carto_core::art::ScaleBarStyle::Ticks),
                        font: Some(carto_core::command::FontPatch {
                            size_pt: Some(10.0),
                            ..Default::default()
                        }),
                        show_note: Some(false),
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
            InvokeRequest::new("page.scale_bar.set", args.clone())
        ),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "page.scale_bar.set", args);
    assert_eq!(s.revision(), revision);
}

#[test]
fn page_scale_bar_rows_refuse_bad_links_and_values_without_a_change() {
    let (mut s, page, main, _, bar) = session();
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
            "page.scale_bar.add",
            add(json!({"frame": bar})),
            "/frame",
            "range",
        ),
        (
            "page.scale_bar.add",
            add(json!({"frame": missing})),
            "/frame",
            "range",
        ),
        (
            "page.scale_bar.add",
            add(json!({"segments": 11})),
            "/segments",
            "range",
        ),
        (
            "page.scale_bar.add",
            add(json!({"length_hint_pt": 0})),
            "/length_hint_pt",
            "range",
        ),
        (
            "page.scale_bar.add",
            add(json!({"units": "nautical"})),
            "/units",
            "enum",
        ),
        (
            "page.scale_bar.add",
            add(json!({"page_id": missing})),
            "/page_id",
            "missing_target",
        ),
        (
            "page.scale_bar.get",
            json!({"art_id": main}),
            "/art_id",
            "type",
        ),
        (
            "page.scale_bar.set",
            json!({"art_id": main, "segments": 2}),
            "/art_id",
            "type",
        ),
        (
            "page.scale_bar.set",
            json!({"art_id": bar, "frame": bar}),
            "/frame",
            "range",
        ),
        (
            "page.scale_bar.set",
            json!({"art_id": bar, "font": {"size_pt": -1}}),
            "/font/size_pt",
            "range",
        ),
        (
            "art.transform.apply",
            json!({"art_ids": [bar], "op": {"type": "scale", "sx": 2, "sy": 2}}),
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
    // A locked bar is denied for `unlocked`.
    s.set_art_locked(&bar, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("page.scale_bar.set", json!({"art_id": bar, "segments": 2}))
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "page.scale_bar.set".into(),
        }
    );
}

#[test]
fn art_tree_remove_refuses_a_linked_frame_and_takes_a_choice() {
    let (mut s, _, main, locator, bar) = session();
    let before = state(&s);
    let revision = s.revision();
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new("art.tree.remove", json!({"art_ids": [main]})),
    );
    let Outcome::ValidationError { errors } = &outcome else {
        panic!("{}", outcome.to_json());
    };
    assert_eq!(
        (errors[0].path.as_str(), errors[0].code.as_str()),
        ("/art_ids", "linked")
    );
    assert!(errors[0].message.contains(&bar), "{}", errors[0].message);
    assert_eq!(state(&s), before);
    assert_eq!(s.revision(), revision);

    for (linked, direct) in [
        (json!("remove"), LinkedArt::Remove),
        (
            json!({"retarget": locator}),
            LinkedArt::Retarget(locator.clone()),
        ),
    ] {
        let removed = s.remove_art_with(&[&main], Some(direct)).unwrap();
        let after = state(&s);
        let label = s.undo_label().unwrap().to_string();
        s.undo().unwrap();
        assert_eq!(state(&s), before);
        let revision = s.revision();
        let result = successful(invoke_approved(
            &mut s,
            InvokeRequest::new(
                "art.tree.remove",
                json!({"art_ids": [main], "linked": linked}),
            ),
        ));
        assert_eq!(result, json!(removed));
        assert_eq!(s.revision(), revision + 1, "one commit");
        assert_eq!(s.undo_label(), Some(label.as_str()));
        assert_eq!(state(&s), after);
        s.undo().unwrap();
        assert_eq!(state(&s), before, "one undo step");
    }
    let args = json!({"art_ids": [main], "linked": "remove"});
    assert_reads_every_argument(&mut s, "art.tree.remove", args);
}
