//! Publish one reviewed, flattened compatibility copy on the caller's worker.
use crate::{Engine, EngineError, SceneTransferApproval, TerrainOperationControl};
use std::{path::Path, sync::Arc};

#[derive(Clone, uniffi::Record)]
pub struct SceneHandoffReport {
    pub image_sha256: String,
    pub bytes: u64,
    pub losses: Vec<String>,
    pub attribution: Vec<String>,
}

#[uniffi::export]
impl Engine {
    #[allow(clippy::too_many_arguments)]
    pub fn export_scene_handoff(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        approval: SceneTransferApproval,
        accept_losses: bool,
        folder: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<SceneHandoffReport, EngineError> {
        let approval = approval.into();
        let capture = self.with(|s| {
            s.capture_scene_handoff(
                &scene_id,
                &profile_id,
                expected_revision,
                &approval,
                accept_losses,
                control.control.clone(),
            )
        })?;
        let ready = capture.prepare(Path::new(&folder))?;
        let issued = self.with(|s| s.finish_scene_handoff(ready))?;
        let report = issued.publish()?;
        Ok(SceneHandoffReport {
            image_sha256: report.image_sha256,
            bytes: report.bytes,
            losses: report.losses,
            attribution: report.attribution,
        })
    }
}
