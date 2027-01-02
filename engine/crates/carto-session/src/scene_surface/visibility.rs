//! Exact point visibility on the prepared page mesh. Samples and masks
//! are in projected grid metres. Clip and projection use the page's actual
//! preview film before any rotation or page translation.
use super::{SceneSurface, SessionError, TerrainReadControl, problem};
use carto_core::{
    scene_mesh::{
        Projection, SurfaceGrid,
        features::{FeatureOverlay, interpolate_cell},
    },
    scene_view::ScenePose,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Clear,
    Occluded,
    Outside,
    Unknown,
    Borderline,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct VisibilitySample {
    pub status: Visibility,
    /// Continuous coordinates, first pixel centre (0.5, 0.5), y down.
    pub frame_px: Option<[f64; 2]>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisibilityCounts {
    pub clear: u32,
    pub occluded: u32,
    pub outside: u32,
    pub unknown: u32,
    pub borderline: u32,
}

impl VisibilityCounts {
    fn add(&mut self, status: Visibility) {
        match status {
            Visibility::Clear => self.clear += 1,
            Visibility::Occluded => self.occluded += 1,
            Visibility::Outside => self.outside += 1,
            Visibility::Unknown => self.unknown += 1,
            Visibility::Borderline => self.borderline += 1,
        }
    }
}

pub(crate) fn classify(
    surface: &SceneSurface,
    pose: ScenePose,
    frame_px: [f64; 2],
    points: &[[f64; 2]],
    control: &TerrainReadControl,
) -> Result<Vec<VisibilitySample>, SessionError> {
    control.check_cancelled()?;
    if points.len() > 1024 {
        return Err(problem(
            "/features",
            "limit",
            "Compare at most 1024 anchors at once.",
        ));
    }
    let view = View::new(surface, pose, frame_px)?;
    let mut out = Vec::with_capacity(points.len());
    for &[east, north] in points {
        control.check_cancelled()?;
        let u = (east - surface.easting_m) / view.step;
        let v = (surface.northing_m - north) / view.step;
        out.push(view.sample(u, v, None)?);
    }
    control.check_cancelled()?;
    Ok(out)
}

/// All registered water, independent of any selected features.
pub(crate) fn water_samples(
    surface: &SceneSurface,
    pose: ScenePose,
    frame_px: [f64; 2],
    control: &TerrainReadControl,
) -> Result<VisibilityCounts, SessionError> {
    control.check_cancelled()?;
    let Some(t) = surface
        .textures
        .as_ref()
        .filter(|t| t.water_fingerprint.is_some())
    else {
        return Ok(VisibilityCounts::default());
    };
    View::new(surface, pose, frame_px)?.area(&t.water_mask, control)
}

/// The selected polygon's centre-in-area mask, independent of water.
pub(crate) fn polygon_samples(
    surface: &SceneSurface,
    pose: ScenePose,
    frame_px: [f64; 2],
    feature: &FeatureOverlay,
    control: &TerrainReadControl,
) -> Result<VisibilityCounts, SessionError> {
    control.check_cancelled()?;
    let view = View::new(surface, pose, frame_px)?;
    let grid = SurfaceGrid {
        width: surface.width,
        height: surface.height,
        west_m: surface.easting_m,
        north_m: surface.northing_m,
        step_m: view.step,
        elevations_m: &surface.heights_m,
        rgba: &surface.rgba,
        baked: true,
    };
    // The mask is one byte per cell. Scan conversion reuses a single
    // growable row of u32 crossings, bounded by the source vertex count.
    feature.path.validate().map_err(SessionError::Other)?;
    let crossings = feature.path.vertex_count().next_power_of_two().max(4) * size_of::<u32>();
    let _reservation = control.reserve_bytes((surface.heights_m.len() + crossings) as u64)?;
    let mask = grid.area_mask(feature, &|| control.check_cancelled().is_err());
    control.check_cancelled()?;
    view.area(&mask.map_err(SessionError::Other)?, control)
}

pub(super) struct View<'a> {
    s: &'a SceneSurface,
    pose: ScenePose,
    pub(super) projection: Projection,
    film: [f64; 2],
    pub(super) step: f64,
    /// Inclusive limits of displayed sample centres, in cell units.
    pub(super) bounds: [f64; 4],
    /// Unit horizontal direction towards the eye in east/south grid axes.
    ray: [f64; 2],
    /// Projected up metres per forward cell and per physical height metre.
    forward: f64,
    vertical: f64,
}

impl<'a> View<'a> {
    pub(super) fn new(
        s: &'a SceneSurface,
        pose: ScenePose,
        film: [f64; 2],
    ) -> Result<Self, SessionError> {
        // The live page uses <=257 per side. A larger cardinal study grid
        // is also supported for direct comparison to the pinned experiment.
        let step = s.resolution_m * f64::from(s.stride);
        if !(2..=2048).contains(&s.width)
            || !(2..=2048).contains(&s.height)
            || s.heights_m.len() != (s.width * s.height) as usize
            || s.rgba.len() != 4 * s.heights_m.len()
            || ![step, s.easting_m, s.northing_m]
                .iter()
                .all(|m| m.is_finite())
            || step <= 0.
            || !(step * 2048.).is_finite()
            || pose.crop.is_some_and(|b| !b.is_valid())
        {
            return Err(problem(
                "/scene_id",
                "coverage",
                "Use a registered terrain grid and valid crop.",
            ));
        }
        let camera = pose.camera;
        let projection = Projection::for_film(camera, film).map_err(SessionError::Other)?;
        let mut bounds = [0., 0., f64::from(s.width - 1), f64::from(s.height - 1)];
        if let Some(b) = pose.crop {
            // Match preview_at: crop raw sample centres before building cells.
            let mut xs = (0..s.width)
                .filter(|&i| (b.min_x..=b.max_x).contains(&(s.easting_m + f64::from(i) * step)));
            let mut ys = (0..s.height)
                .filter(|&i| (b.min_y..=b.max_y).contains(&(s.northing_m - f64::from(i) * step)));
            bounds = [
                xs.clone().next(),
                ys.clone().next(),
                xs.next_back(),
                ys.next_back(),
            ]
            .map(|n| n.map_or(-1., f64::from));
        }
        let ray = match camera.heading_deg {
            0. => [0., 1.],
            90. => [-1., 0.],
            180. => [0., -1.],
            270. => [1., 0.],
            a => {
                let (s, c) = a.to_radians().sin_cos();
                [-s, c]
            }
        };
        let (sin, cos) = if camera.depression_deg == 90. {
            (1., 0.)
        } else {
            camera.depression_deg.to_radians().sin_cos()
        };
        Ok(Self {
            s,
            pose,
            projection,
            film,
            step,
            bounds,
            ray,
            forward: step * sin,
            vertical: cos * camera.exaggeration,
        })
    }

    // Requiring four valid corners, even on a diagonal, is intentional:
    // the renderer omits both half-cells when any vertex is missing.
    pub(super) fn cell(&self, x: f64, y: f64) -> Option<([usize; 4], [f64; 4])> {
        let nw = y as usize * self.s.width as usize + x as usize;
        let sw = nw + self.s.width as usize;
        let ids = [nw, nw + 1, sw, sw + 1];
        let [Some(a), Some(b), Some(c), Some(d)] =
            ids.map(|i| self.s.heights_m[i].filter(|v| v.is_finite()))
        else {
            return None;
        };
        Some((ids, [a, b, c, d].map(f64::from)))
    }

    pub(super) fn sample(
        &self,
        u: f64,
        v: f64,
        skyline: Option<Visibility>,
    ) -> Result<VisibilitySample, SessionError> {
        use Visibility::*;
        let [left, top, right, bottom] = self.bounds;
        let unplaced = |status| {
            Ok(VisibilitySample {
                status,
                frame_px: None,
            })
        };
        if !u.is_finite() || !v.is_finite() {
            return unplaced(Unknown);
        }
        if left >= right || top >= bottom || u < left || u > right || v < top || v > bottom {
            return unplaced(Outside);
        }
        // Match SurfaceGrid::feature_height. The preview erases heights
        // outside the crop without resizing the grid. Only the true grid
        // boundary reuses the last cell to the west or north.
        let x = u.floor().min(f64::from(self.s.width - 2));
        let y = v.floor().min(f64::from(self.s.height - 2));
        if x >= right || y >= bottom {
            return unplaced(Unknown);
        }
        let Some((ids, heights)) = self.cell(x, y) else {
            return unplaced(Unknown);
        };
        let z = interpolate_cell(heights, u - x, v - y);
        let alpha = if self.pose.show_colors {
            interpolate_cell(ids.map(|i| f64::from(self.s.rgba[4 * i + 3])), u - x, v - y)
        } else {
            255.
        };
        let [px, py, _] = self
            .projection
            .frame_point([
                self.s.easting_m + u * self.step,
                self.s.northing_m - v * self.step,
                z,
            ])
            .map_err(SessionError::Other)?;
        let [w, h] = self.film;
        let status = if !(0.0..w).contains(&px) || !(0.0..h).contains(&py) || alpha < 0.5 {
            Outside
        } else if alpha < 254.5 {
            Borderline
        } else if self.vertical == 0. {
            Clear
        } else {
            skyline.unwrap_or_else(|| self.trace(u, v, z))
        };
        Ok(VisibilitySample {
            status,
            frame_px: Some([px, py]),
        })
    }

    /// The vertical residual from the sightline is affine within a triangle.
    /// Walk *every* boundary x, y and x-y (the NW–SE diagonal). Between two
    /// successive crossings an opposite sign is an exact nearer intersection:
    /// advancing t cells toward the eye reduces depth by t*step/cos(pitch).
    /// No screen-space tap can miss a thin ridge or bridge a void here.
    fn trace(&self, u: f64, v: f64, z: f64) -> Visibility {
        use Visibility::*;
        let [left, top, right, bottom] = self.bounds;
        let [dx, dy] = self.ray;
        let exit = |a: f64, d: f64, lo: f64, hi: f64| {
            if d > 0. {
                (hi - a) / d
            } else if d < 0. {
                (lo - a) / d
            } else {
                f64::INFINITY
            }
        };
        let end = exit(u, dx, left, right).min(exit(v, dy, top, bottom));
        let mut edges = [
            Crossing::new(u, dx),
            Crossing::new(v, dy),
            Crossing::new(u - v, dx - dy),
        ];
        // Scale the ambiguity band down in the anchor's own cell, where
        // depth separation necessarily tends to zero at the anchor itself.
        let band = (0.25 * self.pose.camera.width_m / self.film[0]).min(0.25 * self.forward);
        let precision = self.vertical * z.abs().max(1.) * f64::from(f32::EPSILON)
            + 32. * f64::EPSILON * self.s.easting_m.abs().max(self.s.northing_m.abs());
        let (mut positive, mut negative, mut tie) = (false, false, false);
        let mut t = 0.;
        while t < end {
            let next = edges.iter().map(|edge| edge.next).fold(end, f64::min);
            let mid = (t + next) * 0.5;
            let x = (u + mid * dx).floor().clamp(left, right - 1.);
            let y = (v + mid * dy).floor().clamp(top, bottom - 1.);
            let Some((_, heights)) = self.cell(x, y) else {
                return Unknown;
            };
            let a = (u + next * dx - x).clamp(0., 1.);
            let b = (v + next * dy - y).clamp(0., 1.);
            let delta = (interpolate_cell(heights, a, b) - z) * self.vertical - next * self.forward;
            let eps = precision + band * next.min(1.);
            positive |= delta > eps;
            negative |= delta < -eps;
            tie |= delta.abs() <= eps;
            if positive && negative {
                return Occluded;
            }
            for edge in &mut edges {
                if edge.next == next {
                    edge.next += edge.spacing;
                }
            }
            t = next;
        }
        // A tangent ridge, or a back-facing cut with no resolved crossing,
        // goes to review. Never call either one clear.
        if positive || tie { Borderline } else { Clear }
    }

    fn area(
        &self,
        mask: &[u8],
        control: &TerrainReadControl,
    ) -> Result<VisibilityCounts, SessionError> {
        let (w, h) = (self.s.width as usize, self.s.height as usize);
        if mask.len() != w * h {
            return Err(problem(
                "/mask",
                "coverage",
                "Use a mask registered to this terrain.",
            ));
        }
        let mut counts = VisibilityCounts::default();
        let [dx, dy] = self.ray;
        if dx != 0. && dy != 0. {
            if w.max(h) > 257 {
                return Err(problem(
                    "/scene_id",
                    "limit",
                    "Use the displayed preview grid for oblique area estimates.",
                ));
            }
            for (i, &coverage) in mask.iter().enumerate() {
                if i.is_multiple_of(64) {
                    control.check_cancelled()?;
                }
                if coverage >= 128 {
                    counts.add(self.sample((i % w) as f64, (i / w) as f64, None)?.status);
                }
            }
        } else {
            // Cardinal views: a whole line shares a sightline profile.
            // Compare to its near-to-far envelope, just as reference.py does.
            // The high mark includes foreground peaks outside the film but
            // never a vertex removed by the geographic crop.
            let (lines, len) = if dy == 0. { (h, w) } else { (w, h) };
            let [left, top, right, bottom] = self.bounds;
            for line in 0..lines {
                control.check_cancelled()?;
                let mut high = f64::NEG_INFINITY;
                let mut gap = false;
                for d in 0..len {
                    let k = if dx + dy > 0. { len - 1 - d } else { d };
                    let (x, y) = if dy == 0. { (k, line) } else { (line, k) };
                    let i = y * w + x;
                    let (u, v) = (x as f64, y as f64);
                    if left >= right
                        || top >= bottom
                        || u < left
                        || u > right
                        || v < top
                        || v > bottom
                    {
                        if mask[i] >= 128 {
                            counts.add(Visibility::Outside);
                        }
                        continue;
                    }
                    let Some(z) = self.s.heights_m[i].filter(|v| v.is_finite()) else {
                        if mask[i] >= 128 {
                            counts.add(Visibility::Unknown);
                        }
                        gap = true;
                        continue;
                    };
                    // Check the edge back to the previous (nearer) sample
                    // in the same cell as trace(). Even two valid endpoints
                    // can be disconnected by a missing off-profile corner.
                    if !gap && high.is_finite() {
                        let x = (u + dx.min(0.)).min(right - 1.);
                        let y = (v + dy.min(0.)).min(bottom - 1.);
                        gap = self.cell(x, y).is_none();
                    }
                    let up = d as f64 * self.forward
                        + (f64::from(z) - self.pose.camera.target_h_m) * self.vertical;
                    if mask[i] >= 128 {
                        let margin = self.step * 1e-6;
                        let status = if gap {
                            Visibility::Unknown
                        } else if high - up > margin {
                            Visibility::Occluded
                        } else if high - up >= -margin {
                            Visibility::Borderline
                        } else {
                            Visibility::Clear
                        };
                        counts.add(self.sample(u, v, Some(status))?.status);
                    }
                    high = high.max(up);
                }
            }
        }
        control.check_cancelled()?;
        Ok(counts)
    }
}

/// Positive distances at which a ray coordinate crosses the integer lattice.
struct Crossing {
    next: f64,
    spacing: f64,
}

impl Crossing {
    fn new(origin: f64, direction: f64) -> Self {
        let next = if direction > 0. {
            (origin.floor() + 1. - origin) / direction
        } else if direction < 0. {
            (origin.ceil() - 1. - origin) / direction
        } else {
            f64::INFINITY
        };
        Self {
            next,
            spacing: direction.abs().recip(),
        }
    }
}

#[cfg(test)]
mod tests;
