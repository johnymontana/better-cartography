//! Node editing of a path (#861): move an anchor or a handle, set a node's
//! mode, insert and delete nodes, split, join, close, open and reverse
//! subpaths. Pure functions on a path's [`Subpath`]s, in the path's own
//! space; `carto_session`'s `art_path_edit` runs each as one undo step and
//! maps page points in and out through the path's transform.
//!
//! # Rules
//!
//! - A node is named by its [`id`](PathNode::id), never by its position: an
//!   edit keeps every other node's id, and a node it creates takes the
//!   path's largest id plus one ([`next_node_id`]). Ids are never
//!   renumbered.
//! - Moving an anchor carries its handles with it. Moving a handle keeps
//!   the node's [`mode`](NodeMode): a `smooth` node turns its other handle
//!   to stay on the line through the anchor, keeping that handle's length;
//!   a `symmetric` node mirrors it through the anchor. A handle moved onto
//!   its anchor is no handle (a symmetric node's other handle goes too).
//! - Setting `smooth` or `symmetric` makes the handles collinear from the
//!   ones the node has: two handles turn to the line that bisects them
//!   (keeping their lengths; `symmetric` gives both their mean length);
//!   one handle keeps its place and the other is made opposite it
//!   (`symmetric` mirrors it; `smooth` makes it a third of the way to the
//!   neighbour on that side, when there is one); a node without handles
//!   takes the tangent from its previous neighbour to its next, each
//!   handle a third of the way to its neighbour (`symmetric`: both their
//!   mean). A node that already keeps the mode only changes its mode, and
//!   `corner` never moves a handle.
//! - Inserting a node at `t` of a segment splits the cubic by de Casteljau,
//!   so the drawn geometry is unchanged; the new node is `smooth` (a
//!   `corner` on a straight segment), and a `symmetric` neighbour whose
//!   handle the split shortened becomes `smooth`.
//! - A subpath keeps at least two nodes, so deleting one of the last two is
//!   refused. Deleting a node joins its neighbours by their own handles.
//! - Splitting an open subpath at an inner node makes two subpaths that
//!   meet there: the node ends the first, and a copy with a new id starts
//!   the second, after it. Splitting a closed subpath at a node opens it
//!   there: the node is first and a copy with a new id last. Each copy
//!   keeps both handles, so joining them again gives the path back.
//! - Joining two end nodes of open subpaths makes one subpath, where the
//!   first named node's subpath was; when the two anchors are the same
//!   point the nodes merge into the first named one (its `in`, the other's
//!   `out`), else a segment joins them through the handles they kept. The
//!   two ends of one subpath close it.
//! - Closing an open subpath adds the segment from its last node to its
//!   first (through the last's `out` and the first's `in`); when the two
//!   anchors are the same point and three or more nodes remain, the last
//!   merges into the first. Opening a closed subpath removes that segment.
//!   An open subpath keeps its first node's `in` and its last node's
//!   `out`, which draw nothing, so closing it again gives the same curve.
//! - Reversing a subpath reverses its nodes and swaps each one's `in` and
//!   `out`; a closed subpath keeps its first node first.
//!
//! The result is checked by the caller ([`validate_subpaths`]), as every
//! path is.
//!
//! [`validate_subpaths`]: super::path::validate_subpaths

use serde::{Deserialize, Serialize};

use super::path::{NodeMode, PathNode, Subpath, infer_mode};

impl NodeMode {
    pub const ALL: [NodeMode; 3] = [NodeMode::Corner, NodeMode::Smooth, NodeMode::Symmetric];

    /// `"corner"`, `"smooth"` or `"symmetric"`.
    pub const fn name(self) -> &'static str {
        match self {
            NodeMode::Corner => "corner",
            NodeMode::Smooth => "smooth",
            NodeMode::Symmetric => "symmetric",
        }
    }
}

impl std::str::FromStr for NodeMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        NodeMode::ALL
            .into_iter()
            .find(|m| m.name() == s)
            .ok_or_else(|| format!("unknown node mode {s:?}; one of corner, smooth, symmetric"))
    }
}

