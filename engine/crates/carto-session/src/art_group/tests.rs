use super::*;
use carto_core::Color;
use carto_core::art::text::FontSpec;
use carto_core::art::{PageSize, TextFrame};
use carto_core::command::ArtPatch;

use crate::{
    JobRequest, PageExportFormat, PageExportOptions, PageSpec, PathSpec, RectSpec, Started,
    TextAlign, TextSpec, TransformOp, TransformRequest,
};

fn content(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// `project.json` as written, without the revision line.
fn tree_bytes(s: &Session) -> String {
    serde_json::to_string_pretty(&content(s)).unwrap()
}

/// A session with an A4 page and three rectangles at whole points:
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
                    at_pt: [100.0 + 60.0 * f64::from(i), 100.0 + 40.0 * f64::from(i)],
                    size_pt: [80.0, 50.0],
                    corner_pt: None,
                    fill: Some(Color::rgb(0x33, 0x66, 0x99).into()),
                    stroke: Some(Color::BLACK.into()),
                    stroke_width_pt: Some(2.0),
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

fn move_by(s: &mut Session, ids: &[&str], dx: f64) -> Result<Vec<ArtRecord>, SessionError> {
    s.art_transform(TransformRequest {
        art_ids: ids.iter().map(|id| id.to_string()).collect(),
        op: TransformOp::Move {
            dx_pt: dx,
            dy_pt: 0.0,
        },
        origin_pt: None,
    })
}

#[test]
fn group_then_ungroup_then_undo_restores_the_identical_tree_in_one_step_each() {
    let (mut s, page, ids) = session();
    let flat = tree_bytes(&s);
    let bounds: Vec<[f64; 4]> = ids
        .iter()
        .map(|id| s.art_get(id).unwrap().bounds_pt)
        .collect();
    let group = s.art_group(&ids[..2], None).unwrap();
    assert_eq!(group.node.name, "Group 1");
    assert_eq!(group.node.kind.kind_name(), "group");
    assert_eq!(s.undo_label(), Some("Group “Group 1”"));
    assert_eq!((group.index, group.parent_id), (0, None));
    // The list is depth first, each child naming its group.
    let list = s.art_list(Some(&page)).unwrap();
    let rows: Vec<(String, Option<ArtId>, usize)> = list
        .iter()
        .map(|r| (r.node.name.clone(), r.parent_id, r.index))
        .collect();
    let gid = group.node.id;
    assert_eq!(
        rows,
        [
            ("Group 1".into(), None, 0),
            ("Rectangle 1".into(), Some(gid), 0),
            ("Rectangle 2".into(), Some(gid), 1),
            ("Rectangle 3".into(), None, 1),
        ]
    );
    // Nothing moved: each child's bounds are as before; the group's are
    // their union.
    for (id, b) in ids.iter().zip(&bounds) {
        assert_eq!(s.art_get(id).unwrap().bounds_pt, *b);
    }
    assert_eq!(group.bounds_pt[0], bounds[0][0]);
    assert_eq!(group.bounds_pt[3], bounds[1][3]);
    // Move the group: the children move with it, once even when a child
    // is selected with it.
    move_by(&mut s, &[&gid.to_string(), &ids[0]], 10.0).unwrap();
    assert_eq!(
        s.art_get(&ids[0]).unwrap().bounds_pt[0],
        bounds[0][0] + 10.0
    );
    let moved = tree_bytes(&s);
    // Ungroup, then undo: the identical tree, byte for byte.
    let children = s.art_ungroup(&gid.to_string()).unwrap();
    assert_eq!(s.undo_label(), Some("Ungroup “Group 1”"));
    assert_eq!(children.len(), 2);
    assert!(children.iter().all(|r| r.parent_id.is_none()));
    assert_eq!(
        s.art_get(&ids[0]).unwrap().bounds_pt[0],
        bounds[0][0] + 10.0
    );
    s.undo().unwrap();
    assert_eq!(tree_bytes(&s), moved);
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(tree_bytes(&s), flat);
}

#[test]
fn a_locked_group_refuses_edits_of_what_is_in_it_naming_the_group() {
    let (mut s, _, ids) = session();
    let gid = s.art_group(&ids[..2], None).unwrap().node.id.to_string();
    assert!(s.set_art_locked(&gid, true).unwrap());
    let before = content(&s);
    let locked = |e: SessionError| match e {
        SessionError::Locked(message) => message,
        other => panic!("{other:?}"),
    };
    let says = "artwork “Group 1” is locked";
    assert_eq!(locked(move_by(&mut s, &[&gid], 5.0).unwrap_err()), says);
    assert_eq!(locked(move_by(&mut s, &[&ids[0]], 5.0).unwrap_err()), says);
    let rename = ArtPatch {
        name: Some("Renamed".into()),
        ..ArtPatch::default()
    };
    assert_eq!(locked(s.set_art(&ids[1], rename).unwrap_err()), says);
    assert_eq!(locked(s.remove_art(&[ids[0].as_str()]).unwrap_err()), says);
    assert_eq!(locked(s.art_ungroup(&gid).unwrap_err()), says);
    assert_eq!(
        locked(s.art_reparent(&ids[0], None, None).unwrap_err()),
        says
    );
    assert_eq!(
        locked(s.art_reparent(&ids[2], Some(&gid), None).unwrap_err()),
        says
    );
    assert_eq!(
        locked(s.art_group(&[ids[0].clone()], None).unwrap_err()),
        says
    );
    assert_eq!(content(&s), before, "nothing changed");
    // Hidden from the page's hits, found with include_locked so the canvas
    // can surface the reason.
    let page = s.art_get(&gid).unwrap().page_id.to_string();
    let inside = [140.0, 120.0];
    assert!(s.art_hit(&page, inside, 0.0).unwrap().hits.is_empty());
    let hits = s.art_hit_scoped(&page, inside, 0.0, None, true).unwrap();
    assert_eq!(hits.hits[0].art_id.to_string(), gid);
    // A group holding a locked child cannot be removed or ungrouped.
    s.set_art_locked(&gid, false).unwrap();
    s.set_art_locked(&ids[0], true).unwrap();
    let child = "artwork “Rectangle 1” is locked";
    assert_eq!(locked(s.remove_art(&[gid.as_str()]).unwrap_err()), child);
    assert_eq!(locked(s.art_ungroup(&gid).unwrap_err()), child);
}

#[test]
fn reparent_and_isolated_hits_follow_the_tree() {
    let (mut s, page, ids) = session();
    let group = s.art_group(&ids[..2], Some("Pair")).unwrap();
    let gid = group.node.id.to_string();
    let bounds = s.art_get(&ids[2]).unwrap().bounds_pt;
    // Into the group, at the bottom: in place on the page, one step.
    let moved = s.art_reparent(&ids[2], Some(&gid), Some(0)).unwrap();
    assert_eq!(s.undo_label(), Some("Move “Rectangle 3”"));
    assert_eq!((moved.parent_id, moved.index), (Some(group.node.id), 0));
    assert_eq!(moved.bounds_pt, bounds);
    // Already there: no step.
    let revision = s.revision();
    s.art_reparent(&ids[2], Some(&gid), Some(0)).unwrap();
    assert_eq!(s.revision(), revision);
    // Isolation: hits inside the group report its children.
    let inside_first = [140.0, 120.0];
    let top = s.art_hit(&page, inside_first, 0.0).unwrap();
    assert_eq!(top.hits[0].art_id.to_string(), gid);
    let isolated = s
        .art_hit_scoped(&page, inside_first, 0.0, Some(&gid), false)
        .unwrap();
    assert_eq!(isolated.hits[0].art_id.to_string(), ids[0]);
    // Refusals: a cycle, a non-group, a scope that is not a group.
    let problem = |e: SessionError| match e {
        SessionError::Validation(p) => (p[0].path.clone(), p[0].message.clone()),
        other => panic!("{other:?}"),
    };
    let (path, message) = problem(s.art_reparent(&gid, Some(&gid), None).unwrap_err());
    assert_eq!(path, "/parent_id");
    assert!(message.contains("cannot go into itself"), "{message}");
    let (path, _) = problem(s.art_reparent(&gid, Some(&ids[0]), None).unwrap_err());
    assert_eq!(path, "/parent_id");
    let (path, _) = problem(
        s.art_hit_scoped(&page, inside_first, 0.0, Some(&ids[0]), false)
            .unwrap_err(),
    );
    assert_eq!(path, "/within");
    // Out to the top level, on top.
    let out = s.art_reparent(&ids[2], None, None).unwrap();
    assert_eq!((out.parent_id, out.index), (None, 1));
    assert_eq!(out.bounds_pt, bounds);
}

#[test]
fn a_hidden_group_hides_its_children_and_a_group_draws_as_its_children() {
    let (mut s, page, ids) = session();
    let export = |s: &Session, name: &str| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let options = PageExportOptions {
            format: PageExportFormat::Png,
            dpi: 72.0,
            ..PageExportOptions::default()
        };
        match s
            .export_page(&page, &path, &options, JobRequest::default(), &mut |_| true)
            .unwrap()
        {
            Started::New(_) => std::fs::read(&path).unwrap(),
            Started::Existing(record) => panic!("{record:?}"),
        }
    };
    let flat = export(&s, "flat.png");
    let gid = s.art_group(&ids[..2], None).unwrap().node.id.to_string();
    assert_eq!(
        export(&s, "grouped.png"),
        flat,
        "a group draws as its children"
    );
    // Moved by whole points, grouped and ungrouped draw the same.
    move_by(&mut s, &[&gid], 12.0).unwrap();
    let moved = export(&s, "moved.png");
    s.art_ungroup(&gid).unwrap();
    assert_eq!(export(&s, "ungrouped.png"), moved);
    s.undo().unwrap();
    // Hidden: no child is drawn or hit.
    s.set_art(
        &gid,
        ArtPatch {
            visible: Some(false),
            ..ArtPatch::default()
        },
    )
    .unwrap();
    assert!(
        s.art_hit(&page, [152.0, 120.0], 0.0)
            .unwrap()
            .hits
            .is_empty()
    );
    s.remove_art(&[gid.as_str()]).unwrap();
    let only_third = export(&s, "third.png");
    s.undo().unwrap();
    assert_eq!(export(&s, "hidden.png"), only_third);
    assert_eq!(s.page_scene(&page).unwrap().item_count, 1);
}

