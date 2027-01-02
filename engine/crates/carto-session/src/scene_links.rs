//! Reverse references are derived from the current project, never cached
//! across a revision. One command changes exactly one selected scene.
use carto_core::scene::links::{ChangeSceneLinks, SceneChange, replacement_surface};
use serde::Serialize;

use crate::scene_view::{SceneViewSummary, target};
use crate::terrain_source::problem;
use crate::{Session, SessionError};

#[derive(Debug, Clone, Serialize)]
pub struct SceneLink {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SceneReferences {
    pub scene_id: String,
    pub scene_name: String,
    pub revision: u64,
    pub layer_id: String,
    pub layer_name: Option<String>,
    pub users: Vec<SceneLink>,
    /// Page artwork bound to this scene, including local camera overrides.
    pub frames: Vec<SceneLink>,
    pub replacements: Vec<SceneLink>,
}

#[derive(Debug)]
pub enum SceneLinkEdit {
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

impl Session {
    pub fn scene_references(&self, scene_id: &str) -> Result<SceneReferences, SessionError> {
        let scene = target(&self.project, scene_id)?;
        let layer = scene.surface.layer;
        let users = self
            .project
            .scenes
            .iter()
            .filter(|s| s.surface.layer == layer)
            .map(|s| SceneLink {
                id: s.id.to_string(),
                name: s.name.clone(),
            })
            .collect();
        let replacements = self
            .terrain_scenes()
            .sources
            .into_iter()
            .filter_map(|s| {
                let id = s.layer_id.parse().ok()?;
                replacement_surface(&self.project, scene, id).ok()?;
                Some(SceneLink {
                    id: s.layer_id,
                    name: s.name,
                })
            })
            .collect();
        Ok(SceneReferences {
            scene_id: scene.id.to_string(),
            scene_name: scene.name.clone(),
            revision: self.revision(),
            layer_id: layer.to_string(),
            layer_name: self.project.layer(layer).map(|l| l.name.clone()),
            users,
            frames: crate::terrain_frame::links(&self.project, scene.id)
                .into_iter()
                .map(|(_, frame)| frame)
                .collect(),
            replacements,
        })
    }

    /// Returns the affected scene UUID, or None when removed.
    pub fn change_scene_links(
        &mut self,
        scene_id: &str,
        edit: SceneLinkEdit,
        expected_revision: u64,
    ) -> Result<Option<String>, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let scene = target(&self.project, scene_id)?;
        let action = match edit {
            SceneLinkEdit::Duplicate { name } => {
                if !self
                    .terrain_scenes()
                    .scenes
                    .iter()
                    .any(|s| s.scene_id == scene.id.to_string() && s.source_current)
                {
                    return Err(problem(
                        "/scene_id",
                        "missing_target",
                        "Repair this scene’s terrain first.",
                    ));
                }
                SceneChange::Duplicate {
                    name: name.trim().into(),
                }
            }
            SceneLinkEdit::Delete => SceneChange::Delete,
            SceneLinkEdit::Rebind { layer_id } => {
                let layer = self.existing_layer(&layer_id)?;
                self.check_unlocked(layer)?;
                let replacement = replacement_surface(&self.project, scene, layer)
                    .map_err(|e| problem("/layer_id", "invalid", e))?;
                let grid = &replacement.grid;
                carto_data::terrain::processing_grid_extent(grid, &grid.crs.to_auth_string())?;
                if !self
                    .terrain_scenes()
                    .sources
                    .iter()
                    .any(|s| s.layer_id == layer.to_string())
                {
                    return Err(problem(
                        "/layer_id",
                        "missing_target",
                        "Prepare the replacement terrain and its managed assets first.",
                    ));
                }
                SceneChange::Rebind { layer }
            }
            SceneLinkEdit::RemoveView {
                view_id,
                replacement,
            } => SceneChange::RemoveView {
                id: SceneViewSummary::parse_id(&view_id)?,
                replacement: replacement
                    .as_deref()
                    .map(SceneViewSummary::parse_id)
                    .transpose()?,
            },
        };
        let command = ChangeSceneLinks::prepare(&self.project, scene.id, action)
            .map_err(|e| problem("", "invalid", e))?;
        let id = command.result_id().map(|id| id.to_string());
        self.commit_scene_edit(Box::new(command))?;
        Ok(id)
    }
}
