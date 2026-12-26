//! Offset path and outline stroke (#889): the pure geometry that
//! `carto_session`'s `art_offset` previews and commits through
//! `CombineArt`.
//!
//! Both are built on one primitive, the area a stroke paints (`stroker`):
//! the stroke's line cut into pieces (straight segments, curve pieces that
//! turn at most 30°), each piece's band from `kurbo::stroke`
//! (MIT/Apache-2.0: parallel curves fitted as cubics within
//! [`STROKE_TOLERANCE_PT`]), the joins, caps and dashes, united on one
//! grid. That band then goes through #873's boolean pipeline
//! (`super::boolean`): overlaid with the shape, refitted as curves and
//! measured, so the result has no self-overlap, is always
//! [`FillRule::Evenodd`](super::FillRule::Evenodd) and stays within
//! [`MAX_BOOLEAN_ERROR_PT`] (0.05 pt, #839's `GeometryDerived`) of the exact
//! shape: the refit's measured error plus the stroke's own tolerance.
//! Curves come back as curves, never a polyline.
//!
//! # Offset
//!
//! [`offset`] moves a closed shape's outline by `d` points, in its parent's
//! space (page points for top-level artwork), along the outline's normal:
//! outward for `d > 0`, inward for `d < 0`. It is the shape united with
//! (`d > 0`) or minus (`d < 0`) the band a stroke `2·|d|` wide covers along
//! every subpath, so holes move the other way and a ring's hole shrinks as
//! it grows. Convex corners going outward take `join`; `miter` falls back
//! to a bevel where the miter would be longer than `miter_limit` times the
//! band's width `2·|d|` (SVG's ratio, so `miter_limit` 4, the renderer's
//! default, keeps every corner sharper than about 29°). Corners going
//! inward stay sharp. Only rectangles and paths whose subpaths are all
//! closed are offset; an inset of `−d` at or past the shape's inradius
//! leaves nothing, refused as `empty_result` ("offset of −50 pt collapses
//! …").
//!
//! # Outline stroke
//!
//! [`outline_stroke`] turns one stroke of a node into the area it paints:
//! the stroke's pieces in the node's own space (so its width scales with
//! the node's transform, as it draws), through the transform into the
//! parent's space, united and refitted there, so the budget is in page
//! points; the session maps the result back into the node's space. Open subpaths take the stroke's caps; a dash pattern is
//! applied from the start of each subpath, as the renderers do.
//! [`outline_subpaths`] is the same for any subpaths, transform and
//! [`StrokeStyle`], for later stroke work (stroke profiles) to build on.

use i_overlay::core::overlay_rule::OverlayRule;

use super::boolean::{
    self, BooleanError, BooleanErrorKind, BooleanResult, Directions, MAX_BOOLEAN_ERROR_PT,
    MAX_FLATTENED_VERTICES, rect_subpath,
};
use super::transform::Affine;
use super::{AppearanceSlot, ArtKind, ArtNode, IDENTITY, MAX_ART_EXTENT_PT, SlotKind, Subpath};
use crate::display_list::{LineCap, LineJoin};

/// How closely `kurbo` fits a stroke's parallel curves, in points of the
/// parent's space. Added to the refit's measured error, so the two stay
/// within [`MAX_BOOLEAN_ERROR_PT`].
pub const STROKE_TOLERANCE_PT: f64 = 0.002;
/// The miter limit when none is given: the renderers' (Skia's default, and
/// the one the PDF writer sets).
pub const DEFAULT_MITER_LIMIT: f64 = 4.0;
/// The largest miter limit accepted: a miter 100 band widths long.
pub const MAX_MITER_LIMIT: f64 = 100.0;
/// The most dashes a dashed stroke is outlined into: a finer pattern along
/// a longer path is refused (`range` at `/slot_id`) before any piece is
/// built, since each dash is its own shape. Measured in a release build
/// on a shared M3 Max: 10,000 butt-capped dashes about 1 s, with round caps
/// that overlap about 11 s; 50,000 ran over a minute before the node limit
/// refused them.
pub const MAX_OUTLINE_DASHES: usize = 10_000;

