//! The path kind (#842): open and closed subpaths of Bézier nodes, with a
//! fill rule, in the node's own space (page points, y down, ADR 0015).
//!
//! # Model
//!
//! A path is one or more [`Subpath`]s, each an ordered list of
//! [`PathNode`]s and whether it is closed. A node is an anchor `p` and two
//! optional handles, `in` (towards the previous node) and `out` (towards the
//! next). Handles are **absolute** coordinates in the node's own space, not
//! offsets from the anchor. A missing handle sits on its anchor.
//!
//! Between consecutive nodes `a` and `b` runs one cubic Bézier segment
//! `a.p, a.out, b.in, b.p` (a missing handle being the anchor it belongs
//! to); when both handles are missing it is a straight line. A closed
//! subpath has one more segment, from its last node back to its first
//! (`last.out, first.in`). An open subpath has no such segment: its first
//! node's `in` and last node's `out` are kept but draw nothing, as in
//! Illustrator. y points down, so a subpath whose nodes turn from +x
//! towards +y runs clockwise on the page.
//!
//! [`mode`](PathNode::mode) is the constraint node editing keeps between a
//! node's handles (#861): `corner` lets them move independently, `smooth`
//! keeps them on one line through the anchor, `symmetric` also keeps their
//! lengths equal. It does not change the geometry, and validation does not
//! check the handles against it; [`parse_svg_d`] infers it from them.
//!
//! [`id`](PathNode::id) is a node's identity within its path, unique across
//! all its subpaths, so node edits (#861) can name a node that moves. It is
//! not an index.
//!
//! # JSON
//!
//! ```json
//! {"type": "path", "fill_rule": "nonzero", "subpaths": [
//!   {"closed": false, "nodes": [
//!     {"id": 1, "p": [10.0, 10.0], "out": [40.0, 0.0], "mode": "corner"},
//!     {"id": 2, "p": [90.0, 10.0], "in": [60.0, 40.0], "mode": "corner"}]}]}
//! ```
//!
//! `fill_rule` (`"nonzero"` or `"evenodd"`) is `"nonzero"` when absent; a
//! missing handle is absent (or `null`); `mode` is `"corner"` when absent.
//!
//! # Bounds and validation
//!
//! [`bounds`] is exact: each segment's extremes are where its derivative is
//! zero (a quadratic in `t`), not its control points' hull. A path has 1 or
//! more subpaths, each of 2 or more nodes (a closed two-node subpath is a
//! lens, or a two-arc circle), at most [`MAX_PATH_NODES`] in all, every
//! coordinate finite and at most [`MAX_ART_EXTENT_PT`] in magnitude, node
//! ids unique.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::appearance::{AppearanceSlot, layer_items_with};
use super::{Appearance, ArtError, ArtField, MAX_ART_EXTENT_PT, apply_transform};
use crate::display_list::{self, Item, PathItem};

/// The most nodes one path holds, over all its subpaths.
pub const MAX_PATH_NODES: usize = 100_000;

/// Which areas of a path its fill paints.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum FillRule {
    /// Inside where the winding number is not zero (SVG `nonzero`).
    #[default]
    Nonzero,
    /// Inside where the winding number is odd (SVG `evenodd`).
    Evenodd,
}

impl FillRule {
    /// `"nonzero"` or `"evenodd"`.
    pub const fn name(self) -> &'static str {
        match self {
            FillRule::Nonzero => "nonzero",
            FillRule::Evenodd => "evenodd",
        }
    }
}

impl std::str::FromStr for FillRule {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "nonzero" => Ok(FillRule::Nonzero),
            "evenodd" => Ok(FillRule::Evenodd),
            other => Err(format!(
                "unknown fill rule {other:?}; one of nonzero, evenodd"
            )),
        }
    }
}

/// How node editing keeps a node's handles (#861); see the module
/// documentation.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum NodeMode {
    /// The handles move independently.
    #[default]
    Corner,
    /// The handles stay on one line through the anchor.
    Smooth,
    /// The handles stay on one line through the anchor, equally long.
    Symmetric,
}

/// One node of a subpath: its anchor and its handles, absolute in the
/// node's own space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathNode {
    /// Unique within the path, across its subpaths.
    pub id: u32,
    /// The anchor, `[x, y]`.
    pub p: [f64; 2],
    /// The handle towards the previous node; on the anchor when absent.
    #[serde(rename = "in", default, skip_serializing_if = "Option::is_none")]
    pub in_handle: Option<[f64; 2]>,
    /// The handle towards the next node; on the anchor when absent.
    #[serde(rename = "out", default, skip_serializing_if = "Option::is_none")]
    pub out_handle: Option<[f64; 2]>,
    #[serde(default)]
    pub mode: NodeMode,
}

impl PathNode {
    /// A corner node at `p` without handles.
    pub fn corner(id: u32, p: [f64; 2]) -> PathNode {
        PathNode {
            id,
            p,
            in_handle: None,
            out_handle: None,
            mode: NodeMode::Corner,
        }
    }

    /// The incoming handle, or the anchor.
    pub fn in_point(&self) -> [f64; 2] {
        self.in_handle.unwrap_or(self.p)
    }

    /// The outgoing handle, or the anchor.
    pub fn out_point(&self) -> [f64; 2] {
        self.out_handle.unwrap_or(self.p)
    }
}

/// One open or closed run of nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Subpath {
    /// Whether a segment runs from the last node back to the first.
    pub closed: bool,
    /// At least two.
    pub nodes: Vec<PathNode>,
}

/// One drawn piece of a subpath, between two of its nodes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    Line([f64; 2], [f64; 2]),
    Cubic([f64; 2], [f64; 2], [f64; 2], [f64; 2]),
}

fn segment(a: &PathNode, b: &PathNode) -> Segment {
    if a.out_handle.is_none() && b.in_handle.is_none() {
        Segment::Line(a.p, b.p)
    } else {
        Segment::Cubic(a.p, a.out_point(), b.in_point(), b.p)
    }
}

impl Subpath {
    /// The segments in order, the closing one last for a closed subpath.
    pub fn segments(&self) -> impl Iterator<Item = Segment> + '_ {
        let closing = match (self.closed, self.nodes.first(), self.nodes.last()) {
            (true, Some(first), Some(last)) if self.nodes.len() > 1 => Some(segment(last, first)),
            _ => None,
        };
        self.nodes
            .windows(2)
            .map(|w| segment(&w[0], &w[1]))
            .chain(closing)
    }
}

