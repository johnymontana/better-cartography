//! Targeting and transforming page artwork (#846): hit-test a page point,
//! move, scale, rotate, reflect or set the transform of nodes, align and
//! distribute them, and change their stacking order. One engine model for
//! the canvas, the CLI (`carto art hit|move|scale|rotate|reflect|transform|
//! align|order`), the FFI (`Engine.art_hit`, `art_transform`, `art_align`,
//! `art_order`) and the `art.hit.query`, `art.transform.apply`,
//! `art.align.apply` and `art.order.set` rows.
//!
//! Every edit of several nodes is one undo step ("Rotate artwork"), and any
//! missing or locked id refuses the whole edit without a change. Transforms
//! follow ADR 0015 (`carto_core::art::transform`): an edit `X` about a page
//! point `p` makes a node's transform `T(p) · X · T(−p) · M`; without an
//! origin, `p` is the centre of the selection's bounds (the union of the
//! nodes' records' `bounds_pt`: exact page bounds, strokes excluded, and a
//! text's shaped glyph box). Hit tests go through each
//! node's inverse transform and resolve stable [`ArtId`]s
//! (`carto_core::art::hit`).
//!
//! Inside groups (#855) every op is still in page space: a nested node's
//! new page transform is the op applied to its old one (`parent · node`),
//! and its own becomes `parent⁻¹ · that`, so it moves on the page exactly
//! as a top-level node would. A node in a locked group is locked.

use carto_core::art::hit::ArtHit;
use carto_core::art::transform::{
    self, Affine, ReflectAxis, about, compose, invert, reflection, rotation, scaling, translation,
};
use carto_core::art::{
    Appearance, ArtError, ArtField, ArtId, ArtKind, ArtNode, IDENTITY, PageId, Subpath,
};
use carto_core::command::{ArtOrder, ArtPatch, ReorderArt, SetArt, SetArtAppearance};
use serde::{Deserialize, Serialize};

use crate::art::{
    check_shaped_reach, path_text_motion_only, path_text_motion_refusal, shaped_bounds_in,
};
use crate::{ArtRecord, Session, SessionError, ValidationProblem};

/// The nodes a page point hits, topmost first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ArtHits {
    pub hits: Vec<ArtHit>,
}

/// One transform of [`TransformRequest`], in page points and degrees
/// (positive clockwise, y down).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TransformOp {
    /// Move by `dx_pt` across and `dy_pt` down the page.
    Move { dx_pt: f64, dy_pt: f64 },
    /// Scale by `sx` across and `sy` down, in page axes; a negative factor
    /// reflects, zero is refused (the transform would be singular). With
    /// `keep_stroke_width` every stroke slot keeps its width and dash on
    /// the page: a uniform scale divides each slot's width and dash
    /// lengths, a non-uniform one bakes the
    /// scale into the geometry of a node whose axes are along the page's
    /// (a rectangle's size, a path's nodes); a rotated or sheared node
    /// refuses it. A map frame's box is resized instead (its transform
    /// stays rigid, ADR 0015), with or without `keep_stroke_width`, and a
    /// negative factor is refused for it; a turned frame (#895) resizes
    /// along its own sides, so a scale that would shear it is refused.
    Scale {
        sx: f64,
        sy: f64,
        #[serde(default)]
        keep_stroke_width: bool,
    },
    /// Rotate by `angle_deg`, positive clockwise on the page.
    Rotate { angle_deg: f64 },
    /// Mirror across the horizontal or vertical line through the origin.
    Reflect { axis: ReflectAxis },
    /// Replace each node's transform with `[a, b, c, d, e, f]`.
    Set { transform: [f64; 6] },
}

impl TransformOp {
    fn label(&self) -> &'static str {
        match self {
            TransformOp::Move { .. } => "Move artwork",
            TransformOp::Scale { .. } => "Scale artwork",
            TransformOp::Rotate { .. } => "Rotate artwork",
            TransformOp::Reflect { .. } => "Reflect artwork",
            TransformOp::Set { .. } => "Transform artwork",
        }
    }
}

