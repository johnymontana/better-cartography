//! Compound paths and the four path booleans (#873): the pure geometry that
//! `carto_session`'s `art_boolean`, `art_compound_make` and
//! `art_compound_release` commit through `CombineArt`.
//!
//! # Compound paths
//!
//! A compound path is no new kind: it is one [`ArtKind::Path`] with several
//! subpaths and an explicit [`FillRule`]. [`compound`] puts the operands'
//! subpaths, in parent space, bottom operand first, into one path with the
//! rule the caller gives; [`release`] splits a path into one path per
//! subpath, each keeping the compound's rule and transform.
//!
//! # Booleans
//!
//! [`BooleanOp`]: `union`, `subtract`, `intersect` and `exclude`, over two or
//! more operands that share one parent, bottom first:
//!
//! - **union** and **intersect** are N-ary: the area any operand covers,
//!   and the area every operand covers.
//! - **subtract** is the bottom-most operand minus the union of all the
//!   others (Illustrator's Minus Front).
//! - **exclude** folds an exclusive or from the bottom up: the area an odd
//!   number of operands cover.
//!
//! Operands are rectangles ([`ArtKind::Rect`], their corners rounded with
//! quarter-arc cubics of control distance `k = 4(√2 − 1)/3 · r`) and paths
//! whose subpaths are all closed. Each operand's geometry is taken into its
//! parent's space through its own transform ([`operand`]); the result is in
//! that space too, and the session maps it back into the topmost operand's
//! space ([`into_space_of`]) so it keeps that operand's id, transform,
//! appearance (its strokes draw as wide as before) and place. A result is
//! always [`FillRule::Evenodd`], so a hole is a hole whatever the winding.
//!
//! Refused ([`BooleanError`], whose [`code`](BooleanErrorKind::code) the
//! session reports at `/art_ids`): text, map frames and groups (`type`),
//! open subpaths and fewer than two operands (`range`), an empty or
//! degenerate result such as two disjoint shapes intersected
//! (`empty_result`), and a result that cannot be fitted with curves within
//! the error budget (`numeric_precision`).
//!
//! # Pipeline and error budget
//!
//! `i_overlay` (MIT) computes booleans on polygons, so curves are flattened
//! and refitted, never shipped as a polyline:
//!
//! 1. Every segment is flattened to a polyline within
//!    [`FLATTEN_TOLERANCE_PT`] (0.005 pt) of the curve: a cubic is cut into
//!    `n` equal steps of `t`, `n = ⌈√(6·max|Δ²P| / (8·tol))⌉`, the bound of
//!    a chord's distance from a curve of that second derivative. Each
//!    vertex keeps the curve's exact direction there (none at a corner).
//! 2. `i_overlay` takes one fill rule for both inputs, so each operand is
//!    first normalised under its own rule (`OverlayRule::Subject`): its
//!    outlines then run outer one way, holes the other, and every
//!    following overlay reads them under `nonzero`.
//! 3. The overlays fold (`Union`, `Difference`, `Intersect`, `Xor`).
//! 4. Each output contour becomes a G1 spline: every chord a cubic whose
//!    handles follow the operand's direction at the vertex it came from,
//!    found again by position; a vertex `i_overlay` added where outlines
//!    cross is a corner. A polyline's own chord directions are off by half
//!    a step's turn at every vertex, which defeats curve fitting on small
//!    radii; the spline is the smooth input `kurbo` needs, and it lies
//!    closer to the curve than the chords do.
//! 5. `kurbo::simplify_bezpath` refits the spline at [`REFIT_ACCURACY_PT`]
//!    (0.01 pt), joins turning less than [`REFIT_ANGLE_THRESH`] (tan ≈ 2°)
//!    smooth, sharper ones corners. The flattening vertices are smooth by
//!    construction (one direction on both sides), so arcs come back as
//!    curves, crossings stay corners and straight runs stay lines.
//! 6. The refit is measured, not trusted: the two-sided distance between
//!    the refitted outline (itself flattened within
//!    [`MEASURE_TOLERANCE_PT`]) and `i_overlay`'s polyline, plus both
//!    flattening tolerances, must be within [`MAX_BOOLEAN_ERROR_PT`]
//!    (0.05 pt, #839's `GeometryDerived`). A contour over budget is refitted
//!    once more at [`REFIT_RETRY_ACCURACY_PT`]; still over, the operation is
//!    refused rather than flattened.
//!
//! A single operation measures about 0.011–0.02 pt; at 0.01 pt five chained
//! operations stay within 0.01 pt of the exact shape (the unit tests), where
//! a 0.03 pt refit drifted past 0.05 pt.

use i_overlay::core::fill_rule::FillRule as OverlayFill;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::overlay::{FloatOverlay, OverlayOptions};
use kurbo::simplify::{SimplifyOptions, simplify_bezpath};
use kurbo::{BezPath, PathEl, Point};
use serde::{Deserialize, Serialize};

use super::path::{Segment, validate_subpaths};
use super::transform::{Affine, invert};
use super::{
    ArtKind, ArtNode, FillRule, MAX_PATH_NODES, NodeMode, PathNode, Subpath, apply_transform,
};

