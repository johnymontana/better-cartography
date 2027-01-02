//! Typed page geometry, shared view identity and optional local camera.
use crate::{Engine, EngineError, NativeEditAdmission, SavedViewPose, SceneCamera};
use carto_session::terrain_frame as session;
use std::sync::Arc;

#[derive(Clone, uniffi::Record)]
pub struct TerrainFrameSpec {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scene_id: String,
    pub view_id: String,
    pub copy_map_id: Option<String>,
}

impl From<TerrainFrameSpec> for session::TerrainFrameSpec {
    fn from(v: TerrainFrameSpec) -> Self {
        Self {
            x: v.x,
            y: v.y,
            width: v.width,
            height: v.height,
            scene_id: v.scene_id,
            view_id: v.view_id,
            copy_map_id: v.copy_map_id,
        }
    }
}

#[derive(Clone, uniffi::Record)]
pub struct TerrainFrameInfo {
    pub art_id: String,
    pub page_id: String,
    pub scene_id: String,
    pub view_id: String,
    pub scene_name: Option<String>,
    pub view_name: Option<String>,
    pub width: f64,
    pub height: f64,
    pub revision: u64,
    pub pose: Option<SavedViewPose>,
    pub problem: Option<String>,
    pub view_locked: bool,
    pub local_camera: bool,
    pub required_feature_ids: Vec<String>,
}

impl From<session::TerrainFrameInfo> for TerrainFrameInfo {
    fn from(v: session::TerrainFrameInfo) -> Self {
        Self {
            art_id: v.art_id,
            page_id: v.page_id,
            scene_id: v.scene_id,
            view_id: v.view_id,
            scene_name: v.scene_name,
            view_name: v.view_name,
            width: v.width,
            height: v.height,
            revision: v.revision,
            pose: v.pose.map(Into::into),
            problem: v.problem,
            view_locked: v.view_locked,
            local_camera: v.local_camera,
            required_feature_ids: v.required_feature_ids,
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn art_add_terrain_frame(
        &self,
        admission: Arc<NativeEditAdmission>,
        page_id: String,
        frame: TerrainFrameSpec,
        expected_revision: u64,
    ) -> Result<TerrainFrameInfo, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.add_terrain_frame(&page_id, frame.into(), expected_revision)
                .map(Into::into)
        })
    }

    pub fn art_terrain_frame_get(&self, art_id: String) -> Result<TerrainFrameInfo, EngineError> {
        self.with(|s| s.terrain_frame(&art_id).map(Into::into))
    }

    pub fn art_terrain_frame_set_requirements(
        &self,
        admission: Arc<NativeEditAdmission>,
        art_id: String,
        feature_ids: Vec<String>,
        expected_revision: u64,
    ) -> Result<TerrainFrameInfo, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.set_terrain_requirements(&art_id, &feature_ids, expected_revision)
                .map(Into::into)
        })
    }

    pub fn art_terrain_frame_set(
        &self,
        admission: Arc<NativeEditAdmission>,
        art_id: String,
        scene_id: String,
        view_id: String,
        camera_override: Option<SceneCamera>,
        expected_revision: u64,
    ) -> Result<TerrainFrameInfo, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.set_terrain_frame(
                &art_id,
                &scene_id,
                &view_id,
                camera_override.map(Into::into),
                expected_revision,
            )
            .map(Into::into)
        })
    }

    /// Pure calculation for an uncommitted gesture. Distances are fractions
    /// of the frame width, in frame-local axes.
    pub fn art_terrain_frame_navigate(
        &self,
        camera: SceneCamera,
        pan_right: f64,
        pan_down: f64,
        orbit_deg: f64,
        pitch_deg: f64,
        zoom: f64,
    ) -> Result<SceneCamera, EngineError> {
        carto_core::scene_mesh::SceneCamera::from(camera)
            .navigate(pan_right, pan_down, orbit_deg, pitch_deg, zoom)
            .map(Into::into)
            .map_err(EngineError::Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_frame_edits_reject_another_documents_admission() {
        let owner = Engine::new();
        let admission = owner
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        let other = Engine::new();
        let revision = other.revision();
        let result = other.art_terrain_frame_set(
            admission.clone(),
            "frame".into(),
            "scene".into(),
            "view".into(),
            None,
            revision,
        );
        assert!(matches!(result,Err(e) if e.to_string().contains("closed or replaced")));
        assert_eq!(other.revision(), revision);
        admission.finish();
    }

    #[test]
    fn terrain_frame_navigation_only_proposes_a_camera() {
        let engine = Engine::new();
        let revision = engine.revision();
        let start = SceneCamera {
            target_e_m: 21.,
            target_n_m: 15.,
            target_h_m: 73.,
            heading_deg: 345.,
            depression_deg: 35.,
            width_m: 800.,
            pivot_m: 73.,
            exaggeration: 1.,
        };
        let next = engine
            .art_terrain_frame_navigate(start, 0., 0., 30., -5., 2.)
            .unwrap();
        assert_eq!(
            (next.heading_deg, next.depression_deg, next.width_m),
            (15., 30., 400.)
        );
        assert_eq!(
            (next.target_e_m, next.target_n_m, next.target_h_m),
            (21., 15., 73.)
        );
        assert!(
            engine
                .art_terrain_frame_navigate(start, 0., 0., 0., 0., 0.)
                .is_err()
        );
        assert_eq!(engine.revision(), revision);
    }
}
