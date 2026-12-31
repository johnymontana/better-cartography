//! Review and apply scene dependency changes by stable IDs.
use crate::{Engine, EngineError};
use carto_session::scene_links::{SceneLink, SceneLinkEdit};

#[derive(Clone, uniffi::Record)]
pub struct SceneReference {
    pub id: String,
    pub name: String,
}

impl From<SceneLink> for SceneReference {
    fn from(link: SceneLink) -> Self {
        Self {
            id: link.id,
            name: link.name,
        }
    }
}

#[derive(Clone, uniffi::Record)]
pub struct SceneReferenceCatalog {
    pub scene_id: String,
    pub scene_name: String,
    pub revision: u64,
    pub layer_id: String,
    pub layer_name: Option<String>,
    pub users: Vec<SceneReference>,
    pub frames: Vec<SceneReference>,
    pub replacements: Vec<SceneReference>,
}

#[derive(Clone, uniffi::Enum)]
pub enum SceneLinkAction {
    Duplicate {
        name: String,
    },
    Delete,
    Rebind {
        layer_id: String,
    },
    RemoveView {
        view_id: String,
        replacement: Option<String>,
    },
}

impl From<SceneLinkAction> for SceneLinkEdit {
    fn from(edit: SceneLinkAction) -> Self {
        match edit {
            SceneLinkAction::Duplicate { name } => Self::Duplicate { name },
            SceneLinkAction::Delete => Self::Delete,
            SceneLinkAction::Rebind { layer_id } => Self::Rebind { layer_id },
            SceneLinkAction::RemoveView {
                view_id,
                replacement,
            } => Self::RemoveView {
                view_id,
                replacement,
            },
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn scene_references(&self, scene_id: String) -> Result<SceneReferenceCatalog, EngineError> {
        self.with(|s| {
            let c = s.scene_references(&scene_id)?;
            Ok(SceneReferenceCatalog {
                scene_id: c.scene_id,
                scene_name: c.scene_name,
                revision: c.revision,
                layer_id: c.layer_id,
                layer_name: c.layer_name,
                users: c.users.into_iter().map(Into::into).collect(),
                frames: c.frames.into_iter().map(Into::into).collect(),
                replacements: c.replacements.into_iter().map(Into::into).collect(),
            })
        })
    }

    pub fn change_scene_links(
        &self,
        scene_id: String,
        edit: SceneLinkAction,
        expected_revision: u64,
    ) -> Result<Option<String>, EngineError> {
        self.with(|s| s.change_scene_links(&scene_id, edit.into(), expected_revision))
    }
}
