use super::*;
use crate::Color;
use crate::art::hit::{HitPart, hit_group, hit_page};
use crate::art::path::parse_svg_d;
use crate::art::transform::translate;
use crate::art::{Appearance, IDENTITY, Page, Paint, Stroke};
use crate::command::{Command, GroupArt, RemoveArt, ReparentArt, SetGroupClip};
use crate::display_list::Item;

/// An ellipse of radii 50 × 30 centred on (50, 30), as four cubic arcs
/// (SVG arcs are not path data a path takes).
const ELLIPSE: &str = "M 100 30 C 100 46.57 77.61 60 50 60 C 22.39 60 0 46.57 0 30 \
                       C 0 13.43 22.39 0 50 0 C 77.61 0 100 13.43 100 30 Z";

fn rect(name: &str, x: f64, y: f64, w: f64, h: f64) -> ArtNode {
    let mut node = ArtNode::new(name, ArtKind::Rect { w, h, corner: 0.0 });
    node.transform = translate(&IDENTITY, x, y);
    node.appearance = Appearance::fill(Paint::solid(Color::rgb(0x33, 0x66, 0x99)));
    node
}

fn ellipse(x: f64, y: f64) -> ArtNode {
    let mut node = ArtNode::new(
        "Ellipse",
        ArtKind::Path {
            subpaths: parse_svg_d(ELLIPSE).unwrap(),
            fill_rule: FillRule::Nonzero,
        },
    );
    node.transform = translate(&IDENTITY, x, y);
    node.appearance = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
    node
}

fn group(name: &str, children: Vec<ArtNode>, clip: Option<ArtId>) -> ArtNode {
    let mut node = ArtNode::new(
        name,
        ArtKind::Group {
            children,
            clip,
            mask: None,
        },
    );
    node.transform = translate(&IDENTITY, 100.0, 200.0);
    node
}

/// Group “G” at (100, 200) of two rectangles covering (0, 0)–(200, 100)
/// and the ellipse at (50, 20) in its space, clipped by the ellipse:
/// (project, group, [left, right, ellipse]).
fn clipped() -> (Project, ArtId, [ArtId; 3]) {
    let (a, b, e) = (
        rect("Left", 0.0, 0.0, 100.0, 100.0),
        rect("Right", 100.0, 0.0, 100.0, 100.0),
        ellipse(50.0, 20.0),
    );
    let ids = [a.id, b.id, e.id];
    let g = group("G", vec![a, b, e], Some(ids[2]));
    let gid = g.id;
    let mut page = Page::new("One", [595.0, 842.0]);
    page.items.push(g);
    let mut p = Project::new("Clips");
    p.pages.push(page);
    (p, gid, ids)
}

#[test]
fn a_clipping_group_round_trips_and_a_plain_group_has_no_clip_key() {
    let (p, g, [_, _, e]) = clipped();
    crate::art::validate_pages(&p.pages).unwrap();
    let json = serde_json::to_string(&p.pages[0]).unwrap();
    assert!(json.contains(&format!("\"clip\":\"{e}\"")), "{json}");
    let back: Page = serde_json::from_str(&json).unwrap();
    assert_eq!(back, p.pages[0]);
    let plain = group("Plain", vec![rect("A", 0.0, 0.0, 1.0, 1.0)], None);
    let json = serde_json::to_string(&plain).unwrap();
    assert!(!json.contains("clip"), "{json}");
    assert_eq!(clip_of(p.art(g).unwrap()), Some(e));
    assert_eq!(p.clipping_group(e).map(|n| n.id), Some(g));
    assert_eq!(p.clipping_group(g), None);
}