/// A transform of one page's nodes about one origin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransformRequest {
    /// The nodes, all on one page; a repeated id counts once.
    pub art_ids: Vec<String>,
    pub op: TransformOp,
    /// `[x, y]` on the page that a scale, rotation or reflection keeps in
    /// place; the centre of the nodes' bounds when absent. A move or a set
    /// takes none.
    #[serde(default)]
    pub origin_pt: Option<[f64; 2]>,
}

/// Which edge or centre line [`AlignRequest`] lines up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlignEdge {
    Left,
    /// The vertical centre line.
    Center,
    Right,
    Top,
    /// The horizontal centre line.
    Middle,
    Bottom,
}

impl AlignEdge {
    pub const ALL: [AlignEdge; 6] = [
        AlignEdge::Left,
        AlignEdge::Center,
        AlignEdge::Right,
        AlignEdge::Top,
        AlignEdge::Middle,
        AlignEdge::Bottom,
    ];

    /// Whether the edge is a vertical line (moves go across).
    fn across(self) -> bool {
        matches!(self, AlignEdge::Left | AlignEdge::Center | AlignEdge::Right)
    }

    /// The edge's coordinate in `[min_x, min_y, max_x, max_y]` bounds.
    fn of(self, b: &[f64; 4]) -> f64 {
        match self {
            AlignEdge::Left => b[0],
            AlignEdge::Center => (b[0] + b[2]) / 2.0,
            AlignEdge::Right => b[2],
            AlignEdge::Top => b[1],
            AlignEdge::Middle => (b[1] + b[3]) / 2.0,
            AlignEdge::Bottom => b[3],
        }
    }
}

/// What [`AlignRequest`] aligns to.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AlignTo {
    /// The union of the nodes' bounds.
    #[default]
    Selection,
    /// The page's trim box inside its margins.
    Margins,
    /// The page's trim box.
    Page,
}

/// Align or distribute one page's nodes by their records' `bounds_pt`
/// (exact page bounds, strokes excluded; a text's shaped glyph box),
/// moving each without turning or scaling it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlignRequest {
    /// The nodes, all on one page; a repeated id counts once.
    pub art_ids: Vec<String>,
    pub edge: AlignEdge,
    #[serde(default)]
    pub to: AlignTo,
    /// Space the nodes' `edge` coordinates evenly instead of lining them
    /// up; needs at least three nodes. To the selection, the outermost two
    /// stay; to the margins or the page, they move to touch its sides.
    #[serde(default)]
    pub distribute: bool,
}

/// The `$defs` of `schemas/art-select.schema.json`.
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct ArtSelectSchemas {
    snap_request: crate::SnapRequest,
    snap_result: crate::SnapResult,
    guide_edit: crate::GuideEdit,
    art_hits: ArtHits,
    transform_request: TransformRequest,
    align_request: AlignRequest,
    art_order: ArtOrder,
}

/// `schemas/art-select.schema.json`: the draft 2020-12 JSON Schema whose
/// `$defs` hold the hit-test, transform, align and stacking-order shapes
/// of the `art.hit.query`, `art.transform.apply`, `art.align.apply` and
/// `art.order.set` rows, the CLI's `--json` and the FFI's JSON strings:
/// `ArtHits`, `ArtHit`, `HitPart`, `TransformRequest`, `TransformOp`,
/// `ReflectAxis`, `AlignRequest`, `AlignEdge`, `AlignTo` and `ArtOrder`.
pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<ArtSelectSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

fn range(path: &str, message: impl Into<String>) -> SessionError {
    problem(path, "range", message)
}

/// The union of `[min_x, min_y, max_x, max_y]` bounds.
fn union(bounds: impl IntoIterator<Item = [f64; 4]>) -> [f64; 4] {
    bounds.into_iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |u, b| {
            [
                u[0].min(b[0]),
                u[1].min(b[1]),
                u[2].max(b[2]),
                u[3].max(b[3]),
            ]
        },
    )
}

/// `t` with its translation dropped: its linear part.
fn linear(t: &Affine) -> Affine {
    [t[0], t[1], t[2], t[3], 0.0, 0.0]
}

