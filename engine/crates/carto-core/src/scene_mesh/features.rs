//! Planar objects resolved against the exact northwest–southeast triangle
//! split used by the draft. No screen or depth data becomes a durable key.
use super::{ResolvedSurface, SurfaceGrid, Vertex};
use crate::{Bbox, Color, feature_override::SourcePath, scene_feature::SceneHeight};

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct FeatureOverlay {
    pub feature_id: uuid::Uuid,
    /// Line dash lengths in page points from the resolved scene stroke.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dash_pt: Option<Vec<f64>>,
    pub path: SourcePath,
    pub height: SceneHeight,
    pub color: Color,
}

fn blend(dst: &mut [u8], src: Color) {
    let alpha = u32::from(src.a);
    let back = u32::from(dst[3]) * (255 - alpha);
    let total = 255 * alpha + back;
    if total == 0 {
        return;
    }
    for (d, s) in dst.iter_mut().zip([src.r, src.g, src.b]) {
        *d = ((u32::from(s) * 255 * alpha + u32::from(*d) * back + total / 2) / total) as u8;
    }
    dst[3] = ((total + 127) / 255) as u8;
}

/// Interpolate an attribute on the displayed NW–SE split. Coordinates are
/// fractions east and south within an already validated, complete cell.
pub fn interpolate_cell([nw, ne, sw, se]: [f64; 4], a: f64, b: f64) -> f64 {
    if a >= b {
        nw * (1. - a) + ne * (a - b) + se * b
    } else {
        nw * (1. - b) + sw * (b - a) + se * a
    }
}

