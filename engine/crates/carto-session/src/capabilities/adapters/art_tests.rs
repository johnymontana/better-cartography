//! Conformance for the `page.*` and `art.*` adapters (#837): each row's
//! path through `invoke` does what the direct `Session` call does, as one
//! undo step, and reads every argument it declares.
use serde_json::{Value, json};

use carto_core::art::{PT_PER_MM, PageSize};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::capabilities::{Prerequisite, find};
use crate::invoke::{InvokeRequest, Outcome};
use crate::policy::{Rule, rule_for};
use crate::{ArtPatch, Color, PagePatch, PageSpec, RectSpec, Session};

/// The project without revisions, to compare content across commits.
fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// [`state`] with the ids of pages and artwork renumbered in order of
/// appearance, for adds: the direct call and `invoke` each make a fresh id.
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

fn a4() -> PageSpec {
    PageSpec {
        name: None,
        size_pt: PageSize::A4.size_pt(false),
        margins_pt: None,
        bleed_pt: None,
        index: None,
    }
}

fn rect() -> RectSpec {
    RectSpec {
        name: Some("Box".into()),
        at_pt: [20.0 * PT_PER_MM, 20.0 * PT_PER_MM],
        size_pt: [50.0 * PT_PER_MM, 30.0 * PT_PER_MM],
        corner_pt: None,
        fill: Some(Color::rgb(0xcc, 0x33, 0x33).into()),
        stroke: None,
        stroke_width_pt: None,
        index: None,
    }
}

/// A session with one A4 page holding one rectangle: (session, page, art).
fn session() -> (Session, String, String) {
    let mut s = Session::new("Art");
    let page = s.add_page(a4()).unwrap().id.to_string();
    let art = s.add_rect(&page, rect()).unwrap().node.id.to_string();
    s.take_change_events();
    (s, page, art)
}

/// The edit `direct` makes, made through `invoke` instead: the same state
/// after, the same undo label, one undo step and one revision.
fn assert_edit_matches(s: &mut Session, operation: &str, args: Value, direct: fn(&mut Session)) {
    assert_edit_matches_with(s, operation, args, direct, state);
}

