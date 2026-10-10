//! Polyline geometry for strokes (#210): smoothing, parallel offsets and
//! arrow heads. Everything here works on the polylines the scene builder
//! has already put into points (one per viewport pixel, `y` down), just
//! before it builds the display list's paths, so the canvas, PNG and SVG
//! exports draw the same curve and labels, which read the feature's own
//! geometry, do not move.
//!
//! "Left" is left as the map is read, of the line's direction: with `y`
//! pointing down, the left of a direction `(x, y)` is `(y, -x)`.

/// Most a mitre may reach from its corner, as a multiple of the offset
/// distance: an outside corner sharper than that is bevelled, an inside one
/// stops there.
pub const MITRE_LIMIT: f32 = 4.0;

/// Chaikin's corner cutting, `iterations` times: each replaces every
/// segment by the points a quarter and three quarters along it, which
/// rounds every corner. An open polyline keeps its first and last points (a
/// line with `n` points has `2n - 2` after one iteration); a closed ring,
/// given with or without its closing point, is cut all the way round
/// (`2n` points for `n` corners) and returned closed. Fewer than three
/// points come back as they are.
pub fn chaikin(points: &[[f32; 2]], iterations: u8, closed: bool) -> Vec<[f32; 2]> {
    let mut pts = points.to_vec();
    if iterations == 0 || pts.len() < 3 {
        return pts;
    }
    if closed {
        strip_closing_point(&mut pts);
        if pts.len() < 3 {
            return points.to_vec();
        }
    }
    for _ in 0..iterations {
        let n = pts.len();
        let mut out = Vec::with_capacity(2 * n);
        if closed {
            for i in 0..n {
                let (a, b) = (pts[i], pts[(i + 1) % n]);
                out.push(lerp(a, b, 0.25));
                out.push(lerp(a, b, 0.75));
            }
        } else {
            out.push(pts[0]);
            for i in 0..n - 1 {
                let (a, b) = (pts[i], pts[i + 1]);
                if i > 0 {
                    out.push(lerp(a, b, 0.25));
                }
                if i + 1 < n - 1 {
                    out.push(lerp(a, b, 0.75));
                }
            }
            out.push(pts[n - 1]);
        }
        pts = out;
    }
    if closed {
        pts.push(pts[0]);
    }
    pts
}

/// The polyline `d` points to the left of `points` (to the right for a
/// negative `d`): each segment moved sideways by `d`, neighbours joined at
/// the mitre, the point where the moved segments' lines meet. An outside
/// corner whose mitre would reach more than [`MITRE_LIMIT`] × `|d|` from the
/// corner is bevelled (both moved ends kept); on the inside the mitre stops
/// at that distance. A segment shorter than `|d|` between two corners that
/// both turn towards the offset (the inside of a hairpin) is dropped first,
/// its ends merged, so the offset does not loop back over itself.
///
/// A closed ring (`closed`, given with or without its closing point) is
/// offset all the way round and returned closed. Repeated points are
/// ignored; fewer than two distinct points, or `d == 0`, come back as they
/// are.
///
/// Self-intersections that remain on sharp inner bends (a segment shorter
/// than the offset next to a single sharp corner) are not removed.
pub fn offset_polyline(points: &[[f32; 2]], d: f32, closed: bool) -> Vec<[f32; 2]> {
    if d == 0.0 || !d.is_finite() {
        return points.to_vec();
    }
    let mut pts = dedup(points);
    if closed {
        strip_closing_point(&mut pts);
        if pts.len() < 3 {
            return points.to_vec();
        }
    } else if pts.len() < 2 {
        return points.to_vec();
    }
    drop_inside_segments(&mut pts, d, closed);
    let n = pts.len();
    let segments = if closed { n } else { n - 1 };
    // Left normal of each segment.
    let normals: Vec<[f32; 2]> = (0..segments)
        .map(|i| left_normal(pts[i], pts[(i + 1) % n]))
        .collect();
    let mut out = Vec::with_capacity(n + 4);
    for (i, &corner) in pts.iter().enumerate() {
        let (before, after) = if closed {
            (Some((i + segments - 1) % segments), Some(i))
        } else {
            (i.checked_sub(1), (i < segments).then_some(i))
        };
        match (before, after) {
            (Some(a), Some(b)) => join(&mut out, corner, normals[a], normals[b], d),
            (Some(a), None) => out.push(add(corner, scale(normals[a], d))),
            (None, Some(b)) => out.push(add(corner, scale(normals[b], d))),
            (None, None) => {}
        }
    }
    if closed && let Some(&first) = out.first() {
        out.push(first);
    }
    out
}