/// Which point of a node a move takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NodePart {
    /// The anchor; its handles move with it.
    Anchor,
    /// The handle towards the previous node.
    In,
    /// The handle towards the next node.
    Out,
}

impl NodePart {
    pub const ALL: [NodePart; 3] = [NodePart::Anchor, NodePart::In, NodePart::Out];

    /// `"anchor"`, `"in"` or `"out"`.
    pub const fn name(self) -> &'static str {
        match self {
            NodePart::Anchor => "anchor",
            NodePart::In => "in",
            NodePart::Out => "out",
        }
    }
}

impl std::str::FromStr for NodePart {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        NodePart::ALL
            .into_iter()
            .find(|p| p.name() == s)
            .ok_or_else(|| format!("unknown node part {s:?}; one of anchor, in, out"))
    }
}

/// Why a node edit does not apply: the argument it is about (`node_id`,
/// `other_node_id`, `t`), a problem code (`missing_target` for a node the
/// path does not have, `range` for an edit that does not apply to it) and
/// a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathEditError {
    pub at: &'static str,
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for PathEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PathEditError {}

fn range(at: &'static str, message: String) -> PathEditError {
    PathEditError {
        at,
        code: "range",
        message,
    }
}

/// `(subpath, index)` of node `id`.
pub fn locate(subpaths: &[Subpath], id: u32) -> Option<(usize, usize)> {
    subpaths.iter().enumerate().find_map(|(s, subpath)| {
        subpath
            .nodes
            .iter()
            .position(|n| n.id == id)
            .map(|i| (s, i))
    })
}

fn find(subpaths: &[Subpath], id: u32, at: &'static str) -> Result<(usize, usize), PathEditError> {
    locate(subpaths, id).ok_or_else(|| PathEditError {
        at,
        code: "missing_target",
        message: format!("the path has no node {id}"),
    })
}

/// The id a new node takes: the largest id plus one (1 for no nodes).
/// Refused when the largest is `u32::MAX`: ids are never renumbered.
pub fn next_node_id(subpaths: &[Subpath]) -> Result<u32, PathEditError> {
    let max = subpaths
        .iter()
        .flat_map(|s| s.nodes.iter().map(|n| n.id))
        .max()
        .unwrap_or(0);
    max.checked_add(1).ok_or_else(|| {
        range(
            "node_id",
            format!("node id {max} is the largest there is; this path takes no new node"),
        )
    })
}

// --- Vectors ---------------------------------------------------------------

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

fn scale(a: [f64; 2], k: f64) -> [f64; 2] {
    [a[0] * k, a[1] * k]
}

fn length(a: [f64; 2]) -> f64 {
    a[0].hypot(a[1])
}

/// `a` of length 1; `None` for a zero or non-finite vector.
fn unit(a: [f64; 2]) -> Option<[f64; 2]> {
    let l = length(a);
    (l > 0.0 && l.is_finite()).then(|| scale(a, 1.0 / l))
}

fn lerp(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    add(a, scale(sub(b, a), t))
}

/// `h` as a handle of anchor `p`: none when it is the anchor.
fn handle(h: [f64; 2], p: [f64; 2]) -> Option<[f64; 2]> {
    (h != p).then_some(h)
}

/// The mirror of `h` through `p`.
fn mirror(h: [f64; 2], p: [f64; 2]) -> [f64; 2] {
    [2.0 * p[0] - h[0], 2.0 * p[1] - h[1]]
}

// --- Edits -----------------------------------------------------------------

