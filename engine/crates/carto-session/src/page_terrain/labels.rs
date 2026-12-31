//! Work in page points. The translation to and from the frame is the
//! only place where rotation or scaling enters the lettering layout.
use super::*;
use crate::{scene_compare::Visibility, scene_labels::TerrainLabelReview};
use carto_core::{
    Project,
    art::{
        apply_transform,
        terrain_frame::{LABEL_HALO, LABEL_HALO_PT, LABEL_INK, LABEL_SIZE_PT, LABEL_WEIGHT},
        transform::{Affine, compose, invert},
        transformed_box,
    },
    display_list::{Group, Halo, Item, LineCap, LineJoin, Path, PathItem, Stroke, TextItem},
};
use std::cmp::Reverse;

type Point = [f64; 2];
type Rect = [f64; 4];
type Line = [Point; 2];
const PADDING: f64 = 1.5;
const MAX_OBSTACLES: usize = 8192;

#[derive(Clone)]
pub(crate) struct LabelObstacles {
    world: Affine,
    local: Affine,
    size: Point,
    boxes: Vec<Rect>,
}

pub(crate) fn obstacles(project: &Project, id: ArtId) -> Result<LabelObstacles, SessionError> {
    let location = project.art_location(id).ok_or_else(stale)?;
    let page = project.page(location.page).ok_or_else(stale)?;
    let world = project.world_transform(id).ok_or_else(stale)?;
    let local = invert(&world).ok_or_else(stale)?;
    let ArtKind::TerrainFrame { w, h, .. } = &page.art(id).ok_or_else(stale)?.kind else {
        return Err(stale());
    };
    let extent = transformed_box(&world, [0., 0., *w, *h]);
    // Visit leaves in their actual ancestor transform. A clipping path
    // is never printed independently, so it does not displace a label.
    let mut boxes = Vec::new();
    let mut stack = page
        .items
        .iter()
        .map(|n| (n, carto_core::art::IDENTITY))
        .collect::<Vec<_>>();
    while let Some((node, parent)) = stack.pop() {
        if node.id == id || !node.visible {
            continue;
        }
        if let ArtKind::Group {
            children,
            clip,
            mask,
        } = &node.kind
        {
            let placement = compose(&parent, &node.transform);
            stack.extend(
                children
                    .iter()
                    .filter(|n| carto_core::art::mask::draws_in_group(n, *clip, mask.as_ref()))
                    .map(|n| (n, placement)),
            );
            continue;
        }
        let bounds = crate::art::shaped_bounds_in(project, node, &parent, &page.items);
        if overlap(extent, bounds) {
            if boxes.len() == MAX_OBSTACLES {
                return Err(SessionError::Other(
                    "Too many overlapping objects. Hide unused artwork before reviewing labels."
                        .into(),
                ));
            }
            boxes.push(grow(bounds, PADDING));
        }
    }
    Ok(LabelObstacles {
        world,
        local,
        size: [*w, *h],
        boxes,
    })
}

fn text(wording: &str) -> TextItem {
    let mut t = TextItem::new(wording, [0.; 2], LABEL_SIZE_PT as f32, LABEL_INK);
    t.font.family = Some("Helvetica".into());
    t.font.weight = LABEL_WEIGHT;
    t.halo = Some(Halo {
        color: LABEL_HALO,
        width: LABEL_HALO_PT as f32,
    });
    t
}

fn glyph_box(wording: &str) -> Option<Rect> {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for [x, y] in carto_render::text_quads(&text(wording))
        .into_iter()
        .flatten()
    {
        b[0] = b[0].min(f64::from(x));
        b[1] = b[1].min(f64::from(y));
        b[2] = b[2].max(f64::from(x));
        b[3] = b[3].max(f64::from(y));
    }
    (b[2] > b[0] && b[3] > b[1]).then(|| grow(b, LABEL_HALO_PT))
}

fn overlap(a: Rect, b: Rect) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}
fn grow([l, t, r, b]: Rect, d: f64) -> Rect {
    [l - d, t - d, r + d, b + d]
}
fn shifted([l, t, r, b]: Rect, [x, y]: Point) -> Rect {
    [l + x, t + y, r + x, b + y]
}

fn intersects([p, q]: Line, b: Rect) -> bool {
    let (mut a, mut z) = (0_f64, 1_f64);
    for i in 0..2 {
        let d = q[i] - p[i];
        if d.abs() < 1e-10 {
            if p[i] < b[i] || p[i] > b[i + 2] {
                return false;
            }
        } else {
            let lo = (b[i] - p[i]) / d;
            let hi = (b[i + 2] - p[i]) / d;
            a = a.max(lo.min(hi));
            z = z.min(lo.max(hi));
            if a > z {
                return false;
            }
        }
    }
    true
}