/// [`assert_edit_matches`] comparing states as `state` shows them.
fn assert_edit_matches_with(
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
    successful(invoke_approved(
        s,
        InvokeRequest::new(operation, args.clone()),
    ));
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
fn page_tree_list_and_art_reads_match_session() {
    let (mut s, page, art) = session();
    let second = s.add_page(a4()).unwrap().id.to_string();
    s.add_rect(&second, rect()).unwrap();
    s.take_change_events();
    let direct = result_json(&s.page_list()).unwrap();
    assert_eq!(direct.as_array().unwrap().len(), 2);
    assert_inspect_matches(&mut s, "page.tree.list", json!({}), direct);
    assert_reads_every_argument(&mut s, "page.tree.list", json!({}));
    let all = result_json(&s.art_list(None).unwrap()).unwrap();
    assert_eq!(all.as_array().unwrap().len(), 2);
    assert_inspect_matches(&mut s, "art.tree.list", json!({}), all);
    let one = result_json(&s.art_list(Some(&page)).unwrap()).unwrap();
    assert_eq!(one[0]["node"]["id"], art);
    assert_inspect_matches(&mut s, "art.tree.list", json!({"page_id": page}), one);
    assert_reads_every_argument(&mut s, "art.tree.list", json!({"page_id": page}));
    let record = result_json(&s.art_get(&art).unwrap()).unwrap();
    assert_eq!(record["page_id"], page);
    assert_inspect_matches(&mut s, "art.node.get", json!({"art_id": art}), record);
    assert_reads_every_argument(&mut s, "art.node.get", json!({"art_id": art}));
}

#[test]
fn page_adapters_match_session_and_one_history_step() {
    // A preset size, landscape, with every optional argument.
    let (mut s, _, _) = session();
    let args = json!({"name": "Poster", "size": "A3", "landscape": true,
        "margins_pt": [10.0, 10.0, 10.0, 10.0], "bleed_pt": 9.0, "index": 0});
    fn poster(s: &mut Session) {
        s.add_page(PageSpec {
            name: Some("Poster".into()),
            size_pt: PageSize::A3.size_pt(true),
            margins_pt: Some([10.0; 4]),
            bleed_pt: Some(9.0),
            index: Some(0),
        })
        .unwrap();
    }
    assert_edit_matches_with(
        &mut s,
        "page.tree.add",
        args.clone(),
        poster,
        state_renumbered,
    );
    let added = successful(s.invoke(InvokeRequest::new("page.tree.add", args.clone())));
    assert_eq!(added["index"], 0);
    assert_eq!(added["name"], "Poster");
    s.undo().unwrap();
    // The handler reads every argument, but size and size_pt are exclusive:
    // all given is refused at /size_pt, having read every one.
    let mut all = args.clone();
    all["size_pt"] = json!([100.0, 100.0]);
    let revision = s.revision();
    assert_reads_every_argument(&mut s, "page.tree.add", all);
    assert_eq!(s.revision(), revision);
    // An explicit size in points.
    assert_edit_matches_with(
        &mut s,
        "page.tree.add",
        json!({"size_pt": [500.0, 300.0]}),
        |s| {
            s.add_page(PageSpec {
                size_pt: [500.0, 300.0],
                ..a4()
            })
            .unwrap();
        },
        state_renumbered,
    );
    // Setup: the patch as PagePatch.
    let (mut s, page, _) = session();
    let patch = json!({"name": "Front", "size_pt": [600.0, 800.0],
        "margins_pt": [1.0, 2.0, 3.0, 4.0], "bleed_pt": 3.0,
        "guides": [{"axis": "vertical", "position_pt": 72.0}]});
    let args = json!({"page_id": page, "patch": patch});
    fn setup(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        let patch: PagePatch = serde_json::from_value(json!({"name": "Front",
            "size_pt": [600.0, 800.0], "margins_pt": [1.0, 2.0, 3.0, 4.0], "bleed_pt": 3.0,
            "guides": [{"axis": "vertical", "position_pt": 72.0}]}))
        .unwrap();
        assert!(s.set_page(&page, patch).unwrap());
    }
    assert_edit_matches(&mut s, "page.setup.set", args.clone(), setup);
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new("page.setup.set", args.clone())),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "page.setup.set", args);
    // Removal: staged, then one step that takes the artwork with it.
    let (mut s, page, _) = session();
    let args = json!({"page_id": page, "disposition":{"action":"remove"}});
    assert!(matches!(
        rule_for(find("page.tree.remove").unwrap()),
        Rule::Approve { .. }
    ));
    assert_edit_matches(&mut s, "page.tree.remove", args.clone(), |s| {
        let page = s.page_list()[0].id.to_string();
        s.remove_page(&page).unwrap();
    });
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "page.tree.remove", args);
}

