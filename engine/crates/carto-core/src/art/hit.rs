//! Hit tests of page artwork (#846): which nodes a page point is on, by
//! stable [`ArtId`], through each node's inverse transform (ADR 0015).
//!
//! A node is hit where it draws ([`ArtKind::to_items`]):
//!
//! - its **stroke** where the point is on the stroke as it draws, or within
//!   `tolerance_pt` of it. The renderers draw the stroke through the node's
//!   whole transform, so a node scaled by different factors along its axes
//!   (or sheared) has a stroke wider on some sides than on others. The
//!   outline is a rectangle's exact edges (its rounded corners as the
//!   cubics it draws) or a path's segments, curves flattened to at most
//!   [`FLATTEN_TOLERANCE_PT`] in page space. A point is a stroke hit when
//!   either holds:
//!   - in the node's own space, through the inverse transform, it is within
//!     `width / 2 + tolerance_pt / σ_max` of the outline;
//!   - on the page it is within `σ_min · width / 2 + tolerance_pt` of the
//!     page-space outline,
//!
//!   where `σ_min ≤ σ_max` are the singular values of the transform's
//!   linear part. Both tests only accept points within `tolerance_pt` of
//!   the drawn stroke, and every drawn point passes the first. Along the
//!   transform's axes (an axis-aligned scale, or any uniform scale and
//!   rotation) the reach is exact: half the drawn width plus the tolerance
//!   on every side. A stroke of width 0 is not drawn and not hit. With
//!   several stroke slots (#866) the width is the widest enabled one's;
//! - otherwise its **fill** where the point is inside: a rectangle's
//!   rounded box, tested in the node's own space through the inverse
//!   transform; a path's closed subpaths by its fill rule (the winding
//!   number of the page-space outline). No enabled fill slot means no fill hit,
//!   and an open subpath is a line, never an area.
//!
//! - a **text**'s fill where the point is inside the box its glyphs are set
//!   in, tested in the node's own space through the inverse transform. This
//!   crate cannot shape text, so the caller passes that box (the label
//!   shaper's `carto_render::art_text::layout(node).local_bounds_pt`) to
//!   [`hit_node_shaped`] or [`hit_page_shaped`]; without one a text is not
//!   hit. Text has no stroke (`text::check_appearance`), so it is only ever
//!   a fill hit, and only when it has a fill paint.
//!
//! - a **map frame** (#844) like a rectangle with square corners: its
//!   neatline is its stroke, and anywhere in its box is a fill hit, with or
//!   without a fill paint, because its map draws over the whole box.
//!
//! - a **group** (#855) through its visible children, topmost first, each
//!   through the group's transform and its own: the group is hit where any
//!   of them is, with the part of the topmost child hit. [`hit_page`]
//!   reports the group's id; [`hit_scope`] tests the children of one group
//!   (isolation on the canvas) and reports theirs. A clipping group (#879,
//!   [`mask`]) is hit only inside its clip, never on its clip child;
//!   [`hit_group`] tests a group's children in isolation, the clip child on
//!   its outline only.
//!
//! - a **scale bar** (#853) anywhere in its box `(0, 0)–(length_hint_pt,
//!   height)` in its own space, the longest the bar can be (its measured
//!   length takes PROJ), when it has a fill: it has no stroke.
//!
//! - a **legend** (#856) anywhere in its laid-out box, when it has a fill,
//!   as a text in its glyph box: its entries take the project and the
//!   shaper, so the caller passes the box
//!   (`carto_render::page::legend::layout`) through the same `text_box`
//!   callback; without one a legend is not hit.
//!
//! - a **north arrow** (#865) anywhere in its square `(0, 0)–(size_pt,
//!   size_pt)`, which the needle turns in, when it has a fill.
//!
//! The stroke is drawn over the fill, so a point on both is a stroke hit.
//! [`hit_page`] skips hidden and locked nodes and lists the rest topmost
//! first (the page's last item first). The tolerance is in page points: a
//! caller at zoom `z` that wants `n` screen points passes `n / z`.
//!
//! The kind `match` lives here, without a catch-all arm, so a slice that
//! adds a kind adds its hit test.

use serde::{Deserialize, Serialize};

use super::mask;
use super::path::{Segment, Subpath, cubic_point};
use super::transform::{Affine, compose, invert};
use super::{ArtId, ArtKind, ArtNode, FillRule, IDENTITY, Page, apply_transform, transformed_box};

/// How far a flattened curve may lie from the true curve, in page points.
pub const FLATTEN_TOLERANCE_PT: f64 = 0.01;
/// The most line pieces one cubic is flattened into.
const MAX_PIECES: usize = 1 << 14;

/// Which part of a node a point hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HitPart {
    Fill,
    Stroke,
}

/// One node a point hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ArtHit {
    pub art_id: ArtId,
    pub part: HitPart,
}

/// What `node` draws at page point `p`, ignoring its visibility and lock:
/// its stroke within `tolerance_pt`, else its fill, else nothing. Call it on
/// a node that passed [`ArtNode::validate`]. A text is never hit here; see
/// [`hit_node_shaped`].
pub fn hit_node(node: &ArtNode, p: [f64; 2], tolerance_pt: f64) -> Option<HitPart> {
    hit_node_shaped(node, p, tolerance_pt, None)
}

