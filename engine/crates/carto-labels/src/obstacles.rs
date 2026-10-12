//! Obstacles: map symbols labels must not cover, seeded into the placer's
//! R-tree before any label.

use crate::geom::{self, Box2};

/// A box no label may overlap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Obstacle {
    /// `[min_x, min_y, max_x, max_y]` in output pixels.
    pub bbox: Box2,
    /// The layer whose symbol this is. An obstacle never blocks a candidate
    /// of the same layer (a road's labels sit on the road); `None` blocks
    /// every label, its own feature's included (a marker).
    pub layer: Option<u32>,
}

impl Obstacle {
    pub fn new(bbox: Box2) -> Self {
        Obstacle { bbox, layer: None }
    }

    /// Whether this obstacle blocks a candidate of `layer`.
    pub fn blocks(&self, layer: Option<u32>) -> bool {
        match (self.layer, layer) {
            (Some(a), Some(b)) => a != b,
            _ => true,
        }
    }
}

/// Boxes along a stroked polyline: each segment cut into pieces at most
/// `step` long, each piece's bounding box grown by half the stroke `width`.
pub fn stroke_obstacles(
    line: &[[f32; 2]],
    width: f32,
    step: f32,
    layer: Option<u32>,
) -> Vec<Obstacle> {
    let half = if width.is_finite() {
        width.max(0.0) / 2.0
    } else {
        0.0
    };
    let step = if step.is_finite() && step > 0.0 {
        step
    } else {
        16.0
    };
    let mut out = Vec::new();
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        if !(a.iter().chain(&b).all(|v| v.is_finite())) {
            continue;
        }
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let pieces = (len / step).ceil().max(1.0) as usize;
        for k in 0..pieces {
            let t0 = k as f32 / pieces as f32;
            let t1 = (k + 1) as f32 / pieces as f32;
            let p = [a[0] + (b[0] - a[0]) * t0, a[1] + (b[1] - a[1]) * t0];
            let q = [a[0] + (b[0] - a[0]) * t1, a[1] + (b[1] - a[1]) * t1];
            out.push(Obstacle {
                bbox: [
                    p[0].min(q[0]) - half,
                    p[1].min(q[1]) - half,
                    p[0].max(q[0]) + half,
                    p[1].max(q[1]) + half,
                ],
                layer,
            });
        }
    }
    out
}

/// Boxes covering a filled polygon, its interior and its edges: the rings
/// (each closed, filled by the even–odd rule as the scene fills polygons)
/// cut into horizontal bands `step` high from the polygon's top, each band
/// covered by one box per stretch of its width that the polygon reaches
/// into. Every point of the polygon is in a box (or on its edge), and a box
/// reaches out of the polygon by less than a band's height, within the
/// polygon's bounding box: a band is covered where the polygon enters it
/// at all. Clip the rings to the view first, so that the number of boxes
/// stays bounded by the view's height however far the polygon reaches.
pub fn fill_obstacles(rings: &[Vec<[f32; 2]>], step: f32, layer: Option<u32>) -> Vec<Obstacle> {
    let step = if step.is_finite() && step > 0.0 {
        step
    } else {
        16.0
    };
    let (mut top, mut bottom) = (f32::INFINITY, f32::NEG_INFINITY);
    for p in rings
        .iter()
        .filter(|r| r.len() >= 3)
        .flatten()
        .filter(|p| p[0].is_finite() && p[1].is_finite())
    {
        top = top.min(p[1]);
        bottom = bottom.max(p[1]);
    }
    if top > bottom {
        return Vec::new();
    }
    let n = (((bottom - top) / step).ceil() as usize).max(1);
    let mut out = Vec::new();
    for (k, edges) in geom::bands(rings, top, step, n).iter().enumerate() {
        let y0 = geom::band_top(top, step, k);
        let y1 = geom::band_top(top, step, k + 1).min(bottom);
        // A point of the polygon in the band lies straight below a point
        // inside the polygon on the band's top line, or below an edge in
        // the band: the stretches are the spans inside at the top and the
        // pieces of the edges in the band, merged.
        let mut stretches = geom::spans(edges, y0);
        stretches.extend(
            edges
                .iter()
                .filter_map(|&(a, b)| piece_between(a, b, y0, y1)),
        );
        stretches.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let mut merged: Vec<[f32; 2]> = Vec::with_capacity(stretches.len());
        for s in stretches {
            match merged.last_mut() {
                Some(m) if s[0] <= m[1] => m[1] = m[1].max(s[1]),
                _ => merged.push(s),
            }
        }
        out.extend(merged.into_iter().map(|s| Obstacle {
            bbox: [s[0], y0, s[1], y1.max(y0)],
            layer,
        }));
    }
    out
}

