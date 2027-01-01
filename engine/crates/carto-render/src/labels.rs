//! The label pass (PLAN §4.7 step 3): the labels of every layer, placed
//! together once the layers are drawn.
//!
//! While a layer's features are converted, [`collect_label`] resolves each
//! feature's label (text, size, colour and priority, constant or from the
//! style query's columns) into a [`LabelRequest`] with its geometry in
//! output pixels. [`LabelPass::finish`] then measures every text, generates
//! candidates in layer order (`carto_labels::candidates`), seeds the placer
//! with obstacles taken from the drawn display list (every marker, and the
//! strokes and filled polygons of layers whose style is an
//! [`obstacle`](carto_core::VectorStyle::obstacle)), places them
//! (`carto_labels::place_with`) and returns the placed labels as one
//! `labels` group, drawn above all layers, holding one group of
//! [`TextItem`]s (and leader lines) per layer with that layer's opacity and
//! blend mode. Labels whose boxes would leave the viewport are not placed,
//! so only the parts of obstacles in the view are cut into boxes.
//!
//! In a map frame turned in its box (#895, [`SceneTurn`]) the pass runs in
//! the box's space: every request's geometry and fixed anchor, and every
//! obstacle, go through the turn's transform before placement, and labels
//! are placed within the box. Point and area labels are therefore upright
//! in the box, path labels follow the turned lines, and a box turned on the
//! page turns each straight text back by its page rotation and decides
//! `upright` (left to right) and a shape's chord on the page, so every label
//! reads up on the page. An override's angle is a page angle, drawn as
//! given.

use crate::{RenderError, export_admission::ExportSceneAdmission};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
mod diagnostics;
#[path = "labels_export.rs"]
mod export;
mod shield;
use carto_core::LabelShield;
use diagnostics::{DecisionTrace, diagnostics};

use carto_core::display_list::{
    BlendMode, FeatureRef, FontSpec, Group, Halo, Item, Path, PathCmd, PathItem, Stroke, TextAlign,
    TextItem,
};
use carto_core::{
    Color, Expr, LabelHalo, LabelObstacle, LabelOverride, LabelSymbol, Layer, LayerId, Placement,
    Symbol, SymbolLayer,
};
use carto_data::style_query::{Property, Slot, SlotValue};
use carto_labels::{
    Budget, Candidate, LineOptions, Obstacle, PointOptions, PolygonOptions, Position,
    clip_polyline, clip_ring, fill_obstacles, line_candidates, place_with, point_candidates,
    polygon_candidates, stroke_obstacles,
};
use geo_types::{Coord, Geometry};

use crate::scene::{SceneTurn, Viewport, example_value, sql_on_one_line};
use crate::text;

/// Values for label SQL that gives nothing usable for a feature.
const DEFAULT_LABEL_SIZE: f64 = 10.0;
const DEFAULT_LABEL_COLOR: Color = Color::BLACK;
const DEFAULT_LABEL_PRIORITY: f64 = 0.0;
const DEFAULT_HALO_COLOR: Color = Color::WHITE;
/// Length of the pieces stroke obstacles are cut into, and height of the
/// bands fill obstacles are cut into, in points.
const OBSTACLE_STEP: f32 = 8.0;

/// A feature's label, resolved, waiting for the placement pass.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LabelRequest {
    class: [usize; 2],
    shield: Option<LabelShield>,
    suppress_duplicates: bool,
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
    /// The feature's hand edit (`carto_core::LabelOverride`), if any.
    pub label_override: Option<LabelOverride>,
    /// The override's position in output pixels, when it has one that maps
    /// into the map projection: the label is fixed there.
    pub anchor_px: Option<[f32; 2]>,
}

impl LabelRequest {
    /// The stroke of the label's leader line: the placement's colour and
    /// width, its colour the text's unless it says.
    fn leader_stroke(&self) -> Stroke {
        let (color, width) = match self.placement {
            Some(Placement::Point {
                leader_color,
                leader_width,
                ..
            }) => (leader_color.unwrap_or(self.color), leader_width),
            _ => (self.color, Placement::DEFAULT_LEADER_WIDTH),
        };
        Stroke::new(color, width as f32)
    }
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

