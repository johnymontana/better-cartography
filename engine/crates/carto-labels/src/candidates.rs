//! Candidate positions for point, line and polygon labels.
//!
//! Every generator takes the label's **extent**: the box of its laid-out
//! text around the anchor, `[min_x, min_y, max_x, max_y]` in output pixels,
//! halo included, where the anchor is the centre of the first baseline (text
//! aligned on its centre). `min_y` is negative: above the baseline. The
//! generators return [`Position`]s, cheapest first; the caller turns them
//! into [`Candidate`](crate::Candidate)s with the label's id and priority.

use geo_types::{Coord, LineString, Polygon};

use crate::geom::{self, Box2, Polyline};

/// One place a label can go.
#[derive(Debug, Clone, PartialEq)]
pub struct Position {
    /// What the label covers there, tested for collision. Never empty.
    pub boxes: Vec<Box2>,
    /// Lower is better among one label's positions.
    pub cost: f32,
    /// Straight text (`path` is `None`): the anchor point, the centre of the
    /// first baseline. Text along `path`: the distance along the path to the
    /// anchor, then the baseline's offset from the path, positive towards
    /// the bottom of the glyphs (what `TextItem::origin` holds).
    pub anchor: [f32; 2],
    /// The baseline of text along a path, in the direction it reads.
    pub path: Option<Vec<[f32; 2]>>,
    /// A leader line from the feature to the label: `[from, to]`.
    pub leader: Option<[[f32; 2]; 2]>,
}

impl Position {
    /// A straight label covering one box, anchored at the box's centre.
    pub fn boxed(bbox: Box2, cost: f32) -> Self {
        Position {
            boxes: vec![bbox],
            cost,
            anchor: [(bbox[0] + bbox[2]) / 2.0, (bbox[1] + bbox[3]) / 2.0],
            path: None,
            leader: None,
        }
    }

    /// The box around every box.
    pub fn bbox(&self) -> Box2 {
        geom::union(&self.boxes).unwrap_or([f32::NAN; 4])
    }
}

fn size(extent: &Box2) -> Option<(f32, f32)> {
    let (w, h) = (extent[2] - extent[0], extent[3] - extent[1]);
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

// Points --------------------------------------------------------------------

/// Point label options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointOptions {
    /// Half the size of the symbol drawn at the point (the marker's radius,
    /// half its outline included); labels keep clear of its bounding box.
    pub radius: f32,
    /// Gap between the symbol and the label.
    pub offset: f32,
    /// Leader length: eight more positions this much farther out, each
    /// joined to the point by a leader line.
    pub leader: Option<f32>,
}

/// The eight positions around a point, in order of preference (Imhof):
/// north-east, north-west, south-east, south-west, east, west, north,
/// south. `(x, y)` with y down.
pub const POINT_DIRECTIONS: [(i8, i8); 8] = [
    (1, -1),
    (-1, -1),
    (1, 1),
    (-1, 1),
    (1, 0),
    (-1, 0),
    (0, -1),
    (0, 1),
];

/// Width of the band around a leader line that other labels keep clear of.
const LEADER_CLEARANCE: f32 = 2.0;
/// Length of the boxes a leader's band is cut into.
const LEADER_STEP: f32 = 8.0;