fn subpaths_error(message: String) -> Result<(), ArtError> {
    Err(ArtError::new(ArtField::Subpaths, message))
}

/// Check a path's geometry (see the module documentation): what
/// [`ArtKind::validate`](super::ArtKind::validate) checks of a path.
pub fn validate_subpaths(subpaths: &[Subpath]) -> Result<(), ArtError> {
    if subpaths.is_empty() {
        return subpaths_error("a path needs at least one subpath".into());
    }
    let total: usize = subpaths.iter().map(|s| s.nodes.len()).sum();
    if total > MAX_PATH_NODES {
        return subpaths_error(format!(
            "a path holds at most {MAX_PATH_NODES} nodes, not {total}"
        ));
    }
    let in_range = |v: &[f64; 2]| {
        v.iter()
            .all(|c| c.is_finite() && c.abs() <= MAX_ART_EXTENT_PT)
    };
    let mut ids = HashSet::with_capacity(total);
    for (i, subpath) in subpaths.iter().enumerate() {
        let n = i + 1;
        if subpath.nodes.len() < 2 {
            return subpaths_error(format!(
                "subpath {n} has {} node(s); a subpath needs at least 2",
                subpath.nodes.len()
            ));
        }
        for node in &subpath.nodes {
            let points = [Some(node.p), node.in_handle, node.out_handle];
            if !points.iter().flatten().all(in_range) {
                return subpaths_error(format!(
                    "node {} of subpath {n}: every coordinate must be finite and within \
                     ±{MAX_ART_EXTENT_PT} pt",
                    node.id
                ));
            }
            if !ids.insert(node.id) {
                return subpaths_error(format!("node id {} is used twice in the path", node.id));
            }
        }
    }
    Ok(())
}

/// The `t` in (0, 1) where one coordinate of a cubic with these control
/// values has a zero derivative: the roots of `a·t² + b·t + c`, in the
/// numerically stable form.
fn extrema(p0: f64, p1: f64, p2: f64, p3: f64) -> impl Iterator<Item = f64> {
    let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
    let b = 2.0 * (p0 - 2.0 * p1 + p2);
    let c = p1 - p0;
    let mut roots = [None, None];
    if a == 0.0 {
        if b != 0.0 {
            roots[0] = Some(-c / b);
        }
    } else {
        let disc = b * b - 4.0 * a * c;
        if disc >= 0.0 {
            let q = -0.5 * (b + b.signum() * disc.sqrt());
            roots[0] = Some(q / a);
            if q != 0.0 {
                roots[1] = Some(c / q);
            }
        }
    }
    roots.into_iter().flatten().filter(|t| *t > 0.0 && *t < 1.0)
}

/// The point at `t` of the cubic `p`.
pub fn cubic_point(p: [[f64; 2]; 4], t: f64) -> [f64; 2] {
    let m = 1.0 - t;
    let w = [m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t];
    [0, 1].map(|c| w[0] * p[0][c] + w[1] * p[1][c] + w[2] * p[2][c] + w[3] * p[3][c])
}

/// `[min_x, min_y, max_x, max_y]` of the path drawn through `transform`
/// ([`IDENTITY`](super::IDENTITY) for the node's own space): exact, from each
/// segment's end points and the extremes of its curve. An affine map takes a
/// cubic to the cubic of its mapped control points, so the bounds through a
/// rotation are as exact as without one.
pub fn bounds(subpaths: &[Subpath], transform: &[f64; 6]) -> [f64; 4] {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    let mut add = |p: [f64; 2]| {
        b = [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ];
    };
    let map = |p: [f64; 2]| apply_transform(transform, p);
    for subpath in subpaths {
        for segment in subpath.segments() {
            match segment {
                Segment::Line(a, z) => {
                    add(map(a));
                    add(map(z));
                }
                Segment::Cubic(p0, p1, p2, p3) => {
                    let p = [p0, p1, p2, p3].map(map);
                    add(p[0]);
                    add(p[3]);
                    for c in 0..2 {
                        for t in extrema(p[0][c], p[1][c], p[2][c], p[3][c]) {
                            add(cubic_point(p, t));
                        }
                    }
                }
            }
        }
    }
    if b[0].is_finite() { b } else { [0.0; 4] }
}

fn f32_point(p: [f64; 2]) -> [f32; 2] {
    [p[0] as f32, p[1] as f32]
}

/// The display-list path of the subpaths in the node's own space: per
/// subpath a `MoveTo` its first anchor, a `LineTo` or `CubicTo` per segment
/// and, when closed, the closing segment (a curve, or the straight line
/// `Close` draws) and `Close`.
pub fn to_ir_path(subpaths: &[Subpath], fill_rule: FillRule) -> display_list::Path {
    let mut path = display_list::Path::new();
    path.fill_rule = match fill_rule {
        FillRule::Nonzero => display_list::FillRule::NonZero,
        FillRule::Evenodd => display_list::FillRule::EvenOdd,
    };
    for subpath in subpaths {
        let Some(first) = subpath.nodes.first() else {
            continue;
        };
        path.move_to(f32_point(first.p));
        let count = subpath.nodes.len() - 1 + usize::from(subpath.closed);
        for (i, segment) in subpath.segments().enumerate() {
            let closing = subpath.closed && i + 1 == count;
            match segment {
                // `Close` draws the closing line itself.
                Segment::Line(_, _) if closing => {}
                Segment::Line(_, z) => {
                    path.line_to(f32_point(z));
                }
                Segment::Cubic(_, c1, c2, z) => {
                    path.cubic_to(f32_point(c1), f32_point(c2), f32_point(z));
                }
            }
        }
        if subpath.closed {
            path.close();
        }
    }
    path
}