/// One node's part of an edit: the patch [`SetArt`] applies and, when the
/// edit rescales its stroke slots, the appearance [`SetArtAppearance`]
/// gives it next, in the same undo step.
type NodeEdit = (ArtId, ArtPatch, Option<Appearance>);

/// The edit a [`TransformOp`] makes to node `node` about `origin`: the
/// patch [`SetArt`] applies and, for a uniform scale that keeps stroke
/// widths, the node's appearance with every stroke slot rescaled.
fn transform_patch(
    node: &ArtNode,
    op: &TransformOp,
    origin: [f64; 2],
) -> Result<(ArtPatch, Option<Appearance>), SessionError> {
    let m = node.transform;
    let edit = |x: &Affine| compose(&about(origin, x), &m);
    let transform = match op {
        TransformOp::Move { dx_pt, dy_pt } => transform::translate(&m, *dx_pt, *dy_pt),
        TransformOp::Rotate { angle_deg } => edit(&rotation(*angle_deg)),
        TransformOp::Reflect { axis } => edit(&reflection(*axis)),
        TransformOp::Set { transform } => *transform,
        // A map frame's transform stays rigid (ADR 0015): a scale resizes
        // its box, whatever its stroke and `keep_stroke_width`.
        TransformOp::Scale { sx, sy, .. } if is_rigid_frame(node) => {
            return Ok((frame_resize(node, *sx, *sy, origin)?, None));
        }
        TransformOp::Scale {
            sx,
            sy,
            keep_stroke_width,
        } => {
            let scaled = edit(&scaling(*sx, *sy));
            // Every stroke slot counts, not just the first: a cased line's
            // casing and core keep their widths together (#866).
            if *keep_stroke_width && node.appearance.has_scalable_stroke() {
                return keep_stroke(node, *sx, *sy, origin, scaled);
            }
            scaled
        }
    };
    Ok((
        ArtPatch {
            transform: Some(transform),
            ..ArtPatch::default()
        },
        None,
    ))
}

/// Whether `node` is a map frame whose transform is rigid, a rotation and
/// a translation, as every valid frame's is (ADR 0015, #895).
fn is_rigid_frame(node: &ArtNode) -> bool {
    let [a, b, c, d, ..] = node.transform;
    matches!(node.kind, ArtKind::Frame { .. })
        && (a - d).abs() <= 1e-9
        && (b + c).abs() <= 1e-9
        && (a * a + b * b - 1.0).abs() <= 1e-9
}

/// A scale by `sx`, `sy` about `origin` of a map frame (#844): the box
/// becomes `sx·w` × `sy·h` (in its own axes `K = L⁻¹ · S · L`, so a box
/// turned a quarter swaps them, #895), its top-left corner `origin + S·(t
/// − origin)`, and its transform keeps its rotation, exactly a translation
/// for an unturned box, so its map keeps its own scale and its stroke its
/// width. A negative factor would reflect the map, and a scale that would
/// shear a turned box is not a resize: both are refused.
fn frame_resize(
    node: &ArtNode,
    sx: f64,
    sy: f64,
    origin: [f64; 2],
) -> Result<ArtPatch, SessionError> {
    let ArtKind::Frame { w, h, .. } = node.kind else {
        return Err(range("/op", "not a map frame"));
    };
    for (path, v) in [("/op/sx", sx), ("/op/sy", sy)] {
        if v < 0.0 {
            return Err(range(
                path,
                format!(
                    "map frame “{}” cannot be reflected (ADR 0015); scale it by a positive \
                     factor",
                    node.name
                ),
            ));
        }
    }
    let l = linear(&node.transform);
    let inverse = invert(&l).ok_or_else(|| range("/op", "the frame's transform is singular"))?;
    let k = compose(&compose(&inverse, &scaling(sx, sy)), &l);
    let (kx, ky) = (k[0], k[3]);
    if k[1].abs() > 1e-9 * kx.abs().max(ky.abs()) || k[2].abs() > 1e-9 * kx.abs().max(ky.abs()) {
        return Err(range(
            "/op",
            format!(
                "map frame “{}” is turned, so it resizes along its own sides only; scale it \
                 uniformly",
                node.name
            ),
        ));
    }
    let [a, b, c, d, e, f] = node.transform;
    let at = [
        origin[0] + sx * (e - origin[0]),
        origin[1] + sy * (f - origin[1]),
    ];
    Ok(ArtPatch {
        transform: Some([a, b, c, d, at[0], at[1]]),
        size_pt: Some([w * kx.abs(), h * ky.abs()]),
        ..ArtPatch::default()
    })
}