/// Move `part` of node `id` to `to` (see the module documentation).
pub fn move_part(
    subpaths: &mut [Subpath],
    id: u32,
    part: NodePart,
    to: [f64; 2],
) -> Result<(), PathEditError> {
    let (s, i) = find(subpaths, id, "node_id")?;
    let node = &mut subpaths[s].nodes[i];
    let (p, mode) = (node.p, node.mode);
    let (moved, other) = match part {
        NodePart::Anchor => {
            let d = sub(to, p);
            node.in_handle = node.in_handle.map(|h| add(h, d));
            node.out_handle = node.out_handle.map(|h| add(h, d));
            node.p = to;
            return Ok(());
        }
        NodePart::In => (&mut node.in_handle, &mut node.out_handle),
        NodePart::Out => (&mut node.out_handle, &mut node.in_handle),
    };
    let new = handle(to, p);
    *moved = new;
    match mode {
        NodeMode::Corner => {}
        NodeMode::Smooth => {
            if let (Some(h), Some(o)) = (new, *other)
                && let Some(u) = unit(sub(h, p))
            {
                *other = handle(sub(p, scale(u, length(sub(o, p)))), p);
            }
        }
        NodeMode::Symmetric => *other = new.and_then(|h| handle(mirror(h, p), p)),
    }
    Ok(())
}

/// Set node `id`'s mode, making its handles keep it (see the module
/// documentation).
pub fn set_mode(subpaths: &mut [Subpath], id: u32, mode: NodeMode) -> Result<(), PathEditError> {
    let (s, i) = find(subpaths, id, "node_id")?;
    let subpath = &subpaths[s];
    let count = subpath.nodes.len();
    let prev = match i {
        0 if subpath.closed => Some(subpath.nodes[count - 1].p),
        0 => None,
        _ => Some(subpath.nodes[i - 1].p),
    };
    let next = if i + 1 < count {
        Some(subpath.nodes[i + 1].p)
    } else if subpath.closed {
        Some(subpath.nodes[0].p)
    } else {
        None
    };
    let node = &mut subpaths[s].nodes[i];
    node.mode = mode;
    let p = node.p;
    let inn = node.in_handle.filter(|h| *h != p);
    let out = node.out_handle.filter(|h| *h != p);
    let kept = infer_mode(&PathNode {
        in_handle: inn,
        out_handle: out,
        ..node.clone()
    });
    // A third of the way from the anchor to a neighbour.
    let third = |q: [f64; 2]| length(sub(q, p)) / 3.0;
    match (mode, inn, out) {
        (NodeMode::Corner, _, _) => {}
        (NodeMode::Smooth, Some(_), Some(_))
            if matches!(kept, NodeMode::Smooth | NodeMode::Symmetric) => {}
        (NodeMode::Symmetric, Some(_), Some(_)) if kept == NodeMode::Symmetric => {}
        (_, Some(a), Some(b)) => {
            let (Some(ua), Some(ub)) = (unit(sub(a, p)), unit(sub(b, p))) else {
                return Ok(());
            };
            let d = unit(sub(ub, ua)).unwrap_or(ub);
            let (mut la, mut lb) = (length(sub(a, p)), length(sub(b, p)));
            if mode == NodeMode::Symmetric {
                (la, lb) = ((la + lb) / 2.0, (la + lb) / 2.0);
            }
            node.in_handle = handle(sub(p, scale(d, la)), p);
            node.out_handle = handle(add(p, scale(d, lb)), p);
        }
        (NodeMode::Symmetric, Some(a), None) => node.out_handle = handle(mirror(a, p), p),
        (NodeMode::Symmetric, None, Some(b)) => node.in_handle = handle(mirror(b, p), p),
        (_, Some(a), None) => {
            if let (Some(q), Some(u)) = (next, unit(sub(p, a))) {
                node.out_handle = handle(add(p, scale(u, third(q))), p);
            }
        }
        (_, None, Some(b)) => {
            if let (Some(q), Some(u)) = (prev, unit(sub(p, b))) {
                node.in_handle = handle(add(p, scale(u, third(q))), p);
            }
        }
        (_, None, None) => {
            let towards = |q: Option<[f64; 2]>| q.and_then(|q| unit(sub(q, p)));
            let d = match (prev, next) {
                (Some(a), Some(b)) => unit(sub(b, a)).or_else(|| towards(next)),
                (Some(_), None) => towards(prev).map(|u| scale(u, -1.0)),
                (None, Some(_)) => towards(next),
                (None, None) => None,
            };
            let Some(d) = d else { return Ok(()) };
            let (mut la, mut lb) = (prev.map(third), next.map(third));
            if mode == NodeMode::Symmetric {
                let l = match (la, lb) {
                    (Some(a), Some(b)) => Some((a + b) / 2.0),
                    (a, b) => a.or(b),
                };
                (la, lb) = (l, l);
            }
            node.in_handle = la.and_then(|l| handle(sub(p, scale(d, l)), p));
            node.out_handle = lb.and_then(|l| handle(add(p, scale(d, l)), p));
        }
    }
    Ok(())
}