fn crossing([a, b]: Line, [c, d]: Line) -> bool {
    let sign = |a: Point, b: Point, c: Point| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    sign(a, b, c) * sign(a, b, d) <= 0.
        && sign(c, d, a) * sign(c, d, b) <= 0.
        && (0..2).all(|i| a[i].min(b[i]) <= c[i].max(d[i]) && a[i].max(b[i]) >= c[i].min(d[i]))
}

struct Occupied<'a> {
    frame: &'a LabelObstacles,
    boxes: Vec<(Option<usize>, Rect)>,
    lines: Vec<Line>,
}

impl Occupied<'_> {
    fn inside(&self, p: Point) -> bool {
        let local = apply_transform(&self.frame.local, p);
        (0..2).all(|i| (0.0..=self.frame.size[i]).contains(&local[i]))
    }
    fn fits(&self, id: usize, b: Rect) -> bool {
        let [l, t, r, h] = b;
        [[l, t], [r, t], [r, h], [l, h]]
            .into_iter()
            .all(|p| self.inside(p))
            && !self
                .boxes
                .iter()
                .any(|(other, ob)| *other != Some(id) && overlap(*ob, b))
            && !self
                .lines
                .iter()
                .any(|&line| intersects(line, grow(b, PADDING)))
    }
    fn leader(&self, id: usize, b: Rect, anchor: Point, bend: Option<Point>) -> Option<Vec<Line>> {
        let q = bend.unwrap_or(anchor);
        let start = [q[0].clamp(b[0], b[2]), q[1].clamp(b[1], b[3])];
        if q == start || !self.inside(q) || !self.inside(anchor) {
            return None;
        }
        let mut segments = vec![[start, q]];
        if let Some(bend) = bend {
            if intersects([bend, anchor], b) {
                return None;
            }
            segments.push([bend, anchor]);
        }
        if segments.iter().any(|&s| {
            self.boxes
                .iter()
                .any(|(other, ob)| *other != Some(id) && intersects(s, *ob))
                || self.lines.iter().any(|&line| crossing(s, line))
        }) {
            return None;
        }
        Some(segments)
    }
}

fn candidates(anchor: Point, bounds: Rect) -> [Point; 8] {
    let [l, t, r, b] = bounds;
    let half = [(l + r) * 0.5, (t + b) * 0.5];
    let gap = 10.;
    let [x, y] = anchor;
    [
        [x + gap - l, y - gap - b],
        [x - gap - r, y - gap - b],
        [x + gap - l, y + gap - t],
        [x - gap - r, y + gap - t],
        [x + gap - l, y - half[1]],
        [x - gap - r, y - half[1]],
        [x - half[0], y - gap - b],
        [x - half[0], y + gap - t],
    ]
}

