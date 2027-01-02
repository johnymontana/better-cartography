//! The host chooses a new folder and obtains per-transfer consent. Sidecar
//! generation and standalone verification run outside the document lock.
use crate::{
    Engine, EngineError, SceneBuildProduct, SceneBuildValidation, SceneTransferApproval,
    SceneTransferPlan, TerrainOperationControl,
};
use carto_session::scene_glb::{KitOptions, KitReport, verify_scene_kit};
use std::{path::Path, sync::Arc};

#[derive(Debug, Clone, Copy, Default, uniffi::Record)]
pub struct SceneKitOptions {
    pub geographic: bool,
    pub height: bool,
    pub normals: bool,
    pub occlusion: bool,
    pub camera: bool,
    pub annotations: bool,
}

impl From<SceneKitOptions> for KitOptions {
    fn from(v: SceneKitOptions) -> Self {
        Self {
            geographic: v.geographic,
            height: v.height,
            normals: v.normals,
            occlusion: v.occlusion,
            camera: v.camera,
            annotations: v.annotations,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneKitReport {
    pub options: SceneKitOptions,
    pub width: u32,
    pub height: u32,
    pub spacing_m: f64,
    pub height_factor: f64,
    pub vertices: u32,
    pub triangles: u32,
    pub routes: u32,
    pub water: bool,
    pub artifact_bytes: u64,
    pub files: Vec<SceneBuildProduct>,
    pub omissions: Vec<String>,
    pub manifest_sha256: String,
}

impl From<KitReport> for SceneKitReport {
    fn from(r: KitReport) -> Self {
        Self {
            options: SceneKitOptions {
                geographic: r.options.geographic,
                height: r.options.height,
                normals: r.options.normals,
                occlusion: r.options.occlusion,
                camera: r.options.camera,
                annotations: r.options.annotations,
            },
            width: r.width,
            height: r.height,
            spacing_m: r.spacing_m,
            height_factor: r.height_factor,
            vertices: r.vertices,
            triangles: r.triangles,
            routes: r.routes,
            water: r.water,
            artifact_bytes: r.artifact_bytes,
            files: r
                .files
                .into_iter()
                .map(|x| SceneBuildProduct {
                    name: x.name,
                    sha256: x.sha256,
                    bytes: x.bytes,
                })
                .collect(),
            omissions: r.omissions,
            manifest_sha256: r.manifest_sha256,
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn scene_kit_plan(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        options: SceneKitOptions,
    ) -> Result<SceneTransferPlan, EngineError> {
        self.with(|s| {
            s.scene_kit_plan(&scene_id, &profile_id, expected_revision, options.into())
                .map(Into::into)
        })
    }

    pub fn check_scene_kit_transfer(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        options: SceneKitOptions,
        approval: SceneTransferApproval,
    ) -> Result<Vec<String>, EngineError> {
        self.with(|s| {
            Ok(s.authorize_scene_kit(
                &scene_id,
                &profile_id,
                expected_revision,
                options.into(),
                &approval.into(),
            )?
            .attribution)
        })
    }

    pub fn validate_scene_kit(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        options: SceneKitOptions,
    ) -> Result<SceneBuildValidation, EngineError> {
        self.with(|s| {
            s.validate_scene_kit(&scene_id, &profile_id, expected_revision, options.into())
                .map(Into::into)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn export_scene_kit(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        options: SceneKitOptions,
        approval: SceneTransferApproval,
        folder: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<SceneKitReport, EngineError> {
        let reviewed = approval.into();
        let capture = self.with(|s| {
            s.capture_scene_kit(
                &scene_id,
                &profile_id,
                expected_revision,
                options.into(),
                &reviewed,
                control.control.clone(),
            )
        })?;
        let ready = capture.prepare(Path::new(&folder))?;
        let issued = self.with(|s| s.finish_scene_kit(ready))?;
        Ok(issued.publish()?.into())
    }

    pub fn verify_scene_kit(&self, folder: String) -> Result<SceneKitReport, EngineError> {
        Ok(verify_scene_kit(Path::new(&folder))?.into())
    }
}