/// [`hit_node`], with `text_box`, a text node's glyph box
/// `[min_x, min_y, max_x, max_y]` in its own space (ignored for another
/// kind). A text without a box is not hit, nor is a text inside a group
/// here: [`hit_page_shaped`] and [`hit_scope`] shape those.
pub fn hit_node_shaped(
    node: &ArtNode,
    p: [f64; 2],
    tolerance_pt: f64,
    text_box: Option<[f64; 4]>,
) -> Option<HitPart> {
    let shaped = |n: &ArtNode| if n.id == node.id { text_box } else { None };
    hit_through(node, &node.transform, p, tolerance_pt, &shaped)
}

/// What `node`, drawn through `t` (its transform to the page: its groups'
/// and its own), draws at page point `p`; `text_box` gives a text's glyph
/// box in its own space.
fn hit_through(
    node: &ArtNode,
    t: &Affine,
    p: [f64; 2],
    tolerance_pt: f64,
    text_box: &dyn Fn(&ArtNode) -> Option<[f64; 4]>,
) -> Option<HitPart> {
    // A group is hit through its visible children, topmost first (#855);
    // a clipping group only inside its clip, and never on its clip child,
    // which draws nothing (#879), nor on a mask child (#882).
    if let ArtKind::Group {
        children,
        clip,
        mask: soft,
    } = &node.kind
    {
        if let Some(by) = mask::clip_child(children, *clip)
            && !inside_clip(by, &compose(t, &by.transform), p)
        {
            return None;
        }
        return children
            .iter()
            .rev()
            .filter(|c| mask::draws_in_group(c, *clip, soft.as_ref()))
            .find_map(|c| hit_through(c, &compose(t, &c.transform), p, tolerance_pt, text_box));
    }
    let band = node
        .appearance
        .widest_enabled_stroke_pt()
        .map(|w| StrokeBand::new(t, w, tolerance_pt));
    let fill = node
        .appearance
        .slots()
        .iter()
        .any(|s| s.enabled && s.kind.is_fill());
    // Nothing hit lies further than the bounds plus the widest reach.
    let reach = band.as_ref().map_or(tolerance_pt, |b| b.reach);
    let [x0, y0, x1, y1] = match &node.kind {
        // A text's model bounds are only its anchor; its glyphs take the box.
        ArtKind::Text { .. } | ArtKind::Attribution { .. } | ArtKind::Legend { .. } => {
            transformed_box(t, text_box(node)?)
        }
        _ => node.bounds_through(t),
    };
    if p[0] < x0 - reach || p[0] > x1 + reach || p[1] < y0 - reach || p[1] > y1 + reach {
        return None;
    }
    for slot in node
        .appearance
        .slots()
        .iter()
        .filter(|s| s.enabled && s.kind.uses_stroke_detail())
    {
        let (paths, rule) = super::stroke_detail::shape_paths(&node.kind)?;
        let ink = super::stroke_detail::outline(&paths, rule, slot).ok()?;
        if path_contains(&ink, FillRule::Evenodd, t, p)
            || StrokeBand::new(t, 0., tolerance_pt).hits(
                t,
                p,
                ink.iter().flat_map(Subpath::segments),
            )
        {
            return Some(HitPart::Stroke);
        }
    }
    match &node.kind {
        ArtKind::Rect { w, h, corner } => {
            if *w <= 0.0 || *h <= 0.0 {
                return None;
            }
            let r = corner.min(w.min(*h) / 2.0);
            if let Some(band) = &band
                && band.hits(t, p, rect_outline(*w, *h, r))
            {
                return Some(HitPart::Stroke);
            }
            if fill {
                let local = apply_transform(&invert(t)?, p);
                if inside_rounded_rect(local, *w, *h, r) {
                    return Some(HitPart::Fill);
                }
            }
            None
        }
        ArtKind::Ellipse { .. }
        | ArtKind::Polygon { .. }
        | ArtKind::Star { .. }
        | ArtKind::Line { .. } => {
            let path = super::shape::outline(&node.kind);
            if let Some(band) = &band
                && band.hits(t, p, path.segments())
            {
                return Some(HitPart::Stroke);
            }
            (fill && path.closed && path_contains(&[path], FillRule::Nonzero, t, p))
                .then_some(HitPart::Fill)
        }
        ArtKind::Path {
            subpaths,
            fill_rule,
        } => {
            if let Some(band) = &band
                && band.hits(t, p, subpaths.iter().flat_map(Subpath::segments))
            {
                return Some(HitPart::Stroke);
            }
            if fill && path_contains(subpaths, *fill_rule, t, p) {
                return Some(HitPart::Fill);
            }
            None
        }
        // A placed image (#874) draws its pixels over its whole box, as a
        // frame draws its map.
        ArtKind::Frame { w, h, .. }
        | ArtKind::TerrainFrame { w, h, .. }
        | ArtKind::Image { w, h, .. } => {
            if *w <= 0.0 || *h <= 0.0 {
                return None;
            }
            if let Some(band) = &band
                && band.hits(t, p, rect_outline(*w, *h, 0.0))
            {
                return Some(HitPart::Stroke);
            }
            // The map draws over the whole box, with or without a fill.
            let local = apply_transform(&invert(t)?, p);
            inside_rounded_rect(local, *w, *h, 0.0).then_some(HitPart::Fill)
        }
        // An attribution block is point text (#884); a legend's box is
        // laid out as a text's is set (#856).
        ArtKind::Text { .. } | ArtKind::Attribution { .. } | ArtKind::Legend { .. } => {
            let [bx0, by0, bx1, by1] = text_box(node)?;
            if !fill {
                return None;
            }
            let [x, y] = apply_transform(&invert(t)?, p);
            ((bx0..=bx1).contains(&x) && (by0..=by1).contains(&y)).then_some(HitPart::Fill)
        }
        ArtKind::ScaleBar { .. } | ArtKind::NorthArrow { .. } => {
            let [bx0, by0, bx1, by1] = node.kind.local_bounds();
            if !fill {
                return None;
            }
            let [x, y] = apply_transform(&invert(t)?, p);
            ((bx0..=bx1).contains(&x) && (by0..=by1).contains(&y)).then_some(HitPart::Fill)
        }
        ArtKind::SymbolInstance {
            bounds_pt: [left, top, right, bottom],
            ..
        } => {
            let [x, y] = apply_transform(&invert(t)?, p);
            (x >= *left && x <= *right && y >= *top && y <= *bottom).then_some(HitPart::Fill)
        }
        // Hit through its children above.
        ArtKind::Group { .. } => None,
    }
}

