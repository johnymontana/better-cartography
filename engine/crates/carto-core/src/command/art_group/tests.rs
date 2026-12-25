use super::*;
use crate::art::transform::{rotate_about, scale_about, translate};
use crate::art::{MAX_GROUP_DEPTH, Page};
use crate::command::History;

fn rect(name: &str, x: f64, y: f64) -> ArtNode {
    let mut node = ArtNode::new(
        name,
        ArtKind::Rect {
            w: 20.0,
            h: 10.0,
            corner: 0.0,
        },
    );
    node.transform = translate(&IDENTITY, x, y);
    node
}

/// A project with one page holding four rectangles, bottom first: one
/// turned, one scaled.
fn project() -> (Project, PageId, Vec<ArtId>) {
    let mut p = Project::new("Groups");
    let mut page = Page::new("One", [500.0, 500.0]);
    page.items.push(rect("a", 10.0, 10.0));
    let mut b = rect("b", 50.0, 20.0);
    b.transform = rotate_about(&b.transform, [60.0, 25.0], 30.0);
    page.items.push(b);
    let mut c = rect("c", 100.0, 40.0);
    c.transform = scale_about(&c.transform, [100.0, 40.0], 2.0, 0.5);
    page.items.push(c);
    page.items.push(rect("d", 200.0, 200.0));
    let ids = page.items.iter().map(|n| n.id).collect();
    let page_id = page.id;
    p.pages.push(page);
    (p, page_id, ids)
}

fn world(p: &Project, id: ArtId) -> [f64; 6] {
    p.world_transform(id).unwrap()
}

fn close(a: [f64; 6], b: [f64; 6]) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-9)
}

#[test]
fn group_ungroup_and_reparent_keep_world_transforms_and_undo_exactly() {
    let (mut p, _, ids) = project();
    let before = p.pages.clone();
    // The tree as `project.json` writes it (History bumps the revision).
    let tree = |p: &Project| serde_json::to_string_pretty(&p.pages).unwrap();
    let json = tree(&p);
    let worlds: Vec<_> = ids.iter().map(|id| world(&p, *id)).collect();
    let mut h = History::new();

    // Group b and c: the group takes c's place (the topmost of them) less
    // one, keeping their order.
    let group = GroupArt::new(vec![ids[2], ids[1]], "Group 1");
    let gid = group.group_id;
    h.execute(&mut p, Box::new(group)).unwrap();
    assert_eq!(h.undo_label(), Some("Group “Group 1”"));
    let items: Vec<ArtId> = p.pages[0].items.iter().map(|n| n.id).collect();
    assert_eq!(items, [ids[0], gid, ids[3]]);
    let at = p.art_location(ids[2]).unwrap();
    assert_eq!((at.parents.clone(), at.index), (vec![gid], 1));
    for (id, w) in ids.iter().zip(&worlds) {
        assert!(close(world(&p, *id), *w), "grouping moved {id}");
    }

    // Move the group, then put a top-level node into it: still in place.
    p.art_mut(gid).unwrap().transform = rotate_about(&IDENTITY, [80.0, 30.0], 45.0);
    let moved: Vec<_> = ids.iter().map(|id| world(&p, *id)).collect();
    let mut into = ReparentArt::new(ids[3], Some(gid), Some(0));
    into.apply(&mut p).unwrap();
    assert_eq!(p.art_location(ids[3]).unwrap().parents, vec![gid]);
    assert_eq!(p.art_location(ids[3]).unwrap().index, 0);
    assert!(close(world(&p, ids[3]), moved[3]));
    // Ungroup: the children take the group's place with `group · child`.
    let grouped = p.clone();
    let mut ungroup = UngroupArt::new(gid);
    ungroup.apply(&mut p).unwrap();
    assert_eq!(ungroup.label(), "Ungroup “Group 1”");
    assert!(p.art(gid).is_none());
    let items: Vec<ArtId> = p.pages[0].items.iter().map(|n| n.id).collect();
    assert_eq!(items, [ids[0], ids[3], ids[1], ids[2]]);
    for (id, w) in ids.iter().zip(&moved) {
        assert!(close(world(&p, *id), *w), "ungrouping moved {id}");
    }
    // Undo restores the identical tree, transforms and JSON.
    let grouped_json = grouped.to_json().unwrap();
    ungroup.revert(&mut p).unwrap();
    assert_eq!(p, grouped);
    assert_eq!(p.to_json().unwrap(), grouped_json, "byte-identical");
    into.revert(&mut p).unwrap();
    p.art_mut(gid).unwrap().transform = IDENTITY;
    h.undo(&mut p).unwrap();
    assert_eq!(p.pages, before);
    assert_eq!(tree(&p), json, "byte-identical");
    // Redo puts the same group (same id) back.
    h.redo(&mut p).unwrap();
    assert!(p.art(gid).is_some());
}

