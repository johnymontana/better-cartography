//! A map frame's grids on the page (#872): graticules and projected grids
//! (`carto_core::art::frame_grid`) drawn over the frame's map, under its
//! neatline, clipped to the frame's box whatever its `clip` says, and drawn
//! with or without map data.
//!
//! # Geometry
//!
//! Both grid kinds use ADR 0015's [frame view equation](frame::to_local).
//! The map turns inside the box before clipping and edge intersections.
//! The page's frame group applies any separate rotation of the box.
//!
//! - A projected grid in the frame CRS draws exact two-point lines at
//!   `k × interval` across the extent the frame shows: no reprojection.
//! - A graticule (WGS 84 degrees), and a projected grid in another CRS, are
//!   curves in the frame CRS. Each line is sampled (at most 2° apart for a
//!   graticule) and bisected adaptively until the curve's midpoint lies
//!   within [`CURVE_TOLERANCE_PT`] of each chord, at most [`MAX_DEPTH`]
//!   times, every pass's points mapped in one `carto_data::transform_points`
//!   call. A gap whose three points lie beyond the same side of the box
//!   (with a margin) is not refined: it is not drawn.
//! - A line is split where a point does not transform (bisected to the
//!   edge of what does), and where the projected step jumps: a gap that
//!   still bends, or whose longer half is most of its chord, at the deepest
//!   bisection and spans more than [`JUMP_PT`] (the antimeridian of a
//!   projection centred elsewhere). Meridians stop at the poles, or at the
//!   latitude limit of a projection that puts a pole at infinity (Web
//!   Mercator's ±85.0511°, the limit its layers are clipped to,
//!   `carto_data::window::latitude_limits`); a parallel beyond that limit
//!   does not project and is reported whole. A pole that fails to project
//!   at a meridian's end ends it just short of the pole, silently, since it
//!   is one point of the line.
//! - Every other run of points that does not transform is reported
//!   ([`Untransformable`]), never dropped silently: the page warns `map
//!   frame “X”: grid N: …` for the first [`MAX_PORTION_WARNINGS`] of a
//!   grid and counts the rest in one more warning.
//! - Lines are clipped to the box grown by a margin, so caps and dashes at
//!   the box edge are cut by the group's clip, not by the geometry.
//!
//! # Intervals
//!
//! A fixed interval is the grid's own. [`GridInterval::Auto`] is the
//! smallest step of a nice series (degrees: 1, 2, 5, 10, 15 and 30″, 1, 2
//! and 5′, 0.1°, 10, 15, 20 and 30′, 1, 2, 5, 10, 15, 30, 45 and 90°, and
//! 1, 2 and 5 × 10ⁿ degrees below a second; grid units: 1, 2, 2.5 or 5 ×
//! 10ⁿ) that puts at most [`AUTO_MAX_LINES`] lines across the longer side
//! of the area the grid covers in the frame; when that leaves the shorter
//! side fewer than [`AUTO_MIN_LINES`], the largest step that gives it that
//! many, so a long strip keeps square cells and three lines across. A grid
//! that would draw more than `MAX_GRID_LINES` lines draws nothing and warns.

pub(super) mod indicator;
mod labels;
pub use labels::{frame_grid_label_counts, frame_grid_label_counts_with_assets};

use carto_core::Project;
use carto_core::art::frame_grid::{self, FrameGrid, GridInterval, GridKind, MAX_GRID_LINES};
use carto_core::art::{FrameView, frame};
use carto_core::display_list::{Group, Item, Path};
use carto_core::geo::{Bbox, Crs};
use serde::{Deserialize, Serialize};

use super::frame::FrameNode;

/// The CRS a graticule's degrees are in.
pub const GRATICULE_CRS: &str = "EPSG:4326";
/// How far, in frame-local points, a densified curve's midpoint may be
/// from its chord.
pub const CURVE_TOLERANCE_PT: f64 = 0.01;
/// The most times a gap between two samples is bisected.
pub const MAX_DEPTH: u32 = 16;
/// The shortest gap, in points, still bending at [`MAX_DEPTH`] that is a
/// jump (a split), not a sharp bend.
pub const JUMP_PT: f64 = 1.0;
/// The most lines an automatic interval puts across the longer side.
pub const AUTO_MAX_LINES: usize = 12;
/// The fewest lines an automatic interval puts across the shorter side.
pub const AUTO_MIN_LINES: usize = 3;
/// The most untransformable portions of one grid the page warns about one
/// by one; the rest are one warning that counts them.
pub const MAX_PORTION_WARNINGS: usize = 3;
/// The longest a graticule's first samples are apart, in degrees.
const GRATICULE_SAMPLE_DEG: f64 = 2.0;
/// The fewest and most first segments of a curve.
const MIN_SEGMENTS: usize = 4;
const MAX_SEGMENTS: usize = 180;

/// Which family a grid line belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GridAxis {
    /// Constant longitude; its `from` and `to` are latitudes.
    Meridian,
    /// Constant latitude; its `from` and `to` are longitudes.
    Parallel,
    /// Constant x of a projected grid; its `from` and `to` are y values.
    Easting,
    /// Constant y of a projected grid; its `from` and `to` are x values.
    Northing,
}

/// A portion of a grid line that does not transform into the frame CRS:
/// line `value` of `axis`, from `from` to `to` along it, in the grid's
/// units (degrees for a graticule).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Untransformable {
    /// The grid's index in the frame's grids.
    pub grid: usize,
    pub axis: GridAxis,
    pub value: f64,
    pub from: f64,
    pub to: f64,
}

