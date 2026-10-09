//! The label pass (PLAN §4.7 step 3): the labels of every layer, placed
//! together once the layers are drawn.
//!
//! While a layer's features are converted, [`collect_label`] resolves each
//! feature's label (text, size, colour and priority, constant or from the
//! style query's columns) into a [`LabelRequest`] with its geometry in
//! output pixels. [`LabelPass::finish`] then measures every text, generates
//! candidates in layer order (`carto_labels::candidates`), seeds the placer
//! with obstacles taken from the drawn display list (every marker, and the
//! strokes of layers whose style is an
//! [`obstacle`](carto_core::VectorStyle::obstacle)), places them
//! (`carto_labels::place_with`) and returns the placed labels as one group
//! of [`TextItem`]s, drawn above all layers. Labels whose boxes would leave
//! the viewport are not placed.

use std::collections::{HashMap, HashSet};

use carto_core::display_list::{
    FeatureRef, FontSpec, Group, Halo, Item, Path, PathCmd, PathItem, Stroke, TextAlign, TextItem,
};
use carto_core::{Color, Expr, LabelSymbol, Layer, LayerId, Placement, Symbol, SymbolLayer};
use carto_data::style_query::{Property, Slot, SlotValue};
use carto_labels::{
    Budget, Candidate, LineOptions, Obstacle, PointOptions, PolygonOptions, Position,
    clip_polyline, clip_ring, line_candidates, place_with, point_candidates, polygon_candidates,
    stroke_obstacles,
};
use geo_types::{Coord, Geometry};

use crate::scene::Viewport;
use crate::text;

/// Values for label SQL that gives nothing usable for a feature.
const DEFAULT_LABEL_SIZE: f64 = 10.0;
const DEFAULT_LABEL_COLOR: Color = Color::BLACK;
const DEFAULT_LABEL_PRIORITY: f64 = 0.0;
/// Width of leader lines, in points.
const LEADER_WIDTH: f32 = 0.75;
/// Length of the pieces stroke obstacles are cut into, in points.
const OBSTACLE_STEP: f32 = 8.0;

/// A feature's label, resolved, waiting for the placement pass.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LabelRequest {
    /// Index into [`LabelPass::layers`].
    pub layer: usize,
    pub feature: FeatureRef,
    pub text: String,
    /// Points.
    pub size: f32,
    pub color: Color,
    pub font: FontSpec,
    pub halo: Option<Halo>,
    pub placement: Option<Placement>,
    pub priority: f32,
    pub geometry: LabelGeometry,
}

/// A feature's geometry in output pixels.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct LabelGeometry {
    pub points: Vec<[f32; 2]>,
    pub lines: Vec<Vec<[f32; 2]>>,
    /// Each polygon as its exterior ring, then its holes.
    pub polygons: Vec<Vec<Vec<[f32; 2]>>>,
}

impl LabelGeometry {
    fn new(geom: &Geometry<f64>, vp: &Viewport) -> Self {
        let mut g = LabelGeometry::default();
        g.add(geom, vp);
        g
    }

    fn add(&mut self, geom: &Geometry<f64>, vp: &Viewport) {
        let px = |coords: &[Coord<f64>]| -> Vec<[f32; 2]> {
            coords
                .iter()
                .filter(|c| c.x.is_finite() && c.y.is_finite())
                .map(|c| vp.to_px(c.x, c.y))
                .collect()
        };
        let polygon = |p: &geo_types::Polygon<f64>| -> Vec<Vec<[f32; 2]>> {
            std::iter::once(p.exterior())
                .chain(p.interiors())
                .map(|r| px(&r.0))
                .collect()
        };
        match geom {
            Geometry::Point(p) => self.points.push(vp.to_px(p.x(), p.y())),
            Geometry::MultiPoint(mp) => self
                .points
                .extend(mp.0.iter().map(|p| vp.to_px(p.x(), p.y()))),
            Geometry::LineString(l) => self.lines.push(px(&l.0)),
            Geometry::MultiLineString(ml) => self.lines.extend(ml.0.iter().map(|l| px(&l.0))),
            Geometry::Line(l) => self.lines.push(px(&[l.start, l.end])),
            Geometry::Polygon(p) => self.polygons.push(polygon(p)),
            Geometry::MultiPolygon(mp) => self.polygons.extend(mp.0.iter().map(polygon)),
            Geometry::Rect(r) => self.polygons.push(polygon(&r.to_polygon())),
            Geometry::Triangle(t) => self.polygons.push(polygon(&t.to_polygon())),
            Geometry::GeometryCollection(gc) => gc.0.iter().for_each(|g| self.add(g, vp)),
        }
    }

