use super::*;
use crate::Color;
use crate::art::hit::{HitPart, hit_page, hit_scope};
use crate::art::transform::{rotate_about, translate};
use crate::art::{Appearance, FrameView, Paint};
use crate::command::{Command, GroupArt};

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
    node.appearance = Appearance::fill(Paint::solid(Color::rgb(0x33, 0x66, 0x99)));
    node
}

fn group(name: &str, transform: Affine, children: Vec<ArtNode>) -> ArtNode {
    let mut node = ArtNode::new(
        name,
        ArtKind::Group {
            children,
            clip: None,
            mask: None,
        },
    );
    node.transform = transform;
    node
}

/// A page with a rectangle at the top level and a turned group holding a
/// rectangle and a group holding another.
fn page() -> (Project, [ArtId; 5]) {
    let a = rect("a", 300.0, 300.0);
    let b = rect("b", 0.0, 0.0);
    let c = rect("c", 40.0, 0.0);
    let inner = group("Inner", translate(&IDENTITY, 0.0, 20.0), vec![c]);
    let outer = group(
        "Outer",
        rotate_about(&translate(&IDENTITY, 100.0, 100.0), [100.0, 100.0], 90.0),
        vec![b, inner],
    );
    let ids = [
        a.id,
        outer.id,
        page_child(&outer, 0),
        page_child(&outer, 1),
        {
            let ArtKind::Group { children, .. } = &outer.kind else {
                unreachable!()
            };
            page_child(&children[1], 0)
        },
    ];
    let mut page = Page::new("One", [500.0, 500.0]);
    page.items = vec![a, outer];
    let mut p = Project::new("Groups");
    p.pages.push(page);
    (p, ids)
}

fn page_child(node: &ArtNode, i: usize) -> ArtId {
    match &node.kind {
        ArtKind::Group { children, .. } => children[i].id,
        _ => panic!("not a group"),
    }
}

#[test]
fn nested_nodes_are_found_placed_and_bounded_through_their_groups() {
    let (p, [a, outer, b, inner, c]) = page();
    let page = &p.pages[0];
    assert_eq!(page.art(c).unwrap().name, "c");
    assert_eq!(page.art_path(c), Some(vec![1, 1, 0]));
    let at = p.art_location(c).unwrap();
    assert_eq!((at.parents, at.index), (vec![outer, inner], 0));
    assert_eq!(p.art_location(a).unwrap().parent(), None);
    // c's page transform is outer · inner · c, as find_placed gives it.
    let world = p.world_transform(c).unwrap();
    let (found, placed) = find_placed(&page.items, c).unwrap();
    assert_eq!(found.id, c);
    assert_eq!(placed, world);
    assert_eq!(
        p.parent_transform(c).unwrap(),
        compose(
            &p.art(outer).unwrap().transform,
            &p.art(inner).unwrap().transform
        )
    );
    // Turned 90° clockwise about (100, 100): c's local (0, 0) is at
    // outer · (40, 20) = (80, 140).
    let [x, y] = crate::art::apply_transform(&world, [0.0, 0.0]);
    assert!(
        (x - 80.0).abs() < 1e-9 && (y - 140.0).abs() < 1e-9,
        "{x},{y}"
    );
    // A group's bounds are its children's, through its transform.
    let bounds = p.art(outer).unwrap().page_bounds();
    let union = [b, c]
        .map(|id| {
            p.art(id)
                .unwrap()
                .bounds_in(&p.parent_transform(id).unwrap())
        })
        .into_iter()
        .reduce(|u, v| {
            [
                u[0].min(v[0]),
                u[1].min(v[1]),
                u[2].max(v[2]),
                u[3].max(v[3]),
            ]
        })
        .unwrap();
    for (got, want) in bounds.iter().zip(union) {
        assert!((got - want).abs() < 1e-9, "{bounds:?} {union:?}");
    }
    assert_eq!(count(&page.items), 5);
    assert_eq!(all_nodes(&page.items).len(), 5);
    assert_eq!(group_depth(p.art(outer).unwrap()), 2);
}

#[test]
fn a_locked_or_hidden_group_locks_or_hides_what_is_in_it() {
    let (mut p, [a, outer, b, _inner, c]) = page();
    assert!(p.effective_lock(c).is_none());
    assert!(p.effectively_visible(c));
    p.art_mut(outer).unwrap().locked = true;
    assert_eq!(p.effective_lock(c).unwrap().name, "Outer");
    assert_eq!(p.effective_lock(b).unwrap().name, "Outer");
    assert!(p.effective_lock(a).is_none());
    // The nearest lock is named.
    p.art_mut(c).unwrap().locked = true;
    assert_eq!(p.effective_lock(c).unwrap().name, "c");
    p.art_mut(outer).unwrap().visible = false;
    assert!(!p.effectively_visible(c));
    assert_eq!(visible_nodes(&p.pages[0].items).len(), 1);
    assert!(p.effectively_visible(a));
}

