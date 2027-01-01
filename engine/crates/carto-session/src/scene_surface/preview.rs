//! Off-lock mesh compilation and host-independent presentation.
use super::{SceneSurface, SurfaceTask};
use crate::{JobId, JobRequest, Session, SessionError, Started, terrain_source::problem};
use carto_render::scene_mesh::{SceneCamera, ScenePreview, SurfaceGrid, render_preview_features};
use carto_terrain::TerrainReadControl;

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

impl SceneSurface {
    pub fn preview(
        &self,
        pose: PreviewPose,
        control: &TerrainReadControl,
    ) -> Result<SceneFrame, SessionError> {
        self.preview_at(pose, PREVIEW_WIDTH, PREVIEW_HEIGHT, control)
    }

    /// Bounded HD preview for testing the interactive viewport budget.
    pub fn preview_hd(
        &self,
        pose: PreviewPose,
        control: &TerrainReadControl,
    ) -> Result<SceneFrame, SessionError> {
        self.preview_at(pose, 1920, 1080, control)
    }

    pub(crate) fn preview_at(
        &self,
        pose: PreviewPose,
        width: u32,
        height: u32,
        control: &TerrainReadControl,
    ) -> Result<SceneFrame, SessionError> {
        control.check_cancelled()?;
        // Filter a private copy for a saved crop. No source samples, cached
        // pixels or other views are modified by a recall.
        let mut values = std::borrow::Cow::Borrowed(self.heights_m.as_slice());
        let mut colors = std::borrow::Cow::Borrowed(self.rgba.as_slice());
        let crop = if let PreviewPose::View(view) = pose {
            if let Some(bounds) = view.crop {
                if !bounds.is_valid() {
                    return Err(problem("/crop", "range", "Choose valid metre bounds."));
                }
                let step = self.resolution_m * f64::from(self.stride);
                for (i, z) in values.to_mut().iter_mut().enumerate() {
                    let e = self.easting_m + step * (i % self.width as usize) as f64;
                    let n = self.northing_m - step * (i / self.width as usize) as f64;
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
            view.crop
        } else {
            None
        };
        let grid = SurfaceGrid {
            baked: self.textures.is_some()
                && !matches!(pose, PreviewPose::View(view) if !view.show_colors),
            width: self.width,
            height: self.height,
            west_m: self.easting_m,
            north_m: self.northing_m,
            step_m: self.resolution_m * f64::from(self.stride),
            elevations_m: &values,
            rgba: &colors,
        };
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
        let image =
            render_preview_features(grid, camera, width, height, &self.features, crop, || {
                control.check_cancelled().is_err()
            });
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
        let detail = scene_id
            .parse()
            .ok()
            .and_then(|id| self.project.scene(id))
            .and_then(|scene| {
                let grid = &scene.surface.grid;
                let (w, stride) = super::lattice(grid, scene.crop, None).ok()?;
                let center = grid.center(i64::from(w.x), i64::from(w.y)).ok()?;
                super::refinement::detail_window(pose, w, stride, center, grid.resolution_m)
            });
        let snapshot = match self.capture_scene_surface(
            scene_id,
            detail,
            revision,
            control.clone(),
            request,
            SurfaceTask::Preview,
        )? {
            Started::Existing(record) => return Ok(Started::Existing(record)),
            Started::New(s) => s,
        };
        let job_id = snapshot.job_id().clone();
        let prepared = snapshot.prepare()?;
        prepared.job.progress("preview", 0, None);
        let frame = match prepared.result.preview(pose, &control) {
            Ok(frame) => frame,
            Err(error) => return prepared.job.finish(Err(error), Vec::new(), None),
        };
        self.finish_scene_surface(prepared)?;
        Ok(Started::New((job_id, frame)))
    }
}
