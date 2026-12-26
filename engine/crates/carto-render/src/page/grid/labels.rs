//! Labels for actual intersections of densified grid curves with frame edges.
//! Placement runs in page points. Text remains upright, ticks are perpendicular
//! to their transformed edge, and offsets keep their physical size.
use std::collections::{BTreeMap, BTreeSet};

use carto_core::art::frame_grid::{GridLabelFormat, GridLabels, GridSide};
use carto_core::{
    Assets, Project,
    art::{
        self, ArtId, ArtKind, ArtNode, GridKind, IDENTITY, Page, SlotKind, TextAlign,
        transform::{compose, invert},
    },
    display_list::{Group, Item, Path, PathItem, Stroke, TextItem},
};
use carto_labels::{Budget, Candidate, Obstacle, place_with};

use super::{GridAxis, GridLines};
use crate::page::{legend, north_arrow, scale_bar};

type Point = [f64; 2];
type Affine = [f64; 6];
type Bounds = [f64; 4];

pub(super) struct Placement {
    pub(super) counts: Vec<(usize, usize)>,
    pub(super) group: Option<Group>,
}

/// Rows in grid order, (placed labels, suppressed labels), computed by the
/// same placement pass as page compilation. Grids without labels count zero.
pub fn frame_grid_label_counts(
    project: &Project,
    frame_id: ArtId,
    lines: &GridLines,
) -> Vec<(usize, usize)> {
    frame_grid_label_counts_with_assets(project, frame_id, lines, &Assets::new())
}

pub fn frame_grid_label_counts_with_assets(
    project: &Project,
    frame_id: ArtId,
    lines: &GridLines,
    assets: &Assets,
) -> Vec<(usize, usize)> {
    let mut occupied = vec![];
    // Reproduce compilation order up to the inspected frame: edge labels
    // already placed for another frame participate in the same page collision pass.
    if let Some(location) = project.art_location(frame_id)
        && let Some(page) = project.page(location.page)
    {
        for node in carto_core::art::group::visible_nodes(&page.items) {
            if node.id == frame_id {
                break;
            }
            let ArtKind::Frame { w, h, view, .. } = &node.kind else {
                continue;
            };
            if view.grids.iter().all(|g| g.labels.is_none()) {
                continue;
            }
            let earlier = super::frame_grid_lines(view, *w, *h, &project.crs);
            layout(project, node.id, &earlier, &mut occupied, assets);
        }
    }
    layout(project, frame_id, lines, &mut occupied, assets).counts
}

fn label_text(axis: GridAxis, value: f64, setting: &GridLabels, metres: f64) -> String {
    let p = usize::from(setting.precision);
    if setting.format == GridLabelFormat::Metres {
        return format!("{:.*} m", p, value * metres);
    }
    let lon = axis == GridAxis::Meridian;
    let suffix = match (lon, value.is_sign_negative() && value != 0.0) {
        (true, true) => "W",
        (true, false) => "E",
        (false, true) => "S",
        (false, false) => "N",
    };
    if setting.format == GridLabelFormat::DecimalDegrees {
        return format!("{:.*}°{suffix}", p, value.abs());
    }
    // Round before splitting so that a rounded 60 seconds carries into
    // minutes/degrees, even for negative longitudes.
    let units = 10_u64.pow(u32::from(setting.precision));
    let total = (value.abs() * 3600.0 * units as f64).round() as u64;
    let degrees = total / (3600 * units);
    let minutes = total / (60 * units) % 60;
    let seconds = (total % (60 * units)) as f64 / units as f64;
    format!(
        "{degrees}°{minutes:02}′{seconds:0width$.p$}″{suffix}",
        width = if p == 0 { 2 } else { 3 + p }
    )
}

fn sides_crossed(
    a: Point,
    b: Point,
    size: Point,
    sides: &BTreeSet<GridSide>,
    mut hit: impl FnMut(GridSide, Point),
) {
    for &side in sides {
        let (k, v) = match side {
            GridSide::Top => (1, 0.0),
            GridSide::Right => (0, size[0]),
            GridSide::Bottom => (1, size[1]),
            GridSide::Left => (0, 0.0),
        };
        // A large projected origin subtracted from its extent can leave
        // either endpoint a few ulps inside the edge in local points.
        let snap = |x: f64| if (x - v).abs() <= 1e-8 { v } else { x };
        let (start, end) = (snap(a[k]), snap(b[k]));
        if start == end {
            continue; // A line coincident with an edge has no distinct crossing.
        }
        let u = (v - start) / (end - start);
        if !(0.0..=1.0).contains(&u) {
            continue;
        }
        let j = 1 - k;
        let along = a[j] + u * (b[j] - a[j]);
        if along >= -1e-8 && along <= size[j] + 1e-8 {
            let mut pt = [0.0; 2];
            pt[k] = v;
            pt[j] = along.clamp(0.0, size[j]);
            hit(side, pt);
        }
    }
}

