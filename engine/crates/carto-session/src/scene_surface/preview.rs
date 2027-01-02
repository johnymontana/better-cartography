//! Off-lock mesh compilation and host-independent presentation.
use super::{SceneSurface, SurfaceTask, refinement::Refinement};
use crate::{JobId, JobRequest, Session, SessionError, Started, terrain_source::problem};
use carto_render::scene_mesh::{
    FocusPatch, SceneCamera, ScenePreview, SurfaceGrid, render_preview_features,
    render_refined_preview,
};
use carto_terrain::TerrainReadControl;
use std::borrow::Cow;

pub const PREVIEW_WIDTH: u32 = 960;
pub const PREVIEW_HEIGHT: u32 = 640;

#[derive(Clone, Copy, Debug)]
pub enum PreviewPose {
    Overhead,
    Tilted,
    Custom(SceneCamera),
    View(carto_core::scene_view::ScenePose),
}

pub struct SceneFrame {
    pub camera: SceneCamera,
    pub image: ScenePreview,
}

struct PreviewPlanes<'a> {
    values: Cow<'a, [Option<f32>]>,
    colors: Cow<'a, [u8]>,
    baked: bool,
}

impl SceneSurface {
    fn preview_planes(
        &self,
        origin: &Self,
        pose: PreviewPose,
    ) -> Result<PreviewPlanes<'_>, SessionError> {
        // Filter a private copy for a saved crop. No source samples, cached
        // pixels or other views are modified by a recall.
        let mut values = Cow::Borrowed(self.heights_m.as_slice());
        let mut colors = Cow::Borrowed(self.rgba.as_slice());
        if let PreviewPose::View(view) = pose {
            if let Some(bounds) = view.crop {
                if !bounds.is_valid() {
                    return Err(problem("/crop", "range", "Choose valid metre bounds."));
                }
                // Express both levels as native intervals from the same origin.
                // This gives a shared vertex exactly one crop decision.
                let x = f64::from(self.x - origin.x);
                let y = f64::from(self.y - origin.y);
                let stride = f64::from(self.stride);
                for (i, z) in values.to_mut().iter_mut().enumerate() {
                    let col = x + stride * (i % self.width as usize) as f64;
                    let row = y + stride * (i / self.width as usize) as f64;
                    let e = origin.easting_m + self.resolution_m * col;
                    let n = origin.northing_m - self.resolution_m * row;
                    if !bounds.contains_point([e, n]) {
                        *z = None;
                    }
                }
            }
            if !view.show_colors {
                for (p, z) in colors.to_mut().chunks_exact_mut(4).zip(values.iter()) {
                    p.copy_from_slice(if z.is_some() {
                        &[172, 172, 172, 255]
                    } else {
                        &[0; 4]
                    });
                }
            }
        }
        Ok(PreviewPlanes {
            values,
            colors,
            baked: self.textures.is_some()
                && !matches!(pose, PreviewPose::View(view) if !view.show_colors),
        })
    }

    fn preview_grid<'a>(&self, planes: &'a PreviewPlanes<'_>) -> SurfaceGrid<'a> {
        SurfaceGrid {
            baked: planes.baked,
            width: self.width,
            height: self.height,
            west_m: self.easting_m,
            north_m: self.northing_m,
            step_m: self.resolution_m * f64::from(self.stride),
            elevations_m: &planes.values,
            rgba: &planes.colors,
        }
    }

    pub fn preview(
        &self,
        pose: PreviewPose,
        control: &TerrainReadControl,
    ) -> Result<SceneFrame, SessionError> {
        self.render(pose, None, PREVIEW_WIDTH, PREVIEW_HEIGHT, control)
    }

    /// Bounded HD preview for testing the interactive viewport budget.
    pub fn preview_hd(
        &self,
        pose: PreviewPose,
        control: &TerrainReadControl,
    ) -> Result<SceneFrame, SessionError> {
        self.render(pose, None, 1920, 1080, control)
    }

    /// Uniform preview at a caller-chosen size, for Terrain Frame camera
    /// comparison and page preview. Never substitutes a native focus patch.
    pub(crate) fn preview_at(
        &self,
        pose: PreviewPose,
        width: u32,
        height: u32,
        control: &TerrainReadControl,
    ) -> Result<SceneFrame, SessionError> {
        self.render(pose, None, width, height, control)
    }

    /// Recompute the plan before using a cached native read. A late read
    /// cannot be substituted for another document, pose or terrain revision.
    pub fn preview_refined(
        &self,
        detail: &Self,
        pose: PreviewPose,
        control: &TerrainReadControl,
    ) -> Result<SceneFrame, SessionError> {
        control.check_cancelled()?;
        match self.checked_refinement(detail, pose)? {
            Refinement::Whole(_) => detail.preview(pose, control),
            Refinement::Focus { start, .. } => self.render(
                pose,
                Some((detail, start)),
                PREVIEW_WIDTH,
                PREVIEW_HEIGHT,
                control,
            ),
        }
    }

    fn render(
        &self,
        pose: PreviewPose,
        focus: Option<(&Self, [u32; 2])>,
        width: u32,
        height: u32,
        control: &TerrainReadControl,
    ) -> Result<SceneFrame, SessionError> {
        control.check_cancelled()?;
        let planes = self.preview_planes(self, pose)?;
        let grid = self.preview_grid(&planes);
        let camera = match pose {
            PreviewPose::Custom(camera)
            | PreviewPose::View(carto_core::scene_view::ScenePose { camera, .. }) => {
                camera
                    .validate()
                    .map_err(|e| problem("/camera", "range", e))?;
                camera
            }
            _ => grid
                .fit_camera(
                    width,
                    height,
                    if matches!(pose, PreviewPose::Tilted) {
                        25.
                    } else {
                        90.
                    },
                )
                .map_err(|e| problem("/scene_id", "coverage", e))?,
        };
        let cancelled = || control.check_cancelled().is_err();
        let image = if let Some((detail, start)) = focus {
            let fine = detail.preview_planes(self, pose)?;
            let patch = FocusPatch {
                grid: detail.preview_grid(&fine),
                start,
                stride: self.stride,
            };
            render_refined_preview(grid, patch, camera, width, height, cancelled)
        } else {
            let crop = match pose {
                PreviewPose::View(view) => view.crop,
                _ => None,
            };
            render_preview_features(grid, camera, width, height, &self.features, crop, cancelled)
        };
        control.check_cancelled()?;
        Ok(SceneFrame {
            camera,
            image: image?,
        })
    }
}

