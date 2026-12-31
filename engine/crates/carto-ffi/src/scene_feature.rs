//! Typed scene layer editing. Neither style SQL nor generated row IDs
//! cross the native boundary.
use crate::{Engine, EngineError, SceneMaskSource};
use carto_core::scene_feature::{SceneHeight, SceneRole};
use carto_session::scene_feature::SceneFeatureEdit;
#[derive(Clone, uniffi::Record)]
pub struct SceneFeatureCatalog {
    pub revision: u64,
    pub candidates: Vec<SceneMaskSource>,
    pub features: Vec<SceneFeatureSummary>,
}
#[derive(Clone, uniffi::Record)]
pub struct SceneFeatureSummary {
    pub feature_id: String,
    pub layer_id: String,
    pub key_column: String,
    pub key: String,
    pub role: String,
    pub mode: String,
    pub metres: f64,
    pub visible: bool,
    pub suppressed: bool,
}
#[derive(Clone, uniffi::Enum)]
pub enum SceneFeatureHeight {
    Ground,
    Relative { metres: f64 },
    Absolute { metres: f64 },
}
impl From<SceneFeatureHeight> for SceneHeight {
    fn from(h: SceneFeatureHeight) -> Self {
        match h {
            SceneFeatureHeight::Ground => Self::Ground,
            SceneFeatureHeight::Relative { metres } => Self::Relative { metres },
            SceneFeatureHeight::Absolute { metres } => Self::Absolute { metres },
        }
    }
}
#[derive(Clone, uniffi::Enum)]
pub enum SceneFeatureAction {
    Add {
        layer_id: String,
        key_column: String,
        key: String,
        height: SceneFeatureHeight,
    },
    Height {
        feature_id: String,
        height: SceneFeatureHeight,
    },
    Visible {
        feature_id: String,
        visible: bool,
    },
    Move {
        feature_id: String,
        index: u32,
    },
    Remove {
        feature_id: String,
    },
}
impl From<SceneFeatureAction> for SceneFeatureEdit {
    fn from(a: SceneFeatureAction) -> Self {
        match a {
            SceneFeatureAction::Add {
                layer_id,
                key_column,
                key,
                height,
            } => Self::Add {
                layer_id,
                key_column,
                key,
                height: height.into(),
            },
            SceneFeatureAction::Height { feature_id, height } => Self::Height {
                feature_id,
                height: height.into(),
            },
            SceneFeatureAction::Visible {
                feature_id,
                visible,
            } => Self::Visible {
                feature_id,
                visible,
            },
            SceneFeatureAction::Move { feature_id, index } => Self::Move { feature_id, index },
            SceneFeatureAction::Remove { feature_id } => Self::Remove { feature_id },
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn scene_features(&self, scene_id: String) -> Result<SceneFeatureCatalog, EngineError> {
        self.with(|s| {
            let catalog = s.scene_features(&scene_id)?;
            Ok(SceneFeatureCatalog {
                revision: catalog.revision,
                candidates: catalog
                    .candidates
                    .into_iter()
                    .map(|v| SceneMaskSource {
                        layer_id: v.layer_id,
                        name: v.name,
                    })
                    .collect(),
                features: catalog
                    .features
                    .into_iter()
                    .map(|f| {
                        let (mode, metres) = match f.height {
                            SceneHeight::Ground => ("ground", 0.),
                            SceneHeight::Relative { metres } => ("relative", metres),
                            SceneHeight::Absolute { metres } => ("absolute", metres),
                        };
                        let role = match f.role {
                            SceneRole::Marker => "Marker",
                            SceneRole::Route => "Route",
                            SceneRole::Area => "Area",
                        };
                        SceneFeatureSummary {
                            feature_id: f.id.to_string(),
                            layer_id: f.layer.to_string(),
                            key_column: f.key_column,
                            key: f.key,
                            role: role.into(),
                            mode: mode.into(),
                            metres,
                            visible: f.visible,
                            suppressed: f.suppressed,
                        }
                    })
                    .collect(),
            })
        })
    }
    pub fn edit_scene_feature(
        &self,
        scene_id: String,
        edit: SceneFeatureAction,
        expected_revision: u64,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.edit_scene_feature(&scene_id, edit.into(), expected_revision))
    }
}
