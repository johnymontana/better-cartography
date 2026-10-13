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
        for p in self.sub_interior(a, b) {
            out.push(p);
        }
        out.push(self.point_at(b));
        out
    }

    /// Exact point count for `sub`, before allocating its storage. Clamped
    /// interpolated endpoints remain present even when they repeat a vertex.
    pub fn sub_point_count(&self, a: f32, b: f32) -> Option<usize> {
        self.sub_interior(a, b).count().checked_add(2)
    }

    fn sub_interior(&self, a: f32, b: f32) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.points
            .iter()
            .zip(&self.along)
            .filter_map(move |(p, d)| (*d > a && *d < b).then_some(*p))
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
    let mut runs = Vec::new();
    let mut current = Vec::new();
    let result: Result<(), std::convert::Infallible> =
        walk_clipped_polyline(points, rect, &mut |event| {
            match event {
                ClipEvent::Point(point) => current.push(point),
                ClipEvent::End => runs.push(std::mem::take(&mut current)),
                ClipEvent::Check => {}
            }
            Ok(())
        });
    match result {
        Ok(()) => runs,
        Err(never) => match never {},
    }
}

/// The ordinary Liang–Barsky/run walk with allocation admitted before each
/// buffer growth. For S input segments there are at most 2S emitted points
/// and S runs; no polygon half-plane expansion applies. Runs go directly into
/// the combined output, without overlapping per-line outer Vec buffers.
pub fn clip_polylines_bounded(
    lines: &[Vec<[f32; 2]>],
    rect: &Box2,
    admit: &mut crate::bounded::Admission<'_>,
) -> Result<Vec<Vec<[f32; 2]>>, String> {
    admit(0)?;
    let mut runs = Vec::new();
    let mut current = Vec::new();
    for line in lines {
        admit(0)?;
        walk_clipped_polyline(line, rect, &mut |event| {
            match event {
                ClipEvent::Point(point) => {
                    reserve_clip_slot(&mut current, admit)?;
                    current.push(point);
                }
                ClipEvent::End => {
                    reserve_clip_slot(&mut runs, admit)?;
                    runs.push(std::mem::take(&mut current));
                }
                ClipEvent::Check => admit(0)?,
            }
            Ok::<(), String>(())
        })?;
    }
    Ok(runs)
}

/// Full new backing capacity is charged while the old backing is still owned.
/// A geometric target avoids cumulatively charging a growing Vec per point.
fn reserve_clip_slot<T>(
    values: &mut Vec<T>,
    admit: &mut crate::bounded::Admission<'_>,
) -> Result<(), String> {
    if values.len() < values.capacity() {
        return Ok(());
    }
    let target = values
        .capacity()
        .checked_mul(2)
        .map(|n| n.max(4))
        .ok_or("line clipping capacity overflow")?;
    let allowed = target
        .checked_mul(2)
        .and_then(|n| n.checked_add(8))
        .ok_or("line clipping capacity overflow")?;
    admit(crate::bounded::bytes(allowed, std::mem::size_of::<T>())?)?;
    values
        .try_reserve_exact(target - values.len())
        .map_err(|e| format!("line clipping allocation failed: {e}"))?;
    if values.capacity() > allowed {
        return Err("line clipping allocation exceeded admitted capacity".into());
    }
    Ok(())
}

enum ClipEvent {
    Point([f32; 2]),
    End,
    Check,
}