/// How a line is stroked: `width_pt` wide, its open ends `cap`, its corners
/// `join` (a miter longer than `miter_limit` times the width is beveled),
/// solid or dashed with `dash` (dash and gap lengths, from the start of
/// each subpath).
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeStyle {
    pub width_pt: f64,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter_limit: f64,
    pub dash: Option<Vec<f64>>,
}

impl StrokeStyle {
    /// The line a stroke slot draws, with the renderers' miter limit;
    /// `None` for a fill slot.
    pub fn of_slot(slot: &AppearanceSlot) -> Option<StrokeStyle> {
        match &slot.kind {
            SlotKind::Fill => None,
            SlotKind::Stroke {
                width_pt,
                cap,
                join,
                dash,
                ..
            } => Some(StrokeStyle {
                width_pt: *width_pt,
                cap: *cap,
                join: *join,
                miter_limit: DEFAULT_MITER_LIMIT,
                dash: dash.clone(),
            }),
        }
    }
}

/// An offset: how far (`distance_pt`, outward when positive), and how
/// corners going outward are joined.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffsetOptions {
    pub distance_pt: f64,
    pub join: LineJoin,
    pub miter_limit: f64,
}

impl OffsetOptions {
    /// `distance_pt` with miter joins and the default miter limit.
    pub fn new(distance_pt: f64) -> OffsetOptions {
        OffsetOptions {
            distance_pt,
            join: LineJoin::Miter,
            miter_limit: DEFAULT_MITER_LIMIT,
        }
    }
}

/// A join named as styles and the CLI write it: `miter`, `round` or
/// `bevel` (any case).
pub fn parse_join(text: &str) -> Result<LineJoin, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "miter" => Ok(LineJoin::Miter),
        "round" => Ok(LineJoin::Round),
        "bevel" => Ok(LineJoin::Bevel),
        other => Err(format!(
            "unknown join {other:?}; one of miter, round, bevel"
        )),
    }
}

/// Which input a refused offset or outline is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathOpInput {
    /// The node: its kind, an open subpath, the result's geometry.
    Node,
    /// The offset's distance, including a collapse.
    Distance,
    /// The offset's miter limit.
    MiterLimit,
    /// The stroke being outlined.
    Slot,
}

impl PathOpInput {
    /// The argument it is reported at: `art_id`, `distance_pt`,
    /// `miter_limit` or `slot_id`.
    pub const fn argument(self) -> &'static str {
        match self {
            PathOpInput::Node => "art_id",
            PathOpInput::Distance => "distance_pt",
            PathOpInput::MiterLimit => "miter_limit",
            PathOpInput::Slot => "slot_id",
        }
    }
}

/// A refused offset or outline: the input it is about, its validation
/// code (one of [`BooleanErrorKind::code`]'s: `type`, `range`,
/// `empty_result` or `numeric_precision`) and a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathOpError {
    pub input: PathOpInput,
    pub code: &'static str,
    pub message: String,
}

impl PathOpError {
    fn new(input: PathOpInput, kind: BooleanErrorKind, message: impl Into<String>) -> Self {
        PathOpError {
            input,
            code: kind.code(),
            message: message.into(),
        }
    }

    /// A value out of its bounds.
    fn range(input: PathOpInput, message: impl Into<String>) -> Self {
        PathOpError {
            input,
            code: "range",
            message: message.into(),
        }
    }

    fn at(input: PathOpInput) -> impl Fn(BooleanError) -> PathOpError {
        move |e| PathOpError::new(input, e.kind, e.message)
    }

    /// Whether the result was empty or had no area.
    pub fn is_empty_result(&self) -> bool {
        self.code == BooleanErrorKind::EmptyResult.code()
    }
}

impl std::fmt::Display for PathOpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PathOpError {}

/// `d` as the messages write it: `2`, `−2` (with a minus sign).
fn signed(d: f64) -> String {
    if d < 0.0 {
        format!("−{}", -d)
    } else {
        format!("{d}")
    }
}