    /// Whether any of it is within `rect`.
    fn touches(&self, rect: &[f32; 4]) -> bool {
        let inside =
            |p: &[f32; 2]| p[0] >= rect[0] && p[0] <= rect[2] && p[1] >= rect[1] && p[1] <= rect[3];
        let bbox_meets = |pts: &[[f32; 2]]| {
            let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
            for p in pts {
                lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                hi = [hi[0].max(p[0]), hi[1].max(p[1])];
            }
            lo[0] <= rect[2] && hi[0] >= rect[0] && lo[1] <= rect[3] && hi[1] >= rect[1]
        };
        self.points.iter().any(inside)
            || self.lines.iter().any(|l| bbox_meets(l))
            || self
                .polygons
                .iter()
                .any(|p| p.first().is_some_and(|r| bbox_meets(r)))
    }
}

/// A vector layer as the label pass knows it.
#[derive(Debug, Clone)]
struct PassLayer {
    id: LayerId,
    name: String,
    /// Its strokes are obstacles to other layers' labels.
    obstacle: bool,
}

/// Labels collected while the layers are built, placed by [`finish`](Self::finish).
#[derive(Debug, Default)]
pub(crate) struct LabelPass {
    requests: Vec<LabelRequest>,
    layers: Vec<PassLayer>,
    /// Features drawn as points: their paths are markers, obstacles to
    /// every label.
    points: HashSet<FeatureRef>,
}

/// A rule's labels prepared for per-feature resolution: every label layer
/// of its symbol (each gives each feature a label, as every symbol layer
/// draws) with the query columns that belong to it.
pub(crate) struct LabelTemplate<'a> {
    /// Index into [`LabelPass::layers`].
    layer: usize,
    labels: Vec<LabelLayer<'a>>,
    resolved: usize,
}

/// One label symbol layer of a rule.
struct LabelLayer<'a> {
    symbol: &'a LabelSymbol,
    /// (index into a row's values, its slot).
    slots: Vec<(usize, &'a Slot)>,
    /// Per slot: features with an unusable value, and the first such value.
    invalid: Vec<(usize, String)>,
}

impl LabelPass {
    /// Register a vector layer being built: its index for
    /// [`template`](Self::template).
    pub(crate) fn layer(&mut self, layer: &Layer, obstacle: bool) -> usize {
        self.layers.push(PassLayer {
            id: layer.id,
            name: layer.name.clone(),
            obstacle,
        });
        self.layers.len() - 1
    }