/// How far a flattened polyline may stray from the curve, in points.
pub const FLATTEN_TOLERANCE_PT: f64 = 0.005;
/// How closely the refit follows `i_overlay`'s polyline, in points.
pub const REFIT_ACCURACY_PT: f64 = 0.01;
/// The tighter accuracy of the one retry of a contour over budget.
pub const REFIT_RETRY_ACCURACY_PT: f64 = 0.005;
/// The tangent of the turn below which a join is refitted as smooth: about
/// 2°, so two outlines crossing almost tangentially do not cost a corner.
pub const REFIT_ANGLE_THRESH: f64 = 0.035;
/// How finely the refit is flattened to measure it, in points.
pub const MEASURE_TOLERANCE_PT: f64 = 0.001;
/// The most a boolean's result may stray from the exact one, in points:
/// #839's `GeometryDerived` tolerance.
pub const MAX_BOOLEAN_ERROR_PT: f64 = 0.05;
/// A result whose area is below this, in square points, is degenerate.
pub const MIN_RESULT_AREA_PT2: f64 = 1e-6;
/// The most polyline vertices one operation flattens its operands into.
pub const MAX_FLATTENED_VERTICES: usize = 4_000_000;

/// The steps a single cubic is cut into at most.
const MAX_STEPS_PER_CUBIC: usize = 1 << 16;

/// One of the four booleans; see the module documentation for the order
/// rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BooleanOp {
    Union,
    Subtract,
    Intersect,
    Exclude,
}

impl BooleanOp {
    pub const ALL: [BooleanOp; 4] = [
        BooleanOp::Union,
        BooleanOp::Subtract,
        BooleanOp::Intersect,
        BooleanOp::Exclude,
    ];

    /// `"union"`, `"subtract"`, `"intersect"` or `"exclude"`.
    pub const fn name(self) -> &'static str {
        match self {
            BooleanOp::Union => "union",
            BooleanOp::Subtract => "subtract",
            BooleanOp::Intersect => "intersect",
            BooleanOp::Exclude => "exclude",
        }
    }

    /// The undo label's verb: "Unite", "Subtract", "Intersect", "Exclude".
    pub const fn verb(self) -> &'static str {
        match self {
            BooleanOp::Union => "Unite",
            BooleanOp::Subtract => "Subtract",
            BooleanOp::Intersect => "Intersect",
            BooleanOp::Exclude => "Exclude",
        }
    }

    fn rule(self) -> OverlayRule {
        match self {
            BooleanOp::Union => OverlayRule::Union,
            // Bottom minus each other in turn: minus their union.
            BooleanOp::Subtract => OverlayRule::Difference,
            BooleanOp::Intersect => OverlayRule::Intersect,
            BooleanOp::Exclude => OverlayRule::Xor,
        }
    }
}

impl std::str::FromStr for BooleanOp {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        BooleanOp::ALL
            .into_iter()
            .find(|op| op.name().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                format!("unknown boolean {s:?}; one of union, subtract, intersect, exclude")
            })
    }
}

/// Why a compound or boolean was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BooleanErrorKind {
    /// An operand is text, a map frame or a group, or (release) not a path.
    Kind,
    /// An operand of a boolean has an open subpath.
    OpenSubpath,
    /// Fewer than two operands, or (release) a path of one subpath.
    TooFew,
    /// The result would hold more than [`MAX_PATH_NODES`] nodes, or the
    /// operands flatten into more than [`MAX_FLATTENED_VERTICES`].
    TooLarge,
    /// The result is empty or has no area.
    EmptyResult,
    /// The refit cannot meet [`MAX_BOOLEAN_ERROR_PT`].
    Precision,
}

impl BooleanErrorKind {
    /// The validation code the session reports: `type`, `range`,
    /// `empty_result` or `numeric_precision`.
    pub const fn code(self) -> &'static str {
        match self {
            BooleanErrorKind::Kind => "type",
            BooleanErrorKind::OpenSubpath
            | BooleanErrorKind::TooFew
            | BooleanErrorKind::TooLarge => "range",
            BooleanErrorKind::EmptyResult => "empty_result",
            BooleanErrorKind::Precision => "numeric_precision",
        }
    }
}

/// A refused compound or boolean: why, and a message naming the operand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BooleanError {
    pub kind: BooleanErrorKind,
    pub message: String,
}