/// Check an offset's distance (finite, not 0, at most
/// [`MAX_ART_EXTENT_PT`] either way) and miter limit (1 to
/// [`MAX_MITER_LIMIT`]).
pub fn check_offset_options(options: &OffsetOptions) -> Result<(), PathOpError> {
    let d = options.distance_pt;
    if !(d.is_finite() && d != 0.0 && d.abs() <= MAX_ART_EXTENT_PT) {
        return Err(PathOpError::range(
            PathOpInput::Distance,
            format!(
                "an offset distance is −{MAX_ART_EXTENT_PT} to {MAX_ART_EXTENT_PT} pt and not 0, \
                 not {d}"
            ),
        ));
    }
    let m = options.miter_limit;
    if !(m.is_finite() && (1.0..=MAX_MITER_LIMIT).contains(&m)) {
        return Err(PathOpError::range(
            PathOpInput::MiterLimit,
            format!("a miter limit is 1 to {MAX_MITER_LIMIT}, not {m}"),
        ));
    }
    Ok(())
}

/// The largest factor by which affine `t` stretches a length: its linear
/// part's largest singular value.
fn max_scale(t: &Affine) -> f64 {
    let [a, b, c, d, _, _] = *t;
    let sum = a * a + b * b + c * c + d * d;
    let det = a * d - b * c;
    let root = (sum * sum - 4.0 * det * det).max(0.0).sqrt();
    ((sum + root) / 2.0).sqrt()
}

/// The refit of one overlay's `shapes`: the boolean pipeline's last steps
/// within the budget left by the stroke's tolerance, which is added to the
/// measured error.
fn refit(
    shapes: &boolean::Shapes,
    directions: &Directions,
    what: &str,
    input: PathOpInput,
) -> Result<BooleanResult, PathOpError> {
    let budget = MAX_BOOLEAN_ERROR_PT - STROKE_TOLERANCE_PT;
    let mut result =
        boolean::refit_shapes(shapes, directions, what, budget).map_err(PathOpError::at(input))?;
    result.error_pt += STROKE_TOLERANCE_PT;
    Ok(result)
}

/// What a stroke `style` along `subpaths` paints, which are in the space
/// of a node whose transform is `transform`: the stroke is expanded in that
/// space (so the node's scale scales it, as it draws), its pieces are
/// mapped into the parent's space, united and refitted there (see
/// `stroker`). The result is in the parent's space, `evenodd`, without
/// self-overlap. A stroke that paints nothing is `empty_result`.
pub fn outline_subpaths(
    subpaths: &[Subpath],
    transform: &Affine,
    style: &StrokeStyle,
) -> Result<BooleanResult, PathOpError> {
    let width = style.width_pt;
    if !(width.is_finite() && width > 0.0 && width <= MAX_ART_EXTENT_PT) {
        return Err(PathOpError::range(
            PathOpInput::Slot,
            format!(
                "a stroke {width} pt wide paints nothing to outline; give it a width above 0 \
                 (at most {MAX_ART_EXTENT_PT} pt)"
            ),
        ));
    }
    let scale = max_scale(transform);
    if !(scale.is_finite() && scale > 0.0) {
        return Err(PathOpError::range(
            PathOpInput::Node,
            "the node's transform is singular",
        ));
    }
    if let Some(pattern) = style.dash.as_deref()
        && stroker::dash_count(subpaths, pattern, MAX_OUTLINE_DASHES) > MAX_OUTLINE_DASHES
    {
        return Err(PathOpError::range(
            PathOpInput::Slot,
            format!(
                "the dash pattern cuts the stroke into more than {MAX_OUTLINE_DASHES} dashes, \
                 too many to outline; lengthen its dashes and gaps"
            ),
        ));
    }
    let mut budget = MAX_FLATTENED_VERTICES;
    let mut directions = Directions::default();
    let shapes = stroker::band(
        subpaths,
        transform,
        style,
        STROKE_TOLERANCE_PT / scale,
        1.0 / scale,
        &mut budget,
        &mut directions,
    )
    .map_err(PathOpError::at(PathOpInput::Node))?;
    refit(&shapes, &directions, "outline stroke", PathOpInput::Slot)
}