    /// Prepare the label of one of layer `index`'s rules, whose `symbol`
    /// was queried with `slots`.
    pub(crate) fn template<'a>(
        &mut self,
        index: usize,
        symbol: &'a Symbol,
        slots: &'a [Slot],
    ) -> LabelTemplate<'a> {
        let labels = symbol
            .layers
            .iter()
            .enumerate()
            .filter_map(|(i, layer)| {
                let SymbolLayer::Label(symbol) = layer else {
                    return None;
                };
                let slots: Vec<(usize, &Slot)> = slots
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.layer == i)
                    .collect();
                Some(LabelLayer {
                    symbol,
                    invalid: vec![(0, String::new()); slots.len()],
                    slots,
                })
            })
            .collect();
        LabelTemplate {
            layer: index,
            labels,
            resolved: 0,
        }
    }

    /// Place every collected label; the placed ones as a group to draw
    /// above all layers (`None` when none is placed). Obstacles come from
    /// `root`, the layers already built. Adds one warning per layer with
    /// labels that found no room.
    pub(crate) fn finish(
        self,
        root: &Group,
        vp: &Viewport,
        warnings: &mut Vec<String>,
    ) -> Option<Group> {
        if self.requests.is_empty() {
            return None;
        }
        let layer_index: HashMap<LayerId, usize> = self
            .layers
            .iter()
            .enumerate()
            .map(|(i, l)| (l.id, i))
            .collect();
        let mut obstacles = Vec::new();
        let mut markers: HashMap<FeatureRef, f32> = HashMap::new();
        self.collect_obstacles(root, &layer_index, &mut obstacles, &mut markers);

        let view = [0.0, 0.0, vp.width_px as f32, vp.height_px as f32];
        let mut candidates = Vec::new();
        // Per label id: the request it labels.
        let mut owners: Vec<usize> = Vec::new();
        for (r, request) in self.requests.iter().enumerate() {
            let Some(extent) = extent_of(request) else {
                continue;
            };
            let radius = markers.get(&request.feature).copied().unwrap_or(0.0);
            for group in positions(request, extent, radius, &view) {
                let id = owners.len() as u64;
                let inside: Vec<Position> = group
                    .into_iter()
                    .filter(|p| p.boxes.iter().all(|b| within(b, &view)))
                    .collect();
                if inside.is_empty() {
                    continue;
                }
                owners.push(r);
                for position in inside {
                    candidates.push(
                        Candidate::new(id, request.priority, position)
                            .in_layer(request.layer as u32),
                    );
                }
            }
        }
        let placed = place_with(&candidates, &obstacles, Budget::default());

        let mut group = Group::named("labels");
        let mut texts = Vec::new();
        let mut placed_per_layer = vec![0usize; self.layers.len()];
        for p in &placed {
            let request = &self.requests[owners[p.label_id as usize]];
            placed_per_layer[request.layer] += 1;
            let position = &candidates[p.candidate_index].position;
            if let Some(leader) = position.leader {
                group.push(Item::Path(PathItem {
                    path: Path::polyline(&leader),
                    fill: None,
                    stroke: Some(Stroke::new(request.color, LEADER_WIDTH)),
                    feature: Some(request.feature),
                }));
            }
            texts.push(Item::Text(TextItem {
                origin: position.anchor,
                path: position.path.as_deref().map(Path::polyline),
                ..text_item(request)
            }));
        }
        group.items.extend(texts);

        let mut labels_per_layer = vec![0usize; self.layers.len()];
        for &r in &owners {
            labels_per_layer[self.requests[r].layer] += 1;
        }
        for (layer, (total, placed)) in self
            .layers
            .iter()
            .zip(labels_per_layer.iter().zip(&placed_per_layer))
        {
            if placed < total {
                warnings.push(format!(
                    "layer “{}”: {} of {total} labels found no room and are not shown",
                    layer.name,
                    total - placed
                ));
            }
        }
        (!group.is_empty()).then_some(group)
    }

    /// Markers (the paths of point features) block every label; the
    /// strokes of obstacle layers block other layers' labels. Also records
    /// each marked feature's radius, for its own point label's offset.
    fn collect_obstacles(
        &self,
        group: &Group,
        layer_index: &HashMap<LayerId, usize>,
        obstacles: &mut Vec<Obstacle>,
        markers: &mut HashMap<FeatureRef, f32>,
    ) {
        for item in &group.items {
            let p = match item {
                Item::Group(g) => {
                    self.collect_obstacles(g, layer_index, obstacles, markers);
                    continue;
                }
                Item::Path(p) => p,
                Item::Text(_) | Item::Image(_) => continue,
            };
            let Some(feature) = p.feature else { continue };
            let half_stroke = p.stroke.as_ref().map_or(0.0, |s| s.width.max(0.0) / 2.0);
            if self.points.contains(&feature)
                && let Some(b) = p.path.bounds()
            {
                let b = [
                    b[0] - half_stroke,
                    b[1] - half_stroke,
                    b[2] + half_stroke,
                    b[3] + half_stroke,
                ];
                obstacles.push(Obstacle::new(b));
                let radius = ((b[2] - b[0]).max(b[3] - b[1])) / 2.0;
                let r = markers.entry(feature).or_insert(0.0);
                *r = r.max(radius);
            }
            if let Some(&layer) = layer_index.get(&feature.layer)
                && self.layers[layer].obstacle
            {
                let width = p.stroke.as_ref().map_or(0.0, |s| s.width);
                for line in polylines(&p.path) {
                    obstacles.extend(stroke_obstacles(
                        &line,
                        width,
                        OBSTACLE_STEP,
                        Some(layer as u32),
                    ));
                }
            }
        }
    }
}

