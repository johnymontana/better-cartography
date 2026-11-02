//! The area a stroke paints, as `i_overlay` shapes (#889): the band an
//! offset adds or removes and the outline of a stroke slot.
//!
//! `kurbo::stroke` fills its outline under `nonzero`, and the winding of a
//! swept line cancels where the half-width passes a curve's centre of
//! curvature: stroking a whole r50 circle 120 pt wide leaves an r10 hole
//! that a disc swept round it covers. So the band is built as a union of
//! pieces, each normalised under `nonzero` on its own (where a negative
//! winding still fills) before they are united:
//!
//! - a line segment's band is its exact rectangle;
//! - a curve is cut where it has turned by [`MAX_PIECE_TURN`], and each
//!   piece's band is `kurbo`'s outline of it alone with butt ends: its
//!   parallel curves are cubics fitted within the stroke tolerance, and a
//!   piece that turns that little cannot sweep a point both ways across
//!   one centre of curvature;
//! - where the half-width reaches a piece's radius of curvature its
//!   parallel curve folds, and points next to the fold can still cancel;
//!   rectangles along the piece's flattening, which keep
//!   [`FILL_MARGIN_PT`] inside the band, cover them, so such a point can
//!   only be missed within that margin (plus the flattening's 0.005 pt) of
//!   the band's edge;
//! - corners take the join (a disc for `round`, the bevel triangle, or the
//!   miter kite where the miter is at most the limit times the width), and
//!   the open ends of a line take the caps (a half disc, a square or
//!   nothing); joins and caps reach [`OVERLAP_PT`] back into the bands they
//!   meet, so they overlap rather than abut.
//!
//! Pieces that meet at a smooth junction share its edge: their anchors are
//! welded to one position (within [`WELD_PT`]), all passes run on one
//! integer grid, and the junction's direction is recorded so the refit
//! keeps the outline smooth there.
//!
//! Every piece is in the space of the stroked subpaths and is mapped
//! through the transform before it is flattened, so the measure is in the
//! parent's space.

use std::f64::consts::PI;

use i_overlay::core::fill_rule::FillRule as OverlayFill;
use i_overlay::core::overlay::ShapeType;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::overlay::{FloatOverlay, OverlayOptions};
use i_overlay::i_float::adapter::FloatPointAdapter;
use i_overlay::i_float::float::rect::FloatRect;
use kurbo::{BezPath, Cap, Join, PathEl, StrokeOpts};

use super::super::boolean::{
    self, BooleanError, Contour, Directions, FLATTEN_TOLERANCE_PT, MIN_RESULT_AREA_PT2, Operand,
    Shapes,
};
use super::super::path::{Segment, cubic_point};
use super::super::transform::Affine;
use super::super::{FillRule, NodeMode, PathNode, Subpath, apply_transform};
use super::StrokeStyle;
use crate::display_list::{LineCap, LineJoin};

type P = [f64; 2];
type Cubic = [P; 4];

/// The most a curve piece turns, in radians.
pub const MAX_PIECE_TURN: f64 = PI / 6.0;
/// How far inside the band the filler of a folding piece stays, in points.
pub const FILL_MARGIN_PT: f64 = 0.01;
/// A piece whose largest curvature times the half-width reaches this
/// may fold (a little below 1, since the curvature is sampled).
const FOLD_RATIO: f64 = 0.9;
/// A join whose kink moves the band's edge by less than this, in points,
/// is left out: the junction is smooth.
const MIN_JOIN_PT: f64 = 1e-4;
/// How far joins and caps reach back into the bands they meet, in points.
pub const OVERLAP_PT: f64 = 1e-3;
/// Anchors of different pieces closer than this, in points, are one.
pub const WELD_PT: f64 = 1e-6;

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn scale(a: P, k: f64) -> P {
    [a[0] * k, a[1] * k]
}

fn len(a: P) -> f64 {
    a[0].hypot(a[1])
}

fn unit(a: P) -> Option<P> {
    let l = len(a);
    (l > 1e-12 && l.is_finite()).then(|| scale(a, 1.0 / l))
}

/// `a` turned a quarter turn (from x towards y).
fn normal(t: P) -> P {
    [-t[1], t[0]]
}

