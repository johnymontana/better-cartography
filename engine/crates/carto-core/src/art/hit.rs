//! Hit tests of page artwork (#846): which nodes a page point is on, by
//! stable [`ArtId`], through each node's inverse transform (ADR 0015).
//!
//! A node is hit where it draws ([`ArtKind::to_items`]):
//!
//! - its **stroke** where the point is within half the stroke's width on
//!   the page, `width · sqrt(|det|) / 2`, plus `tolerance_pt`, of its
//!   outline: a rectangle's exact edges (its rounded corners as the cubics
//!   it draws), a path's segments, curves flattened to at most
//!   [`FLATTEN_TOLERANCE_PT`] in page space. A stroke of width 0 is not
//!   drawn and not hit;
//! - otherwise its **fill** where the point is inside: a rectangle's
//!   rounded box, tested in the node's own space through the inverse
//!   transform; a path's closed subpaths by its fill rule (the winding
//!   number of the page-space outline). No fill paint means no fill hit,
//!   and an open subpath is a line, never an area.
//!
//! The stroke is drawn over the fill, so a point on both is a stroke hit.
//! [`hit_page`] skips hidden and locked nodes and lists the rest topmost
//! first (the page's last item first). The tolerance is in page points: a
//! caller at zoom `z` that wants `n` screen points passes `n / z`.
//!
//! The kind `match` lives here, without a catch-all arm, so a slice that
//! adds a kind adds its hit test.

use serde::{Deserialize, Serialize};

use super::path::{Segment, Subpath, cubic_point};
use super::transform::invert;
use super::{ArtId, ArtKind, ArtNode, FillRule, Page, apply_transform};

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
/// a node that passed [`ArtNode::validate`].
pub fn hit_node(node: &ArtNode, p: [f64; 2], tolerance_pt: f64) -> Option<HitPart> {
    let t = &node.transform;
    let band = node
        .appearance
        .stroke()
        .map(|s| s.width_pt())
        .filter(|w| *w > 0.0)
        .map(|w| {
            let [a, b, c, d, _, _] = *t;
            w * (a * d - b * c).abs().sqrt() / 2.0 + tolerance_pt
        });
    let fill = node.appearance.fill_paint().is_some();
    // Nothing drawn reaches further than the bounds plus the band.
    let reach = band.unwrap_or(0.0);
    let [x0, y0, x1, y1] = node.page_bounds();
    if p[0] < x0 - reach || p[0] > x1 + reach || p[1] < y0 - reach || p[1] > y1 + reach {
        return None;
    }
    match &node.kind {
        ArtKind::Rect { w, h, corner } => {
            if *w <= 0.0 || *h <= 0.0 {
                return None;
            }
            let r = corner.min(w.min(*h) / 2.0);
            if let Some(band) = band {
                let outline = rect_outline(*w, *h, r);
                if outline
                    .iter()
                    .any(|s| segment_within(&map_segment(t, s), p, band))
                {
                    return Some(HitPart::Stroke);
                }
            }
            if fill {
                let local = apply_transform(&invert(t)?, p);
                if inside_rounded_rect(local, *w, *h, r) {
                    return Some(HitPart::Fill);
                }
            }
            None
        }
        ArtKind::Path {
            subpaths,
            fill_rule,
        } => {
            if let Some(band) = band
                && subpaths
                    .iter()
                    .flat_map(Subpath::segments)
                    .any(|s| segment_within(&map_segment(t, &s), p, band))
            {
                return Some(HitPart::Stroke);
            }
            if fill && path_contains(subpaths, *fill_rule, t, p) {
                return Some(HitPart::Fill);
            }
            None
        }
    }
}

/// The visible, unlocked nodes of `page` at page point `p`, topmost first.
pub fn hit_page(page: &Page, p: [f64; 2], tolerance_pt: f64) -> Vec<ArtHit> {
    page.items
        .iter()
        .rev()
        .filter(|node| node.visible && !node.locked)
        .filter_map(|node| {
            hit_node(node, p, tolerance_pt).map(|part| ArtHit {
                art_id: node.id,
                part,
            })
        })
        .collect()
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

/// The line pieces of a page-space segment, curves flattened to at most
/// [`FLATTEN_TOLERANCE_PT`]: `n` pieces of a cubic whose second differences
/// are at most `L` long lie within `3·L / (4·n²)` of it.
fn pieces(s: &Segment, mut each: impl FnMut([f64; 2], [f64; 2]) -> bool) -> bool {
    match *s {
        Segment::Line(a, b) => each(a, b),
        Segment::Cubic(p0, p1, p2, p3) => {
            let dd = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
                (a[0] - 2.0 * b[0] + c[0]).hypot(a[1] - 2.0 * b[1] + c[1])
            };
            let l = dd(p0, p1, p2).max(dd(p1, p2, p3));
            let n = (0.75 * l / FLATTEN_TOLERANCE_PT).sqrt().ceil();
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

/// Whether page point `p` is within `band` of the page-space segment `s`.
fn segment_within(s: &Segment, p: [f64; 2], band: f64) -> bool {
    let [x0, y0, x1, y1] = hull_bounds(s);
    if p[0] < x0 - band || p[0] > x1 + band || p[1] < y0 - band || p[1] > y1 + band {
        return false;
    }
    pieces(s, |a, b| distance_to_line(p, a, b) <= band)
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
            pieces(&s, |a, b| {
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
