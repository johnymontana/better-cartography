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
    /// Width of the leader lines: other labels keep clear of a band
    /// [`LEADER_CLEARANCE`] wide around them, or wider for a wide line.
    pub leader_width: f32,
}

impl Default for PointOptions {
    /// No symbol, 2 px from the point, no leaders (0.75 px wide if any).
    fn default() -> Self {
        PointOptions {
            radius: 0.0,
            offset: 2.0,
            leader: None,
            leader_width: 0.75,
        }
    }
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

/// Width of the band around a leader line that other labels keep clear of,
/// for a line up to a point narrower than this; a wider line gets a band a
/// point wider than itself.
pub const LEADER_CLEARANCE: f32 = 2.0;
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
    let band = LEADER_CLEARANCE.max(finite_or_zero(options.leader_width) + 1.0);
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
                    let clear = len * (radius + band / 2.0) + 0.5;
                    boxes.extend(
                        crate::stroke_obstacles(&[at(clear), to], band, LEADER_STEP, None)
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
    /// The rotation on the page, degrees clockwise (y down), of the space
    /// the line is given in: a map frame's box turned on the page (#895).
    /// `upright` then decides right to left as the text is read on the
    /// page, not along the space's own x axis. 0 for none.
    pub up_deg: f32,
    /// The sharpest bend allowed under a label, in radians: at each vertex,
    /// between the stretches half a text height long either side of it.
    pub max_angle: f32,
}

impl Default for LineOptions {
    fn default() -> Self {
        LineOptions {
            repeat: None,
            upright: true,
            up_deg: 0.0,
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

/// Export variant: admit each repetition before generating its candidates.
pub fn line_candidates_bounded(
    extent: Box2,
    line: &[[f32; 2]],
    options: LineOptions,
    admit: &mut crate::bounded::Admission<'_>,
) -> Result<Vec<Vec<Position>>, String> {
    let Some((w, h)) = size(&extent) else {
        return Ok(Vec::new());
    };
    admit(crate::bounded::bytes(line.len(), 64)?)?;
    let line = Polyline::new(line);
    let total = line.length();
    if total < w {
        return Ok(Vec::new());
    }
    let stretches = match options.repeat {
        Some(r) if r.is_finite() && r > 0.0 => ((total / r.max(w)).floor() as usize).max(1),
        _ => 1,
    };
    if !total.is_finite() {
        return Err("non-finite label line length".into());
    }
    let stretch = total / stretches as f32;
    let mut groups = crate::bounded::vec(stretches, admit)?;
    for k in 0..stretches {
        admit(0)?;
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
        let mut group = crate::bounded::vec(centres.len(), admit)?;
        for c in centres {
            // Retained path/boxes plus both temporary Polyline arrays. Count
            // the actual subpath with the same strict interior predicate as
            // `sub`; unrelated vertices along the rest of the run are not
            // allocated for this candidate. Keep the existing192-byte bound.
            let point_count = line
                .sub_point_count(c + extent[0], c + extent[2])
                .ok_or("line point count overflow")?;
            admit(crate::bounded::bytes(point_count, 192)?)?;
            let path = line.sub(c + extent[0], c + extent[2]);
            let piece = Polyline::new(&path);
            let boxes = crate::bounded::count((piece.length() / (h / 2.0).max(1.0)).ceil())?
                .checked_add(4)
                .ok_or("label box count overflow")?;
            admit(crate::bounded::bytes(boxes, 64)?)?;
            drop(piece);
            drop(path);
            if let Some(mut p) = along(&line, c, extent, h, options) {
                p.cost += (c - mid).abs() / stretch.max(1.0);
                group.push(p);
            }
            admit(0)?;
        }
        if !group.is_empty() {
            groups.push(group);
        }
    }
    Ok(groups)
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
    let reversed =
        options.upright && reads_backwards(&piece.first()?, &piece.last()?, options.up_deg);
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

/// Whether text from `a` to `b` runs right to left on a page the space of
/// `a` and `b` is turned `up_deg` degrees clockwise on (y down): the page's
/// x of `b - a` is `dx cos θ − dy sin θ`. Unturned, it compares x alone.
fn reads_backwards(a: &[f32; 2], b: &[f32; 2], up_deg: f32) -> bool {
    if up_deg.rem_euclid(360.0) == 0.0 || !up_deg.is_finite() {
        return b[0] < a[0];
    }
    let (s, c) = up_deg.to_radians().sin_cos();
    (b[0] - a[0]) * c - (b[1] - a[1]) * s < 0.0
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

/// Whether the band `h` wide centred on `path` lies inside the polygon
/// `rings` (an exterior ring and its holes): the text along `path` as
/// [`line_candidates`] centres it, glyphs and halo, not only its baseline.
/// The band is a rectangle `h / 2` either side of each of the path's
/// segments, cut square at the path's ends, and a disc `h` across at each
/// bend, which covers the outside of the bend. It is inside when the path's
/// start is and no edge of any ring passes through it: an edge across it,
/// along it or a vertex in it, however small (an island, an inlet, a spike
/// of coast), is found, not only those where a sample falls.
pub fn band_inside(path: &[[f32; 2]], h: f32, rings: &[Vec<[f32; 2]>]) -> bool {
    let line = Polyline::new(path);
    let points: Vec<[f32; 2]> = line.vertices().map(|(p, _)| p).collect();
    let r = h / 2.0;
    if points.len() < 2 || r.is_nan() || r <= 0.0 || !geom::point_in_rings(points[0], rings) {
        return false;
    }
    // Only the edges that reach the band's bounding box can meet it.
    let boxes: Vec<Box2> = points
        .iter()
        .map(|p| [p[0] - r, p[1] - r, p[0] + r, p[1] + r])
        .collect();
    let Some(reach) = geom::union(&boxes) else {
        return false;
    };
    let finite = |p: [f32; 2]| p[0].is_finite() && p[1].is_finite();
    let bends = &points[1..points.len() - 1];
    rings.iter().filter(|ring| ring.len() >= 3).all(|ring| {
        (0..ring.len()).all(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            let far = !finite(a)
                || !finite(b)
                || a[0].max(b[0]) < reach[0]
                || a[1].max(b[1]) < reach[1]
                || a[0].min(b[0]) > reach[2]
                || a[1].min(b[1]) > reach[3];
            far || (points
                .windows(2)
                .all(|s| !geom::segment_meets_strip(a, b, s[0], s[1], r))
                && bends.iter().all(|v| geom::segment_distance(*v, a, b) >= r))
        })
    })
}

// Polygons ------------------------------------------------------------------

/// Polygon label options.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PolygonOptions {
    /// Also try the text along the shape of a polygon at least twice as
    /// long as it is wide, preferred when it fits: curved along the
    /// centreline of its largest part, then straight along its longest
    /// interior chord through its pole of inaccessibility (see
    /// [`polygon_candidates`]).
    pub follow_shape: bool,
    /// The rotation on the page, degrees clockwise (y down), of the space
    /// the polygon is given in (#895, as [`LineOptions::up_deg`]): text
    /// along the shape reads left to right on the page, and the chord is
    /// sought within 60° of the page's horizontal. 0 for none.
    pub up_deg: f32,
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

/// Samples of a polygon's centreline per text height.
const CENTRELINE_SAMPLES_PER_HEIGHT: f32 = 2.0;
/// At most this many samples along a polygon's centreline, however long.
const CENTRELINE_MAX_SAMPLES: usize = 256;
/// The centreline runs where the polygon is at least this many text heights
/// across, so that the text keeps clear of its edges.
const CENTRELINE_FIT: f32 = 1.25;
/// The moving average that smooths the centreline: this many samples either
/// side of each.
const CENTRELINE_SMOOTHING: usize = 2;
/// `follow_shape` applies to polygons at least this elongated (see
/// `Axis::elongation`): twice as long as they are wide (Chile, Italy,
/// Malawi). A more compact shape (a square, Brazil at 1.4, Tanzania at 1.5)
/// has no direction to follow and is labelled at its pole.
const FOLLOW_SHAPE_MIN_ELONGATION: f64 = 2.0;

/// Labels inside the largest part of a (multi)polygon, each part given as
/// its exterior ring then its holes: the text centred on the part's pole of
/// inaccessibility (`polylabel`), then shifted a little up, down and
/// sideways. Centres outside the polygon are left out; a box reaching out of
/// it costs more.
///
/// With `follow_shape`, when the part is at least twice as long as it is
/// wide, the text along its shape comes first: curved along its centreline
/// (a smoothed line through the middle of the part along its principal
/// axis, where the text's height fits across it) as a line label is
/// ([`line_candidates`], upright, within the bend limit, the text's width
/// measured along the curve), at the positions where the text's whole band,
/// its height around the baseline, stays inside the part ([`band_inside`]);
/// then straight along the longest chord through the pole within 60° of
/// horizontal, when the text fits on it with its band inside the part; then
/// the positions at the pole. A more compact part gets only the positions
/// at the pole, as without `follow_shape`.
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
    polygon_candidates_at(extent, rings, options, pole, w, h)
}

fn polygon_candidates_at(
    extent: Box2,
    rings: &[Vec<[f32; 2]>],
    options: PolygonOptions,
    pole: [f32; 2],
    w: f32,
    h: f32,
) -> Vec<Position> {
    let centre = [(extent[0] + extent[2]) / 2.0, (extent[1] + extent[3]) / 2.0];
    let mut out = Vec::new();
    // Each kind of position costs more than every one before it.
    let next_tier = |out: &[Position]| {
        out.iter()
            .map(|p| p.cost.floor() + 1.0)
            .fold(0.0f32, f32::max)
    };
    // A compact shape has no direction to follow.
    let axis = options
        .follow_shape
        .then(|| principal_axis(rings, pole))
        .flatten()
        .filter(|axis| axis.elongation >= FOLLOW_SHAPE_MIN_ELONGATION);
    if let Some(axis) = axis {
        if let Some(line) = centreline(pole, rings, h, &axis) {
            let options = LineOptions {
                upright: true,
                up_deg: options.up_deg,
                ..LineOptions::default()
            };
            // The whole text inside, not only its baseline: a position
            // whose band leaves the part is dropped, as a chord whose band
            // does is, so where the curve does not fit the chord or the pole
            // comes first.
            out.extend(
                line_candidates(extent, &line, options)
                    .into_iter()
                    .flatten()
                    .filter(|p| {
                        p.path
                            .as_ref()
                            .is_some_and(|path| band_inside(path, h, rings))
                    }),
            );
        }
        if let Some(mut p) = along_chord(pole, rings, extent, w, h, options.up_deg) {
            p.cost = next_tier(&out);
            out.push(p);
        }
    }
    let base = next_tier(&out);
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

/// The pole of inaccessibility of the polygon `rings` (the exterior, then
/// its holes), to half a unit, or `None` when it is degenerate: where a
/// polygon's label and its point-placed marker go.
pub fn pole(rings: &[Vec<[f32; 2]>]) -> Option<[f32; 2]> {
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

/// A polygon's principal axis: the direction in which its area spreads the
/// most.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Axis {
    /// Unit vector along it.
    direction: [f32; 2],
    centroid: [f32; 2],
    /// How much farther the area spreads along the axis than across it: the
    /// ratio of the standard deviations, 1 for a disc or a square, 2 for a
    /// rectangle twice as long as it is wide.
    elongation: f64,
}

/// The principal axis of the polygon `rings` (an exterior ring and its
/// holes), from its second moments of area, or `None` for a polygon without
/// area. `origin` is any point near the polygon, for precision.
fn principal_axis(rings: &[Vec<[f32; 2]>], origin: [f32; 2]) -> Option<Axis> {
    // Area, first and second moments (∫1, ∫x, ∫y, ∫x², ∫y², ∫xy), each
    // ring's taken positive and the holes' subtracted.
    let mut m = [0.0f64; 6];
    for (i, ring) in rings.iter().enumerate() {
        let n = ring.len();
        let mut r = [0.0f64; 6];
        for k in 0..n {
            let (a, b) = (ring[k], ring[(k + 1) % n]);
            let (x0, y0) = (f64::from(a[0] - origin[0]), f64::from(a[1] - origin[1]));
            let (x1, y1) = (f64::from(b[0] - origin[0]), f64::from(b[1] - origin[1]));
            let c = x0 * y1 - x1 * y0;
            r[0] += c / 2.0;
            r[1] += (x0 + x1) * c / 6.0;
            r[2] += (y0 + y1) * c / 6.0;
            r[3] += (x0 * x0 + x0 * x1 + x1 * x1) * c / 12.0;
            r[4] += (y0 * y0 + y0 * y1 + y1 * y1) * c / 12.0;
            r[5] += (x0 * y1 + 2.0 * x0 * y0 + 2.0 * x1 * y1 + x1 * y0) * c / 24.0;
        }
        let sign = r[0].signum() * if i == 0 { 1.0 } else { -1.0 };
        for (total, v) in m.iter_mut().zip(r) {
            *total += sign * v;
        }
    }
    let area = m[0];
    if !area.is_finite() || area <= 0.0 {
        return None;
    }
    let (cx, cy) = (m[1] / area, m[2] / area);
    let xx = m[3] / area - cx * cx;
    let yy = m[4] / area - cy * cy;
    let xy = m[5] / area - cx * cy;
    // The variances along and across the axis: the covariance matrix's
    // eigenvalues.
    let half_gap = ((xx - yy) / 2.0).hypot(xy);
    let (along, across) = ((xx + yy) / 2.0 + half_gap, (xx + yy) / 2.0 - half_gap);
    let elongation = if across > 0.0 {
        (along / across).sqrt()
    } else {
        f64::INFINITY
    };
    let angle = 0.5 * (2.0 * xy).atan2(xx - yy);
    Some(Axis {
        direction: [angle.cos() as f32, angle.sin() as f32],
        centroid: [origin[0] + cx as f32, origin[1] + cy as f32],
        elongation,
    })
}

/// The centreline of the polygon `rings` (an exterior ring and its holes)
/// for text `h` high: a line through the middle of the part of the polygon
/// around `pole` that is at least [`CENTRELINE_FIT`] text heights across.
///
/// The polygon is cut by lines across its [principal axis](principal_axis)
/// `axis` every half text height. Starting from the span of the cut nearest
/// the pole that holds it, the line steps along the axis both ways to the
/// span of the next cut that overlaps the last one most, while the text's
/// height fits across the line there; the midpoints of those spans,
/// smoothed by a moving average, are the centreline. The height is tested
/// across the line, not along the cut, so that a stretch running obliquely
/// to the axis (an arc's ends, an L's other arm), which every cut crosses
/// at a slant, is not taken for wider than it is. A span passes when it is
/// wide enough times the cosine of the angle between the axis and the step
/// from the last span's midpoint to this one's, or when a disc
/// [`CENTRELINE_FIT`] text heights across fits on it, clear of every edge:
/// the first is exact where the line runs on smoothly and the second needs
/// no direction, so where one side of the polygon jumps (a bay, a bulge, an
/// island), moving the midpoint sideways though the line runs straight on,
/// the line goes on as long as the polygon stays wide enough. At the pole,
/// with no step yet, the span itself is tested. The text's width is not
/// tested here: [`line_candidates`] measures it along the curve. The line
/// bends with the polygon (a crescent's arc, a country along a coast) as
/// long as the polygon turns less than about 60° from the axis, and stops
/// where the polygon gets too thin or forks. `None` when the text does not
/// fit across it at the pole.
fn centreline(
    pole: [f32; 2],
    rings: &[Vec<[f32; 2]>],
    h: f32,
    axis: &Axis,
) -> Option<Vec<[f32; 2]>> {
    let u = axis.direction;
    // The cuts are laid out from the centroid, which moves exactly with the
    // polygon (the pole, found to half a pixel, may not), so that the line
    // moves with it as the map pans.
    let origin = axis.centroid;
    let across = [-u[1], u[0]];
    // The rings in the axis' frame: x across the axis, y along it, from the
    // origin; so the cuts are the horizontal lines of `geom::bands`.
    let to_frame = |p: &[f32; 2]| {
        let d = [p[0] - origin[0], p[1] - origin[1]];
        [
            d[0] * across[0] + d[1] * across[1],
            d[0] * u[0] + d[1] * u[1],
        ]
    };
    let at_pole = to_frame(&pole);
    let frame: Vec<Vec<[f32; 2]>> = rings
        .iter()
        .map(|r| r.iter().map(to_frame).collect())
        .collect();
    let (lo, hi) = frame[0]
        .iter()
        .filter(|p| p[1].is_finite())
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[1]), hi.max(p[1]))
        });
    if lo >= hi {
        return None;
    }
    let step = (h / CENTRELINE_SAMPLES_PER_HEIGHT).max((hi - lo) / CENTRELINE_MAX_SAMPLES as f32);
    let count = (((hi - lo) / step).ceil() as usize).max(1);
    let bands = geom::bands(&frame, lo, step, count);
    // Each cut is through the middle of its band.
    let cut = |k: usize| geom::band_top(lo, step, k) + step / 2.0;
    // Whether the text's height, with room to spare, fits across the line
    // at span `s` of cut `k`, the line having come from span `last`: by
    // either of two measures, each sound where the other is too strict.
    // - The span times the cosine of the line's angle to the axis over the
    //   last step, from `last`'s midpoint to this one's: the width across
    //   the line, not along a cut crossing an oblique stretch at a slant.
    //   But where one side of the polygon jumps (a bay, a bulge, an island)
    //   the midpoint moves sideways by half the jump within one step, while
    //   the line runs straight on: the angle is overstated.
    // - A disc that wide fits on the span, clear of every edge: no
    //   direction needed, so a jump does not matter, but stricter where the
    //   polygon tapers or ends, where the disc meets the edges ahead.
    let r = h * CENTRELINE_FIT / 2.0;
    let reach = (r / step).ceil() as usize + 1;
    let fits = |k: usize, last: &[f32; 2], s: &[f32; 2]| {
        let shift = (s[0] + s[1] - last[0] - last[1]) / 2.0;
        (s[1] - s[0]) * step / step.hypot(shift) >= h * CENTRELINE_FIT || {
            let near = &bands[k.saturating_sub(reach)..=(k + reach).min(count - 1)];
            geom::clear_on_span(near.iter().flatten(), cut(k), *s, r)
        }
    };
    let from_pole = |s: &[f32; 2]| {
        if s[0] <= at_pole[0] && s[1] >= at_pole[0] {
            0.0
        } else {
            (s[0] - at_pole[0]).abs().min((s[1] - at_pole[0]).abs())
        }
    };
    let k0 = (((at_pole[1] - lo) / step).floor().max(0.0) as usize).min(count - 1);
    let start = geom::spans(&bands[k0], cut(k0))
        .into_iter()
        .min_by(|a, b| from_pole(a).total_cmp(&from_pole(b)))
        .filter(|s| fits(k0, s, s))?;
    let overlap = |a: &[f32; 2], b: &[f32; 2]| a[1].min(b[1]) - a[0].max(b[0]);
    let walk = |ks: &mut dyn Iterator<Item = usize>| {
        let mut out = Vec::new();
        let mut last = start;
        for k in ks {
            let next = geom::spans(&bands[k], cut(k))
                .into_iter()
                .filter(|s| overlap(s, &last) > 0.0)
                .max_by(|a, b| overlap(a, &last).total_cmp(&overlap(b, &last)));
            match next {
                Some(s) if fits(k, &last, &s) => {
                    out.push((k, s));
                    last = s;
                }
                _ => break,
            }
        }
        out
    };
    let mut run = walk(&mut (0..k0).rev());
    run.reverse();
    run.push((k0, start));
    run.extend(walk(&mut (k0 + 1..count)));
    if run.len() < 2 {
        return None;
    }
    let mids: Vec<f32> = run.iter().map(|(_, s)| (s[0] + s[1]) / 2.0).collect();
    let line = run
        .iter()
        .enumerate()
        .map(|(i, (k, _))| {
            let window = &mids[i.saturating_sub(CENTRELINE_SMOOTHING)
                ..(i + CENTRELINE_SMOOTHING + 1).min(mids.len())];
            let x = window.iter().sum::<f32>() / window.len() as f32;
            let y = cut(*k);
            [
                origin[0] + x * across[0] + y * u[0],
                origin[1] + x * across[1] + y * u[1],
            ]
        })
        .collect();
    Some(line)
}

/// Straight text along the longest chord through `pole` within 60° of
/// horizontal, centred on the chord, if the text fits on it with its whole
/// band inside the polygon ([`band_inside`]).
fn along_chord(
    pole: [f32; 2],
    rings: &[Vec<[f32; 2]>],
    extent: Box2,
    w: f32,
    h: f32,
    up_deg: f32,
) -> Option<Position> {
    // Angles are the page's: in a space turned `up_deg` on it, the chord
    // `d` degrees from the page's horizontal is `d − up_deg` in the space.
    let up = if up_deg.is_finite() { up_deg } else { 0.0 };
    let mut best: Option<([f32; 2], f32, f32)> = None;
    // 0°, then ±5°, ±10°, … so that the most horizontal of equal chords wins.
    let degrees = std::iter::once(0).chain(
        (CHORD_STEP_DEGREES..=CHORD_MAX_DEGREES)
            .step_by(CHORD_STEP_DEGREES as usize)
            .flat_map(|d| [-d, d]),
    );
    for d in degrees {
        let (s, c) = (d as f32 - up).to_radians().sin_cos();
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
    if !band_inside(&path, h, rings) {
        return None;
    }
    Some(Position {
        boxes: band_boxes(&Polyline::new(&path), h),
        cost: 0.0,
        anchor: [-extent[0], -(extent[1] + extent[3]) / 2.0],
        path: Some(path),
        leader: None,
    })
}

/// Export point candidates, including every leader-obstacle box.
pub fn point_candidates_bounded(
    extent: Box2,
    point: [f32; 2],
    options: PointOptions,
    admit: &mut crate::bounded::Admission<'_>,
) -> Result<Vec<Position>, String> {
    let Some((w, h)) = size(&extent) else {
        return Ok(Vec::new());
    };
    let distance = finite_or_zero(options.radius)
        + finite_or_zero(options.offset)
        + options
            .leader
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(0.0)
        + finite_or_zero(options.leader_width)
        + w
        + h
        + 4.0;
    let boxes = crate::bounded::count((distance * 3.0 / LEADER_STEP).ceil())?
        .checked_add(4)
        .ok_or("point label leader count overflow")?;
    admit(
        crate::bounded::bytes(boxes, 16 * 64)?
            .checked_add(4096)
            .ok_or("point label allocation overflow")?,
    )?;
    let result = point_candidates(extent, point, options);
    admit(0)?;
    Ok(result)
}

/// Export polygon candidates. The pole queue is independently admitted. The
/// following fixed (<=256-cut) shape search admits every possible edge-band
/// incidence and its crossing/clearance scratch before the ordinary equations.
pub fn polygon_candidates_bounded(
    extent: Box2,
    parts: &[Vec<Vec<[f32; 2]>>],
    options: PolygonOptions,
    admit: &mut crate::bounded::Admission<'_>,
) -> Result<Vec<Position>, String> {
    admit(0)?;
    let Some((w, h)) = size(&extent) else {
        return Ok(Vec::new());
    };
    let area = |rings: &Vec<Vec<[f32; 2]>>| {
        let mut a = rings.iter().map(|r| geom::ring_area(r));
        a.next().unwrap_or(0.0) - a.sum::<f32>()
    };
    let Some(rings) = parts
        .iter()
        .filter(|p| p.first().is_some_and(|r| r.len() >= 3))
        .max_by(|a, b| area(a).total_cmp(&area(b)))
    else {
        return Ok(Vec::new());
    };
    let Some(pole) = crate::bounded::pole_bounded(rings, admit)? else {
        return Ok(Vec::new());
    };
    let points = crate::bounded::points(rings)?;
    let per_point = if options.follow_shape {
        (CENTRELINE_MAX_SAMPLES + 2) * 128
    } else {
        32
    };
    // Besides the bands: rotated geometry, chord intersections, candidate
    // path/box copies, clearance scratch and final candidate vector.
    let band_boxes = crate::bounded::count((w / (h / 2.0).max(1.0)).ceil())?
        .checked_add(4)
        .ok_or("polygon label box overflow")?;
    admit(
        crate::bounded::bytes(points, per_point)?
            .checked_add(crate::bounded::bytes(band_boxes, LINE_POSITIONS * 128)?)
            .and_then(|n| n.checked_add(65536))
            .ok_or("polygon label allocation overflow")?,
    )?;
    let result = polygon_candidates_at(extent, rings, options, pole, w, h);
    admit(0)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40 × 12 text: 9 above the baseline, 3 below, centred on the anchor.
    const EXTENT: Box2 = [-20.0, -9.0, 20.0, 3.0];

    fn options() -> PointOptions {
        PointOptions {
            radius: 3.0,
            ..PointOptions::default()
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

        // A 3 px leader gets a 4 px band, starting farther from the symbol.
        let wide = point_candidates(
            EXTENT,
            [100.0, 100.0],
            PointOptions {
                leader: Some(10.0),
                leader_width: 3.0,
                ..options()
            },
        );
        let east = &wide[12];
        assert_eq!(east.leader, Some([[103.0, 100.0], [115.0, 100.0]]));
        assert_eq!(
            east.boxes[1..],
            [[103.5, 98.0, 112.25, 102.0], [108.25, 98.0, 117.0, 102.0]]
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
    fn upright_reads_left_to_right_on_the_page_of_a_turned_space() {
        // #895: in a space turned 180° on the page a rightward line runs
        // right to left there, so its label is flipped; a leftward one is
        // kept as drawn. Either way the text runs leftwards in the space,
        // rightwards on the page. Turned 90°, a line running down the space runs right to
        // left on the page; 390° decides as 30° does.
        let first_to_last = |line: &[[f32; 2]], up_deg: f32| {
            let groups = line_candidates(
                EXTENT,
                line,
                LineOptions {
                    up_deg,
                    ..Default::default()
                },
            );
            let path = groups[0][0].path.clone().unwrap();
            [
                path[path.len() - 1][0] - path[0][0],
                path[path.len() - 1][1] - path[0][1],
            ]
        };
        let rightwards = straight(0.0, 400.0, 50.0);
        let leftwards = straight(400.0, 0.0, 50.0);
        assert!(first_to_last(&rightwards, 180.0)[0] < 0.0);
        assert!(first_to_last(&leftwards, 180.0)[0] < 0.0);
        assert!(first_to_last(&rightwards, 150.0)[0] < 0.0);
        assert!(first_to_last(&rightwards, 0.0)[0] > 0.0);
        assert!(first_to_last(&rightwards, 360.0)[0] > 0.0);
        let down = vec![[50.0, 0.0], [50.0, 400.0]];
        assert!(
            first_to_last(&down, 90.0)[1] < 0.0,
            "read upwards in the space"
        );
        assert!(first_to_last(&down, -90.0)[1] > 0.0);
        assert_eq!(first_to_last(&down, 390.0), first_to_last(&down, 30.0));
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

    const FOLLOW: PolygonOptions = PolygonOptions {
        follow_shape: true,
        up_deg: 0.0,
    };

    /// The direction of `path` from its first point to its last, in degrees.
    fn heading(path: &[[f32; 2]]) -> f32 {
        let (a, b) = (path[0], path[path.len() - 1]);
        (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees()
    }

    #[test]
    fn follow_shape_runs_along_a_straight_strip() {
        // A parallelogram leaning at 45°, long and thin.
        let lean = vec![vec![vec![
            [0.0, 200.0],
            [200.0, 0.0],
            [230.0, 0.0],
            [30.0, 200.0],
        ]]];
        let ps = polygon_candidates(EXTENT, &lean, FOLLOW);
        let first = &ps[0];
        let path = first.path.as_ref().expect("along the strip");
        assert!((heading(path) + 45.0).abs() < 0.5, "{}", heading(path));
        assert!(path[0][0] < path[1][0], "reads left to right");
        assert!(first.cost < 0.01, "{}", first.cost);
        // Along the strip, then along the chord, then at the pole.
        let chord = ps
            .iter()
            .position(|p| p.path.as_ref().is_some_and(|path| path.len() == 2) && p.cost == 1.0)
            .expect("the chord");
        assert!(ps[..chord].iter().all(|p| p.cost < 1.0 && p.path.is_some()));
        assert!(
            ps[chord + 1..]
                .iter()
                .all(|p| p.cost >= 2.0 && p.path.is_none())
        );
        assert!(
            ps.len() > chord + 1,
            "straight positions remain as fallbacks"
        );
    }

    #[test]
    fn follow_shape_reads_left_to_right_on_the_page_of_a_turned_space() {
        // #895: the strip of `follow_shape_runs_along_a_straight_strip` in a
        // space turned 180° on the page: the curve and the chord both run
        // right to left in the space, so they read left to right on the
        // page.
        let lean = vec![vec![vec![
            [0.0, 200.0],
            [200.0, 0.0],
            [230.0, 0.0],
            [30.0, 200.0],
        ]]];
        let turned = PolygonOptions {
            up_deg: 180.0,
            ..FOLLOW
        };
        let ps = polygon_candidates(EXTENT, &lean, turned);
        let paths: Vec<_> = ps.iter().filter_map(|p| p.path.as_ref()).collect();
        assert!(paths.iter().any(|path| path.len() == 2), "the chord");
        for path in paths {
            assert!(path[0][0] > path[path.len() - 1][0], "{path:?}");
            assert!((heading(path) - 135.0).abs() < 1.0, "{}", heading(path));
        }
    }

    /// An annulus sector arching over (200, 300) between radii `inner` and
    /// `outer`, from `from`° to `to`° (y down, so the arch is above its
    /// centre), each arc in 5° steps.
    fn sector(inner: f32, outer: f32, from: f32, to: f32) -> Vec<Vec<Vec<[f32; 2]>>> {
        let n = ((to - from) / 5.0).round() as usize;
        let arc = |r: f32, a0: f32, a1: f32| {
            (0..=n).map(move |i| {
                let a = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
                [200.0 + r * a.cos(), 300.0 + r * a.sin()]
            })
        };
        vec![vec![
            arc(outer, from, to).chain(arc(inner, to, from)).collect(),
        ]]
    }

    /// 120 px of text, 12 px high: about 41° of an arc 175 px across.
    const LONG: Box2 = [-60.0, -9.0, 60.0, 3.0];

    /// The positions along a polygon's centreline, not along its chord (two
    /// points) or at its pole.
    fn curved(ps: &[Position]) -> Vec<&Position> {
        ps.iter()
            .filter(|p| p.path.as_ref().is_some_and(|path| path.len() >= 3))
            .collect()
    }

    /// Whether the text `h` high centred on `path` lies inside `rings`, its
    /// middle and both edges tested at every pixel along it: finer than
    /// [`band_inside`], as a check on it.
    fn text_inside(path: &[[f32; 2]], h: f32, rings: &[Vec<[f32; 2]>]) -> bool {
        let line = Polyline::new(path);
        let len = line.length();
        (0..=len.ceil() as usize).all(|i| {
            let t = (i as f32).min(len);
            let p = line.point_at(t);
            let (s, c) = line.angle_at(t).sin_cos();
            [-h / 2.0, 0.0, h / 2.0]
                .iter()
                .all(|o| geom::point_in_rings([p[0] - s * o, p[1] + c * o], rings))
        })
    }

    /// The band, not only the baseline: a path inside a strip is not inside
    /// when its text would reach out of the strip.
    #[test]
    fn band_inside_tests_the_text_not_only_its_baseline() {
        let strip = vec![vec![[0.0, 0.0], [100.0, 0.0], [100.0, 20.0], [0.0, 20.0]]];
        let middle = straight(10.0, 90.0, 10.0);
        assert!(band_inside(&middle, 12.0, &strip));
        assert!(!band_inside(&middle, 24.0, &strip), "taller than the strip");
        let near_the_top = straight(10.0, 90.0, 5.0);
        assert!(
            near_the_top
                .iter()
                .all(|p| geom::point_in_rings(*p, &strip))
        );
        assert!(!band_inside(&near_the_top, 12.0, &strip), "glyphs out");
        // The band ends where the path does.
        assert!(band_inside(&straight(0.5, 99.5, 10.0), 12.0, &strip));
        // Slanted: the corners at its ends reach out of the strip; its middle
        // half is inside.
        assert!(!band_inside(&[[5.0, 5.0], [95.0, 15.0]], 12.0, &strip));
        assert!(band_inside(&[[27.5, 7.5], [72.5, 12.5]], 12.0, &strip));
        // Round a right-angled bend, both sides of each leg.
        let ell = vec![vec![
            [0.0, 0.0],
            [60.0, 0.0],
            [60.0, 60.0],
            [40.0, 60.0],
            [40.0, 20.0],
            [0.0, 20.0],
        ]];
        let bend = [[5.0, 10.0], [50.0, 10.0], [50.0, 55.0]];
        assert!(band_inside(&bend, 12.0, &ell));
        // 5 px off the down leg's middle: its right side leaves the L.
        let off = [[5.0, 10.0], [55.0, 10.0], [55.0, 55.0]];
        assert!(!band_inside(&off, 12.0, &ell));
        assert!(!band_inside(&[], 12.0, &strip));
    }

    /// Whatever of the polygon reaches into the band is found, however
    /// small: an island under the text, a spike of coast or a narrow bay
    /// between two points half a text height apart, and the outside of a
    /// bend cut off by an edge that neither crosses the path nor has a
    /// vertex in the band.
    #[test]
    fn band_inside_finds_what_falls_between_samples() {
        let middle = straight(10.0, 90.0, 10.0);
        let outer = vec![[0.0, 0.0], [100.0, 0.0], [100.0, 20.0], [0.0, 20.0]];
        assert!(band_inside(&middle, 12.0, std::slice::from_ref(&outer)));
        // A 4 × 2 island under the baseline, between x = 46 and 52.
        let island = vec![
            outer.clone(),
            vec![[47.0, 9.0], [51.0, 9.0], [51.0, 11.0], [47.0, 11.0]],
        ];
        assert!(!band_inside(&middle, 12.0, &island));
        // Coast from the top reaching 2 px into the band, 1 px wide.
        let spike = vec![vec![
            [0.0, 0.0],
            [49.0, 0.0],
            [49.5, 6.0],
            [50.0, 0.0],
            [100.0, 0.0],
            [100.0, 20.0],
            [0.0, 20.0],
        ]];
        assert!(!band_inside(&middle, 12.0, &spike));
        // A bay right across the band, its head below it.
        let bay = vec![vec![
            [0.0, 0.0],
            [49.0, 0.0],
            [49.5, 19.0],
            [50.0, 0.0],
            [100.0, 0.0],
            [100.0, 20.0],
            [0.0, 20.0],
        ]];
        assert!(!band_inside(&middle, 12.0, &bay));
        // Elsewhere along the strip, the text clears them.
        for rings in [&island, &spike, &bay] {
            assert!(band_inside(&straight(60.0, 95.0, 10.0), 12.0, rings));
        }
        // An L whose outer corner is cut off 5.7 px from the bend: the
        // corner of the text round the bend sticks out.
        let chamfered = vec![vec![
            [0.0, 0.0],
            [48.0, 0.0],
            [60.0, 12.0],
            [60.0, 60.0],
            [40.0, 60.0],
            [40.0, 20.0],
            [0.0, 20.0],
        ]];
        let bend = [[5.0, 10.0], [50.0, 10.0], [50.0, 55.0]];
        assert!(!band_inside(&bend, 12.0, &chamfered));
        assert!(band_inside(&bend, 10.0, &chamfered));
    }

    /// A crescent: the label bends along the arc, its whole text inside the
    /// crescent, and reads left to right.
    #[test]
    fn follow_shape_curves_along_a_banana() {
        // Radii 150 and 200, from 200° to 340°.
        let parts = sector(150.0, 200.0, 200.0, 340.0);
        let extent = LONG;
        let ps = polygon_candidates(extent, &parts, FOLLOW);
        let first = &ps[0];
        let path = first.path.as_ref().expect("along the arc");
        assert!(path.len() >= 3, "{path:?}");
        for p in path {
            assert!(geom::point_in_rings(*p, &parts[0]), "{p:?} outside");
            // Near the middle of the crescent, 175 px from its centre.
            let r = (p[0] - 200.0).hypot(p[1] - 300.0);
            assert!((r - 175.0).abs() < 8.0, "{p:?} is {r} from the centre");
        }
        // It bends: the ends' headings differ by the arc it spans.
        let (n, len) = (path.len(), Polyline::new(path).length());
        assert!((len - 120.0).abs() < 1.0, "{len}");
        let turn = heading(&path[n - 2..]) - heading(&path[..2]);
        assert!(turn > 25.0, "turns {turn}°: {path:?}");
        assert!(path[0][0] < path[n - 1][0], "reads left to right");
        // The anchor is the start of the path; the text centred on it.
        assert_eq!(first.anchor, [60.0, 3.0]);
        // Every position along the arc keeps its glyphs inside: those that
        // slide so far towards the crescent's slanted ends that a corner of
        // the text would stick out are left out.
        let along = curved(&ps);
        assert!(along.len() > 1);
        for p in along {
            let path = p.path.as_ref().unwrap();
            assert!(text_inside(path, 12.0, &parts[0]), "{path:?}");
        }
    }

    /// A crescent too thin for the text's height with room to spare, along
    /// all its length: no position along it, only the pole.
    #[test]
    fn follow_shape_does_not_curve_through_a_crescent_too_thin_for_the_text() {
        // 8 px across, and 14 px across, where the 12 px text fits but not
        // with a quarter of its height to spare. Along the 14 px crescent's
        // steep ends, every cut across its horizontal axis crosses it at a
        // slant, longer than the 15 px the text needs: measured across the
        // centreline instead, it is no wider there than at its top.
        for parts in [
            sector(192.0, 200.0, 200.0, 340.0),
            sector(186.0, 200.0, 180.0, 360.0),
        ] {
            let rings = &parts[0];
            let pole = pole(rings).expect("a pole");
            let axis = principal_axis(rings, pole).expect("an axis");
            assert!(axis.elongation >= FOLLOW_SHAPE_MIN_ELONGATION);
            let centreline = centreline(pole, rings, 12.0, &axis)
                .map_or(0.0, |line| Polyline::new(&line).length());
            assert!(centreline < 120.0, "{centreline} px of centreline");
            let ps = polygon_candidates(LONG, &parts, FOLLOW);
            assert!(!ps.is_empty(), "the pole remains");
            assert!(curved(&ps).is_empty(), "{ps:?}");
        }
    }

    /// An L: its centreline turns from one arm into the other, away from
    /// the principal axis, which runs between them. The text runs along the
    /// long arm first, and no position, round the corner or down the short
    /// arm, lets a glyph out.
    #[test]
    fn follow_shape_keeps_the_text_inside_an_l() {
        let ell = vec![vec![vec![
            [0.0, 0.0],
            [300.0, 0.0],
            [300.0, 40.0],
            [40.0, 40.0],
            [40.0, 200.0],
            [0.0, 200.0],
        ]]];
        let rings = &ell[0];
        let axis = principal_axis(rings, pole(rings).expect("a pole")).expect("an axis");
        assert!(axis.elongation >= FOLLOW_SHAPE_MIN_ELONGATION);
        let ps = polygon_candidates(LONG, &ell, FOLLOW);
        let along = curved(&ps);
        let best = ps
            .iter()
            .min_by(|a, b| a.cost.total_cmp(&b.cost))
            .and_then(|p| p.path.as_ref())
            .expect("along the centreline");
        assert!(best.len() >= 3, "{best:?}");
        assert!(best.iter().all(|p| (p[1] - 20.0).abs() < 1.0), "{best:?}");
        assert!(
            along
                .iter()
                .any(|p| p.path.as_ref().unwrap().iter().any(|q| q[1] > 60.0)),
            "some turn into the short arm"
        );
        for p in along {
            let path = p.path.as_ref().unwrap();
            assert!(band_inside(path, 12.0, rings), "{path:?}");
            assert!(text_inside(path, 12.0, rings), "{path:?}");
        }
    }

    /// A strip 30 px wide, the text's height and more, where one side
    /// jumps out (a bulge, a bay, an island): the middle of each cut moves
    /// sideways by half the jump within one cut, though the strip runs
    /// straight on and stays as wide. The centreline runs on along the
    /// strip, and the text curves along it, inside it.
    #[test]
    fn follow_shape_runs_on_where_one_side_jumps() {
        // A 30 × 40 bulge on one side, where the pole is.
        let bulged = vec![vec![
            [0.0, 0.0],
            [30.0, 0.0],
            [30.0, 280.0],
            [60.0, 280.0],
            [60.0, 320.0],
            [30.0, 320.0],
            [30.0, 600.0],
            [0.0, 600.0],
        ]];
        // A 40 px strip with an island 19 px from its other side.
        let island = vec![
            vec![[0.0, 0.0], [40.0, 0.0], [40.0, 600.0], [0.0, 600.0]],
            vec![[19.0, 280.0], [36.0, 280.0], [36.0, 320.0], [19.0, 320.0]],
        ];
        for rings in [bulged, island] {
            let pole = pole(&rings).expect("a pole");
            let axis = principal_axis(&rings, pole).expect("an axis");
            assert!(axis.elongation >= FOLLOW_SHAPE_MIN_ELONGATION);
            let line = centreline(pole, &rings, 12.0, &axis).expect("a centreline");
            let (top, bottom) = line.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
                (lo.min(p[1]), hi.max(p[1]))
            });
            assert!(top < 20.0 && bottom > 580.0, "{top}..{bottom}");
            let parts = vec![rings];
            let ps = polygon_candidates(LONG, &parts, FOLLOW);
            let best = ps[0].path.as_ref().expect("along the strip");
            assert!(best.len() >= 3, "{best:?}");
            assert!((heading(best).abs() - 90.0).abs() < 15.0, "{best:?}");
            let along = curved(&ps);
            assert!(along.len() > 1);
            for p in along {
                let path = p.path.as_ref().unwrap();
                assert!(text_inside(path, 12.0, &parts[0]), "{path:?}");
            }
        }
    }

    /// The principal axis is the direction a polygon is longest in, holes
    /// and ring orientation aside, with how much longer it is.
    #[test]
    fn principal_axes() {
        // The axis's angle, folded into -90°..90° (an axis has no
        // direction), and the elongation.
        let axis = |rings: &[Vec<[f32; 2]>]| {
            let a = principal_axis(rings, [0.0, 0.0]).expect("an axis");
            let mut d = a.direction[1].atan2(a.direction[0]).to_degrees();
            if d > 90.0 {
                d -= 180.0;
            } else if d <= -90.0 {
                d += 180.0;
            }
            (d, a.elongation)
        };
        let wide = vec![vec![[0.0, 0.0], [100.0, 0.0], [100.0, 20.0], [0.0, 20.0]]];
        let (angle, elongation) = axis(&wide);
        assert!(angle.abs() < 1e-3 && (elongation - 5.0).abs() < 1e-3);
        let centroid = principal_axis(&wide, [3.0, 4.0]).unwrap().centroid;
        assert_eq!(centroid, [50.0, 10.0]);
        let mut clockwise = wide.clone();
        clockwise[0].reverse();
        assert_eq!(axis(&clockwise), axis(&wide));
        let tall = vec![vec![[0.0, 0.0], [20.0, 0.0], [20.0, 100.0], [0.0, 100.0]]];
        assert!((axis(&tall).0.abs() - 90.0).abs() < 1e-3);
        let lean = vec![vec![
            [0.0, 200.0],
            [200.0, 0.0],
            [230.0, 0.0],
            [30.0, 200.0],
        ]];
        assert!((axis(&lean).0 + 45.0).abs() < 1.0);
        // A square is as long every way.
        assert!((axis(&[square(0.0, 0.0, 10.0)]).1 - 1.0).abs() < 1e-6);
        // A wide frame around a tall hole is still wide.
        let framed = vec![
            vec![[0.0, 0.0], [100.0, 0.0], [100.0, 60.0], [0.0, 60.0]],
            vec![[40.0, 5.0], [60.0, 5.0], [60.0, 55.0], [40.0, 55.0]],
        ];
        assert!(axis(&framed).0.abs() < 1e-3);
        assert_eq!(
            principal_axis(&[vec![[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]]], [0.0; 2]),
            None
        );
    }

    /// A compact polygon has no shape to follow: its pole, as without
    /// `follow_shape`, not a diagonal chord.
    #[test]
    fn compact_polygons_are_labelled_at_their_pole() {
        // 1.5 times as wide as it is tall, its longest chord a diagonal.
        let compact = vec![vec![vec![
            [0.0, 0.0],
            [150.0, 0.0],
            [150.0, 100.0],
            [0.0, 100.0],
        ]]];
        let ps = polygon_candidates(EXTENT, &compact, FOLLOW);
        assert!(!ps.is_empty() && ps.iter().all(|p| p.path.is_none()));
        assert_eq!(
            ps,
            polygon_candidates(EXTENT, &compact, PolygonOptions::default())
        );
        // Twice as wide: along it.
        let long = vec![vec![vec![
            [0.0, 0.0],
            [200.0, 0.0],
            [200.0, 100.0],
            [0.0, 100.0],
        ]]];
        let ps = polygon_candidates(EXTENT, &long, FOLLOW);
        let path = ps[0].path.as_ref().expect("along the shape");
        assert!(heading(path).abs() < 0.5, "{path:?}");
    }

    /// Too thin a polygon for the text to run along it with room to spare,
    /// or too sharp a bend: the straight chord, then the pole.
    #[test]
    fn follow_shape_falls_back_to_the_chord_then_the_pole() {
        // 14 px across: the text fits, but not with a quarter of its height
        // to spare.
        let thin = vec![vec![vec![
            [0.0, 0.0],
            [300.0, 0.0],
            [300.0, 14.0],
            [0.0, 14.0],
        ]]];
        let ps = polygon_candidates(EXTENT, &thin, FOLLOW);
        let path = ps[0].path.as_ref().expect("along the chord");
        assert_eq!(path.len(), 2);
        assert!(band_inside(path, 12.0, &thin[0]));
        assert_eq!(ps[0].cost, 0.0);
        assert!(ps[1..].iter().all(|p| p.path.is_none()));

        // 10 px across, less than the text's height: the chord is long
        // enough, but the text along it would leave the strip, so only the
        // pole positions, its overflow costed.
        let thinner = vec![vec![vec![
            [0.0, 0.0],
            [300.0, 0.0],
            [300.0, 10.0],
            [0.0, 10.0],
        ]]];
        let ps = polygon_candidates(EXTENT, &thinner, FOLLOW);
        assert!(!ps.is_empty() && ps.iter().all(|p| p.path.is_none()));
        assert_eq!(
            ps,
            polygon_candidates(EXTENT, &thinner, PolygonOptions::default())
        );

        // Chords too short for the text, the diagonal included: only the
        // pole positions.
        let small = vec![vec![square(0.0, 0.0, 25.0)]];
        let ps = polygon_candidates(EXTENT, &small, FOLLOW);
        assert!(!ps.is_empty() && ps.iter().all(|p| p.path.is_none()));
        assert_eq!(
            ps,
            polygon_candidates(EXTENT, &small, PolygonOptions::default())
        );
    }
}