/// The subpaths of `path` as polylines through every point, control
/// points included (their hull holds the curve), closed ones back to their
/// start.
fn polylines(path: &Path) -> Vec<Vec<[f32; 2]>> {
    let mut out: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut current: Vec<[f32; 2]> = Vec::new();
    for cmd in &path.commands {
        match *cmd {
            PathCmd::MoveTo(p) => {
                if current.len() > 1 {
                    out.push(std::mem::take(&mut current));
                }
                current = vec![p];
            }
            PathCmd::LineTo(p) => current.push(p),
            PathCmd::QuadTo(c, p) => current.extend([c, p]),
            PathCmd::CubicTo(c1, c2, p) => current.extend([c1, c2, p]),
            PathCmd::Close => {
                if let Some(&first) = current.first() {
                    current.push(first);
                }
            }
        }
    }
    if current.len() > 1 {
        out.push(current);
    }
    out
}

fn within(b: &[f32; 4], view: &[f32; 4]) -> bool {
    b[0] >= view[0] && b[1] >= view[1] && b[2] <= view[2] && b[3] <= view[3]
}

/// The request as a straight text item anchored on its centre at the origin.
fn text_item(r: &LabelRequest) -> TextItem {
    TextItem {
        text: r.text.clone(),
        origin: [0.0, 0.0],
        size: r.size,
        paint: r.color.into(),
        font: r.font.clone(),
        tracking: 0.0,
        halo: r.halo.clone(),
        align: TextAlign::Center,
        path: None,
    }
}

/// The text's box around its anchor, halo included.
fn extent_of(r: &LabelRequest) -> Option<[f32; 4]> {
    let e = text::measure(&text_item(r))?;
    let h = r.halo.as_ref().map_or(0.0, |h| h.width.max(0.0));
    Some([e[0] - h, e[1] - h, e[2] + h, e[3] + h])
}

/// The candidate positions of a request, one group per label (lines with
/// repeats get several labels).
fn positions(
    r: &LabelRequest,
    extent: [f32; 4],
    radius: f32,
    view: &[f32; 4],
) -> Vec<Vec<Position>> {
    let g = &r.geometry;
    let point_options = |radius: f32| match r.placement {
        Some(Placement::Point { offset, leader }) => PointOptions {
            radius,
            offset: offset as f32,
            leader: leader.map(|l| l as f32),
        },
        _ => PointOptions {
            radius,
            offset: 2.0,
            leader: None,
        },
    };
    let line_options = match r.placement {
        Some(Placement::Line { repeat, upright }) => LineOptions {
            repeat: repeat.map(|v| v as f32),
            upright,
            ..LineOptions::default()
        },
        _ => LineOptions::default(),
    };
    let inside =
        |p: &[f32; 2]| p[0] >= view[0] && p[0] <= view[2] && p[1] >= view[1] && p[1] <= view[3];
    if !g.polygons.is_empty() {
        let parts: Vec<Vec<Vec<[f32; 2]>>> = g
            .polygons
            .iter()
            .map(|rings| {
                rings
                    .iter()
                    .map(|ring| clip_ring(ring, view))
                    .filter(|ring| ring.len() >= 3)
                    .collect::<Vec<_>>()
            })
            .filter(|rings: &Vec<Vec<[f32; 2]>>| !rings.is_empty())
            .collect();
        return match r.placement {
            Some(Placement::Line { .. }) => {
                let rings: Vec<Vec<[f32; 2]>> = g
                    .polygons
                    .iter()
                    .filter_map(|rings| rings.first().cloned())
                    .collect();
                along_lines(&rings, extent, line_options, view)
            }
            Some(Placement::Point { .. }) => {
                let centre = polygon_candidates(extent, &parts, PolygonOptions::default())
                    .first()
                    .map(|p| {
                        let b = p.bbox();
                        [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0]
                    });
                centre
                    .map(|c| vec![point_candidates(extent, c, point_options(0.0))])
                    .unwrap_or_default()
            }
            Some(Placement::Polygon { follow_shape }) => vec![polygon_candidates(
                extent,
                &parts,
                PolygonOptions { follow_shape },
            )],
            None => vec![polygon_candidates(
                extent,
                &parts,
                PolygonOptions::default(),
            )],
        };
    }
    if !g.lines.is_empty() {
        return match r.placement {
            Some(Placement::Point { .. }) => {
                let runs: Vec<Vec<[f32; 2]>> = g
                    .lines
                    .iter()
                    .flat_map(|l| clip_polyline(l, view))
                    .collect();
                let Some(longest) = longest(&runs) else {
                    return Vec::new();
                };
                let middle = midpoint(longest);
                vec![point_candidates(extent, middle, point_options(0.0))]
            }
            _ => along_lines(&g.lines, extent, line_options, view),
        };
    }
    g.points
        .iter()
        .find(|p| inside(p))
        .map(|&p| vec![point_candidates(extent, p, point_options(radius))])
        .unwrap_or_default()
}

