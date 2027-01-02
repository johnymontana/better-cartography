//! These host-only declarations are consumed on each delivery request.
//! There is deliberately no persistent "allow" switch.
use crate::{Engine, EngineError, SceneGlbMaterial};
use carto_session::scene_transfer::{LayerApproval, TransferApproval, TransferPlan};

#[derive(Clone, uniffi::Record)]
pub struct SceneLayerApproval {
    pub layer_id: String,
    pub attribution: String,
    pub rights_confirmed: bool,
    pub losses_confirmed: bool,
    pub site_reviewed: bool,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneTransferApproval {
    pub fingerprint: String,
    pub layers: Vec<SceneLayerApproval>,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneTransferElement {
    pub layer_id: String,
    pub name: String,
    pub role: String,
    pub mode: String,
    pub required: bool,
    pub consequence: String,
    pub credit: Option<String>,
    pub blocker: Option<String>,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneTransferPlan {
    pub revision: u64,
    pub elements: Vec<SceneTransferElement>,
    pub excluded: Vec<String>,
    pub template: SceneTransferApproval,
}

impl From<SceneTransferApproval> for TransferApproval {
    fn from(value: SceneTransferApproval) -> Self {
        Self {
            fingerprint: value.fingerprint,
            layers: value
                .layers
                .into_iter()
                .map(|l| LayerApproval {
                    layer_id: l.layer_id,
                    attribution: l.attribution,
                    rights_confirmed: l.rights_confirmed,
                    losses_confirmed: l.losses_confirmed,
                    site_reviewed: l.site_reviewed,
                })
                .collect(),
        }
    }
}

impl From<TransferPlan> for SceneTransferPlan {
    fn from(plan: TransferPlan) -> Self {
        Self {
            revision: plan.revision,
            elements: plan
                .elements
                .into_iter()
                .map(|e| SceneTransferElement {
                    layer_id: e.layer_id,
                    name: e.name,
                    role: e.role,
                    mode: format!("{:?}", e.mode),
                    required: e.required,
                    consequence: e.consequence,
                    credit: e.credit,
                    blocker: e.blocker,
                })
                .collect(),
            excluded: plan.excluded,
            template: SceneTransferApproval {
                fingerprint: plan.template.fingerprint,
                layers: plan
                    .template
                    .layers
                    .into_iter()
                    .map(|l| SceneLayerApproval {
                        layer_id: l.layer_id,
                        attribution: l.attribution,
                        rights_confirmed: l.rights_confirmed,
                        losses_confirmed: l.losses_confirmed,
                        site_reviewed: l.site_reviewed,
                    })
                    .collect(),
            },
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn scene_transfer_plan(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
    ) -> Result<SceneTransferPlan, EngineError> {
        self.with(|s| {
            s.scene_transfer_plan(&scene_id, &profile_id, expected_revision)
                .map(Into::into)
        })
    }
    pub fn scene_material_plan(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        material: SceneGlbMaterial,
    ) -> Result<SceneTransferPlan, EngineError> {
        self.with(|s| {
            s.scene_material_plan(&scene_id, &profile_id, expected_revision, material.into())
                .map(Into::into)
        })
    }
    pub fn check_scene_transfer(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        approval: SceneTransferApproval,
    ) -> Result<Vec<String>, EngineError> {
        self.with(|s| {
            Ok(s.authorize_scene_transfer(
                &scene_id,
                &profile_id,
                expected_revision,
                &approval.into(),
            )?
            .manifest
            .attribution)
        })
    }
    pub fn check_scene_material_transfer(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        material: SceneGlbMaterial,
        approval: SceneTransferApproval,
    ) -> Result<Vec<String>, EngineError> {
        self.with(|s| {
            Ok(s.authorize_scene_material(
                &scene_id,
                &profile_id,
                expected_revision,
                material.into(),
                &approval.into(),
            )?
            .manifest
            .attribution)
        })
    }
}