fn obst_bounds(
    project: &Project,
    page: &Page,
    node: &ArtNode,
    parent: &Affine,
    world: &Affine,
    assets: &Assets,
) -> Option<Bounds> {
    let items = &page.items;
    match &node.kind {
        ArtKind::Text { .. } | ArtKind::Attribution { .. } => {
            node.appearance.fill_paint()?;
            let mut placed = node.clone();
            placed.transform = *world;
            crate::art_text::layout(&placed, items)?.ink_bounds_pt
        }
        ArtKind::Legend { .. } => {
            node.appearance.fill_paint()?;
            let local = legend::layout(project, node, items)?.ok()?.local_bounds_pt;
            Some(art::transformed_box(world, local))
        }
        ArtKind::ScaleBar { .. } | ArtKind::NorthArrow { .. } => {
            let g = match &node.kind {
                ArtKind::ScaleBar { .. } => {
                    scale_bar::scale_bar_group(project, node, items, &mut vec![])?
                }
                _ => north_arrow::north_arrow_group(project, node, parent, items, &mut vec![])?,
            };
            let local = crate::effects::content_bounds(&g.items)?.map(f64::from);
            let t = compose(parent, &g.transform.map(f64::from));
            Some(art::transformed_box(&t, local))
        }
        ArtKind::SymbolInstance { .. } | ArtKind::Frame { .. } | ArtKind::Image { .. } => {
            Some(node.bounds_through(world))
        }
        _ if node
            .appearance
            .slots()
            .iter()
            .any(|s| crate::artwork_slot_has_ink(s, assets)) =>
        {
            Some(node.bounds_through(world))
        }
        _ => None,
    }
}

/// A rectangular neatline can enclose an entire map. Only its painted
/// outline reserves space. Use the same rounded, transformed outline as
/// rendering, in bounded sections so a diagonal edge leaves its interior free.
fn rectangle_obstacles(
    node: &ArtNode,
    parent: &Affine,
    world: &Affine,
    out: &mut Vec<Obstacle>,
    assets: &Assets,
) {
    let mut width = 0.0_f64;
    for slot in node
        .appearance
        .slots()
        .iter()
        .filter(|s| crate::artwork_slot_has_ink(s, assets))
    {
        match slot.kind {
            SlotKind::Fill => {
                out.push(Obstacle::new(node.bounds_through(world).map(|x| x as f32)));
                return;
            }
            SlotKind::Stroke { width_pt, .. } => width = width.max(width_pt),
        }
    }
    if width == 0.0 {
        return;
    }
    let Some(outline) = art::mask::clip_outline(node) else {
        return;
    };
    let path = crate::raster::sk_path(&outline)
        .with_transform(&crate::raster::sk_matrix(&parent.map(|n| n as f32)));
    // A centred stroke expands the transformed edge in both page axes.
    let dx = (0.5 * width * world[0].hypot(world[2])) as f32;
    let dy = (0.5 * width * world[1].hypot(world[3])) as f32;
    let mut measure = skia_safe::PathMeasure::new(&path, true, 1.0);
    let length = measure.length();
    let count = (length / 8.0).ceil().clamp(1.0, 512.0) as usize;
    for i in 0..count {
        let mut piece = skia_safe::PathBuilder::new();
        if measure.get_segment(
            length * i as f32 / count as f32,
            length * (i + 1) as f32 / count as f32,
            &mut piece,
            true,
        ) {
            let b = piece.detach().compute_tight_bounds();
            out.push(Obstacle::new([
                b.left() - dx,
                b.top() - dy,
                b.right() + dx,
                b.bottom() + dy,
            ]));
        }
    }
}