/// One drawn grid line: its parts, polylines in frame-local points.
#[derive(Debug, Clone, PartialEq)]
pub struct GridLine {
    pub axis: GridAxis,
    pub value: f64,
    pub parts: Vec<Vec<[f64; 2]>>,
}

/// What one of a frame's grids draws.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawnGrid {
    /// The grid's index in the frame's grids.
    pub index: usize,
    /// The interval drawn, in the grid's units; `None` when the grid draws
    /// nothing (see `warnings`).
    pub interval: Option<f64>,
    /// `"degree"` for a graticule; `"metre"`, or the size of the grid CRS's
    /// unit in metres (`"0.3048 m"`), for a projected grid; `""` when the
    /// grid CRS has no linear unit.
    pub unit: String,
    /// The lines with a part drawn, in the order drawn.
    pub lines: Vec<GridLine>,
    /// How many of `lines` cross the frame's box.
    pub line_count: usize,
    pub untransformable: Vec<Untransformable>,
    /// Why the grid draws nothing, or less than it says.
    pub warnings: Vec<String>,
}

/// A frame's grids: the display-list items of all of them, bottom first,
/// what each draws, and every untransformable portion.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GridLines {
    pub items: Vec<Item>,
    pub grids: Vec<DrawnGrid>,
    pub report: Vec<Untransformable>,
}

/// A frame's view, box, query extent and CRS.
#[derive(Debug, Clone)]
struct FrameGeometry<'a> {
    w: f64,
    h: f64,
    view: &'a FrameView,
    degrees: Option<f64>,
    extent: [f64; 4],
    crs: String,
    /// The box grown by the margin lines are clipped to.
    outer: [f64; 4],
}

impl<'a> FrameGeometry<'a> {
    fn new(view: &'a FrameView, w: f64, h: f64, project_crs: &Crs, margin: f64) -> Self {
        let crs = view.crs.as_ref().unwrap_or(project_crs).to_auth_string();
        let degrees = carto_data::geographic_degrees_per_unit(&crs);
        FrameGeometry {
            w,
            h,
            view,
            degrees,
            extent: frame::extent(view, w, h, degrees),
            crs,
            outer: [-margin, -margin, w + margin, h + margin],
        }
    }

    /// Frame-local points of frame-CRS `[x, y]`.
    fn local(&self, xy: [f64; 2]) -> [f64; 2] {
        frame::to_local(self.view, self.w, self.h, self.degrees, xy)
    }

    /// `points` in `from`, in frame-local points; `None` for a point that
    /// does not transform.
    fn project(&self, points: &[[f64; 2]], from: &str) -> Vec<Option<[f64; 2]>> {
        carto_data::transform_points(points, from, &self.crs)
            .into_iter()
            .map(|p| {
                p.map(|p| self.local(p))
                    .filter(|p| p.iter().all(|v| v.is_finite()))
            })
            .collect()
    }
}

/// How a grid's lines are made.
enum Source {
    /// Exact two-point lines in the frame CRS.
    Frame,
    /// Curves from this CRS.
    Curves(String),
}

/// One grid's lines before drawing: where they come from, the area they
/// cover (`[x0, y0, x1, y1]` in the source's units), the interval, the
/// axes and the unit.
struct Plan {
    source: Source,
    window: [f64; 4],
    interval: f64,
    axes: (GridAxis, GridAxis),
    unit: String,
    /// A graticule's latitude limits in the frame CRS
    /// (`carto_data::window::latitude_limits`): where its meridians stop,
    /// and beyond which its parallels do not project.
    limits: Option<(f64, f64)>,
}

/// The nice steps of an automatic graticule interval, in degrees,
/// ascending.
fn degree_steps() -> Vec<f64> {
    let mut steps: Vec<f64> = (-7..=-4)
        .flat_map(|e| [1.0, 2.0, 5.0].map(|f| f * 10f64.powi(e)))
        .filter(|s| *s < 1.0 / 3600.0)
        .collect();
    steps.extend([1.0, 2.0, 5.0, 10.0, 15.0, 30.0].map(|s| s / 3600.0));
    steps.extend([1.0, 2.0, 5.0].map(|s| s / 60.0));
    steps.push(0.1);
    steps.extend([10.0, 15.0, 20.0, 30.0].map(|s| s / 60.0));
    steps.extend([1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 45.0, 90.0]);
    steps
}

/// The nice steps of an automatic projected interval for a window whose
/// longer side is `long` units: 1, 2, 2.5 and 5 × 10ⁿ about it, ascending.
fn unit_steps(long: f64) -> Vec<f64> {
    let top = long.max(f64::MIN_POSITIVE).log10().ceil() as i32 + 1;
    (top - 8..=top)
        .flat_map(|e| [1.0, 2.0, 2.5, 5.0].map(|f| f * 10f64.powi(e)))
        .collect()
}

/// How many multiples of `step` lie in `lo..=hi`.
pub fn line_count(lo: f64, hi: f64, step: f64) -> usize {
    if !(hi >= lo && step > 0.0) {
        return 0;
    }
    let n = (hi / step).floor() - (lo / step).ceil() + 1.0;
    if n.is_finite() && n > 0.0 {
        n.min(usize::MAX as f64) as usize
    } else {
        0
    }
}