/// A scale by `sx`, `sy` about `origin` that keeps every stroke slot's
/// width and dash as long on the page (ADR 0015: "a resize that keeps
/// stroke widths bakes the scale into geometry"). `scaled` is the plain
/// scaled transform.
fn keep_stroke(
    node: &ArtNode,
    sx: f64,
    sy: f64,
    origin: [f64; 2],
    scaled: Affine,
) -> Result<(ArtPatch, Option<Appearance>), SessionError> {
    if sx.abs() == sy.abs() {
        // A page length is its stored length · sqrt(|det|); a uniform scale
        // multiplies it by |s|, so every slot's width and dash is divided
        // by |s|.
        return Ok((
            ArtPatch {
                transform: Some(scaled),
                ..ArtPatch::default()
            },
            Some(node.appearance.with_strokes_scaled(1.0 / sx.abs())),
        ));
    }
    // The same scale in the node's own axes, K = L⁻¹ · S · L: a scale there
    // only when the node's axes lie along the page's.
    let l = linear(&node.transform);
    let inverse = invert(&l).ok_or_else(|| range("/op", "the node's transform is singular"))?;
    let k = compose(&compose(&inverse, &scaling(sx, sy)), &l);
    let (kx, ky) = (k[0], k[3]);
    let size = kx.abs().max(ky.abs());
    if k[1].abs() > 1e-9 * size || k[2].abs() > 1e-9 * size {
        return Err(range(
            "/op/keep_stroke_width",
            format!(
                "artwork “{}” is rotated or sheared, so a non-uniform scale cannot keep its \
                 stroke width; scale it uniformly or without keep_stroke_width",
                node.name
            ),
        ));
    }
    let mut patch = ArtPatch::default();
    // The baked geometry is K·p + shift; its transform takes it back:
    // T(p) · S · T(−p) · M · K⁻¹ · T(−shift), whose linear part is M's.
    let mut baked = [kx, ky];
    let shift = match &node.kind {
        // A valid map frame is resized by `frame_resize` instead; one whose
        // transform is not a translation is baked as a rectangle and then
        // refused by its validation.
        ArtKind::Rect { w, h, .. } | ArtKind::Frame { w, h, .. } | ArtKind::Image { w, h, .. } => {
            let (w, h) = (w * kx.abs(), h * ky.abs());
            patch.size_pt = Some([w, h]);
            [
                if kx < 0.0 { w } else { 0.0 },
                if ky < 0.0 { h } else { 0.0 },
            ]
        }
        ArtKind::Ellipse { w, h } | ArtKind::Polygon { w, h, .. } | ArtKind::Star { w, h, .. } => {
            // Keep any reflection in the placement so a north-pointing star retains its orientation.
            baked = [kx.abs(), ky.abs()];
            patch.size_pt = Some([w * baked[0], h * baked[1]]);
            [0., 0.]
        }
        ArtKind::Line { to } => {
            use carto_core::art::shape::{ShapeEdit, ShapeGeometry};
            patch.shape_edit = Some(ShapeEdit::Set(ShapeGeometry::Line {
                to: [to[0] * kx, to[1] * ky],
            }));
            [0., 0.]
        }
        ArtKind::Path { subpaths, .. } => {
            let map = |p: [f64; 2]| [p[0] * kx, p[1] * ky];
            let baked: Vec<Subpath> = subpaths
                .iter()
                .map(|s| {
                    let mut s = s.clone();
                    for n in &mut s.nodes {
                        n.p = map(n.p);
                        n.in_handle = n.in_handle.map(map);
                        n.out_handle = n.out_handle.map(map);
                    }
                    s
                })
                .collect();
            patch.subpaths = Some(baked);
            [0.0, 0.0]
        }
        // A text, a scale bar (#853), a north arrow (#865), an attribution
        // block (#884) or a legend (#856) takes no stroke, so this is not
        // reached for one, nor for a group, which has no appearance slot of
        // its own; refuse rather than bake a scale into glyphs or children.
        ArtKind::Text { .. }
        | ArtKind::ScaleBar { .. }
        | ArtKind::NorthArrow { .. }
        | ArtKind::Legend { .. }
        | ArtKind::Attribution { .. }
        | ArtKind::Group { .. } => {
            return Err(range(
                "/op/keep_stroke_width",
                format!(
                    "{} “{}” has no stroke, so a non-uniform scale cannot keep its stroke \
                     width; scale it without keep_stroke_width",
                    node.kind.noun(),
                    node.name
                ),
            ));
        }
    };
    let back = compose(
        &scaling(1.0 / baked[0], 1.0 / baked[1]),
        &translation(-shift[0], -shift[1]),
    );
    let s = about(origin, &scaling(sx, sy));
    patch.transform = Some(compose(&compose(&s, &node.transform), &back));
    // The linear part stays M's, so every stroke slot keeps its page width.
    Ok((patch, None))
}