#[test]
fn a_group_is_hit_through_its_visible_children_and_reports_its_own_id() {
    let (mut p, [_, outer, b, inner, c]) = page();
    let world_c = p.world_transform(c).unwrap();
    let inside_c = crate::art::apply_transform(&world_c, [10.0, 5.0]);
    let hits = hit_page(&p.pages[0], inside_c, 0.0);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].art_id, hits[0].part), (outer, HitPart::Fill));
    // Scoped to the outer group's children: the inner group; to the inner
    // group's: c.
    let scope = |p: &Project, id: ArtId, include_locked: bool| {
        let ArtKind::Group { children, .. } = &p.art(id).unwrap().kind else {
            unreachable!()
        };
        hit_scope(
            children,
            &p.world_transform(id).unwrap(),
            inside_c,
            0.0,
            include_locked,
            |_| None,
        )
    };
    assert_eq!(scope(&p, outer, false)[0].art_id, inner);
    assert_eq!(scope(&p, inner, false)[0].art_id, c);
    // A locked group is skipped on the page, unless locked nodes are
    // asked for; a hidden child is never hit.
    p.art_mut(outer).unwrap().locked = true;
    assert!(hit_page(&p.pages[0], inside_c, 0.0).is_empty());
    let page = &p.pages[0];
    let locked = hit_scope(&page.items, &IDENTITY, inside_c, 0.0, true, |_| None);
    assert_eq!(locked[0].art_id, outer);
    p.art_mut(outer).unwrap().locked = false;
    p.art_mut(c).unwrap().visible = false;
    assert!(hit_page(&p.pages[0], inside_c, 0.0).is_empty());
    let _ = b;
}

#[test]
fn a_group_draws_its_visible_children_under_their_transforms() {
    let (mut p, [_, outer, _, _, c]) = page();
    let node = p.art(outer).unwrap().clone();
    let items = node.kind.to_items(&node.appearance);
    assert_eq!(items.len(), 2, "b and the inner group");
    p.art_mut(c).unwrap().visible = false;
    let node = p.art(outer).unwrap().clone();
    assert_eq!(node.kind.to_items(&node.appearance).len(), 1);
    // A group refuses a fill of its own: its items carry their own.
    let mut filled = node.clone();
    filled.appearance = Appearance::fill(Paint::solid(Color::BLACK));
    let error = filled.validate().unwrap_err();
    assert_eq!(error.field, ArtField::Fill);
}

#[test]
fn ids_are_unique_through_groups_and_a_map_frame_inside_one_stays_rigid() {
    let (mut p, [a, outer, ..]) = page();
    // A duplicate id inside a group is refused.
    let duplicate = p.art(a).unwrap().clone();
    let ArtKind::Group { children, .. } = &mut p.art_mut(outer).unwrap().kind else {
        unreachable!()
    };
    children.push(duplicate);
    let error = p.pages[0].validate().unwrap_err();
    assert!(error.message.contains("is used twice"), "{error}");
    let ArtKind::Group { children, .. } = &mut p.art_mut(outer).unwrap().kind else {
        unreachable!()
    };
    children.pop();
    p.pages[0].validate().unwrap();
    // A frame in a turned group turns on the page with it (#895): valid.
    let frame = ArtNode::new(
        "Map",
        ArtKind::Frame {
            w: 100.0,
            h: 80.0,
            view: FrameView::fixed([0.0, 0.0], 1_000_000.0),
            clip: true,
        },
    );
    let ArtKind::Group { children, .. } = &mut p.art_mut(outer).unwrap().kind else {
        unreachable!()
    };
    children.push(frame);
    p.pages[0].validate().unwrap();
    // A scaled group would scale it: refused, at the frame inside.
    p.art_mut(outer).unwrap().transform = [2.0, 0.0, 0.0, 2.0, 10.0, 10.0];
    let error = p.pages[0].validate().unwrap_err();
    assert!(
        error.message.contains("map frame “Map” inside the group"),
        "{error}"
    );
    assert!(error.message.contains("may move and turn"), "{error}");
    assert_eq!(error.unavailable_until, None, "{error}");
    // In an unturned group it is fine.
    p.art_mut(outer).unwrap().transform = translate(&IDENTITY, 10.0, 10.0);
    p.pages[0].validate().unwrap();
}

#[test]
fn project_json_reads_deep_groups_and_refuses_deeper_nesting() {
    let (mut p, [a, ..]) = page();
    let mut top = a;
    for i in 0..MAX_GROUP_DEPTH {
        let mut g = GroupArt::new(vec![top], format!("G{i}"));
        g.apply(&mut p).unwrap();
        top = g.group_id;
    }
    let json = p.to_json().unwrap();
    assert_eq!(Project::from_json(&json).unwrap(), p);
    // Past the bound the text is refused before it is parsed.
    let deep = format!(
        "{}{}",
        "[".repeat(crate::project::MAX_PROJECT_JSON_DEPTH + 1),
        "]".repeat(crate::project::MAX_PROJECT_JSON_DEPTH + 1)
    );
    let error = Project::from_json(&deep).unwrap_err().to_string();
    assert!(error.contains("nests"), "{error}");
    // Brackets inside strings do not count.
    let mut named = p.clone();
    named.name = "[".repeat(1000);
    assert_eq!(
        Project::from_json(&named.to_json().unwrap()).unwrap(),
        named
    );
}
