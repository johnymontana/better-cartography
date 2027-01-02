//! Export only the authorised centreline, never the source attributes.
//! Every span stays on one valid model triangle. Splitting at integer
//! column, row and column-minus-row crosses all NW–SE diagonals too.
use super::{Files, GlbMetrics, SceneSurface, SessionError, TerrainReadControl, cell, invalid};
use carto_core::{feature_override::SourcePath, scene_feature::SceneHeight};
use serde::Serialize;

type Point = [f64; 2];
type Vertex = [f64; 3];
const LIMIT: &str = "Reduce the length or number of routes in this artist kit.";

#[derive(Serialize)]
struct Route {
    name: String,
    lines: Vec<Vec<Vertex>>,
}

#[derive(Serialize)]
struct Annotation {
    text: String,
    position: Vertex,
}

#[derive(Serialize)]
struct Routes {
    version: u8,
    routes: Vec<Route>,
}

#[derive(Serialize)]
struct Annotations {
    version: u8,
    annotations: Vec<Annotation>,
}

struct Budget<'a> {
    work: usize,
    points: usize,
    control: &'a TerrainReadControl,
}

impl Budget<'_> {
    fn visit(&mut self) -> Result<(), SessionError> {
        self.work = self.work.checked_sub(1).ok_or_else(|| invalid(LIMIT))?;
        if self.work.is_multiple_of(256) {
            self.control.check_cancelled()?;
        }
        Ok(())
    }
}

pub(super) fn append(
    files: &mut Files,
    s: &SceneSurface,
    model: &GlbMetrics,
    annotate: bool,
    control: &TerrainReadControl,
) -> Result<(), SessionError> {
    let mut budget = Budget {
        work: 1_000_000,
        points: 32_768,
        control,
    };
    let mut routes = Routes {
        version: 1,
        routes: vec![],
    };
    let mut labels = Annotations {
        version: 1,
        annotations: vec![],
    };
    for (i, f) in s.features.iter().enumerate() {
        control.check_cancelled()?;
        let name = format!("Route {}", i + 1);
        let paths: &[Vec<Point>] = match (&f.path, f.height) {
            (SourcePath::LineString(line), SceneHeight::Ground) => std::slice::from_ref(line),
            (SourcePath::MultiLineString(lines), SceneHeight::Ground) => lines,
            _ => return Err(invalid(format!("{name} needs a ground line."))),
        };
        let mut route = Route {
            name,
            lines: vec![],
        };
        for line in paths {
            route.clip(line, s, model, &mut budget)?;
        }
        let Some(first) = route.lines.first() else {
            return Err(invalid(format!(
                "{} has no centreline over valid terrain. Adjust the clip or omit this route.",
                route.name
            )));
        };
        if annotate {
            // Choose the midpoint of a supported segment, never a centroid
            // between disconnected parts or a private source label.
            labels.annotations.push(Annotation {
                text: route.name.clone(),
                position: std::array::from_fn(|k| (first[0][k] + first[1][k]) / 2.),
            });
        }
        routes.routes.push(route);
    }
    // At most 32,768 vertices of three finite JSON numbers plus separators.
    let mut bytes = vec![0; 4 << 20];
    let mut writer = bytes.as_mut_slice();
    serde_json::to_writer(&mut writer, &routes).map_err(|_| invalid(LIMIT))?;
    let remaining = writer.len();
    bytes.truncate(bytes.len() - remaining);
    files.push(("routes.json", bytes));
    if annotate {
        files.push(("annotations.json", serde_json::to_vec(&labels)?));
    }
    Ok(())
}

fn at(a: Point, b: Point, t: f64) -> Point {
    if t == 1. {
        return b;
    }
    std::array::from_fn(|k| a[k] + t * (b[k] - a[k]))
}