/// The automatic interval for `window` (see the module documentation):
/// degrees for a graticule, grid units otherwise.
pub fn auto_interval(graticule: bool, window: [f64; 4]) -> f64 {
    let [x0, y0, x1, y1] = window;
    let ((long_lo, long_hi), (short_lo, short_hi)) = if x1 - x0 >= y1 - y0 {
        ((x0, x1), (y0, y1))
    } else {
        ((y0, y1), (x0, x1))
    };
    let steps = if graticule {
        degree_steps()
    } else {
        unit_steps(long_hi - long_lo)
    };
    let first = steps
        .iter()
        .position(|s| line_count(long_lo, long_hi, *s) <= AUTO_MAX_LINES)
        .unwrap_or(steps.len() - 1);
    if line_count(short_lo, short_hi, steps[first]) >= AUTO_MIN_LINES {
        return steps[first];
    }
    steps[..first]
        .iter()
        .rev()
        .find(|s| line_count(short_lo, short_hi, **s) >= AUTO_MIN_LINES)
        .copied()
        .unwrap_or(steps[0])
}

/// `"degree"`, `"metre"`, `"<m> m"` or `""`: the unit of a grid in `crs`.
fn unit_of(graticule: bool, crs: &str) -> String {
    if graticule {
        return "degree".into();
    }
    match carto_data::generalization::linear_metres_per_unit(crs) {
        Some(1.0) => "metre".into(),
        Some(m) => format!("{} m", fmt_num(m)),
        None => String::new(),
    }
}

/// The world in WGS 84 degrees.
const WORLD: [f64; 4] = [-180.0, -90.0, 180.0, 90.0];