/// Eight positions around `point` with rising cost, in the order of
/// [`POINT_DIRECTIONS`], the label's box `radius + offset` from the point on
/// each axis it is moved along; with a leader, eight more farther out, each
/// with the leader from the symbol's edge to the label's nearest point,
/// which collides like the label (boxes along it, after the label's own).
pub fn point_candidates(extent: Box2, point: [f32; 2], options: PointOptions) -> Vec<Position> {
    let Some((w, h)) = size(&extent) else {
        return Vec::new();
    };
    if !(point[0].is_finite() && point[1].is_finite()) {
        return Vec::new();
    }
    let radius = finite_or_zero(options.radius);
    let d = radius + finite_or_zero(options.offset);
    let ring = |d: f32, base: f32, leader: bool| {
        POINT_DIRECTIONS
            .iter()
            .enumerate()
            .map(move |(i, &(ux, uy))| {
                let x0 = match ux {
                    1 => point[0] + d,
                    -1 => point[0] - d - w,
                    _ => point[0] - w / 2.0,
                };
                let y0 = match uy {
                    -1 => point[1] - d - h,
                    1 => point[1] + d,
                    _ => point[1] - h / 2.0,
                };
                let b = [x0, y0, x0 + w, y0 + h];
                let mut boxes = vec![b];
                let leader = leader.then(|| {
                    let (ux, uy) = (f32::from(ux), f32::from(uy));
                    let len = ux.hypot(uy);
                    let at = |t: f32| [point[0] + ux / len * t, point[1] + uy / len * t];
                    let to = [point[0].clamp(b[0], b[2]), point[1].clamp(b[1], b[3])];
                    // The leader collides too, its band starting just clear
                    // of the symbol's box (whose corner is `radius * len`
                    // away along a diagonal).
                    let clear = len * (radius + LEADER_CLEARANCE / 2.0) + 0.5;
                    boxes.extend(
                        crate::stroke_obstacles(
                            &[at(clear), to],
                            LEADER_CLEARANCE,
                            LEADER_STEP,
                            None,
                        )
                        .into_iter()
                        .map(|o| o.bbox),
                    );
                    [at(radius), to]
                });
                Position {
                    boxes,
                    cost: base + i as f32 / 8.0,
                    anchor: [x0 - extent[0], y0 - extent[1]],
                    path: None,
                    leader,
                }
            })
    };
    let mut out: Vec<Position> = ring(d, 0.0, false).collect();
    if let Some(len) = options.leader.filter(|l| l.is_finite() && *l > 0.0) {
        out.extend(ring(d + len, 1.0, true));
    }
    out
}

fn finite_or_zero(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

// Lines ---------------------------------------------------------------------

/// Line label options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineOptions {
    /// Distance between repeated labels along the line; `None` labels it
    /// once, near its middle. A distance shorter than the label is taken
    /// as the label's width: closer labels would only collide, and a tiny
    /// distance would make millions of them.
    pub repeat: Option<f32>,
    /// Turn labels on stretches running right to left so they read left to
    /// right.
    pub upright: bool,
    /// The sharpest bend allowed under a label, in radians: at each vertex,
    /// between the stretches half a text height long either side of it.
    pub max_angle: f32,
}

impl Default for LineOptions {
    fn default() -> Self {
        LineOptions {
            repeat: None,
            upright: true,
            max_angle: std::f32::consts::FRAC_PI_4,
        }
    }
}

/// How many positions to try per label along a line.
const LINE_POSITIONS: usize = 9;

/// Labels along a polyline, curved with it: one group of positions per
/// label. The line is cut into `repeat`-long stretches (one stretch without
/// `repeat`; never shorter than the label, so at most one label per label
/// width of line) and each stretch gets a label centred near its middle, with
/// alternatives sliding along it either way; a position whose text would
/// bend more than `max_angle` is left out. Each position carries the piece
/// of the line under the text as its baseline path, with the text centred
/// on the line, and one box per half text height along it.
pub fn line_candidates(
    extent: Box2,
    line: &[[f32; 2]],
    options: LineOptions,
) -> Vec<Vec<Position>> {
    let Some((w, h)) = size(&extent) else {
        return Vec::new();
    };
    let line = Polyline::new(line);
    let total = line.length();
    if total < w {
        return Vec::new();
    }
    let stretches = match options.repeat {
        Some(r) if r.is_finite() && r > 0.0 => ((total / r.max(w)).floor() as usize).max(1),
        _ => 1,
    };
    let stretch = total / stretches as f32;
    let mut groups = Vec::new();
    for k in 0..stretches {
        let (s0, s1) = (stretch * k as f32, stretch * (k + 1) as f32);
        // Where the text's centre may go: in the stretch, the text on the line.
        let (lo, hi) = (s0.max(-extent[0]), s1.min(total - extent[2]));
        if lo > hi {
            continue;
        }
        let mid = ((s0 + s1) / 2.0).clamp(lo, hi);
        let step = h.max((hi - lo) / (LINE_POSITIONS as f32 - 1.0));
        let mut centres = vec![mid];
        for j in 1..LINE_POSITIONS {
            let c = mid + step * (j.div_ceil(2) as f32) * if j % 2 == 1 { -1.0 } else { 1.0 };
            if (lo..=hi).contains(&c) {
                centres.push(c);
            }
        }
        let group: Vec<Position> = centres
            .into_iter()
            .filter_map(|c| {
                let mut p = along(&line, c, extent, h, options)?;
                p.cost += (c - mid).abs() / stretch.max(1.0);
                Some(p)
            })
            .collect();
        if !group.is_empty() {
            groups.push(group);
        }
    }
    groups
}