fn cross(a: P, b: P) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn controls(segment: Segment) -> Cubic {
    match segment {
        Segment::Line(a, b) => [a, a, b, b],
        Segment::Cubic(a, b, c, d) => [a, b, c, d],
    }
}

fn degenerate(segment: &Segment) -> bool {
    match *segment {
        Segment::Line(a, b) => a == b,
        Segment::Cubic(a, b, c, d) => a == b && b == c && c == d,
    }
}

/// A segment's direction where it starts (`end` false) or ends.
fn tangent(segment: Segment, end: bool) -> Option<P> {
    let [p0, p1, p2, p3] = controls(segment);
    if end {
        unit(sub(p3, p2))
            .or_else(|| unit(sub(p3, p1)))
            .or_else(|| unit(sub(p3, p0)))
    } else {
        unit(sub(p1, p0))
            .or_else(|| unit(sub(p2, p0)))
            .or_else(|| unit(sub(p3, p0)))
    }
}

/// The first and second derivatives of cubic `c` at `t`.
fn derivatives(c: Cubic, t: f64) -> (P, P) {
    let m = 1.0 - t;
    let d = [sub(c[1], c[0]), sub(c[2], c[1]), sub(c[3], c[2])];
    let first = [0, 1].map(|i| 3.0 * (m * m * d[0][i] + 2.0 * m * t * d[1][i] + t * t * d[2][i]));
    let second = [0, 1].map(|i| 6.0 * (m * (d[1][i] - d[0][i]) + t * (d[2][i] - d[1][i])));
    (first, second)
}

/// How far cubic `c` turns: the sum of the angles between its directions
/// at 64 steps.
fn turning(c: Cubic) -> f64 {
    let mut total = 0.0;
    let mut last: Option<P> = None;
    for k in 0..=64 {
        let Some(t) = unit(derivatives(c, k as f64 / 64.0).0) else {
            continue;
        };
        if let Some(l) = last {
            total += cross(l, t).atan2(dot(l, t)).abs();
        }
        last = Some(t);
    }
    total
}

/// The largest curvature of cubic `c` at 65 steps (0 where it has no
/// direction).
fn max_curvature(c: Cubic) -> f64 {
    (0..=64)
        .map(|k| {
            let (d1, d2) = derivatives(c, k as f64 / 64.0);
            let speed = len(d1);
            if speed < 1e-12 {
                0.0
            } else {
                cross(d1, d2).abs() / (speed * speed * speed)
            }
        })
        .fold(0.0, f64::max)
}

/// The part of cubic `c` from `t0` to `t1`.
fn part(c: Cubic, t0: f64, t1: f64) -> Cubic {
    fn split(c: Cubic, t: f64) -> (Cubic, Cubic) {
        let lerp = |a: P, b: P| add(a, scale(sub(b, a), t));
        let (ab, bc, cd) = (lerp(c[0], c[1]), lerp(c[1], c[2]), lerp(c[2], c[3]));
        let (abc, bcd) = (lerp(ab, bc), lerp(bc, cd));
        let m = lerp(abc, bcd);
        ([c[0], ab, abc, m], [m, bcd, cd, c[3]])
    }
    let left = if t1 < 1.0 { split(c, t1).0 } else { c };
    if t0 <= 0.0 {
        left
    } else {
        split(left, t0 / t1).1
    }
}

/// Cubic `c` cut into equal steps of `t` that each turn at most
/// [`MAX_PIECE_TURN`].
fn curve_pieces(c: Cubic) -> Vec<Cubic> {
    let n = (turning(c) / MAX_PIECE_TURN).ceil().clamp(1.0, 1024.0) as usize;
    let mut out = Vec::with_capacity(n);
    let mut start = c[0];
    for i in 0..n {
        let mut p = part(c, i as f64 / n as f64, (i + 1) as f64 / n as f64);
        // The pieces meet exactly.
        p[0] = start;
        if i + 1 == n {
            p[3] = c[3];
        }
        start = p[3];
        out.push(p);
    }
    out
}

fn corner(p: P) -> PathNode {
    PathNode::corner(0, p)
}

fn polygon(points: &[P]) -> Subpath {
    Subpath {
        closed: true,
        nodes: points.iter().map(|p| corner(*p)).collect(),
    }
}