/// The display-list items of a path with `appearance`, in the node's own
/// space (y down); the page compiler (`carto_render::page`, #840) puts them
/// under the node's transform, as it does a rectangle's. Its slots draw one
/// after another ([`layer_items`](super::appearance::layer_items), #866),
/// each as a node's fill and stroke always did: a fill paints the closed
/// subpaths only (an open subpath is a line, never an area); a stroke
/// outlines every subpath, centred, with the slot's caps and joins (miter
/// joins and butt caps, SVG's defaults, as a rectangle's, unless it says).
/// One path item for a plain fill under a plain stroke when every subpath
/// is closed or none is; with both, the fill of the closed ones under the
/// stroke of all, bottom first. Nothing when nothing paints it.
pub fn to_items(subpaths: &[Subpath], fill_rule: FillRule, appearance: &Appearance) -> Vec<Item> {
    to_items_with(
        subpaths,
        fill_rule,
        appearance,
        &mut AppearanceSlot::ir_paint,
    )
}

pub(super) fn to_items_with(
    subpaths: &[Subpath],
    fill_rule: FillRule,
    appearance: &Appearance,
    paint: &mut dyn FnMut(&AppearanceSlot) -> crate::display_list::Paint,
) -> Vec<Item> {
    let closed: Vec<Subpath> = subpaths.iter().filter(|s| s.closed).cloned().collect();
    let item = |subpaths: &[Subpath], fill, stroke| {
        Item::Path(PathItem {
            path: to_ir_path(subpaths, fill_rule),
            fill,
            stroke,
            feature: None,
        })
    };
    layer_items_with(
        appearance,
        paint,
        |fill, stroke| {
            let fill = fill.filter(|_| !closed.is_empty());
            if fill.is_none() && stroke.is_none() {
                return Vec::new();
            }
            // `fill` is only set when a subpath is closed.
            if fill.is_some() && closed.len() < subpaths.len() {
                let mut items = vec![item(&closed, fill, None)];
                if stroke.is_some() {
                    items.push(item(subpaths, None, stroke));
                }
                return items;
            }
            vec![item(subpaths, fill, stroke)]
        },
        |slot, ink| super::stroke_detail::items(subpaths, fill_rule, slot, ink),
    )
}

// --- SVG path data ------------------------------------------------------------

fn svg_error(message: String) -> ArtError {
    ArtError::new(ArtField::SvgD, message)
}

/// Reads the numbers and command letters of SVG path data.
struct Tokens<'a> {
    text: &'a [u8],
    at: usize,
}

impl Tokens<'_> {
    fn skip_separators(&mut self) {
        while self
            .text
            .get(self.at)
            .is_some_and(|c| c.is_ascii_whitespace() || *c == b',')
        {
            self.at += 1;
        }
    }

    /// The next command letter, if one is next.
    fn command(&mut self) -> Option<u8> {
        self.skip_separators();
        let c = *self.text.get(self.at)?;
        if c.is_ascii_alphabetic() && c != b'e' && c != b'E' {
            self.at += 1;
            Some(c)
        } else {
            None
        }
    }

    fn at_end(&mut self) -> bool {
        self.skip_separators();
        self.at >= self.text.len()
    }

    /// Whether a number is next.
    fn number_next(&mut self) -> bool {
        self.skip_separators();
        self.text
            .get(self.at)
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.'))
    }

    /// The next number, by the SVG grammar: `-1.5e3`, and `1.5.5` is two.
    fn number(&mut self) -> Result<f64, ArtError> {
        self.skip_separators();
        let start = self.at;
        let peek = |at: usize| self.text.get(at).copied();
        let mut at = self.at;
        if matches!(peek(at), Some(b'-' | b'+')) {
            at += 1;
        }
        let mut digits = 0;
        while peek(at).is_some_and(|c| c.is_ascii_digit()) {
            at += 1;
            digits += 1;
        }
        if peek(at) == Some(b'.') {
            at += 1;
            while peek(at).is_some_and(|c| c.is_ascii_digit()) {
                at += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            return Err(svg_error(format!(
                "SVG path data: a number was expected at byte {start}"
            )));
        }
        if matches!(peek(at), Some(b'e' | b'E')) {
            let mut e = at + 1;
            if matches!(peek(e), Some(b'-' | b'+')) {
                e += 1;
            }
            if peek(e).is_some_and(|c| c.is_ascii_digit()) {
                while peek(e).is_some_and(|c| c.is_ascii_digit()) {
                    e += 1;
                }
                at = e;
            }
        }
        self.at = at;
        let text = std::str::from_utf8(&self.text[start..at]).expect("ASCII");
        text.parse::<f64>()
            .map_err(|_| svg_error(format!("SVG path data: {text:?} is not a number")))
    }

    fn pair(&mut self) -> Result<[f64; 2], ArtError> {
        Ok([self.number()?, self.number()?])
    }
}

/// Subpaths being read from path data.
struct Builder {
    done: Vec<Subpath>,
    nodes: Vec<PathNode>,
    next_id: u32,
    total: usize,
}

impl Builder {
    fn push(&mut self, node_p: [f64; 2], in_handle: Option<[f64; 2]>) -> Result<(), ArtError> {
        self.total += 1;
        if self.total > MAX_PATH_NODES {
            return Err(svg_error(format!(
                "SVG path data: a path holds at most {MAX_PATH_NODES} nodes"
            )));
        }
        let mut node = PathNode::corner(self.next_id, node_p);
        node.in_handle = in_handle.filter(|h| *h != node_p);
        self.next_id += 1;
        self.nodes.push(node);
        Ok(())
    }

    fn set_out(&mut self, out: [f64; 2]) {
        if let Some(last) = self.nodes.last_mut() {
            last.out_handle = Some(out).filter(|h| *h != last.p);
        }
    }

    /// End the current subpath; a closed one whose last anchor is its
    /// first's merges the two nodes, the first taking the last's `in`.
    fn finish(&mut self, closed: bool) {
        let mut nodes = std::mem::take(&mut self.nodes);
        if closed && nodes.len() > 1 && nodes.first().map(|n| n.p) == nodes.last().map(|n| n.p) {
            let last = nodes.pop().expect("more than one");
            nodes[0].in_handle = last.in_handle;
            self.total -= 1;
        }
        if !nodes.is_empty() {
            self.done.push(Subpath { closed, nodes });
        }
    }
}