/// The text centred at distance `centre` along `line`, or `None` when the
/// line bends too much under it.
fn along(
    line: &Polyline,
    centre: f32,
    extent: Box2,
    h: f32,
    options: LineOptions,
) -> Option<Position> {
    let mut path = line.sub(centre + extent[0], centre + extent[2]);
    let piece = Polyline::new(&path);
    let len = piece.length();
    // The bend at each vertex under the text, between the stretches half a
    // text height long either side of it (cut short at the text's ends).
    let mut turning = 0.0;
    for (v, d) in piece.vertices() {
        if d <= 0.0 || d >= len {
            continue;
        }
        let (a, b) = (piece.point_at(d - h / 2.0), piece.point_at(d + h / 2.0));
        let into = (v[1] - a[1]).atan2(v[0] - a[0]);
        let out = (b[1] - v[1]).atan2(b[0] - v[0]);
        let bend = geom::angle_diff(into, out).abs();
        if bend > options.max_angle {
            return None;
        }
        turning += bend;
    }
    let reversed = options.upright && piece.last()?[0] < piece.first()?[0];
    if reversed {
        path.reverse();
    }
    let at = if reversed { extent[2] } else { -extent[0] };
    Some(Position {
        boxes: band_boxes(&piece, h),
        cost: turning / std::f32::consts::PI,
        anchor: [at, -(extent[1] + extent[3]) / 2.0],
        path: Some(path),
        leader: None,
    })
}

/// Boxes covering a band `h` wide centred on `line`: one per `h / 2` along
/// it, each the bounding box of that piece of the band (at a vertex, of
/// the band on both segments).
pub fn band_boxes(line: &Polyline, h: f32) -> Vec<Box2> {
    let len = line.length();
    let step = (h / 2.0).max(1.0);
    let n = (len / step).ceil().max(1.0) as usize;
    (0..=n)
        .map(|k| {
            let t = (k as f32 * step).min(len);
            let p = line.point_at(t);
            let mut half = [0.0f32, 0.0f32];
            for angle in [line.angle_at(t - step / 2.0), line.angle_at(t + step / 2.0)] {
                let (s, c) = angle.sin_cos();
                half[0] = half[0].max(step / 2.0 * c.abs() + h / 2.0 * s.abs());
                half[1] = half[1].max(step / 2.0 * s.abs() + h / 2.0 * c.abs());
            }
            [
                p[0] - half[0],
                p[1] - half[1],
                p[0] + half[0],
                p[1] + half[1],
            ]
        })
        .collect()
}

// Polygons ------------------------------------------------------------------

/// Polygon label options.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PolygonOptions {
    /// Also try the text straight along the polygon's longest interior
    /// chord through its pole of inaccessibility, preferred when it fits.
    pub follow_shape: bool,
}