#[test]
fn reparent_moves_out_of_and_among_groups() {
    let (mut p, _, ids) = project();
    let mut outer = GroupArt::new(vec![ids[0], ids[1]], "Outer");
    outer.apply(&mut p).unwrap();
    let mut inner = GroupArt::new(vec![ids[1]], "Inner");
    inner.apply(&mut p).unwrap();
    assert_eq!(
        p.art_location(ids[1]).unwrap().parents,
        vec![outer.group_id, inner.group_id]
    );
    let w = world(&p, ids[1]);
    let before = p.clone();
    // Out to the top level, at the bottom.
    let mut out = ReparentArt::new(ids[1], None, Some(0));
    out.apply(&mut p).unwrap();
    assert_eq!(p.pages[0].items[0].id, ids[1]);
    assert!(close(world(&p, ids[1]), w));
    out.revert(&mut p).unwrap();
    assert_eq!(p, before);
    // Among siblings: inner to the bottom of outer.
    let mut down = ReparentArt::new(inner.group_id, Some(outer.group_id), Some(0));
    down.apply(&mut p).unwrap();
    assert_eq!(p.art_location(inner.group_id).unwrap().index, 0);
    down.revert(&mut p).unwrap();
    assert_eq!(p, before);
}

#[test]
fn cycles_depth_locks_and_other_pages_are_refused_with_nothing_changed() {
    let (mut p, _, ids) = project();
    let mut g = GroupArt::new(vec![ids[0]], "G");
    g.apply(&mut p).unwrap();
    let mut other_page = Page::new("Two", [100.0, 100.0]);
    let elsewhere = rect("e", 1.0, 1.0);
    let elsewhere_id = elsewhere.id;
    other_page.items.push(elsewhere);
    p.pages.push(other_page);
    let before = p.clone();
    let refused = |p: &mut Project, mut cmd: Box<dyn Command>, says: &str| {
        let error = cmd.apply(p).unwrap_err().to_string();
        assert!(error.contains(says), "{error}");
        assert_eq!(*p, before, "{error}");
    };
    // Into itself, into a node that is not a group, onto another page.
    refused(
        &mut p,
        Box::new(ReparentArt::new(g.group_id, Some(g.group_id), None)),
        "cannot go into itself",
    );
    refused(
        &mut p,
        Box::new(ReparentArt::new(ids[1], Some(ids[3]), None)),
        "not a group",
    );
    refused(
        &mut p,
        Box::new(ReparentArt::new(elsewhere_id, Some(g.group_id), None)),
        "its own page only",
    );
    // Siblings only, and something to group.
    refused(
        &mut p,
        Box::new(GroupArt::new(vec![ids[0], ids[1]], "X")),
        "share one parent",
    );
    refused(&mut p, Box::new(GroupArt::new(vec![], "X")), "at least one");
    refused(
        &mut p,
        Box::new(UngroupArt::new(ids[1])),
        "is a rectangle, not a group",
    );
    // A locked node, a locked group and a locked child refuse, the message
    // naming the locked node.
    p.art_mut(g.group_id).unwrap().locked = true;
    let locked = p.clone();
    for mut cmd in [
        Box::new(ReparentArt::new(ids[0], None, None)) as Box<dyn Command>,
        Box::new(ReparentArt::new(ids[1], Some(g.group_id), None)),
        Box::new(UngroupArt::new(g.group_id)),
        Box::new(GroupArt::new(vec![ids[0]], "X")),
    ] {
        let error = cmd.apply(&mut p).unwrap_err().to_string();
        assert_eq!(error, "artwork “G” is locked");
        assert_eq!(p, locked);
    }
    p.art_mut(g.group_id).unwrap().locked = false;
    p.art_mut(ids[0]).unwrap().locked = true;
    let error = UngroupArt::new(g.group_id).apply(&mut p).unwrap_err();
    assert_eq!(error.to_string(), "artwork “a” is locked");
}