/// Whether `a` and `b` point away from `p` along one line, and whether
/// they are equally long, within a relative 1e-9.
pub(crate) fn infer_mode(node: &PathNode) -> NodeMode {
    let (Some(a), Some(b)) = (node.in_handle, node.out_handle) else {
        return NodeMode::Corner;
    };
    let u = [a[0] - node.p[0], a[1] - node.p[1]];
    let v = [b[0] - node.p[0], b[1] - node.p[1]];
    let (lu, lv) = (u[0].hypot(u[1]), v[0].hypot(v[1]));
    let cross = u[0] * v[1] - u[1] * v[0];
    let dot = u[0] * v[0] + u[1] * v[1];
    let eps = 1e-9;
    if dot >= 0.0 || cross.abs() > eps * lu * lv {
        NodeMode::Corner
    } else if (lu - lv).abs() <= eps * lu.max(lv) {
        NodeMode::Symmetric
    } else {
        NodeMode::Smooth
    }
}

/// Subpaths from SVG path data (SVG 1.1 §8.3): `M`, `L`, `H`, `V`, `C`,
/// `S`, `Q`, `T` and `Z`, absolute or relative (lower case), numbers
/// separated by spaces or commas or by their own signs and points, a
/// command letter repeating for every further group of numbers (after `M`
/// as `L`). A quadratic segment becomes the cubic it is exactly. Arcs (`A`)
/// are refused: a cubic only approximates them.
///
/// Each anchor is a node, numbered from 1 in order; a handle on its own
/// anchor is no handle. A `Z` whose last anchor is the subpath's first
/// merges the two nodes. [`mode`](PathNode::mode) is `symmetric` where both
/// handles are on one line through the anchor and equally long, `smooth`
/// where only collinear, `corner` otherwise. The result is checked as a
/// path's geometry is.
pub fn parse_svg_d(d: &str) -> Result<Vec<Subpath>, ArtError> {
    let mut tokens = Tokens {
        text: d.as_bytes(),
        at: 0,
    };
    let mut b = Builder {
        done: Vec::new(),
        nodes: Vec::new(),
        next_id: 1,
        total: 0,
    };
    let mut current = [0.0, 0.0];
    let mut start = [0.0, 0.0];
    // The previous segment's second control point, for S (cubic) and T
    // (quadratic) reflections.
    let mut last_cubic: Option<[f64; 2]> = None;
    let mut last_quad: Option<[f64; 2]> = None;
    let mut command: Option<u8> = None;
    let mut closed_last = false;
    loop {
        if tokens.at_end() {
            break;
        }
        let letter = match tokens.command() {
            Some(c) => c,
            None => match command {
                Some(b'M') => b'L',
                Some(b'm') => b'l',
                Some(c) if !matches!(c, b'Z' | b'z') => c,
                _ => {
                    return Err(svg_error(format!(
                        "SVG path data must start with a command (M), at byte {}",
                        tokens.at
                    )));
                }
            },
        };
        let relative = letter.is_ascii_lowercase();
        let base = if relative { current } else { [0.0, 0.0] };
        let rel = |p: [f64; 2]| [p[0] + base[0], p[1] + base[1]];
        let upper = letter.to_ascii_uppercase();
        if upper != b'M' && upper != b'Z' && b.nodes.is_empty() {
            if b.done.is_empty() || !closed_last {
                return Err(svg_error(
                    "SVG path data must start with a moveto (M)".into(),
                ));
            }
            // After Z, drawing continues from the closed subpath's start.
            b.push(current, None)?;
        }
        let (mut cubic, mut quad) = (None, None);
        match upper {
            b'M' => {
                b.finish(false);
                current = rel(tokens.pair()?);
                start = current;
                b.push(current, None)?;
            }
            b'L' => {
                current = rel(tokens.pair()?);
                b.push(current, None)?;
            }
            b'H' => {
                let x = tokens.number()? + base[0];
                current = [x, current[1]];
                b.push(current, None)?;
            }
            b'V' => {
                let y = tokens.number()? + base[1];
                current = [current[0], y];
                b.push(current, None)?;
            }
            b'C' | b'S' => {
                let c1 = if upper == b'C' {
                    rel(tokens.pair()?)
                } else {
                    match last_cubic {
                        Some(c) => [2.0 * current[0] - c[0], 2.0 * current[1] - c[1]],
                        None => current,
                    }
                };
                let c2 = rel(tokens.pair()?);
                let end = rel(tokens.pair()?);
                b.set_out(c1);
                b.push(end, Some(c2))?;
                current = end;
                cubic = Some(c2);
            }
            b'Q' | b'T' => {
                let q = if upper == b'Q' {
                    rel(tokens.pair()?)
                } else {
                    match last_quad {
                        Some(c) => [2.0 * current[0] - c[0], 2.0 * current[1] - c[1]],
                        None => current,
                    }
                };
                let end = rel(tokens.pair()?);
                // The cubic of a quadratic: control points 2/3 of the way
                // from each end to the quadratic's one.
                let c1 = [0, 1].map(|i| current[i] + 2.0 / 3.0 * (q[i] - current[i]));
                let c2 = [0, 1].map(|i| end[i] + 2.0 / 3.0 * (q[i] - end[i]));
                b.set_out(c1);
                b.push(end, Some(c2))?;
                current = end;
                quad = Some(q);
            }
            b'Z' => {
                if b.nodes.is_empty() {
                    return Err(svg_error(
                        "SVG path data: Z closes nothing; give a moveto (M) first".into(),
                    ));
                }
                b.finish(true);
                current = start;
            }
            b'A' => {
                return Err(svg_error(
                    "SVG path data: arcs (A) are not supported; give them as cubic curves (C)"
                        .into(),
                ));
            }
            other => {
                return Err(svg_error(format!(
                    "SVG path data: unknown command {:?}",
                    other as char
                )));
            }
        }
        closed_last = upper == b'Z';
        last_cubic = cubic;
        last_quad = quad;
        command = Some(letter);
        if upper == b'Z' && tokens.number_next() {
            return Err(svg_error("SVG path data: Z takes no numbers".into()));
        }
    }
    b.finish(false);
    let mut subpaths = b.done;
    for subpath in &mut subpaths {
        for node in &mut subpath.nodes {
            node.mode = infer_mode(node);
        }
    }
    if subpaths.is_empty() {
        return Err(svg_error("SVG path data is empty".into()));
    }
    validate_subpaths(&subpaths).map_err(|e| svg_error(format!("SVG path data: {e}")))?;
    Ok(subpaths)
}

