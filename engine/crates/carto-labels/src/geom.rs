//! Small planar helpers in output pixels: boxes, polylines measured by
//! length, and clipping to the viewport.

/// `[min_x, min_y, max_x, max_y]`.
pub type Box2 = [f32; 4];

/// Whether two boxes share interior: boxes that only touch do not overlap.
pub fn overlaps(a: &Box2, b: &Box2) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// The smallest box holding every box, or `None` for none.
pub fn union(boxes: &[Box2]) -> Option<Box2> {
    let (first, rest) = boxes.split_first()?;
    Some(rest.iter().fold(*first, |u, b| {
        [
            u[0].min(b[0]),
            u[1].min(b[1]),
            u[2].max(b[2]),
            u[3].max(b[3]),
        ]
    }))
}

fn finite(p: &[f32; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// A polyline with the distance along it at every vertex.
#[derive(Debug, Clone)]
pub struct Polyline {
    points: Vec<[f32; 2]>,
    /// `along[i]`: distance from the start to `points[i]`.
    along: Vec<f32>,
}

impl Polyline {
    /// Non-finite points and repeated points are dropped.
    pub fn new(points: &[[f32; 2]]) -> Self {
        let mut pts: Vec<[f32; 2]> = Vec::with_capacity(points.len());
        let mut along = Vec::with_capacity(points.len());
        for p in points.iter().filter(|p| finite(p)) {
            match pts.last() {
                Some(last) if last == p => {}
                Some(last) => {
                    along.push(along.last().copied().unwrap_or(0.0) + dist(*last, *p));
                    pts.push(*p);
                }
                None => {
                    along.push(0.0);
                    pts.push(*p);
                }
            }
        }
        Polyline { points: pts, along }
    }

    pub fn length(&self) -> f32 {
        self.along.last().copied().unwrap_or(0.0)
    }

    /// The vertices with their distance from the start.
    pub fn vertices(&self) -> impl Iterator<Item = ([f32; 2], f32)> + '_ {
        self.points.iter().copied().zip(self.along.iter().copied())
    }

    pub fn first(&self) -> Option<[f32; 2]> {
        self.points.first().copied()
    }

    pub fn last(&self) -> Option<[f32; 2]> {
        self.points.last().copied()
    }

    /// The segment that holds distance `d` (clamped to the line).
    fn segment(&self, d: f32) -> usize {
        let n = self.points.len();
        if n < 2 {
            return 0;
        }
        // The first vertex at or beyond `d`, minus one.
        let i = self.along.partition_point(|&a| a < d);
        i.clamp(1, n - 1) - 1
    }

    /// The point at distance `d` from the start, clamped to the line.
    pub fn point_at(&self, d: f32) -> [f32; 2] {
        match self.points.len() {
            0 => [f32::NAN, f32::NAN],
            1 => self.points[0],
            _ => {
                let i = self.segment(d);
                let (a, b) = (self.points[i], self.points[i + 1]);
                let len = self.along[i + 1] - self.along[i];
                let t = if len > 0.0 {
                    ((d - self.along[i]) / len).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
            }
        }
    }

    /// The direction of the segment at distance `d`, in radians (y down).
    pub fn angle_at(&self, d: f32) -> f32 {
        if self.points.len() < 2 {
            return 0.0;
        }
        let i = self.segment(d);
        let (a, b) = (self.points[i], self.points[i + 1]);
        (b[1] - a[1]).atan2(b[0] - a[0])
    }

    /// The part of the line from distance `a` to `b` (`a < b`), its
    /// vertices in between included.
    pub fn sub(&self, a: f32, b: f32) -> Vec<[f32; 2]> {
        let mut out = vec![self.point_at(a)];
        for (p, d) in self.points.iter().zip(&self.along) {
            if *d > a && *d < b {
                out.push(*p);
            }
        }
        out.push(self.point_at(b));
        out
    }
}

/// The angle from `a` to `b` wrapped into `-π..=π`.
pub fn angle_diff(a: f32, b: f32) -> f32 {
    let mut d = b - a;
    while d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    }
    while d < -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    d
}

/// Clip a polyline to `rect`: the runs of it inside, in order. Liang–Barsky
/// per segment; a run ends where the line leaves the rectangle.
pub fn clip_polyline(points: &[[f32; 2]], rect: &Box2) -> Vec<Vec<[f32; 2]>> {
    let mut runs: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut current: Vec<[f32; 2]> = Vec::new();
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        if !finite(&a) || !finite(&b) {
            continue;
        }
        let Some((t0, t1)) = clip_segment(a, b, rect) else {
            if current.len() >= 2 {
                runs.push(std::mem::take(&mut current));
            }
            current.clear();
            continue;
        };
        // The ends exactly, so that consecutive segments join.
        let lerp = |t: f32| {
            if t <= 0.0 {
                a
            } else if t >= 1.0 {
                b
            } else {
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
            }
        };
        let (p, q) = (lerp(t0), lerp(t1));
        if current.last() != Some(&p) {
            if current.len() >= 2 {
                runs.push(std::mem::take(&mut current));
            }
            current.clear();
            current.push(p);
        }
        current.push(q);
        if t1 < 1.0 {
            runs.push(std::mem::take(&mut current));
        }
    }
    if current.len() >= 2 {
        runs.push(current);
    }
    runs.retain(|r| r.len() >= 2);
    runs
}