/// Where a transform whose result reaches too far is reported.
fn transform_path(op: &TransformOp) -> &'static str {
    match op {
        TransformOp::Set { .. } => "/op/transform",
        _ => "/op",
    }
}

/// Where a refused node value of a transform is reported. A value that asks
/// for what is not implemented yet is `unavailable`, its message naming the
/// owning issue; a turned map frame is valid (#895).
fn transform_refusal(op: &TransformOp, error: ArtError) -> SessionError {
    let path = match (op, error.field) {
        (TransformOp::Set { .. }, ArtField::Transform) => "/op/transform",
        (_, ArtField::StrokeWidthPt | ArtField::SlotWidthPt | ArtField::SlotDash) => {
            "/op/keep_stroke_width"
        }
        _ => "/op",
    };
    match error.unavailable_until {
        Some(_) => problem(path, "unavailable", error.message),
        None => range(path, error.message),
    }
}

impl Session {
    /// A selected node's records' `bounds_pt`: on the page, through the
    /// groups it is in (#855).
    fn page_bounds_of(&self, id: ArtId) -> [f64; 4] {
        let parent = self.project.parent_transform(id).unwrap_or(IDENTITY);
        shaped_bounds_in(
            &self.project,
            self.node(id),
            &parent,
            self.page_items_of(id),
        )
    }

    /// The visible, unlocked nodes of a page at `point_pt`, topmost first,
    /// each with the part it hit: its stroke within `tolerance_pt` page
    /// points (a canvas at zoom `z` passes its screen tolerance divided by
    /// `z`), else its fill (`carto_core::art::hit`).
    pub fn art_hit(
        &self,
        page_id: &str,
        point_pt: [f64; 2],
        tolerance_pt: f64,
    ) -> Result<ArtHits, SessionError> {
        // A group is hit through its children and reported by its id (#855).
        self.art_hit_scoped(page_id, point_pt, tolerance_pt, None, false)
    }

    /// The distinct ids of `art_ids`, in order, each existing and unlocked,
    /// all on one page, and that page; a node inside a group that is also
    /// given is left out (#855). Any missing or locked id refuses.
    fn selection(&self, art_ids: &[String]) -> Result<(PageId, Vec<ArtId>), SessionError> {
        if art_ids.is_empty() {
            return Err(range("/art_ids", "give at least one artwork id"));
        }
        let mut page = None;
        let mut ids = Vec::with_capacity(art_ids.len());
        for art_id in art_ids {
            let record = self.art_get(art_id)?;
            let node = &record.node;
            // A node in a locked group is locked; the message names the
            // group (#855).
            self.check_art_unlocked(node.id)?;
            match page {
                None => page = Some(record.page_id),
                Some(p) if p != record.page_id => {
                    return Err(range("/art_ids", "the artwork must all be on one page"));
                }
                Some(_) => {}
            }
            if !ids.contains(&node.id) {
                ids.push(node.id);
            }
        }
        // A node inside a selected group moves with it (#855): only the
        // outermost selected nodes are edited, so none moves twice.
        let outermost: Vec<ArtId> = ids
            .iter()
            .copied()
            .filter(|id| {
                self.project
                    .art_location(*id)
                    .is_none_or(|at| !at.parents.iter().any(|p| ids.contains(p)))
            })
            .collect();
        Ok((page.expect("one id at least"), outermost))
    }