#[test]
fn a_path_text_follows_its_path_into_and_out_of_groups() {
    let (mut s, page, ids) = session();
    let path = s
        .add_path(
            &page,
            PathSpec {
                name: Some("Arc".into()),
                subpaths: None,
                svg_d: Some("M0 120 C150 0 270 0 420 120".into()),
                at_pt: Some([85.0, 320.0]),
                fill_rule: None,
                fill: None,
                stroke: Some(Color::BLACK.into()),
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let text = s
        .add_text(
            &page,
            TextSpec {
                name: None,
                at_pt: [0.0, 0.0],
                content: "Larkspur Range".into(),
                font: FontSpec::new("Georgia", 24.0),
                align: Some(TextAlign::Center),
                tracking_pt: None,
                fill: None,
                index: None,
                frame: Some(TextFrame::OnPath {
                    path: path.parse().unwrap(),
                    offset: 220.0,
                }),
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let laid = s.text_layout(&text).unwrap();
    let bounds = s.art_get(&text).unwrap().bounds_pt;
    assert!(laid.visible_glyph_count > 0);
    // The path alone in a group, then both in one: nothing moves.
    let solo = s.art_group(std::slice::from_ref(&path), None).unwrap();
    assert_eq!(s.text_layout(&text).unwrap(), laid);
    s.undo().unwrap();
    let both = s.art_group(&[path.clone(), text.clone()], None).unwrap();
    assert_eq!(s.text_layout(&text).unwrap(), laid);
    assert_eq!(s.art_get(&text).unwrap().bounds_pt, bounds);
    // Moving the group moves the text along with its path.
    move_by(&mut s, &[&both.node.id.to_string()], 30.0).unwrap();
    let shifted = s.art_get(&text).unwrap().bounds_pt;
    assert!((shifted[0] - bounds[0] - 30.0).abs() < 1e-6, "{shifted:?}");
    let _ = (solo, ids);
}

#[test]
fn appearance_slots_go_on_the_items_in_a_group_and_a_tagged_one_prints_in_cmyk() {
    use carto_core::color::ColorValue;

    use crate::{SlotKindName, SlotPatch, SlotSpec};

    let (mut s, page, ids) = session();
    let gid = s.art_group(&ids[..2], None).unwrap().node.id.to_string();
    // A group takes no appearance slot of its own (#866): nothing changes.
    let revision = s.revision();
    let error = s
        .art_appearance_add(&gid, SlotSpec::new(SlotKindName::Fill, Color::BLACK.into()))
        .unwrap_err();
    assert!(
        matches!(&error, SessionError::Validation(p) if p[0].message.contains("a group has no fill")),
        "{error:?}"
    );
    assert_eq!(s.revision(), revision);
    // An item in the group takes a CMYK stroke slot; disabled, it draws
    // nothing and the page blends in RGB; enabled, it is printed in CMYK
    // (#868).
    let slot = s
        .art_appearance_add(
            &ids[0],
            SlotSpec {
                width_pt: Some(2.0),
                enabled: Some(false),
                ..SlotSpec::new(
                    SlotKindName::Stroke,
                    ColorValue::cmyk(100.0, 72.0, 0.0, 6.0).into(),
                )
            },
        )
        .unwrap();
    let pdf = |s: &Session| {
        let dir = tempfile::tempdir().unwrap();
        let options = PageExportOptions {
            format: PageExportFormat::Pdf,
            ..PageExportOptions::default()
        };
        let file = dir.path().join("p.pdf");
        s.export_page(&page, &file, &options, JobRequest::default(), &mut |_| true)
            .unwrap();
        let bytes = std::fs::read(file).unwrap();
        let needle = b"/CS /DeviceCMYK";
        bytes.windows(needle.len()).any(|w| w == needle)
    };
    assert!(!pdf(&s), "nothing drawn is CMYK");
    s.art_appearance_set(
        &ids[0],
        &slot.id.to_string(),
        SlotPatch {
            enabled: Some(true),
            ..SlotPatch::default()
        },
    )
    .unwrap();
    assert!(pdf(&s), "the CMYK stroke in the group blends in CMYK");
}