/// The parameters `t0 <= t1` in `0..=1` of the part of segment `a`–`b`
/// inside `rect`, or `None` when it misses.
fn clip_segment(a: [f32; 2], b: [f32; 2], rect: &Box2) -> Option<(f32, f32)> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let mut t0 = 0.0f32;
    let mut t1 = 1.0f32;
    for (p, q) in [
        (-dx, a[0] - rect[0]),
        (dx, rect[2] - a[0]),
        (-dy, a[1] - rect[1]),
        (dy, rect[3] - a[1]),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

/// Clip a closed ring to `rect` (Sutherland–Hodgman). The result may run
/// along the rectangle's edges; it is empty when the ring misses it.
pub fn clip_ring(ring: &[[f32; 2]], rect: &Box2) -> Vec<[f32; 2]> {
    let mut out: Vec<[f32; 2]> = ring.iter().copied().filter(finite).collect();
    if out.first() == out.last() {
        out.pop();
    }
    // (inside test, intersection with the edge) for each of the four edges.
    let edges: [(usize, f32, bool); 4] = [
        (0, rect[0], true),  // x >= min_x
        (0, rect[2], false), // x <= max_x
        (1, rect[1], true),  // y >= min_y
        (1, rect[3], false), // y <= max_y
    ];
    for (axis, value, keep_greater) in edges {
        if out.is_empty() {
            break;
        }
        let inside = |p: &[f32; 2]| {
            if keep_greater {
                p[axis] >= value
            } else {
                p[axis] <= value
            }
        };
        let cross = |a: [f32; 2], b: [f32; 2]| {
            let t = (value - a[axis]) / (b[axis] - a[axis]);
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        };
        let input = std::mem::take(&mut out);
        let mut prev = *input.last().expect("not empty");
        for p in input {
            match (inside(&prev), inside(&p)) {
                (true, true) => out.push(p),
                (true, false) => out.push(cross(prev, p)),
                (false, true) => {
                    out.push(cross(prev, p));
                    out.push(p);
                }
                (false, false) => {}
            }
            prev = p;
        }
    }
    out
}

/// Shoelace area, positive either way round.
pub fn ring_area(ring: &[[f32; 2]]) -> f32 {
    let n = ring.len();
    if n < 3 {
        return 0.0;
    }
    let mut s = 0.0f64;
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        s += a[0] as f64 * b[1] as f64 - b[0] as f64 * a[1] as f64;
    }
    (s.abs() / 2.0) as f32
}