    fn node(&self, id: ArtId) -> &ArtNode {
        self.project.art(id).expect("a selected node exists")
    }

    /// The selected node `id` as if it were at the page's top level: its
    /// transform its page transform (#855), and the transform that takes a
    /// page transform back to its own (`parent⁻¹`).
    fn placed(&self, id: ArtId) -> Result<(ArtNode, Affine), SessionError> {
        let node = self.node(id);
        let parent = self.project.parent_transform(id).unwrap_or(IDENTITY);
        let back = invert(&parent)
            .ok_or_else(|| range("/art_ids", "the group's transform cannot be inverted"))?;
        let mut placed = node.clone();
        placed.transform = compose(&parent, &node.transform);
        Ok((placed, back))
    }

    /// `patch`, computed for `placed` (the node at its page transform), as
    /// the patch of the node in its own group: its transform taken back by
    /// `back` (#855). A top-level node's `back` is the identity.
    fn local_patch(mut patch: ArtPatch, back: &Affine) -> ArtPatch {
        if *back != IDENTITY {
            patch.transform = patch.transform.map(|t| compose(back, &t));
        }
        patch
    }

    /// Apply `patches` to their nodes as one undo step labelled `label`,
    /// leaving out those that change nothing; their records, in order.
    ///
    /// A text set along a path follows its path (#851), so a move or turn
    /// of it alone would be a step that changes nothing on the page: such
    /// patches are left out too, and refused at `/art_ids` when they are
    /// all there is to change (move the path, or change the offset).
    fn commit_patches(
        &mut self,
        label: &str,
        patches: Vec<NodeEdit>,
    ) -> Result<Vec<ArtRecord>, SessionError> {
        let ids: Vec<ArtId> = patches.iter().map(|(id, ..)| *id).collect();
        let mut path_text = None;
        let changed: Vec<NodeEdit> = patches
            .into_iter()
            .filter(|(id, patch, appearance)| {
                let node = self.node(*id);
                let Ok(mut next) = patch.apply_to(node, &self.project.swatches) else {
                    return false;
                };
                if let Some(appearance) = appearance {
                    next.appearance = appearance.clone();
                }
                if path_text_motion_only(node, &next) {
                    path_text.get_or_insert(*id);
                    return false;
                }
                next != *node
            })
            .collect();
        if let (Some(id), true) = (path_text, changed.is_empty()) {
            return Err(path_text_motion_refusal(self.node(id), "/art_ids"));
        }
        if !changed.is_empty() {
            self.history.transaction(&mut self.project, label, |h, p| {
                for (id, patch, appearance) in changed {
                    h.execute(p, Box::new(SetArt::new(id, patch)))?;
                    if let Some(after) = appearance {
                        let before = p.art(id).expect("just edited").appearance.clone();
                        if before != after {
                            h.execute(p, Box::new(SetArtAppearance::new(id, before, after)))?;
                        }
                    }
                }
                Ok::<_, SessionError>(())
            })?;
        }
        ids.iter().map(|id| self.art_get(&id.to_string())).collect()
    }