#[test]
fn art_adapters_match_session_and_one_history_step() {
    // A rectangle with every argument.
    let (mut s, page, _) = session();
    let args = json!({"page_id": page, "at_pt": [10.0, 20.0], "size_pt": [30.0, 40.0],
        "corner_pt": 2.0, "name": "Frame", "fill": "#ffffff", "stroke": "#000000",
        "stroke_width_pt": 0.5, "index": 0});
    fn add(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        s.add_rect(
            &page,
            RectSpec {
                name: Some("Frame".into()),
                at_pt: [10.0, 20.0],
                size_pt: [30.0, 40.0],
                corner_pt: Some(2.0),
                fill: Some(Color::WHITE.into()),
                stroke: Some(Color::BLACK.into()),
                stroke_width_pt: Some(0.5),
                index: Some(0),
            },
        )
        .unwrap();
    }
    assert_edit_matches_with(&mut s, "art.rect.add", args.clone(), add, state_renumbered);
    assert_eq!(s.undo_label(), Some("Add rectangle “Frame”"));
    let made = s.art_list(None).unwrap()[0].clone();
    assert_eq!(made.index, 0, "at the index asked");
    s.undo().unwrap();
    let result = successful(s.invoke(InvokeRequest::new("art.rect.add", args.clone())));
    let made = s.art_list(None).unwrap()[0].clone();
    assert_eq!(
        result,
        result_json(&made).unwrap(),
        "the result is the record"
    );
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.rect.add", args);
    // Every patch field; null removes the fill.
    let (mut s, _, art) = session();
    let args = json!({"art_id": art, "name": " Moved ", "visible": false,
        "transform": [1.0, 0.0, 0.0, 1.0, 5.0, 6.0], "fill": null, "stroke": "#336699",
        "stroke_width_pt": 2.0, "size_pt": [7.0, 8.0], "corner_pt": 1.0});
    // fill_rule is a path's (#842): the rectangle refuses it, once read.
    let mut with_rule = args.clone();
    with_rule["fill_rule"] = json!("evenodd");
    with_rule["sides"] = json!(6);
    with_rule["points"] = json!(5);
    with_rule["inner"] = json!(0.4);
    // Clearing indicators is valid for a map frame, never a rectangle.
    with_rule["extent_indicators"] = json!([]);
    fn set(s: &mut Session) {
        let art = s.art_list(None).unwrap()[0].node.id.to_string();
        let patch: ArtPatch = serde_json::from_value(json!({"name": " Moved ",
            "visible": false, "transform": [1.0, 0.0, 0.0, 1.0, 5.0, 6.0], "fill": null,
            "stroke": "#336699", "stroke_width_pt": 2.0, "size_pt": [7.0, 8.0],
            "corner_pt": 1.0}))
        .unwrap();
        assert!(s.set_art(&art, patch).unwrap());
    }
    assert_edit_matches(&mut s, "art.node.set", args.clone(), set);
    let node = s.art_get(&art).unwrap().node;
    assert_eq!(node.name, "Moved");
    assert_eq!(node.appearance.fill_paint(), None, "null removed the fill");
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new("art.node.set", args.clone())),
        Outcome::Unchanged { revision }
    );
    let revision = s.revision();
    assert_reads_every_argument(&mut s, "art.node.set", with_rule);
    assert_eq!(s.revision(), revision, "refused for a rectangle");
    // An absent fill is left as it is.
    let (mut s, _, art) = session();
    successful(s.invoke(InvokeRequest::new(
        "art.node.set",
        json!({"art_id": art, "visible": false}),
    )));
    assert!(
        s.art_get(&art)
            .unwrap()
            .node
            .appearance
            .fill_paint()
            .is_some()
    );
    // Removal: staged, one step for every node given.
    let (mut s, page, art) = session();
    let other = s.add_rect(&page, rect()).unwrap().node.id.to_string();
    s.take_change_events();
    let args = json!({"art_ids": [art, other, art]});
    assert!(matches!(
        rule_for(find("art.tree.remove").unwrap()),
        Rule::Approve { .. }
    ));
    assert_edit_matches(&mut s, "art.tree.remove", args.clone(), |s| {
        let ids: Vec<String> = s
            .art_list(None)
            .unwrap()
            .iter()
            .map(|r| r.node.id.to_string())
            .collect();
        assert_eq!(s.remove_art(&[&ids[0], &ids[1], &ids[0]]).unwrap(), 2);
    });
    assert_eq!(s.undo_label(), Some("Remove artwork"));
    s.undo().unwrap();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.tree.remove", args.clone()),
    ));
    assert_eq!(result, 2);
    s.undo().unwrap();
    // #853's `linked` is not used when nothing is linked.
    let mut args = args;
    args["linked"] = json!("remove");
    assert_reads_every_argument(&mut s, "art.tree.remove", args);
}