impl BooleanError {
    fn new(kind: BooleanErrorKind, message: impl Into<String>) -> BooleanError {
        BooleanError {
            kind,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for BooleanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BooleanError {}

/// One operand in its parent's space: its subpaths through its transform and
/// its fill rule (`nonzero` for a rectangle).
#[derive(Debug, Clone, PartialEq)]
pub struct Operand {
    pub subpaths: Vec<Subpath>,
    pub fill_rule: FillRule,
}

/// The quarter-arc control distance of a unit radius: `4(√2 − 1)/3`.
pub const KAPPA: f64 = 4.0 * (std::f64::consts::SQRT_2 - 1.0) / 3.0;

/// A rectangle `(0, 0)–(w, h)` as one closed subpath, clockwise on the page
/// from its top edge, its corners rounded by `corner` (at most half the
/// shorter side, as it draws) with quarter-arc cubics.
pub fn rect_subpath(w: f64, h: f64, corner: f64) -> Subpath {
    let r = corner.min(w.min(h) / 2.0).max(0.0);
    let node = |id, p, i: Option<[f64; 2]>, o: Option<[f64; 2]>| PathNode {
        id,
        p,
        in_handle: i,
        out_handle: o,
        mode: NodeMode::Corner,
    };
    let nodes = if r <= 0.0 {
        vec![
            node(1, [0.0, 0.0], None, None),
            node(2, [w, 0.0], None, None),
            node(3, [w, h], None, None),
            node(4, [0.0, h], None, None),
        ]
    } else {
        let k = KAPPA * r;
        vec![
            node(1, [r, 0.0], Some([r - k, 0.0]), None),
            node(2, [w - r, 0.0], None, Some([w - r + k, 0.0])),
            node(3, [w, r], Some([w, r - k]), None),
            node(4, [w, h - r], None, Some([w, h - r + k])),
            node(5, [w - r, h], Some([w - r + k, h]), None),
            node(6, [r, h], None, Some([r - k, h])),
            node(7, [0.0, h - r], Some([0.0, h - r + k]), None),
            node(8, [0.0, r], None, Some([0.0, r - k])),
        ]
    };
    Subpath {
        closed: true,
        nodes,
    }
}

/// `subpaths` with every node and handle mapped through `t`.
pub(crate) fn map_subpaths(subpaths: &[Subpath], t: &[f64; 6]) -> Vec<Subpath> {
    let map = |p: [f64; 2]| apply_transform(t, p);
    subpaths
        .iter()
        .map(|s| Subpath {
            closed: s.closed,
            nodes: s
                .nodes
                .iter()
                .map(|n| PathNode {
                    id: n.id,
                    p: map(n.p),
                    in_handle: n.in_handle.map(map),
                    out_handle: n.out_handle.map(map),
                    mode: n.mode,
                })
                .collect(),
        })
        .collect()
}

/// `node`'s geometry in its parent's space, through its transform: a
/// path's subpaths and rule, a rectangle's outline under `nonzero`. Text,
/// map frames and groups are refused ([`BooleanErrorKind::Kind`]).
pub fn operand(node: &ArtNode) -> Result<Operand, BooleanError> {
    let (subpaths, fill_rule) = match &node.kind {
        ArtKind::Path {
            subpaths,
            fill_rule,
        } => (subpaths.clone(), *fill_rule),
        ArtKind::Ellipse { .. }
        | ArtKind::Polygon { .. }
        | ArtKind::Star { .. }
        | ArtKind::Line { .. } => (vec![super::shape::outline(&node.kind)], FillRule::Nonzero),
        ArtKind::Rect { w, h, corner } => (vec![rect_subpath(*w, *h, *corner)], FillRule::Nonzero),
        kind => {
            return Err(BooleanError::new(
                BooleanErrorKind::Kind,
                format!(
                    "artwork “{}” is a {}; only paths and rectangles combine",
                    node.name,
                    kind.noun()
                ),
            ));
        }
    };
    Ok(Operand {
        subpaths: map_subpaths(&subpaths, &node.transform),
        fill_rule,
    })
}

/// Path `kind`, in its parent's space, in the space of a node whose
/// transform is `t`: every node and handle mapped through `t`'s inverse.
/// Exact up to rounding, since an affine map of a Bézier is the Bézier of
/// the mapped control points, so a boolean's measured error is unchanged.
/// A rectangle or another kind comes back as it is; `None` when `t` has no
/// inverse.
pub fn into_space_of(kind: ArtKind, t: &Affine) -> Option<ArtKind> {
    let inverse = invert(t)?;
    Some(match kind {
        ArtKind::Path {
            subpaths,
            fill_rule,
        } => ArtKind::Path {
            subpaths: map_subpaths(&subpaths, &inverse),
            fill_rule,
        },
        kind => kind,
    })
}

/// Renumber the nodes of `subpaths` from 1, in order.
fn renumber(subpaths: &mut [Subpath]) {
    for (id, node) in (1..).zip(subpaths.iter_mut().flat_map(|s| s.nodes.iter_mut())) {
        node.id = id;
    }
}

fn too_many_nodes(total: usize) -> BooleanError {
    BooleanError::new(
        BooleanErrorKind::TooLarge,
        format!("the result would hold {total} nodes; a path holds at most {MAX_PATH_NODES}"),
    )
}

/// The compound path of `operands`, bottom first: all their subpaths, open
/// or closed, in order, node ids renumbered from 1, under `fill_rule`.
/// Fewer than two operands, or more than [`MAX_PATH_NODES`] nodes, are
/// refused.
pub fn compound(operands: &[Operand], fill_rule: FillRule) -> Result<ArtKind, BooleanError> {
    if operands.len() < 2 {
        return Err(BooleanError::new(
            BooleanErrorKind::TooFew,
            "give at least two paths or rectangles to make a compound path",
        ));
    }
    let mut subpaths: Vec<Subpath> = operands
        .iter()
        .flat_map(|o| o.subpaths.iter().cloned())
        .collect();
    let total: usize = subpaths.iter().map(|s| s.nodes.len()).sum();
    if total > MAX_PATH_NODES {
        return Err(too_many_nodes(total));
    }
    renumber(&mut subpaths);
    Ok(ArtKind::Path {
        subpaths,
        fill_rule,
    })
}

/// A compound path's pieces: one path kind per subpath, in order, each
/// with the compound's `fill_rule` and its own node ids. A path of one
/// subpath, or another kind, is refused.
pub fn release(node: &ArtNode) -> Result<Vec<ArtKind>, BooleanError> {
    let ArtKind::Path {
        subpaths,
        fill_rule,
    } = &node.kind
    else {
        return Err(BooleanError::new(
            BooleanErrorKind::Kind,
            format!(
                "artwork “{}” is a {}, not a compound path",
                node.name,
                node.kind.noun()
            ),
        ));
    };
    if subpaths.len() < 2 {
        return Err(BooleanError::new(
            BooleanErrorKind::TooFew,
            format!(
                "path “{}” has one subpath; a compound path has two or more",
                node.name
            ),
        ));
    }
    Ok(subpaths
        .iter()
        .map(|s| ArtKind::Path {
            subpaths: vec![s.clone()],
            fill_rule: *fill_rule,
        })
        .collect())
}

// --- Flattening ---------------------------------------------------------------

pub(crate) type Contour = Vec<[f64; 2]>;
/// `i_overlay`'s shapes: each an outer contour and its holes.
pub(crate) type Shapes = Vec<Vec<Contour>>;

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn len(v: [f64; 2]) -> f64 {
    v[0].hypot(v[1])
}

fn unit(v: [f64; 2]) -> Option<[f64; 2]> {
    let l = len(v);
    (l > 1e-12 && l.is_finite()).then(|| [v[0] / l, v[1] / l])
}

/// Whether unit vectors `a` and `b` point the same way within `tan`.
fn same_way(a: [f64; 2], b: [f64; 2], tan: f64) -> bool {
    let cross = a[0] * b[1] - a[1] * b[0];
    let dot = a[0] * b[0] + a[1] * b[1];
    dot > 0.0 && cross.abs() <= tan * dot
}

/// How many equal steps of `t` keep the chords of cubic `p` within `tol`.
fn cubic_steps(p: [[f64; 2]; 4], tol: f64) -> usize {
    let d1 = sub(sub(p[2], p[1]), sub(p[1], p[0]));
    let d2 = sub(sub(p[3], p[2]), sub(p[2], p[1]));
    let second = 6.0 * len(d1).max(len(d2));
    let n = (second / (8.0 * tol)).sqrt().ceil();
    if n.is_finite() {
        (n as usize).clamp(1, MAX_STEPS_PER_CUBIC)
    } else {
        MAX_STEPS_PER_CUBIC
    }
}

/// The direction of a segment at its start (`end` false) or end: its
/// derivative there, or the next control point that differs.
fn end_tangent(segment: Segment, end: bool) -> Option<[f64; 2]> {
    match segment {
        Segment::Line(a, b) => unit(sub(b, a)),
        Segment::Cubic(p0, p1, p2, p3) if !end => unit(sub(p1, p0))
            .or_else(|| unit(sub(p2, p0)))
            .or_else(|| unit(sub(p3, p0))),
        Segment::Cubic(p0, p1, p2, p3) => unit(sub(p3, p2))
            .or_else(|| unit(sub(p3, p1)))
            .or_else(|| unit(sub(p3, p0))),
    }
}

/// The unit derivative of cubic `p` at `t`; `None` at a cusp.
fn cubic_tangent(p: [[f64; 2]; 4], t: f64) -> Option<[f64; 2]> {
    let m = 1.0 - t;
    let w = [m * m, 2.0 * m * t, t * t];
    let d = [sub(p[1], p[0]), sub(p[2], p[1]), sub(p[3], p[2])];
    unit([0, 1].map(|c| w[0] * d[0][c] + w[1] * d[1][c] + w[2] * d[2][c]))
}

/// A vertex of a flattened outline: where it is and the exact direction of
/// the curve through it, `None` at a corner.
#[derive(Debug, Clone, Copy)]
struct Vertex {
    p: [f64; 2],
    tangent: Option<[f64; 2]>,
}

fn too_many_vertices() -> BooleanError {
    BooleanError::new(
        BooleanErrorKind::TooLarge,
        format!("the operands flatten into more than {MAX_FLATTENED_VERTICES} vertices"),
    )
}

/// A closed subpath as a polygon within `tol` of it: every segment's start
/// and its interior steps, each with the curve's direction there (none
/// where two segments meet at an angle), consecutive duplicates dropped,
/// the closing vertex not repeated. Counts vertices into `budget`.
fn flatten_vertices(
    subpath: &Subpath,
    tol: f64,
    budget: &mut usize,
) -> Result<Vec<Vertex>, BooleanError> {
    // A segment that stays on one point draws nothing and has no direction.
    let segments: Vec<Segment> = subpath
        .segments()
        .filter(|s| match *s {
            Segment::Line(a, b) => a != b,
            Segment::Cubic(p0, p1, p2, p3) => !(p0 == p1 && p1 == p2 && p2 == p3),
        })
        .collect();
    let mut out: Vec<Vertex> = Vec::new();
    let mut push = |v: Vertex, out: &mut Vec<Vertex>| -> Result<(), BooleanError> {
        match out.last_mut() {
            Some(last) if last.p == v.p => {
                if v.tangent.is_none() {
                    last.tangent = None;
                }
            }
            _ => {
                *budget = budget.checked_sub(1).ok_or_else(too_many_vertices)?;
                out.push(v);
            }
        }
        Ok(())
    };
    let n = segments.len();
    for (k, segment) in segments.iter().enumerate() {
        // Where segment k starts: smooth when it leaves the way the
        // previous one arrives (the closing one, for the first).
        let before = (k > 0 || subpath.closed)
            .then(|| end_tangent(segments[(k + n - 1) % n], true))
            .flatten();
        let after = end_tangent(*segment, false);
        let tangent = match (before, after) {
            // Within 1e-4 rad: handles typed to a few decimals are smooth.
            (Some(b), Some(a)) if same_way(b, a, 1e-4) => Some(a),
            _ => None,
        };
        match *segment {
            Segment::Line(a, _) => push(Vertex { p: a, tangent }, &mut out)?,
            Segment::Cubic(p0, p1, p2, p3) => {
                let c = [p0, p1, p2, p3];
                let steps = cubic_steps(c, tol);
                push(Vertex { p: p0, tangent }, &mut out)?;
                for i in 1..steps {
                    let t = i as f64 / steps as f64;
                    let v = Vertex {
                        p: super::path::cubic_point(c, t),
                        tangent: cubic_tangent(c, t),
                    };
                    push(v, &mut out)?;
                }
            }
        }
    }
    while out.len() > 1 && out.first().map(|v| v.p) == out.last().map(|v| v.p) {
        let last = out.pop().expect("more than one");
        if last.tangent.is_none() {
            out[0].tangent = None;
        }
    }
    Ok(out)
}

/// [`flatten_vertices`] without the directions.
fn flatten_closed(
    subpath: &Subpath,
    tol: f64,
    budget: &mut usize,
) -> Result<Contour, BooleanError> {
    Ok(flatten_vertices(subpath, tol, budget)?
        .into_iter()
        .map(|v| v.p)
        .collect())
}

fn polygon_area(c: &[[f64; 2]]) -> f64 {
    let n = c.len();
    (0..n)
        .map(|i| {
            let (a, b) = (c[i], c[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// The curve directions at the operands' flattened vertices, found again
/// by position after `i_overlay` (which moves a vertex by at most its grid
/// step, far below [`MATCH_PT`]): a vertex it adds where outlines cross is
/// not in it, and is a corner.
#[derive(Default)]
pub(crate) struct Directions {
    cells: std::collections::HashMap<(i64, i64), Vec<Vertex>>,
}

/// How far an output vertex may be from the operand vertex it is.
const MATCH_PT: f64 = 1e-3;

impl Directions {
    fn cell(p: [f64; 2]) -> (i64, i64) {
        (
            (p[0] / MATCH_PT).floor() as i64,
            (p[1] / MATCH_PT).floor() as i64,
        )
    }

    fn add(&mut self, v: Vertex) {
        self.cells.entry(Self::cell(v.p)).or_default().push(v);
    }

    /// Record that the outline runs along `tangent` (either way) through
    /// `p`: a vertex added before the operands' own, so where one of
    /// theirs is at the same place this one is found (`super::offset`'s
    /// pieces meet at such points).
    pub(crate) fn add_smooth(&mut self, p: [f64; 2], tangent: [f64; 2]) {
        self.add(Vertex {
            p,
            tangent: unit(tangent),
        });
    }

    /// The direction (either way) of the operand vertex nearest `p` within
    /// [`MATCH_PT`]; `None` for a corner or no match.
    fn at(&self, p: [f64; 2]) -> Option<[f64; 2]> {
        let (cx, cy) = Self::cell(p);
        let mut best: Option<(f64, Option<[f64; 2]>)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for v in self.cells.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    let d = len(sub(v.p, p));
                    if d <= MATCH_PT && best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, v.tangent));
                    }
                }
            }
        }
        best.and_then(|(_, t)| t)
    }
}

fn options() -> OverlayOptions<f64> {
    OverlayOptions {
        min_output_area: MIN_RESULT_AREA_PT2,
        ..OverlayOptions::default()
    }
}

/// An operand's subpaths flattened into polygons (those of three vertices
/// or more), the first step of [`normalise`]; their vertices' directions
/// go into `directions`.
pub(crate) fn flatten_operand(
    operand: &Operand,
    budget: &mut usize,
    directions: &mut Directions,
) -> Result<Vec<Contour>, BooleanError> {
    let mut contours: Vec<Contour> = Vec::with_capacity(operand.subpaths.len());
    for s in &operand.subpaths {
        let vertices = flatten_vertices(s, FLATTEN_TOLERANCE_PT, budget)?;
        if vertices.len() >= 3 {
            contours.push(vertices.iter().map(|v| v.p).collect());
            for v in vertices {
                directions.add(v);
            }
        }
    }
    Ok(contours)
}

/// An operand's outlines under its own rule, as `i_overlay` shapes (outer
/// contours one way, holes the other); its vertices' directions go into
/// `directions`.
pub(crate) fn normalise(
    operand: &Operand,
    budget: &mut usize,
    directions: &mut Directions,
) -> Result<Shapes, BooleanError> {
    let contours = flatten_operand(operand, budget, directions)?;
    if contours.is_empty() {
        return Ok(Vec::new());
    }
    let rule = match operand.fill_rule {
        FillRule::Nonzero => OverlayFill::NonZero,
        FillRule::Evenodd => OverlayFill::EvenOdd,
    };
    Ok(
        FloatOverlay::with_subj_custom(&contours, options(), Default::default())
            .overlay(OverlayRule::Subject, rule),
    )
}

/// `a` and `b`, each normalised, overlaid by `rule` under `nonzero`.
pub(crate) fn overlay(a: &Shapes, b: &Shapes, rule: OverlayRule) -> Shapes {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Vec::new(),
        // The overlay of nothing with something, without i_overlay.
        (true, false) => match rule {
            OverlayRule::Union | OverlayRule::Xor => b.clone(),
            _ => Vec::new(),
        },
        (false, true) => match rule {
            OverlayRule::Intersect => Vec::new(),
            _ => a.clone(),
        },
        (false, false) => {
            FloatOverlay::with_subj_and_clip_custom(a, b, options(), Default::default())
                .overlay(rule, OverlayFill::NonZero)
        }
    }
}

/// The polygons of `op` over `operands`, bottom first, before the refit:
/// `i_overlay`'s shapes, each an outer contour and its holes, and the
/// operands' curve directions.
fn overlay_all(op: BooleanOp, operands: &[Operand]) -> Result<(Shapes, Directions), BooleanError> {
    if operands.len() < 2 {
        return Err(BooleanError::new(
            BooleanErrorKind::TooFew,
            format!("{} needs at least two paths or rectangles", op.name()),
        ));
    }
    if operands
        .iter()
        .any(|o| o.subpaths.iter().any(|s| !s.closed))
    {
        return Err(BooleanError::new(
            BooleanErrorKind::OpenSubpath,
            format!(
                "{} needs closed shapes; an operand has an open subpath (close it first)",
                op.name()
            ),
        ));
    }
    let mut budget = MAX_FLATTENED_VERTICES;
    let mut directions = Directions::default();
    let mut shapes = operands
        .iter()
        .map(|o| normalise(o, &mut budget, &mut directions))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter();
    let first = shapes.next().unwrap_or_default();
    let result = shapes.fold(first, |acc, next| overlay(&acc, &next, op.rule()));
    Ok((result, directions))
}

// --- Refit --------------------------------------------------------------------

fn point(p: [f64; 2]) -> Point {
    Point::new(p[0], p[1])
}

fn xy(p: Point) -> [f64; 2] {
    [p.x, p.y]
}

/// The direction of the curve at each vertex of output contour `c`, along
/// `c`: the operand's direction where the vertex is one of its smooth
/// ones and the chords on both sides leave it as a flattening's chords do;
/// `None` (a corner) otherwise. A chord of length `l` within `tol` of its
/// curve turns from the curve's direction at its end by about `4·tol/l`
/// (exactly so on a circle), so each side may differ by `6·tol/l`, or by
/// [`REFIT_ANGLE_THRESH`] when that is more: a vertex where the outline
/// turns onto another operand's chord is a corner.
fn contour_directions(c: &[[f64; 2]], directions: &Directions) -> Vec<Option<[f64; 2]>> {
    let n = c.len();
    (0..n)
        .map(|i| {
            let t = directions.at(c[i])?;
            let (da, db) = (sub(c[i], c[(i + n - 1) % n]), sub(c[(i + 1) % n], c[i]));
            let allowed =
                |d: [f64; 2]| (6.0 * FLATTEN_TOLERANCE_PT / len(d)).max(REFIT_ANGLE_THRESH);
            let (a, b) = (unit(da)?, unit(db)?);
            let t = if t[0] * (a[0] + b[0]) + t[1] * (a[1] + b[1]) < 0.0 {
                [-t[0], -t[1]]
            } else {
                t
            };
            (same_way(a, t, allowed(da)) && same_way(t, b, allowed(db))).then_some(t)
        })
        .collect()
}

/// `c` as a closed G1 spline from vertex `start`: each chord a cubic whose
/// handles, a third of the chord long, follow the curve's direction at its
/// ends (`tangents`), or the chord itself at a corner. This is the smooth
/// input `kurbo`'s fit needs; the chords' own directions would be off by
/// half a flattening step's turn at every vertex.
fn spline_path(c: &[[f64; 2]], tangents: &[Option<[f64; 2]>], start: usize) -> BezPath {
    let n = c.len();
    let mut path = BezPath::new();
    path.move_to(point(c[start]));
    for k in 0..n {
        let (i, j) = ((start + k) % n, (start + k + 1) % n);
        let (a, b) = (c[i], c[j]);
        let l = len(sub(b, a));
        let chord = unit(sub(b, a)).unwrap_or([0.0, 0.0]);
        let (ta, tb) = (tangents[i].unwrap_or(chord), tangents[j].unwrap_or(chord));
        let h = l / 3.0;
        path.curve_to(
            point([a[0] + ta[0] * h, a[1] + ta[1] * h]),
            point([b[0] - tb[0] * h, b[1] - tb[1] * h]),
            point(b),
        );
    }
    path.close_path();
    path
}

/// Whether cubic `p0 c1 c2 p3` is straight: both controls within 1e-9 pt of
/// the chord and between its ends.
fn is_straight(p0: [f64; 2], c1: [f64; 2], c2: [f64; 2], p3: [f64; 2]) -> bool {
    let d = sub(p3, p0);
    let l = len(d);
    if l == 0.0 {
        return c1 == p0 && c2 == p0;
    }
    [c1, c2].iter().all(|c| {
        let v = sub(*c, p0);
        let along = (v[0] * d[0] + v[1] * d[1]) / l;
        let off = (v[0] * d[1] - v[1] * d[0]).abs() / l;
        off <= 1e-9 * l.max(1.0) && (0.0..=l).contains(&along)
    })
}

/// The cubic `p` split at `t = 0.5`.
fn halves(p: [[f64; 2]; 4]) -> ([[f64; 2]; 4], [[f64; 2]; 4]) {
    let mid = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let (a, b, c) = (mid(p[0], p[1]), mid(p[1], p[2]), mid(p[2], p[3]));
    let (d, e) = (mid(a, b), mid(b, c));
    let m = mid(d, e);
    ([p[0], a, d, m], [m, e, c, p[3]])
}

/// The node modes of a refit: `symmetric` or `smooth` where the handles
/// are on one line through the anchor (within 1e-6 of their lengths),
/// `corner` otherwise.
fn infer_mode(node: &PathNode) -> NodeMode {
    let (Some(a), Some(b)) = (node.in_handle, node.out_handle) else {
        return NodeMode::Corner;
    };
    let (u, v) = (sub(a, node.p), sub(b, node.p));
    let (lu, lv) = (len(u), len(v));
    let cross = u[0] * v[1] - u[1] * v[0];
    let dot = u[0] * v[0] + u[1] * v[1];
    let eps = 1e-6;
    if dot >= 0.0 || cross.abs() > eps * lu * lv {
        NodeMode::Corner
    } else if (lu - lv).abs() <= eps * lu.max(lv) {
        NodeMode::Symmetric
    } else {
        NodeMode::Smooth
    }
}

/// The closed subpath of a refit `path` (one `MoveTo` … `ClosePath`): a
/// straight cubic becomes a line, the last node is merged into the first
/// when they meet, and a single closed segment is split in two so the
/// subpath has two nodes. `None` when nothing with area is left.
fn subpath_of(path: &BezPath) -> Option<Subpath> {
    let mut nodes: Vec<PathNode> = Vec::new();
    let corner = |p| PathNode::corner(0, p);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => nodes.push(corner(xy(p))),
            PathEl::QuadTo(q, p) => {
                // A quadratic is exactly the cubic of its 2/3 points.
                let last = nodes.last_mut()?;
                let (q, p) = (xy(q), xy(p));
                last.out_handle = Some([0, 1].map(|i| last.p[i] + 2.0 / 3.0 * (q[i] - last.p[i])));
                let mut n = corner(p);
                n.in_handle = Some([0, 1].map(|i| p[i] + 2.0 / 3.0 * (q[i] - p[i])));
                nodes.push(n);
            }
            PathEl::CurveTo(c1, c2, p) => {
                let last = nodes.last_mut()?;
                let (c1, c2, p) = (xy(c1), xy(c2), xy(p));
                let mut n = corner(p);
                if !is_straight(last.p, c1, c2, p) {
                    last.out_handle = Some(c1).filter(|c| *c != last.p);
                    n.in_handle = Some(c2).filter(|c| *c != p);
                }
                nodes.push(n);
            }
            PathEl::ClosePath => {}
        }
    }
    let first = nodes.first()?.p;
    if nodes.len() > 1 && len(sub(nodes.last()?.p, first)) <= 1e-9 {
        let last = nodes.pop()?;
        nodes[0].in_handle = last.in_handle;
    }
    if nodes.len() == 1 {
        // One closed cubic from the node back to itself: split it.
        let n = &nodes[0];
        let (Some(o), Some(i)) = (n.out_handle, n.in_handle) else {
            return None;
        };
        let (a, b) = halves([n.p, o, i, n.p]);
        nodes[0].out_handle = Some(a[1]);
        nodes[0].in_handle = Some(b[2]);
        let mut m = corner(a[3]);
        m.in_handle = Some(a[2]);
        m.out_handle = Some(b[1]);
        nodes.push(m);
    }
    if nodes.len() < 2 {
        return None;
    }
    for node in &mut nodes {
        node.mode = infer_mode(node);
    }
    Some(Subpath {
        closed: true,
        nodes,
    })
}