#[test]
fn a_clip_must_be_a_rect_or_path_directly_in_the_group() {
    let (mut p, g, [a, _, _]) = clipped();
    // Dangling: a file naming a missing clip is refused when read.
    let mut json: serde_json::Value = serde_json::to_value(&p.pages[0]).unwrap();
    json["items"][0]["kind"]["clip"] = serde_json::json!(ArtId::new().to_string());
    let page: Page = serde_json::from_value(json).unwrap();
    let error = page.validate().unwrap_err();
    assert_eq!(error.field, ArtField::Items);
    assert!(error.message.contains("not directly in it"), "{error}");
    // A child of a group inside the group is not directly in it.
    let inner = group("Inner", vec![rect("Deep", 0.0, 0.0, 5.0, 5.0)], None);
    let deep = match &inner.kind {
        ArtKind::Group { children, .. } => children[0].id,
        _ => unreachable!(),
    };
    let inner_id = inner.id;
    if let ArtKind::Group { children, clip, .. } = &mut p.art_mut(g).unwrap().kind {
        children.push(inner);
        *clip = Some(deep);
    }
    let error = p.pages[0].validate().unwrap_err();
    assert!(error.message.contains("not directly in it"), "{error}");
    // A group does not clip.
    if let ArtKind::Group { clip, .. } = &mut p.art_mut(g).unwrap().kind {
        *clip = Some(inner_id);
    }
    let error = p.pages[0].validate().unwrap_err();
    assert!(
        error
            .message
            .contains("only a closed parametric shape or a path clips"),
        "{error}"
    );
    // A rectangle does.
    if let ArtKind::Group { clip, .. } = &mut p.art_mut(g).unwrap().kind {
        *clip = Some(a);
    }
    p.pages[0].validate().unwrap();
}

/// `n` clipping groups inside one another, each clipped by its own
/// rectangle.
fn nested(n: usize) -> ArtNode {
    let mut node = rect("Leaf", 0.0, 0.0, 10.0, 10.0);
    for i in 0..n {
        let by = rect(&format!("Clip {i}"), 0.0, 0.0, 10.0, 10.0);
        let by_id = by.id;
        node = ArtNode::new(
            format!("Level {i}"),
            ArtKind::Group {
                children: vec![node, by],
                clip: Some(by_id),
                mask: None,
            },
        );
    }
    node
}

#[test]
fn clipping_groups_nest_at_most_sixteen_deep() {
    let ok = nested(MAX_CLIP_DEPTH);
    assert_eq!(clip_depth(&ok), 16);
    ok.validate().unwrap();
    let error = nested(MAX_CLIP_DEPTH + 1).validate().unwrap_err();
    assert_eq!(error.field, ArtField::Clip);
    assert!(error.message.contains("nest 17 deep"), "{error}");
    // Grouping cannot get past it either: the 16 deep tree goes into a
    // new clipping group's child, then reparenting is refused.
    let mut p = Project::new("Deep");
    let mut page = Page::new("One", [595.0, 842.0]);
    let deep_id = ok.id;
    let by = rect("Outer clip", 0.0, 0.0, 10.0, 10.0);
    let by_id = by.id;
    let outer = ArtNode::new(
        "Outer",
        ArtKind::Group {
            children: vec![by],
            clip: Some(by_id),
            mask: None,
        },
    );
    let outer_id = outer.id;
    page.items.push(ok);
    page.items.push(outer);
    p.pages.push(page);
    let before = p.clone();
    let error = ReparentArt::new(deep_id, Some(outer_id), None)
        .apply(&mut p)
        .unwrap_err()
        .to_string();
    assert!(error.contains("nest 17 deep"), "{error}");
    assert_eq!(p, before);
}