/// The nodes of an arc of radius `r` round `c` from angle `a0` to `a1`
/// (radians, from x towards y), in `arcs` cubics; the last node is at
/// `a1`.
fn arc_nodes(c: P, r: f64, a0: f64, a1: f64, arcs: usize) -> Vec<PathNode> {
    let step = (a1 - a0) / arcs as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan() * r;
    let at = |a: f64| add(c, [r * a.cos(), r * a.sin()]);
    let dir = |a: f64| [-a.sin(), a.cos()];
    (0..=arcs)
        .map(|i| {
            let a = a0 + step * i as f64;
            let p = at(a);
            PathNode {
                id: 0,
                p,
                in_handle: (i > 0).then(|| sub(p, scale(dir(a), k))),
                out_handle: (i < arcs).then(|| add(p, scale(dir(a), k))),
                mode: NodeMode::Corner,
            }
        })
        .collect()
}

/// A disc of radius `r` round `c`, in 16 arcs (within 1e-7 of `r`
/// relative).
fn disc(c: P, r: f64) -> Subpath {
    let mut nodes = arc_nodes(c, r, 0.0, 2.0 * PI, 16);
    let last = nodes.pop().expect("17 nodes");
    nodes[0].in_handle = last.in_handle;
    Subpath {
        closed: true,
        nodes,
    }
}

/// The join at a corner `p` where the line arrives along `t_in` and leaves
/// along `t_out`, for a band `rho` either side, reaching `overlap` back
/// into both bands (see the module documentation); `None` where the line
/// turns too little to need one.
fn join(p: P, t_in: P, t_out: P, rho: f64, overlap: f64, style: &StrokeStyle) -> Option<Subpath> {
    let turn = cross(t_in, t_out).atan2(dot(t_in, t_out)).abs();
    if rho * turn < MIN_JOIN_PT {
        return None;
    }
    if style.join == LineJoin::Round {
        return Some(disc(p, rho));
    }
    // The line turns towards `normal`; its outer side is the other one.
    let side = if cross(t_in, t_out) > 0.0 { -1.0 } else { 1.0 };
    let (o_in, o_out) = (scale(normal(t_in), side), scale(normal(t_out), side));
    let (a, b) = (add(p, scale(o_in, rho)), add(p, scale(o_out, rho)));
    let (back, ahead) = (scale(t_in, -overlap), scale(t_out, overlap));
    let mut points = vec![add(p, back), add(a, back), a];
    let half = (turn / 2.0).cos();
    if style.join == LineJoin::Miter
        && half > 0.0
        && 1.0 / half <= style.miter_limit
        && let Some(bisector) = unit(add(o_in, o_out))
    {
        points.push(add(p, scale(bisector, rho / half)));
    }
    points.extend([b, add(b, ahead), add(p, ahead)]);
    Some(polygon(&points))
}

/// The cap at an open end `p` of a line leaving along `out` (pointing away
/// from the line), for a band `rho` either side, reaching `overlap` back
/// into the band.
fn cap(p: P, out: P, rho: f64, overlap: f64, style: &StrokeStyle) -> Option<Subpath> {
    let n = normal(out);
    let back = scale(out, -overlap);
    let (l, r) = (add(p, scale(n, rho)), sub(p, scale(n, rho)));
    match style.cap {
        LineCap::Butt => None,
        LineCap::Square => {
            let ahead = scale(out, rho);
            Some(polygon(&[
                add(l, back),
                add(l, ahead),
                add(r, ahead),
                add(r, back),
            ]))
        }
        LineCap::Round => {
            // A half disc from one side round the front to the other.
            let a = n[1].atan2(n[0]);
            let mut nodes = arc_nodes(p, rho, a, a - PI, 8);
            nodes.extend([corner(add(r, back)), corner(add(l, back))]);
            Some(Subpath {
                closed: true,
                nodes,
            })
        }
    }
}

/// A zero-length line's mark: a disc for round caps, a square for square
/// ones (on the axes, as Skia draws it), nothing for butt.
fn dot_mark(p: P, rho: f64, style: &StrokeStyle) -> Option<Subpath> {
    match style.cap {
        LineCap::Butt => None,
        LineCap::Round => Some(disc(p, rho)),
        LineCap::Square => Some(polygon(&[
            [p[0] - rho, p[1] - rho],
            [p[0] + rho, p[1] - rho],
            [p[0] + rho, p[1] + rho],
            [p[0] - rho, p[1] + rho],
        ])),
    }
}

