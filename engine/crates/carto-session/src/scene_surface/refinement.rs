//! A settled view can replace its overview with one verified fine lattice.
//! No independently projected tiles, transition triangles or interpolated
//! elevations. The two-cell halo includes all triangles incident to each
//! visible vertex so normals and tint agree when a window moves.
use super::{
    LIMIT, SceneSurface, SceneWindow,
    preview::{PREVIEW_HEIGHT, PREVIEW_WIDTH, PreviewPose},
};

pub(super) fn detail_window(
    pose: PreviewPose,
    overview: SceneWindow,
    stride: u32,
    center: [f64; 2],
    resolution: f64,
) -> Option<SceneWindow> {
    if stride <= 1 || !resolution.is_finite() || resolution <= 0. {
        return None;
    }
    let (camera, crop) = match pose {
        PreviewPose::Custom(camera) => (camera, None),
        PreviewPose::View(view) => (view.camera, view.crop),
        _ => return None,
    };
    camera.validate().ok()?;
    let (mut left, mut bottom, mut right, mut top) = if let Some(b) = crop {
        if !b.is_valid() {
            return None;
        }
        (b.min_x, b.min_y, b.max_x, b.max_y)
    } else {
        (
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::INFINITY,
        )
    };
    // A tilted view can see peaks outside a target-plane intersection.
    // Without certified height extrema, only an explicit crop can bound it.
    if camera.depression_deg == 90. {
        let (s, c) = camera.heading_deg.to_radians().sin_cos();
        let x = camera.width_m * 0.5;
        let y = x * f64::from(PREVIEW_HEIGHT) / f64::from(PREVIEW_WIDTH);
        let dx = x * c.abs() + y * s.abs();
        let dy = x * s.abs() + y * c.abs();
        left = left.max(camera.target_e_m - dx);
        right = right.min(camera.target_e_m + dx);
        bottom = bottom.max(camera.target_n_m - dy);
        top = top.min(camera.target_n_m + dy);
    }
    let span = |low: f64, high: f64, samples: u32| {
        let last = samples.checked_sub(1)?.checked_mul(stride)?;
        let a = (low / resolution).floor() - 2.;
        let b = (high / resolution).ceil() + 2.;
        if low >= high || a < 0. || b > f64::from(last) || b - a >= f64::from(LIMIT) {
            return None;
        }
        // Snap outwards to common blocks when the extra samples fit.
        let (a, b) = (a as u32, b as u32);
        let start = a / 32 * 32;
        let end = b.saturating_add(31).min(last) / 32 * 32;
        let (a, b) = if end >= b && end - start < LIMIT {
            (start, end)
        } else {
            (a, b)
        };
        Some((a, b - a + 1))
    };
    let (x, width) = span(left - center[0], right - center[0], overview.width)?;
    let (y, height) = span(center[1] - top, center[1] - bottom, overview.height)?;
    Some(SceneWindow {
        x: overview.x.checked_add(x)?,
        y: overview.y.checked_add(y)?,
        width,
        height,
    })
}

impl SceneSurface {
    pub fn refinement_window(&self, pose: PreviewPose) -> Option<SceneWindow> {
        detail_window(
            pose,
            SceneWindow {
                x: self.x,
                y: self.y,
                width: self.width,
                height: self.height,
            },
            self.stride,
            [self.easting_m, self.northing_m],
            self.resolution_m,
        )
    }
}

impl super::PreparedSceneSurface {
    /// Snapshot memory is released at publication. The verified surface
    /// retained by Studio separately owns its process-wide grant (including
    /// optional appearance) until the final UniFFI handle drops.
    pub fn reserve_cache(
        self,
    ) -> Result<(Self, carto_terrain::TerrainMemoryReservation), crate::SessionError> {
        let grid = &self.result;
        match super::SceneSurface::cache_grant([grid.width, grid.height], grid.features.iter()) {
            Ok(retained) => Ok((self, retained)),
            Err(error) => self.job.finish(Err(error), Vec::new(), None),
        }
    }
}

impl super::SceneSurface {
    pub(crate) fn cache_grant<'a>(
        [width, height]: [u32; 2],
        features: impl Iterator<Item = &'a carto_core::scene_mesh::features::FeatureOverlay>,
    ) -> Result<carto_terrain::TerrainMemoryReservation, crate::SessionError> {
        // Allow for multipart paths, rings and vector capacity, in addition
        // to the surface and texture passes.
        let paths: u64 = features
            .map(|item| 256 + 128 * item.path.vertex_count() as u64)
            .sum();
        let bytes = u64::from(width) * u64::from(height) * 25 + paths;
        let budget = carto_terrain::process_terrain_budget()?;
        Ok(budget
            .control()
            .with_resource_context(carto_terrain::NativeResourceContext::preview())
            .reserve_bytes(bytes)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_render::scene_mesh::SceneCamera;
    #[test]
    fn rotating_swaps_bounds_and_uncertainty_keeps_the_overview() {
        let camera = SceneCamera {
            target_e_m: 1512.,
            target_n_m: 3488.,
            target_h_m: 1.,
            heading_deg: 0.,
            depression_deg: 90.,
            width_m: 180.,
            pivot_m: 0.,
            exaggeration: 1.,
        };
        let choose = |camera| {
            detail_window(
                PreviewPose::Custom(camera),
                SceneWindow {
                    x: 4,
                    y: 8,
                    width: 257,
                    height: 257,
                },
                4,
                [1000., 4000.],
                1.,
            )
        };
        let w = choose(camera).unwrap();
        assert_eq!((w.x, w.y, w.width, w.height), (420, 456, 193, 129));
        let rotated = choose(SceneCamera {
            heading_deg: 90.,
            ..camera
        })
        .unwrap();
        assert_eq!((rotated.width, rotated.height), (129, 193));
        assert_eq!(
            choose(SceneCamera {
                target_e_m: 1513.,
                ..camera
            }),
            Some(w)
        );
        assert_eq!(
            choose(SceneCamera {
                width_m: 300.,
                ..camera
            }),
            None
        );
        assert_eq!(
            choose(SceneCamera {
                depression_deg: 45.,
                ..camera
            }),
            None
        );
        assert_eq!(
            choose(SceneCamera {
                target_e_m: 1001.,
                ..camera
            }),
            None
        );
    }
}