/// Shared endpoint equations and run boundaries. End is emitted only after
/// two or more points; even a zero-length/tangent segment emits both endpoints.
fn walk_clipped_polyline<E>(
    points: &[[f32; 2]],
    rect: &Box2,
    emit: &mut impl FnMut(ClipEvent) -> Result<(), E>,
) -> Result<(), E> {
    let mut last = None;
    for (i, w) in points.windows(2).enumerate() {
        if i % 256 == 0 {
            emit(ClipEvent::Check)?;
        }
        let (a, b) = (w[0], w[1]);
        if !finite(&a) || !finite(&b) {
            continue;
        }
        let Some((t0, t1)) = clip_segment(a, b, rect) else {
            if last.take().is_some() {
                emit(ClipEvent::End)?;
            }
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
        if last != Some(p) {
            if last.take().is_some() {
                emit(ClipEvent::End)?;
            }
            emit(ClipEvent::Point(p))?;
        }
        emit(ClipEvent::Point(q))?;
        last = Some(q);
        if t1 < 1.0 {
            emit(ClipEvent::End)?;
            last = None;
        }
    }
    if last.is_some() {
        emit(ClipEvent::End)?;
    }
    Ok(())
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

/// Where the horizontal line at `y` comes within `r` of the edge `e`: the
/// interval of x (the line across the edge's capsule, which is convex), or
/// `None` when it stays farther.
fn near_edge(e: &Edge, y: f32, r: f32) -> Option<[f32; 2]> {
    let (a, b) = *e;
    let mut near = [f32::INFINITY, f32::NEG_INFINITY];
    let mut add = |lo: f32, hi: f32| {
        near = [near[0].min(lo), near[1].max(hi)];
    };
    // The discs round its ends.
    for p in [a, b] {
        let dy = y - p[1];
        if dy.abs() <= r {
            let dx = (r * r - dy * dy).sqrt();
            add(p[0] - dx, p[0] + dx);
        }
    }
    // The band `2r` wide along it, between its ends. `solve(c, lo, hi)`:
    // the offsets `d` of x from `a[0]` where `d · c` lies in `lo..=hi`.
    let e = [b[0] - a[0], b[1] - a[1]];
    let len2 = e[0] * e[0] + e[1] * e[1];
    if len2 > 0.0 {
        let solve = |c: f32, lo: f32, hi: f32| {
            if c == 0.0 {
                (lo <= 0.0 && hi >= 0.0).then_some((f32::NEG_INFINITY, f32::INFINITY))
            } else {
                let (p, q) = (lo / c, hi / c);
                Some((p.min(q), p.max(q)))
            }
        };
        let (dy, rl) = (y - a[1], r * len2.sqrt());
        // Between its ends, and at most `r` from its line.
        let between = solve(e[0], -dy * e[1], len2 - dy * e[1]);
        let beside = solve(e[1], dy * e[0] - rl, dy * e[0] + rl);
        if let (Some(p), Some(q)) = (between, beside) {
            let (lo, hi) = (p.0.max(q.0), p.1.min(q.1));
            if lo <= hi {
                add(a[0] + lo, a[0] + hi);
            }
        }
    }
    (near[0] <= near[1]).then_some(near)
}

/// Whether the span `s` of the horizontal line at `y` holds a point at
/// least `r` from every edge in `edges` (the edges of every ring that come
/// that near the line): a point where a disc `2r` across, centred on the
/// span, fits between the edges, whichever way they run.
pub fn clear_on_span<'a>(
    edges: impl IntoIterator<Item = &'a Edge>,
    y: f32,
    s: [f32; 2],
    r: f32,
) -> bool {
    let mut near: Vec<[f32; 2]> = edges
        .into_iter()
        .filter_map(|e| near_edge(e, y, r))
        .filter(|n| n[1] > s[0] && n[0] < s[1])
        .collect();
    near.sort_by(|a, b| a[0].total_cmp(&b[0]));
    // Sweep from the span's start: a gap between the edges' intervals is
    // clear.
    let mut x = s[0];
    for n in near {
        if n[0] > x {
            return true;
        }
        x = x.max(n[1]);
        if x >= s[1] {
            return false;
        }
    }
    x < s[1]
}

/// The distance from `p` to the segment from `a` to `b`.
pub fn segment_distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let e = [b[0] - a[0], b[1] - a[1]];
    let len2 = e[0] * e[0] + e[1] * e[1];
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * e[0] + (p[1] - a[1]) * e[1]) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    dist(p, [a[0] + e[0] * t, a[1] + e[1] * t])
}