#[test]
fn the_clip_outline_is_in_the_groups_space_and_the_clip_child_is_not_drawn() {
    let (p, g, [_, _, e]) = clipped();
    let node = p.art(g).unwrap();
    let outline = clip_outline(p.art(e).unwrap()).unwrap();
    // Moved by the ellipse's own transform: (50, 20)–(150, 80).
    assert_eq!(outline.bounds(), Some([50.0, 20.0, 150.0, 80.0]));
    assert_eq!(
        outline.commands.first(),
        Some(&PathCmd::MoveTo([150.0, 50.0]))
    );
    assert_eq!(outline.commands.last(), Some(&PathCmd::Close));
    let items = node.kind.to_items(&node.appearance);
    let [Item::Group(clipped)] = items.as_slice() else {
        panic!("{items:?}");
    };
    assert_eq!(clipped.clip.as_ref(), Some(&outline));
    // The two rectangles; the stroked ellipse is not drawn.
    assert_eq!(clipped.items.len(), 2);
    // A rectangle clip is its box, turned with the child.
    let mut r = rect("R", 0.0, 0.0, 10.0, 20.0);
    r.transform = crate::art::transform::from_parts([5.0, 5.0], 90.0, 1.0, 1.0);
    let b = clip_outline(&r).unwrap().bounds().unwrap();
    assert!(
        (b[0] - -15.0).abs() < 1e-4 && (b[2] - 5.0).abs() < 1e-4,
        "{b:?}"
    );
    // Only closed subpaths clip.
    let open = ArtNode::new(
        "Open",
        ArtKind::Path {
            subpaths: parse_svg_d("M 0 0 L 10 10").unwrap(),
            fill_rule: FillRule::Nonzero,
        },
    );
    assert!(clip_outline(&open).unwrap().is_empty());
    assert!(clip_outline(&group("G", vec![], None)).is_none());
}

#[test]
fn a_clipping_groups_bounds_are_its_clips() {
    let (p, g, _) = clipped();
    let node = p.art(g).unwrap();
    let b = node.page_bounds();
    // The ellipse at (150, 220) on the page, 100 × 60.
    assert!(
        (b[0] - 150.0).abs() < 1e-9
            && (b[1] - 220.0).abs() < 1e-9
            && (b[2] - 250.0).abs() < 1e-9
            && (b[3] - 280.0).abs() < 1e-9,
        "{b:?}"
    );
    // Its content still reaches (300, 300).
    assert_eq!(
        content_bounds_through(node, &node.transform),
        [100.0, 200.0, 300.0, 300.0]
    );
}

#[test]
fn hits_respect_the_clip() {
    let (p, g, [left, right, e]) = clipped();
    let page = &p.pages[0];
    // Inside the ellipse (centre (200, 250) on the page): the group.
    assert_eq!(hit_page(page, [200.0, 250.0], 0.0)[0].art_id, g);
    assert_eq!(hit_page(page, [160.0, 250.0], 0.0)[0].art_id, g);
    // On the left rectangle but outside the ellipse: nothing.
    assert!(hit_page(page, [105.0, 205.0], 0.0).is_empty());
    assert!(hit_page(page, [295.0, 295.0], 0.0).is_empty());
    // Isolated: the child under the point inside the clip; the ellipse
    // only on its outline.
    let node = page.art(g).unwrap();
    let world = node.transform;
    let ids = |pt: [f64; 2], tol: f64| -> Vec<(ArtId, HitPart)> {
        hit_group(node, &world, pt, tol, false, |_| None)
            .into_iter()
            .map(|h| (h.art_id, h.part))
            .collect()
    };
    assert_eq!(ids([170.0, 250.0], 0.0), vec![(left, HitPart::Fill)]);
    assert_eq!(ids([230.0, 250.0], 0.0), vec![(right, HitPart::Fill)]);
    assert_eq!(ids([105.0, 205.0], 0.0), vec![]);
    // The ellipse's leftmost point (150, 250), within 1 pt: the ellipse,
    // and the left rectangle inside the clip there.
    assert_eq!(
        ids([150.5, 250.0], 1.0),
        vec![(e, HitPart::Stroke), (left, HitPart::Fill)]
    );
    assert_eq!(ids([149.0, 250.0], 2.0), vec![(e, HitPart::Stroke)]);
    // Without a clip it is hit_scope.
    let (mut q, g2, [left2, _, _]) = clipped();
    if let ArtKind::Group { clip, .. } = &mut q.art_mut(g2).unwrap().kind {
        *clip = None;
    }
    let plain = q.art(g2).unwrap();
    assert_eq!(
        hit_group(plain, &world, [105.0, 205.0], 0.0, false, |_| None)[0].art_id,
        left2
    );
}

