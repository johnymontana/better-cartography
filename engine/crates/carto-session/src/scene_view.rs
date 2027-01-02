//! Scene-local saved cameras are ordinary project history edits. Reading or
//! recalling a pose never writes the active window's camera into the document.
use carto_core::Bbox;
use carto_core::scene::Scene;
use carto_core::scene_view::{EditSceneView, ScenePose, SceneViewId, ViewEdit};
use serde::Serialize;

use crate::terrain_source::problem;
use crate::{Session, SessionError};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneViewSummary {
    pub view_id: String,
    pub name: String,
    pub revision: u64,
    pub locked: bool,
    pub pose: ScenePose,
    pub can_reset: bool,
    pub is_default: bool,
    /// Stable consumer identity and presentation text are separate.
    pub consumers: Vec<ViewConsumer>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ViewConsumer {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneViewCatalog {
    pub scene_id: String,
    pub revision: u64,
    pub scene_crop: Bbox,
    pub views: Vec<SceneViewSummary>,
}

impl SceneViewCatalog {
    /// Resolve the exact authored crop, visibility and camera together.
    /// A missing ID never falls back to another view or the default pose.
    pub fn saved_pose(&self, id: &str) -> Result<ScenePose, SessionError> {
        let key = SceneViewSummary::parse_id(id)?.0.to_string();
        self.views
            .iter()
            .find(|view| view.view_id == key)
            .map(|view| view.pose)
            .ok_or_else(|| {
                problem(
                    "/view_id",
                    "missing_target",
                    "Choose a saved view of this scene.",
                )
            })
    }
}

impl SceneViewSummary {
    pub fn parse_id(value: &str) -> Result<SceneViewId, SessionError> {
        value
            .parse()
            .map(SceneViewId)
            .map_err(|_| problem("/view_id", "format", "Choose a saved view UUID."))
    }
}

pub(crate) fn target<'a>(
    project: &'a carto_core::Project,
    value: &str,
) -> Result<&'a Scene, SessionError> {
    value
        .parse()
        .ok()
        .and_then(|id| project.scene(id))
        .ok_or_else(|| problem("/scene_id", "missing_target", "3D scene not found."))
}

fn catalog(project: &carto_core::Project, scene: &Scene, revision: u64) -> SceneViewCatalog {
    let mut views = Vec::new();
    if let Some(registry) = &scene.views {
        let mut frames = std::collections::BTreeMap::<_, Vec<_>>::new();
        for (id, frame) in crate::terrain_frame::links(project, scene.id) {
            frames.entry(id).or_default().push(ViewConsumer {
                id: frame.id,
                label: frame.name,
            });
        }
        for view in &registry.entries {
            let is_default = registry.default_view_id == view.id;
            let mut consumers = Vec::new();
            if is_default {
                consumers.push(ViewConsumer {
                    id: scene.id.to_string(),
                    label: format!("Reset camera in {}", scene.name),
                });
            }
            for profile in scene
                .profiles
                .iter()
                .filter(|p| p.settings.view_id == Some(view.id))
            {
                consumers.push(ViewConsumer {
                    id: profile.id.to_string(),
                    label: format!("Publish · {}", profile.name),
                });
            }
            if let Some(users) = frames.remove(&view.id) {
                consumers.extend(users);
            }
            views.push(SceneViewSummary {
                view_id: view.id.0.to_string(),
                name: view.name.clone(),
                revision: view.revision,
                locked: view.locked,
                pose: view.pose,
                can_reset: view.pose != view.original_pose,
                is_default,
                consumers,
            });
        }
    }
    SceneViewCatalog {
        scene_id: scene.id.to_string(),
        revision,
        scene_crop: scene.crop,
        views,
    }
}

impl Session {
    pub fn scene_views(&self, scene_id: &str) -> Result<SceneViewCatalog, SessionError> {
        let scene = target(&self.project, scene_id)?;
        Ok(catalog(&self.project, scene, self.revision()))
    }

    /// Return the affected view ID, or None for an exact no-op. The revision
    /// is the catalog revision that supplied the consumer list for review.
    pub fn edit_scene_view(
        &mut self,
        scene_id: &str,
        edit: ViewEdit,
        expected_revision: u64,
    ) -> Result<Option<String>, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let id = target(&self.project, scene_id)?.id;
        if self.active_agent_control.is_some() && matches!(edit, ViewEdit::Lock { .. }) {
            return Err(problem(
                "/locked",
                "permission",
                "Only the author can change a saved view's lock.",
            ));
        }
        let Some(command) = EditSceneView::prepare(&self.project, id, edit)
            .map_err(|error| problem("/view", "invalid", error))?
        else {
            return Ok(None);
        };
        let affected = command.view_id();
        self.commit_scene_edit(Box::new(command))?;
        Ok(Some(affected.0.to_string()))
    }
}
