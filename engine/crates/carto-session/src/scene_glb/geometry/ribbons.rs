//! Clip a cartographic stroke to the actual NW–SE terrain faces. Each
//! resulting polygon lies on one plane, including across a steep ridge.
//! Missing terrain cells cut the ribbon instead of supporting a bridge.
use super::{Grid, ProfileSettings, check};
use carto_core::{
    feature_override::SourcePath, scene_feature::SceneHeight, scene_mesh::features::FeatureOverlay,
};
use carto_terrain::tint::linear_premultiplied;

type XY = [f64; 2];
pub(super) const MAX_BYTES: usize = 4 << 20;
const HALF_WIDTH: f64 = 0.125;
const LIMIT: &str = "Reduce the route length or model clip.";

pub(super) struct Limits {
    triangles: u32,
    bytes: usize,
    remaining: usize,
}

impl Limits {
    pub fn new(triangles: u32) -> Self {
        Self {
            triangles,
            bytes: MAX_BYTES,
            remaining: 2_000_000,
        }
    }

    fn visit(&mut self, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
        self.remaining = self.remaining.checked_sub(1).ok_or(LIMIT)?;
        if self.remaining.is_multiple_of(256) {
            check(cancelled)?;
        }
        Ok(())
    }
}

pub(super) struct Ribbon {
    pub points: Vec<[f32; 6]>,
    pub indices: Vec<u32>,
    pub color: [f64; 4],
}

/// Intersect a convex polygon with a closed half-plane. Each clip adds
/// at most one vertex to a triangle, and we clip at most five times.
fn cut(poly: &[XY], distance: impl Fn(XY) -> f64) -> Vec<XY> {
    let Some(mut a) = poly.last().copied() else {
        return Vec::new();
    };
    let mut da = distance(a);
    let mut result = Vec::with_capacity(poly.len() + 1);
    for &b in poly {
        let db = distance(b);
        if (da < 0. && db > 0.) || (da > 0. && db < 0.) {
            let t = da / (da - db);
            result.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
        }
        if db >= 0. {
            result.push(b);
        }
        a = b;
        da = db;
    }
    result
}

// At a bend share both sides of a miter joint, limiting long spikes at
// sharp turns. At a reversal the two end caps simply coincide.
fn normal(a: XY, b: XY) -> Option<XY> {
    let (x, y) = (b[0] - a[0], b[1] - a[1]);
    let length = x.hypot(y);
    (length > 0.).then(|| [-y / length, x / length])
}

fn ends(p: XY, n: XY, next: Option<XY>) -> [XY; 2] {
    let m = next.unwrap_or(n);
    let dot = n[0] * m[0] + n[1] * m[1];
    let offset = if dot <= -0.999999 {
        n
    } else {
        let scale = 1. / (1. + dot).max(0.5);
        [(m[0] + n[0]) * scale, (m[1] + n[1]) * scale]
    };
    [HALF_WIDTH, -HALF_WIDTH].map(|d| [p[0] + d * offset[0], p[1] + d * offset[1]])
}

pub(super) fn build(
    grid: &Grid<'_>,
    settings: &ProfileSettings,
    feature: &FeatureOverlay,
    limits: &mut Limits,
    cancelled: &dyn Fn() -> bool,
) -> Result<Ribbon, String> {
    let lines: &[Vec<XY>] = match &feature.path {
        SourcePath::LineString(line) => std::slice::from_ref(line),
        SourcePath::MultiLineString(lines) => lines,
        _ => return Err("Choose a line feature.".into()),
    };
    let c = feature.color;
    if feature.height != SceneHeight::Ground || c.a == 0 {
        return Err("Choose a visible route on the ground.".into());
    }
    // glTF factors are linear. Alpha is straight, never gamma-corrected.
    let mut color = linear_premultiplied([c.r, c.g, c.b, 255].map(|v| f64::from(v) / 255.));
    color[3] = f64::from(c.a) / 255.;
    let mut ribbon = Ribbon {
        points: Vec::new(),
        indices: Vec::new(),
        color,
    };
    let local = |p: XY| {
        [
            (p[0] - grid.west) / grid.step,
            (grid.north - p[1]) / grid.step,
        ]
    };
    for line in lines {
        check(cancelled)?;
        if line.len() < 2
            || line
                .iter()
                .copied()
                .flat_map(local)
                .any(|v| !v.is_finite() || v.abs() > 1e12)
        {
            return Err("Invalid or unresolvable route coordinates.".into());
        }
        for (i, pair) in line.windows(2).enumerate() {
            limits.visit(cancelled)?;
            let (a, b) = (local(pair[0]), local(pair[1]));
            let Some(n) = normal(a, b) else { continue };
            let before = i.checked_sub(1).and_then(|j| normal(local(line[j]), a));
            let after = line.get(i + 2).and_then(|&p| normal(b, local(p)));
            let [l0, r0] = ends(a, n, before);
            let [l1, r1] = ends(b, n, after);
            for strip in [[l0, l1, r1], [l0, r1, r0]] {
                ribbon.drape(&strip, grid, settings, limits, cancelled)?;
            }
        }
    }
    if ribbon.indices.is_empty() {
        return Err("No route segment lies on valid terrain in this clip.".into());
    }
    Ok(ribbon)
}