/// The visible, unlocked nodes of `page` at page point `p`, topmost first.
/// Texts are not hit here; see [`hit_page_shaped`].
pub fn hit_page(page: &Page, p: [f64; 2], tolerance_pt: f64) -> Vec<ArtHit> {
    hit_page_shaped(page, p, tolerance_pt, |_| None)
}

/// [`hit_page`], with `text_box` giving each text node's glyph box in its
/// own space (see [`hit_node_shaped`]); it is called for text nodes only.
pub fn hit_page_shaped(
    page: &Page,
    p: [f64; 2],
    tolerance_pt: f64,
    text_box: impl Fn(&ArtNode) -> Option<[f64; 4]>,
) -> Vec<ArtHit> {
    hit_scope(&page.items, &IDENTITY, p, tolerance_pt, false, text_box)
}

/// The visible nodes of `nodes` at page point `p`, topmost first: siblings
/// placed by `parent` (their parent's transform to the page: the identity
/// for a page's items, a group's world transform for its children, #855).
/// Locked nodes are skipped unless `include_locked`; a group is hit through
/// its children and reported by its own id. `text_box` is called for text
/// nodes only (see [`hit_node_shaped`]).
pub fn hit_scope(
    nodes: &[ArtNode],
    parent: &Affine,
    p: [f64; 2],
    tolerance_pt: f64,
    include_locked: bool,
    text_box: impl Fn(&ArtNode) -> Option<[f64; 4]>,
) -> Vec<ArtHit> {
    let shaped = |n: &ArtNode| match n.kind {
        ArtKind::Text { .. } | ArtKind::Attribution { .. } | ArtKind::Legend { .. } => text_box(n),
        _ => None,
    };
    nodes
        .iter()
        .rev()
        .filter(|node| node.visible && (include_locked || !node.locked))
        .filter_map(|node| {
            let t = compose(parent, &node.transform);
            hit_through(node, &t, p, tolerance_pt, &shaped).map(|part| ArtHit {
                art_id: node.id,
                part,
            })
        })
        .collect()
}

/// [`hit_scope`] of the children of `group`, whose transform to the page is
/// `world` (its groups' and its own): what the canvas tests in isolation
/// (#855). In a clipping group (#879) a child is hit only inside the clip,
/// and the clip child, which draws nothing, on its outline only (within
/// `tolerance_pt`, as a stroke), so it can still be picked and edited.
/// Empty for a node that is not a group.
pub fn hit_group(
    group: &ArtNode,
    world: &Affine,
    p: [f64; 2],
    tolerance_pt: f64,
    include_locked: bool,
    text_box: impl Fn(&ArtNode) -> Option<[f64; 4]>,
) -> Vec<ArtHit> {
    let ArtKind::Group { children, clip, .. } = &group.kind else {
        return Vec::new();
    };
    let Some(by) = mask::clip_child(children, *clip) else {
        return hit_scope(children, world, p, tolerance_pt, include_locked, text_box);
    };
    let shaped = |n: &ArtNode| match n.kind {
        ArtKind::Text { .. } | ArtKind::Attribution { .. } | ArtKind::Legend { .. } => text_box(n),
        _ => None,
    };
    let inside = inside_clip(by, &compose(world, &by.transform), p);
    children
        .iter()
        .rev()
        .filter(|node| node.visible && (include_locked || !node.locked))
        .filter_map(|node| {
            let t = compose(world, &node.transform);
            let part = if node.id == by.id {
                StrokeBand::new(&t, 0.0, tolerance_pt)
                    .hits(&t, p, outline_of(by))
                    .then_some(HitPart::Stroke)
            } else if inside {
                hit_through(node, &t, p, tolerance_pt, &shaped)
            } else {
                None
            };
            part.map(|part| ArtHit {
                art_id: node.id,
                part,
            })
        })
        .collect()
}