/// Shifts of the text's centre from the pole, in text widths and heights.
const POLYGON_SHIFTS: [(f32, f32); 7] = [
    (0.0, 0.0),
    (0.0, -0.5),
    (0.0, 0.5),
    (-0.25, 0.0),
    (0.25, 0.0),
    (0.0, -1.0),
    (0.0, 1.0),
];

/// Chord angles tried for `follow_shape`, in degrees either side of
/// horizontal.
const CHORD_MAX_DEGREES: i32 = 60;
const CHORD_STEP_DEGREES: i32 = 5;

/// Labels inside the largest part of a (multi)polygon, each part given as
/// its exterior ring then its holes: the text centred on the part's pole of
/// inaccessibility (`polylabel`), then shifted a little up, down and
/// sideways. Centres outside the polygon are left out; a box reaching out of
/// it costs more. With `follow_shape`, the text along the longest chord
/// through the pole within 60° of horizontal comes first when it fits.
pub fn polygon_candidates(
    extent: Box2,
    parts: &[Vec<Vec<[f32; 2]>>],
    options: PolygonOptions,
) -> Vec<Position> {
    let Some((w, h)) = size(&extent) else {
        return Vec::new();
    };
    let area = |rings: &Vec<Vec<[f32; 2]>>| {
        let mut rings = rings.iter().map(|r| geom::ring_area(r));
        let outer = rings.next().unwrap_or(0.0);
        outer - rings.sum::<f32>()
    };
    let Some(rings) = parts
        .iter()
        .filter(|p| p.first().is_some_and(|r| r.len() >= 3))
        .max_by(|a, b| area(a).total_cmp(&area(b)))
    else {
        return Vec::new();
    };
    let Some(pole) = pole(rings) else {
        return Vec::new();
    };
    let centre = [(extent[0] + extent[2]) / 2.0, (extent[1] + extent[3]) / 2.0];
    let mut out = Vec::new();
    if options.follow_shape
        && let Some(p) = along_chord(pole, rings, extent, w, h)
    {
        out.push(p);
    }
    let base = out.len() as f32;
    for (i, (sx, sy)) in POLYGON_SHIFTS.iter().enumerate() {
        let c = [pole[0] + sx * w, pole[1] + sy * h];
        if !geom::point_in_rings(c, rings) {
            continue;
        }
        let b = [
            c[0] - w / 2.0,
            c[1] - h / 2.0,
            c[0] + w / 2.0,
            c[1] + h / 2.0,
        ];
        let samples = [
            [b[0], b[1]],
            [b[2], b[1]],
            [b[2], b[3]],
            [b[0], b[3]],
            [c[0], b[1]],
            [c[0], b[3]],
            [b[0], c[1]],
            [b[2], c[1]],
        ];
        let outside = samples
            .iter()
            .filter(|s| !geom::point_in_rings(**s, rings))
            .count();
        out.push(Position {
            boxes: vec![b],
            cost: base + outside as f32 / 4.0 + i as f32 / 16.0,
            anchor: [c[0] - centre[0], c[1] - centre[1]],
            path: None,
            leader: None,
        });
    }
    out
}

/// The pole of inaccessibility of the polygon `rings`, or `None` when it is
/// degenerate.
fn pole(rings: &[Vec<[f32; 2]>]) -> Option<[f32; 2]> {
    let ring = |r: &Vec<[f32; 2]>| {
        LineString::from(
            r.iter()
                .map(|p| Coord {
                    x: f64::from(p[0]),
                    y: f64::from(p[1]),
                })
                .collect::<Vec<_>>(),
        )
    };
    let polygon = Polygon::new(ring(&rings[0]), rings[1..].iter().map(ring).collect());
    let p = polylabel::polylabel(&polygon, &0.5).ok()?;
    let p = [p.x() as f32, p.y() as f32];
    // polylabel answers (0, 0) for a polygon without area.
    geom::point_in_rings(p, rings).then_some(p)
}