#[test]
fn a_clip_child_leaves_its_group_only_after_a_release() {
    let (mut p, g, [left, _, e]) = clipped();
    let before = p.clone();
    let says = "“Ellipse” is the clipping path of “G”; release the clip first";
    let error = RemoveArt::new(e).apply(&mut p).unwrap_err().to_string();
    assert_eq!(error, says);
    let error = ReparentArt::new(e, None, None)
        .apply(&mut p)
        .unwrap_err()
        .to_string();
    assert_eq!(error, says);
    let error = GroupArt::new(vec![left, e], "Sub")
        .apply(&mut p)
        .unwrap_err()
        .to_string();
    assert_eq!(error, says);
    assert_eq!(p, before);
    // Restacking it inside the group is fine.
    let mut restack = ReparentArt::new(e, Some(g), Some(0));
    restack.apply(&mut p).unwrap();
    restack.revert(&mut p).unwrap();
    assert_eq!(p, before);
    // Released, it goes.
    let mut release = SetGroupClip::new(g, Some(e), None);
    release.apply(&mut p).unwrap();
    RemoveArt::new(e).apply(&mut p).unwrap();
}

/// #874 with #879: a placed image is never a clip (it has no outline to
/// clip by and is refused as one), but draws as a clipping group's content.
#[test]
fn a_placed_image_does_not_clip_but_is_clipped() {
    let mut photo = ArtNode::new(
        "Photo",
        ArtKind::Image {
            asset: "photo.png".into(),
            sha256: "0".repeat(64),
            px: [100, 50],
            crop_px: [0.0, 0.0, 100.0, 50.0],
            w: 100.0,
            h: 50.0,
            profile: None,
            source_name: "photo.png".into(),
        },
    );
    photo.appearance = Appearance::fill(Paint::solid(Color::rgb(0x33, 0x66, 0x99)));
    assert!(!can_clip(&photo));
    assert!(clip_outline(&photo).is_none());
    let pid = photo.id;
    let refused = group(
        "By image",
        vec![photo.clone(), ellipse(0.0, 0.0)],
        Some(pid),
    );
    let err = refused.validate().unwrap_err();
    assert!(
        err.message
            .contains("only a closed parametric shape or a path clips"),
        "{}",
        err.message
    );
    let e = ellipse(0.0, 0.0);
    let eid = e.id;
    let g = group("Clipped image", vec![photo, e], Some(eid));
    g.validate().unwrap();
    // The ellipse's bounds, not the image's, are the group's.
    let b = g.kind.local_bounds();
    assert!(
        (b[2] - 100.0).abs() < 1e-6 && (b[3] - 60.0).abs() < 1e-6,
        "{b:?}"
    );
}

/// Group “G” at (100, 200) of the two rectangles and the ellipse, masked
/// (#882) by the ellipse: (project, group, [left, right, ellipse]).
fn masked(kind: MaskKind, invert: bool) -> (Project, ArtId, [ArtId; 3]) {
    let (mut p, g, ids) = clipped();
    if let ArtKind::Group { clip, mask, .. } = &mut p.art_mut(g).unwrap().kind {
        *clip = None;
        *mask = Some(GroupMask::new(ids[2], kind, invert));
    }
    (p, g, ids)
}