pub(crate) fn solve_labels(
    rows: &mut [TerrainLabelReview],
    frame: &LabelObstacles,
    control: &TerrainReadControl,
) -> Result<(), SessionError> {
    let mut occupied = Occupied {
        frame,
        boxes: frame.boxes.iter().map(|b| (None, *b)).collect(),
        lines: Vec::new(),
    };
    let mut order = Vec::new();
    for (i, row) in rows.iter_mut().enumerate() {
        control.check_cancelled()?;
        row.leader_start_pt = None;
        row.bounds_pt = None;
        if row.suppressed {
            continue;
        }
        let Some(ink) = glyph_box(&row.text) else {
            row.problem = Some("Choose lettering with visible glyphs.".into());
            continue;
        };
        // All manual words reserve their original footprint before *any*
        // leader or auto candidate. A broken source cannot move a pin.
        if let Some(point) = row.baseline_pt {
            let b = shifted(ink, apply_transform(&frame.world, point));
            row.bounds_pt = Some(transformed_box(&frame.local, b));
            occupied.boxes.push((Some(i), grow(b, PADDING)));
        }
        order.push((i, ink));
    }
    order.sort_by_key(|&(i, _)| {
        let row = &rows[i];
        (
            row.baseline_pt.is_none(),
            row.id.is_none(),
            Reverse(row.priority),
            row.id.as_deref(),
            row.feature_id.as_str(),
        )
    });
    for (i, ink) in order {
        control.check_cancelled()?;
        let row = &mut rows[i];
        let Some(anchor) = row
            .anchor_pt
            .filter(|_| row.visibility == Visibility::Clear && row.problem.is_none())
        else {
            continue;
        };
        let anchor = apply_transform(&frame.world, anchor);
        let bend = row.bend_pt.map(|p| apply_transform(&frame.world, p));
        let fixed = row.baseline_pt.map(|p| apply_transform(&frame.world, p));
        let options = candidates(anchor, ink);
        let origins = if let Some(p) = fixed.as_ref() {
            std::slice::from_ref(p)
        } else {
            &options[..]
        };
        let mut placed = false;
        for &origin in origins {
            let bounds = shifted(ink, origin);
            if !occupied.fits(i, bounds) {
                continue;
            }
            if row.leader {
                let Some(edges) = occupied.leader(i, bounds, anchor, bend) else {
                    continue;
                };
                row.leader_start_pt = Some(apply_transform(&frame.local, edges[0][0]));
                occupied.lines.extend(edges);
            }
            if fixed.is_none() {
                row.baseline_pt = Some(apply_transform(&frame.local, origin));
                row.bounds_pt = Some(transformed_box(&frame.local, bounds));
                occupied.boxes.push((Some(i), grow(bounds, PADDING)));
            }
            placed = true;
            break;
        }
        if !placed {
            row.problem=Some(if fixed.is_some(){
                "The pinned text or leader crosses artwork or the frame edge. Move the text or adjust the bend."
            }else{
                "No clear position for this label. Place it manually or suppress it."
            }.into());
        }
    }
    Ok(())
}

fn path_item(path: Path, color: carto_core::Color, width: f32) -> Item {
    let mut stroke = Stroke::new(color, width);
    stroke.cap = LineCap::Butt;
    stroke.join = LineJoin::Round;
    Item::Path(PathItem {
        path,
        stroke: Some(stroke),
        fill: None,
        feature: None,
    })
}