/// Whether page point `p` is inside the clip of `by`, a clipping group's
/// clip child drawn through `t` (#879): a rectangle's rounded box, a path's
/// closed subpaths by its fill rule, as `mask::clip_outline` draws them.
fn inside_clip(by: &ArtNode, t: &Affine, p: [f64; 2]) -> bool {
    match &by.kind {
        ArtKind::Ellipse { .. }
        | ArtKind::Polygon { .. }
        | ArtKind::Star { .. }
        | ArtKind::Line { .. } => {
            path_contains(&[super::shape::outline(&by.kind)], FillRule::Nonzero, t, p)
        }
        ArtKind::Rect { w, h, corner } => {
            if *w <= 0.0 || *h <= 0.0 {
                return false;
            }
            let r = corner.min(w.min(*h) / 2.0);
            invert(t).is_some_and(|inv| inside_rounded_rect(apply_transform(&inv, p), *w, *h, r))
        }
        ArtKind::Path {
            subpaths,
            fill_rule,
        } => path_contains(subpaths, *fill_rule, t, p),
        ArtKind::Text { .. }
        | ArtKind::Frame { .. }
        | ArtKind::TerrainFrame { .. }
        | ArtKind::Group { .. }
        | ArtKind::Image { .. }
        | ArtKind::ScaleBar { .. }
        | ArtKind::Legend { .. }
        | ArtKind::NorthArrow { .. }
        | ArtKind::SymbolInstance { .. }
        | ArtKind::Attribution { .. } => false,
    }
}

/// The outline a clip child is picked by in isolation: a rectangle's edges,
/// a path's segments.
fn outline_of(node: &ArtNode) -> Vec<Segment> {
    match &node.kind {
        ArtKind::Ellipse { .. }
        | ArtKind::Polygon { .. }
        | ArtKind::Star { .. }
        | ArtKind::Line { .. } => super::shape::outline(&node.kind).segments().collect(),
        ArtKind::Rect { w, h, corner } => rect_outline(*w, *h, corner.min(w.min(*h) / 2.0)),
        ArtKind::Path { subpaths, .. } => subpaths.iter().flat_map(Subpath::segments).collect(),
        ArtKind::Text { .. }
        | ArtKind::Frame { .. }
        | ArtKind::TerrainFrame { .. }
        | ArtKind::Group { .. }
        | ArtKind::Image { .. }
        | ArtKind::ScaleBar { .. }
        | ArtKind::Legend { .. }
        | ArtKind::NorthArrow { .. }
        | ArtKind::SymbolInstance { .. }
        | ArtKind::Attribution { .. } => Vec::new(),
    }
}

/// How far from a node's outline a point hits its stroke, in the node's own
/// space and on the page (see the module docs).
struct StrokeBand {
    /// `width / 2 + tolerance / σ_max`, in the node's own space.
    local: f64,
    /// `σ_min · width / 2 + tolerance`, on the page.
    page: f64,
    /// `σ_max · width / 2 + tolerance`: no hit lies further than this from
    /// the page-space outline.
    reach: f64,
    /// [`FLATTEN_TOLERANCE_PT`] in the node's own space: `/ σ_max`.
    local_flatten: f64,
}

impl StrokeBand {
    fn new(t: &[f64; 6], width: f64, tolerance_pt: f64) -> Self {
        let (min, max) = singular_values(t);
        Self {
            local: width / 2.0 + tolerance_pt / max,
            page: min * width / 2.0 + tolerance_pt,
            reach: max * width / 2.0 + tolerance_pt,
            local_flatten: FLATTEN_TOLERANCE_PT / max,
        }
    }

    /// Whether page point `p` is on the stroke of the local-space `outline`
    /// drawn through `t`.
    fn hits(&self, t: &[f64; 6], p: [f64; 2], outline: impl IntoIterator<Item = Segment>) -> bool {
        let q = invert(t).map(|inv| apply_transform(&inv, p));
        outline.into_iter().any(|s| {
            q.is_some_and(|q| segment_within(&s, q, self.local, self.local_flatten))
                || segment_within(&map_segment(t, &s), p, self.page, FLATTEN_TOLERANCE_PT)
        })
    }
}

/// `(σ_min, σ_max)`, the singular values of `t`'s linear part: how much it
/// shortens and lengthens a vector at most.
fn singular_values(t: &[f64; 6]) -> (f64, f64) {
    // L = [[a, c], [b, d]] is a rotation-scale part plus a reflection-scale
    // part: σ = q ± r, without the cancellation of the eigenvalues of LᵀL.
    let [a, b, c, d, _, _] = *t;
    let q = ((a + d) / 2.0).hypot((b - c) / 2.0);
    let r = ((a - d) / 2.0).hypot((b + c) / 2.0);
    ((q - r).abs(), q + r)
}