/// An arrow head with its tip at `tip`, pointing along `direction` (which
/// need not be of unit length): `[left base corner, tip, right base
/// corner]`, the base `length` behind the tip and `2 × half_width` across,
/// perpendicular to the direction.
pub fn arrow_head(
    tip: [f32; 2],
    direction: [f32; 2],
    length: f32,
    half_width: f32,
) -> [[f32; 2]; 3] {
    let u = normalize(direction).unwrap_or([1.0, 0.0]);
    let base = sub(tip, scale(u, length));
    let n = [u[1], -u[0]];
    [
        add(base, scale(n, half_width)),
        tip,
        sub(base, scale(n, half_width)),
    ]
}

/// `points` with the last `length` points of its length cut off: the
/// polyline up to the point that far from its end, and that point. `None`
/// when the polyline is no longer than `length`.
pub fn trim_end(points: &[[f32; 2]], length: f32) -> Option<(Vec<[f32; 2]>, [f32; 2])> {
    let mut rest = length;
    for i in (1..points.len()).rev() {
        let (a, b) = (points[i - 1], points[i]);
        let seg = dist(a, b);
        if seg > rest {
            let p = lerp(b, a, rest / seg);
            let mut kept = points[..i].to_vec();
            kept.push(p);
            return Some((kept, p));
        }
        rest -= seg;
    }
    None
}