/// The band of a straight segment: its rectangle.
fn rectangle(a: P, b: P, rho: f64) -> Option<Subpath> {
    let n = scale(normal(unit(sub(b, a))?), rho);
    Some(polygon(&[add(a, n), add(b, n), sub(b, n), sub(a, n)]))
}

/// `kurbo`'s outline of a curve piece alone, butt-ended, `rho` either
/// side, within `tolerance`; its closed subpaths, node ids 0.
fn swept(c: Cubic, rho: f64, tolerance: f64) -> Vec<Subpath> {
    let pt = |p: P| kurbo::Point::new(p[0], p[1]);
    let mut path = BezPath::new();
    path.move_to(pt(c[0]));
    path.curve_to(pt(c[1]), pt(c[2]), pt(c[3]));
    let stroke = kurbo::Stroke::new(2.0 * rho)
        .with_caps(Cap::Butt)
        .with_join(Join::Round);
    subpaths_of(&kurbo::stroke(
        path,
        &stroke,
        &StrokeOpts::default(),
        tolerance,
    ))
}

/// The steps of `t` that keep the chords of `c` within `tol` of it.
fn steps(c: Cubic, tol: f64) -> usize {
    let d1 = sub(sub(c[2], c[1]), sub(c[1], c[0]));
    let d2 = sub(sub(c[3], c[2]), sub(c[2], c[1]));
    let second = 6.0 * len(d1).max(len(d2));
    (second / (8.0 * tol))
        .sqrt()
        .ceil()
        .clamp(1.0, f64::from(1u32 << 16)) as usize
}

/// The sweep of curve piece `c`'s normals on the side of its centres of
/// curvature, each as far as its centre and at most `rho − flatten −
/// margin`: quadrilaterals between the piece's flattening (within
/// `flatten`) and those ends. A point the folded parallel curve cancels is
/// swept positively by a normal short of its centre, so it is in this
/// sweep, which never folds and stays `margin` inside the band (see the
/// module documentation).
fn filler(c: Cubic, rho: f64, flatten: f64, margin: f64) -> Vec<Subpath> {
    let r = rho - flatten - margin;
    if r <= 0.0 {
        return Vec::new();
    }
    let n = steps(c, flatten);
    // Each sample: where it is, and where its normal ends (towards its
    // centre of curvature, the curvature's sign).
    let samples: Vec<Option<(P, P, f64)>> = (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let (d1, d2) = derivatives(c, t);
            let speed = len(d1);
            let p = cubic_point(c, t);
            let k = cross(d1, d2) / (speed * speed * speed);
            let towards = scale(normal(unit(d1)?), k.signum());
            let reach = if k == 0.0 { r } else { (1.0 / k.abs()).min(r) };
            k.is_finite()
                .then(|| (p, add(p, scale(towards, reach)), k.signum()))
        })
        .collect();
    samples
        .windows(2)
        .filter_map(|w| match (w[0], w[1]) {
            (Some((a, ea, sa)), Some((b, eb, sb))) if sa == sb && sa != 0.0 => {
                Some(polygon(&[a, b, eb, ea]))
            }
            _ => None,
        })
        .collect()
}

/// The subpaths of a `kurbo` outline, each closed (they are filled): a
/// quadratic is the cubic of its 2/3 points; node ids 0. A subpath of fewer
/// than two nodes, or with a non-finite point, is dropped.
pub(crate) fn subpaths_of(path: &BezPath) -> Vec<Subpath> {
    let mut out: Vec<Subpath> = Vec::new();
    let mut nodes: Vec<PathNode> = Vec::new();
    let flush = |nodes: &mut Vec<PathNode>, out: &mut Vec<Subpath>| {
        let finite = nodes.iter().all(|n| {
            [Some(n.p), n.in_handle, n.out_handle]
                .into_iter()
                .flatten()
                .all(|p| p[0].is_finite() && p[1].is_finite())
        });
        if nodes.len() >= 2 && finite {
            out.push(Subpath {
                closed: true,
                nodes: std::mem::take(nodes),
            });
        }
        nodes.clear();
    };
    let xy = |p: kurbo::Point| [p.x, p.y];
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                flush(&mut nodes, &mut out);
                nodes.push(corner(xy(p)));
            }
            PathEl::LineTo(p) => nodes.push(corner(xy(p))),
            PathEl::QuadTo(q, p) => {
                let Some(last) = nodes.last_mut() else {
                    continue;
                };
                let (q, p) = (xy(q), xy(p));
                last.out_handle = Some(add(last.p, scale(sub(q, last.p), 2.0 / 3.0)));
                let mut n = corner(p);
                n.in_handle = Some(add(p, scale(sub(q, p), 2.0 / 3.0)));
                nodes.push(n);
            }
            PathEl::CurveTo(c1, c2, p) => {
                let Some(last) = nodes.last_mut() else {
                    continue;
                };
                last.out_handle = Some(xy(c1));
                let mut n = corner(xy(p));
                n.in_handle = Some(xy(c2));
                nodes.push(n);
            }
            PathEl::ClosePath => flush(&mut nodes, &mut out),
        }
    }
    flush(&mut nodes, &mut out);
    out
}