/// Even–odd point in polygon over all rings (holes included).
pub fn point_in_rings(p: [f32; 2], rings: &[Vec<[f32; 2]>]) -> bool {
    let mut inside = false;
    for ring in rings {
        let n = ring.len();
        if n < 3 {
            continue;
        }
        let mut j = n - 1;
        for i in 0..n {
            let (a, b) = (ring[i], ring[j]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
            {
                inside = !inside;
            }
            j = i;
        }
    }
    inside
}

/// An edge of a ring: from, to.
pub type Edge = ([f32; 2], [f32; 2]);

/// Horizontal bands over the rings: for each `k` in `0..n`, the edges
/// (each ring closed, non-finite points skipped, rings of fewer than three
/// points left out) that reach into band `k`,
/// from [`band_top`]`(y0, step, k)` to `band_top(y0, step, k + 1)`, edges
/// included. An edge that crosses several bands is in each of them, so
/// band `k`'s edges hold every edge that [`crossings`] at its top would
/// count.
pub fn bands(rings: &[Vec<[f32; 2]>], y0: f32, step: f32, n: usize) -> Vec<Vec<Edge>> {
    let mut out: Vec<Vec<Edge>> = vec![Vec::new(); n];
    if n == 0 || step.is_nan() || step <= 0.0 {
        return out;
    }
    let last = (n - 1) as f32;
    let band = |y: f32| ((y - y0) / step).floor().clamp(0.0, last) as usize;
    for ring in rings {
        let points: Vec<[f32; 2]> = ring.iter().copied().filter(finite).collect();
        let m = points.len();
        if m < 3 {
            continue;
        }
        for i in 0..m {
            let (a, b) = (points[i], points[(i + 1) % m]);
            let (lo, hi) = (a[1].min(b[1]), a[1].max(b[1]));
            // Rounding may put an end a band off: widen by one, then test
            // against the bands' edges as `band_top` computes them.
            let first = band(lo).saturating_sub(1);
            let end = (band(hi) + 1).min(n - 1);
            for (k, edges) in out.iter_mut().enumerate().take(end + 1).skip(first) {
                if lo <= band_top(y0, step, k + 1) && hi >= band_top(y0, step, k) {
                    edges.push((a, b));
                }
            }
        }
    }
    out
}

/// The top of band `k` of [`bands`].
pub fn band_top(y0: f32, step: f32, k: usize) -> f32 {
    y0 + k as f32 * step
}

/// Where `edges` cross the horizontal line at `y`, sorted: by the even–odd
/// rule the line is inside between the first and second, the third and
/// fourth, and so on. An edge counts when one end is below the line and the
/// other on or above it, so a vertex on the line counts once.
pub fn crossings(edges: &[Edge], y: f32) -> Vec<f32> {
    let mut xs: Vec<f32> = edges
        .iter()
        .filter(|(a, b)| (a[1] > y) != (b[1] > y))
        .map(|(a, b)| a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]))
        .collect();
    xs.sort_by(f32::total_cmp);
    xs
}

/// The spans of the line at `y` inside the rings `edges` belong to (even–odd).
pub fn spans(edges: &[Edge], y: f32) -> Vec<[f32; 2]> {
    crossings(edges, y)
        .chunks_exact(2)
        .map(|c| [c[0], c[1]])
        .filter(|s| s[1] > s[0])
        .collect()
}