fn span(poly: &[XY], axis: usize, count: u32) -> std::ops::Range<u32> {
    let values = poly.iter().map(|p| p[axis]);
    let low = values.clone().fold(f64::INFINITY, f64::min).floor() as u32;
    let high = values.fold(f64::NEG_INFINITY, f64::max).ceil() as u32;
    low..high.min(count - 1)
}

impl Ribbon {
    fn drape(
        &mut self,
        strip: &[XY],
        grid: &Grid<'_>,
        settings: &ProfileSettings,
        limits: &mut Limits,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        // Scan narrow row spans even for a diagonal crossing the full map.
        for row in span(strip, 1, grid.height) {
            limits.visit(cancelled)?;
            let y = f64::from(row);
            let band = cut(&cut(strip, |p| p[1] - y), |p| y + 1. - p[1]);
            for col in span(&band, 0, grid.width) {
                limits.visit(cancelled)?;
                let x = f64::from(col);
                let i = (row * grid.width + col) as usize;
                let j = i + grid.width as usize;
                let [Some(a), Some(b), Some(c), Some(d)] =
                    [i, i + 1, j, j + 1].map(|k| grid.heights[k].map(f64::from))
                else {
                    continue;
                };
                let cell = cut(&cut(&band, |p| p[0] - x), |p| x + 1. - p[0]);
                for (sign, dx, dz) in [(1., b - a, d - b), (-1., d - c, c - a)] {
                    let face = cut(&cell, |p| sign * ((p[0] - x) - (p[1] - y)));
                    if face.len() < 3 {
                        continue;
                    }
                    let k = settings.height_factor;
                    let norm = [-dx * k, grid.step, -dz * k];
                    let len = norm[0].hypot(norm[1]).hypot(norm[2]);
                    let [nx, ny, nz] = norm.map(|v| (v / len) as f32);
                    let point = |[u, v]: XY| {
                        let h = a + (u - x) * dx + (v - y) * dz;
                        [
                            ((u - f64::from(grid.width - 1) * 0.5) * grid.step) as f32,
                            ((h - settings.pivot_m) * k) as f32,
                            ((v - f64::from(grid.height - 1) * 0.5) * grid.step) as f32,
                            nx,
                            ny,
                            nz,
                        ]
                    };
                    let first = point(face[0]);
                    for pair in face[1..].windows(2) {
                        self.triangle([first, point(pair[0]), point(pair[1])], limits)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn triangle(&mut self, mut points: [[f32; 6]; 3], limits: &mut Limits) -> Result<(), String> {
        if points.iter().flatten().any(|v| !v.is_finite()) {
            return Err("Unrepresentable route vertex.".into());
        }
        let [a, b, c] = points.map(|p| [f64::from(p[0]), f64::from(p[2])]);
        let area = (b[1] - a[1]) * (c[0] - a[0]) - (c[1] - a[1]) * (b[0] - a[0]);
        // Shared boundaries can reduce a clipped polygon to a line.
        if area == 0. {
            return Ok(());
        }
        if area < 0. {
            points.swap(1, 2);
        }
        limits.triangles = limits
            .triangles
            .checked_sub(1)
            .ok_or("Increase the triangle limit to include routes.")?;
        limits.bytes = limits.bytes.checked_sub(3 * 24 + 12).ok_or(LIMIT)?;
        let first = self.points.len() as u32;
        self.points.extend_from_slice(&points);
        self.indices.extend([first, first + 1, first + 2]);
        Ok(())
    }
}