fn obstacles(project: &Project, page: &Page, frame: ArtId, assets: &Assets) -> Vec<Obstacle> {
    fn visit(
        project: &Project,
        page: &Page,
        frame: ArtId,
        nodes: &[ArtNode],
        parent: &Affine,
        out: &mut Vec<Obstacle>,
        assets: &Assets,
    ) {
        for node in nodes.iter().filter(|n| n.visible && n.id != frame) {
            let world = compose(parent, &node.transform);
            if let ArtKind::Group {
                children,
                clip,
                mask,
            } = &node.kind
            {
                for child in children {
                    if art::mask::draws_in_group(child, *clip, mask.as_ref()) {
                        visit(
                            project,
                            page,
                            frame,
                            std::slice::from_ref(child),
                            &world,
                            out,
                            assets,
                        );
                    }
                }
            } else if matches!(node.kind, ArtKind::Rect { .. }) {
                rectangle_obstacles(node, parent, &world, out, assets);
            } else if let Some(b) = obst_bounds(project, page, node, parent, &world, assets) {
                out.push(Obstacle::new(b.map(|x| x as f32)));
            }
        }
    }
    let mut out = vec![];
    visit(
        project,
        page,
        frame,
        &page.items,
        &IDENTITY,
        &mut out,
        assets,
    );
    out
}

struct EdgeLabel {
    grid: usize,
    text: TextItem,
    from: Point,
    to: Point,
}

struct FrameEdges {
    w: f64,
    h: f64,
    world: Affine,
    inverse: Affine,
}

impl FrameEdges {
    fn label(
        &self,
        side: GridSide,
        from: Point,
        caption: &str,
        settings: &GridLabels,
    ) -> Option<(TextItem, Point, Bounds)> {
        // Leave a physical gap at either corner where adjacent edges compete.
        let corners = match side {
            GridSide::Top => [[0.0, 0.0], [self.w, 0.0]],
            GridSide::Bottom => [[0.0, self.h], [self.w, self.h]],
            GridSide::Left => [[0.0, 0.0], [0.0, self.h]],
            GridSide::Right => [[self.w, 0.0], [self.w, self.h]],
        };
        if corners
            .map(|q| art::apply_transform(&self.world, q))
            .iter()
            .any(|q| (q[0] - from[0]).hypot(q[1] - from[1]) < settings.font.size_pt * 0.5)
        {
            return None;
        }
        let (axis, sign) = match side {
            GridSide::Top => (1, -1.0),
            GridSide::Right => (0, 1.0),
            GridSide::Bottom => (1, 1.0),
            GridSide::Left => (0, -1.0),
        };
        // Normal of the transformed edge is the inverse transpose
        // applied to its local normal, including reflected frames.
        let direction = if settings.inside { -sign } else { sign };
        let len = self.inverse[axis].hypot(self.inverse[axis + 2]);
        let n = [
            direction * self.inverse[axis] / len,
            direction * self.inverse[axis + 2] / len,
        ];
        let to = [from[0] + 3.0 * n[0], from[1] + 3.0 * n[1]];
        let mut text = art::text::text_item(
            caption,
            &settings.font,
            TextAlign::Left,
            0.0,
            [0.0, 0.0],
            settings.color,
        );
        let b = crate::text::ink_bounds(&text)?;
        let b = b.map(f64::from);
        let half = [(b[2] - b[0]) / 2.0, (b[3] - b[1]) / 2.0];
        let distance = settings.offset_pt + n[0].abs() * half[0] + n[1].abs() * half[1];
        let center = [to[0] + distance * n[0], to[1] + distance * n[1]];
        text.origin = [
            (center[0] - half[0] - b[0]) as f32,
            (center[1] - half[1] - b[1]) as f32,
        ];
        let bbox = [
            center[0] - half[0],
            center[1] - half[1],
            center[0] + half[0],
            center[1] + half[1],
        ];
        if settings.inside
            && [
                [bbox[0], bbox[1]],
                [bbox[2], bbox[1]],
                [bbox[2], bbox[3]],
                [bbox[0], bbox[3]],
            ]
            .into_iter()
            .map(|q| art::apply_transform(&self.inverse, q))
            .any(|[x, y]| x < 0.0 || y < 0.0 || x > self.w || y > self.h)
        {
            return None;
        }
        Some((text, to, bbox))
    }
}