/// Where the line through `p` along unit direction `u` crosses the rings:
/// the nearest crossing behind `p` and ahead of it, as distances along `u`
/// (`(-a, b)` with `a, b > 0`), or `None` when it is not enclosed.
pub fn chord_through(p: [f32; 2], u: [f32; 2], rings: &[Vec<[f32; 2]>]) -> Option<(f32, f32)> {
    let mut behind = f32::NEG_INFINITY;
    let mut ahead = f32::INFINITY;
    for ring in rings {
        let n = ring.len();
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            let e = [b[0] - a[0], b[1] - a[1]];
            // p + t u = a + s e
            let denom = u[0] * e[1] - u[1] * e[0];
            if denom.abs() < 1e-9 {
                continue;
            }
            let w = [a[0] - p[0], a[1] - p[1]];
            let t = (w[0] * e[1] - w[1] * e[0]) / denom;
            let s = (w[0] * u[1] - w[1] * u[0]) / denom;
            if !(0.0..=1.0).contains(&s) {
                continue;
            }
            if t < 0.0 {
                behind = behind.max(t);
            } else if t > 0.0 {
                ahead = ahead.min(t);
            }
        }
    }
    (behind.is_finite() && ahead.is_finite()).then_some((behind, ahead))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polyline_measures_and_interpolates() {
        let l = Polyline::new(&[[0.0, 0.0], [10.0, 0.0], [10.0, 0.0], [10.0, 10.0]]);
        assert_eq!(l.length(), 20.0);
        assert_eq!(l.point_at(5.0), [5.0, 0.0]);
        assert_eq!(l.point_at(15.0), [10.0, 5.0]);
        assert_eq!(l.point_at(-3.0), [0.0, 0.0]);
        assert_eq!(l.point_at(99.0), [10.0, 10.0]);
        assert!((l.angle_at(15.0) - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert_eq!(l.sub(5.0, 15.0), vec![[5.0, 0.0], [10.0, 0.0], [10.0, 5.0]]);
    }

    #[test]
    fn polylines_clip_into_runs() {
        let rect = [0.0, 0.0, 10.0, 10.0];
        // In, out across the right edge, back in.
        let runs = clip_polyline(
            &[[1.0, 1.0], [5.0, 1.0], [15.0, 1.0], [15.0, 5.0], [5.0, 5.0]],
            &rect,
        );
        assert_eq!(
            runs,
            vec![
                vec![[1.0, 1.0], [5.0, 1.0], [10.0, 1.0]],
                vec![[10.0, 5.0], [5.0, 5.0]]
            ]
        );
        assert!(clip_polyline(&[[20.0, 20.0], [30.0, 30.0]], &rect).is_empty());
    }

    #[test]
    fn rings_clip_to_the_rectangle() {
        let square = vec![[-5.0, -5.0], [5.0, -5.0], [5.0, 5.0], [-5.0, 5.0]];
        let clipped = clip_ring(&square, &[0.0, 0.0, 10.0, 10.0]);
        assert_eq!(ring_area(&clipped), 25.0);
        assert!(clip_ring(&square, &[20.0, 20.0, 30.0, 30.0]).is_empty());
    }

    /// A square with a square hole, cut into 4 px bands: the edges of each
    /// band, and the spans inside at its top.
    #[test]
    fn bands_hold_their_edges_and_spans_skip_holes() {
        let rings = vec![
            vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            vec![[5.0, 5.0], [15.0, 5.0], [15.0, 15.0], [5.0, 15.0]],
        ];
        let bands = bands(&rings, 0.0, 4.0, 5);
        assert_eq!(bands.len(), 5);
        // Band 0 (y 0..4): the top edge and both sides of the outer ring.
        assert_eq!(bands[0].len(), 3);
        // Band 1 (y 4..8): the sides, and the hole's top edge and sides.
        assert_eq!(bands[1].len(), 5);
        assert_eq!(spans(&bands[0], 2.0), vec![[0.0, 20.0]]);
        assert_eq!(spans(&bands[2], 10.0), vec![[0.0, 5.0], [15.0, 20.0]]);
        // Crossing the hole's top edge: a vertex on the line counts once.
        assert_eq!(spans(&bands[1], 5.0), vec![[0.0, 5.0], [15.0, 20.0]]);
        assert!(spans(&bands[4], 30.0).is_empty());
        assert!(super::bands(&rings, 0.0, 0.0, 3).iter().all(Vec::is_empty));
    }

    #[test]
    fn chords_and_containment() {
        let rings = vec![vec![[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]]];
        assert!(point_in_rings([5.0, 5.0], &rings));
        assert!(!point_in_rings([25.0, 5.0], &rings));
        let (a, b) = chord_through([5.0, 5.0], [1.0, 0.0], &rings).unwrap();
        assert_eq!((a, b), (-5.0, 15.0));
        assert!(overlaps(&[0.0, 0.0, 2.0, 2.0], &[1.0, 1.0, 3.0, 3.0]));
        assert!(!overlaps(&[0.0, 0.0, 2.0, 2.0], &[2.0, 0.0, 3.0, 2.0]));
    }
}