/// Locking is a protection change (#322), as `layer.lock.set` is: staged
/// for the user, then one undo step; already so is `unchanged`.
#[test]
fn art_lock_set_is_a_protection_change_and_one_history_step() {
    let (mut s, _, art) = session();
    let row = find("art.lock.set").unwrap();
    assert!(row.prerequisites.contains(&Prerequisite::UserConsent));
    assert_eq!(
        rule_for(row),
        Rule::Approve {
            reason_code: "policy.protection_change"
        }
    );
    let args = json!({"art_id": art, "locked": true});
    let Outcome::NeedsApproval { .. } = s.invoke(InvokeRequest::new("art.lock.set", args.clone()))
    else {
        panic!("a lock change was not staged");
    };
    assert!(!s.art_get(&art).unwrap().node.locked, "nothing ran yet");
    assert_edit_matches(&mut s, "art.lock.set", args.clone(), |s| {
        let art = s.art_list(None).unwrap()[0].node.id.to_string();
        assert!(s.set_art_locked(&art, true).unwrap());
    });
    assert_eq!(s.undo_label(), Some("Lock “Box”"));
    let revision = s.revision();
    assert_eq!(
        invoke_approved(&mut s, InvokeRequest::new("art.lock.set", args.clone())),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(
        &mut s,
        "art.lock.set",
        json!({"art_id": art, "locked": false}),
    );
    assert!(!s.art_get(&art).unwrap().node.locked);
}

#[test]
fn page_and_art_rows_report_missing_targets_and_locks() {
    let (mut s, page, art) = session();
    let missing = "00000000-0000-0000-0000-000000000000";
    let revision = s.revision();
    for (operation, args, path) in [
        ("art.node.get", json!({"art_id": missing}), "/art_id"),
        ("art.tree.list", json!({"page_id": missing}), "/page_id"),
        (
            "art.rect.add",
            json!({"page_id": missing, "at_pt": [0.0, 0.0], "size_pt": [1.0, 1.0]}),
            "/page_id",
        ),
        (
            "art.node.set",
            json!({"art_id": missing, "visible": false}),
            "/art_id",
        ),
        (
            "art.tree.remove",
            json!({"art_ids": [art, missing]}),
            "/art_ids/1",
        ),
        (
            "page.setup.set",
            json!({"page_id": missing, "patch": {"bleed_pt": 1.0}}),
            "/page_id",
        ),
        ("page.tree.remove", json!({"page_id": missing}), "/page_id"),
    ] {
        let outcome = invoke_approved(&mut s, InvokeRequest::new(operation, args));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{operation}: {}", outcome.to_json());
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            (path, "missing_target"),
            "{operation}"
        );
    }
    // Bad values are the caller's, where they are.
    for (operation, args, path, code) in [
        ("page.tree.add", json!({}), "/size", "missing_required"),
        ("page.tree.add", json!({"size": "A9"}), "/size", "enum"),
        (
            "page.tree.add",
            json!({"size_pt": [100.0, 100.0], "landscape": true}),
            "/landscape",
            "format",
        ),
        (
            "page.tree.add",
            json!({"size_pt": [0.0, 100.0]}),
            "/size_pt",
            "range",
        ),
        (
            "art.rect.add",
            json!({"page_id": page, "at_pt": [0.0], "size_pt": [1.0, 1.0]}),
            "/at_pt",
            "type",
        ),
        (
            "art.node.set",
            json!({"art_id": art, "fill": "red"}),
            "/fill",
            "format",
        ),
    ] {
        let outcome = s.invoke(InvokeRequest::new(operation, args.clone()));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{operation} {args}: {}", outcome.to_json());
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            (path, code),
            "{operation} {args}"
        );
    }
    assert_eq!(s.revision(), revision, "nothing changed");
    // A locked node: every edit but unlocking is denied for `unlocked`.
    s.set_art_locked(&art, true).unwrap();
    let revision = s.revision();
    for (operation, args) in [
        ("art.node.set", json!({"art_id": art, "visible": false})),
        ("art.tree.remove", json!({"art_ids": [art]})),
        ("page.tree.remove", json!({"page_id": page})),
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
    assert_eq!(s.revision(), revision);
    successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.lock.set", json!({"art_id": art, "locked": false})),
    ));
    successful(s.invoke(InvokeRequest::new(
        "art.node.set",
        json!({"art_id": art, "visible": false}),
    )));
}