/// The x extent of the part of edge `a`–`b` between `y0` and `y1`, or
/// `None` when it has none, or only a point or a horizontal run on one of
/// those lines: the band beside it covers that.
fn piece_between(a: [f32; 2], b: [f32; 2], y0: f32, y1: f32) -> Option<[f32; 2]> {
    let (lo, hi) = (a[1].min(b[1]).max(y0), a[1].max(b[1]).min(y1));
    if lo > hi || (lo == hi && (lo == y0 || hi == y1)) {
        return None;
    }
    if a[1] == b[1] {
        return Some([a[0].min(b[0]), a[0].max(b[0])]);
    }
    let x_at = |y: f32| a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]);
    let (p, q) = (x_at(lo), x_at(hi));
    Some([p.min(q), p.max(q)])
}

pub fn stroke_obstacles_bounded(
    line: &[[f32; 2]],
    width: f32,
    step: f32,
    layer: Option<u32>,
    admit: &mut crate::bounded::Admission<'_>,
) -> Result<Vec<Obstacle>, String> {
    let half = if width.is_finite() {
        width.max(0.0) / 2.0
    } else {
        0.0
    };
    let step = if step.is_finite() && step > 0.0 {
        step
    } else {
        16.0
    };
    let mut out = Vec::new();
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        if !(a.iter().chain(&b).all(|v| v.is_finite())) {
            continue;
        }
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let pieces = crate::bounded::count((len / step).ceil().max(1.0))?;
        admit(crate::bounded::bytes(
            pieces,
            4 * std::mem::size_of::<Obstacle>(),
        )?)?;
        out.try_reserve(pieces)
            .map_err(|e| format!("stroke obstacle allocation failed: {e}"))?;
        for k in 0..pieces {
            if k % 256 == 0 {
                admit(0)?;
            }
            let t0 = k as f32 / pieces as f32;
            let t1 = (k + 1) as f32 / pieces as f32;
            let p = [a[0] + (b[0] - a[0]) * t0, a[1] + (b[1] - a[1]) * t0];
            let q = [a[0] + (b[0] - a[0]) * t1, a[1] + (b[1] - a[1]) * t1];
            out.push(Obstacle {
                bbox: [
                    p[0].min(q[0]) - half,
                    p[1].min(q[1]) - half,
                    p[0].max(q[0]) + half,
                    p[1].max(q[1]) + half,
                ],
                layer,
            });
        }
    }
    Ok(out)
}

