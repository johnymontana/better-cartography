use crate::{Engine, EngineError};
use carto_session::scene_repair::{FeatureAddress, RepairRequest};

#[derive(Clone, PartialEq, uniffi::Record)]
pub struct SceneFeatureAddress {
    pub layer_id: String,
    pub key_column: String,
    pub key: String,
}

#[derive(Clone, PartialEq, uniffi::Record)]
pub struct SceneRepairRequest {
    pub feature_id: String,
    pub replacement: Option<SceneFeatureAddress>,
    pub suppress: bool,
}

impl From<SceneRepairRequest> for RepairRequest {
    fn from(r: SceneRepairRequest) -> Self {
        Self {
            feature_id: r.feature_id,
            replacement: r.replacement.map(|a| FeatureAddress {
                layer_id: a.layer_id,
                key_column: a.key_column,
                key: a.key,
            }),
            suppress: r.suppress,
        }
    }
}

#[derive(Clone, uniffi::Record)]
pub struct SceneRepairReview {
    pub revision: u64,
    pub signature: String,
    pub status: String,
    pub message: String,
    pub east: f64,
    pub north: f64,
    pub candidate_east: Option<f64>,
    pub candidate_north: Option<f64>,
    pub views: Vec<String>,
    pub can_apply: bool,
}

#[uniffi::export]
impl Engine {
    pub fn review_scene_repair(
        &self,
        scene_id: String,
        request: SceneRepairRequest,
    ) -> Result<SceneRepairReview, EngineError> {
        self.with(|s| {
            let r = s.review_scene_repair(&scene_id, request.into())?;
            Ok(SceneRepairReview {
                revision: r.revision,
                signature: r.signature,
                status: r.status,
                message: r.message,
                east: r.anchor[0],
                north: r.anchor[1],
                candidate_east: r.candidate_anchor.map(|v| v[0]),
                candidate_north: r.candidate_anchor.map(|v| v[1]),
                views: r.views,
                can_apply: r.can_apply,
            })
        })
    }

    pub fn apply_scene_repair(
        &self,
        scene_id: String,
        request: SceneRepairRequest,
        signature: String,
        expected_revision: u64,
    ) -> Result<bool, EngineError> {
        self.with(|s| {
            s.apply_scene_repair(&scene_id, request.into(), &signature, expected_revision)
        })
    }
}