/// Line labels on the parts of `lines` in view: on the longest part, or on
/// every part when they repeat.
fn along_lines(
    lines: &[Vec<[f32; 2]>],
    extent: [f32; 4],
    options: LineOptions,
    view: &[f32; 4],
) -> Vec<Vec<Position>> {
    let runs: Vec<Vec<[f32; 2]>> = lines.iter().flat_map(|l| clip_polyline(l, view)).collect();
    if options.repeat.is_some() {
        runs.iter()
            .flat_map(|run| line_candidates(extent, run, options))
            .collect()
    } else {
        longest(&runs)
            .map(|run| line_candidates(extent, run, options))
            .unwrap_or_default()
    }
}

fn length(line: &[[f32; 2]]) -> f32 {
    line.windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum()
}

fn longest(lines: &[Vec<[f32; 2]>]) -> Option<&Vec<[f32; 2]>> {
    lines.iter().max_by(|a, b| length(a).total_cmp(&length(b)))
}

fn midpoint(line: &[[f32; 2]]) -> [f32; 2] {
    let half = length(line) / 2.0;
    let mut walked = 0.0;
    for w in line.windows(2) {
        let d = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        if walked + d >= half && d > 0.0 {
            let t = (half - walked) / d;
            return [
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ];
        }
        walked += d;
    }
    line.first().copied().unwrap_or([0.0, 0.0])
}

impl LabelTemplate<'_> {
    /// One warning per label property that had unusable values, worded as
    /// the scene's own.
    pub(crate) fn report(&self, layer_name: &str, rule_name: &str, warnings: &mut Vec<String>) {
        for label in &self.labels {
            for ((_, slot), (count, example)) in label.slots.iter().zip(&label.invalid) {
                if *count > 0 {
                    warnings.push(format!(
                        "layer “{layer_name}”: {count} of {} features of rule “{rule_name}” got \
                         no usable {} from `{}` (e.g. {example}) and use the default",
                        self.resolved,
                        slot.property.label(),
                        slot.sql.trim(),
                    ));
                }
            }
        }
    }
}