pub(super) fn draw(
    rows: &[TerrainLabelReview],
    geometry: &LabelObstacles,
    items: &mut Vec<Item>,
) -> Vec<String> {
    let mut issues = Vec::new();
    let mut words = Vec::new();
    for row in rows.iter().filter(|r| r.id.is_some() && !r.suppressed) {
        if let Some(reason) = &row.problem {
            issues.push(format!("{} — {reason}", row.text));
        } else if row.leader && !row.approved {
            issues.push(format!("Review the proposed leader for “{}”.", row.text));
        }
        // Keep the original text and baseline in review. Printing the words
        // alone could misidentify the foreground when the target disappears.
        if row.visibility != Visibility::Clear {
            continue;
        }
        let Some(baseline) = row.baseline_pt else {
            continue;
        };
        if row.leader
            && row.approved
            && row.problem.is_none()
            && let (Some(start), Some(end)) = (row.leader_start_pt, row.approved_anchor_pt)
        {
            let mut line = Path::new();
            line.move_to(start.map(|v| v as f32));
            if let Some(bend) = row.bend_pt {
                line.line_to(bend.map(|v| v as f32));
            }
            line.line_to(end.map(|v| v as f32));
            items.push(path_item(line.clone(), LABEL_HALO, 1.8));
            items.push(path_item(line, LABEL_INK, 0.65));
        }
        // Undo the entire linear part so glyphs keep their point size and
        // stay upright even inside a rotated or scaled ancestor.
        let [a, b, c, d, _, _] = geometry.local;
        let transform = [a, b, c, d, baseline[0], baseline[1]].map(|v| v as f32);
        words.push(Item::Group(Group {
            transform,
            items: vec![Item::Text(text(&row.text))],
            ..Group::default()
        }));
    }
    items.extend(words);
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::PathCmd;

    fn frame(world: Affine) -> LabelObstacles {
        LabelObstacles {
            local: invert(&world).unwrap(),
            world,
            size: [400., 300.],
            boxes: Vec::new(),
        }
    }

    fn row(name: &str) -> TerrainLabelReview {
        TerrainLabelReview {
            id: Some(name.into()),
            feature_id: name.into(),
            key: name.into(),
            text: "Jenny Lake".into(),
            priority: 2,
            pinned: true,
            suppressed: false,
            leader: true,
            approved: false,
            visibility: Visibility::Clear,
            anchor_m: [0., 0.],
            anchor_pt: Some([200., 175.]),
            approved_anchor_pt: None,
            baseline_pt: Some([125., 125.]),
            bounds_pt: None,
            bend_pt: None,
            leader_start_pt: None,
            problem: None,
        }
    }

    #[test]
    fn terrain_label_solver_keeps_pins_upright_and_holds_unapproved_leaders() {
        let control = TerrainReadControl::new(16 << 20).unwrap();
        for scale in [1., 2.] {
            let geom = frame([0., scale, -scale, 0., 540., 18.]);
            let mut rows = [row("lake")];
            solve_labels(&mut rows, &geom, &control).unwrap();
            assert_eq!(rows[0].baseline_pt, Some([125., 125.]));
            assert_eq!(rows[0].problem, None);
            assert!(rows[0].leader_start_pt.is_some());
            let mut items = Vec::new();
            assert_eq!(draw(&rows, &geom, &mut items).len(), 1);
            let [Item::Group(group)] = items.as_slice() else {
                panic!("a proposed endpoint must not draw")
            };
            let final_transform = compose(&geom.world, &group.transform.map(f64::from));
            assert_eq!(final_transform[..4], [1., 0., 0., 1.]);
            assert_eq!(
                final_transform[4..],
                apply_transform(&geom.world, [125., 125.])
            );
            let [Item::Text(t)] = group.items.as_slice() else {
                panic!("expected shaped type")
            };
            assert_eq!(t.size, 11.);
            assert_eq!(t.font.family.as_deref(), Some("Helvetica"));
            assert_eq!(t.font.weight, 500);
            assert_eq!(t.halo.as_ref().unwrap().width, 1.3);
            rows[0].approved = true;
            rows[0].approved_anchor_pt = rows[0].anchor_pt;
            items.clear();
            assert!(draw(&rows, &geom, &mut items).is_empty());
            let [Item::Path(halo), Item::Path(ink), Item::Group(_)] = items.as_slice() else {
                panic!("expected a cased leader")
            };
            assert_eq!(halo.path, ink.path);
            assert_eq!(
                ink.path.commands.last(),
                Some(&PathCmd::LineTo([200., 175.]))
            );
            for visibility in [
                Visibility::Occluded,
                Visibility::Outside,
                Visibility::Unknown,
                Visibility::Borderline,
            ] {
                rows[0].visibility = visibility;
                rows[0].problem = Some("Review the hidden anchor.".into());
                solve_labels(&mut rows, &geom, &control).unwrap();
                items.clear();
                assert_eq!(draw(&rows, &geom, &mut items).len(), 1);
                assert!(items.is_empty(), "{visibility:?} must stay in review");
                assert_eq!(rows[0].text, "Jenny Lake");
                assert_eq!(rows[0].baseline_pt, Some([125., 125.]));
            }
        }
    }

    #[test]
    fn manual_artwork_and_pins_take_precedence_in_stable_order() {
        let control = TerrainReadControl::new(16 << 20).unwrap();
        let mut geom = frame(carto_core::art::IDENTITY);
        let mut a = row("a");
        a.pinned = false;
        a.leader = false;
        a.baseline_pt = None;
        let mut b = a.clone();
        b.id = Some("b".into());
        let mut first = [a.clone(), b.clone()];
        solve_labels(&mut first, &geom, &control).unwrap();
        assert!(
            first
                .iter()
                .all(|r| r.problem.is_none() && r.bounds_pt.is_some())
        );
        let mut reordered = [b.clone(), a.clone()];
        solve_labels(&mut reordered, &geom, &control).unwrap();
        assert_eq!(first[0], reordered[1]);
        assert_eq!(first[1], reordered[0]);
        let rect = first[0].bounds_pt.unwrap();
        geom.boxes.push(rect);
        let mut pinned = row("protected");
        pinned.baseline_pt = first[1].baseline_pt;
        pinned.leader = false;
        pinned.priority = -1;
        let mut blocked = [a, pinned];
        solve_labels(&mut blocked, &geom, &control).unwrap();
        assert_eq!(blocked[1].baseline_pt, first[1].baseline_pt);
        let moved = blocked[0].bounds_pt.unwrap();
        assert!(!overlap(moved, rect));
        assert!(!overlap(moved, blocked[1].bounds_pt.unwrap()));
        geom.boxes.push([0., 0., 400., 300.]);
        blocked[0].baseline_pt = None;
        solve_labels(&mut blocked, &geom, &control).unwrap();
        assert!(blocked.iter().all(|r| r.problem.is_some()));
        assert_eq!(blocked[0].baseline_pt, None);
        assert_eq!(blocked[1].baseline_pt, first[1].baseline_pt);
    }
}