pub(super) fn layout(
    project: &Project,
    frame: ArtId,
    lines: &GridLines,
    occupied: &mut Vec<Obstacle>,
    assets: &Assets,
) -> Placement {
    let mut placed = Placement {
        counts: vec![(0, 0); lines.grids.len()],
        group: None,
    };
    let Some(node) = project.art(frame) else {
        return placed;
    };
    let ArtKind::Frame { w, h, view, .. } = &node.kind else {
        return placed;
    };
    if !view.grids.iter().any(|g| g.labels.is_some()) {
        return placed;
    }
    let Some(location) = project.art_location(frame) else {
        return placed;
    };
    let Some(page) = project.page(location.page) else {
        return placed;
    };
    if !node.visible
        || location
            .parents
            .iter()
            .any(|id| project.art(*id).is_some_and(|n| !n.visible))
    {
        return placed;
    }
    let Some(world) = project.world_transform(frame) else {
        return placed;
    };
    let Some(inverse) = invert(&world) else {
        return placed;
    };
    let geometry = FrameEdges {
        w: *w,
        h: *h,
        world,
        inverse,
    };
    let mut candidates = vec![];
    let mut labels = vec![];
    for drawn in &lines.grids {
        let grid = &view.grids[drawn.index];
        let Some(settings) = &grid.labels else {
            continue;
        };
        let metres = match &grid.kind {
            GridKind::Graticule {} => 1.0,
            GridKind::Projected { crs } => {
                let crs = crs.as_ref().or(view.crs.as_ref()).unwrap_or(&project.crs);
                let Some(factor) =
                    carto_data::generalization::linear_metres_per_unit(&crs.to_auth_string())
                else {
                    continue;
                };
                factor
            }
        };
        let mut seen = BTreeMap::<(GridSide, String), Vec<Point>>::new();
        for line in &drawn.lines {
            let caption = label_text(line.axis, line.value, settings, metres);
            for part in &line.parts {
                for pair in part.windows(2) {
                    sides_crossed(pair[0], pair[1], [*w, *h], &settings.sides, |side, p| {
                        let from = art::apply_transform(&world, p);
                        let near = seen.entry((side, caption.clone())).or_default();
                        // Adjacent chords can share one intersection vertex.
                        if near
                            .iter()
                            .any(|q| (q[0] - from[0]).hypot(q[1] - from[1]) < 1e-6)
                        {
                            return;
                        }
                        placed.counts[drawn.index].1 += 1;
                        let duplicate = near.iter().any(|q| {
                            (q[0] - from[0]).hypot(q[1] - from[1]) < settings.font.size_pt
                        });
                        near.push(from);
                        if duplicate {
                            return;
                        }
                        let Some((text, to, bbox)) = geometry.label(side, from, &caption, settings)
                        else {
                            return;
                        };
                        candidates.push(Candidate::boxed(
                            labels.len() as u64,
                            bbox.map(|x| x as f32),
                            1.0,
                            0.0,
                        ));
                        labels.push(EdgeLabel {
                            grid: drawn.index,
                            text,
                            from,
                            to,
                        });
                    });
                }
            }
        }
    }
    let mut items = vec![];
    let mut avoid = obstacles(project, page, frame, assets);
    avoid.extend(occupied.iter().cloned());
    for winner in place_with(&candidates, &avoid, Budget::GREEDY) {
        occupied.extend(
            candidates[winner.candidate_index]
                .position
                .boxes
                .iter()
                .copied()
                .map(Obstacle::new),
        );
        let l = &labels[winner.candidate_index];
        let mut path = Path::new();
        path.move_to(l.from.map(|v| v as f32))
            .line_to(l.to.map(|v| v as f32));
        let color = view.grids[l.grid]
            .labels
            .as_ref()
            .expect("labelled grid")
            .color;
        items.push(Item::Path(PathItem {
            path,
            fill: None,
            stroke: Some(Stroke::new(color, 0.5)),
            feature: None,
        }));
        items.push(Item::Text(l.text.clone()));
        placed.counts[l.grid].0 += 1;
        placed.counts[l.grid].1 -= 1;
    }
    if !items.is_empty() {
        placed.group = Some(Group {
            name: Some("grid-labels".into()),
            transform: inverse.map(|x| x as f32),
            items,
            ..Group::default()
        });
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{Color, art::FontSpec};
    #[test]
    fn angular_labels_carry_rounded_seconds_and_projected_labels_use_exact_crs_units() {
        let mut s = GridLabels {
            sides: [GridSide::Left].into_iter().collect(),
            format: GridLabelFormat::Dms,
            precision: 1,
            inside: false,
            offset_pt: 1.0,
            font: FontSpec::new("Helvetica", 8.0),
            color: Color::BLACK,
        };
        assert_eq!(
            label_text(
                GridAxis::Meridian,
                -(10.0 + 59.0 / 60.0 + 59.99 / 3600.0),
                &s,
                1.0
            ),
            "11°00′00.0″W"
        );
        s.format = GridLabelFormat::DecimalDegrees;
        assert_eq!(label_text(GridAxis::Parallel, -45.25, &s, 1.0), "45.2°S");
        s.format = GridLabelFormat::Metres;
        s.precision = 4;
        let feet = carto_data::generalization::linear_metres_per_unit("EPSG:2263").unwrap();
        assert_eq!(
            label_text(GridAxis::Easting, 1_000_000.0, &s, feet),
            "304800.6096 m"
        );
    }
}
