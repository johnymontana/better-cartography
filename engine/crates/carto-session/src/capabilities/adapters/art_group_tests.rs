//! Conformance for the #855 adapters: `art.tree.group`, `art.tree.ungroup`
//! and `art.tree.move` through `invoke` do what the direct `Session` calls
//! do, as one undo step, read every argument they declare, and refuse bad
//! input, cycles and locks without a change; `art.hit.query`'s `within`
//! and `include_locked` scope a hit as `Session::art_hit_scoped` does.
use serde_json::{Value, json};

use carto_core::art::PageSize;

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, PageSpec, RectSpec, Session};

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// `state` with the new group's id `id` written as `GROUP`, so two groups
/// made the same way compare equal.
fn state_as(s: &Session, id: &str) -> String {
    state(s).to_string().replace(id, "GROUP")
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// A session with one A4 page holding three overlapping rectangles:
/// (session, page, [ids bottom first]).
fn session() -> (Session, String, Vec<String>) {
    let mut s = Session::new("Groups");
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
    let ids = (0..3)
        .map(|i| {
            s.add_rect(
                &page,
                RectSpec {
                    name: None,
                    at_pt: [100.0 + 30.0 * f64::from(i), 100.0 + 20.0 * f64::from(i)],
                    size_pt: [60.0, 40.0],
                    corner_pt: None,
                    fill: Some(Color::rgb(0x33, 0x66, 0x99).into()),
                    stroke: None,
                    stroke_width_pt: None,
                    index: None,
                },
            )
            .unwrap()
            .node
            .id
            .to_string()
        })
        .collect();
    s.take_change_events();
    (s, page, ids)
}

/// One commit, the undo label `label`, and undo back to `before`.
fn assert_one_step(s: &mut Session, revision: u64, label: &str, before: &Value) {
    assert_eq!(s.revision(), revision + 1, "{label}: one commit");
    assert_eq!(s.undo_label(), Some(label));
    s.undo().unwrap();
    assert_eq!(&state(s), before, "{label}: one undo step");
    s.redo().unwrap();
}

#[test]
fn art_group_adapters_match_session_and_one_history_step() {
    // art.tree.group: the same tree as art_group, the group's id aside.
    let (mut s, _, own) = session();
    let flat = state(&s);
    let group = s.art_group(&own[..2], Some("Pair")).unwrap();
    let direct = state_as(&s, &group.node.id.to_string());
    s.undo().unwrap();
    let args = json!({"art_ids": [own[0], own[1]], "name": "Pair"});
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.tree.group", args.clone()),
    ));
    let gid = result["node"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        state_as(&s, &gid),
        direct,
        "invoke and the direct call differ"
    );
    let mut direct_record = group;
    direct_record.node.id = gid.parse().unwrap();
    assert_eq!(result, result_json(&direct_record).unwrap(), "the record");
    assert_one_step(&mut s, revision, "Group “Pair”", &flat);

    // art.hit.query, scoped to the group, and with locked nodes.
    let page = s.art_get(&gid).unwrap().page_id.to_string();
    let hit = json!({"page_id": page, "point_pt": [110.0, 110.0], "tolerance_pt": 0.0,
        "within": gid, "include_locked": true});
    let scoped = s
        .art_hit_scoped(&page, [110.0, 110.0], 0.0, Some(&gid), true)
        .unwrap();
    assert_eq!(scoped.hits[0].art_id.to_string(), own[0]);
    s.take_change_events();
    assert_inspect_matches(
        &mut s,
        "art.hit.query",
        hit.clone(),
        result_json(&scoped).unwrap(),
    );
    assert_reads_every_argument(&mut s, "art.hit.query", hit);

    // art.tree.move: the third rectangle into the group, at the bottom.
    let before = state(&s);
    let direct_record = s.art_reparent(&own[2], Some(&gid), Some(0)).unwrap();
    let after = state(&s);
    s.undo().unwrap();
    let args = json!({"art_id": own[2], "parent_id": gid, "index": 0});
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.tree.move", args.clone()),
    ));
    assert_eq!(result, result_json(&direct_record).unwrap());
    assert_eq!(state(&s), after);
    assert_one_step(&mut s, revision, "Move “Rectangle 3”", &before);
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.tree.move", args);
    s.undo().unwrap();

    // art.tree.ungroup.
    let before = state(&s);
    let direct_records = s.art_ungroup(&gid).unwrap();
    let after = state(&s);
    s.undo().unwrap();
    let args = json!({"art_id": gid});
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.tree.ungroup", args.clone()),
    ));
    assert_eq!(result, result_json(&direct_records).unwrap());
    assert_eq!(state(&s), after);
    assert_one_step(&mut s, revision, "Ungroup “Pair”", &before);
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.tree.ungroup", args);
    s.undo().unwrap();
    assert_reads_every_argument(
        &mut s,
        "art.tree.group",
        json!({"art_ids": [own[0]], "name": "Solo"}),
    );
}

#[test]
fn art_group_rows_refuse_bad_input_cycles_and_locks_without_a_change() {
    let (mut s, page, ids) = session();
    let gid = s.art_group(&ids[..2], None).unwrap().node.id.to_string();
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.tree.group",
            json!({"art_ids": []}),
            "/art_ids",
            "range",
        ),
        (
            "art.tree.group",
            json!({"art_ids": [ids[0], ids[2]]}),
            "/art_ids",
            "range",
        ),
        (
            "art.tree.group",
            json!({"art_ids": [ids[2], missing]}),
            "/art_ids/1",
            "missing_target",
        ),
        (
            "art.tree.ungroup",
            json!({"art_id": ids[2]}),
            "/art_id",
            "range",
        ),
        (
            "art.tree.move",
            json!({"art_id": gid, "parent_id": gid}),
            "/parent_id",
            "range",
        ),
        (
            "art.tree.move",
            json!({"art_id": ids[2], "parent_id": ids[0]}),
            "/parent_id",
            "range",
        ),
        (
            "art.tree.move",
            json!({"art_id": ids[2], "index": -1}),
            "/index",
            "range",
        ),
        (
            "art.hit.query",
            json!({"page_id": page, "point_pt": [1.0, 1.0], "tolerance_pt": 0.0,
                "within": ids[2]}),
            "/within",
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
    // A locked group is denied for `unlocked`, and so is what is in it.
    s.set_art_locked(&gid, true).unwrap();
    let locked = state(&s);
    for (operation, args) in [
        ("art.tree.ungroup", json!({"art_id": gid})),
        ("art.tree.move", json!({"art_id": ids[0]})),
        ("art.tree.move", json!({"art_id": ids[2], "parent_id": gid})),
        ("art.tree.group", json!({"art_ids": [ids[0]]})),
        (
            "art.transform.apply",
            json!({"art_ids": [ids[1]], "op": {"type": "move", "dx_pt": 5.0, "dy_pt": 0.0}}),
        ),
    ] {
        assert_eq!(
            invoke_approved(&mut s, InvokeRequest::new(operation, args)),
            Outcome::Denied {
                diagnostic: None,
                reason_code: "prerequisite.unlocked".into(),
                scope: operation.into(),
            }
        );
    }
    assert_eq!(state(&s), locked);
}