/// Record what the label pass needs from one feature: whether it is a
/// point (its paths are markers), and its labels, one per label layer of
/// the rule, resolved from the rule's constants and the row's `values` (one
/// per slot of the style query). A feature whose text is `NULL` or blank
/// gets no label; other unusable values take the default and are counted
/// for [`LabelTemplate::report`]. Features wholly outside the view are
/// skipped.
pub(crate) fn collect_label(
    pass: &mut LabelPass,
    template: &mut LabelTemplate,
    feature: FeatureRef,
    geom: &Geometry<f64>,
    values: &[Option<SlotValue>],
    vp: &Viewport,
) {
    if matches!(geom, Geometry::Point(_) | Geometry::MultiPoint(_)) {
        pass.points.insert(feature);
    }
    if template.labels.is_empty() {
        return;
    }
    template.resolved += 1;
    let mut geometry: Option<LabelGeometry> = None;
    for label in &mut template.labels {
        let Some(mut request) = resolve(label, feature, values) else {
            continue;
        };
        let g = geometry.get_or_insert_with(|| LabelGeometry::new(geom, vp));
        if !g.touches(&[0.0, 0.0, vp.width_px as f32, vp.height_px as f32]) {
            return;
        }
        request.layer = template.layer;
        request.geometry = g.clone();
        pass.requests.push(request);
    }
}

/// One feature's label from `label`'s constants and the row's `values`, its
/// layer and geometry left empty; `None` without text.
fn resolve(
    label: &mut LabelLayer,
    feature: FeatureRef,
    values: &[Option<SlotValue>],
) -> Option<LabelRequest> {
    let symbol = label.symbol;
    let mut text = symbol.text.constant().cloned();
    let mut size = constant_or(&symbol.size, DEFAULT_LABEL_SIZE);
    let mut color = symbol
        .color
        .constant()
        .copied()
        .unwrap_or(DEFAULT_LABEL_COLOR);
    let mut priority = constant_or(&symbol.priority, DEFAULT_LABEL_PRIORITY);
    for (k, (i, slot)) in label.slots.iter().enumerate() {
        let value = values.get(*i).and_then(Option::as_ref);
        let usable = match (slot.property, value) {
            (Property::LabelText, Some(SlotValue::Text(s))) => {
                text = Some(s.clone());
                true
            }
            (Property::LabelText, _) => {
                text = None;
                true
            }
            (Property::LabelSize, Some(SlotValue::Number(n))) if n.is_finite() && *n >= 0.0 => {
                size = *n;
                true
            }
            (Property::LabelColor, Some(SlotValue::Text(s))) => match Color::from_hex(s) {
                Ok(c) => {
                    color = c;
                    true
                }
                Err(_) => false,
            },
            (Property::LabelPriority, Some(SlotValue::Number(n))) if n.is_finite() => {
                priority = *n;
                true
            }
            _ => false,
        };
        if !usable {
            let (count, example) = &mut label.invalid[k];
            if *count == 0 {
                *example = match value {
                    None => "NULL".to_string(),
                    Some(SlotValue::Text(s)) => format!("“{s}”"),
                    Some(SlotValue::Number(n)) => n.to_string(),
                };
            }
            *count += 1;
        }
    }
    let text = text.filter(|t| !t.trim().is_empty())?;
    let halo = symbol.halo.filter(|h| h.width > 0.0).map(|h| Halo {
        color: h.color,
        width: h.width as f32,
    });
    Some(LabelRequest {
        layer: 0,
        feature,
        text,
        size: size as f32,
        color,
        font: FontSpec {
            family: symbol.font.family.clone(),
            weight: symbol.font.weight,
            italic: symbol.font.italic,
            ..FontSpec::default()
        },
        halo,
        placement: symbol.placement,
        priority: priority as f32,
        geometry: LabelGeometry::default(),
    })
}

fn constant_or(e: &Expr<f64>, fallback: f64) -> f64 {
    e.constant().copied().unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_become_polylines_with_closes_and_control_points() {
        let mut path = Path::polygon(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]);
        path.move_to([20.0, 0.0])
            .cubic_to([21.0, 1.0], [22.0, 2.0], [23.0, 3.0]);
        assert_eq!(
            polylines(&path),
            [
                vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 0.0]],
                vec![[20.0, 0.0], [21.0, 1.0], [22.0, 2.0], [23.0, 3.0]],
            ]
        );
    }

    #[test]
    fn midpoints_and_lengths() {
        let line = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]];
        assert_eq!(length(&line), 20.0);
        assert_eq!(midpoint(&line), [10.0, 0.0]);
        assert_eq!(midpoint(&[[0.0, 0.0], [4.0, 0.0]]), [2.0, 0.0]);
    }
}