/// Whether the segment from `a` to `b` passes through the inside of the
/// rectangle around the segment from `p` to `q`, `r` either side of it and
/// cut square at its ends; touching its sides does not count.
pub fn segment_meets_strip(a: [f32; 2], b: [f32; 2], p: [f32; 2], q: [f32; 2], r: f32) -> bool {
    let d = [q[0] - p[0], q[1] - p[1]];
    let len = d[0].hypot(d[1]);
    if len.is_nan() || len <= 0.0 || !finite(&a) || !finite(&b) {
        return false;
    }
    let u = [d[0] / len, d[1] / len];
    // In the strip's frame: x along it from `p`, y across it.
    let local = |v: [f32; 2]| {
        let w = [v[0] - p[0], v[1] - p[1]];
        [w[0] * u[0] + w[1] * u[1], w[1] * u[0] - w[0] * u[1]]
    };
    let (a, b) = (local(a), local(b));
    // Clip `a + t (b - a)`, `t` in `0..=1`, to the rectangle (Liang–Barsky).
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (start, delta, lo, hi) in [(a[0], b[0] - a[0], 0.0, len), (a[1], b[1] - a[1], -r, r)] {
        if delta == 0.0 {
            if start <= lo || start >= hi {
                return false;
            }
        } else {
            let (s0, s1) = ((lo - start) / delta, (hi - start) / delta);
            t0 = t0.max(s0.min(s1));
            t1 = t1.min(s0.max(s1));
        }
    }
    t0 < t1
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

/// Fallible export band index: counts incidences before any edge duplication.
pub(crate) fn bands_bounded(
    rings: &[Vec<[f32; 2]>],
    y0: f32,
    step: f32,
    n: usize,
    admit: &mut crate::bounded::Admission<'_>,
) -> Result<Vec<Vec<Edge>>, String> {
    let mut counts = crate::bounded::vec::<usize>(n, admit)?;
    counts.resize(n, 0);
    if n == 0 || !step.is_finite() || step <= 0.0 {
        return Ok(Vec::new());
    }
    let last = (n - 1) as f32;
    let band = |y: f32| ((y - y0) / step).floor().clamp(0.0, last) as usize;
    // Retain cleaned rings once for both passes; this matches bands' finite
    // vertex policy, including the closing edge after filtering.
    let mut clean = crate::bounded::vec(rings.len(), admit)?;
    for ring in rings {
        let mut points = crate::bounded::vec(ring.len(), admit)?;
        for (i, p) in ring.iter().enumerate() {
            if i % 256 == 0 {
                admit(0)?;
            }
            if finite(p) {
                points.push(*p);
            }
        }
        clean.push(points);
    }
    for ring in &clean {
        if ring.len() < 3 {
            continue;
        }
        for i in 0..ring.len() {
            admit(0)?;
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            let (lo, hi) = (a[1].min(b[1]), a[1].max(b[1]));
            let first = band(lo).saturating_sub(1);
            let end = band(hi).saturating_add(1).min(n - 1);
            for (k, count) in counts.iter_mut().enumerate().take(end + 1).skip(first) {
                if k % 256 == 0 {
                    admit(0)?;
                }
                if lo <= band_top(y0, step, k + 1) && hi >= band_top(y0, step, k) {
                    *count = count
                        .checked_add(1)
                        .ok_or("label band incidence overflow")?;
                }
            }
        }
    }
    let mut out = crate::bounded::vec(n, admit)?;
    for count in counts {
        out.push(crate::bounded::vec(count, admit)?);
    }
    for ring in clean {
        if ring.len() < 3 {
            continue;
        }
        for i in 0..ring.len() {
            admit(0)?;
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            let (lo, hi) = (a[1].min(b[1]), a[1].max(b[1]));
            let first = band(lo).saturating_sub(1);
            let end = band(hi).saturating_add(1).min(n - 1);
            for (k, edges) in out.iter_mut().enumerate().take(end + 1).skip(first) {
                if k % 256 == 0 {
                    admit(0)?;
                }
                if lo <= band_top(y0, step, k + 1) && hi >= band_top(y0, step, k) {
                    edges.push((a, b));
                }
            }
        }
    }
    Ok(out)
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
    fn subpoint_admission_counts_only_strict_interior_vertices_and_both_ends() {
        let line = Polyline::new(&[
            [0., 0.],
            [0., 0.],
            [3., 0.],
            [6., 0.],
            [10., 0.],
            [f32::NAN, 0.],
        ]);
        for (a, b, expected) in [
            (3., 6., vec![[3., 0.], [6., 0.]]),
            (1., 9., vec![[1., 0.], [3., 0.], [6., 0.], [9., 0.]]),
            (
                -2.,
                50.,
                vec![[0., 0.], [0., 0.], [3., 0.], [6., 0.], [10., 0.], [10., 0.]],
            ),
            (9., 1., vec![[9., 0.], [1., 0.]]),
        ] {
            assert_eq!(line.sub_point_count(a, b), Some(expected.len()));
            assert_eq!(line.sub(a, b), expected);
        }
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
    fn bounded_line_clipping_keeps_literal_runs_and_degenerate_endpoints() {
        let rect = [0., 0., 10., 10.];
        let lines = vec![
            vec![],
            vec![[4., 4.]],
            vec![[1., 1.], [5., 1.], [15., 1.], [15., 5.], [5., 5.]],
            vec![[-1., -1.], [0., 0.], [-1., 1.]],
            vec![[3., 3.], [3., 3.]],
            vec![[1., 7.], [2., 7.], [f32::NAN, 0.], [8., 8.], [9., 8.]],
        ];
        let expected = vec![
            vec![[1., 1.], [5., 1.], [10., 1.]],
            vec![[10., 5.], [5., 5.]],
            vec![[0., 0.], [0., 0.], [0., 0.]],
            vec![[3., 3.], [3., 3.]],
            vec![[1., 7.], [2., 7.]],
            vec![[8., 8.], [9., 8.]],
        ];
        let ordinary: Vec<_> = lines.iter().flat_map(|l| clip_polyline(l, &rect)).collect();
        assert_eq!(ordinary, expected);
        let mut charged = 0;
        let bounded = clip_polylines_bounded(&lines, &rect, &mut |bytes| {
            charged += bytes;
            Ok(())
        })
        .unwrap();
        assert_eq!(bounded, expected);
        assert!(charged > 0);
    }

    #[test]
    fn bounded_line_clipping_growth_is_linear_and_refusal_returns_no_partial_runs() {
        let points: Vec<_> = (0..4097)
            .map(|i| [if i % 2 == 0 { -1. } else { 11. }, 5.])
            .collect();
        let lines = vec![points];
        let rect = [0., 0., 10., 10.];
        let mut used = 0;
        let runs = clip_polylines_bounded(&lines, &rect, &mut |bytes| {
            let next = used + bytes;
            if next > 2 << 20 {
                return Err("fixed allowance exhausted".into());
            }
            used = next;
            Ok(())
        })
        .unwrap();
        assert_eq!(runs.len(), 4096);
        assert!(runs.iter().all(|r| r.len() == 2));
        assert_eq!(runs[0], vec![[0., 5.], [10., 5.]]);
        assert_eq!(runs[1], vec![[10., 5.], [0., 5.]]);
        assert!(used < 2 << 20);
        assert_eq!(runs, clip_polyline(&lines[0], &rect));
        assert!(
            clip_polylines_bounded(&lines, &rect, &mut |bytes| {
                if bytes > 0 {
                    Err("no storage".into())
                } else {
                    Ok(())
                }
            })
            .unwrap_err()
            .contains("no storage")
        );
        let mut checks = 0;
        let mut allocated = 0;
        let error = clip_polylines_bounded(&lines, &rect, &mut |bytes| {
            if bytes == 0 {
                checks += 1;
                if checks == 4 {
                    return Err("cancelled during clipping".into());
                }
            }
            allocated += bytes;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error, "cancelled during clipping");
        assert!(allocated > 0 && allocated < used);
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

    /// A disc fits on a span where it is clear of every edge, measured to
    /// the edges, not along the span: a strip slanted across the line is as
    /// narrow as it is across itself.
    #[test]
    fn clear_on_span_measures_to_the_edges() {
        let edges = |rings: &[Vec<[f32; 2]>]| -> Vec<Edge> {
            rings
                .iter()
                .flat_map(|r| (0..r.len()).map(move |i| (r[i], r[(i + 1) % r.len()])))
                .collect()
        };
        // A 20 px square: a disc up to 20 across fits in its middle.
        let square = edges(&[vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]]]);
        assert!(clear_on_span(&square, 10.0, [0.0, 20.0], 9.5));
        assert!(!clear_on_span(&square, 10.0, [0.0, 20.0], 10.5));
        // Nearer its top, the top edge is nearer.
        assert!(!clear_on_span(&square, 5.0, [0.0, 20.0], 6.0));
        assert!(clear_on_span(&square, 5.0, [0.0, 20.0], 4.5));
        // A strip 14 px across at 45° to the line: the line crosses it over
        // 14√2 ≈ 19.8 px, but a disc only 14 across fits.
        let s = 14.0 * std::f32::consts::SQRT_2;
        let slant = edges(&[vec![
            [0.0, 0.0],
            [s, 0.0],
            [s + 100.0, 100.0],
            [100.0, 100.0],
        ]]);
        assert!(clear_on_span(&slant, 50.0, [50.0, 50.0 + s], 6.5));
        assert!(!clear_on_span(&slant, 50.0, [50.0, 50.0 + s], 7.5));
        // A hole on one side: clear beside it.
        let holed = edges(&[
            vec![[0.0, 0.0], [40.0, 0.0], [40.0, 40.0], [0.0, 40.0]],
            vec![[25.0, 15.0], [35.0, 15.0], [35.0, 25.0], [25.0, 25.0]],
        ]);
        assert!(clear_on_span(&holed, 20.0, [0.0, 25.0], 7.5));
        assert!(!clear_on_span(&holed, 20.0, [35.0, 40.0], 7.5));
        assert!(!clear_on_span(&[], 0.0, [0.0, 0.0], 1.0));
    }

    #[test]
    fn segments_meet_strips_and_points() {
        let (p, q) = ([0.0, 0.0], [10.0, 0.0]);
        // Across it, along its side, and clear of it.
        assert!(segment_meets_strip([5.0, -5.0], [5.0, 5.0], p, q, 2.0));
        assert!(segment_meets_strip([2.0, 1.0], [8.0, 1.5], p, q, 2.0));
        assert!(!segment_meets_strip([0.0, 2.0], [10.0, 2.0], p, q, 2.0));
        assert!(!segment_meets_strip([5.0, 3.0], [5.0, 9.0], p, q, 2.0));
        // Cut square at its ends: past them is outside.
        assert!(!segment_meets_strip([11.0, -5.0], [11.0, 5.0], p, q, 2.0));
        assert!(segment_meets_strip([-1.0, 3.0], [3.0, -1.0], p, q, 2.0));
        assert!(!segment_meets_strip([1.0, 1.0], [2.0, 1.0], p, p, 2.0));
        assert_eq!(segment_distance([5.0, 3.0], p, q), 3.0);
        assert_eq!(segment_distance([13.0, 4.0], p, q), 5.0);
        assert_eq!(segment_distance([3.0, 4.0], p, p), 5.0);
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
