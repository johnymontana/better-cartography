//! A settled view reads at most one native lattice in addition to the overview.
//! Replace the entire view only when its footprint is known. In a close oblique
//! view the target selects a patch, never a bound on visible elevations.
use super::{
    LIMIT, SceneSurface, SceneWindow,
    preview::{PREVIEW_HEIGHT, PREVIEW_WIDTH, PreviewPose},
};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(super) enum Refinement {
    Whole(SceneWindow),
    Focus {
        window: SceneWindow,
        start: [u32; 2],
    },
}

impl Refinement {
    fn window(self) -> SceneWindow {
        match self {
            Self::Whole(window) | Self::Focus { window, .. } => window,
        }
    }
}

pub(super) fn plan(
    pose: PreviewPose,
    overview: SceneWindow,
    stride: u32,
    center: [f64; 2],
    resolution: f64,
    has_features: bool,
) -> Option<Refinement> {
    if let Some(window) = detail_window(pose, overview, stride, center, resolution) {
        return Some(Refinement::Whole(window));
    }
    // Drape and depth tests interpolate a single uniform triangle lattice.
    // Keep complete coverage until overlays can also use the patch seams.
    if has_features {
        return None;
    }
    let camera = match pose {
        PreviewPose::Custom(camera) => camera,
        PreviewPose::View(view) => {
            if let Some(b) = view.crop
                && (!b.is_valid()
                    || !(b.min_x..=b.max_x).contains(&view.camera.target_e_m)
                    || !(b.min_y..=b.max_y).contains(&view.camera.target_n_m))
            {
                return None;
            }
            view.camera
        }
        _ => return None,
    };
    camera.validate().ok()?;
    if stride <= 1 || camera.depression_deg == 90. || !resolution.is_finite() || resolution <= 0. {
        return None;
    }
    // Reserve a coarse cell on either side for the shared edge transition.
    // Refine only once the focus can cover a substantial part of the film.
    let capacity = (LIMIT - 1) / stride;
    if capacity < 3 || camera.width_m > 2. * f64::from((capacity - 2) * stride) * resolution {
        return None;
    }
    let axis = |distance: f64, count: u32, offset: u32| {
        let last = count.checked_sub(1)?;
        let span = capacity.min(last);
        let target = distance / (resolution * f64::from(stride));
        if span < 3 || !(0.0..=f64::from(last)).contains(&target) {
            return None;
        }
        // Snap small pans to the same read. Always start and end on overview
        // samples, including when the scene crop starts at a nonzero phase.
        let block = f64::from((32 / stride).max(1));
        let start = (((target - f64::from(span) * 0.5) / block).round() * block)
            .clamp(0., f64::from(last - span)) as u32;
        let first = offset.checked_add(start.checked_mul(stride)?)?;
        first.checked_add(span * stride)?;
        Some((first, span * stride + 1, start))
    };
    let (x, width, col) = axis(camera.target_e_m - center[0], overview.width, overview.x)?;
    let (y, height, row) = axis(center[1] - camera.target_n_m, overview.height, overview.y)?;
    Some(Refinement::Focus {
        window: SceneWindow {
            x,
            y,
            width,
            height,
        },
        start: [col, row],
    })
}

fn detail_window(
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
        self.refinement_plan(pose).map(Refinement::window)
    }

    pub(super) fn refinement_plan(&self, pose: PreviewPose) -> Option<Refinement> {
        plan(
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
            !self.features.is_empty(),
        )
    }

    pub(super) fn checked_refinement(
        &self,
        detail: &Self,
        pose: PreviewPose,
    ) -> Result<Refinement, crate::SessionError> {
        let stale = || {
            crate::terrain_source::problem(
                "/window",
                "source_changed",
                "The detail belongs to a different view or terrain read. Refresh the scene.",
            )
        };
        let plan = self.refinement_plan(pose).ok_or_else(stale)?;
        let window = plan.window();
        // Mask fingerprints include the sampling grid, so compare the
        // logical data epoch rather than hashes across different resolutions.
        if self.incarnation_id != detail.incarnation_id
            || self.scene_id != detail.scene_id
            || self.revision != detail.revision
            || self.generation != detail.generation
            || self.data != detail.data
            || self.feature_version != detail.feature_version
            || self.features != detail.features
            || self.grid_crs != detail.grid_crs
            || self.datum != detail.datum
            || self.resolution_m != detail.resolution_m
            || self.textures.is_some() != detail.textures.is_some()
            || detail.stride != 1
            || (detail.x, detail.y, detail.width, detail.height)
                != (window.x, window.y, window.width, window.height)
        {
            return Err(stale());
        }
        Ok(plan)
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
    fn only_a_known_footprint_can_replace_the_whole_overview() {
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

    #[test]
    fn oblique_focus_is_bounded_aligned_and_stable_under_small_pans() {
        let overview = SceneWindow {
            x: 5,
            y: 11,
            width: 173,
            height: 127,
        };
        let camera = SceneCamera {
            target_e_m: 1516.,
            target_n_m: 3622.,
            target_h_m: 100.,
            heading_deg: 40.,
            depression_deg: 25.,
            width_m: 200.,
            pivot_m: 0.,
            exaggeration: 2.,
        };
        let choose = |pose, stride| plan(pose, overview, stride, [1000., 4000.], 1., false);
        let selected = choose(PreviewPose::Custom(camera), 6);
        let Some(Refinement::Focus { window, start }) = selected else {
            panic!("Expected an aligned patch");
        };
        assert_eq!(window.width, 253);
        assert_eq!(window.height, 253);
        assert_eq!(window.x, overview.x + start[0] * 6);
        assert_eq!(window.y, overview.y + start[1] * 6);
        assert_eq!(
            choose(
                PreviewPose::Custom(SceneCamera {
                    target_e_m: 1517.,
                    ..camera
                }),
                6
            ),
            selected
        );
        assert_eq!(choose(PreviewPose::Custom(camera), 86), None);
        assert_eq!(
            choose(
                PreviewPose::Custom(SceneCamera {
                    width_m: 2000.,
                    ..camera
                }),
                6
            ),
            None
        );
        let clipped = PreviewPose::View(carto_core::scene_view::ScenePose {
            camera,
            crop: Some(carto_core::Bbox::new(1500., 3600., 1560., 3650.)),
            show_colors: true,
        });
        assert!(matches!(choose(clipped, 6), Some(Refinement::Whole(_))));
    }
}