/// Insert a node at `t` (strictly between 0 and 1) of the segment from node
/// `id` to the next one, by de Casteljau, so the drawn geometry is
/// unchanged; returns the new node's id.
pub fn insert(subpaths: &mut [Subpath], id: u32, t: f64) -> Result<u32, PathEditError> {
    if !(t > 0.0 && t < 1.0) {
        return Err(range(
            "t",
            format!("t is where on the segment, strictly between 0 and 1, not {t}"),
        ));
    }
    let (s, i) = find(subpaths, id, "node_id")?;
    let new_id = next_node_id(subpaths)?;
    let subpath = &mut subpaths[s];
    let count = subpath.nodes.len();
    let j = if i + 1 < count {
        i + 1
    } else if subpath.closed {
        0
    } else {
        return Err(range(
            "node_id",
            format!("node {id} ends its open subpath: no segment follows it"),
        ));
    };
    let (a, b) = (&subpath.nodes[i], &subpath.nodes[j]);
    let mut node = PathNode::corner(new_id, lerp(a.p, b.p, t));
    if a.out_handle.is_some() || b.in_handle.is_some() {
        let [p0, p1, p2, p3] = [a.p, a.out_point(), b.in_point(), b.p];
        let (p01, p12, p23) = (lerp(p0, p1, t), lerp(p1, p2, t), lerp(p2, p3, t));
        let (p012, p123) = (lerp(p01, p12, t), lerp(p12, p23, t));
        let p = lerp(p012, p123, t);
        node.p = p;
        node.in_handle = handle(p012, p);
        node.out_handle = handle(p123, p);
        if node.in_handle.is_some() && node.out_handle.is_some() {
            node.mode = NodeMode::Smooth;
        }
        // A shortened handle of a symmetric neighbour keeps its line.
        let shortened = |n: &mut PathNode| {
            if n.mode == NodeMode::Symmetric && infer_mode(n) == NodeMode::Smooth {
                n.mode = NodeMode::Smooth;
            }
        };
        let a = &mut subpath.nodes[i];
        a.out_handle = handle(p01, p0);
        shortened(a);
        let b = &mut subpath.nodes[j];
        b.in_handle = handle(p23, p3);
        shortened(b);
    }
    subpath.nodes.insert(i + 1, node);
    Ok(new_id)
}

/// Delete node `id`; refused when its subpath would keep fewer than two.
pub fn delete(subpaths: &mut [Subpath], id: u32) -> Result<(), PathEditError> {
    let (s, i) = find(subpaths, id, "node_id")?;
    let nodes = &mut subpaths[s].nodes;
    if nodes.len() <= 2 {
        return Err(range(
            "node_id",
            format!(
                "node {id} is one of the last two of subpath {}: a subpath keeps at least 2 nodes",
                s + 1
            ),
        ));
    }
    nodes.remove(i);
    Ok(())
}

/// Split the path at node `id` (see the module documentation); returns the
/// copy's id. Refused at an end of an open subpath.
pub fn split(subpaths: &mut Vec<Subpath>, id: u32) -> Result<u32, PathEditError> {
    let (s, i) = find(subpaths, id, "node_id")?;
    let new_id = next_node_id(subpaths)?;
    let subpath = &mut subpaths[s];
    let mut copy = subpath.nodes[i].clone();
    copy.id = new_id;
    if subpath.closed {
        subpath.nodes.rotate_left(i);
        subpath.nodes.push(copy);
        subpath.closed = false;
        return Ok(new_id);
    }
    if i == 0 || i + 1 == subpath.nodes.len() {
        return Err(range(
            "node_id",
            format!("node {id} ends its open subpath: split an open subpath at an inner node"),
        ));
    }
    let tail: Vec<PathNode> = std::iter::once(copy)
        .chain(subpath.nodes.drain(i + 1..))
        .collect();
    subpaths.insert(
        s + 1,
        Subpath {
            closed: false,
            nodes: tail,
        },
    );
    Ok(new_id)
}