impl Session {
    /// For callers with an exclusive session, including the CLI. Studio uses
    /// an immutable read directly so repeated views never acquire the lock.
    pub fn preview_terrain_scene(
        &self,
        scene_id: &str,
        pose: PreviewPose,
        revision: u64,
    ) -> Result<SceneFrame, SessionError> {
        Ok(self
            .preview_scene_job(scene_id, pose, revision, JobRequest::default())?
            .into_new()?
            .1)
    }

    pub(crate) fn preview_scene_job(
        &self,
        scene_id: &str,
        pose: PreviewPose,
        revision: u64,
        request: JobRequest,
    ) -> Result<Started<(JobId, SceneFrame)>, SessionError> {
        let control = TerrainReadControl::new(256 * 1024 * 1024)?;
        self.check_revision(Some(revision))?;
        let scene = crate::scene_view::target(&self.project, scene_id)?;
        let grid = &scene.surface.grid;
        let (w, stride) = super::lattice(grid, scene.crop, None)?;
        let center = grid
            .center(i64::from(w.x), i64::from(w.y))
            .map_err(|e| problem("/window", "range", e.to_string()))?;
        let (detail, focus) = match super::refinement::plan(
            pose,
            w,
            stride,
            center,
            grid.resolution_m,
            super::has_features(scene),
        ) {
            Some(Refinement::Whole(window)) => (Some(window), None),
            Some(Refinement::Focus { window, .. }) => (None, Some(window)),
            None => (None, None),
        };
        let snapshot = match self.capture_scene_surface(
            scene_id,
            detail,
            revision,
            control.clone(),
            request,
            SurfaceTask::Preview { focus },
        )? {
            Started::Existing(record) => return Ok(Started::Existing(record)),
            Started::New(s) => s,
        };
        let job_id = snapshot.job_id().clone();
        let (prepared, focus) = snapshot.prepare_windows(None)?;
        prepared.job.progress("preview", 0, None);
        let rendered = if let Some(detail) = focus {
            prepared.result.preview_refined(&detail, pose, &control)
        } else {
            prepared.result.preview(pose, &control)
        };
        let frame = match rendered {
            Ok(frame) => frame,
            Err(error) => return prepared.job.finish(Err(error), Vec::new(), None),
        };
        self.finish_scene_surface(prepared)?;
        Ok(Started::New((job_id, frame)))
    }
}