/// The length of a polyline.
pub fn length(points: &[[f32; 2]]) -> f32 {
    points.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// Join the two moved segments meeting at `corner` (left normals `na`
/// before it, `nb` after it), as [`offset_polyline`] describes.
fn join(out: &mut Vec<[f32; 2]>, corner: [f32; 2], na: [f32; 2], nb: [f32; 2], d: f32) {
    let sum = add(na, nb);
    let m = normalize(sum);
    // How far the mitre reaches, as a multiple of |d|: 1 / cos(half the
    // turn).
    let reach = m.map(|m| dot(m, na)).filter(|c| *c > 1e-6).map(|c| 1.0 / c);
    match (m, reach) {
        (Some(m), Some(r)) if r <= MITRE_LIMIT => out.push(add(corner, scale(m, d * r))),
        (Some(m), Some(_)) if turns_inside(na, nb, d) => {
            out.push(add(corner, scale(m, d * MITRE_LIMIT)))
        }
        // An outside corner too sharp for a mitre, or the line doubling
        // back on itself.
        _ => {
            out.push(add(corner, scale(na, d)));
            out.push(add(corner, scale(nb, d)));
        }
    }
}

/// Whether a corner from a segment with left normal `na` to one with `nb`
/// turns towards the side an offset of `d` lies on.
fn turns_inside(na: [f32; 2], nb: [f32; 2], d: f32) -> bool {
    // The direction after the corner is `nb` turned back: `(-nb.y, nb.x)`.
    let after = [-nb[1], nb[0]];
    dot(after, na) * d > 0.0
}

/// Merge the ends of every segment shorter than `|d|` whose corners at both
/// ends turn towards the offset, until none is left. The ends of an open
/// line stay; at least three points are kept.
///
/// Linear in the number of points: the points are a linked list, a scan
/// moves forward one segment at a time, and a merge (which turns only the
/// corners at the merged point and its two neighbours) steps back two
/// segments to re-check those it touched. A ring is scanned until a whole
/// lap merges nothing.
fn drop_inside_segments(pts: &mut Vec<[f32; 2]>, d: f32, closed: bool) {
    let n = pts.len();
    if n <= 3 {
        return;
    }
    let limit = d.abs();
    let mut next: Vec<usize> = (1..=n).map(|i| i % n).collect();
    let mut prev: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let mut live = n;
    let corner_inside = |pts: &[[f32; 2]], prev: &[usize], next: &[usize], i: usize| {
        turns_inside(
            left_normal(pts[prev[i]], pts[i]),
            left_normal(pts[i], pts[next[i]]),
            d,
        )
    };
    // An open line's first point is 0 and its last `n - 1`. Neither is ever
    // removed: a merge keeps `i` and removes `next[i]`, and the scan stays
    // between them.
    let mut removed = vec![false; n];
    let mut i = if closed { 0 } else { 1 };
    // Checks in a row that merged nothing: once that is a whole lap (or an
    // open line's scan reaches its end), no segment is left to merge.
    let mut quiet = 0;
    while live > 3 && quiet < live {
        let j = next[i];
        if !closed && j == n - 1 {
            break;
        }
        let merge = dist(pts[i], pts[j]) < limit
            && corner_inside(pts, &prev, &next, i)
            && corner_inside(pts, &prev, &next, j);
        if !merge {
            quiet += 1;
            i = next[i];
            continue;
        }
        pts[i] = lerp(pts[i], pts[j], 0.5);
        let k = next[j];
        next[i] = k;
        prev[k] = i;
        removed[j] = true;
        live -= 1;
        quiet = 0;
        // The merged point moved, which turns the corners at it and at both
        // its neighbours: re-check from the segment two back (the scan has
        // yet to reach the one after `k`), but never an open line's first.
        for _ in 0..2 {
            if closed || prev[i] != 0 {
                i = prev[i];
            }
        }
    }
    // Start where the points did, or after the first point if it went.
    let start = removed.iter().position(|r| !r).unwrap_or(0);
    let mut out = Vec::with_capacity(live);
    let mut k = start;
    for _ in 0..live {
        out.push(pts[k]);
        k = next[k];
    }
    *pts = out;
}

fn dedup(points: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut out: Vec<[f32; 2]> = Vec::with_capacity(points.len());
    for &p in points {
        if out.last().is_none_or(|q| dist(*q, p) > 1e-6) {
            out.push(p);
        }
    }
    out
}

fn strip_closing_point(pts: &mut Vec<[f32; 2]>) {
    while pts.len() > 1
        && pts
            .first()
            .zip(pts.last())
            .is_some_and(|(a, b)| dist(*a, *b) <= 1e-6)
    {
        pts.pop();
    }
}

fn left_normal(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    let u = normalize(sub(b, a)).unwrap_or([1.0, 0.0]);
    [u[1], -u[0]]
}

fn lerp(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn add(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn scale(a: [f32; 2], s: f32) -> [f32; 2] {
    [a[0] * s, a[1] * s]
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn normalize(a: [f32; 2]) -> Option<[f32; 2]> {
    let len = a[0].hypot(a[1]);
    (len > 1e-9).then(|| [a[0] / len, a[1] / len])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        dist(a, b) < 1e-4
    }

    fn assert_points(actual: &[[f32; 2]], expected: &[[f32; 2]]) {
        assert_eq!(actual.len(), expected.len(), "{actual:?} vs {expected:?}");
        for (a, e) in actual.iter().zip(expected) {
            assert!(close(*a, *e), "{actual:?} vs {expected:?}");
        }
    }

    #[test]
    fn a_straight_line_moves_by_d_to_its_left() {
        // Eastwards on screen; left (north on the map) is up, `-y`.
        let line = [[0.0, 10.0], [5.0, 10.0], [10.0, 10.0]];
        assert_points(
            &offset_polyline(&line, 2.0, false),
            &[[0.0, 8.0], [5.0, 8.0], [10.0, 8.0]],
        );
        assert_points(
            &offset_polyline(&line, -2.0, false),
            &[[0.0, 12.0], [5.0, 12.0], [10.0, 12.0]],
        );
        assert_eq!(offset_polyline(&line, 0.0, false), line);
    }

    #[test]
    fn a_right_angle_gets_a_mitre_at_d_root_two() {
        // East, then down the screen (south): a right turn, so the left
        // offset is the outside of the corner.
        let line = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]];
        let out = offset_polyline(&line, 1.0, false);
        assert_points(&out, &[[0.0, -1.0], [11.0, -1.0], [11.0, 10.0]]);
        assert!((dist(out[1], line[1]) - 2f32.sqrt()).abs() < 1e-5);
        // The inside of the same corner.
        let inside = offset_polyline(&line, -1.0, false);
        assert_points(&inside, &[[0.0, 1.0], [9.0, 1.0], [9.0, 10.0]]);
    }

    #[test]
    fn a_sharp_outside_corner_is_bevelled() {
        // A spike back almost along itself, turning right: the mitre would
        // reach about 20 × d from the corner.
        let line = [[0.0, 0.0], [10.0, 0.0], [0.0, 1.0]];
        let out = offset_polyline(&line, 1.0, false);
        assert_eq!(out.len(), 4, "both moved ends at the corner: {out:?}");
        assert!(close(out[1], [10.0, -1.0]), "{out:?}");
        assert!((dist(out[2], line[1]) - 1.0).abs() < 1e-4, "{out:?}");
        // On the inside the mitre stops at the limit.
        let inside = offset_polyline(&line, -1.0, false);
        assert_eq!(inside.len(), 3, "{inside:?}");
        assert!((dist(inside[1], line[1]) - MITRE_LIMIT).abs() < 1e-4);
    }

    #[test]
    fn a_hairpin_drops_the_inside_segment() {
        // East, a short step down, back west: a U turning right, so a
        // negative offset is inside it, and the step (1) is shorter than
        // the offset (2).
        let hairpin = [[0.0, 0.0], [10.0, 0.0], [10.0, 1.0], [0.0, 1.0]];
        let out = offset_polyline(&hairpin, -2.0, false);
        assert_eq!(out.len(), 3, "the step is gone: {out:?}");
        assert!(
            out.iter().all(|p| p[0] <= 10.0),
            "nothing reaches past the bend: {out:?}"
        );
        // Outside the U the step stays, with a mitre at both corners.
        let outside = offset_polyline(&hairpin, 2.0, false);
        assert_points(
            &outside,
            &[[0.0, -2.0], [12.0, -2.0], [12.0, 3.0], [0.0, 3.0]],
        );
    }

    /// The pass as first written: merge the lowest-indexed qualifying
    /// segment, then search again from the start. Quadratic, kept to check
    /// the linear pass against.
    fn drop_inside_segments_reference(pts: &mut Vec<[f32; 2]>, d: f32, closed: bool) {
        let limit = d.abs();
        loop {
            let n = pts.len();
            if n <= 3 {
                return;
            }
            let corner_inside = |i: usize| {
                let prev = pts[(i + n - 1) % n];
                let next = pts[(i + 1) % n];
                turns_inside(left_normal(prev, pts[i]), left_normal(pts[i], next), d)
            };
            let (first, last) = if closed { (0, n) } else { (1, n - 2) };
            let found = (first..last).find(|&i| {
                let j = (i + 1) % n;
                dist(pts[i], pts[j]) < limit && corner_inside(i) && corner_inside(j)
            });
            let Some(i) = found else { return };
            let j = (i + 1) % n;
            pts[i] = lerp(pts[i], pts[j], 0.5);
            pts.remove(j);
        }
    }

    /// A ring of `n` points round a circle of radius `r`, each moved up to
    /// `noise` in or out (a fixed pseudo-random sequence): the outline of a
    /// dense, unsimplified polygon, with many short segments inside sharp
    /// little bends.
    fn noisy_ring(n: usize, r: f32, noise: f32) -> Vec<[f32; 2]> {
        let mut seed: u32 = 0x2545_f491;
        let mut ring: Vec<[f32; 2]> = (0..n)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let jitter = (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                let rr = r + jitter * noise;
                [400.0 + rr * a.cos(), 400.0 + rr * a.sin()]
            })
            .collect();
        ring.push(ring[0]);
        ring
    }

    #[test]
    fn dropping_inside_segments_matches_the_first_merge_first_pass() {
        for (n, d) in [(200, 1.5), (200, -1.5), (500, 3.0), (500, -3.0), (60, -8.0)] {
            for closed in [true, false] {
                let mut pts = dedup(&noisy_ring(n, 30.0, 3.0));
                strip_closing_point(&mut pts);
                let mut expected = pts.clone();
                drop_inside_segments_reference(&mut expected, d, closed);
                drop_inside_segments(&mut pts, d, closed);
                assert!(expected.len() < n, "nothing merged for {n} {d} {closed}");
                if closed {
                    // The same ring, though it may start at another point.
                    assert_eq!(pts.len(), expected.len(), "{n} {d} {closed}");
                    let s = expected
                        .iter()
                        .position(|p| close(*p, pts[0]))
                        .expect("same points");
                    let rotated: Vec<_> = expected[s..]
                        .iter()
                        .chain(&expected[..s])
                        .copied()
                        .collect();
                    assert_points(&pts, &rotated);
                } else {
                    assert_points(&pts, &expected);
                }
            }
        }
    }

    #[test]
    fn offsetting_a_dense_ring_takes_linear_time() {
        // 20 000 short segments, and 80 000 after smoothing. In a debug
        // build the linear pass takes about 10 ms for all four offsets and
        // the quadratic reference about 20 s. The budget leaves room for a
        // slow CI runner.
        let ring = noisy_ring(20_000, 300.0, 1.0);
        let smoothed = chaikin(&ring, 2, true);
        let start = std::time::Instant::now();
        for d in [1.5, -1.5] {
            let out = offset_polyline(&ring, d, true);
            assert_eq!(out.first(), out.last());
            let out = offset_polyline(&smoothed, d, true);
            assert_eq!(out.first(), out.last());
        }
        let took = start.elapsed();
        assert!(took.as_millis() < 1500, "offsetting took {took:?}");
    }

    #[test]
    fn a_ring_stays_closed() {
        // Counter-clockwise on the map (clockwise on screen, y down): left
        // is inside.
        let square = [
            [0.0, 10.0],
            [10.0, 10.0],
            [10.0, 0.0],
            [0.0, 0.0],
            [0.0, 10.0],
        ];
        let inner = offset_polyline(&square, 1.0, true);
        assert_points(
            &inner,
            &[[1.0, 9.0], [9.0, 9.0], [9.0, 1.0], [1.0, 1.0], [1.0, 9.0]],
        );
        let outer = offset_polyline(&square, -1.0, true);
        assert_eq!(outer.first(), outer.last());
        assert_points(
            &outer[..4],
            &[[-1.0, 11.0], [11.0, 11.0], [11.0, -1.0], [-1.0, -1.0]],
        );
        // Without the closing point, the same.
        assert_eq!(offset_polyline(&square[..4], 1.0, true), inner);
    }

    #[test]
    fn chaikin_doubles_the_vertices_and_keeps_the_ends() {
        let line = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [20.0, 10.0]];
        let mut n = line.len();
        for iterations in 1..=4 {
            let out = chaikin(&line, iterations, false);
            n = 2 * n - 2;
            assert_eq!(out.len(), n, "{iterations} iterations");
            assert_eq!(out[0], line[0]);
            assert_eq!(out[out.len() - 1], line[3]);
        }
        assert_points(
            &chaikin(&line, 1, false),
            &[
                [0.0, 0.0],
                [7.5, 0.0],
                [10.0, 2.5],
                [10.0, 7.5],
                [12.5, 10.0],
                [20.0, 10.0],
            ],
        );
        assert_eq!(chaikin(&line, 0, false), line);
        assert_eq!(chaikin(&line[..2], 3, false), &line[..2]);
    }

    #[test]
    fn chaikin_rounds_a_square_ring_symmetrically() {
        let square = [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0], [0.0, 0.0]];
        let out = chaikin(&square, 1, true);
        assert_eq!(out.len(), 9, "8 corners and the closing point: {out:?}");
        assert_eq!(out.first(), out.last());
        assert_points(
            &out[..8],
            &[
                [1.0, 0.0],
                [3.0, 0.0],
                [4.0, 1.0],
                [4.0, 3.0],
                [3.0, 4.0],
                [1.0, 4.0],
                [0.0, 3.0],
                [0.0, 1.0],
            ],
        );
        // Every point the same distance from the centre after more rounds.
        let round = chaikin(&square, 3, true);
        assert_eq!(round.len(), 4 * 8 + 1);
        let r = |p: &[f32; 2]| dist(*p, [2.0, 2.0]);
        let quarter = round.len() / 4;
        for i in 0..quarter {
            for k in 1..4 {
                assert!((r(&round[i]) - r(&round[i + k * quarter])).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn an_arrow_head_has_its_tip_at_the_end_and_its_base_across() {
        let [left, tip, right] = arrow_head([10.0, 0.0], [5.0, 0.0], 4.0, 2.0);
        assert_eq!(tip, [10.0, 0.0]);
        // East: left is up the screen.
        assert_points(&[left, right], &[[6.0, -2.0], [6.0, 2.0]]);
        let base = sub(right, left);
        assert!(dot(base, [1.0, 0.0]).abs() < 1e-6, "perpendicular");
        // Any direction: the base is perpendicular and `length` behind.
        let dir = [3.0, -4.0];
        let [l, t, r] = arrow_head([1.0, 1.0], dir, 5.0, 1.5);
        assert_eq!(t, [1.0, 1.0]);
        assert!(dot(sub(r, l), dir).abs() < 1e-4);
        assert!((dist(lerp(l, r, 0.5), t) - 5.0).abs() < 1e-4);
        assert!((dist(l, r) - 3.0).abs() < 1e-4);
    }

    #[test]
    fn trimming_cuts_the_end_off_by_length() {
        let line = [[0.0, 0.0], [10.0, 0.0], [10.0, 3.0]];
        let (kept, at) = trim_end(&line, 5.0).unwrap();
        assert_points(&kept, &[[0.0, 0.0], [8.0, 0.0]]);
        assert_eq!(at, kept[1]);
        assert!((length(&kept) - 8.0).abs() < 1e-5);
        assert!(trim_end(&line, 13.0).is_none());
    }
}
