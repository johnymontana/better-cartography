//! Saved views use the same typed camera as live navigation.
use crate::{Engine, EngineError, SceneCamera, TerrainSceneExtent};
use carto_core::scene_view::{ScenePose, ViewEdit};
use carto_session::SessionError;
use carto_session::scene_view::SceneViewSummary;

#[derive(Clone, uniffi::Record)]
pub struct SavedViewPose {
    pub camera: SceneCamera,
    pub crop: Option<TerrainSceneExtent>,
    pub show_colors: bool,
}
impl From<ScenePose> for SavedViewPose {
    fn from(value: ScenePose) -> Self {
        Self {
            camera: value.camera.into(),
            crop: value.crop.map(Into::into),
            show_colors: value.show_colors,
        }
    }
}
impl From<SavedViewPose> for ScenePose {
    fn from(value: SavedViewPose) -> Self {
        Self {
            camera: value.camera.into(),
            crop: value.crop.map(Into::into),
            show_colors: value.show_colors,
        }
    }
}

#[derive(Clone, uniffi::Record)]
pub struct SavedViewConsumer {
    pub id: String,
    pub label: String,
}

#[derive(Clone, uniffi::Record)]
pub struct SavedViewSummary {
    pub view_id: String,
    pub name: String,
    pub revision: u64,
    pub locked: bool,
    pub pose: SavedViewPose,
    pub can_reset: bool,
    pub is_default: bool,
    pub consumers: Vec<SavedViewConsumer>,
}

#[derive(Clone, uniffi::Record)]
pub struct SavedViewCatalog {
    pub scene_id: String,
    pub revision: u64,
    pub scene_crop: TerrainSceneExtent,
    pub views: Vec<SavedViewSummary>,
}

#[derive(Clone, uniffi::Enum)]
pub enum SavedViewEdit {
    Save {
        name: String,
        pose: SavedViewPose,
    },
    Duplicate {
        view_id: String,
        name: String,
    },
    Rename {
        view_id: String,
        name: String,
    },
    Update {
        view_id: String,
        pose: SavedViewPose,
    },
    Reset {
        view_id: String,
    },
    Lock {
        view_id: String,
        locked: bool,
    },
    MakeDefault {
        view_id: String,
    },
}

impl SavedViewEdit {
    fn into_core(self) -> Result<ViewEdit, SessionError> {
        Ok(match self {
            Self::Save { name, pose } => ViewEdit::Save {
                name,
                pose: pose.into(),
            },
            Self::Duplicate { view_id: id, name } => ViewEdit::Duplicate {
                id: SceneViewSummary::parse_id(&id)?,
                name,
            },
            Self::Rename { view_id: id, name } => ViewEdit::Rename {
                id: SceneViewSummary::parse_id(&id)?,
                name,
            },
            Self::Update { view_id: id, pose } => ViewEdit::Update {
                id: SceneViewSummary::parse_id(&id)?,
                pose: pose.into(),
            },
            Self::Reset { view_id: id } => ViewEdit::Reset {
                id: SceneViewSummary::parse_id(&id)?,
            },
            Self::Lock {
                view_id: id,
                locked,
            } => ViewEdit::Lock {
                id: SceneViewSummary::parse_id(&id)?,
                locked,
            },
            Self::MakeDefault { view_id: id } => ViewEdit::MakeDefault {
                id: SceneViewSummary::parse_id(&id)?,
            },
        })
    }
}

#[uniffi::export]
impl Engine {
    pub fn scene_views(&self, scene_id: String) -> Result<SavedViewCatalog, EngineError> {
        self.with(|s| {
            let c = s.scene_views(&scene_id)?;
            Ok(SavedViewCatalog {
                scene_id: c.scene_id,
                revision: c.revision,
                scene_crop: c.scene_crop.into(),
                views: c
                    .views
                    .into_iter()
                    .map(|v| SavedViewSummary {
                        view_id: v.view_id,
                        name: v.name,
                        revision: v.revision,
                        locked: v.locked,
                        pose: v.pose.into(),
                        can_reset: v.can_reset,
                        is_default: v.is_default,
                        consumers: v
                            .consumers
                            .into_iter()
                            .map(|c| SavedViewConsumer {
                                id: c.id,
                                label: c.label,
                            })
                            .collect(),
                    })
                    .collect(),
            })
        })
    }

    pub fn edit_scene_view(
        &self,
        scene_id: String,
        edit: SavedViewEdit,
        expected_revision: u64,
    ) -> Result<Option<String>, EngineError> {
        self.with(|s| s.edit_scene_view(&scene_id, edit.into_core()?, expected_revision))
    }
}