/// Straight text along the longest chord through `pole`, centred on the
/// chord, if the text fits on it.
fn along_chord(
    pole: [f32; 2],
    rings: &[Vec<[f32; 2]>],
    extent: Box2,
    w: f32,
    h: f32,
) -> Option<Position> {
    let mut best: Option<([f32; 2], f32, f32)> = None;
    // 0°, then ±5°, ±10°, … so that the most horizontal of equal chords wins.
    let degrees = std::iter::once(0).chain(
        (CHORD_STEP_DEGREES..=CHORD_MAX_DEGREES)
            .step_by(CHORD_STEP_DEGREES as usize)
            .flat_map(|d| [-d, d]),
    );
    for d in degrees {
        let (s, c) = (d as f32).to_radians().sin_cos();
        let u = [c, s];
        let Some((a, b)) = geom::chord_through(pole, u, rings) else {
            continue;
        };
        if best.is_none_or(|(_, ba, bb)| b - a > bb - ba) {
            best = Some((u, a, b));
        }
    }
    let (u, a, b) = best?;
    if b - a < w {
        return None;
    }
    let m = (a + b) / 2.0;
    let mid = [pole[0] + u[0] * m, pole[1] + u[1] * m];
    let path = vec![
        [mid[0] - u[0] * w / 2.0, mid[1] - u[1] * w / 2.0],
        [mid[0] + u[0] * w / 2.0, mid[1] + u[1] * w / 2.0],
    ];
    Some(Position {
        boxes: band_boxes(&Polyline::new(&path), h),
        cost: 0.0,
        anchor: [-extent[0], -(extent[1] + extent[3]) / 2.0],
        path: Some(path),
        leader: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40 × 12 text: 9 above the baseline, 3 below, centred on the anchor.
    const EXTENT: Box2 = [-20.0, -9.0, 20.0, 3.0];

    fn options() -> PointOptions {
        PointOptions {
            radius: 3.0,
            offset: 2.0,
            leader: None,
        }
    }

    #[test]
    fn points_get_eight_positions_in_order_of_preference() {
        let ps = point_candidates(EXTENT, [100.0, 100.0], options());
        assert_eq!(ps.len(), 8);
        assert!(ps.windows(2).all(|w| w[0].cost < w[1].cost), "rising cost");
        let boxes: Vec<Box2> = ps.iter().map(|p| p.boxes[0]).collect();
        assert_eq!(
            boxes,
            [
                [105.0, 83.0, 145.0, 95.0], // NE
                [55.0, 83.0, 95.0, 95.0],   // NW
                [105.0, 105.0, 145.0, 117.0],
                [55.0, 105.0, 95.0, 117.0],
                [105.0, 94.0, 145.0, 106.0], // E
                [55.0, 94.0, 95.0, 106.0],
                [80.0, 83.0, 120.0, 95.0], // N
                [80.0, 105.0, 120.0, 117.0],
            ]
        );
        // The anchor is the centre of the baseline, 9 below the top.
        assert_eq!(ps[0].anchor, [125.0, 92.0]);
        // No position touches the symbol's box.
        let symbol = [97.0, 97.0, 103.0, 103.0];
        assert!(ps.iter().all(|p| !geom::overlaps(&p.boxes[0], &symbol)));
        assert!(ps.iter().all(|p| p.leader.is_none() && p.path.is_none()));
    }

    #[test]
    fn leaders_add_a_farther_ring() {
        let ps = point_candidates(
            EXTENT,
            [100.0, 100.0],
            PointOptions {
                leader: Some(10.0),
                ..options()
            },
        );
        assert_eq!(ps.len(), 16);
        assert!(ps.windows(2).all(|w| w[0].cost < w[1].cost));
        let east = &ps[12];
        assert_eq!(east.boxes[0][0], 115.0);
        assert_eq!(east.leader, Some([[103.0, 100.0], [115.0, 100.0]]));
        // The leader's band, 2 px wide, from just clear of the symbol's box.
        assert_eq!(
            east.boxes[1..],
            [[103.5, 99.0, 110.75, 101.0], [108.75, 99.0, 116.0, 101.0]]
        );
        let symbol = [97.0, 97.0, 103.0, 103.0];
        for p in &ps {
            assert!(p.boxes.iter().all(|b| !geom::overlaps(b, &symbol)), "{p:?}");
        }
        assert!(
            ps[..8]
                .iter()
                .all(|p| p.leader.is_none() && p.boxes.len() == 1)
        );
    }

    #[test]
    fn empty_text_or_bad_points_get_nothing() {
        assert!(point_candidates([0.0; 4], [1.0, 1.0], options()).is_empty());
        assert!(point_candidates(EXTENT, [f32::NAN, 1.0], options()).is_empty());
    }

    fn straight(x0: f32, x1: f32, y: f32) -> Vec<[f32; 2]> {
        vec![[x0, y], [x1, y]]
    }

    #[test]
    fn a_line_gets_one_label_centred_with_alternatives_along_it() {
        let groups = line_candidates(EXTENT, &straight(0.0, 400.0, 50.0), LineOptions::default());
        assert_eq!(groups.len(), 1);
        let ps = &groups[0];
        assert_eq!(ps.len(), LINE_POSITIONS);
        assert!(ps.windows(2).all(|w| w[0].cost <= w[1].cost));
        let first = &ps[0];
        let path = first.path.as_ref().unwrap();
        assert_eq!(path, &vec![[180.0, 50.0], [220.0, 50.0]], "centred");
        // Anchored at the middle of the piece, the text centred on the line.
        assert_eq!(first.anchor, [20.0, 3.0]);
        // Boxes every 6 px (half the height), 12 px tall around the line.
        assert_eq!(first.boxes.len(), 8);
        assert_eq!(first.boxes[0], [177.0, 44.0, 183.0, 56.0]);
        assert_eq!(first.bbox(), [177.0, 44.0, 223.0, 56.0]);
    }

    #[test]
    fn repeats_and_short_lines() {
        let line = straight(0.0, 400.0, 50.0);
        let repeat = LineOptions {
            repeat: Some(100.0),
            ..Default::default()
        };
        let groups = line_candidates(EXTENT, &line, repeat);
        assert_eq!(groups.len(), 4, "one label per 100 px");
        let centres: Vec<f32> = groups
            .iter()
            .map(|g| {
                let p = g[0].path.as_ref().unwrap();
                (p[0][0] + p[1][0]) / 2.0
            })
            .collect();
        assert_eq!(centres, [50.0, 150.0, 250.0, 350.0]);
        assert!(line_candidates(EXTENT, &straight(0.0, 30.0, 0.0), repeat).is_empty());

        // A repeat shorter than the 40 px label repeats it every 40 px: ten
        // labels, not 400 000.
        let tiny = LineOptions {
            repeat: Some(0.001),
            ..Default::default()
        };
        let groups = line_candidates(EXTENT, &line, tiny);
        assert_eq!(groups.len(), 10);
        let first = groups[0][0].path.as_ref().unwrap();
        assert_eq!(first, &vec![[0.0, 50.0], [40.0, 50.0]]);
    }

    #[test]
    fn labels_read_left_to_right_unless_told_otherwise() {
        let leftwards = straight(400.0, 0.0, 50.0);
        let upright = line_candidates(EXTENT, &leftwards, LineOptions::default());
        let path = upright[0][0].path.as_ref().unwrap();
        assert!(path[0][0] < path[1][0], "{path:?}");
        let as_drawn = line_candidates(
            EXTENT,
            &leftwards,
            LineOptions {
                upright: false,
                ..Default::default()
            },
        );
        let path = as_drawn[0][0].path.as_ref().unwrap();
        assert!(path[0][0] > path[1][0], "{path:?}");
    }

    #[test]
    fn sharp_bends_are_avoided() {
        // A right angle at x = 100, then a leg too short for the text: only
        // positions clear of the corner remain, on the long leg.
        let bent = vec![[0.0, 50.0], [100.0, 50.0], [100.0, 80.0]];
        let groups = line_candidates(EXTENT, &bent, LineOptions::default());
        assert_eq!(groups.len(), 1);
        assert!(groups[0].len() < LINE_POSITIONS, "some are left out");
        for p in &groups[0] {
            let path = p.path.as_ref().unwrap();
            assert!(path.iter().all(|q| q[1] == 50.0), "{path:?}");
        }
        // A gentle bend is fine and costs more than straight.
        let gentle = vec![[0.0, 50.0], [100.0, 50.0], [200.0, 60.0]];
        let g = line_candidates(EXTENT, &gentle, LineOptions::default());
        let at_bend = g[0]
            .iter()
            .find(|p| p.path.as_ref().unwrap().len() == 3)
            .expect("a position over the bend");
        assert!(at_bend.cost > 0.0);
    }

    fn square(x0: f32, y0: f32, side: f32) -> Vec<[f32; 2]> {
        vec![
            [x0, y0],
            [x0 + side, y0],
            [x0 + side, y0 + side],
            [x0, y0 + side],
        ]
    }

    #[test]
    fn polygons_are_labelled_at_their_pole() {
        let parts = vec![
            vec![square(0.0, 0.0, 100.0)],
            vec![square(200.0, 0.0, 20.0)],
        ];
        let ps = polygon_candidates(EXTENT, &parts, PolygonOptions::default());
        assert!(!ps.is_empty());
        let b = ps[0].boxes[0];
        let centre = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
        assert!(
            (centre[0] - 50.0).abs() < 1.0 && (centre[1] - 50.0).abs() < 1.0,
            "in the larger square: {centre:?}"
        );
        assert!(ps.windows(2).all(|w| w[0].cost < w[1].cost));
        // Anchor: the box centre moved to the baseline's centre.
        assert_eq!(ps[0].anchor, [centre[0], centre[1] + 3.0]);
    }

    #[test]
    fn the_pole_avoids_holes_and_overflow_costs_more() {
        // A 100 × 100 square with a 60 × 60 hole: the pole is in the frame.
        let parts = vec![vec![square(0.0, 0.0, 100.0), square(20.0, 20.0, 60.0)]];
        let ps = polygon_candidates(EXTENT, &parts, PolygonOptions::default());
        for p in &ps {
            let b = p.boxes[0];
            let c = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
            assert!(geom::point_in_rings(c, &parts[0]), "{c:?}");
        }
        // In a strip narrower than the text, the box reaches out of it,
        // which costs a quarter per sample point outside.
        let strip = vec![vec![vec![
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 100.0],
            [0.0, 100.0],
        ]]];
        let ps = polygon_candidates(EXTENT, &strip, PolygonOptions::default());
        assert!(ps[0].cost >= 1.5, "{}", ps[0].cost);
        assert!(polygon_candidates(EXTENT, &[], PolygonOptions::default()).is_empty());
    }

    #[test]
    fn follow_shape_runs_along_the_longest_chord() {
        // A parallelogram leaning at 45°, long and thin.
        let lean = vec![vec![vec![
            [0.0, 200.0],
            [200.0, 0.0],
            [230.0, 0.0],
            [30.0, 200.0],
        ]]];
        let ps = polygon_candidates(EXTENT, &lean, PolygonOptions { follow_shape: true });
        let first = &ps[0];
        let path = first.path.as_ref().expect("along the chord");
        let angle = (path[1][1] - path[0][1]).atan2(path[1][0] - path[0][0]);
        assert!(
            (angle.to_degrees() + 45.0).abs() < 1e-3,
            "{}",
            angle.to_degrees()
        );
        assert!(path[0][0] < path[1][0], "reads left to right");
        assert_eq!(first.cost, 0.0);
        assert!(ps.len() > 1, "straight positions remain as fallbacks");
    }
}