pub fn fill_obstacles_bounded(
    rings: &[Vec<[f32; 2]>],
    step: f32,
    layer: Option<u32>,
    admit: &mut crate::bounded::Admission<'_>,
) -> Result<Vec<Obstacle>, String> {
    let step = if step.is_finite() && step > 0.0 {
        step
    } else {
        16.0
    };
    let (mut top, mut bottom) = (f32::INFINITY, f32::NEG_INFINITY);
    for p in rings
        .iter()
        .filter(|r| r.len() >= 3)
        .flatten()
        .filter(|p| p[0].is_finite() && p[1].is_finite())
    {
        top = top.min(p[1]);
        bottom = bottom.max(p[1]);
    }
    if top > bottom {
        return Ok(Vec::new());
    }
    let n = crate::bounded::count(((bottom - top) / step).ceil())?.max(1);
    let mut out = Vec::new();
    for (k, edges) in geom::bands_bounded(rings, top, step, n, admit)?
        .iter()
        .enumerate()
    {
        // Crossings + spans + extended stretches + merged spans + retained
        // obstacles, including capacity growth (at most 2 spans per edge).
        admit(crate::bounded::bytes(edges.len(), 256)?)?;
        out.try_reserve(edges.len().saturating_mul(2))
            .map_err(|e| format!("fill obstacle allocation failed: {e}"))?;
        let y0 = geom::band_top(top, step, k);
        let y1 = geom::band_top(top, step, k + 1).min(bottom);
        // A point of the polygon in the band lies straight below a point
        // inside the polygon on the band's top line, or below an edge in
        // the band: the stretches are the spans inside at the top and the
        // pieces of the edges in the band, merged.
        let mut stretches = geom::spans(edges, y0);
        stretches.extend(
            edges
                .iter()
                .filter_map(|&(a, b)| piece_between(a, b, y0, y1)),
        );
        stretches.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let mut merged: Vec<[f32; 2]> = Vec::with_capacity(stretches.len());
        for s in stretches {
            match merged.last_mut() {
                Some(m) if s[0] <= m[1] => m[1] = m[1].max(s[1]),
                _ => merged.push(s),
            }
        }
        out.extend(merged.into_iter().map(|s| Obstacle {
            bbox: [s[0], y0, s[1], y1.max(y0)],
            layer,
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxes(obstacles: &[Obstacle]) -> Vec<Box2> {
        obstacles.iter().map(|o| o.bbox).collect()
    }

    /// Whether `p` is in one of the boxes, edges included.
    fn covered(p: [f32; 2], obstacles: &[Obstacle]) -> bool {
        obstacles.iter().any(|o| {
            p[0] >= o.bbox[0] && p[0] <= o.bbox[2] && p[1] >= o.bbox[1] && p[1] <= o.bbox[3]
        })
    }

    #[test]
    fn fills_become_bands_of_boxes() {
        let rect = vec![vec![[10.0, 10.0], [50.0, 10.0], [50.0, 30.0], [10.0, 30.0]]];
        let obstacles = fill_obstacles(&rect, 8.0, Some(2));
        assert_eq!(
            boxes(&obstacles),
            [
                [10.0, 10.0, 50.0, 18.0],
                [10.0, 18.0, 50.0, 26.0],
                [10.0, 26.0, 50.0, 30.0]
            ]
        );
        assert!(obstacles.iter().all(|o| o.layer == Some(2)));

        // A hole stays free, its edges on the bands' lines adding nothing.
        let framed = vec![
            vec![[0.0, 0.0], [40.0, 0.0], [40.0, 40.0], [0.0, 40.0]],
            vec![[10.0, 10.0], [30.0, 10.0], [30.0, 30.0], [10.0, 30.0]],
        ];
        let obstacles = fill_obstacles(&framed, 10.0, None);
        assert_eq!(
            boxes(&obstacles),
            [
                [0.0, 0.0, 40.0, 10.0],
                [0.0, 10.0, 10.0, 20.0],
                [30.0, 10.0, 40.0, 20.0],
                [0.0, 20.0, 10.0, 30.0],
                [30.0, 20.0, 40.0, 30.0],
                [0.0, 30.0, 40.0, 40.0]
            ]
        );
        assert!(fill_obstacles(&[], 8.0, None).is_empty());
        assert!(fill_obstacles(&[vec![[0.0, 0.0], [1.0, 1.0]]], 8.0, None).is_empty());
    }

    /// Slanted edges and a notch: every point of the polygon is covered,
    /// and nothing beyond a band's height outside it.
    #[test]
    fn fills_are_covered_with_little_to_spare() {
        // A "V" opening upwards: two arms meeting at the bottom.
        let v = vec![vec![
            [0.0, 0.0],
            [12.0, 0.0],
            [25.0, 40.0],
            [38.0, 0.0],
            [50.0, 0.0],
            [30.0, 60.0],
            [20.0, 60.0],
        ]];
        let step = 8.0;
        let obstacles = fill_obstacles(&v, step, None);
        // Four bands with an arm each side, the band where the arms meet,
        // three bands of the stem.
        assert_eq!(obstacles.len(), 4 * 2 + 1 + 3);
        for i in 0..=100 {
            for j in 0..=120 {
                let p = [i as f32 * 0.5, j as f32 * 0.5];
                if geom::point_in_rings(p, &v) {
                    assert!(covered(p, &obstacles), "{p:?} uncovered");
                }
                // Outside, a point is covered only within a band's height
                // of the polygon (or its edge), straight up or down.
                if covered(p, &obstacles) && !geom::point_in_rings(p, &v) {
                    let near = (-9..=9).any(|d| {
                        [-0.25, 0.0, 0.25]
                            .iter()
                            .any(|dx| geom::point_in_rings([p[0] + dx, p[1] + d as f32], &v))
                    });
                    assert!(near, "{p:?} covered far from the polygon");
                }
            }
        }
        // The notch between the arms is free a band below its top.
        assert!(!covered([25.0, 20.0], &obstacles));
    }

    #[test]
    fn strokes_become_boxes_along_them() {
        // 40 px in three pieces, then 10 px in one, a 2 px stroke.
        let obstacles =
            stroke_obstacles(&[[0.0, 0.0], [40.0, 0.0], [40.0, 10.0]], 2.0, 16.0, Some(3));
        let third = 40.0 / 3.0;
        let expected = [
            [-1.0, -1.0, third + 1.0, 1.0],
            [third - 1.0, -1.0, 2.0 * third + 1.0, 1.0],
            [2.0 * third - 1.0, -1.0, 41.0, 1.0],
            [39.0, -1.0, 41.0, 11.0],
        ];
        assert_eq!(obstacles.len(), expected.len());
        for (o, e) in obstacles.iter().zip(expected) {
            assert!(
                o.bbox.iter().zip(e).all(|(a, b)| (a - b).abs() < 1e-4),
                "{:?} vs {e:?}",
                o.bbox
            );
        }
        assert!(obstacles.iter().all(|o| o.layer == Some(3)));
    }

    #[test]
    fn same_layer_obstacles_do_not_block() {
        let road = Obstacle {
            bbox: [0.0; 4],
            layer: Some(1),
        };
        assert!(!road.blocks(Some(1)));
        assert!(road.blocks(Some(2)));
        assert!(road.blocks(None));
        assert!(Obstacle::new([0.0; 4]).blocks(Some(1)));
    }
}
