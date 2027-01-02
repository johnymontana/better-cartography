//! Typed publishing profiles. File locations and build receipts never cross
//! this transport as portable settings.
use crate::{Engine, EngineError, TerrainSceneExtent};
use carto_core::scene_profile::*;
use carto_session::{SessionError, scene_profile::ProfileEdit, scene_view::SceneViewSummary};
use uuid::Uuid;

#[derive(Clone, uniffi::Record)]
pub struct ProfileLayerChoice {
    pub layer_id: String,
    pub name: String,
    pub role: String,
}

#[derive(Clone, uniffi::Record)]
pub struct ProfileLayerRule {
    pub layer_id: String,
    pub required: bool,
    pub mode: String,
}

#[derive(Clone, uniffi::Record)]
pub struct PublishingSettings {
    pub target: String,
    pub view_id: Option<String>,
    pub clip: TerrainSceneExtent,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub ppi: Option<u32>,
    pub height_factor: f64,
    pub pivot_m: f64,
    pub final_quality: bool,
    pub byte_limit: u64,
    pub triangle_limit: u32,
    pub layers: Vec<ProfileLayerRule>,
}
#[derive(Clone, uniffi::Record)]
pub struct PublishedSceneProfile {
    pub profile_id: String,
    pub name: String,
    pub fingerprint: String,
    pub stale: bool,
    pub reason: Option<String>,
    pub dependencies: Vec<String>,
    pub settings: PublishingSettings,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneProfileCatalog {
    pub scene_id: String,
    pub revision: u64,
    pub layers: Vec<ProfileLayerChoice>,
    pub clip: TerrainSceneExtent,
    pub profiles: Vec<PublishedSceneProfile>,
}

#[derive(Clone, uniffi::Enum)]
pub enum SceneProfileEdit {
    Create {
        name: String,
        settings: PublishingSettings,
    },
    Update {
        profile_id: String,
        name: String,
        settings: PublishingSettings,
    },
    Duplicate {
        profile_id: String,
        name: String,
    },
    Delete {
        profile_id: String,
    },
}

impl From<ProfileSettings> for PublishingSettings {
    fn from(s: ProfileSettings) -> Self {
        Self {
            target: match s.target {
                PublishTarget::Model => "model",
                PublishTarget::Page => "page",
                PublishTarget::Web => "web",
                PublishTarget::Relief => "relief",
            }
            .into(),
            view_id: s.view_id.map(|id| id.0.to_string()),
            clip: s.clip.into(),
            width: s.size.as_ref().map(|v| v.width),
            height: s.size.as_ref().map(|v| v.height),
            ppi: s.size.and_then(|v| v.ppi),
            height_factor: s.height_factor,
            pivot_m: s.pivot_m,
            final_quality: s.quality == PublishQuality::Final,
            byte_limit: s.byte_limit,
            triangle_limit: s.triangle_limit,
            layers: s
                .layers
                .into_iter()
                .map(|r| ProfileLayerRule {
                    layer_id: r.layer_id.to_string(),
                    required: r.required,
                    mode: match r.mode {
                        TransferMode::Preserve => "preserve",
                        TransferMode::Bake => "bake",
                        TransferMode::Approximate => "approximate",
                        TransferMode::Sidecar => "sidecar",
                        TransferMode::Omit => "omit",
                    }
                    .into(),
                })
                .collect(),
        }
    }
}

fn option<T: serde::de::DeserializeOwned>(s: String) -> Result<T, SessionError> {
    serde_json::from_value(serde_json::Value::String(s))
        .map_err(|_| SessionError::Other("Choose a supported publishing setting.".into()))
}

impl TryFrom<PublishingSettings> for ProfileSettings {
    type Error = SessionError;
    fn try_from(s: PublishingSettings) -> Result<Self, Self::Error> {
        let target: PublishTarget = option(s.target)?;
        let size = match (s.width, s.height, s.ppi) {
            (Some(width), Some(height), ppi) => Some(PublishSize { width, height, ppi }),
            (None, None, None) => None,
            _ => return Err(SessionError::Other("Enter both width and height.".into())),
        };
        Ok(Self {
            version: 1,
            target,
            units: target.units(),
            size,
            view_id: s
                .view_id
                .as_deref()
                .map(SceneViewSummary::parse_id)
                .transpose()?,
            clip: s.clip.into(),
            height_factor: s.height_factor,
            pivot_m: s.pivot_m,
            quality: if s.final_quality {
                PublishQuality::Final
            } else {
                PublishQuality::Draft
            },
            byte_limit: s.byte_limit,
            triangle_limit: s.triangle_limit,
            layers: s
                .layers
                .into_iter()
                .map(|r| {
                    Ok(TransferRule {
                        layer_id: r
                            .layer_id
                            .parse()
                            .map_err(|_| SessionError::Other("Choose a scene layer.".into()))?,
                        required: r.required,
                        mode: option(r.mode)?,
                    })
                })
                .collect::<Result<Vec<_>, SessionError>>()?,
        })
    }
}

#[uniffi::export]
impl Engine {
    pub fn scene_profiles(&self, scene_id: String) -> Result<SceneProfileCatalog, EngineError> {
        self.with(|s| {
            let c = s.scene_profiles(&scene_id)?;
            Ok(SceneProfileCatalog {
                scene_id: c.scene_id,
                revision: c.revision,
                clip: c.clip.into(),
                layers: c
                    .layers
                    .into_iter()
                    .map(|l| ProfileLayerChoice {
                        layer_id: l.layer_id.to_string(),
                        name: l.name,
                        role: l.role,
                    })
                    .collect(),
                profiles: c
                    .profiles
                    .into_iter()
                    .map(|p| PublishedSceneProfile {
                        profile_id: p.profile.id.to_string(),
                        name: p.profile.name,
                        fingerprint: p.profile.fingerprint,
                        stale: p.stale,
                        reason: p.reason,
                        dependencies: p.dependencies,
                        settings: p.profile.settings.into(),
                    })
                    .collect(),
            })
        })
    }

    pub fn edit_scene_profile(
        &self,
        scene_id: String,
        edit: SceneProfileEdit,
        expected_revision: u64,
    ) -> Result<Option<String>, EngineError> {
        self.with(|s| {
            let parse = |id: &str| {
                Uuid::parse_str(id)
                    .map_err(|_| SessionError::Other("Choose a profile in this scene.".into()))
            };
            let action = match edit {
                SceneProfileEdit::Create { name, settings } => ProfileEdit::Create {
                    name,
                    settings: settings.try_into()?,
                },
                SceneProfileEdit::Update {
                    profile_id,
                    name,
                    settings,
                } => ProfileEdit::Update {
                    id: parse(&profile_id)?,
                    name,
                    settings: settings.try_into()?,
                },
                SceneProfileEdit::Duplicate { profile_id, name } => ProfileEdit::Duplicate {
                    id: parse(&profile_id)?,
                    name,
                },
                SceneProfileEdit::Delete { profile_id } => ProfileEdit::Delete {
                    id: parse(&profile_id)?,
                },
            };
            s.edit_scene_profile(&scene_id, action, expected_revision)
        })
    }
}