#[test]
fn groups_nest_at_most_max_group_depth() {
    let (mut p, _, ids) = project();
    let mut top = ids[0];
    for i in 0..MAX_GROUP_DEPTH {
        let mut g = GroupArt::new(vec![top], format!("G{i}"));
        g.apply(&mut p).unwrap();
        top = g.group_id;
    }
    assert_eq!(crate::art::group::group_depth(p.art(top).unwrap()), 64);
    let before = p.clone();
    // A 65th level, by grouping or by moving a group into another, is
    // refused with the page unchanged.
    let error = GroupArt::new(vec![top], "G64").apply(&mut p).unwrap_err();
    assert!(error.to_string().contains("nest 65 deep"), "{error}");
    assert_eq!(p, before);
    let mut other = GroupArt::new(vec![ids[1]], "Other");
    other.apply(&mut p).unwrap();
    let with_other = p.clone();
    let error = ReparentArt::new(top, Some(other.group_id), None)
        .apply(&mut p)
        .unwrap_err();
    assert!(error.to_string().contains("nest 65 deep"), "{error}");
    assert_eq!(p, with_other);
    // The 64-deep project reads back from its JSON.
    let json = p.to_json().unwrap();
    assert_eq!(Project::from_json(&json).unwrap(), p);
}

#[test]
fn frozen_art_follows_only_the_box_and_undo_restores_binding_visibility_and_reader() {
    use crate::art::{FrameView, FrozenSource};
    use crate::command::{ArtPatch, SetArt};
    let (mut p, page, ids) = project();
    let frame = ids[0];
    let layer = crate::LayerId::new();
    p.art_mut(frame).unwrap().kind = ArtKind::Frame {
        w: 200.,
        h: 100.,
        view: FrameView::fixed([0., 0.], 25000.),
        clip: true,
    };
    let original = p.page(page).unwrap().clone();
    let mut node = ArtNode::new(
        "Frozen",
        ArtKind::Group {
            children: vec![rect("Source geometry", 0., 0.)],
            clip: None,
            mask: None,
        },
    );
    node.provenance = Some(Box::new(FrozenSource {
        frame,
        layer,
        snapshot: "0".repeat(64),
        key: "group".into(),
        bound: true,
        credits: vec![],
    }));
    node.transform = p.art(frame).unwrap().transform;
    let id = node.id;
    let mut h = History::new();
    h.execute(
        &mut p,
        Box::new(FreezeArt::new(frame, node.clone(), vec![layer])),
    )
    .unwrap();
    assert_eq!(p.schema_version, 17);
    assert_eq!(p.page(page).unwrap().items[1], node);
    let ArtKind::Frame { view, .. } = &p.art(frame).unwrap().kind else {
        panic!()
    };
    assert_eq!(view.overrides[&layer].visible, Some(false));
    let (copy, remap) = p
        .page(page)
        .unwrap()
        .duplicate_with_links("Copy".into())
        .unwrap();
    assert_eq!(
        copy.art(remap[&id])
            .unwrap()
            .provenance
            .as_ref()
            .unwrap()
            .frame,
        remap[&frame]
    );
    let json = p.to_json().unwrap();
    let reopened = Project::from_json(&json).unwrap();
    assert_eq!(reopened, p);
    let mut old: serde_json::Value = serde_json::from_str(&json).unwrap();
    old["schema_version"] = 16.into();
    assert!(Project::from_json(&old.to_string()).is_err());
    let moved = [0., 1., -1., 0., 200., 100.];
    h.execute(
        &mut p,
        Box::new(SetArt::new(
            frame,
            ArtPatch {
                transform: Some(moved),
                ..Default::default()
            },
        )),
    )
    .unwrap();
    assert_eq!(p.art(id).unwrap().transform, moved);
    h.undo(&mut p).unwrap();
    assert_eq!(p.art(id).unwrap(), &node);
    h.undo(&mut p).unwrap();
    assert_eq!(p.page(page), Some(&original));
    assert_eq!(p.schema_version, crate::BASE_SCHEMA_VERSION);
    h.redo(&mut p).unwrap();
    assert_eq!(p.art(id).unwrap(), &node);
}
