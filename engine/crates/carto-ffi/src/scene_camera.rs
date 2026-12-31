//! Typed navigation over an already verified, immutable surface.
use super::{EngineError, ScenePreviewRead, SceneSurfaceRead, TerrainOperationControl};
use carto_core::scene_mesh::SceneCamera as Camera;
use carto_session::scene_surface::PreviewPose;
use std::sync::Arc;

#[derive(uniffi::Record, Debug, Clone, Copy)]
pub struct SceneCamera {
    pub target_e_m: f64,
    pub target_n_m: f64,
    pub target_h_m: f64,
    pub heading_deg: f64,
    pub depression_deg: f64,
    pub width_m: f64,
    pub pivot_m: f64,
    pub exaggeration: f64,
}
impl From<Camera> for SceneCamera {
    fn from(c: Camera) -> Self {
        Self {
            target_e_m: c.target_e_m,
            target_n_m: c.target_n_m,
            target_h_m: c.target_h_m,
            heading_deg: c.heading_deg,
            depression_deg: c.depression_deg,
            width_m: c.width_m,
            pivot_m: c.pivot_m,
            exaggeration: c.exaggeration,
        }
    }
}
impl From<SceneCamera> for Camera {
    fn from(c: SceneCamera) -> Self {
        Self {
            target_e_m: c.target_e_m,
            target_n_m: c.target_n_m,
            target_h_m: c.target_h_m,
            heading_deg: c.heading_deg,
            depression_deg: c.depression_deg,
            width_m: c.width_m,
            pivot_m: c.pivot_m,
            exaggeration: c.exaggeration,
        }
    }
}

#[derive(uniffi::Record, Debug, Clone, Copy)]
pub struct ScenePoint {
    pub east_m: f64,
    pub north_m: f64,
    pub height_m: f64,
    pub depth_m: f64,
    pub triangle_id: u32,
}
#[uniffi::export]
impl ScenePreviewRead {
    pub fn camera(&self) -> SceneCamera {
        self.frame.camera.into()
    }

    pub fn pick(&self, x: u32, y: u32) -> Option<ScenePoint> {
        self.frame.image.pick(x, y).map(|p| ScenePoint {
            east_m: p.east_m,
            north_m: p.north_m,
            height_m: p.height_m,
            depth_m: p.depth_m,
            triangle_id: p.triangle_id,
        })
    }

    pub fn navigate(
        &self,
        pan_right: f64,
        pan_down: f64,
        orbit_deg: f64,
        pitch_deg: f64,
        zoom: f64,
    ) -> Result<SceneCamera, EngineError> {
        self.frame
            .camera
            .navigate(pan_right, pan_down, orbit_deg, pitch_deg, zoom)
            .map(Into::into)
            .map_err(EngineError::Failed)
    }
}

#[uniffi::export]
impl SceneSurfaceRead {
    pub fn project_scene_view(
        &self,
        pose: crate::SavedViewPose,
        detail: Option<Arc<SceneSurfaceRead>>,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<ScenePreviewRead>, EngineError> {
        let pose = PreviewPose::View(pose.into());
        let frame = match detail {
            Some(patch) => self
                .grid
                .preview_refined(&patch.grid, pose, &control.control)?,
            None => self.grid.preview(pose, &control.control)?,
        };
        Ok(Arc::new(ScenePreviewRead { frame }))
    }
    pub fn project_scene_view_hd(
        &self,
        pose: crate::SavedViewPose,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<ScenePreviewRead>, EngineError> {
        let frame = self
            .grid
            .preview_hd(PreviewPose::View(pose.into()), &control.control)?;
        Ok(Arc::new(ScenePreviewRead { frame }))
    }

    pub fn project_camera(
        &self,
        camera: SceneCamera,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<ScenePreviewRead>, EngineError> {
        let frame = self
            .grid
            .preview(PreviewPose::Custom(camera.into()), &control.control)?;
        Ok(Arc::new(ScenePreviewRead { frame }))
    }
}