/// Reverse one subpath (see the module documentation).
fn reverse_subpath(subpath: &mut Subpath) {
    subpath.nodes.reverse();
    for node in &mut subpath.nodes {
        std::mem::swap(&mut node.in_handle, &mut node.out_handle);
    }
    if subpath.closed {
        subpath.nodes.rotate_right(1);
    }
}

/// Close one open subpath, merging its last node into its first when they
/// are the same point and three or more nodes remain.
fn close_subpath(subpath: &mut Subpath) {
    let n = subpath.nodes.len();
    if n >= 3 && subpath.nodes[0].p == subpath.nodes[n - 1].p {
        let last = subpath.nodes.pop().expect("three or more");
        subpath.nodes[0].in_handle = last.in_handle;
    }
    subpath.closed = true;
}

/// Join end nodes `a` and `b` of open subpaths (see the module
/// documentation).
pub fn join(subpaths: &mut Vec<Subpath>, a: u32, b: u32) -> Result<(), PathEditError> {
    let (sa, ia) = find(subpaths, a, "node_id")?;
    let (sb, ib) = find(subpaths, b, "other_node_id")?;
    if a == b {
        return Err(range(
            "other_node_id",
            format!("join takes two different end nodes, not node {a} twice"),
        ));
    }
    let end = |s: usize, i: usize, id: u32, at: &'static str| {
        let subpath: &Subpath = &subpaths[s];
        if subpath.closed {
            Err(range(
                at,
                format!("node {id} is on a closed subpath: join takes ends of open subpaths"),
            ))
        } else if i == 0 {
            Ok(true)
        } else if i + 1 == subpath.nodes.len() {
            Ok(false)
        } else {
            Err(range(at, format!("node {id} is not an end of its subpath")))
        }
    };
    let a_first = end(sa, ia, a, "node_id")?;
    let b_first = end(sb, ib, b, "other_node_id")?;
    if sa == sb {
        close_subpath(&mut subpaths[sa]);
        return Ok(());
    }
    // `a` last of its run and `b` first of its.
    let mut head = subpaths[sa].clone();
    if a_first {
        reverse_subpath(&mut head);
    }
    let mut tail = subpaths[sb].clone();
    if !b_first {
        reverse_subpath(&mut tail);
    }
    let mut rest = tail.nodes.into_iter().peekable();
    if let (Some(last), Some(first)) = (head.nodes.last_mut(), rest.peek())
        && last.p == first.p
    {
        last.out_handle = first.out_handle;
        rest.next();
    }
    head.nodes.extend(rest);
    subpaths[sa] = head;
    subpaths.remove(sb);
    Ok(())
}

/// Close the open subpath holding node `id`; nothing for a closed one.
pub fn close(subpaths: &mut [Subpath], id: u32) -> Result<(), PathEditError> {
    let (s, _) = find(subpaths, id, "node_id")?;
    if !subpaths[s].closed {
        close_subpath(&mut subpaths[s]);
    }
    Ok(())
}

/// Open the closed subpath holding node `id`; nothing for an open one.
pub fn open(subpaths: &mut [Subpath], id: u32) -> Result<(), PathEditError> {
    let (s, _) = find(subpaths, id, "node_id")?;
    subpaths[s].closed = false;
    Ok(())
}

/// Reverse the subpath holding node `id`, or every subpath.
pub fn reverse(subpaths: &mut [Subpath], id: Option<u32>) -> Result<(), PathEditError> {
    match id {
        Some(id) => {
            let (s, _) = find(subpaths, id, "node_id")?;
            reverse_subpath(&mut subpaths[s]);
        }
        None => subpaths.iter_mut().for_each(reverse_subpath),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