fn segment_distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = sub(b, a);
    let l2 = d[0] * d[0] + d[1] * d[1];
    let t = if l2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0)
    };
    len(sub(p, [a[0] + t * d[0], a[1] + t * d[1]]))
}

/// An upper bound of the largest distance from the vertices and edge
/// midpoints of closed polygon `from` to closed polygon `to`, both running
/// the same way from about the same start: each point is measured against
/// a window of `to`'s edges after the previous nearest, and against all of
/// them only when the window is further than `budget`. The first point
/// further than `stop` after a full scan ends the measure (its distance is
/// returned, a lower bound of the worst): a refit is refused either way,
/// and one full scan per point of a long outline would be quadratic.
fn directed_distance(from: &[[f64; 2]], to: &[[f64; 2]], budget: f64, stop: f64) -> f64 {
    let (n, m) = (from.len(), to.len());
    if n == 0 || m == 0 {
        return f64::INFINITY;
    }
    let nearest = |p: [f64; 2], range: &mut dyn Iterator<Item = usize>| {
        range.fold((f64::INFINITY, 0), |best, j| {
            let j = j % m;
            let d = segment_distance(p, to[j], to[(j + 1) % m]);
            if d < best.0 { (d, j) } else { best }
        })
    };
    let back = 8.min(m);
    let ahead = (back + 64).min(m);
    let mut cursor = 0usize;
    let mut worst: f64 = 0.0;
    for i in 0..n {
        let (a, b) = (from[i], from[(i + 1) % n]);
        for p in [a, [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]] {
            let (mut d, mut j) = nearest(p, &mut (0..ahead).map(|k| cursor + m - back + k));
            if d > budget {
                (d, j) = nearest(p, &mut (0..m));
                if d > stop {
                    return d;
                }
            }
            cursor = j;
            worst = worst.max(d);
        }
    }
    worst
}