// First restrict the parameter range to the envelope of emitted sample
// centres. A long outside segment must not cost one visit per source cell.
fn clip_segment(a: Point, b: Point, bounds: Point) -> Option<[Point; 2]> {
    let (mut start, mut end) = (0_f64, 1_f64);
    for k in 0..2 {
        let d = b[k] - a[k];
        if d == 0. {
            if !(0.0..=bounds[k]).contains(&a[k]) {
                return None;
            }
            continue;
        }
        let t0 = -a[k] / d;
        let t1 = (bounds[k] - a[k]) / d;
        start = start.max(t0.min(t1));
        end = end.min(t0.max(t1));
    }
    if start >= end {
        return None;
    }
    Some([start, end].map(|t| {
        let q = at(a, b, t);
        std::array::from_fn(|k| q[k].clamp(0., bounds[k]))
    }))
}

impl Route {
    fn clip(
        &mut self,
        line: &[Point],
        s: &SceneSurface,
        model: &GlbMetrics,
        budget: &mut Budget<'_>,
    ) -> Result<(), SessionError> {
        let local = |p: Point| {
            [
                (p[0] - s.easting_m) / s.resolution_m,
                (s.northing_m - p[1]) / s.resolution_m,
            ]
        };
        let bounds = [f64::from(s.width - 1), f64::from(s.height - 1)];
        let mut cuts = Vec::new();
        let mut connected = false;
        for pair in line.windows(2) {
            budget.visit()?;
            let (from, to) = (local(pair[0]), local(pair[1]));
            if !from.into_iter().chain(to).all(f64::is_finite) {
                return Err(invalid("Invalid route coordinates."));
            }
            if from == to {
                continue;
            }
            let Some([a, b]) = clip_segment(from, to, bounds) else {
                connected = false;
                continue;
            };
            connected &= a == from;
            cuts.clear();
            cuts.extend([0., 1.]);
            for (p, q) in [(a[0], b[0]), (a[1], b[1]), (a[0] - a[1], b[0] - b[1])] {
                for i in p.min(q).floor() as i32 + 1..p.max(q).ceil() as i32 {
                    budget.visit()?;
                    if cuts.len() >= 65_536 {
                        return Err(invalid(LIMIT));
                    }
                    cuts.push((f64::from(i) - p) / (q - p));
                }
            }
            cuts.sort_unstable_by(f64::total_cmp);
            cuts.dedup();
            for range in cuts.windows(2) {
                budget.visit()?;
                let span = [at(a, b, range[0]), at(a, b, range[1])];
                let Some([start, end]) = drape(span, s, model) else {
                    connected = false;
                    continue;
                };
                if start == end {
                    continue;
                }
                // The two adjacent planes can round the same edge height
                // differently. Keep the first value at this shared XZ.
                if connected
                    && let Some(previous) = self.lines.last_mut()
                    && previous
                        .last()
                        .is_some_and(|v| v[0] == start[0] && v[2] == start[2])
                {
                    budget.points = budget.points.checked_sub(1).ok_or_else(|| invalid(LIMIT))?;
                    previous.push(end);
                } else {
                    budget.points = budget.points.checked_sub(2).ok_or_else(|| invalid(LIMIT))?;
                    self.lines.push(vec![start, end]);
                }
                connected = true;
            }
            connected &= b == to;
        }
        Ok(())
    }
}

// Choose either supporting face for a centreline exactly on an edge. The
// output is local [+east,+up,+south] in metres before the ribbon offset.
fn drape(span: [Point; 2], s: &SceneSurface, model: &GlbMetrics) -> Option<[Vertex; 2]> {
    let [u, v] = at(span[0], span[1], 0.5);
    for row in v.ceil() as i32 - 1..=v.floor() as i32 {
        for col in u.ceil() as i32 - 1..=u.floor() as i32 {
            let Some([a, b, c, d]) = cell(s, col, row) else {
                continue;
            };
            let (x, y) = (f64::from(col), f64::from(row));
            let (dx, dy) = if u - x >= v - y {
                (b - a, d - b)
            } else {
                (d - c, c - a)
            };
            return Some(span.map(|[i, j]| {
                let h = a + (i - x) * dx + (j - y) * dy;
                [
                    (i - f64::from(s.width - 1) * 0.5) * s.resolution_m,
                    (h - model.pivot_m) * model.height_factor,
                    (j - f64::from(s.height - 1) * 0.5) * s.resolution_m,
                ]
            }));
        }
    }
    None
}
