//! Validate on the live document. Initialize sources, encode, verify and
//! promote the private test folder on the caller's worker, off the engine lock.
use crate::{Engine, EngineError, TerrainOperationControl};
use carto_session::scene_surface::build::BuildReceipt;
use std::{path::Path, sync::Arc};

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneBuildValidation {
    pub revision: u64,
    pub fingerprint: String,
    pub artifact_limit: u64,
    pub dependencies: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneBuildProduct {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneBuildReport {
    pub job_id: String,
    pub profile_id: String,
    pub scene_id: String,
    pub revision: u64,
    pub fingerprint: String,
    pub writer: String,
    pub engine_version: String,
    pub artifact_bytes: u64,
    pub peak_reserved_bytes: u64,
    pub preparation_ms: u64,
    pub products: Vec<SceneBuildProduct>,
    pub warnings: Vec<String>,
}
impl From<BuildReceipt> for SceneBuildReport {
    fn from(r: BuildReceipt) -> Self {
        Self {
            job_id: r.job_id,
            profile_id: r.profile_id,
            scene_id: r.scene_id,
            revision: r.revision,
            fingerprint: r.fingerprint,
            writer: r.writer,
            engine_version: r.engine_version,
            artifact_bytes: r.artifact_bytes,
            peak_reserved_bytes: r.peak_reserved_bytes,
            preparation_ms: r.preparation_ms,
            warnings: r.warnings,
            products: r
                .artifacts
                .into_iter()
                .map(|item| SceneBuildProduct {
                    name: item.name,
                    sha256: item.sha256,
                    bytes: item.bytes,
                })
                .collect(),
        }
    }
}
#[uniffi::export]
impl Engine {
    pub fn validate_scene_build(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
    ) -> Result<SceneBuildValidation, EngineError> {
        self.with(|s| {
            let v = s.validate_scene_build(&scene_id, &profile_id, expected_revision)?;
            Ok(SceneBuildValidation {
                revision: v.revision,
                fingerprint: v.fingerprint,
                dependencies: v.dependencies,
                artifact_limit: v.artifact_limit,
            })
        })
    }
    pub fn test_scene_build(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        folder: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<SceneBuildReport, EngineError> {
        let capture = self.with(|s| {
            s.capture_scene_build(
                &scene_id,
                &profile_id,
                expected_revision,
                control.control.clone(),
            )
        })?;
        let ready = capture.prepare(Path::new(&folder))?;
        let issued = self.with(|s| s.finish_scene_build(ready))?;
        Ok(issued.publish()?.into())
    }
    /// Private feasibility check. Only a reviewed transfer can reach a writer.
    pub fn run_guide_probe(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        approval: crate::SceneTransferApproval,
        folder: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<SceneBuildReport, EngineError> {
        let reviewed = approval.into();
        let capture = self.with(|s| {
            s.capture_guide_probe(
                &scene_id,
                &profile_id,
                expected_revision,
                &reviewed,
                control.control.clone(),
            )
        })?;
        let ready = capture.prepare(Path::new(&folder))?;
        let issued = self.with(|s| s.finish_scene_build(ready))?;
        Ok(issued.publish()?.into())
    }
    pub fn verify_scene_build(&self, folder: String) -> Result<SceneBuildReport, EngineError> {
        Ok(carto_session::scene_surface::build::verify_scene_build(Path::new(&folder))?.into())
    }
}