    /// Every point of it through `f`.
    fn map_points(&mut self, f: impl Fn([f32; 2]) -> [f32; 2]) {
        for p in &mut self.points {
            *p = f(*p);
        }
        for p in self.lines.iter_mut().flatten() {
            *p = f(*p);
        }
        for p in self.polygons.iter_mut().flatten().flatten() {
            *p = f(*p);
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
    /// Which of its symbols are obstacles to other layers' labels.
    obstacle: LabelObstacle,
    /// What its labels' group composites with: the layer's opacity times
    /// that of every group layer it is in, and its blend mode (or, when
    /// that is normal, the innermost group's that is not).
    opacity: f32,
    blend: BlendMode,
}

/// Labels collected while the layers are built, placed by [`finish`](Self::finish).
#[derive(Default)]
pub(crate) struct LabelPass {
    required_names: Vec<String>,
    export: Option<Arc<ExportSceneAdmission>>,
    export_error: Option<String>,
    requests: Vec<LabelRequest>,
    layers: Vec<PassLayer>,
    /// Features drawn as points: their paths are markers, obstacles to
    /// every label.
    points: HashSet<FeatureRef>,
    /// The group layers being built, outermost first: their opacity and
    /// blend mode, which also apply to their layers' labels.
    groups: Vec<(f32, BlendMode)>,
}

/// What one layer gave the label pass while it was built on its own
/// (`scene::Fragment`): its labels, and its features drawn as points.
/// [`LabelPass::add_layer_labels`] adds them to a scene's pass.
#[derive(Debug, Clone, Default)]
pub(crate) struct LayerLabels {
    export_error: Option<String>,
    requests: Vec<LabelRequest>,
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
    class: [usize; 2],
    symbol: &'a LabelSymbol,
    /// (index into a row's values, its slot).
    slots: Vec<(usize, &'a Slot)>,
    /// Per slot: features with an unusable value, and the first such value.
    invalid: Vec<(usize, String)>,
}

impl LabelPass {
    pub(crate) fn for_proof(required_names: Vec<String>) -> Self {
        Self {
            required_names,
            ..Self::default()
        }
    }

    /// The layers registered until the matching
    /// [`leave_group`](Self::leave_group) are in `group`.
    pub(crate) fn enter_group(&mut self, group: &Layer) {
        if !self.admit_export(128) {
            return;
        }
        self.groups.push((group.opacity, group.blend));
    }

    pub(crate) fn leave_group(&mut self) {
        self.groups.pop();
    }

    /// Register a vector layer being built: its index for
    /// [`template`](Self::template).
    pub(crate) fn layer(&mut self, layer: &Layer, obstacle: LabelObstacle) -> usize {
        if !self.admit_export(
            (layer.name.len() as u64)
                .saturating_mul(2)
                .saturating_add(512),
        ) {
            return 0;
        }
        let opacity = self.groups.iter().map(|g| g.0).product::<f32>() * layer.opacity;
        let blend = std::iter::once(layer.blend)
            .chain(self.groups.iter().rev().map(|g| g.1))
            .find(|b| *b != BlendMode::Normal)
            .unwrap_or(BlendMode::Normal);
        self.layers.push(PassLayer {
            id: layer.id,
            name: layer.name.clone(),
            obstacle,
            opacity,
            blend,
        });
        self.layers.len() - 1
    }

    /// What a pass of one layer collected, to add to a scene's pass.
    pub(crate) fn into_layer_labels(self) -> LayerLabels {
        LayerLabels {
            export_error: self.export_error,
            requests: self.requests,
            points: self.points,
        }
    }

    /// Add what layer `index` (as [`layer`](Self::layer) registered it)
    /// collected on its own, after the labels of the layers before it.
    pub(crate) fn add_layer_labels(&mut self, index: usize, labels: LayerLabels) {
        if let Some(error) = labels.export_error {
            self.export_error = Some(error);
            return;
        }
        if !self.admit_export(
            (labels.requests.len() as u64)
                .saturating_mul(2 * std::mem::size_of::<LabelRequest>() as u64)
                .saturating_add((labels.points.len() as u64).saturating_mul(128)),
        ) {
            return;
        }
        self.requests.extend(
            labels
                .requests
                .into_iter()
                .map(|r| LabelRequest { layer: index, ..r }),
        );
        self.points.extend(labels.points);
    }

    /// Prepare the label of one of layer `index`'s rules, whose `symbol`
    /// was queried with `slots`.
    pub(crate) fn template<'a>(
        &mut self,
        index: usize,
        rule_index: usize,
        symbol: &'a Symbol,
        slots: &'a [Slot],
    ) -> LabelTemplate<'a> {
        let count = (symbol.layers.len() as u64)
            .saturating_mul(256)
            .saturating_add((slots.len() as u64).saturating_mul(128));
        if !self.admit_export(count) {
            return LabelTemplate {
                layer: index,
                labels: Vec::new(),
                resolved: 0,
            };
        }
        let sql_bytes = slots
            .iter()
            .fold(0u64, |n, s| n.saturating_add(s.sql.len() as u64));
        if !self.admit_export(sql_bytes.saturating_mul(4)) {
            return LabelTemplate {
                layer: index,
                labels: Vec::new(),
                resolved: 0,
            };
        }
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
                    class: [rule_index, i],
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
    /// above all layers (`None` when none is placed), with one group per
    /// layer inside it. Obstacles come from `root`, the layers already
    /// built. Adds one warning per layer with labels that found no room.
    /// With a `turn` (#895) the labels are placed in its box, upright (see
    /// the module documentation); without one, in the viewport.
    pub(crate) fn finish(
        mut self,
        root: &mut Group,
        vp: &Viewport,
        turn: Option<&SceneTurn>,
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
        let view = match turn {
            Some(t) => [0.0, 0.0, t.box_pt[0] as f32, t.box_pt[1] as f32],
            None => [0.0, 0.0, vp.width_px as f32, vp.height_px as f32],
        };
        let to_box = turn.map(|t| t.transform);
        if let Some(t) = &to_box {
            for request in &mut self.requests {
                request.geometry.map_points(|p| apply(t, p));
                request.anchor_px = request.anchor_px.map(|p| apply(t, p));
            }
        }
        // Straight text turns back by the box's rotation on the page, so it
        // stays upright there; an override's angle is a page angle.
        let page_deg = turn.map_or(0.0, |t| t.page_deg);
        let angle_of = |r: &LabelRequest| text_angle(r, page_deg);
        let mut obstacles = Vec::new();
        let mut markers: HashMap<FeatureRef, f32> = HashMap::new();
        self.collect_obstacles(
            root,
            &layer_index,
            &view,
            to_box.as_ref(),
            &mut obstacles,
            &mut markers,
        );

        let mut trace = DecisionTrace::start(&self.requests);
        let mut candidates = Vec::new();
        // One bit of provenance per candidate, before turned() can produce
        // a synthetic straight path for a rotated point label.
        let mut follows_path = Vec::new();
        // Per label id: the request it labels.
        let mut owners: Vec<usize> = Vec::new();
        // Labels fixed by hand: (request, where), drawn whatever is in the
        // way, and in the way of every automatic label.
        let mut fixed: Vec<(usize, Position)> = Vec::new();
        for (r, request) in self.requests.iter().enumerate() {
            let Some(extent) = trace[r].extent(request) else {
                continue;
            };
            let rotation = angle_of(request);
            if let Some(anchor) = request.anchor_px {
                let position = turned(extent, anchor, rotation.unwrap_or(0.0));
                if position.boxes.iter().any(|b| meets(b, &view)) {
                    obstacles.extend(position.boxes.iter().map(|b| Obstacle::new(*b)));
                    trace[r].clipped = position.boxes.iter().any(|b| !within(b, &view));
                    fixed.push((r, position));
                } else {
                    trace[r].clipped = true;
                }
                continue;
            }
            let radius = markers.get(&request.feature).copied().unwrap_or(0.0);
            for group in positions(request, extent, radius, &view, page_deg as f32) {
                let id = owners.len() as u64;
                let generated = !group.is_empty();
                let inside: Vec<_> = group
                    .into_iter()
                    .map(|p| orient_label(p, extent, rotation))
                    .filter(|(p, _)| p.boxes.iter().all(|b| within(b, &view)))
                    .collect();
                if inside.is_empty() {
                    trace[r].clipped |= generated;
                    continue;
                }
                owners.push(r);
                for (position, follows) in inside {
                    follows_path.push(follows);
                    candidates.push(
                        Candidate::new(id, request.priority, position)
                            .in_layer(request.layer as u32),
                    );
                }
            }
        }
        let placed = place_with(&candidates, &obstacles, Budget::default());

        root.label_diagnostics = Some(Arc::new(diagnostics(
            &self,
            trace,
            &fixed,
            &owners,
            &candidates,
            &placed,
            &obstacles,
        )));

        // One group per layer, in layer order: its leader lines under its
        // texts. Its id is the layer's with `-labels`, so that it differs
        // from the layer's own group in SVG and PDF output.
        let mut layer_groups: Vec<Group> = self
            .layers
            .iter()
            .map(|l| Group {
                id: Some(format!("{}-labels", l.id)),
                name: Some(l.name.clone()),
                opacity: l.opacity,
                blend: l.blend,
                ..Default::default()
            })
            .collect();
        let mut texts: Vec<Vec<Item>> = vec![Vec::new(); self.layers.len()];
        let mut placed_per_layer = vec![0usize; self.layers.len()];
        let mut draw = |request: &LabelRequest,
                        position: &Position,
                        leader: Option<[[f32; 2]; 2]>,
                        follows_path: bool| {
            let stroke = request.leader_stroke();
            if let Some(leader) = leader
                && stroke.is_drawn()
            {
                layer_groups[request.layer].push(Item::Path(PathItem {
                    path: Path::polyline(&leader),
                    fill: None,
                    stroke: Some(stroke),
                    feature: Some(request.feature),
                }));
            }
            shield::draw(&mut texts[request.layer], request, position);
            texts[request.layer].push(placed_text(request, position, follows_path));
        };
        for (r, position) in &fixed {
            let request = &self.requests[*r];
            let leader = match (request.anchor_px, extent_of(request)) {
                (Some(anchor), Some(extent)) => fixed_leader(
                    &request.geometry,
                    extent,
                    anchor,
                    angle_of(request).unwrap_or(0.0),
                ),
                _ => None,
            };
            draw(request, position, leader, false);
        }
        for p in &placed {
            let request = &self.requests[owners[p.label_id as usize]];
            placed_per_layer[request.layer] += 1;
            let position = &candidates[p.candidate_index].position;
            draw(
                request,
                position,
                position.leader,
                follows_path[p.candidate_index],
            );
        }
        let mut group = Group::named("labels");
        for (mut layer_group, texts) in layer_groups.into_iter().zip(texts) {
            layer_group.items.extend(texts);
            if !layer_group.is_empty() {
                group.push(Item::Group(layer_group));
            }
        }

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
    /// strokes of obstacle layers, and their filled polygons unless the
    /// layer is an obstacle by its outline only, block other layers'
    /// labels. Also records each marked feature's radius, for its own point
    /// label's offset.
    ///
    /// Every candidate lies within `view`, so only what reaches into it
    /// becomes an obstacle: markers whose box meets it, the parts of
    /// strokes inside it grown by half the stroke width, and the parts of
    /// filled polygons inside it, covered with bands of boxes. The scene
    /// holds every feature however far out of view, so without this the
    /// number of boxes would grow without bound as the map zooms in.
    ///
    /// With `to_box` (#895) each path is taken through it first, so the
    /// obstacles are in the turned frame's box, where the labels are placed.
    fn collect_obstacles(
        &self,
        group: &Group,
        layer_index: &HashMap<LayerId, usize>,
        view: &[f32; 4],
        to_box: Option<&[f64; 6]>,
        obstacles: &mut Vec<Obstacle>,
        markers: &mut HashMap<FeatureRef, f32>,
    ) {
        for item in &group.items {
            let p = match item {
                Item::Group(g) => {
                    self.collect_obstacles(g, layer_index, view, to_box, obstacles, markers);
                    continue;
                }
                Item::Path(p) => p,
                Item::Text(_) | Item::Image(_) => continue,
            };
            let Some(feature) = p.feature else { continue };
            let moved;
            let path = match to_box {
                Some(t) => {
                    moved = map_path(&p.path, |q| apply(t, q));
                    &moved
                }
                None => &p.path,
            };
            let half_stroke = p
                .stroke
                .as_ref()
                .map(|s| s.width)
                .filter(|w| w.is_finite())
                .map_or(0.0, |w| w.max(0.0) / 2.0);
            let grown = |b: [f32; 4]| {
                [
                    b[0] - half_stroke,
                    b[1] - half_stroke,
                    b[2] + half_stroke,
                    b[3] + half_stroke,
                ]
            };
            let Some(bounds) = path.bounds().map(grown) else {
                continue;
            };
            if self.points.contains(&feature) {
                if meets(&bounds, view) {
                    obstacles.push(Obstacle::new(bounds));
                }
                let radius = ((bounds[2] - bounds[0]).max(bounds[3] - bounds[1])) / 2.0;
                let r = markers.entry(feature).or_insert(0.0);
                *r = r.max(radius);
            }
            let Some(&layer) = layer_index.get(&feature.layer) else {
                continue;
            };
            let obstacle = self.layers[layer].obstacle;
            if obstacle.is_off() || !meets(&bounds, view) {
                continue;
            }
            let subpaths = polylines(path);
            let filled =
                obstacle.blocks_fills() && p.fill.is_some() && !self.points.contains(&feature);
            if filled {
                // Its edges too: an unstroked fill needs no outline boxes.
                let rings: Vec<Vec<[f32; 2]>> = subpaths
                    .iter()
                    .map(|ring| clip_ring(ring, view))
                    .filter(|ring| ring.len() >= 3)
                    .collect();
                obstacles.extend(fill_obstacles(&rings, OBSTACLE_STEP, Some(layer as u32)));
            }
            if filled && p.stroke.is_none() {
                continue;
            }
            // The path's outline, as wide as its stroke (a line without one).
            let width = p.stroke.as_ref().map_or(0.0, |s| s.width);
            let clip = grown(*view);
            for line in &subpaths {
                for run in clip_polyline(line, &clip) {
                    obstacles.extend(stroke_obstacles(
                        &run,
                        width,
                        OBSTACLE_STEP,
                        Some(layer as u32),
                    ));
                }
            }
        }
    }
}

/// `p` through the affine `t` (`[a, b, c, d, e, f]`), in `f64`.
fn apply(t: &[f64; 6], p: [f32; 2]) -> [f32; 2] {
    let (x, y) = (f64::from(p[0]), f64::from(p[1]));
    [
        (t[0] * x + t[2] * y + t[4]) as f32,
        (t[1] * x + t[3] * y + t[5]) as f32,
    ]
}

/// `path` with every point, control points included, through `f`.
fn map_path(path: &Path, f: impl Fn([f32; 2]) -> [f32; 2]) -> Path {
    let commands = path
        .commands
        .iter()
        .map(|cmd| match *cmd {
            PathCmd::MoveTo(p) => PathCmd::MoveTo(f(p)),
            PathCmd::LineTo(p) => PathCmd::LineTo(f(p)),
            PathCmd::QuadTo(c, p) => PathCmd::QuadTo(f(c), f(p)),
            PathCmd::CubicTo(c1, c2, p) => PathCmd::CubicTo(f(c1), f(c2), f(p)),
            PathCmd::Close => PathCmd::Close,
        })
        .collect();
    Path {
        commands,
        fill_rule: path.fill_rule,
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

/// Whether two boxes share any point, edges included.
fn meets(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// The rotation an override gives a label, in degrees clockwise; `None`
/// for none (or a whole turn).
fn rotation_of(r: &LabelRequest) -> Option<f32> {
    r.label_override
        .as_ref()
        .and_then(|o| o.rotation_deg)
        .filter(|d| d.is_finite() && d.rem_euclid(360.0) != 0.0)
        .map(|d| d as f32)
}

/// The angle straight text of `r` is drawn at where labels are placed, in
/// degrees clockwise; `None` for none. It is the override's angle (a page
/// angle, [`rotation_of`]) less `page_deg`, the rotation on the page of the
/// space labels are placed in (#895: a frame's box turned on the page), so
/// the text keeps that angle on the page. Unturned, it is the override's.
fn text_angle(r: &LabelRequest, page_deg: f64) -> Option<f32> {
    if page_deg.rem_euclid(360.0) == 0.0 {
        return rotation_of(r);
    }
    let page = r
        .label_override
        .as_ref()
        .and_then(|o| o.rotation_deg)
        .filter(|d| d.is_finite())
        .unwrap_or(0.0);
    let angle = (page - page_deg).rem_euclid(360.0);
    (angle != 0.0 && angle < 360.0).then_some(angle as f32)
}

/// Where straight text with `extent` (around its anchor) goes, anchored at
/// `anchor` and turned `angle` degrees clockwise about it. Turned, it is
/// covered by boxes along its baseline, each around a piece of the turned
/// text about as long as the text is high, and runs along a two-point path
/// through the anchor (`Position::anchor` then holding the distance along
/// it), which every backend draws as text on a path.
fn turned(extent: [f32; 4], anchor: [f32; 2], angle: f32) -> Position {
    if angle.rem_euclid(360.0) == 0.0 {
        let bbox = [
            anchor[0] + extent[0],
            anchor[1] + extent[1],
            anchor[0] + extent[2],
            anchor[1] + extent[3],
        ];
        return Position {
            anchor,
            ..Position::boxed(bbox, 0.0)
        };
    }
    let (sin, cos) = angle.to_radians().sin_cos();
    let at = |x: f32, y: f32| [anchor[0] + x * cos - y * sin, anchor[1] + x * sin + y * cos];
    let (width, height) = (extent[2] - extent[0], extent[3] - extent[1]);
    let pieces = (width / height.max(1.0)).ceil().clamp(1.0, 256.0) as usize;
    let step = width / pieces as f32;
    let boxes = (0..pieces)
        .map(|i| {
            let (x0, x1) = (
                extent[0] + i as f32 * step,
                extent[0] + (i + 1) as f32 * step,
            );
            let corners = [
                at(x0, extent[1]),
                at(x1, extent[1]),
                at(x1, extent[3]),
                at(x0, extent[3]),
            ];
            corners.iter().fold(
                [
                    f32::INFINITY,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                    f32::NEG_INFINITY,
                ],
                |b, p| {
                    [
                        b[0].min(p[0]),
                        b[1].min(p[1]),
                        b[2].max(p[0]),
                        b[3].max(p[1]),
                    ]
                },
            )
        })
        .collect();
    // Long enough on either side that no glyph falls off its ends.
    let reach = extent[0].abs().max(extent[2].abs()) + height;
    Position {
        boxes,
        cost: 0.0,
        anchor: [reach, 0.0],
        path: Some(vec![at(-reach, 0.0), at(reach, 0.0)]),
        leader: None,
    }
}

/// The leader of a label fixed at `anchor`: from the nearest point of the
/// feature's geometry to the edge of the label's box (`extent`, turned
/// `angle` degrees about the anchor), when the anchor is farther from the
/// feature than the text is high (outside its polygons, off its lines and
/// points); `None` when it is that close.
fn fixed_leader(
    geometry: &LabelGeometry,
    extent: [f32; 4],
    anchor: [f32; 2],
    angle: f32,
) -> Option<[[f32; 2]; 2]> {
    let (from, distance) = nearest(geometry, anchor)?;
    if distance <= extent[3] - extent[1] {
        return None;
    }
    // In the label's own frame (x along the baseline, the anchor at 0),
    // where the ray from the anchor to the feature leaves the box.
    let (sin, cos) = angle.to_radians().sin_cos();
    let (dx, dy) = (from[0] - anchor[0], from[1] - anchor[1]);
    let local = [dx * cos + dy * sin, -dx * sin + dy * cos];
    let exit = |d: f32, lo: f32, hi: f32| {
        if d > 0.0 {
            hi / d
        } else if d < 0.0 {
            lo / d
        } else {
            f32::INFINITY
        }
    };
    let t = exit(local[0], extent[0], extent[2]).min(exit(local[1], extent[1], extent[3]));
    if !(t.is_finite() && (0.0..1.0).contains(&t)) {
        return None;
    }
    Some([from, [anchor[0] + dx * t, anchor[1] + dy * t]])
}

/// The point of `g` nearest to `p`, and how far it is: `p` itself, at 0,
/// inside a polygon (holes excepted). `None` for an empty geometry.
fn nearest(g: &LabelGeometry, p: [f32; 2]) -> Option<([f32; 2], f32)> {
    let inside = g
        .polygons
        .iter()
        .any(|rings| rings.iter().filter(|ring| crosses_odd(ring, p)).count() % 2 == 1);
    if inside {
        return Some((p, 0.0));
    }
    let mut best: Option<([f32; 2], f32)> = None;
    let mut consider = |q: [f32; 2]| {
        let d = (q[0] - p[0]).hypot(q[1] - p[1]);
        if d.is_finite() && best.is_none_or(|(_, b)| d < b) {
            best = Some((q, d));
        }
    };
    for &q in &g.points {
        consider(q);
    }
    let lines = g.lines.iter().map(|l| (l, false));
    let rings = g.polygons.iter().flatten().map(|r| (r, true));
    for (line, closed) in lines.chain(rings) {
        if let [only] = line.as_slice() {
            consider(*only);
        }
        for w in line.windows(2) {
            consider(closest_on_segment(w[0], w[1], p));
        }
        if closed && let (Some(&first), Some(&last)) = (line.first(), line.last()) {
            consider(closest_on_segment(last, first, p));
        }
    }
    best
}

/// Whether a ray from `p` to the right crosses `ring` an odd number of
/// times: `p` is inside it.
fn crosses_odd(ring: &[[f32; 2]], p: [f32; 2]) -> bool {
    let mut odd = false;
    let n = ring.len();
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if p[0] < x {
                odd = !odd;
            }
        }
    }
    odd
}

fn closest_on_segment(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> [f32; 2] {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    if len2 <= 0.0 {
        return a;
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    [a[0] + t * dx, a[1] + t * dy]
}

/// Keep natural paths distinct from the synthetic straight path used for
/// rotation in both the interactive and budgeted export passes.
fn orient_label(p: Position, extent: [f32; 4], rotation: Option<f32>) -> (Position, bool) {
    let follows = p.path.is_some();
    let position = match rotation {
        Some(angle) if !follows => Position {
            cost: p.cost,
            leader: p.leader,
            ..turned(extent, p.anchor, angle)
        },
        _ => p,
    };
    (position, follows)
}

fn placed_text(request: &LabelRequest, position: &Position, follows_path: bool) -> Item {
    Item::Text(TextItem {
        origin: position.anchor,
        label_origin: Some(carto_core::display_list::LabelOrigin {
            class: request.class,
            follows_path,
        }),
        path: position.path.as_deref().map(Path::polyline),
        ..text_item(request)
    })
}

/// The request as a straight text item anchored on its centre at the
/// origin, its text the override's when it has one.
fn text_item(r: &LabelRequest) -> TextItem {
    TextItem {
        text: r
            .label_override
            .as_ref()
            .and_then(|o| o.text.clone())
            .unwrap_or_else(|| r.text.clone()),
        origin: [0.0, 0.0],
        size: r.size,
        paint: r.color.into(),
        font: r.font.clone(),
        tracking: 0.0,
        halo: r.halo.clone(),
        align: TextAlign::Center,
        path: None,
        feature: Some(r.feature),
        label_origin: None,
    }
}

/// The text's box around its anchor, halo included.
fn extent_of(r: &LabelRequest) -> Option<[f32; 4]> {
    let e = text::measure(&text_item(r))?;
    let h = r.halo.as_ref().map_or(0.0, |h| h.width.max(0.0));
    let h = h + if r.shield.is_some() {
        shield::PADDING
    } else {
        0.0
    };
    Some([e[0] - h, e[1] - h, e[2] + h, e[3] + h])
}

/// The candidate positions of a request, one group per label (lines with
/// repeats get several labels). `up_deg` is the rotation on the page of the
/// space they are placed in (#895): text along a line or a shape reads left
/// to right on the page.
fn positions(
    r: &LabelRequest,
    extent: [f32; 4],
    radius: f32,
    view: &[f32; 4],
    up_deg: f32,
) -> Vec<Vec<Position>> {
    let g = &r.geometry;
    let point_options = |radius: f32| match r.placement {
        Some(Placement::Point {
            offset,
            leader,
            leader_width,
            ..
        }) => PointOptions {
            radius,
            offset: offset as f32,
            leader: leader.map(|l| l as f32),
            leader_width: leader_width as f32,
        },
        _ => PointOptions {
            radius,
            ..PointOptions::default()
        },
    };
    let line_options = match r.placement {
        Some(Placement::Line { repeat, upright }) => LineOptions {
            repeat: repeat.map(|v| v as f32),
            upright,
            up_deg,
            ..LineOptions::default()
        },
        _ => LineOptions {
            up_deg,
            ..LineOptions::default()
        },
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
            _ if r.shield.is_some() => vec![polygon_candidates(
                extent,
                &parts,
                PolygonOptions::default(),
            )],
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
                PolygonOptions {
                    follow_shape,
                    up_deg,
                },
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
            _ if r.shield.is_some() => {
                let runs: Vec<_> = g
                    .lines
                    .iter()
                    .flat_map(|line| clip_polyline(line, view))
                    .collect();
                shield::on_line(&runs, extent)
            }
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
    /// the scene's own and on one line too.
    pub(crate) fn report(&self, layer_name: &str, rule_name: &str, warnings: &mut Vec<String>) {
        for label in &self.labels {
            for ((_, slot), (count, example)) in label.slots.iter().zip(&label.invalid) {
                if *count > 0 {
                    warnings.push(format!(
                        "layer “{layer_name}”: {count} of {} features of rule “{rule_name}” got \
                         no usable {} from `{}` (e.g. {example}) and use the default",
                        self.resolved,
                        slot.property.label(),
                        sql_on_one_line(&slot.sql),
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
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_label(
    pass: &mut LabelPass,
    template: &mut LabelTemplate,
    feature: FeatureRef,
    geom: &Geometry<f64>,
    values: &[Option<SlotValue>],
    vp: &Viewport,
    label_override: Option<&LabelOverride>,
    anchor_px: Option<[f32; 2]>,
) {
    if let Some(admission) = pass.export.clone() {
        if pass.export_error.is_some() {
            return;
        }
        if let Err(error) =
            export::admit_collect(&admission, template, geom, values, label_override)
        {
            pass.export_error = Some(error.to_string());
            return;
        }
    }
    if matches!(geom, Geometry::Point(_) | Geometry::MultiPoint(_)) {
        pass.points.insert(feature);
    }
    if template.labels.is_empty() {
        return;
    }
    template.resolved += 1;
    let mut geometry: Option<LabelGeometry> = None;
    for label in &mut template.labels {
        let Some(mut request) = resolve(label, feature, values, label_override) else {
            continue;
        };
        let g = geometry.get_or_insert_with(|| LabelGeometry::new(geom, vp));
        let view = [0.0, 0.0, vp.width_px as f32, vp.height_px as f32];
        // A label fixed in view draws though its feature is out of it.
        let fixed_in_view = anchor_px.is_some_and(|a| {
            a[0] >= view[0] && a[0] <= view[2] && a[1] >= view[1] && a[1] <= view[3]
        });
        if !fixed_in_view && !g.touches(&view) {
            return;
        }
        request.layer = template.layer;
        request.geometry = g.clone();
        request.label_override = label_override.cloned();
        request.anchor_px = anchor_px;
        pass.requests.push(request);
    }
}

/// One feature's label from `label`'s constants and the row's `values`, its
/// layer and geometry left empty; `None` without text.
fn resolve(
    label: &mut LabelLayer,
    feature: FeatureRef,
    values: &[Option<SlotValue>],
    edit: Option<&LabelOverride>,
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
    let (mut halo_color, mut halo_width) = match &symbol.halo {
        Some(h) => (
            h.color.constant().copied().unwrap_or(DEFAULT_HALO_COLOR),
            constant_or(&h.width, LabelHalo::DEFAULT_WIDTH),
        ),
        None => (DEFAULT_HALO_COLOR, 0.0),
    };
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
            (Property::LabelHaloColor, Some(SlotValue::Text(s))) => match Color::from_hex(s) {
                Ok(c) => {
                    halo_color = c;
                    true
                }
                Err(_) => false,
            },
            (Property::LabelHaloWidth, Some(SlotValue::Number(n)))
                if n.is_finite() && *n >= 0.0 =>
            {
                halo_width = *n;
                true
            }
            _ => false,
        };
        if !usable {
            let (count, example) = &mut label.invalid[k];
            if *count == 0 {
                *example = example_value(value);
            }
            *count += 1;
        }
    }
    // A source refresh can leave every preferred name blank. An editor's
    // deliberate text or hide still belongs to this feature.
    let text = edit
        .and_then(|e| e.text.clone())
        .or(text)
        .filter(|t| !t.trim().is_empty())
        .or_else(|| edit.filter(|e| e.hidden).map(|_| String::new()))?;
    // No halo, or one of no width, draws none.
    let halo = (symbol.halo.is_some() && halo_width > 0.0).then_some(Halo {
        color: halo_color,
        width: halo_width as f32,
    });
    Some(LabelRequest {
        class: label.class,
        shield: symbol.shield,
        suppress_duplicates: symbol.suppress_duplicates,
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
        label_override: None,
        anchor_px: None,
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

    /// A layer as the pass sees it: only its id, name, opacity and blend
    /// mode matter, so an empty group does.
    fn named_layer(name: &str) -> Layer {
        Layer::group(name, Vec::new())
    }

    fn stroked(points: &[[f32; 2]], width: f32, feature: FeatureRef) -> Item {
        Item::Path(PathItem {
            path: Path::polyline(points),
            fill: None,
            stroke: Some(Stroke::new(Color::BLACK, width)),
            feature: Some(feature),
        })
    }

    /// The obstacles `pass` finds in `items`, in a 400 × 200 view.
    fn obstacles_in(pass: &LabelPass, items: Vec<Item>) -> Vec<Obstacle> {
        let mut root = Group::named("map");
        root.items = items;
        let index = pass
            .layers
            .iter()
            .enumerate()
            .map(|(i, l)| (l.id, i))
            .collect();
        let (mut obstacles, mut markers) = (Vec::new(), HashMap::new());
        let view = [0.0, 0.0, 400.0, 200.0];
        pass.collect_obstacles(&root, &index, &view, None, &mut obstacles, &mut markers);
        obstacles
    }

    /// Only what reaches into the view is cut into obstacles: a stroke
    /// millions of points long (a coastline at street scale) gives the
    /// boxes of the part of it in view, and none at all when it is out of
    /// view, however long it is.
    #[test]
    fn obstacles_are_cut_only_in_the_view() {
        let layer = named_layer("coast");
        let mut pass = LabelPass::default();
        pass.layer(&layer, LabelObstacle::Full);
        let coast = FeatureRef {
            layer: layer.id,
            feature_id: 1,
        };
        let long = |y: f32| stroked(&[[-1e7, y], [1e7, y]], 4.0, coast);

        assert!(obstacles_in(&pass, vec![long(-50.0)]).is_empty());
        assert!(obstacles_in(&pass, vec![long(260.0)]).is_empty());

        // Across the view: about 404 px (the view grown by the 2 px half
        // stroke on either side) in 8 px pieces.
        let across = obstacles_in(&pass, vec![long(100.0)]);
        assert!((50..=53).contains(&across.len()), "{}", across.len());
        for o in &across {
            assert!(o.bbox[0] >= -5.0 && o.bbox[2] <= 405.0, "{:?}", o.bbox);
            assert_eq!([o.bbox[1], o.bbox[3]], [98.0, 102.0]);
            assert_eq!(o.layer, Some(0));
        }
        // A stroke just out of view whose width reaches into it still blocks.
        assert!(!obstacles_in(&pass, vec![long(-1.0)]).is_empty());
        // A closed ring around the view gives nothing either.
        let ring = Item::Path(PathItem {
            path: Path::polygon(&[[-1e6, -1e6], [1e6, -1e6], [1e6, 1e6], [-1e6, 1e6]]),
            fill: None,
            stroke: Some(Stroke::new(Color::BLACK, 1.0)),
            feature: Some(coast),
        });
        assert!(obstacles_in(&pass, vec![ring]).is_empty());

        // Markers out of view are no obstacles; those in view are.
        let mut pass = LabelPass::default();
        let dots = named_layer("dots");
        pass.layer(&dots, LabelObstacle::Off);
        let mut dot = |id: i64, at: [f32; 2]| {
            let feature = FeatureRef {
                layer: dots.id,
                feature_id: id,
            };
            pass.points.insert(feature);
            stroked(&[at, [at[0] + 4.0, at[1] + 4.0]], 1.0, feature)
        };
        let items = vec![dot(1, [-500.0, 20.0]), dot(2, [100.0, 20.0])];
        let markers = obstacles_in(&pass, items);
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].bbox, [99.5, 19.5, 104.5, 24.5]);
        assert_eq!(markers[0].layer, None);
    }

    fn filled(rings: &[&[[f32; 2]]], stroke: Option<f32>, feature: FeatureRef) -> Item {
        let mut path = Path::new();
        for ring in rings {
            path.add_ring(ring);
        }
        path.fill_rule = carto_core::display_list::FillRule::EvenOdd;
        Item::Path(PathItem {
            path,
            fill: Some(Color::rgb(0x90, 0xca, 0xf9).into()),
            stroke: stroke.map(|w| Stroke::new(Color::BLACK, w)),
            feature: Some(feature),
        })
    }

    fn inside(p: [f32; 2], obstacles: &[Obstacle]) -> bool {
        obstacles.iter().any(|o| {
            let b = o.bbox;
            p[0] > b[0] && p[0] < b[2] && p[1] > b[1] && p[1] < b[3]
        })
    }

    /// A filled polygon of an obstacle layer blocks over its interior,
    /// holes left free, clipped to the view; `"outline"` blocks only along
    /// its edges, as before #106.
    #[test]
    fn filled_obstacles_block_their_interior_unless_outline_only() {
        let lake = named_layer("lakes");
        let feature = FeatureRef {
            layer: lake.id,
            feature_id: 7,
        };
        // A 100 × 80 lake with a 20 × 20 island, reaching out of the view
        // on the left.
        let shore: &[[f32; 2]] = &[[-50.0, 50.0], [50.0, 50.0], [50.0, 130.0], [-50.0, 130.0]];
        let island: &[[f32; 2]] = &[[10.0, 80.0], [30.0, 80.0], [30.0, 100.0], [10.0, 100.0]];
        let item = || filled(&[shore, island], Some(1.0), feature);

        let mut full = LabelPass::default();
        full.layer(&lake, LabelObstacle::Full);
        let obstacles = obstacles_in(&full, vec![item()]);
        assert!(inside([1.0, 60.0], &obstacles), "the lake's interior");
        assert!(inside([45.0, 120.0], &obstacles));
        assert!(!inside([20.0, 90.0], &obstacles), "the island is free");
        assert!(!inside([80.0, 90.0], &obstacles), "beyond the shore");
        // Nothing left of the view: the fill is clipped to it, its outline
        // to the view grown by half the stroke (then grown by that again).
        assert!(obstacles.iter().all(|o| o.bbox[0] >= -1.0), "{obstacles:?}");
        assert!(
            obstacles
                .iter()
                .any(|o| o.bbox[0] == 0.0 && o.bbox[2] == 50.0)
        );
        assert!(obstacles.iter().all(|o| o.layer == Some(0)));

        let mut outline = LabelPass::default();
        outline.layer(&lake, LabelObstacle::Outline);
        let edges = obstacles_in(&outline, vec![item()]);
        assert!(!inside([1.0, 60.0], &edges) && !inside([45.0, 120.0], &edges));
        assert!(inside([50.0, 90.0], &edges), "the shore still blocks");
        assert!(inside([20.0, 80.0], &edges), "and the island's");

        // Unstroked, the fill covers its edges by itself.
        let bare = obstacles_in(&full, vec![filled(&[shore, island], None, feature)]);
        assert!(inside([1.0, 60.0], &bare) && inside([49.9, 93.0], &bare));
        assert!(!inside([20.0, 90.0], &bare) && !inside([50.5, 93.0], &bare));

        // A filled marker is a marker: one box, no bands.
        let mut points = LabelPass::default();
        points.layer(&lake, LabelObstacle::Full);
        points.points.insert(feature);
        let marker = obstacles_in(&points, vec![item()]);
        assert_eq!(marker[0].bbox, [-50.5, 49.5, 50.5, 130.5]);
        assert_eq!(marker[0].layer, None);
        assert!(marker[1..].iter().all(|o| o.layer == Some(0)));
        assert!(!inside([1.0, 65.0], &marker[1..]), "only its outline");
    }

    /// Leader lines take the placement's colour and width, else the text's
    /// colour, 0.75 pt wide.
    #[test]
    fn leaders_take_their_style_from_the_placement() {
        let mut r = request(0, "Linz", [0.0, 0.0]);
        r.color = Color::rgb(0x22, 0x22, 0x22);
        assert_eq!(r.leader_stroke(), Stroke::new(r.color, 0.75));
        r.placement = Some(Placement::point());
        assert_eq!(r.leader_stroke(), Stroke::new(r.color, 0.75));
        r.placement = Some(Placement::Point {
            offset: 2.0,
            leader: Some(20.0),
            leader_color: Some(Color::rgb(0x90, 0xa4, 0xae)),
            leader_width: 1.5,
        });
        assert_eq!(
            r.leader_stroke(),
            Stroke::new(Color::rgb(0x90, 0xa4, 0xae), 1.5)
        );
    }

    /// The halo's colour and width come from the style's SQL per feature,
    /// with the defaults (white, 1 pt) and a count of the feature for an
    /// unusable value; a halo of no width is none.
    #[test]
    fn halos_resolve_from_sql() {
        let mut symbol = LabelSymbol::new(Expr::Constant("Graz".into()));
        symbol.halo = Some(LabelHalo {
            color: Expr::Sql { sql: "c".into() },
            width: Expr::Sql { sql: "w".into() },
        });
        let slots = [
            Slot {
                layer: 0,
                property: Property::LabelHaloColor,
                sql: "c".into(),
            },
            Slot {
                layer: 0,
                property: Property::LabelHaloWidth,
                sql: "w".into(),
            },
        ];
        let mut label = LabelLayer {
            class: [0, 0],
            symbol: &symbol,
            slots: slots.iter().enumerate().collect(),
            invalid: vec![(0, String::new()); 2],
        };
        let feature = FeatureRef {
            layer: LayerId::new(),
            feature_id: 1,
        };
        let mut halo = |values: [Option<SlotValue>; 2]| {
            resolve(&mut label, feature, &values, None)
                .expect("a label")
                .halo
        };
        let yellow = Color::rgb(0xff, 0xeb, 0x3b);
        assert_eq!(
            halo([
                Some(SlotValue::Text("#ffeb3b".into())),
                Some(SlotValue::Number(2.5))
            ]),
            Some(Halo {
                color: yellow,
                width: 2.5
            })
        );
        assert_eq!(
            halo([Some(SlotValue::Text("yellow".into())), None]),
            Some(Halo {
                color: Color::WHITE,
                width: 1.0
            })
        );
        assert_eq!(
            halo([
                Some(SlotValue::Text("#000".into())),
                Some(SlotValue::Number(0.0))
            ]),
            None
        );
        assert_eq!(label.invalid[0], (1, "“yellow”".to_string()));
        assert_eq!(label.invalid[1], (1, "NULL".to_string()));
    }

    /// A layer's labels composite like the layer: its opacity times that of
    /// every group it is in, and its blend mode or else the innermost
    /// group's.
    #[test]
    fn labels_take_the_opacity_and_blend_of_their_layer_and_groups() {
        let mut pass = LabelPass::default();
        let mut outer = named_layer("outer");
        outer.opacity = 0.5;
        outer.blend = BlendMode::Multiply;
        let mut inner = named_layer("inner");
        inner.opacity = 0.5;
        let mut plain = named_layer("plain");
        plain.opacity = 0.8;
        let mut screen = named_layer("screen");
        screen.blend = BlendMode::Screen;

        pass.enter_group(&outer);
        pass.enter_group(&inner);
        let a = pass.layer(&plain, LabelObstacle::Off);
        let b = pass.layer(&screen, LabelObstacle::Off);
        pass.leave_group();
        pass.leave_group();
        let c = pass.layer(&plain, LabelObstacle::Off);
        let composite = |i: usize| (pass.layers[i].opacity, pass.layers[i].blend);
        assert_eq!(composite(a), (0.2, BlendMode::Multiply));
        assert_eq!(composite(b), (0.25, BlendMode::Screen));
        assert_eq!(composite(c), (0.8, BlendMode::Normal));
    }

    fn request(layer: usize, text: &str, at: [f32; 2]) -> LabelRequest {
        LabelRequest {
            class: [0, 0],
            shield: None,
            suppress_duplicates: false,
            layer,
            feature: FeatureRef {
                layer: LayerId::new(),
                feature_id: 0,
            },
            text: text.into(),
            size: 12.0,
            color: Color::BLACK,
            font: FontSpec::default(),
            halo: None,
            placement: None,
            priority: 0.0,
            geometry: LabelGeometry {
                points: vec![at],
                ..Default::default()
            },
            label_override: None,
            anchor_px: None,
        }
    }

    #[test]
    fn crowded_visitor_map_distinguishes_hides_duplicates_obstacles_and_clipping() {
        use carto_core::display_list::{LabelReason, LabelState};
        let roads = named_layer("Trails");
        let object = named_layer("Rock");
        let mut pass = LabelPass::default();
        pass.layer(&roads, LabelObstacle::Off);
        pass.layer(&object, LabelObstacle::Off);
        let named = |id, name, point| {
            let mut r = request(0, name, point);
            r.feature = FeatureRef {
                layer: roads.id,
                feature_id: id,
            };
            r.suppress_duplicates = true;
            r
        };
        let mut hidden = named(1, "Secret", [20., 30.]);
        hidden.label_override = Some(LabelOverride {
            hidden: true,
            ..Default::default()
        });
        let mut clipped = named(2, "出口", [395., 30.]);
        clipped.anchor_px = Some([399., 30.]);
        let duplicate = named(3, "Refugio", [125., 100.]);
        let mut hand = named(4, "Refugio", [125., 100.]);
        hand.label_override = Some(LabelOverride {
            position: Some([125., 100.]),
            ..Default::default()
        });
        hand.anchor_px = Some([125., 100.]);
        hand.shield = Some(LabelShield::Trail);
        let crowded = named(5, "Lac élevé", [310., 110.]);
        pass.required_names = ["secret", "出口", "Refugio", "LAC ÉLEVÉ", "Missing"]
            .map(str::to_owned)
            .to_vec();
        pass.requests = vec![hidden, clipped, duplicate, hand, crowded];
        let obstacle = FeatureRef {
            layer: object.id,
            feature_id: 8,
        };
        pass.points.insert(obstacle);
        let mut root = Group::named("map");
        root.push(filled(
            &[&[[205., 10.], [399., 10.], [399., 199.], [205., 199.]]],
            None,
            obstacle,
        ));
        let vp = Viewport {
            extent: carto_core::Bbox::new(0., 0., 400., 200.),
            width_px: 400,
            height_px: 200,
        };
        pass.finish(&mut root, &vp, None, &mut Vec::new());
        let d = root.label_diagnostics.unwrap();
        assert_eq!(
            (
                d.total,
                d.placed,
                d.clipped,
                d.unplaced,
                d.hidden,
                d.suppressed
            ),
            (5, 1, 1, 1, 1, 1)
        );
        let by_id = |id| d.decisions.iter().find(|r| r.feature_id == id).unwrap();
        assert_eq!(by_id(1).reason, LabelReason::HiddenByEditor);
        assert_eq!(by_id(2).state, LabelState::Clipped);
        assert_eq!(by_id(3).other_label.as_ref(), Some(&by_id(4).id));
        assert_eq!(by_id(4).reason, LabelReason::ManualPosition);
        assert_eq!(by_id(5).reason, LabelReason::Obstacle);
        assert!(by_id(5).obstacle_box.is_some());
        let q = &d.required_names;
        assert_eq!(q[0].examples[0].state, LabelState::Hidden);
        assert_eq!(q[1].examples[0].state, LabelState::Clipped);
        assert_eq!(q[2].count, 2);
        assert_eq!(q[2].examples[0].reason, LabelReason::DuplicateName);
        assert_eq!(q[2].examples[1].id, by_id(4).id);
        assert!(q[2].examples[1].pinned);
        assert!(q[2].examples[1].bounds.is_some());
        assert_eq!(q[3].examples[0].state, LabelState::Unplaced);
        assert_eq!(q[4].count, 0);
    }

    #[test]
    fn proof_finds_required_names_beyond_both_diagnostic_limits() {
        let layer = named_layer("Map");
        let mut pass = LabelPass::for_proof(vec![
            "Ninth".into(),
            "Lake".into(),
            format!("id:{}:299:0:0", layer.id),
        ]);
        pass.layer(&layer, LabelObstacle::Off);
        for i in (0..300).rev() {
            let mut r = request(0, if i == 8 { "Ninth" } else { "Lake" }, [0., 0.]);
            r.feature = FeatureRef {
                layer: layer.id,
                feature_id: i,
            };
            pass.requests.push(r);
        }
        let trace = DecisionTrace::start(&pass.requests);
        let d = diagnostics(&pass, trace, &[], &[], &[], &[], &[]);
        assert_eq!(d.unplaced, 300);
        assert_eq!(d.decisions.len(), 256);
        let q = &d.required_names;
        assert_eq!(q[0].examples[0].feature_id, 8);
        assert_eq!(q[1].count, 299);
        assert_eq!(q[1].examples.len(), 3);
        assert_eq!(q[1].examples[0].feature_id, 0);
        assert_eq!(q[2].examples[0].feature_id, 299);
    }

    #[test]
    fn duplicate_ownership_and_shield_limits_are_explicit() {
        let mut first = request(0, "A22", [50., 50.]);
        first.feature.feature_id = 91;
        first.suppress_duplicates = true;
        first.shield = Some(LabelShield::Road);
        let mut lower = first.clone();
        lower.feature.feature_id = 7;
        let mut large = first.clone();
        large.text = "É".repeat(129);
        let mut pass = LabelPass::default();
        pass.layer(&named_layer("Rows"), LabelObstacle::Off);
        pass.requests = vec![first, lower, large];
        let mut trace = DecisionTrace::start(&pass.requests);
        assert_eq!(trace[0].duplicate, Some(1));
        assert!(trace[1].duplicate.is_none());
        assert!(trace[2].extent(&pass.requests[2]).is_none());
        let d = diagnostics(&pass, trace, &[], &[], &[], &[], &[]);
        assert!(
            d.decisions
                .iter()
                .any(|r| r.reason == carto_core::display_list::LabelReason::ShieldLimit)
        );
    }

    #[test]
    fn placement_diagnostic_rows_and_names_are_bounded() {
        let mut pass = LabelPass::default();
        let layer = named_layer("Map");
        pass.layer(&layer, LabelObstacle::Off);
        for i in (0..300).rev() {
            let mut r = request(0, &"界".repeat(300), [50., 30.]);
            r.feature = FeatureRef {
                layer: layer.id,
                feature_id: i,
            };
            r.label_override = Some(LabelOverride {
                hidden: true,
                ..Default::default()
            });
            pass.requests.push(r);
        }
        let vp = Viewport {
            extent: carto_core::Bbox::new(0., 0., 400., 200.),
            width_px: 400,
            height_px: 200,
        };
        let mut root = Group::default();
        assert!(pass.finish(&mut root, &vp, None, &mut Vec::new()).is_none());
        let d = root.label_diagnostics.unwrap();
        assert_eq!(d.hidden, 300);
        assert!(d.truncated);
        assert_eq!(d.decisions.len(), 256);
        assert_eq!(d.decisions[255].feature_id, 255);
        assert_eq!(d.decisions[255].text.chars().count(), 128);
    }

    fn place(requests: Vec<LabelRequest>) -> (Vec<Item>, Vec<String>) {
        place_around(requests, &[])
    }

    /// Place `requests` (all of one layer, `cities`) in a 400 × 200 view
    /// with a marker over each of `markers`, which blocks every label: the
    /// items of the layer's labels group, and the warnings.
    fn place_around(requests: Vec<LabelRequest>, markers: &[[f32; 4]]) -> (Vec<Item>, Vec<String>) {
        let mut pass = LabelPass::default();
        let dots = named_layer("dots");
        pass.layer(&named_layer("cities"), LabelObstacle::Off);
        pass.layer(&dots, LabelObstacle::Off);
        pass.requests = requests;
        let mut root = Group::named("map");
        for (i, b) in markers.iter().enumerate() {
            let feature = FeatureRef {
                layer: dots.id,
                feature_id: i as i64,
            };
            pass.points.insert(feature);
            let ring = [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]];
            root.push(filled(&[&ring], None, feature));
        }
        let vp = Viewport {
            extent: carto_core::Bbox::new(0.0, 0.0, 400.0, 200.0),
            width_px: 400,
            height_px: 200,
        };
        let mut warnings = Vec::new();
        let items = match pass.finish(&mut root, &vp, None, &mut warnings) {
            Some(labels) => match labels.items.into_iter().next() {
                Some(Item::Group(g)) => g.items,
                other => panic!("a layer group, found {other:?}"),
            },
            None => Vec::new(),
        };
        (items, warnings)
    }

    fn texts(items: &[Item]) -> Vec<&TextItem> {
        items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    fn leaders(items: &[Item]) -> Vec<&PathItem> {
        items
            .iter()
            .filter_map(|i| match i {
                Item::Path(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    /// The box of straight text as drawn.
    fn drawn_box(t: &TextItem) -> [f32; 4] {
        let e = text::measure(t).expect("measurable text");
        [
            t.origin[0] + e[0],
            t.origin[1] + e[1],
            t.origin[0] + e[2],
            t.origin[1] + e[3],
        ]
    }

    fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
        a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
    }

    fn with_override(
        mut r: LabelRequest,
        o: LabelOverride,
        anchor: Option<[f32; 2]>,
    ) -> LabelRequest {
        r.feature.feature_id = 7;
        r.label_override = Some(o);
        r.anchor_px = anchor;
        r
    }

    /// A label under a marker that covers the view finds no room and is
    /// dropped with a warning; fixed by hand, it draws exactly there,
    /// names its feature, and warns of nothing.
    #[test]
    fn a_fixed_label_draws_where_the_automatic_pass_dropped_it() {
        let marker = [[0.0, 0.0, 400.0, 200.0]];
        let edge = request(0, "Vladivostok", [300.0, 150.0]);
        let (items, warnings) = place_around(vec![edge.clone()], &marker);
        assert!(texts(&items).is_empty());
        assert_eq!(warnings.len(), 1, "{warnings:?}");

        let moved = LabelOverride {
            position: Some([0.0, 0.0]),
            ..Default::default()
        };
        let fixed = with_override(edge, moved, Some([200.0, 100.0]));
        let (items, warnings) = place_around(vec![fixed], &marker);
        assert!(warnings.is_empty(), "{warnings:?}");
        let [t] = texts(&items)[..] else {
            panic!("one label: {items:?}");
        };
        assert_eq!(
            (t.text.as_str(), t.origin, t.path.as_ref()),
            ("Vladivostok", [200.0, 100.0], None)
        );
        assert_eq!(t.feature.map(|f| f.feature_id), Some(7));
        // Near its point (within the text's height of it): no leader.
        let near = |at: [f32; 2]| {
            let r = request(0, "Vladivostok", [205.0, 104.0]);
            let o = LabelOverride {
                position: Some([0.0, 0.0]),
                ..Default::default()
            };
            place(vec![with_override(r, o, Some(at))]).0
        };
        assert!(leaders(&near([200.0, 100.0])).is_empty());
        let far = near([100.0, 40.0]);
        let [leader] = leaders(&far)[..] else {
            panic!("a leader: {far:?}");
        };
        // From the point to the label's box, not into the text.
        let ends: Vec<[f32; 2]> = polylines(&leader.path).concat();
        assert_eq!(ends[0], [205.0, 104.0]);
        let label = drawn_box(texts(&far)[0]);
        let end = ends[1];
        assert!(
            (end[0] - label[2]).abs() < 0.01 || (end[1] - label[3]).abs() < 0.01,
            "{end:?} on the edge of {label:?}"
        );
        assert_eq!(leader.feature.map(|f| f.feature_id), Some(7));
    }

    /// An automatic label keeps clear of a fixed one: placed alone it would
    /// sit where the fixed label goes, so with it there it moves.
    #[test]
    fn automatic_labels_keep_clear_of_fixed_ones() {
        let auto = request(0, "Linz", [200.0, 100.0]);
        let (alone, _) = place(vec![auto.clone()]);
        let first_choice = drawn_box(texts(&alone)[0]);

        let fixed = with_override(
            request(0, "Upper Austria", [300.0, 150.0]),
            LabelOverride {
                position: Some([0.0, 0.0]),
                ..Default::default()
            },
            Some([
                (first_choice[0] + first_choice[2]) / 2.0,
                first_choice[3] - 3.0,
            ]),
        );
        let (items, _) = place(vec![auto, fixed]);
        let texts = texts(&items);
        let fixed_box = drawn_box(texts.iter().find(|t| t.text == "Upper Austria").unwrap());
        assert!(
            overlaps(first_choice, fixed_box),
            "the test puts it in the way"
        );
        if let Some(linz) = texts.iter().find(|t| t.text == "Linz") {
            assert!(!overlaps(drawn_box(linz), fixed_box), "Linz moved");
        }
    }

    /// Hidden: no label and no warning, even where it would find no room.
    /// Text: replaces the style's.
    #[test]
    fn hidden_labels_vanish_and_text_replaces() {
        let hide = LabelOverride {
            hidden: true,
            ..Default::default()
        };
        let edge = request(0, "Vladivostok", [300.0, 150.0]);
        let marker = [[0.0, 0.0, 400.0, 200.0]];
        let (items, warnings) =
            place_around(vec![with_override(edge, hide.clone(), None)], &marker);
        assert!(
            items.is_empty() && warnings.is_empty(),
            "{items:?} {warnings:?}"
        );
        let fixed_and_hidden = LabelOverride {
            position: Some([0.0, 0.0]),
            ..hide
        };
        let r = request(0, "Linz", [200.0, 100.0]);
        let (items, _) = place(vec![with_override(
            r.clone(),
            fixed_and_hidden,
            Some([50.0, 50.0]),
        )]);
        assert!(items.is_empty());

        let reworded = LabelOverride {
            text: Some("Linz an der Donau".into()),
            ..Default::default()
        };
        let (items, _) = place(vec![with_override(r, reworded, None)]);
        assert_eq!(texts(&items)[0].text, "Linz an der Donau");
    }

    /// A rotation turns the text about its anchor: a two-point path at the
    /// angle through the anchor, and boxes that cover the turned text.
    #[test]
    fn rotation_turns_text_onto_a_path_at_the_angle() {
        let turn = LabelOverride {
            rotation_deg: Some(30.0),
            ..Default::default()
        };
        let r = request(0, "Danube Delta", [200.0, 100.0]);
        let (items, warnings) = place(vec![with_override(r.clone(), turn.clone(), None)]);
        assert!(warnings.is_empty(), "{warnings:?}");
        let t = texts(&items)[0];
        let path = polylines(t.path.as_ref().expect("text on a path")).concat();
        let [a, b] = path[..] else {
            panic!("two points: {path:?}");
        };
        let angle = (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees();
        assert!((angle - 30.0).abs() < 1e-3, "{angle}");
        // The anchor, `origin[0]` along the path, is the middle of it.
        let reach = (b[0] - a[0]).hypot(b[1] - a[1]) / 2.0;
        assert!(
            (t.origin[0] - reach).abs() < 1e-3 && t.origin[1] == 0.0,
            "{t:?}"
        );

        // Fixed and turned: the path runs through the fixed anchor.
        let fixed = LabelOverride {
            position: Some([0.0, 0.0]),
            ..turn
        };
        let (items, _) = place(vec![with_override(r.clone(), fixed, Some([150.0, 120.0]))]);
        let path = polylines(texts(&items)[0].path.as_ref().unwrap()).concat();
        let mid = [
            (path[0][0] + path[1][0]) / 2.0,
            (path[0][1] + path[1][1]) / 2.0,
        ];
        assert!(
            (mid[0] - 150.0).abs() < 1e-3 && (mid[1] - 120.0).abs() < 1e-3,
            "{mid:?}"
        );

        // The boxes of turned text: several along the baseline, together
        // taller than the straight text and covering both of its ends.
        let extent = extent_of(&r).unwrap();
        let straight = turned(extent, [0.0, 0.0], 0.0);
        assert_eq!(straight.boxes, [extent]);
        let p = turned(extent, [0.0, 0.0], 30.0);
        assert!(p.boxes.len() > 1);
        let all = p.bbox();
        assert!(all[3] - all[1] > 2.0 * (extent[3] - extent[1]), "{all:?}");
        let (sin, cos) = 30f32.to_radians().sin_cos();
        for x in [extent[0] + 0.5, extent[2] - 0.5] {
            let end = [x * cos, x * sin];
            assert!(
                p.boxes
                    .iter()
                    .any(|b| b[0] <= end[0] && end[0] <= b[2] && b[1] <= end[1] && end[1] <= b[3]),
                "{end:?} in {:?}",
                p.boxes
            );
        }
    }

    /// The leader rule for polygons: none from inside the polygon (or
    /// within the text's height of its edge), one from its nearest edge
    /// otherwise; none out of a hole's middle only when near enough.
    #[test]
    fn leaders_join_fixed_labels_off_their_polygon() {
        let square = vec![vec![
            [100.0, 50.0],
            [200.0, 50.0],
            [200.0, 150.0],
            [100.0, 150.0],
        ]];
        let g = LabelGeometry {
            polygons: vec![square],
            ..Default::default()
        };
        let extent = [-20.0, -10.0, 20.0, 3.0];
        assert_eq!(
            fixed_leader(&g, extent, [150.0, 100.0], 0.0),
            None,
            "inside"
        );
        assert_eq!(
            fixed_leader(&g, extent, [210.0, 100.0], 0.0),
            None,
            "near its edge"
        );
        let [from, to] = fixed_leader(&g, extent, [300.0, 100.0], 0.0).expect("far off it");
        assert_eq!(from, [200.0, 100.0]);
        assert_eq!(to, [280.0, 100.0], "at the label box's left edge");
        // Turned a quarter: the box's left edge is now its top.
        let [_, to] = fixed_leader(&g, extent, [150.0, 300.0], 90.0).unwrap();
        assert!(
            (to[0] - 150.0).abs() < 1e-3 && (to[1] - 280.0).abs() < 1e-3,
            "{to:?}"
        );
        // Lines and points.
        let line = LabelGeometry {
            lines: vec![vec![[0.0, 0.0], [100.0, 0.0]]],
            ..Default::default()
        };
        assert_eq!(fixed_leader(&line, extent, [50.0, 5.0], 0.0), None);
        let [from, _] = fixed_leader(&line, extent, [50.0, 100.0], 0.0).unwrap();
        assert_eq!(from, [50.0, 0.0]);
        let point = LabelGeometry {
            points: vec![[10.0, 10.0]],
            ..Default::default()
        };
        assert!(fixed_leader(&point, extent, [10.0, 100.0], 0.0).is_some());
        assert_eq!(
            fixed_leader(&LabelGeometry::default(), extent, [0.0, 0.0], 0.0),
            None
        );
    }

    /// The placed labels come in one group per layer, in layer order,
    /// carrying the layer's name, an id of its own and the layer's
    /// opacity and blend mode; a layer with no placed label has no group.
    #[test]
    fn placed_labels_are_grouped_by_layer() {
        let mut pass = LabelPass::default();
        let mut cities = named_layer("cities");
        cities.opacity = 0.5;
        cities.blend = BlendMode::Multiply;
        let rivers = named_layer("rivers");
        let empty = named_layer("empty");
        let (c, r) = (
            pass.layer(&cities, LabelObstacle::Off),
            pass.layer(&rivers, LabelObstacle::Off),
        );
        pass.layer(&empty, LabelObstacle::Off);
        pass.requests = vec![
            request(r, "Danube", [100.0, 100.0]),
            request(c, "Vienna", [300.0, 100.0]),
            request(c, "Graz", [300.0, 160.0]),
        ];
        let vp = Viewport {
            extent: carto_core::Bbox::new(0.0, 0.0, 400.0, 200.0),
            width_px: 400,
            height_px: 200,
        };
        let mut warnings = Vec::new();
        let labels = pass
            .finish(&mut Group::named("map"), &vp, None, &mut warnings)
            .expect("labels placed");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(labels.name.as_deref(), Some("labels"));
        let groups: Vec<(&Group, Vec<&str>)> = labels
            .items
            .iter()
            .map(|item| {
                let Item::Group(g) = item else {
                    panic!("a group per layer, found {item:?}");
                };
                let texts = g
                    .items
                    .iter()
                    .map(|i| match i {
                        Item::Text(t) => t.text.as_str(),
                        other => panic!("only texts here, found {other:?}"),
                    })
                    .collect();
                (g, texts)
            })
            .collect();
        assert_eq!(groups.len(), 2, "none for the empty layer");
        let (g, texts) = &groups[0];
        assert_eq!(texts, &["Vienna", "Graz"]);
        assert_eq!(g.name.as_deref(), Some("cities"));
        assert_eq!(g.id, Some(format!("{}-labels", cities.id)));
        assert_eq!((g.opacity, g.blend), (0.5, BlendMode::Multiply));
        let (g, texts) = &groups[1];
        assert_eq!(texts, &["Danube"]);
        assert_eq!(g.name.as_deref(), Some("rivers"));
        assert_eq!((g.opacity, g.blend), (1.0, BlendMode::Normal));
    }
}