#[test]
fn page_lifecycle_dispatch_remaps_and_reorders() {
    let (mut s, page, original) = session();
    let before = state(&s);
    let revision = s.revision();
    let args = json!({"page_id": page, "name":"Copy"});
    let copy = successful(s.invoke(InvokeRequest::new("page.tree.add_copy", args)));
    let id = copy["id"].as_str().unwrap();
    let new_art = s.art_list(Some(id)).unwrap()[0].node.id.to_string();
    assert_ne!(original, new_art);
    assert_eq!(s.revision(), revision + 1);
    let report = successful(s.invoke(InvokeRequest::new(
        "page.tree.list_dependencies",
        json!({"page_id": page}),
    )));
    assert_eq!(report["dependants"], json!([]));
    assert_eq!(report["revision"], revision + 1);
    let moved = successful(s.invoke(InvokeRequest::new(
        "page.tree.move",
        json!({"page_id":id,"index":0}),
    )));
    assert_eq!(moved, true);
    assert_eq!(s.page_list()[0].id.to_string(), id);
    s.undo().unwrap();
    assert_eq!(s.page_list()[1].id.to_string(), id);
    s.undo().unwrap();
    assert_eq!(state(&s), before);
}

#[test]
fn fire_finder_controlled_result_is_the_editable_group_and_checks_placement() {
    let (mut s, page, _) = session();
    let args = json!({"page_id":page, "width_pt":125., "at_pt":[10.,20.]});
    let before = state(&s);
    let res = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.fire_finder.add", args.clone()),
    ));
    let id = res["node"]["id"].as_str().unwrap();
    assert_eq!(res, result_json(&s.art_get(id).unwrap()).unwrap());
    assert_eq!(res["node"]["kind"]["type"], "group");
    assert_eq!(res["node"]["transform"][4], 10.);
    s.undo().unwrap();
    assert_eq!(state(&s), before);
    let refused = s.invoke(InvokeRequest::new(
        "art.fire_finder.add",
        json!({"page_id": page, "width_pt": -1.}),
    ));
    assert!(!matches!(refused, Outcome::Success { .. }));
    assert_eq!(state(&s), before);
    assert_reads_every_argument(&mut s, "art.fire_finder.add", args);
}

#[test]
fn shape_adapters_match_session_and_preserve_identity() {
    use carto_core::art::ArtKind;
    let (mut s, page, _) = session();
    fn add(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        s.add_shape(
            &page,
            crate::ShapeSpec {
                kind: crate::ShapeType::Star,
                at_pt: [30., 50.],
                size_pt: [50., 60.],
                points: Some(8),
                inner: Some(0.4),
                sides: None,
                corner_pt: None,
            },
        )
        .unwrap();
    }
    let args = json!({"page_id":page,"kind":"star","at_pt":[30.,50.],"size_pt":[50.,60.],"points":8,"inner":0.4});
    assert_edit_matches_with(&mut s, "art.shape.add", args.clone(), add, state_renumbered);
    let id = s
        .art_list(Some(&page))
        .unwrap()
        .last()
        .unwrap()
        .node
        .id
        .to_string();
    let mut all = args;
    all["sides"] = json!(5);
    all["corner_pt"] = json!(3.);
    let before = state(&s);
    // These fields apply to other shapes, so the star must refuse them.
    assert_reads_every_argument(&mut s, "art.shape.add", all);
    assert_eq!(state(&s), before);
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("shapes.bcarto");
    s.save_package(&package).unwrap();
    let mut s = Session::open_package(&package).unwrap();
    assert!(matches!(
        s.art_get(&id).unwrap().node.kind,
        ArtKind::Star { points: 8, .. }
    ));
    fn expand(s: &mut Session) {
        let id = s
            .art_list(None)
            .unwrap()
            .last()
            .unwrap()
            .node
            .id
            .to_string();
        s.expand_shape(&id).unwrap();
    }
    let args = json!({"art_id":id});
    assert_edit_matches(&mut s, "art.shape.expand", args.clone(), expand);
    let path = s.art_get(&id).unwrap();
    assert!(matches!(&path.node.kind,ArtKind::Path{subpaths,..} if subpaths[0].nodes.len()==16));
    let revision = s.revision();
    assert_reads_every_argument(&mut s, "art.shape.expand", args);
    assert_eq!(s.revision(), revision, "already expanded");
    s.undo().unwrap();
    s.set_art_locked(&id, true).unwrap();
    let before = state(&s);
    assert!(s.expand_shape(&id).is_err());
    assert_eq!(state(&s), before);
}
