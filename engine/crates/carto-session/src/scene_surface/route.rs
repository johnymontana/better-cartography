//! Piecewise-linear route draping on the displayed, unmodified heightfield.
//! Distances belong to original source segments. Projection, visibility and
//! dash phase are specific to one camera and frame, never project state.
use super::{
    SceneSurface, SessionError, TerrainReadControl, problem,
    visibility::{View, Visibility},
};
use carto_core::{
    feature_override::SourcePath,
    scene_feature::SceneHeight,
    scene_mesh::features::{FeatureOverlay, interpolate_cell},
    scene_view::ScenePose,
};
use serde::{Deserialize, Serialize};

mod silhouette;
use silhouette::Silhouettes;
#[cfg(test)]
mod tests;

type Point = [f64; 2];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteSolution {
    pub total_m: f64,
    pub visible_m: f64,
    pub hidden_m: f64,
    pub clipped_m: f64,
    pub unknown_m: f64,
    pub runs: Vec<RouteRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteRun {
    /// Local page points before the frame transform, origin at top left.
    /// Use butt ends and round joins, with no smoothing or offset.
    pub points_pt: Vec<[f64; 2]>,
    /// Positive distance into this part's dash pattern, in page points.
    pub phase_pt: f64,
    /// Cumulative ground distances over all original parts in source order.
    pub start_m: f64,
    pub end_m: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Visible,
    Hidden,
    Clipped,
    Unknown,
}

fn limit() -> SessionError {
    problem(
        "/route",
        "limit",
        "This route exceeds the preview budget. Shorten it or simplify the scene.",
    )
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

struct Budget {
    pieces: usize,
    rays: usize,
    edge_tests: usize,
}

impl Budget {
    fn ray(&mut self, control: &TerrainReadControl) -> Result<(), SessionError> {
        self.rays = self.rays.checked_sub(1).ok_or_else(limit)?;
        if self.rays.is_multiple_of(64) {
            control.check_cancelled()?;
        }
        Ok(())
    }
}

/// Supply one policy length per original vertex pair, including duplicates,
/// in part order. Rendering alone can omit these and use grid metres.
#[allow(clippy::too_many_arguments)]
pub fn solve(
    surface: &SceneSurface,
    pose: ScenePose,
    film: [u32; 2],
    size_pt: Point,
    feature: &FeatureOverlay,
    outer_width_pt: f64,
    segment_lengths_m: Option<&[f64]>,
    control: &TerrainReadControl,
) -> Result<RouteSolution, SessionError> {
    solve_tiled(
        Request {
            surface,
            pose,
            film,
            size_pt,
            feature,
            outer_width_pt,
            segment_lengths_m,
        },
        film[0].max(film[1]).div_ceil(128).max(32),
        control,
    )
}

#[derive(Clone, Copy)]
struct Request<'a> {
    surface: &'a SceneSurface,
    pose: ScenePose,
    film: [u32; 2],
    size_pt: Point,
    feature: &'a FeatureOverlay,
    outer_width_pt: f64,
    segment_lengths_m: Option<&'a [f64]>,
}

fn solve_tiled(
    request: Request<'_>,
    tile: u32,
    control: &TerrainReadControl,
) -> Result<RouteSolution, SessionError> {
    control.check_cancelled()?;
    let Request {
        surface,
        pose,
        film,
        size_pt,
        feature,
        outer_width_pt,
        segment_lengths_m,
    } = request;
    let parts: &[Vec<Point>] = match &feature.path {
        SourcePath::LineString(line) => std::slice::from_ref(line),
        SourcePath::MultiLineString(parts) => parts,
        _ => {
            return Err(problem(
                "/route",
                "unsupported",
                "Choose a line or multipart route.",
            ));
        }
    };
    if feature.height != SceneHeight::Ground {
        return Err(problem(
            "/route",
            "unsupported",
            "Only ground routes can be draped. Review bridges, tunnels and altitude-bearing data separately.",
        ));
    }
    feature.path.validate().map_err(SessionError::Other)?;
    if surface.width > 2048
        || surface.height > 2048
        || film.iter().any(|n| !(1..=32_768).contains(n))
        || size_pt.iter().any(|n| !n.is_finite() || *n <= 0.)
        || !outer_width_pt.is_finite()
        || outer_width_pt <= 0.
    {
        return Err(problem(
            "/route",
            "range",
            "Use a valid page preview and a positive route width including its casing.",
        ));
    }
    let count = parts.iter().map(|line| line.len() - 1).sum::<usize>();
    if segment_lengths_m.is_some_and(|values| {
        values.len() != count || values.iter().any(|n| !n.is_finite() || *n < 0.)
    }) {
        return Err(problem(
            "/route",
            "measurement",
            "Supply one valid ground measurement per original route segment.",
        ));
    }
    // One bounded silhouette index, row-major vertices and cell facings,
    // crossing scratch plus 16,384 retained points in at most 2,048 runs.
    let extra = (u64::from(surface.width) * u64::from(surface.height)).saturating_sub(257 * 257);
    let _reservation = control.reserve_bytes(16 * 1024 * 1024 + extra * 16)?;
    let view = View::new(surface, pose, film.map(f64::from))?;
    let scale = [
        size_pt[0] / f64::from(film[0]),
        size_pt[1] / f64::from(film[1]),
    ];
    // Quarter-pixel brackets apply along both film axes, including rounded
    // portrait thumbnails. A larger local pitch must not coarsen the other.
    let interval = scale[0].min(scale[1]) * 0.25;
    if !interval.is_finite() || interval <= 0. || outer_width_pt / interval > 1024. {
        return Err(limit());
    }
    let silhouettes = Silhouettes::build(
        request,
        &view,
        tile,
        scale,
        (outer_width_pt + interval) * 0.5,
        control,
    )?;
    let mut solver = Solver {
        view,
        request,
        scale,
        interval,
        silhouettes,
        control,
        budget: Budget {
            pieces: 65536,
            rays: 131072,
            edge_tests: 4_000_000,
        },
        out: RouteSolution {
            total_m: 0.,
            visible_m: 0.,
            hidden_m: 0.,
            unknown_m: 0.,
            clipped_m: 0.,
            runs: vec![],
        },
        phase: 0.,
        open: false,
        points: 0,
    };
    let mut cuts = Vec::new();
    let mut segment = 0;
    for part in parts {
        solver.phase = 0.;
        solver.open = false;
        for pair in part.windows(2) {
            control.check_cancelled()?;
            let ground =
                segment_lengths_m.map_or_else(|| distance(pair[0], pair[1]), |v| v[segment]);
            segment += 1;
            if pair[0] == pair[1] && ground == 0. {
                continue;
            }
            if !ground.is_finite() || ground <= 0. || pair[0] == pair[1] {
                return Err(problem(
                    "/route",
                    "measurement",
                    "Check the route's original vertex coordinates and distances.",
                ));
            }
            solver.segment(pair[0], pair[1], ground, &mut cuts)?;
        }
    }
    if solver.out.total_m <= 0. || !solver.out.total_m.is_finite() {
        return Err(problem(
            "/route",
            "measurement",
            "Choose a route with positive finite length.",
        ));
    }
    control.check_cancelled()?;
    Ok(solver.out)
}

struct Solver<'a> {
    view: View<'a>,
    request: Request<'a>,
    scale: Point,
    interval: f64,
    silhouettes: Silhouettes,
    control: &'a TerrainReadControl,
    budget: Budget,
    out: RouteSolution,
    phase: f64,
    open: bool,
    points: usize,
}