/// A rectangle's outline in its own space, as it draws: four edges and, with
/// a corner radius, the four corner cubics (`carto_core::art::rect`'s).
fn rect_outline(w: f64, h: f64, r: f64) -> Vec<Segment> {
    if r <= 0.0 {
        return vec![
            Segment::Line([0.0, 0.0], [w, 0.0]),
            Segment::Line([w, 0.0], [w, h]),
            Segment::Line([w, h], [0.0, h]),
            Segment::Line([0.0, h], [0.0, 0.0]),
        ];
    }
    let k = 0.552_284_8 * r;
    vec![
        Segment::Line([r, 0.0], [w - r, 0.0]),
        Segment::Cubic([w - r, 0.0], [w - r + k, 0.0], [w, r - k], [w, r]),
        Segment::Line([w, r], [w, h - r]),
        Segment::Cubic([w, h - r], [w, h - r + k], [w - r + k, h], [w - r, h]),
        Segment::Line([w - r, h], [r, h]),
        Segment::Cubic([r, h], [r - k, h], [0.0, h - r + k], [0.0, h - r]),
        Segment::Line([0.0, h - r], [0.0, r]),
        Segment::Cubic([0.0, r], [0.0, r - k], [r - k, 0.0], [r, 0.0]),
    ]
}

/// Whether local point `q` is inside the `w × h` box with corners rounded by
/// `r` (as the outline draws them: circular arcs).
fn inside_rounded_rect(q: [f64; 2], w: f64, h: f64, r: f64) -> bool {
    let [x, y] = q;
    if !(0.0..=w).contains(&x) || !(0.0..=h).contains(&y) {
        return false;
    }
    if r <= 0.0 {
        return true;
    }
    let cx = x.clamp(r, w - r);
    let cy = y.clamp(r, h - r);
    (x - cx).hypot(y - cy) <= r
}

fn map_segment(t: &[f64; 6], s: &Segment) -> Segment {
    let m = |p: [f64; 2]| apply_transform(t, p);
    match *s {
        Segment::Line(a, b) => Segment::Line(m(a), m(b)),
        Segment::Cubic(a, b, c, d) => Segment::Cubic(m(a), m(b), m(c), m(d)),
    }
}

/// `[min_x, min_y, max_x, max_y]` of a segment's control points: a cubic
/// lies inside their hull, and so does its flattening.
fn hull_bounds(s: &Segment) -> [f64; 4] {
    let points: &[[f64; 2]] = match s {
        Segment::Line(a, b) => &[*a, *b],
        Segment::Cubic(a, b, c, d) => &[*a, *b, *c, *d],
    };
    points.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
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
}

/// The line pieces of a segment, curves flattened to at most `flatten` (in
/// the segment's units): `n` pieces of a cubic whose second differences are
/// at most `L` long lie within `3·L / (4·n²)` of it.
fn pieces(s: &Segment, flatten: f64, mut each: impl FnMut([f64; 2], [f64; 2]) -> bool) -> bool {
    match *s {
        Segment::Line(a, b) => each(a, b),
        Segment::Cubic(p0, p1, p2, p3) => {
            let dd = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
                (a[0] - 2.0 * b[0] + c[0]).hypot(a[1] - 2.0 * b[1] + c[1])
            };
            let l = dd(p0, p1, p2).max(dd(p1, p2, p3));
            let n = (0.75 * l / flatten).sqrt().ceil();
            let n = if n.is_finite() {
                (n as usize).clamp(1, MAX_PIECES)
            } else {
                MAX_PIECES
            };
            let curve = [p0, p1, p2, p3];
            let mut from = p0;
            for i in 1..=n {
                let to = if i == n {
                    p3
                } else {
                    cubic_point(curve, i as f64 / n as f64)
                };
                if each(from, to) {
                    return true;
                }
                from = to;
            }
            false
        }
    }
}

fn distance_to_line(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    };
    (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
}

/// Whether point `p` is within `band` of segment `s` (both in one space),
/// curves flattened to at most `flatten`.
fn segment_within(s: &Segment, p: [f64; 2], band: f64, flatten: f64) -> bool {
    let [x0, y0, x1, y1] = hull_bounds(s);
    if p[0] < x0 - band || p[0] > x1 + band || p[1] < y0 - band || p[1] > y1 + band {
        return false;
    }
    pieces(s, flatten, |a, b| distance_to_line(p, a, b) <= band)
}