/// `[x0, y0, x1, y1]` of what the frame shows, as `from` sees it: the
/// query window of the frame's extent (`carto_data::layer_window`), or,
/// where that reaches beyond the frame projection's valid area, the world
/// for a graticule and the bounds of a 17 × 17 sample of the extent that
/// maps for a projected grid; `None` when nothing maps.
fn window_in(g: &FrameGeometry, from: &str, graticule: bool) -> Option<[f64; 4]> {
    let [x0, y0, x1, y1] = g.extent;
    let window = carto_data::layer_window(Bbox::new(x0, y0, x1, y1), from, &g.crs)
        .map(|b| [b.min_x, b.min_y, b.max_x, b.max_y]);
    if graticule {
        let [a, b, c, d] = window.unwrap_or(WORLD);
        let clamped = [a.max(-180.0), b.max(-90.0), c.min(180.0), d.min(90.0)];
        return Some(if clamped[0] <= clamped[2] && clamped[1] <= clamped[3] {
            clamped
        } else {
            WORLD
        });
    }
    if window.is_some() {
        return window;
    }
    let n = 16;
    let mut samples = Vec::with_capacity((n + 1) * (n + 1));
    for i in 0..=n {
        for j in 0..=n {
            let (fi, fj) = (i as f64 / n as f64, j as f64 / n as f64);
            samples.push([x0 + (x1 - x0) * fi, y0 + (y1 - y0) * fj]);
        }
    }
    let mapped = carto_data::transform_points(&samples, &g.crs, from);
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for [x, y] in mapped.into_iter().flatten() {
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
    (b[0] <= b[2] && b[1] <= b[3]).then_some(b)
}

/// The plan of `grid` in frame `g`, or why it draws nothing.
/// Why a grid draws nothing.
enum PlanError {
    /// Its interval makes more than `MAX_GRID_LINES` lines.
    TooMany {
        interval: f64,
        lines: usize,
        graticule: bool,
    },
    /// Anything else, said as a warning.
    Nothing(String),
}

impl PlanError {
    fn text(&self) -> String {
        match self {
            PlanError::TooMany {
                interval,
                lines,
                graticule,
            } => format!(
                "an interval of {}{} makes {lines} lines in this frame, more than \
                 {MAX_GRID_LINES}, so it is not drawn",
                fmt_num(*interval),
                if *graticule { "°" } else { " units" }
            ),
            PlanError::Nothing(why) => why.clone(),
        }
    }
}

fn plan(grid: &FrameGrid, g: &FrameGeometry) -> Result<Plan, PlanError> {
    let nothing = PlanError::Nothing;
    let (source, graticule) = match &grid.kind {
        GridKind::Graticule {} => (Source::Curves(GRATICULE_CRS.into()), true),
        GridKind::Projected { crs: Some(crs) } => {
            let c = crs.to_auth_string();
            if carto_data::is_geographic(&c) {
                return Err(nothing(format!(
                    "its CRS {c} is geographic; a projected grid needs a projected CRS (a \
                     graticule draws degrees), so it is not drawn"
                )));
            }
            if c == g.crs {
                (Source::Frame, false)
            } else {
                (Source::Curves(c), false)
            }
        }
        GridKind::Projected { crs: None } => {
            if carto_data::is_geographic(&g.crs) {
                return Err(nothing(format!(
                    "the frame is in {}, a geographic CRS, so a projected grid needs a grid \
                     CRS of its own; it is not drawn",
                    g.crs
                )));
            }
            (Source::Frame, false)
        }
    };
    let (window, unit) = match &source {
        Source::Frame => (g.extent, unit_of(false, &g.crs)),
        Source::Curves(c) => {
            let window = window_in(g, c, graticule).ok_or_else(|| {
                nothing(format!(
                    "no part of the frame maps into {c}, so it is not drawn"
                ))
            })?;
            (window, unit_of(graticule, c))
        }
    };
    let interval = match grid.interval {
        GridInterval::Value(v) => v,
        GridInterval::Auto => auto_interval(graticule, window),
    };
    let [x0, y0, x1, y1] = window;
    let lines = line_count(x0, x1, interval).saturating_add(line_count(y0, y1, interval));
    if lines > MAX_GRID_LINES {
        return Err(PlanError::TooMany {
            interval,
            lines,
            graticule,
        });
    }
    let axes = if graticule {
        (GridAxis::Meridian, GridAxis::Parallel)
    } else {
        (GridAxis::Easting, GridAxis::Northing)
    };
    Ok(Plan {
        source,
        window,
        interval,
        axes,
        unit,
        limits: if graticule {
            carto_data::window::latitude_limits(&g.crs)
        } else {
            None
        },
    })
}

/// The interval `grid` would draw at in the frame `view` (a `w` × `h` box
/// in a project drawn in `project_crs`) and how many lines it makes there,
/// counted over the area the grid covers in the frame: what
/// `carto_session` refuses a fixed interval by when it makes more than
/// `MAX_GRID_LINES`. `None` when the grid draws nothing for another
/// reason (a warning says why when it is drawn).
pub fn planned_lines(
    view: &FrameView,
    w: f64,
    h: f64,
    project_crs: &Crs,
    grid: &FrameGrid,
) -> Option<(f64, usize)> {
    let g = FrameGeometry::new(view, w, h, project_crs, 0.0);
    match plan(grid, &g) {
        Ok(p) => {
            let [x0, y0, x1, y1] = p.window;
            let lines =
                line_count(x0, x1, p.interval).saturating_add(line_count(y0, y1, p.interval));
            Some((p.interval, lines))
        }
        Err(PlanError::TooMany {
            interval, lines, ..
        }) => Some((interval, lines)),
        Err(PlanError::Nothing(_)) => None,
    }
}

/// The values `k × step` in `lo..=hi`.
fn values(lo: f64, hi: f64, step: f64) -> Vec<f64> {
    let first = (lo / step).ceil() as i64;
    let last = (hi / step).floor() as i64;
    (first..=last).map(|k| k as f64 * step).collect()
}

/// A line to densify: constant `value` on `axis`, from `from` to `to`.
struct Curve {
    axis: GridAxis,
    value: f64,
    from: f64,
    to: f64,
}

impl Curve {
    fn at(&self, t: f64) -> [f64; 2] {
        match self.axis {
            GridAxis::Meridian | GridAxis::Easting => [self.value, t],
            GridAxis::Parallel | GridAxis::Northing => [t, self.value],
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    t: f64,
    p: Option<[f64; 2]>,
}

/// What a gap between two samples is after densifying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gap {
    /// Still to be tested.
    Open,
    /// Joined by its chord.
    Joined,
    /// A split: one end does not transform, or the step jumps.
    Split,
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The distance from `p` to the segment `a`–`b`.
fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return distance(p, a);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    distance(p, [a[0] + t * dx, a[1] + t * dy])
}

/// Whether the curve through `a`, `m`, `b` (m its parameter midpoint) needs
/// more samples between `a` and `b`: `m` is off the chord, or one half is
/// most of the chord (a jump across the map whose midpoint happens to lie
/// on the chord).
fn bends(a: [f64; 2], m: [f64; 2], b: [f64; 2]) -> bool {
    let chord = distance(a, b);
    to_segment(m, a, b) > CURVE_TOLERANCE_PT
        || distance(a, m).max(distance(m, b)) > 0.75 * chord + CURVE_TOLERANCE_PT
}

/// Whether `a`, `m` and `b` all lie beyond the same side of `outer`.
fn outside_together(points: [[f64; 2]; 3], outer: [f64; 4]) -> bool {
    let [x0, y0, x1, y1] = outer;
    points.iter().all(|p| p[0] < x0)
        || points.iter().all(|p| p[0] > x1)
        || points.iter().all(|p| p[1] < y0)
        || points.iter().all(|p| p[1] > y1)
}

/// The samples of every curve, densified together (see the module
/// documentation), and each gap's outcome.
fn densify(
    curves: &[Curve],
    from: &str,
    g: &FrameGeometry,
    first_step: f64,
    source: Option<&FrameGeometry>,
) -> Vec<(Vec<Sample>, Vec<Gap>)> {
    let project = |points: &[[f64; 2]]| {
        if let Some(source) = source {
            indicator::project_boundary(points, source, g)
        } else {
            g.project(points, from)
        }
    };
    let mut lines: Vec<(Vec<Sample>, Vec<Gap>)> = Vec::with_capacity(curves.len());
    let mut points = Vec::new();
    for c in curves {
        let span = c.to - c.from;
        let n = ((span / first_step).ceil() as usize).clamp(MIN_SEGMENTS, MAX_SEGMENTS);
        let samples: Vec<Sample> = (0..=n)
            .map(|i| {
                let t = if i == n {
                    c.to
                } else {
                    c.from + span * i as f64 / n as f64
                };
                points.push(c.at(t));
                Sample { t, p: None }
            })
            .collect();
        lines.push((samples, vec![Gap::Open; n]));
    }
    let mapped = project(&points);
    let mut k = 0;
    for (samples, _) in &mut lines {
        for s in samples.iter_mut() {
            s.p = mapped[k];
            k += 1;
        }
    }
    for depth in 0..=MAX_DEPTH {
        // Every open gap's midpoint, mapped in one call.
        let mut mids = Vec::new();
        for ((samples, gaps), c) in lines.iter().zip(curves) {
            for (i, gap) in gaps.iter().enumerate() {
                if *gap == Gap::Open {
                    mids.push(c.at((samples[i].t + samples[i + 1].t) / 2.0));
                }
            }
        }
        if mids.is_empty() {
            break;
        }
        // Stop refining a pathological projection. Unresolved long gaps are
        // split below, never drawn across the page.
        let last = depth == MAX_DEPTH || (source.is_some() && mids.len() > 8192);
        let mapped = if last { Vec::new() } else { project(&mids) };
        let mut k = 0;
        for (samples, gaps) in &mut lines {
            let mut next_samples = Vec::with_capacity(samples.len());
            let mut next_gaps = Vec::with_capacity(gaps.len());
            for (i, gap) in gaps.iter().enumerate() {
                let (a, b) = (samples[i], samples[i + 1]);
                next_samples.push(a);
                if *gap != Gap::Open {
                    next_gaps.push(*gap);
                    continue;
                }
                if last {
                    // The deepest bisection: a gap still open is a jump
                    // when long, a sharp bend otherwise; a gap with an end
                    // that does not transform splits there.
                    let outcome = match (a.p, b.p) {
                        (Some(pa), Some(pb)) if distance(pa, pb) <= JUMP_PT => Gap::Joined,
                        _ => Gap::Split,
                    };
                    next_gaps.push(outcome);
                    continue;
                }
                let t = (a.t + b.t) / 2.0;
                let m = mapped[k];
                k += 1;
                match (a.p, m, b.p) {
                    (None, _, None) => next_gaps.push(Gap::Split),
                    (Some(pa), Some(pm), Some(pb))
                        if outside_together([pa, pm, pb], g.outer) || !bends(pa, pm, pb) =>
                    {
                        next_gaps.push(Gap::Joined);
                    }
                    _ => {
                        next_samples.push(Sample { t, p: m });
                        next_gaps.extend([Gap::Open, Gap::Open]);
                    }
                }
            }
            next_samples.push(*samples.last().expect("two samples a line"));
            *samples = next_samples;
            *gaps = next_gaps;
        }
    }
    lines
}

/// `parts` clipped to `outer` (Liang–Barsky, segment by segment), parts of
/// no length dropped.
fn clip_parts(parts: Vec<Vec<[f64; 2]>>, outer: [f64; 4]) -> Vec<Vec<[f64; 2]>> {
    let [x0, y0, x1, y1] = outer;
    let clip = |a: [f64; 2], b: [f64; 2]| -> Option<([f64; 2], [f64; 2])> {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for (p, q) in [
            (-dx, a[0] - x0),
            (dx, x1 - a[0]),
            (-dy, a[1] - y0),
            (dy, y1 - a[1]),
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
        if t0 > t1 {
            return None;
        }
        let at = |t: f64| [a[0] + t * dx, a[1] + t * dy];
        Some((
            if t0 > 0.0 { at(t0) } else { a },
            if t1 < 1.0 { at(t1) } else { b },
        ))
    };
    let mut out: Vec<Vec<[f64; 2]>> = Vec::new();
    for part in parts {
        let mut current: Vec<[f64; 2]> = Vec::new();
        for pair in part.windows(2) {
            match clip(pair[0], pair[1]) {
                Some((a, b)) => {
                    if current.last() != Some(&a) {
                        if current.len() >= 2 {
                            out.push(std::mem::take(&mut current));
                        }
                        current = vec![a];
                    }
                    current.push(b);
                }
                None => {
                    if current.len() >= 2 {
                        out.push(std::mem::take(&mut current));
                    }
                    current.clear();
                }
            }
        }
        if current.len() >= 2 {
            out.push(current);
        }
    }
    out.retain(|p| p.windows(2).any(|w| distance(w[0], w[1]) > 1e-9));
    out
}

/// Whether any segment of `parts` touches the box `0..=w` × `0..=h`.
fn crosses_box(parts: &[Vec<[f64; 2]>], w: f64, h: f64) -> bool {
    !clip_parts(parts.to_vec(), [0.0, 0.0, w, h]).is_empty()
}

/// The lines, and the untransformable runs, of one grid.
fn draw(index: usize, plan: &Plan, g: &FrameGeometry) -> (Vec<GridLine>, Vec<Untransformable>) {
    let [x0, y0, x1, y1] = plan.window;
    let (xs, ys) = (values(x0, x1, plan.interval), values(y0, y1, plan.interval));
    let (x_axis, y_axis) = plan.axes;
    let mut lines = Vec::with_capacity(xs.len() + ys.len());
    match &plan.source {
        Source::Frame => {
            for x in xs {
                let a = g.local([x, y1]);
                let b = g.local([x, y0]);
                lines.push(GridLine {
                    axis: x_axis,
                    value: x,
                    parts: clip_parts(vec![vec![a, b]], g.outer),
                });
            }
            for y in ys {
                let a = g.local([x0, y]);
                let b = g.local([x1, y]);
                lines.push(GridLine {
                    axis: y_axis,
                    value: y,
                    parts: clip_parts(vec![vec![a, b]], g.outer),
                });
            }
            lines.retain(|l| !l.parts.is_empty());
            (lines, Vec::new())
        }
        Source::Curves(from) => {
            // Meridians stop at a latitude limit; parallels beyond it do not
            // project, and are reported whole.
            let (south, north) = plan.limits.unwrap_or((y0, y1));
            let (lat0, lat1) = (y0.max(south), y1.min(north));
            let mut report = Vec::new();
            let mut curves: Vec<Curve> = Vec::with_capacity(xs.len() + ys.len());
            if lat0 < lat1 {
                curves.extend(xs.iter().map(|&value| Curve {
                    axis: x_axis,
                    value,
                    from: lat0,
                    to: lat1,
                }));
            }
            for &value in &ys {
                if plan.limits.is_some() && !(south..=north).contains(&value) {
                    report.push(Untransformable {
                        grid: index,
                        axis: y_axis,
                        value,
                        from: x0,
                        to: x1,
                    });
                } else {
                    curves.push(Curve {
                        axis: y_axis,
                        value,
                        from: x0,
                        to: x1,
                    });
                }
            }
            let first_step = if x_axis == GridAxis::Meridian {
                GRATICULE_SAMPLE_DEG
            } else {
                (x1 - x0).max(y1 - y0) / 64.0
            };
            let densified = densify(&curves, from, g, first_step, None);
            for (c, (samples, gaps)) in curves.iter().zip(densified) {
                let mut parts = Vec::new();
                let mut part: Vec<[f64; 2]> = Vec::new();
                let mut failed: Option<(f64, f64)> = None;
                let mut runs = Vec::new();
                for (i, s) in samples.iter().enumerate() {
                    match s.p {
                        Some(p) => {
                            if let Some(run) = failed.take() {
                                runs.push(run);
                            }
                            part.push(p);
                        }
                        None => {
                            failed = Some(match failed {
                                Some((from, _)) => (from, s.t),
                                None => (s.t, s.t),
                            });
                        }
                    }
                    let split = gaps.get(i).is_none_or(|gap| *gap == Gap::Split);
                    if split || s.p.is_none() {
                        if part.len() >= 2 {
                            parts.push(std::mem::take(&mut part));
                        }
                        part.clear();
                    }
                }
                if let Some(run) = failed {
                    runs.push(run);
                }
                for (from, to) in runs {
                    // A pole a projection cannot show ends its meridians
                    // silently: it is one point of the line.
                    let pole_end = c.axis == GridAxis::Meridian
                        && from == to
                        && from.abs() == 90.0
                        && (from == c.from || from == c.to);
                    if !pole_end {
                        report.push(Untransformable {
                            grid: index,
                            axis: c.axis,
                            value: c.value,
                            from,
                            to,
                        });
                    }
                }
                let parts = clip_parts(parts, g.outer);
                if !parts.is_empty() {
                    lines.push(GridLine {
                        axis: c.axis,
                        value: c.value,
                        parts,
                    });
                }
            }
            (lines, report)
        }
    }
}

/// The path of `lines`, one subpath a part, in `f32` points.
fn lines_path(lines: &[GridLine]) -> Path {
    let mut path = Path::new();
    for part in lines.iter().flat_map(|l| &l.parts) {
        let points: Vec<[f32; 2]> = part.iter().map(|p| p.map(|v| v as f32)).collect();
        path.add_polyline(&points);
    }
    path
}

/// The grids of the frame `view` in a `w` × `h` box, in a project drawn in
/// `project_crs` (see the module documentation).
pub fn frame_grid_lines(view: &FrameView, w: f64, h: f64, project_crs: &Crs) -> GridLines {
    let mut out = GridLines::default();
    for (index, grid) in view.grids.iter().enumerate() {
        let margin = 2.0
            + grid
                .style
                .widest_enabled_stroke_pt()
                .unwrap_or(0.0)
                .min(w.max(h));
        let g = FrameGeometry::new(view, w, h, project_crs, margin);
        let mut drawn = DrawnGrid {
            index,
            interval: None,
            unit: String::new(),
            lines: Vec::new(),
            line_count: 0,
            untransformable: Vec::new(),
            warnings: Vec::new(),
        };
        match plan(grid, &g) {
            Err(why) => drawn.warnings.push(why.text()),
            Ok(plan) => {
                let (lines, report) = draw(index, &plan, &g);
                drawn.interval = Some(plan.interval);
                drawn.unit = plan.unit;
                drawn.line_count = lines.iter().filter(|l| crosses_box(&l.parts, w, h)).count();
                out.items
                    .extend(frame_grid::style_items(&grid.style, &lines_path(&lines)));
                drawn.lines = lines;
                drawn.untransformable = report.clone();
                out.report.extend(report);
            }
        }
        out.grids.push(drawn);
    }
    out
}

/// `30`, `0.25`, `-1500000`: a number without trailing zeros.
fn fmt_num(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// `30° E`, `90° N`, `0°`: a longitude or latitude.
fn fmt_degrees(v: f64, latitude: bool) -> String {
    let hemisphere = match (latitude, v.partial_cmp(&0.0)) {
        (_, Some(std::cmp::Ordering::Equal)) | (_, None) => "",
        (true, Some(std::cmp::Ordering::Greater)) => " N",
        (true, _) => " S",
        (false, Some(std::cmp::Ordering::Greater)) => " E",
        (false, _) => " W",
    };
    format!("{}°{hemisphere}", fmt_num(v.abs()))
}

/// What a page warning says of `u` in a frame drawn in `crs`: "the
/// parallel 90° N from 180° W to 180° E does not project into EPSG:3857;
/// that part is not drawn".
pub fn untransformable_text(u: &Untransformable, crs: &str) -> String {
    let what = match u.axis {
        GridAxis::Meridian => format!(
            "the meridian {} from {} to {}",
            fmt_degrees(u.value, false),
            fmt_degrees(u.from, true),
            fmt_degrees(u.to, true)
        ),
        GridAxis::Parallel => format!(
            "the parallel {} from {} to {}",
            fmt_degrees(u.value, true),
            fmt_degrees(u.from, false),
            fmt_degrees(u.to, false)
        ),
        GridAxis::Easting => format!(
            "the line x = {} from y = {} to {}",
            fmt_num(u.value),
            fmt_num(u.from),
            fmt_num(u.to)
        ),
        GridAxis::Northing => format!(
            "the line y = {} from x = {} to {}",
            fmt_num(u.value),
            fmt_num(u.from),
            fmt_num(u.to)
        ),
    };
    format!("{what} does not project into {crs}; that part is not drawn")
}

/// `(0, 0)–(w, h)`, the grids' clip.
fn box_path(w: f64, h: f64) -> Path {
    let (w, h) = (w as f32, h as f32);
    let mut p = Path::new();
    p.move_to([0.0, 0.0])
        .line_to([w, 0.0])
        .line_to([w, h])
        .line_to([0.0, h])
        .close();
    p
}

/// The group of a frame's grids, clipped to its box, or `None` when it has
/// none or they draw nothing; each grid's warnings and untransformable
/// portions join `warnings` as `map frame “X”: grid N: …`.
pub(super) fn grid_items(
    f: &FrameNode<'_>,
    project: &Project,
    assets: &carto_core::Assets,
    occupied: &mut Vec<carto_labels::Obstacle>,
    warnings: &mut Vec<String>,
) -> Vec<Item> {
    if f.view.grids.is_empty() {
        return Vec::new();
    }
    let lines = frame_grid_lines(f.view, f.w, f.h, &project.crs);
    let crs = f.view.crs.as_ref().unwrap_or(&project.crs).to_auth_string();
    for grid in &lines.grids {
        let prefix = format!("map frame “{}”: grid {}", f.node.name, grid.index + 1);
        warnings.extend(grid.warnings.iter().map(|w| format!("{prefix}: {w}")));
        warnings.extend(
            grid.untransformable
                .iter()
                .take(MAX_PORTION_WARNINGS)
                .map(|u| format!("{prefix}: {}", untransformable_text(u, &crs))),
        );
        let more = grid
            .untransformable
            .len()
            .saturating_sub(MAX_PORTION_WARNINGS);
        if more > 0 {
            warnings.push(format!(
                "{prefix}: {more} more portions of its lines do not project into {crs}; they are \
                 not drawn (page.frame_grid.list lists them all)"
            ));
        }
    }
    let placement = labels::layout(project, f.node.id, &lines, occupied, assets);
    for (index, (_, suppressed)) in placement.counts.iter().enumerate() {
        if *suppressed > 0 {
            warnings.push(format!(
                "map frame “{}”: grid {}: {suppressed} edge label(s) suppressed",
                f.node.name,
                index + 1
            ));
        }
    }
    let mut items = Vec::new();
    if !lines.items.is_empty() {
        items.push(Item::Group(Group {
            name: Some("grids".into()),
            clip: Some(box_path(f.w, f.h)),
            items: lines.items,
            ..Group::default()
        }));
    }
    // Outside ticks and labels are siblings of the clipped grid strokes.
    items.extend(placement.group.map(Item::Group));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In Web Mercator the equator and prime meridian meet at (0, 0).
    /// At 1 km per point this crossing is 40 pt east of the view centre.
    /// Both the projected grid and the graticule must turn about that centre.
    #[test]
    fn rotated_grids_cross_at_the_map_point_and_clip_to_the_box() {
        let mut view = FrameView::fixed([-40_000.0, 0.0], 1000.0 * 72.0 / 0.0254);
        view.grids = vec![
            FrameGrid::projected(None, GridInterval::Value(1_000_000.0)),
            FrameGrid::graticule(GridInterval::Value(10.0)),
        ];
        // The first line is constant x / longitude. Its edge crossings
        // satisfy (u − 150) cos θ + (v − 100) sin θ = 40.
        for (turn, crossing, edges) in [
            (0.0, [190.0, 100.0], [[190.0, 0.0], [190.0, 200.0]]),
            (
                30.0,
                [184.641016, 120.0],
                [[253.923048, 0.0], [138.452995, 200.0]],
            ),
            (90.0, [150.0, 140.0], [[300.0, 140.0], [0.0, 140.0]]),
        ] {
            view.rotation_deg = turn;
            let drawn = frame_grid_lines(&view, 300.0, 200.0, &Crs::Epsg { code: 3857 });
            for grid in drawn.grids {
                assert_eq!(grid.line_count, 2, "{turn}°: {grid:?}");
                for line in grid.lines {
                    let parts = clip_parts(line.parts, [0.0, 0.0, 300.0, 200.0]);
                    let [part] = parts.as_slice() else {
                        panic!("{turn}°: {parts:?}")
                    };
                    assert!(
                        part.windows(2)
                            .any(|p| to_segment(crossing, p[0], p[1]) < 0.001),
                        "{turn}°: {part:?}"
                    );
                    if matches!(line.axis, GridAxis::Easting | GridAxis::Meridian) {
                        for edge in edges {
                            assert!(
                                part.iter().any(|&p| distance(edge, p) < 0.001),
                                "{turn}°: {edge:?} missing from {part:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// #872: an automatic interval puts 3 or more lines across both axes
    /// for aspects up to 4:1, at most 12 across the longer one up to 1.5:1,
    /// and never more than 12 × the aspect, at any size and offset.
    #[test]
    fn auto_intervals_give_three_to_twelve_lines_an_axis() {
        for graticule in [true, false] {
            for aspect in [1.0, 1.25, 1.5, 2.0, 3.0, 4.0] {
                for long in [0.003, 0.7, 3.0, 17.0, 95.0, 333.0] {
                    let long: f64 = if graticule { long } else { long * 1e4 };
                    for offset in [0.0, 0.13, 0.5, 0.77] {
                        let short = long / aspect;
                        let x0 = offset * long - long / 2.0;
                        let y0 = offset * short - short / 2.0;
                        // A wide window and a tall one.
                        for window in [
                            [x0, y0, x0 + long, y0 + short],
                            [y0, x0, y0 + short, x0 + long],
                        ] {
                            if graticule && long > 180.0 && window[3] - window[1] > 180.0 {
                                continue;
                            }
                            let s = auto_interval(graticule, window);
                            let nx = line_count(window[0], window[2], s);
                            let ny = line_count(window[1], window[3], s);
                            let (most, least) = (nx.max(ny), nx.min(ny));
                            let at = format!(
                                "{graticule} {aspect}:1 {window:?}: step {s} gives {nx}×{ny}"
                            );
                            assert!(least >= AUTO_MIN_LINES, "{at}");
                            assert!(most as f64 <= 12.0 * aspect, "{at}");
                            if aspect <= 1.5 {
                                assert!(most <= AUTO_MAX_LINES, "{at}");
                            }
                        }
                    }
                }
            }
        }
        // The world: 45° (9 meridians, 5 parallels); a UTM 10 km square: 1 km.
        assert_eq!(auto_interval(true, [-180.0, -90.0, 180.0, 90.0]), 45.0);
        assert_eq!(
            auto_interval(false, [600_000.0, 5_200_000.0, 610_000.0, 5_210_000.0]),
            1000.0
        );
        // Degree steps are the documented series, ascending.
        let steps = degree_steps();
        assert!(steps.windows(2).all(|w| w[0] < w[1]), "{steps:?}");
        for s in [1.0 / 3600.0, 1.0 / 60.0, 0.1, 0.25, 0.5, 15.0, 45.0, 90.0] {
            assert!(steps.iter().any(|x| (x - s).abs() < 1e-12), "{s}");
        }
    }

    #[test]
    fn line_counts_count_the_multiples_in_a_range() {
        assert_eq!(line_count(-180.0, 180.0, 30.0), 13);
        assert_eq!(line_count(0.5, 0.9, 1.0), 0);
        assert_eq!(line_count(1.0, 1.0, 1.0), 1);
        assert_eq!(line_count(2.0, 1.0, 1.0), 0);
        assert_eq!(line_count(0.0, 1.0, 0.0), 0);
        assert_eq!(values(-95.0, 95.0, 45.0), [-90.0, -45.0, 0.0, 45.0, 90.0]);
    }

    #[test]
    fn clipping_keeps_what_is_inside_and_splits_at_exits() {
        let outer = [0.0, 0.0, 10.0, 10.0];
        let parts = clip_parts(
            vec![vec![
                [-5.0, 5.0],
                [5.0, 5.0],
                [15.0, 5.0],
                [15.0, 6.0],
                [5.0, 6.0],
            ]],
            outer,
        );
        assert_eq!(
            parts,
            [
                vec![[0.0, 5.0], [5.0, 5.0], [10.0, 5.0]],
                vec![[10.0, 6.0], [5.0, 6.0]]
            ]
        );
        assert!(clip_parts(vec![vec![[-1.0, -1.0], [-2.0, 20.0]]], outer).is_empty());
        assert!(clip_parts(vec![vec![[1.0, 1.0], [1.0, 1.0]]], outer).is_empty());
    }

    #[test]
    fn bends_finds_curves_and_jumps_but_not_straight_lines() {
        assert!(!bends([0.0, 0.0], [5.0, 0.0], [10.0, 0.0]));
        // Unevenly spaced along a straight line is still straight.
        assert!(!bends([0.0, 0.0], [3.0, 0.0], [10.0, 0.0]));
        assert!(bends([0.0, 0.0], [5.0, 0.1], [10.0, 0.0]));
        // A jump whose midpoint lands on the chord.
        assert!(bends([100.0, 0.0], [-99.0, 0.0], [-100.0, 0.0]));
    }

    #[test]
    fn warnings_name_the_line_and_hemisphere() {
        let u = Untransformable {
            grid: 0,
            axis: GridAxis::Parallel,
            value: 90.0,
            from: -180.0,
            to: 180.0,
        };
        assert_eq!(
            untransformable_text(&u, "EPSG:3857"),
            "the parallel 90° N from 180° W to 180° E does not project into EPSG:3857; that \
             part is not drawn"
        );
        assert_eq!(fmt_degrees(0.0, true), "0°");
        assert_eq!(fmt_degrees(-30.5, false), "30.5° W");
        assert_eq!(fmt_num(1500.0), "1500");
        assert_eq!(fmt_num(-0.0000001), "0");
    }
}