impl SurfaceGrid<'_> {
    /// Terrain-relative heights interpolate the same primitive that wins a
    /// pick. Absolute heights can span a void but never escape the grid.
    pub fn feature_height(&self, [east, north]: [f64; 2], mode: SceneHeight) -> Option<f64> {
        if self.width < 2 || self.height < 2 || self.step_m <= 0. {
            return None;
        }
        let u = (east - self.west_m) / self.step_m;
        let v = (self.north_m - north) / self.step_m;
        if !(0.0..=f64::from(self.width - 1)).contains(&u)
            || !(0.0..=f64::from(self.height - 1)).contains(&v)
        {
            return None;
        }
        mode.validate().ok()?;
        if let SceneHeight::Absolute { metres } = mode {
            return Some(metres);
        }
        let x = (u as u32).min(self.width - 2);
        let y = (v as u32).min(self.height - 2);
        let [Some(nw), Some(ne), Some(sw), Some(se)] = self
            .cell(y, x)
            .map(|i| self.elevations_m.get(i).copied().flatten().map(f64::from))
        else {
            return None;
        };
        let (a, b) = (u - f64::from(x), v - f64::from(y));
        let ground = interpolate_cell([nw, ne, sw, se], a, b);
        let offset = if let SceneHeight::Relative { metres } = mode {
            metres
        } else {
            0.
        };
        (ground + offset).is_finite().then_some(ground + offset)
    }

    /// Rasterize each polygon using even/odd scanline intersections across
    /// all rings, preserving islands. Colors never alter coverage or heights.
    pub fn drape_areas(
        &self,
        items: &[FeatureOverlay],
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        self.validate()?;
        self.validated_drape(items, cancel, 24_000_000)
    }

    pub(super) fn validated_drape(
        &self,
        items: &[FeatureOverlay],
        cancel: &dyn Fn() -> bool,
        edge_budget: usize,
    ) -> Result<Vec<u8>, String> {
        let mut rgba = self.rgba.to_vec();
        self.visit_areas(items, cancel, edge_budget, |i, item| {
            if self.elevations_m[i].is_some() {
                blend(&mut rgba[i * 4..][..4], item.color);
            }
        })?;
        Ok(rgba)
    }

    /// Use exactly the drape's centre-in-polygon convention, including holes.
    /// Retain samples over gaps so callers can report unknown area separately.
    pub fn area_mask(
        &self,
        item: &FeatureOverlay,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        self.validate()?;
        let mut mask = vec![0; self.elevations_m.len()];
        self.visit_areas(std::slice::from_ref(item), cancel, 24_000_000, |i, _| {
            mask[i] = 255
        })?;
        Ok(mask)
    }

    fn visit_areas(
        &self,
        items: &[FeatureOverlay],
        cancel: &dyn Fn() -> bool,
        mut remaining: usize,
        mut visit: impl FnMut(usize, &FeatureOverlay),
    ) -> Result<(), String> {
        let mut crossings = Vec::new();
        let mut fill_budget = 256 * 1024 * 1024_usize;
        for item in items {
            let polygons: &[Vec<Vec<[f64; 2]>>] = match &item.path {
                SourcePath::Polygon(rings) => std::slice::from_ref(rings),
                SourcePath::MultiPolygon(polys) => polys,
                _ => continue,
            };
            for rings in polygons {
                for y in 0..self.height {
                    if cancel() {
                        return Err("Scene preview cancelled.".into());
                    }
                    let north = self.north_m - f64::from(y) * self.step_m;
                    crossings.clear();
                    for ring in rings {
                        remaining = remaining
                            .checked_sub(ring.len())
                            .ok_or("Crop the scene to fewer polygon vertices.")?;
                        for segment in ring.windows(2) {
                            let [x1, y1] = segment[0];
                            let [x2, y2] = segment[1];
                            if (y1 > north) != (y2 > north) {
                                let east = x1 + (north - y1) * (x2 - x1) / (y2 - y1);
                                crossings.push(((east - self.west_m) / self.step_m).ceil() as u32);
                            }
                        }
                    }
                    crossings.sort_unstable();
                    for pair in crossings.chunks_exact(2) {
                        let span = pair[0]..pair[1].min(self.width);
                        fill_budget = fill_budget
                            .checked_sub(span.len())
                            .ok_or("Reduce the number of overlapping polygon fills.")?;
                        for x in span {
                            let i = (y * self.width + x) as usize;
                            visit(i, item);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

impl ResolvedSurface {
    /// Apply the same depth and coverage test to a complete preview or a
    /// guarded plate window. Coordinates are quantized on the global film.
    pub(super) fn plot(&mut self, vertex: Vertex, color: Color, ground: bool, r: i32) {
        let x = vertex.x.floor() as i32 - self.origin[0] as i32;
        let y = vertex.y.floor() as i32 - self.origin[1] as i32;
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let center = (y as u32 * self.width + x as u32) as usize;
        // Half-pixel rounding at an oblique angle should not bury a
        // ground symbol. Never paint a marker behind a nearer ridge.
        let tolerance = 1. / (self.projection.scale * self.projection.down);
        if vertex.depth > self.depth[center] + tolerance {
            return;
        }
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy > r * r {
                    continue;
                }
                let (px, py) = ((x + dx) as u32, (y + dy) as u32);
                if px >= self.width || py >= self.height {
                    continue;
                }
                let i = (py * self.width + px) as usize;
                if vertex.depth <= self.depth[i] + tolerance && (self.ids[i] != u32::MAX || !ground)
                {
                    blend(&mut self.rgba[i * 4..][..4], color);
                }
            }
        }
    }

    /// Densify routes at a half sample or half display pixel, whichever is
    /// smaller. No segment connects across unresolved heights. Do not change
    /// terrain picking, which always reports original, physical measurements.
    pub fn draw_features(
        &mut self,
        grid: SurfaceGrid<'_>,
        items: &[FeatureOverlay],
        crop: Option<Bbox>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let projection = self.projection;
        let camera = projection.camera;
        let mut budget = 500_000usize;
        for item in items {
            let mut plot = |p: [f64; 2], r: i32| -> Result<(), String> {
                budget = budget
                    .checked_sub(1)
                    .ok_or("Route exceeds preview sample limit. Shorten the route or zoom out.")?;
                if budget.is_multiple_of(1024) && cancel() {
                    return Err("Scene preview cancelled.".into());
                }
                // Absolute heights can span an elevation gap. Apply the view
                // crop separately to each marker and densified route sample.
                if crop.is_some_and(|bounds| !bounds.contains_point(p)) {
                    return Ok(());
                }
                let Some(z) = grid.feature_height(p, item.height) else {
                    return Ok(());
                };
                let vertex =
                    projection.project(p[0] - camera.target_e_m, p[1] - camera.target_n_m, z)?;
                self.plot(vertex, item.color, item.height == SceneHeight::Ground, r);
                Ok(())
            };
            let lines: &[Vec<[f64; 2]>] = match &item.path {
                SourcePath::Point(p) => {
                    plot(*p, 5)?;
                    continue;
                }
                SourcePath::MultiPoint(points) => {
                    for p in points {
                        plot(*p, 5)?;
                    }
                    continue;
                }
                SourcePath::LineString(line) => std::slice::from_ref(line),
                SourcePath::MultiLineString(lines) => lines,
                _ => continue,
            };
            for line in lines {
                for pair in line.windows(2) {
                    let [a, b] = pair[0];
                    let (dx, dy) = (pair[1][0] - a, pair[1][1] - b);
                    let steps = (2. * dx.hypot(dy) * projection.scale.max(1. / grid.step_m))
                        .ceil()
                        .max(1.) as usize;
                    for i in 0..=steps {
                        let t = i as f64 / steps as f64;
                        plot([a + dx * t, b + dy * t], 1)?;
                    }
                }
            }
        }
        Ok(())
    }
}