/// The winding number contribution of edge `a → b` around `p` (a ray to
/// +x): +1 upward across it with `p` on its left, −1 downward with `p` on
/// its right, in the y-down page (the sign convention does not matter for
/// either fill rule, only consistency).
fn winding(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> i64 {
    let left = (b[0] - a[0]) * (p[1] - a[1]) - (p[0] - a[0]) * (b[1] - a[1]);
    if a[1] <= p[1] {
        i64::from(b[1] > p[1] && left > 0.0)
    } else {
        -i64::from(b[1] <= p[1] && left < 0.0)
    }
}

/// Whether the closed subpaths of a path drawn through `t` cover page point
/// `p` by `rule`.
fn path_contains(subpaths: &[Subpath], rule: FillRule, t: &[f64; 6], p: [f64; 2]) -> bool {
    let mut wn: i64 = 0;
    for subpath in subpaths.iter().filter(|s| s.closed) {
        for segment in subpath.segments() {
            let s = map_segment(t, &segment);
            let [_, y0, x1, y1] = hull_bounds(&s);
            // An edge entirely above, below or left of the point does not
            // cross the ray to +x.
            if p[1] < y0 || p[1] > y1 || x1 < p[0] {
                continue;
            }
            pieces(&s, FLATTEN_TOLERANCE_PT, |a, b| {
                wn += winding(a, b, p);
                false
            });
        }
    }
    match rule {
        FillRule::Nonzero => wn != 0,
        FillRule::Evenodd => wn % 2 != 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::path::parse_svg_d;
    use crate::art::transform::{from_parts, rotation};
    use crate::art::{Appearance, Paint, Stroke};
    use crate::style::Color;

    fn filled_rect(w: f64, h: f64) -> ArtNode {
        let mut n = ArtNode::new("Box", ArtKind::Rect { w, h, corner: 0.0 });
        n.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        n
    }

    #[test]
    fn a_rotated_rect_is_hit_through_its_inverse_transform() {
        let mut n = filled_rect(100.0, 40.0);
        n.transform = from_parts([200.0, 100.0], 30.0, 1.0, 1.0);
        let at = |x: f64, y: f64| apply_transform(&n.transform, [x, y]);
        assert_eq!(hit_node(&n, at(50.0, 20.0), 0.0), Some(HitPart::Fill));
        assert_eq!(hit_node(&n, at(99.0, 1.0), 0.0), Some(HitPart::Fill));
        // Inside the unrotated box's bounds but outside the rotated one.
        assert_eq!(hit_node(&n, at(101.0, 20.0), 0.0), None);
        assert_eq!(hit_node(&n, [200.0 + 99.0, 100.0], 0.0), None);
        // The tolerance widens the stroke, not the fill.
        assert_eq!(hit_node(&n, at(-1.0, 20.0), 5.0), None);
        n.appearance = n
            .appearance
            .clone()
            .with_stroke(Some(Stroke::solid(Color::BLACK, 2.0)));
        assert_eq!(hit_node(&n, at(-0.9, 20.0), 0.0), Some(HitPart::Stroke));
        assert_eq!(hit_node(&n, at(-2.5, 20.0), 0.0), None);
        assert_eq!(hit_node(&n, at(-2.5, 20.0), 2.0), Some(HitPart::Stroke));
        // No fill paint, no fill hit.
        n.appearance = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 2.0)));
        assert_eq!(hit_node(&n, at(50.0, 20.0), 0.0), None);
        // A stroke of width 0 draws nothing.
        n.appearance = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 0.0)));
        assert_eq!(hit_node(&n, at(0.0, 20.0), 10.0), None);
    }

    #[test]
    fn rounded_corners_and_scaled_strokes_hit_where_they_draw() {
        let mut n = ArtNode::new(
            "Pill",
            ArtKind::Rect {
                w: 100.0,
                h: 40.0,
                corner: 20.0,
            },
        );
        n.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        assert_eq!(hit_node(&n, [50.0, 20.0], 0.0), Some(HitPart::Fill));
        assert_eq!(hit_node(&n, [1.0, 1.0], 0.0), None, "the cut corner");
        assert_eq!(hit_node(&n, [6.0, 6.0], 0.0), Some(HitPart::Fill));
        // A stroke 2 pt wide in a node scaled by 3 is 6 pt wide on the page.
        n.appearance = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 2.0)));
        n.transform = [3.0, 0.0, 0.0, 3.0, 0.0, 0.0];
        assert_eq!(hit_node(&n, [150.0, -2.9], 0.0), Some(HitPart::Stroke));
        assert_eq!(hit_node(&n, [150.0, -3.1], 0.0), None);
        // The corner arc, at 45°: radius 60 on the page, centre (60, 60).
        let d = 60.0 - 60.0 / 2f64.sqrt();
        assert_eq!(
            hit_node(&n, [d - 2.9 / 2f64.sqrt(), d - 2.9 / 2f64.sqrt()], 0.0),
            Some(HitPart::Stroke)
        );
        assert_eq!(
            hit_node(&n, [d - 3.5 / 2f64.sqrt(), d - 3.5 / 2f64.sqrt()], 0.0),
            None
        );
    }

    #[test]
    fn an_unevenly_scaled_stroke_is_hit_where_it_draws() {
        // 100 × 40 with a 2 pt stroke, scaled 4 × 1 about (100, 100): the
        // stroke is 8 pt wide on the left and right edges, 2 pt on the top
        // and bottom.
        let mut n = ArtNode::new(
            "Wide",
            ArtKind::Rect {
                w: 100.0,
                h: 40.0,
                corner: 0.0,
            },
        );
        n.appearance = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 2.0)));
        n.transform = [4.0, 0.0, 0.0, 1.0, 100.0, 100.0];
        // Inside the drawn stroke, 3 pt left of the left edge.
        assert_eq!(hit_node(&n, [97.0, 120.0], 0.0), Some(HitPart::Stroke));
        assert_eq!(hit_node(&n, [96.1, 120.0], 0.0), Some(HitPart::Stroke));
        assert_eq!(hit_node(&n, [95.9, 120.0], 0.0), None);
        // Outside it, 1.9 pt above the top edge.
        assert_eq!(hit_node(&n, [200.0, 98.1], 0.0), None);
        assert_eq!(hit_node(&n, [200.0, 99.1], 0.0), Some(HitPart::Stroke));
        // The tolerance adds the same page distance on every side.
        for tol in [0.25, 1.0, 4.0, 16.0] {
            assert_eq!(
                hit_node(&n, [100.0 - 4.0 - tol + 0.01, 120.0], tol),
                Some(HitPart::Stroke)
            );
            assert_eq!(hit_node(&n, [100.0 - 4.0 - tol - 0.01, 120.0], tol), None);
            assert_eq!(
                hit_node(&n, [300.0, 100.0 - 1.0 - tol + 0.01], tol),
                Some(HitPart::Stroke)
            );
            assert_eq!(hit_node(&n, [300.0, 100.0 - 1.0 - tol - 0.01], tol), None);
        }
        // Sheared, every drawn point is still hit and nothing far from it.
        n.transform = [2.0, 0.0, 1.5, 0.5, 100.0, 100.0];
        let at = |x: f64, y: f64| apply_transform(&n.transform, [x, y]);
        assert_eq!(hit_node(&n, at(-0.99, 20.0), 0.0), Some(HitPart::Stroke));
        assert_eq!(hit_node(&n, at(50.0, -0.99), 0.0), Some(HitPart::Stroke));
        assert_eq!(hit_node(&n, at(-1.01, 20.0), 0.0), None);
        assert_eq!(hit_node(&n, at(50.0, -1.01), 0.0), None);
    }

    #[test]
    fn singular_values_bound_how_a_transform_stretches() {
        let close = |a: f64, b: f64| (a - b).abs() < 1e-12;
        let (min, max) = singular_values(&[4.0, 0.0, 0.0, 1.0, 9.0, 9.0]);
        assert!(close(min, 1.0) && close(max, 4.0), "{min} {max}");
        let (min, max) = singular_values(&from_parts([5.0, 5.0], 30.0, 3.0, 3.0));
        assert!(close(min, 3.0) && close(max, 3.0), "{min} {max}");
        let (min, max) = singular_values(&from_parts([0.0, 0.0], 30.0, 2.0, 0.5));
        assert!(close(min, 0.5) && close(max, 2.0), "{min} {max}");
        // A reflection does not change them; a unit shear keeps the area
        // (σ_min · σ_max = |det| = 1) and stretches by the golden ratio.
        let (min, max) = singular_values(&[-4.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert!(close(min, 1.0) && close(max, 4.0), "{min} {max}");
        let (min, max) = singular_values(&[1.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
        assert!(close(min * max, 1.0) && close(max, (1.0 + 5f64.sqrt()) / 2.0));
    }

    #[test]
    fn path_fills_follow_the_fill_rule_and_open_subpaths_do_not_fill() {
        // Two nested squares drawn the same way round.
        let subpaths = parse_svg_d("M0 0 H100 V100 H0 Z M25 25 H75 V75 H25 Z").unwrap();
        let mut n = ArtNode::new(
            "Frame",
            ArtKind::Path {
                subpaths,
                fill_rule: FillRule::Evenodd,
            },
        );
        n.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        n.transform = rotation(45.0);
        let at = |n: &ArtNode, x: f64, y: f64| apply_transform(&n.transform, [x, y]);
        assert_eq!(hit_node(&n, at(&n, 10.0, 50.0), 0.0), Some(HitPart::Fill));
        assert_eq!(hit_node(&n, at(&n, 50.0, 50.0), 0.0), None, "the hole");
        if let ArtKind::Path { fill_rule, .. } = &mut n.kind {
            *fill_rule = FillRule::Nonzero;
        }
        assert_eq!(hit_node(&n, at(&n, 50.0, 50.0), 0.0), Some(HitPart::Fill));
        assert_eq!(hit_node(&n, at(&n, 101.0, 50.0), 0.0), None);
        // An open subpath has no area.
        let mut open = ArtNode::new(
            "Hook",
            ArtKind::Path {
                subpaths: parse_svg_d("M0 0 H100 V100 H0").unwrap(),
                fill_rule: FillRule::Nonzero,
            },
        );
        open.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        assert_eq!(hit_node(&open, [50.0, 50.0], 0.0), None);
    }

    #[test]
    fn text_is_a_fill_hit_inside_its_given_glyph_box_only() {
        use crate::art::{FontSpec, TextAlign};
        let mut n = ArtNode::new(
            "Title",
            ArtKind::Text {
                content: "Larkspur".into(),
                font: FontSpec::new("Georgia", 48.0),
                align: TextAlign::Left,
                tracking_pt: 0.0,
                anchor: [0.0, 0.0],
                frame: crate::art::TextFrame::Point,
                paragraph_style: None,
                overrides: Vec::new(),
                runs: Vec::new(),
                leading_pt: None,
                space_before_pt: 0.0,
                space_after_pt: 0.0,
                indent_pt: 0.0,
            },
        );
        n.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        n.transform = from_parts([100.0, 200.0], 30.0, 1.0, 1.0);
        // A synthetic glyph box: 200 wide, 40 above the baseline, 10 below.
        let glyphs = Some([0.0, -40.0, 200.0, 10.0]);
        let at = |x: f64, y: f64| apply_transform(&n.transform, [x, y]);
        let hit = |p, b| hit_node_shaped(&n, p, 0.0, b);
        assert_eq!(hit(at(100.0, -15.0), glyphs), Some(HitPart::Fill));
        assert_eq!(hit(at(199.0, 9.0), glyphs), Some(HitPart::Fill));
        // Inside the rotated box's page bounds, outside the box itself.
        assert_eq!(hit(at(201.0, 9.0), glyphs), None);
        assert_eq!(hit(at(-1.0, -15.0), glyphs), None);
        // Without the shaped box, or without a fill, text is not hit.
        assert_eq!(hit(at(100.0, -15.0), None), None);
        assert_eq!(hit_node(&n, at(100.0, -15.0), 0.0), None);
        // The tolerance widens strokes only; text has none.
        assert_eq!(hit_node_shaped(&n, at(-1.0, -15.0), 5.0, glyphs), None);
        n.appearance = Appearance::none();
        assert_eq!(hit_node_shaped(&n, at(100.0, -15.0), 0.0, glyphs), None);
        // On a page: topmost first over a rectangle, skipped when locked.
        n.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        let mut page = Page::new("Sheet", [600.0, 600.0]);
        let mut under = filled_rect(600.0, 600.0);
        under.transform = crate::art::IDENTITY;
        page.items.push(under.clone());
        page.items.push(n.clone());
        let p = at(100.0, -15.0);
        let boxes = |node: &ArtNode| {
            assert!(matches!(node.kind, ArtKind::Text { .. }));
            glyphs
        };
        let ids: Vec<ArtId> = hit_page_shaped(&page, p, 0.0, boxes)
            .iter()
            .map(|h| h.art_id)
            .collect();
        assert_eq!(ids, [n.id, under.id]);
        assert_eq!(hit_page(&page, p, 0.0).len(), 1, "no box, no text hit");
        page.items[1].locked = true;
        assert_eq!(hit_page_shaped(&page, p, 0.0, boxes).len(), 1);
    }

    /// #844: a map frame is hit in its whole box even without a fill (its
    /// map draws there), and on its neatline as a stroke.
    #[test]
    fn a_map_frame_is_a_fill_hit_anywhere_in_its_box_and_a_stroke_on_its_neatline() {
        let mut n = ArtNode::new(
            "Map",
            ArtKind::Frame {
                w: 200.0,
                h: 100.0,
                view: crate::art::FrameView::fixed([0.0, 0.0], 25_000.0),
                clip: true,
            },
        );
        n.transform = [1.0, 0.0, 0.0, 1.0, 50.0, 60.0];
        assert_eq!(hit_node(&n, [150.0, 110.0], 0.0), Some(HitPart::Fill));
        assert_eq!(hit_node(&n, [49.0, 110.0], 0.0), None);
        assert_eq!(hit_node(&n, [50.2, 110.0], 0.0), Some(HitPart::Fill));
        n.appearance = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
        assert_eq!(hit_node(&n, [50.2, 110.0], 0.0), Some(HitPart::Stroke));
        assert_eq!(hit_node(&n, [49.2, 110.0], 0.5), Some(HitPart::Stroke));
        assert_eq!(hit_node(&n, [150.0, 110.0], 0.0), Some(HitPart::Fill));
    }

    /// #874: a placed image is hit anywhere in its box, with or without a
    /// fill (its pixels draw there), and through a rotation.
    #[test]
    fn a_placed_image_is_a_fill_hit_anywhere_in_its_box() {
        let mut n = ArtNode::new(
            "Photo",
            ArtKind::Image {
                asset: "photo.png".into(),
                sha256: "0".repeat(64),
                px: [100, 50],
                crop_px: [0.0, 0.0, 100.0, 50.0],
                w: 100.0,
                h: 50.0,
                profile: None,
                link: None,
                source_name: "photo.png".into(),
            },
        );
        n.transform = [1.0, 0.0, 0.0, 1.0, 10.0, 10.0];
        assert_eq!(hit_node(&n, [60.0, 30.0], 0.0), Some(HitPart::Fill));
        assert_eq!(hit_node(&n, [111.0, 30.0], 0.0), None);
        n.transform = [0.0, 1.0, -1.0, 0.0, 60.0, 10.0];
        assert_eq!(hit_node(&n, [40.0, 60.0], 0.0), Some(HitPart::Fill));
        assert_eq!(hit_node(&n, [5.0, 60.0], 0.0), None);
    }

    #[test]
    fn hit_page_lists_topmost_first_and_skips_hidden_and_locked_nodes() {
        let mut page = Page::new("Sheet", [200.0, 200.0]);
        let mut ids = Vec::new();
        for i in 0..3 {
            let mut n = filled_rect(50.0, 50.0);
            n.transform[4] = 10.0 * f64::from(i);
            ids.push(n.id);
            page.items.push(n);
        }
        let ids_of = |page: &Page, p, tol| -> Vec<ArtId> {
            hit_page(page, p, tol).iter().map(|h| h.art_id).collect()
        };
        assert_eq!(ids_of(&page, [45.0, 25.0], 0.0), [ids[2], ids[1], ids[0]]);
        assert_eq!(ids_of(&page, [5.0, 25.0], 0.0), [ids[0]]);
        page.items[2].visible = false;
        page.items[1].locked = true;
        assert_eq!(ids_of(&page, [45.0, 25.0], 0.0), [ids[0]]);
        assert!(ids_of(&page, [150.0, 150.0], 0.0).is_empty());
    }
}