    /// Transform one page's nodes about one origin (see [`TransformOp`]) as
    /// one undo step, and return their records; no step when nothing
    /// changes. Refused, with nothing changed, when any id is missing or
    /// locked, the nodes are on more than one page, a value is not finite,
    /// a scale is zero, or a result is not a valid node (a singular or
    /// out-of-range transform).
    pub fn art_transform(
        &mut self,
        request: TransformRequest,
    ) -> Result<Vec<ArtRecord>, SessionError> {
        self.terrain_writable()?;
        let TransformRequest {
            art_ids,
            op,
            origin_pt,
        } = request;
        let finite = |path: &str, values: &[f64]| {
            if values.iter().all(|v| v.is_finite()) {
                Ok(())
            } else {
                Err(range(path, "the value must be finite"))
            }
        };
        match &op {
            TransformOp::Move { dx_pt, dy_pt } => {
                finite("/op/dx_pt", &[*dx_pt])?;
                finite("/op/dy_pt", &[*dy_pt])?;
            }
            TransformOp::Scale { sx, sy, .. } => {
                for (path, v) in [("/op/sx", *sx), ("/op/sy", *sy)] {
                    finite(path, &[v])?;
                    if v == 0.0 {
                        return Err(range(
                            path,
                            "a zero scale would make the transform singular",
                        ));
                    }
                }
            }
            TransformOp::Rotate { angle_deg } => finite("/op/angle_deg", &[*angle_deg])?,
            TransformOp::Reflect { .. } => {}
            TransformOp::Set { transform } => finite("/op/transform", transform)?,
        }
        if let Some(origin) = origin_pt {
            if matches!(op, TransformOp::Move { .. } | TransformOp::Set { .. }) {
                return Err(range(
                    "/origin_pt",
                    "a move or a set transform takes no origin",
                ));
            }
            finite("/origin_pt", &origin)?;
        }
        let (_, ids) = self.selection(&art_ids)?;
        let origin = origin_pt.unwrap_or_else(|| {
            let [x0, y0, x1, y1] = union(ids.iter().map(|id| self.page_bounds_of(*id)));
            [(x0 + x1) / 2.0, (y0 + y1) / 2.0]
        });
        let mut patches = Vec::with_capacity(ids.len());
        for id in &ids {
            // In page space, through the groups the node is in (#855).
            let (placed, back) = self.placed(*id)?;
            let (patch, appearance) = transform_patch(&placed, &op, origin)?;
            let mut next = patch
                .apply_to(&placed, &self.project.swatches)
                .map_err(|e| transform_refusal(&op, e))?;
            if let Some(appearance) = &appearance {
                next.appearance = appearance.clone();
                next.validate().map_err(|e| transform_refusal(&op, e))?;
            }
            // A text's glyphs, scaled or turned, stay within the extent bound
            // (`next` is at its page transform, as the layout takes it).
            check_shaped_reach(&next, self.page_items_of(*id), transform_path(&op))?;
            let patch = Self::local_patch(patch, &back);
            let next = patch
                .apply_to(self.node(*id), &self.project.swatches)
                .map_err(|e| transform_refusal(&op, e))?;
            // A fitted map frame's resize keeps its scale in range (#850).
            self.check_frame_scale(&next)
                .map_err(|e| transform_refusal(&op, e))?;
            patches.push((*id, patch, appearance));
        }
        self.commit_patches(op.label(), patches)
    }