/// The node's own subpaths: a path's, or a rectangle's outline. Text, map
/// frames, groups and images are refused (`type`).
fn local_subpaths(node: &ArtNode, what: &str) -> Result<Vec<Subpath>, PathOpError> {
    match &node.kind {
        ArtKind::Path { subpaths, .. } => Ok(subpaths.clone()),
        ArtKind::Ellipse { .. }
        | ArtKind::Polygon { .. }
        | ArtKind::Star { .. }
        | ArtKind::Line { .. } => Ok(vec![super::shape::outline(&node.kind)]),
        ArtKind::Rect { w, h, corner } => Ok(vec![rect_subpath(*w, *h, *corner)]),
        kind => Err(PathOpError::new(
            PathOpInput::Node,
            BooleanErrorKind::Kind,
            format!(
                "artwork “{}” is a {}; only paths and rectangles {what}",
                node.name,
                kind.noun()
            ),
        )),
    }
}

/// Stroke `style` of `node` (a path or a rectangle) as the filled area it
/// paints, in the node's parent's space (see the module documentation).
pub fn outline_stroke(node: &ArtNode, style: &StrokeStyle) -> Result<BooleanResult, PathOpError> {
    let subpaths = local_subpaths(node, "have strokes to outline")?;
    outline_subpaths(&subpaths, &node.transform, style)
}

/// Convert a detailed stroke's actual rendered contour to editable paths in the
/// parent's coordinates. Remapping the same Béziers adds no fitting error.
pub fn outline_detailed_slot(
    node: &ArtNode,
    slot: &AppearanceSlot,
) -> Result<BooleanResult, PathOpError> {
    let (paths, fill_rule) = super::stroke_detail::shape_paths(&node.kind).ok_or_else(|| {
        PathOpError::new(
            PathOpInput::Node,
            BooleanErrorKind::Kind,
            "Outline a stroke on a rectangle or path",
        )
    })?;
    let ink = super::stroke_detail::outline(&paths, fill_rule, slot)
        .map_err(|error| PathOpError::range(PathOpInput::Slot, error.message))?;
    if ink.is_empty() {
        return Err(PathOpError::new(
            PathOpInput::Slot,
            BooleanErrorKind::EmptyResult,
            "The stroke has no visible area to outline",
        ));
    }
    Ok(BooleanResult {
        subpaths: boolean::map_subpaths(&ink, &node.transform),
        error_pt: 0.,
    })
}

/// `node` (a rectangle or a path whose subpaths are all closed) offset by
/// `options`, in its parent's space (see the module documentation).
pub fn offset(node: &ArtNode, options: &OffsetOptions) -> Result<BooleanResult, PathOpError> {
    check_offset_options(options)?;
    local_subpaths(node, "are offset")?;
    let shape = boolean::operand(node).map_err(PathOpError::at(PathOpInput::Node))?;
    if shape.subpaths.iter().any(|s| !s.closed) {
        return Err(PathOpError::new(
            PathOpInput::Node,
            BooleanErrorKind::OpenSubpath,
            format!(
                "path “{}” has an open subpath, which has no inside to offset; close it, or \
                 outline its stroke instead (art.outline_stroke.apply)",
                node.name
            ),
        ));
    }
    let d = options.distance_pt;
    let band_style = StrokeStyle {
        width_pt: 2.0 * d.abs(),
        cap: LineCap::Butt,
        join: options.join,
        miter_limit: options.miter_limit,
        dash: None,
    };
    let mut budget = MAX_FLATTENED_VERTICES;
    let mut directions = Directions::default();
    let at = PathOpError::at(PathOpInput::Node);
    let a = boolean::normalise(&shape, &mut budget, &mut directions).map_err(&at)?;
    let b = stroker::band(
        &shape.subpaths,
        &IDENTITY,
        &band_style,
        STROKE_TOLERANCE_PT,
        1.0,
        &mut budget,
        &mut directions,
    )
    .map_err(&at)?;
    let rule = if d > 0.0 {
        OverlayRule::Union
    } else {
        OverlayRule::Difference
    };
    let shapes = boolean::overlay(&a, &b, rule);
    let what = format!("offset of {} pt", signed(d));
    refit(&shapes, &directions, &what, PathOpInput::Node).map_err(|e| match e.is_empty_result() {
        true => PathOpError::new(
            PathOpInput::Distance,
            BooleanErrorKind::EmptyResult,
            format!(
                "{what} collapses “{}”: nothing is left that far inside it; offset by less",
                node.name
            ),
        ),
        false => e,
    })
}

mod stroker;
pub(super) use stroker::{bez_path, subpaths_of};

#[cfg(test)]
mod tests;