/// The subpaths as SVG path data with absolute commands: `M` per subpath,
/// `L` for a straight segment, `C` for a curve, `Z` after a closed one.
/// Numbers are written in their shortest exact form, so [`parse_svg_d`]
/// reads back the same anchors and handles (with node ids from 1).
pub fn to_svg_d(subpaths: &[Subpath]) -> String {
    use std::fmt::Write;
    let mut d = String::new();
    let mut sep = "";
    for subpath in subpaths {
        let Some(first) = subpath.nodes.first() else {
            continue;
        };
        let _ = write!(d, "{sep}M{} {}", first.p[0], first.p[1]);
        sep = " ";
        let count = subpath.nodes.len() - 1 + usize::from(subpath.closed);
        for (i, segment) in subpath.segments().enumerate() {
            let closing = subpath.closed && i + 1 == count;
            match segment {
                Segment::Line(_, _) if closing => {}
                Segment::Line(_, z) => {
                    let _ = write!(d, " L{} {}", z[0], z[1]);
                }
                Segment::Cubic(_, c1, c2, z) => {
                    let _ = write!(
                        d,
                        " C{} {} {} {} {} {}",
                        c1[0], c1[1], c2[0], c2[1], z[0], z[1]
                    );
                }
            }
        }
        if subpath.closed {
            d.push_str(" Z");
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtKind, ArtNode, IDENTITY, Paint, Stroke};
    use crate::display_list::PathCmd;
    use crate::style::Color;
    use carto_testkit::tolerance::{self, Geometry};

    fn open(nodes: Vec<PathNode>) -> Subpath {
        Subpath {
            closed: false,
            nodes,
        }
    }

    fn node(id: u32, p: [f64; 2], i: Option<[f64; 2]>, o: Option<[f64; 2]>) -> PathNode {
        PathNode {
            id,
            p,
            in_handle: i,
            out_handle: o,
            mode: NodeMode::Corner,
        }
    }

    /// Bounds by dense sampling, an independent check of the extrema.
    fn sampled_bounds(subpaths: &[Subpath], transform: &[f64; 6]) -> [f64; 4] {
        let mut b = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for s in subpaths {
            for seg in s.segments() {
                let p = match seg {
                    Segment::Line(a, z) => [a, a, z, z],
                    Segment::Cubic(a, c1, c2, z) => [a, c1, c2, z],
                }
                .map(|p| apply_transform(transform, p));
                for i in 0..=200_000 {
                    let q = cubic_point(p, f64::from(i) / 200_000.0);
                    b = [
                        b[0].min(q[0]),
                        b[1].min(q[1]),
                        b[2].max(q[0]),
                        b[3].max(q[1]),
                    ];
                }
            }
        }
        b
    }

    #[test]
    fn the_issue_curve_has_exact_extrema_bounds_not_its_hull() {
        // #842's acceptance curve: M10 10 C40 0 60 40 90 10.
        let subpaths = parse_svg_d("M10 10 C40 0 60 40 90 10").unwrap();
        assert_eq!(
            subpaths,
            [open(vec![
                node(1, [10.0, 10.0], None, Some([40.0, 0.0])),
                node(2, [90.0, 10.0], Some([60.0, 40.0]), None),
            ])]
        );
        let b = bounds(&subpaths, &IDENTITY);
        // y' = 0 where -120 t² + 100 t - 10 = 0: t = (5 ∓ √13)/12.
        let y = |t: f64| cubic_point([[10.0, 10.0], [40.0, 0.0], [60.0, 40.0], [90.0, 10.0]], t)[1];
        let (t1, t2) = ((5.0 - 13f64.sqrt()) / 12.0, (5.0 + 13f64.sqrt()) / 12.0);
        let analytic = [10.0, y(t1), 90.0, y(t2)];
        tolerance::bounds(analytic, b, Geometry::Analytic).assert("issue curve bounds");
        tolerance::bounds(sampled_bounds(&subpaths, &IDENTITY), b, Geometry::Analytic)
            .assert("issue curve against sampling");
        // Not the control hull, which reaches y = 0 and y = 40.
        assert!((b[1] - 8.351_087_974_856_686).abs() < 1e-9, "{b:?}");
        assert!((b[3] - 21.371_134_247_365_54).abs() < 1e-9, "{b:?}");
    }

    /// The analytic shapes of #839's fixture pack, read as SVG path data,
    /// have the manifest's exact bounds.
    #[test]
    fn analytic_fixture_shapes_have_the_manifest_bounds() {
        let (fixture, bytes) = carto_testkit::m5::read("geometry.analytic-shapes");
        let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let mut seen = 0;
        for shape in doc["shapes"].as_array().unwrap() {
            let id = shape["id"].as_str().unwrap();
            let mut d = String::new();
            for subpath in shape["subpaths"].as_array().unwrap() {
                for command in subpath.as_array().unwrap() {
                    for v in command.as_array().unwrap() {
                        match v {
                            serde_json::Value::String(s) => d.push_str(s),
                            n => d.push_str(&format!(" {}", n.as_f64().unwrap())),
                        }
                    }
                    d.push(' ');
                }
            }
            let subpaths = parse_svg_d(&d).unwrap();
            let expected: [f64; 4] =
                serde_json::from_value(fixture.expected["shapes"][id]["bounds_pt"].clone())
                    .unwrap();
            tolerance::bounds(expected, bounds(&subpaths, &IDENTITY), Geometry::Analytic)
                .assert(id);
            let rule: FillRule = shape["fill_rule"].as_str().unwrap().parse().unwrap();
            let kind = ArtKind::Path {
                subpaths: subpaths.clone(),
                fill_rule: rule,
            };
            kind.validate().unwrap();
            assert_eq!(kind.local_bounds(), bounds(&subpaths, &IDENTITY));
            let closed = shape["subpaths"][0]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .as_array()
                .unwrap()[0]
                == "Z";
            assert!(subpaths.iter().all(|s| s.closed == closed), "{id}");
            seen += 1;
        }
        assert_eq!(seen, 4);
    }

    #[test]
    fn rotated_bounds_are_exact_through_the_transform() {
        let subpaths = parse_svg_d("M300 700 C350 600 450 800 500 700").unwrap();
        let (s, c) = 30f64.to_radians().sin_cos();
        let t = [c, s, -s, c, 12.0, -7.0];
        let exact = bounds(&subpaths, &t);
        tolerance::bounds(sampled_bounds(&subpaths, &t), exact, Geometry::Analytic)
            .assert("rotated S-curve");
        // A transformed local box would be larger.
        let local = bounds(&subpaths, &IDENTITY);
        let corners = [
            [local[0], local[1]],
            [local[2], local[1]],
            [local[0], local[3]],
            [local[2], local[3]],
        ]
        .map(|p| apply_transform(&t, p));
        let box_min_y = corners.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
        assert!(exact[1] > box_min_y + 1.0, "{exact:?} vs {box_min_y}");
    }

    #[test]
    fn closing_z_merges_the_end_node_and_keeps_its_in_handle() {
        // Two cubics around a circle-ish lens, closed back on the start.
        let d = "M0 50 C0 -16 100 -16 100 50 C100 116 0 116 0 50 Z";
        let subpaths = parse_svg_d(d).unwrap();
        assert_eq!(subpaths.len(), 1);
        let s = &subpaths[0];
        assert!(s.closed);
        assert_eq!(s.nodes.len(), 2);
        assert_eq!(s.nodes[0].in_handle, Some([0.0, 116.0]));
        assert_eq!(s.nodes[0].out_handle, Some([0.0, -16.0]));
        // Collinear, equal handles through each anchor.
        assert_eq!(s.nodes[0].mode, NodeMode::Symmetric);
        assert_eq!(s.nodes[1].mode, NodeMode::Symmetric);
        // A closed polygon keeps its corners and draws the closing line.
        let square = parse_svg_d("M0 0 H10 V10 H0 Z").unwrap();
        assert_eq!(square[0].nodes.len(), 4);
        assert_eq!(bounds(&square, &IDENTITY), [0.0, 0.0, 10.0, 10.0]);
        let ir = to_ir_path(&square, FillRule::Nonzero);
        assert_eq!(
            ir.commands,
            [
                PathCmd::MoveTo([0.0, 0.0]),
                PathCmd::LineTo([10.0, 0.0]),
                PathCmd::LineTo([10.0, 10.0]),
                PathCmd::LineTo([0.0, 10.0]),
                PathCmd::Close,
            ]
        );
        // The same square closed on its start point merges it.
        let merged = parse_svg_d("M0 0 L10 0 L10 10 L0 10 L0 0 Z").unwrap();
        assert_eq!(merged, square);
    }

    #[test]
    fn svg_path_data_reads_relative_shorthand_and_quadratic_commands() {
        let a = parse_svg_d("m10,10 c30-10 50 30 80 0").unwrap();
        assert_eq!(a, parse_svg_d("M10 10 C40 0 60 40 90 10").unwrap());
        // Implicit lineto after moveto, numbers run together.
        let b = parse_svg_d("M1.5.5 2-3l1 1").unwrap();
        let p: Vec<[f64; 2]> = b[0].nodes.iter().map(|n| n.p).collect();
        assert_eq!(p, [[1.5, 0.5], [2.0, -3.0], [3.0, -2.0]]);
        assert!(
            b[0].nodes
                .iter()
                .all(|n| n.in_handle.is_none() && n.out_handle.is_none())
        );
        // S reflects the previous control point: a smooth join.
        let s = parse_svg_d("M0 0 C0 10 10 10 10 0 S20 -10 20 0").unwrap();
        assert_eq!(s[0].nodes[1].in_handle, Some([10.0, 10.0]));
        assert_eq!(s[0].nodes[1].out_handle, Some([10.0, -10.0]));
        assert_eq!(s[0].nodes[1].mode, NodeMode::Symmetric);
        // A quadratic is the exact cubic with 2/3 control points.
        let q = parse_svg_d("M0 0 Q30 30 60 0").unwrap();
        assert_eq!(q[0].nodes[0].out_handle, Some([20.0, 20.0]));
        assert_eq!(q[0].nodes[1].in_handle, Some([40.0, 20.0]));
        let t = parse_svg_d("M0 0 Q30 30 60 0 T120 0").unwrap();
        assert_eq!(t[0].nodes[1].out_handle, Some([80.0, -20.0]));
        // Exponents, and a second subpath after Z continuing from its start.
        let e = parse_svg_d("M1e1 0 L2E1 0 L 0 1e1 z l5 5").unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].nodes[0].p, [10.0, 0.0]);
        assert!(e[0].closed && !e[1].closed);
        assert_eq!(e[1].nodes[0].p, [10.0, 0.0]);
        assert_eq!(e[1].nodes[1].p, [15.0, 5.0]);
        let ids: Vec<u32> = e
            .iter()
            .flat_map(|s| s.nodes.iter().map(|n| n.id))
            .collect();
        assert_eq!(ids, [1, 2, 3, 4, 5]);
        // A handle on its own anchor is no handle; a smooth node keeps its
        // collinear handles' different lengths.
        let h = parse_svg_d("M0 0 C0 0 5 0 10 0 C20 0 30 10 30 10").unwrap();
        assert_eq!(h[0].nodes[0].out_handle, None);
        assert_eq!(h[0].nodes[2].in_handle, None);
        assert_eq!(h[0].nodes[1].mode, NodeMode::Smooth);
    }

    #[test]
    fn bad_svg_path_data_is_refused_at_svg_d() {
        for (d, words) in [
            ("", "empty"),
            ("   ", "empty"),
            ("L10 10", "moveto"),
            ("10 10", "command"),
            ("M10", "number"),
            ("M10 10", "at least 2"),
            ("M0 0 L1 1 Z Z", "closes nothing"),
            ("M0 0 L10 0 Z 5", "no numbers"),
            ("M0 0 A5 5 0 0 1 10 0", "arcs"),
            ("M0 0 X1 1", "unknown command"),
            ("M0 0 L1e400 0", "finite"),
            ("M0 0 L60000 0", "within"),
            ("M0 0 L- 1", "number"),
            ("M0 0 L10 0 M5 5", "subpath 2"),
        ] {
            let error = parse_svg_d(d).unwrap_err();
            assert_eq!(error.field, ArtField::SvgD, "{d:?}");
            assert!(error.message.contains(words), "{d:?}: {error}");
        }
    }

    #[test]
    fn validation_refuses_empty_short_unbounded_and_duplicate_geometry() {
        let ok = vec![open(vec![
            node(1, [0.0, 0.0], None, None),
            node(2, [1.0, 1.0], None, None),
        ])];
        validate_subpaths(&ok).unwrap();
        let refused = |subpaths: Vec<Subpath>| {
            let e = validate_subpaths(&subpaths).unwrap_err();
            assert_eq!(e.field, ArtField::Subpaths);
            e.message
        };
        assert!(refused(vec![]).contains("at least one subpath"));
        assert!(refused(vec![open(vec![node(1, [0.0, 0.0], None, None)])]).contains("at least 2"));
        let mut closed_one = ok.clone();
        closed_one[0].closed = true;
        closed_one[0].nodes.pop();
        assert!(refused(closed_one).contains("at least 2"));
        let mut nan = ok.clone();
        nan[0].nodes[1].out_handle = Some([f64::NAN, 0.0]);
        assert!(refused(nan).contains("finite"));
        let mut far = ok.clone();
        far[0].nodes[0].in_handle = Some([0.0, -MAX_ART_EXTENT_PT * 1.01]);
        assert!(refused(far).contains("within"));
        let mut at_bound = ok.clone();
        at_bound[0].nodes[0].p = [MAX_ART_EXTENT_PT, -MAX_ART_EXTENT_PT];
        validate_subpaths(&at_bound).unwrap();
        let mut dup = ok.clone();
        dup.push(open(vec![
            node(3, [0.0, 0.0], None, None),
            node(2, [1.0, 1.0], None, None),
        ]));
        assert!(refused(dup).contains("used twice"));
        let many = vec![open(
            (0..=MAX_PATH_NODES as u32)
                .map(|i| node(i, [0.0, 0.0], None, None))
                .collect(),
        )];
        assert!(refused(many).contains("at most"));
        // Through the node, the field is the path's.
        let mut n = ArtNode::new(
            "P",
            ArtKind::Path {
                subpaths: vec![],
                fill_rule: FillRule::Nonzero,
            },
        );
        assert_eq!(n.validate().unwrap_err().field, ArtField::Subpaths);
        n.kind = ArtKind::Path {
            subpaths: ok,
            fill_rule: FillRule::Evenodd,
        };
        n.validate().unwrap();
        assert_eq!(n.kind.kind_name(), "path");
        assert_eq!(n.kind.noun(), "path");
    }

    #[test]
    fn path_json_is_the_documented_shape_and_refuses_unknown_fields() {
        let kind = ArtKind::Path {
            subpaths: parse_svg_d("M10 10 C40 0 60 40 90 10").unwrap(),
            fill_rule: FillRule::Nonzero,
        };
        let json = serde_json::to_value(&kind).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "path", "fill_rule": "nonzero", "subpaths": [
                {"closed": false, "nodes": [
                    {"id": 1, "p": [10.0, 10.0], "out": [40.0, 0.0], "mode": "corner"},
                    {"id": 2, "p": [90.0, 10.0], "in": [60.0, 40.0], "mode": "corner"}]}]})
        );
        assert_eq!(
            serde_json::from_value::<ArtKind>(json.clone()).unwrap(),
            kind
        );
        // Defaults on read: nonzero, corner, no handles; null is no handle.
        let short: ArtKind = serde_json::from_value(serde_json::json!({"type": "path",
            "subpaths": [{"closed": true, "nodes": [{"id": 7, "p": [0, 0], "in": null},
            {"id": 8, "p": [1, 0]}, {"id": 9, "p": [0, 1]}]}]}))
        .unwrap();
        let ArtKind::Path {
            subpaths,
            fill_rule,
        } = &short
        else {
            panic!("{short:?}");
        };
        assert_eq!(*fill_rule, FillRule::Nonzero);
        assert_eq!(subpaths[0].nodes[0], PathNode::corner(7, [0.0, 0.0]));
        for (pointer, value) in [
            ("/subpaths/0/nodes/0/handle", serde_json::json!([0, 0])),
            ("/subpaths/0/winding", serde_json::json!(1)),
            ("/fill_rule", serde_json::json!("winding")),
            ("/subpaths/0/nodes/0/mode", serde_json::json!("cusp")),
        ] {
            let mut bad = json.clone();
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            let target = if parent.is_empty() {
                &mut bad
            } else {
                bad.pointer_mut(parent).unwrap()
            };
            target[key] = value;
            assert!(serde_json::from_value::<ArtKind>(bad).is_err(), "{pointer}");
        }
    }

    #[test]
    fn to_items_draws_cubic_ir_with_the_fill_rule_and_appearance() {
        let subpaths =
            parse_svg_d("M260 500 C260 533 233 560 200 560 C167 560 140 533 140 500 Z").unwrap();
        let ir = to_ir_path(&subpaths, FillRule::Evenodd);
        assert_eq!(ir.fill_rule, display_list::FillRule::EvenOdd);
        assert_eq!(
            ir.commands,
            [
                PathCmd::MoveTo([260.0, 500.0]),
                PathCmd::CubicTo([260.0, 533.0], [233.0, 560.0], [200.0, 560.0]),
                PathCmd::CubicTo([167.0, 560.0], [140.0, 533.0], [140.0, 500.0]),
                PathCmd::Close,
            ]
        );
        // A closed subpath whose closing segment curves draws it as a cubic.
        let lens = parse_svg_d("M0 0 C0 -10 10 -10 10 0 C10 10 0 10 0 0 Z").unwrap();
        let cmds = to_ir_path(&lens, FillRule::Nonzero).commands;
        assert_eq!(cmds.len(), 4);
        assert_eq!(
            cmds[2],
            PathCmd::CubicTo([10.0, 10.0], [0.0, 10.0], [0.0, 0.0])
        );
        assert!(to_items(&subpaths, FillRule::Nonzero, &Appearance::none()).is_empty());
        let look = Appearance::fill(Paint::solid(Color::rgb(0x33, 0x66, 0x99)))
            .with_stroke(Some(Stroke::solid(Color::BLACK, 2.0)));
        let items = to_items(&subpaths, FillRule::Nonzero, &look);
        let [Item::Path(item)] = items.as_slice() else {
            panic!("{items:?}");
        };
        assert_eq!(
            item.fill.as_ref().unwrap().color,
            Color::rgb(0x33, 0x66, 0x99)
        );
        assert_eq!(item.stroke.as_ref().unwrap().width, 2.0);
        assert_eq!(item.path.fill_rule, display_list::FillRule::NonZero);
    }

    #[test]
    fn an_open_two_node_path_is_one_unfilled_cubic_in_its_own_space() {
        // Fill and stroke both set: an open subpath is a line, so only the
        // stroke draws it.
        let look = Appearance::fill(Paint::solid(Color::rgb(0x33, 0x66, 0x99)))
            .with_stroke(Some(Stroke::solid(Color::BLACK, 1.5)));
        let curve = [open(vec![
            node(1, [10.0, 10.0], Some([0.0, 0.0]), Some([40.0, 0.0])),
            node(2, [90.0, 10.0], Some([60.0, 40.0]), Some([99.0, 99.0])),
        ])];
        let items = to_items(&curve, FillRule::Nonzero, &look);
        let [Item::Path(item)] = items.as_slice() else {
            panic!("{items:?}");
        };
        // anchor 1, its out handle, anchor 2's in handle, anchor 2; the
        // first node's in and the last node's out draw nothing; no Close.
        assert_eq!(
            item.path.commands,
            [
                PathCmd::MoveTo([10.0, 10.0]),
                PathCmd::CubicTo([40.0, 0.0], [60.0, 40.0], [90.0, 10.0]),
            ]
        );
        assert!(item.fill.is_none());
        let stroke = item.stroke.as_ref().unwrap();
        assert_eq!((stroke.paint.color, stroke.width), (Color::BLACK, 1.5));
        assert_eq!(
            (stroke.cap, stroke.join),
            (display_list::LineCap::Butt, display_list::LineJoin::Miter)
        );
        // A missing handle sits on its anchor.
        let half = [open(vec![
            node(1, [0.0, 0.0], None, None),
            node(2, [10.0, 0.0], Some([5.0, 5.0]), None),
        ])];
        let items = to_items(&half, FillRule::Nonzero, &look);
        let [Item::Path(item)] = items.as_slice() else {
            panic!("{items:?}");
        };
        assert_eq!(
            item.path.commands[1],
            PathCmd::CubicTo([0.0, 0.0], [5.0, 5.0], [10.0, 0.0])
        );
        // Fill only, on an open path: nothing paints it.
        let fill_only = Appearance::fill(Paint::solid(Color::BLACK));
        assert!(to_items(&curve, FillRule::Nonzero, &fill_only).is_empty());
        // A zero-width stroke draws nothing either, as a rectangle's.
        let hairline = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 0.0)));
        assert!(to_items(&curve, FillRule::Nonzero, &hairline).is_empty());
    }

    #[test]
    fn a_closed_triangle_is_filled_and_an_open_subpath_beside_it_is_not() {
        let red = Color::rgb(0xcc, 0x33, 0x33);
        let triangle = Subpath {
            closed: true,
            nodes: vec![
                node(1, [0.0, 0.0], None, None),
                node(2, [30.0, 0.0], None, None),
                node(3, [15.0, 20.0], None, None),
            ],
        };
        let fill = Appearance::fill(Paint::solid(red));
        let items = to_items(std::slice::from_ref(&triangle), FillRule::Evenodd, &fill);
        let [Item::Path(item)] = items.as_slice() else {
            panic!("{items:?}");
        };
        assert_eq!(item.fill.as_ref().unwrap().color, red);
        assert!(item.stroke.is_none());
        assert_eq!(item.path.fill_rule, display_list::FillRule::EvenOdd);
        // Two lines and the closing one `Close` draws.
        assert_eq!(
            item.path.commands,
            [
                PathCmd::MoveTo([0.0, 0.0]),
                PathCmd::LineTo([30.0, 0.0]),
                PathCmd::LineTo([15.0, 20.0]),
                PathCmd::Close,
            ]
        );
        // With an open tail: the triangle's fill below, the stroke of both
        // above it.
        let tail = open(vec![
            node(4, [40.0, 0.0], None, Some([50.0, 10.0])),
            node(5, [60.0, 0.0], None, None),
        ]);
        let look = fill.with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
        let items = to_items(&[triangle, tail], FillRule::Nonzero, &look);
        let [Item::Path(under), Item::Path(over)] = items.as_slice() else {
            panic!("{items:?}");
        };
        assert!(under.fill.is_some() && under.stroke.is_none());
        assert_eq!(under.path.commands.len(), 4);
        assert!(over.fill.is_none() && over.stroke.is_some());
        assert_eq!(over.path.commands.len(), 6);
        assert_eq!(
            over.path.commands[5],
            PathCmd::CubicTo([50.0, 10.0], [60.0, 0.0], [60.0, 0.0])
        );
    }

    #[test]
    fn svg_d_round_trips_anchors_and_handles_exactly() {
        for d in [
            "M10 10 C40 0 60 40 90 10",
            "M0 0 L10 0 L10 10 Z M2 2 C3 2 4 3 4 4 L2 4 Z",
            "M0.1 0.2 C0.30000000000000004 -0.0000001 5 5 6 6",
        ] {
            let subpaths = parse_svg_d(d).unwrap();
            assert_eq!(to_svg_d(&subpaths), d);
            assert_eq!(parse_svg_d(&to_svg_d(&subpaths)).unwrap(), subpaths);
        }
    }

    /// `pages/paths-a4.json` of the fixture pack: an open S-curve and a
    /// closed ring load as a valid page with the manifest's exact bounds.
    #[test]
    fn the_paths_fixture_page_loads_with_its_manifest_bounds() {
        let (fixture, bytes) = carto_testkit::m5::read("page.paths-a4");
        let page: crate::art::Page = serde_json::from_slice(&bytes).unwrap();
        page.validate().unwrap();
        let expected = fixture.expected["items"].as_array().unwrap();
        assert_eq!(page.items.len(), expected.len());
        let mut closed = Vec::new();
        for (node, want) in page.items.iter().zip(expected) {
            let ArtKind::Path { subpaths, .. } = &node.kind else {
                panic!("{:?}", node.kind);
            };
            closed.push(subpaths.iter().all(|s| s.closed));
            let b: [f64; 4] = serde_json::from_value(want["bounds_pt"].clone()).unwrap();
            tolerance::bounds(b, bounds(subpaths, &node.transform), Geometry::Analytic)
                .assert(&node.name);
            assert_eq!(want["name"], node.name.as_str());
        }
        assert_eq!(closed, [false, true], "one open and one closed path");
    }
}