    /// Align or distribute one page's nodes ([`AlignRequest`]) as one undo
    /// step ("Align artwork", "Distribute artwork"), moving each by a
    /// translation only, and return their records; no step when nothing
    /// moves. Refused, with nothing changed, when any id is missing or
    /// locked, the nodes are on more than one page, or fewer than three are
    /// distributed.
    pub fn art_align(&mut self, request: AlignRequest) -> Result<Vec<ArtRecord>, SessionError> {
        let (page_id, ids) = self.selection(&request.art_ids)?;
        if request.distribute && ids.len() < 3 {
            return Err(range(
                "/art_ids",
                format!(
                    "distributing needs at least three artwork items, not {}",
                    ids.len()
                ),
            ));
        }
        let page = self.project.page(page_id).expect("the selection's page");
        let [w, h] = page.size_pt;
        let [top, right, bottom, left] = page.margins_pt;
        let bounds: Vec<[f64; 4]> = ids.iter().map(|id| self.page_bounds_of(*id)).collect();
        let reference = match request.to {
            AlignTo::Selection => union(bounds.iter().copied()),
            AlignTo::Page => [0.0, 0.0, w, h],
            AlignTo::Margins => [left, top, w - right, h - bottom],
        };
        let edge = request.edge;
        let targets: Vec<f64> = if request.distribute {
            // By edge coordinate, ties in the given order.
            let mut order: Vec<usize> = (0..ids.len()).collect();
            order.sort_by(|a, b| edge.of(&bounds[*a]).total_cmp(&edge.of(&bounds[*b])));
            let (first, last) = (order[0], order[order.len() - 1]);
            let (lo, hi) = match request.to {
                AlignTo::Selection => (edge.of(&bounds[first]), edge.of(&bounds[last])),
                // The outer nodes touch the reference's sides.
                AlignTo::Margins | AlignTo::Page => {
                    let (min, max) = if edge.across() { (0, 2) } else { (1, 3) };
                    (
                        reference[min] + edge.of(&bounds[first]) - bounds[first][min],
                        reference[max] - (bounds[last][max] - edge.of(&bounds[last])),
                    )
                }
            };
            let step = (hi - lo) / (ids.len() - 1) as f64;
            let mut targets = vec![0.0; ids.len()];
            for (rank, i) in order.into_iter().enumerate() {
                targets[i] = lo + step * rank as f64;
            }
            targets
        } else {
            vec![edge.of(&reference); ids.len()]
        };
        let patches = ids
            .iter()
            .zip(&bounds)
            .zip(&targets)
            .map(|((id, b), target)| {
                let delta = target - edge.of(b);
                let (dx, dy) = if edge.across() {
                    (delta, 0.0)
                } else {
                    (0.0, delta)
                };
                // A page-space move, through the groups the node is in (#855).
                let (placed, back) = self.placed(*id)?;
                let patch = ArtPatch {
                    transform: Some(transform::translate(&placed.transform, dx, dy)),
                    ..ArtPatch::default()
                };
                let next = patch
                    .apply_to(&placed, &self.project.swatches)
                    .map_err(|e| range("/edge", e.message))?;
                check_shaped_reach(&next, self.page_items_of(*id), "/edge")?;
                let patch = Self::local_patch(patch, &back);
                patch
                    .apply_to(self.node(*id), &self.project.swatches)
                    .map_err(|e| range("/edge", e.message))?;
                Ok((*id, patch, None))
            })
            .collect::<Result<Vec<_>, SessionError>>()?;
        let label = if request.distribute {
            "Distribute artwork"
        } else {
            "Align artwork"
        };
        self.commit_patches(label, patches)
    }

    /// Move one page's nodes in its stacking order ([`ArtOrder`]), keeping
    /// their order relative to each other, as one undo step ("Bring to
    /// front"), and return their records with their new indices; no step
    /// when the order is unchanged. Refused, with nothing changed, when any
    /// id is missing or locked, or the nodes are on more than one page.
    pub fn art_order(
        &mut self,
        art_ids: &[String],
        order: ArtOrder,
    ) -> Result<Vec<ArtRecord>, SessionError> {
        let (page_id, ids) = self.selection(art_ids)?;
        // Siblings only: the page's items, or one group's children (#855).
        let parent = self.project.art_location(ids[0]).and_then(|at| at.parent());
        if ids
            .iter()
            .any(|id| self.project.art_location(*id).and_then(|at| at.parent()) != parent)
        {
            return Err(range(
                "/art_ids",
                "the artwork to reorder must share one parent: all at the top level of the page, \
                 or all in one group",
            ));
        }
        let page = self.project.page(page_id).expect("the selection's page");
        let current: Vec<ArtId> = page
            .siblings(parent)
            .map(|s| s.iter().map(|n| n.id).collect())
            .unwrap_or_default();
        if order.apply(&current, &ids) != current {
            self.history.execute(
                &mut self.project,
                Box::new(ReorderArt::new(page_id, ids.clone(), order)),
            )?;
        }
        ids.iter().map(|id| self.art_get(&id.to_string())).collect()
    }
}

#[cfg(test)]
mod tests;