/// A refit flattened within `tol` as one polygon.
fn flatten_refit(subpath: &Subpath, tol: f64) -> Contour {
    let mut budget = usize::MAX;
    flatten_closed(subpath, tol, &mut budget).unwrap_or_default()
}

/// The refit of one `i_overlay` contour and its measured error: the
/// distance between the refit and the polyline both ways, plus both
/// flattening tolerances.
fn refit_contour(c: &[[f64; 2]], directions: &Directions, accuracy: f64) -> Option<(Subpath, f64)> {
    let tangents = contour_directions(c, directions);
    // Start at a corner when there is one, so no node is spent mid-curve.
    let start = tangents.iter().position(Option::is_none).unwrap_or(0);
    let options = SimplifyOptions::default().angle_thresh(REFIT_ANGLE_THRESH);
    let fitted = simplify_bezpath(spline_path(c, &tangents, start), accuracy, &options);
    let subpath = subpath_of(&fitted)?;
    let measured = flatten_refit(&subpath, MEASURE_TOLERANCE_PT);
    let rotated: Contour = (0..c.len()).map(|i| c[(start + i) % c.len()]).collect();
    let budget = MAX_BOOLEAN_ERROR_PT;
    let distance = directed_distance(&rotated, &measured, budget, budget)
        .max(directed_distance(&measured, &rotated, budget, budget));
    Some((
        subpath,
        distance + MEASURE_TOLERANCE_PT + FLATTEN_TOLERANCE_PT,
    ))
}

