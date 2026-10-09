//! Obstacles: map symbols labels must not cover, seeded into the placer's
//! R-tree before any label.

use crate::geom::Box2;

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

#[cfg(test)]
mod tests {
    use super::*;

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