/// One run of a line: its segments (none of them a point), whether it
/// closes, and where it starts.
struct Run {
    segments: Vec<Segment>,
    closed: bool,
    start: P,
}

pub(crate) fn bez_path(subpaths: &[Subpath]) -> BezPath {
    let pt = |p: P| kurbo::Point::new(p[0], p[1]);
    let mut path = BezPath::new();
    for s in subpaths {
        let Some(first) = s.nodes.first() else {
            continue;
        };
        path.move_to(pt(first.p));
        for segment in s.segments() {
            match segment {
                Segment::Line(_, b) => path.line_to(pt(b)),
                Segment::Cubic(_, c1, c2, b) => path.curve_to(pt(c1), pt(c2), pt(b)),
            }
        }
        if s.closed {
            path.close_path();
        }
    }
    path
}

/// How many dashes `pattern` cuts from `subpaths`, counting no further
/// than `limit + 1` (`kurbo`'s dashing is lazy, so this is cheap however
/// fine the pattern).
pub(super) fn dash_count(subpaths: &[Subpath], pattern: &[f64], limit: usize) -> usize {
    kurbo::dash(bez_path(subpaths).iter(), 0.0, pattern)
        .filter(|el| matches!(el, PathEl::MoveTo(_)))
        .take(limit.saturating_add(1))
        .count()
}

/// The runs a stroke draws along `subpaths`: their own, or with `dash` the
/// dashes `kurbo` cuts from the start of each subpath (each an open run).
fn runs(subpaths: &[Subpath], dash: Option<&[f64]>) -> Vec<Run> {
    let Some(pattern) = dash else {
        return subpaths
            .iter()
            .filter_map(|s| {
                Some(Run {
                    segments: s.segments().filter(|g| !degenerate(g)).collect(),
                    closed: s.closed,
                    start: s.nodes.first()?.p,
                })
            })
            .collect();
    };
    let xy = |p: kurbo::Point| [p.x, p.y];
    let mut out: Vec<Run> = Vec::new();
    let mut last = [0.0, 0.0];
    let push = |out: &mut Vec<Run>, g: Segment| {
        if let Some(run) = out.last_mut()
            && !degenerate(&g)
        {
            run.segments.push(g);
        }
    };
    for el in kurbo::dash(bez_path(subpaths).iter(), 0.0, pattern) {
        match el {
            PathEl::MoveTo(p) => {
                last = xy(p);
                out.push(Run {
                    segments: Vec::new(),
                    closed: false,
                    start: last,
                });
            }
            PathEl::LineTo(p) => {
                push(&mut out, Segment::Line(last, xy(p)));
                last = xy(p);
            }
            PathEl::QuadTo(q, p) => {
                let (q, p) = (xy(q), xy(p));
                let c1 = add(last, scale(sub(q, last), 2.0 / 3.0));
                let c2 = add(p, scale(sub(q, p), 2.0 / 3.0));
                push(&mut out, Segment::Cubic(last, c1, c2, p));
                last = p;
            }
            PathEl::CurveTo(c1, c2, p) => {
                push(&mut out, Segment::Cubic(last, xy(c1), xy(c2), xy(p)));
                last = xy(p);
            }
            PathEl::ClosePath => {
                if let Some(run) = out.last_mut() {
                    let start = run.start;
                    run.closed = true;
                    push(&mut out, Segment::Line(last, start));
                    last = start;
                }
            }
        }
    }
    out
}