#[test]
fn a_masked_group_draws_its_mask_child_only_in_the_mask() {
    let (p, g, [_, _, e]) = masked(MaskKind::Alpha, true);
    crate::art::validate_pages(&p.pages).unwrap();
    assert_eq!(p.masked_group(e).map(|n| n.id), Some(g));
    assert_eq!(p.masked_group(g), None);
    assert_eq!(p.clipping_group(e), None);
    let node = p.art(g).unwrap();
    let items = node.kind.to_items(&node.appearance);
    let [Item::Group(wrapper)] = items.as_slice() else {
        panic!("{items:?}");
    };
    assert!(wrapper.clip.is_none());
    // The two rectangles draw; the ellipse is the mask, under its own
    // transform, with its stroke.
    assert_eq!(wrapper.items.len(), 2);
    let mask = wrapper.mask.as_ref().unwrap();
    assert_eq!((mask.kind, mask.invert), (MaskKind::Alpha, true));
    let [Item::Group(by)] = mask.items.as_slice() else {
        panic!("{:?}", mask.items);
    };
    assert_eq!(by.name.as_deref(), Some("Ellipse"));
    assert_eq!(by.transform, [1.0, 0.0, 0.0, 1.0, 50.0, 20.0]);
    // The bounds are the children's, the mask's included.
    let b = node.page_bounds();
    assert_eq!(b, [100.0, 200.0, 300.0, 300.0]);
    // A hit on the ellipse's outline finds the rectangle under it, never
    // the ellipse, which draws nothing while it masks.
    assert_eq!(hit_page(&p.pages[0], [150.0, 250.0], 1.0)[0].art_id, g);
    let world = node.transform;
    let hits = hit_group(node, &world, [150.0, 250.0], 1.0, false, |_| None);
    // In isolation the ellipse is picked to edit it.
    assert_eq!(hits[0].art_id, e);
}

#[test]
fn a_mask_must_be_directly_in_the_group_and_not_a_frame_or_the_clip() {
    let (mut p, g, [a, _, e]) = masked(MaskKind::Luminance, false);
    let set = |p: &mut Project, by: ArtId, clip: Option<ArtId>| {
        if let ArtKind::Group {
            clip: c, mask: m, ..
        } = &mut p.art_mut(g).unwrap().kind
        {
            *c = clip;
            m.as_mut().unwrap().by = by;
        }
        p.pages[0].validate()
    };
    // Dangling, and the group itself (a cycle).
    for by in [ArtId::new(), g] {
        let error = set(&mut p, by, None).unwrap_err();
        assert_eq!(error.field, ArtField::Items);
        assert!(error.message.contains("not directly in it"), "{error}");
    }
    // The clip child.
    let error = set(&mut p, a, Some(a)).unwrap_err();
    assert!(
        error.message.contains("cannot both clip and mask"),
        "{error}"
    );
    // Clipped by one rectangle, masked by the ellipse: fine.
    set(&mut p, e, Some(a)).unwrap();
    // A map frame cannot mask.
    let frame = ArtNode::new(
        "Map",
        ArtKind::Frame {
            w: 10.0,
            h: 10.0,
            view: crate::art::FrameView::fixed([0.0, 0.0], 25_000.0),
            clip: true,
        },
    );
    let frame_id = frame.id;
    if let ArtKind::Group { children, .. } = &mut p.art_mut(g).unwrap().kind {
        children.push(frame);
    }
    let error = set(&mut p, frame_id, None).unwrap_err();
    assert!(error.message.contains("a map frame cannot mask"), "{error}");
    // Nor a scale bar (#853), which draws from its frame's scale, nor a
    // group holding one.
    let bar = ArtNode::new(
        "Scale",
        ArtKind::ScaleBar {
            frame: frame_id,
            units: Default::default(),
            segments: 4,
            length_hint_pt: 100.0,
            style: Default::default(),
            label_format: crate::art::ScaleLabelFormat {
                font: crate::art::FontSpec::new("Helvetica", 8.0),
                show_note: true,
            },
        },
    );
    assert!(!can_mask(&bar));
    let holder = ArtNode::new(
        "Holder",
        ArtKind::Group {
            children: vec![bar],
            clip: None,
            mask: None,
        },
    );
    assert!(!can_mask(&holder));
    assert!(can_mask(p.art(e).unwrap()));
}