impl Solver<'_> {
    // X, Y and X−Y are the three edge families of the NW–SE triangulation.
    // Between consecutive cuts both the physical height and its projected
    // image are affine. No curve approximation or sampled height is needed.
    fn segment(
        &mut self,
        a: Point,
        b: Point,
        m: f64,
        cuts: &mut Vec<f64>,
    ) -> Result<(), SessionError> {
        let s = self.request.surface;
        let grid = |p: Point| {
            [
                (p[0] - s.easting_m) / self.view.step,
                (s.northing_m - p[1]) / self.view.step,
            ]
        };
        let (a, b) = (grid(a), grid(b));
        if a.into_iter()
            .chain(b)
            .any(|n| !n.is_finite() || n.abs() > 1e10)
        {
            return Err(problem(
                "/route",
                "range",
                "Crop the route closer to the terrain.",
            ));
        }
        cuts.clear();
        cuts.extend([0., 1.]);
        let w = s.width as i32 - 1;
        let h = s.height as i32 - 1;
        for (from, to, min, max) in [
            (a[0], b[0], 0, w),
            (a[1], b[1], 0, h),
            (a[0] - a[1], b[0] - b[1], -h, w),
        ] {
            if from == to {
                continue;
            }
            let first = (from.min(to).ceil() as i32).max(min);
            let last = (from.max(to).floor() as i32).min(max);
            for edge in first..=last {
                let t = (f64::from(edge) - from) / (to - from);
                if t > 0. && t < 1. {
                    cuts.push(t);
                }
            }
        }
        cuts.sort_unstable_by(f64::total_cmp);
        cuts.dedup();
        let start = self.out.total_m;
        for pair in cuts.windows(2) {
            self.budget.pieces = self.budget.pieces.checked_sub(1).ok_or_else(limit)?;
            if self.budget.pieces.is_multiple_of(128) {
                self.control.check_cancelled()?;
            }
            self.piece(
                lerp(a, b, pair[0]),
                lerp(a, b, pair[1]),
                start + m * pair[0],
                start + m * pair[1],
            )?;
        }
        self.out.total_m = start + m;
        Ok(())
    }

    fn piece(&mut self, a: Point, b: Point, start: f64, end: f64) -> Result<(), SessionError> {
        if end <= start {
            return Ok(());
        }
        let [u, v] = lerp(a, b, 0.5);
        let [l, t, r, d] = self.view.bounds;
        let outside = l >= r || t >= d || u < l || u > r || v < t || v > d;
        let s = self.request.surface;
        let right = if outside { f64::from(s.width - 1) } else { r };
        let bottom = if outside { f64::from(s.height - 1) } else { d };
        let x = u.floor().min(right - 1.);
        let y = v.floor().min(bottom - 1.);
        let cell = if u >= 0. && u <= right && v >= 0. && v <= bottom {
            self.view.cell(x, y)
        } else {
            None
        };
        let Some((ids, heights)) = cell else {
            // There is no drape beyond the DEM or through NoData. Advance
            // only the horizontal dash distance without emitting a chord.
            let camera = self.request.pose.camera;
            let (sin, cos) = camera.heading_deg.to_radians().sin_cos();
            let (e, n) = (
                (b[0] - a[0]) * self.view.step,
                (a[1] - b[1]) * self.view.step,
            );
            let k = self.request.size_pt[0] / camera.width_m;
            let aspect = self.scale[1] / self.scale[0];
            self.phase += k
                * (e * cos - n * sin)
                    .hypot((e * sin + n * cos) * camera.depression_deg.to_radians().sin() * aspect);
            self.omit(
                if outside {
                    Section::Clipped
                } else {
                    Section::Unknown
                },
                end - start,
            );
            return Ok(());
        };
        let project = |p: Point| -> Result<Point, SessionError> {
            let h = interpolate_cell(heights, (p[0] - x).clamp(0., 1.), (p[1] - y).clamp(0., 1.));
            let [px, py, _] = self
                .view
                .projection
                .frame_point([
                    s.easting_m + p[0] * self.view.step,
                    s.northing_m - p[1] * self.view.step,
                    h,
                ])
                .map_err(SessionError::Other)?;
            Ok([px * self.scale[0], py * self.scale[1]])
        };
        let (p, q) = (project(a)?, project(b)?);
        let length = distance(p, q);
        let phase = self.phase;
        self.phase += length;
        if !self.phase.is_finite() {
            return Err(limit());
        }
        let Some((lo, hi)) = clip(p, q, self.request.size_pt).filter(|_| !outside) else {
            self.omit(Section::Clipped, end - start);
            return Ok(());
        };
        self.omit(Section::Clipped, (end - start) * lo);
        let masked = self.request.pose.show_colors && ids.iter().any(|i| s.rgba[i * 4 + 3] != 255);
        if length <= 1e-10 || masked {
            self.omit(Section::Unknown, (end - start) * (hi - lo));
        } else {
            let count = (((hi - lo) * length / self.interval).ceil() as usize).max(1);
            if count > self.budget.rays {
                return Err(limit());
            }
            let step = (hi - lo) / count as f64;
            let radius = (self.request.outer_width_pt + step * length) * 0.5;
            let mut active = None;
            for i in 0..count {
                self.budget.ray(self.control)?;
                let left = lo + i as f64 * step;
                let right = if i + 1 == count {
                    hi
                } else {
                    lo + (i + 1) as f64 * step
                };
                let mid = (left + right) * 0.5;
                let [x, y] = lerp(a, b, mid);
                let status = match self.view.sample(x, y, None)?.status {
                    Visibility::Clear => self.silhouettes.classify(
                        lerp(p, q, mid),
                        radius,
                        &self.view,
                        &mut self.budget,
                        self.control,
                    )?,
                    Visibility::Occluded => Section::Hidden,
                    Visibility::Outside => Section::Clipped,
                    Visibility::Unknown | Visibility::Borderline => Section::Unknown,
                };
                if status == Section::Visible {
                    active.get_or_insert(left);
                }
                if status != Section::Visible || i + 1 == count {
                    if let Some(first) = active.take() {
                        let last = if status == Section::Visible {
                            right
                        } else {
                            left
                        };
                        self.show(
                            lerp(p, q, first),
                            lerp(p, q, last),
                            phase + length * first,
                            start + (end - start) * first,
                            start + (end - start) * last,
                        )?;
                    }
                    if status != Section::Visible {
                        self.omit(status, (right - left) * (end - start));
                    }
                }
            }
        }
        self.omit(Section::Clipped, (end - start) * (1. - hi));
        Ok(())
    }

    fn omit(&mut self, status: Section, m: f64) {
        if m <= 0. {
            return;
        }
        self.open = false;
        match status {
            Section::Hidden => self.out.hidden_m += m,
            Section::Unknown => self.out.unknown_m += m,
            Section::Clipped => self.out.clipped_m += m,
            Section::Visible => unreachable!(),
        }
    }

    fn show(
        &mut self,
        a: Point,
        b: Point,
        phase_pt: f64,
        start_m: f64,
        end_m: f64,
    ) -> Result<(), SessionError> {
        if self.points + 2 > 16384 {
            return Err(limit());
        }
        if self.open
            && let Some(run) = self.out.runs.last_mut()
            && run.points_pt.last().is_some_and(|&p| distance(a, p) < 1e-7)
        {
            run.points_pt.push(b);
            run.end_m = end_m;
            self.points += 1;
        } else {
            if self.out.runs.len() >= 2048 {
                return Err(limit());
            }
            self.out.runs.push(RouteRun {
                points_pt: vec![a, b],
                phase_pt,
                start_m,
                end_m,
            });
            self.points += 2;
        }
        self.open = true;
        self.out.visible_m += end_m - start_m;
        Ok(())
    }
}

/// Liang–Barsky interval on the unrotated film. The output group retains
/// its rectangular clip for the outer half-width and for rotated placement.
fn clip(a: Point, b: Point, size: Point) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = (0_f64, 1_f64);
    for i in 0..2 {
        let d = b[i] - a[i];
        if d == 0. {
            if !(0.0..size[i]).contains(&a[i]) {
                return None;
            }
        } else {
            let near = -a[i] / d;
            let far = (size[i] - a[i]) / d;
            lo = lo.max(near.min(far));
            hi = hi.min(near.max(far));
        }
    }
    (lo < hi).then_some((lo, hi))
}