/// `s` running the positive way (by its anchors' signed area), so that
/// pieces united under `nonzero` add up.
fn oriented(mut s: Subpath) -> Subpath {
    let n = s.nodes.len();
    let area: f64 = (0..n)
        .map(|i| cross(s.nodes[i].p, s.nodes[(i + 1) % n].p))
        .sum();
    if area < 0.0 {
        s.nodes.reverse();
        for node in &mut s.nodes {
            std::mem::swap(&mut node.in_handle, &mut node.out_handle);
        }
    }
    s
}

/// Anchors welded within [`WELD_PT`]: the first one near a position
/// stands for all.
#[derive(Default)]
struct Weld {
    cells: std::collections::HashMap<(i64, i64), Vec<P>>,
}

impl Weld {
    fn cell(p: P) -> (i64, i64) {
        (
            (p[0] / WELD_PT).floor() as i64,
            (p[1] / WELD_PT).floor() as i64,
        )
    }

    fn find(&self, p: P) -> Option<P> {
        let (cx, cy) = Self::cell(p);
        (-1..=1)
            .flat_map(|dx| (-1..=1).map(move |dy| (cx + dx, cy + dy)))
            .filter_map(|c| self.cells.get(&c))
            .flatten()
            .find(|q| len(sub(**q, p)) <= WELD_PT)
            .copied()
    }

    /// `p`, or the anchor already standing for it.
    fn at(&mut self, p: P) -> P {
        if let Some(q) = self.find(p) {
            return q;
        }
        self.cells.entry(Self::cell(p)).or_default().push(p);
        p
    }

    /// `subpath` with every anchor welded; its handles move with it.
    fn subpath(&mut self, mut subpath: Subpath) -> Subpath {
        for node in &mut subpath.nodes {
            let q = self.at(node.p);
            let d = sub(q, node.p);
            if d != [0.0, 0.0] {
                node.p = q;
                node.in_handle = node.in_handle.map(|h| add(h, d));
                node.out_handle = node.out_handle.map(|h| add(h, d));
            }
        }
        subpath
    }
}

/// The pieces of a stroke, in the stroked subpaths' space.
#[derive(Default)]
struct Pieces {
    /// Simple shapes, united in one pass once turned one way.
    simple: Vec<Subpath>,
    /// Curve pieces that may fold, each normalised on its own.
    folding: Vec<Vec<Subpath>>,
    /// Points on the band's edges where pieces meet smoothly, and the
    /// direction there.
    smooth: Vec<(P, P)>,
}

impl Pieces {
    /// A smooth junction at `p` along `t`: both edges of the band.
    fn junction(&mut self, p: P, t: P, rho: f64) {
        let n = scale(normal(t), rho);
        self.smooth.push((add(p, n), t));
        self.smooth.push((sub(p, n), t));
    }
}