/// A boolean's result: the subpaths, node ids from 1, always under
/// [`FillRule::Evenodd`], and the largest measured error of its refit, in
/// points (at most [`MAX_BOOLEAN_ERROR_PT`]).
#[derive(Debug, Clone, PartialEq)]
pub struct BooleanResult {
    pub subpaths: Vec<Subpath>,
    pub error_pt: f64,
}

impl BooleanResult {
    /// The result as a path kind, under `evenodd`.
    pub fn kind(&self) -> ArtKind {
        ArtKind::Path {
            subpaths: self.subpaths.clone(),
            fill_rule: FillRule::Evenodd,
        }
    }
}

/// `op` over `operands`, bottom first (see the module documentation).
pub fn boolean(op: BooleanOp, operands: &[Operand]) -> Result<BooleanResult, BooleanError> {
    let (shapes, directions) = overlay_all(op, operands)?;
    refit_shapes(&shapes, &directions, op.name(), MAX_BOOLEAN_ERROR_PT)
}

/// Steps 4 to 6 of the pipeline over `shapes` (an overlay's result): each
/// contour refitted as curves along `directions` and measured, within
/// `budget` points (at most [`MAX_BOOLEAN_ERROR_PT`]). An empty result is
/// [`BooleanErrorKind::EmptyResult`], a contour over budget
/// [`BooleanErrorKind::Precision`]; `what` names the operation in their
/// messages. The offset and outline stroke of `super::offset` (#889) share
/// it.
pub(crate) fn refit_shapes(
    shapes: &Shapes,
    directions: &Directions,
    what: &str,
    budget: f64,
) -> Result<BooleanResult, BooleanError> {
    let contours: Vec<&Contour> = shapes.iter().flatten().filter(|c| c.len() >= 3).collect();
    let area: f64 = shapes
        .iter()
        .flatten()
        .map(|c| polygon_area(c))
        .sum::<f64>()
        .abs();
    if contours.is_empty() || area < MIN_RESULT_AREA_PT2 {
        return Err(BooleanError::new(
            BooleanErrorKind::EmptyResult,
            format!("{what} leaves nothing: the result is empty or has no area"),
        ));
    }
    let mut subpaths = Vec::with_capacity(contours.len());
    let mut worst: f64 = 0.0;
    for c in contours {
        let fit = refit_contour(c, directions, REFIT_ACCURACY_PT)
            .filter(|(_, e)| *e <= budget)
            .or_else(|| refit_contour(c, directions, REFIT_RETRY_ACCURACY_PT));
        match fit {
            Some((s, e)) if e <= budget => {
                worst = worst.max(e);
                subpaths.push(s);
            }
            Some((_, e)) => {
                return Err(BooleanError::new(
                    BooleanErrorKind::Precision,
                    format!(
                        "{what}: the curves cannot be refitted within {budget} pt \
                         (measured {e:.3} pt or more); nothing was changed"
                    ),
                ));
            }
            // The refit of a contour of no area holds no subpath, and adds
            // nothing; a contour with area that the refit loses is refused,
            // since the measure never saw it.
            None if polygon_area(c).abs() < MIN_RESULT_AREA_PT2 => {}
            None => {
                return Err(BooleanError::new(
                    BooleanErrorKind::Precision,
                    format!(
                        "{what}: a contour of {:.6} pt² could not be refitted; nothing was changed",
                        polygon_area(c).abs()
                    ),
                ));
            }
        }
    }
    if subpaths.is_empty() {
        return Err(BooleanError::new(
            BooleanErrorKind::EmptyResult,
            format!("{what} leaves nothing with area"),
        ));
    }
    let total: usize = subpaths.iter().map(|s| s.nodes.len()).sum();
    if total > MAX_PATH_NODES {
        return Err(too_many_nodes(total));
    }
    renumber(&mut subpaths);
    validate_subpaths(&subpaths).map_err(|e| {
        BooleanError::new(
            BooleanErrorKind::Precision,
            format!("{what}: the result is not a valid path: {e}"),
        )
    })?;
    Ok(BooleanResult {
        subpaths,
        error_pt: worst,
    })
}

#[cfg(test)]
mod tests;