/// What a stroke paints along `subpaths`, which are in the space of
/// `transform`: the pieces of the module documentation, each mapped into
/// the parent's space, normalised and united. `tolerance` is `kurbo`'s,
/// in the subpaths' units; `unit` is one parent point in them. The
/// pieces' curve directions go into `directions`; their flattened
/// vertices count into `budget`.
pub(super) fn band(
    subpaths: &[Subpath],
    transform: &Affine,
    style: &StrokeStyle,
    tolerance: f64,
    unit: f64,
    budget: &mut usize,
    directions: &mut Directions,
) -> Result<Shapes, BooleanError> {
    let rho = style.width_pt / 2.0;
    let overlap = OVERLAP_PT * unit;
    let mut pieces = Pieces::default();
    for run in runs(subpaths, style.dash.as_deref()) {
        let segments = &run.segments;
        let Some((first, last)) = segments.first().zip(segments.last()) else {
            if !run.closed {
                pieces.simple.extend(dot_mark(run.start, rho, style));
            }
            continue;
        };
        for (i, g) in segments.iter().enumerate() {
            match *g {
                Segment::Line(a, b) => pieces.simple.extend(rectangle(a, b, rho)),
                Segment::Cubic(..) => {
                    let parts = curve_pieces(controls(*g));
                    for (k, piece) in parts.iter().enumerate() {
                        let outline = swept(*piece, rho, tolerance);
                        if max_curvature(*piece) * rho < FOLD_RATIO {
                            pieces.simple.extend(outline);
                        } else {
                            pieces.folding.push(outline);
                            pieces.simple.extend(filler(
                                *piece,
                                rho,
                                FLATTEN_TOLERANCE_PT * unit,
                                FILL_MARGIN_PT * unit,
                            ));
                        }
                        if k + 1 < parts.len()
                            && let Some(t) = tangent(
                                Segment::Cubic(piece[0], piece[1], piece[2], piece[3]),
                                true,
                            )
                        {
                            pieces.junction(piece[3], t, rho);
                        }
                    }
                }
            }
            let next = match (i + 1 < segments.len(), run.closed) {
                (true, _) => Some(segments[i + 1]),
                (false, true) => Some(segments[0]),
                (false, false) => None,
            };
            if let Some(next) = next
                && let (Some(t_in), Some(t_out)) = (tangent(*g, true), tangent(next, false))
            {
                let p = controls(*g)[3];
                match join(p, t_in, t_out, rho, overlap, style) {
                    Some(j) => pieces.simple.push(j),
                    None => pieces.junction(p, t_out, rho),
                }
            }
        }
        if !run.closed {
            if let Some(t) = tangent(*first, false) {
                pieces.simple.extend(cap(
                    controls(*first)[0],
                    scale(t, -1.0),
                    rho,
                    overlap,
                    style,
                ));
            }
            if let Some(t) = tangent(*last, true) {
                pieces
                    .simple
                    .extend(cap(controls(*last)[3], t, rho, overlap, style));
            }
        }
    }
    unite(pieces, transform, budget, directions)
}

/// `pieces` mapped through `transform`, welded, normalised (the simple
/// ones together, each folding one on its own) and united on one grid.
fn unite(
    pieces: Pieces,
    transform: &Affine,
    budget: &mut usize,
    directions: &mut Directions,
) -> Result<Shapes, BooleanError> {
    let mut weld = Weld::default();
    let mut map = |subpaths: Vec<Subpath>| -> Operand {
        Operand {
            subpaths: boolean::map_subpaths(&subpaths, transform)
                .into_iter()
                .map(|s| weld.subpath(s))
                .collect(),
            fill_rule: FillRule::Nonzero,
        }
    };
    let simple = map(pieces.simple.into_iter().map(oriented).collect());
    let folding: Vec<Operand> = pieces.folding.into_iter().map(&mut map).collect();
    // Junction directions first, so they win over the pieces' corners there.
    let [a, b, c, d, _, _] = *transform;
    for (p, t) in pieces.smooth {
        let at = apply_transform(transform, p);
        let at = weld.find(at).unwrap_or(at);
        directions.add_smooth(at, [a * t[0] + c * t[1], b * t[0] + d * t[1]]);
    }
    let mut sets: Vec<Vec<Contour>> = Vec::with_capacity(folding.len() + 1);
    sets.push(boolean::flatten_operand(&simple, budget, directions)?);
    for piece in &folding {
        sets.push(boolean::flatten_operand(piece, budget, directions)?);
    }
    let Some(rect) = FloatRect::with_iter(sets.iter().flatten().flatten()) else {
        return Ok(Vec::new());
    };
    // One grid for every pass, so pieces that meet along an edge meet
    // exactly and unite (each pass on its own grid leaves cracks).
    let adapter = FloatPointAdapter::<[f64; 2], f64>::new(rect);
    let options = OverlayOptions {
        min_output_area: MIN_RESULT_AREA_PT2,
        ..OverlayOptions::default()
    };
    let pass = |contours: &[Contour]| -> Shapes {
        if contours.is_empty() {
            return Vec::new();
        }
        let capacity = contours.iter().map(Vec::len).sum();
        FloatOverlay::new_custom(adapter.clone(), options, Default::default(), capacity)
            .unsafe_add_source(contours, ShapeType::Subject)
            .overlay(OverlayRule::Subject, OverlayFill::NonZero)
    };
    // Each pass runs outer contours one way and holes the other, so under
    // nonzero their union is what any of them covers.
    let united: Vec<Contour> = sets
        .iter()
        .flat_map(|set| pass(set).into_iter().flatten())
        .collect();
    Ok(pass(&united))
}
