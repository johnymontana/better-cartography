//! Saved compositions have no frame size or screen coordinates. Transient
//! navigation never creates a command. Reset in this module restores the
//! original pose of a saved view; a camera reset simply reads the default.
use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::command::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget};
use crate::scene_mesh::SceneCamera;
use crate::{Bbox, Project, SceneId};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct SceneViewId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScenePose {
    pub camera: SceneCamera,
    /// None follows the scene crop. Otherwise a strict subregion in grid metres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<Bbox>,
    pub show_colors: bool,
}

impl ScenePose {
    pub fn validate(&self, scene: Bbox) -> Result<(), String> {
        self.camera.validate()?;
        if let Some(c) = self.crop
            && (!c.is_valid()
                || c.min_x < scene.min_x
                || c.max_x > scene.max_x
                || c.min_y < scene.min_y
                || c.max_y > scene.max_y)
        {
            return Err("The saved view crop must have increasing bounds inside the scene.".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneView {
    pub id: SceneViewId,
    #[schemars(length(min = 1, max = 256))]
    pub name: String,
    #[schemars(range(min = 1))]
    pub revision: u64,
    pub locked: bool,
    pub pose: ScenePose,
    /// A duplicate starts its own independent reset history at the copied pose.
    pub original_pose: ScenePose,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneViews {
    /// Reset is the first consumer of a view. Resolve the ID in this scene only.
    pub default_view_id: SceneViewId,
    #[schemars(length(min = 1))]
    pub entries: Vec<SceneView>,
}

fn validate_name(name: &str) -> Result<(), String> {
    crate::scene::validate_scene_name(name).map_err(|_| {
        "Enter a view name of 1–256 printable bytes without surrounding whitespace.".to_owned()
    })
}

impl SceneViews {
    pub fn get(&self, id: SceneViewId) -> Option<&SceneView> {
        self.entries.iter().find(|v| v.id == id)
    }

    pub(crate) fn validate(
        &self,
        crop: Bbox,
        ids: &mut BTreeSet<SceneViewId>,
    ) -> Result<(), String> {
        if self.get(self.default_view_id).is_none() {
            return Err("The scene's default view is missing.".into());
        }
        let mut names = BTreeSet::new();
        for view in &self.entries {
            if view.id.0.is_nil() || !ids.insert(view.id) || view.revision == 0 {
                return Err(
                    "Saved views require unique nonempty IDs and positive revisions.".into(),
                );
            }
            validate_name(&view.name)?;
            if !names.insert(view.name.to_lowercase()) {
                return Err("Choose a distinct view name in this scene.".into());
            }
            view.pose.validate(crop)?;
            view.original_pose.validate(crop)?;
        }
        Ok(())
    }
}

/// All operations address an exact scene, never its current window selection.
#[derive(Debug, Clone)]
pub enum ViewEdit {
    Save { name: String, pose: ScenePose },
    Duplicate { id: SceneViewId, name: String },
    Rename { id: SceneViewId, name: String },
    Update { id: SceneViewId, pose: ScenePose },
    Reset { id: SceneViewId },
    Lock { id: SceneViewId, locked: bool },
    MakeDefault { id: SceneViewId },
}

impl ViewEdit {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Save { .. } => "Save 3D View",
            Self::Duplicate { .. } => "Duplicate 3D View",
            Self::Rename { .. } => "Rename 3D View",
            Self::Update { .. } => "Update 3D View",
            Self::Reset { .. } => "Restore Original 3D View",
            Self::Lock { locked: true, .. } => "Lock 3D View",
            Self::Lock { locked: false, .. } => "Unlock 3D View",
            Self::MakeDefault { .. } => "Set Default 3D View",
        }
    }
}

/// A history entry retains just one changed view, not the scene or its terrain.
/// Keep the issued UUID for Redo and the old default for the first save's Undo.
#[derive(Debug)]
pub struct EditSceneView {
    scene: SceneId,
    label: &'static str,
    previous_revision: u64,
    old_default: Option<SceneViewId>,
    new_default: SceneViewId,
    before: Option<SceneView>,
    after: SceneView,
}

impl EditSceneView {
    pub fn view_id(&self) -> SceneViewId {
        self.after.id
    }

    pub fn prepare(
        project: &Project,
        scene_id: SceneId,
        edit: ViewEdit,
    ) -> Result<Option<Self>, String> {
        let scene = project.scene(scene_id).ok_or("3D scene not found.")?;
        let registry = scene.views.as_ref();
        let old_default = registry.map(|r| r.default_view_id);
        let label = edit.label();
        let lookup = |id| {
            registry
                .and_then(|r| r.get(id))
                .ok_or("Saved view not found in this scene.")
        };
        let new = |name: String, pose| SceneView {
            id: SceneViewId(Uuid::new_v4()),
            name,
            pose,
            original_pose: pose,
            revision: 1,
            locked: false,
        };
        let (before, after) = match edit {
            ViewEdit::Save { name, pose } => (None, new(name, pose)),
            ViewEdit::Duplicate { id, name } => (None, new(name, lookup(id)?.pose)),
            ViewEdit::MakeDefault { id } => {
                let view = lookup(id)?;
                if old_default == Some(id) {
                    return Ok(None);
                }
                (Some(view.clone()), view.clone())
            }
            ViewEdit::Rename { id, .. }
            | ViewEdit::Update { id, .. }
            | ViewEdit::Reset { id }
            | ViewEdit::Lock { id, .. } => {
                let original = lookup(id)?;
                if original.locked && !matches!(edit, ViewEdit::Lock { .. }) {
                    return Err("Unlock this view before editing it.".into());
                }
                let mut next = original.clone();
                match edit {
                    ViewEdit::Rename { name, .. } => next.name = name,
                    ViewEdit::Update { pose, .. } => next.pose = pose,
                    ViewEdit::Reset { .. } => next.pose = original.original_pose,
                    ViewEdit::Lock { locked, .. } => next.locked = locked,
                    _ => unreachable!(),
                }
                if next == *original {
                    return Ok(None);
                }
                next.revision = original
                    .revision
                    .checked_add(1)
                    .ok_or("View revision exhausted.")?;
                (Some(original.clone()), next)
            }
        };
        validate_name(&after.name)?;
        after.pose.validate(scene.crop)?;
        if registry.is_some_and(|r| {
            r.entries
                .iter()
                .any(|v| v.id != after.id && v.name.to_lowercase() == after.name.to_lowercase())
        }) {
            return Err("Choose a distinct view name in this scene.".into());
        }
        let new_default = if before.as_ref() == Some(&after) {
            after.id
        } else {
            old_default.unwrap_or(after.id)
        };
        scene
            .revision
            .checked_add(1)
            .ok_or("Scene revision exhausted.")?;
        Ok(Some(Self {
            scene: scene_id,
            label,
            previous_revision: scene.revision,
            old_default,
            new_default,
            before,
            after,
        }))
    }

    fn change(&self, project: &mut Project, undo: bool) -> Result<(), CommandError> {
        if undo && self.before.is_none() {
            crate::art::terrain_frame::check_unused(project, self.scene, Some(self.after.id))
                .map_err(CommandError::Other)?;
        }
        let (revision, expected, default, replacement, reset) = if undo {
            (
                self.previous_revision + 1,
                Some(&self.after),
                Some(self.new_default),
                self.before.as_ref(),
                self.old_default,
            )
        } else {
            (
                self.previous_revision,
                self.before.as_ref(),
                self.old_default,
                Some(&self.after),
                Some(self.new_default),
            )
        };
        let scene = project
            .scenes
            .iter_mut()
            .find(|s| s.id == self.scene)
            .ok_or_else(|| CommandError::Other("3D scene not found.".into()))?;
        let views = scene.views.as_ref();
        if scene.revision != revision
            || views.map(|r| r.default_view_id) != default
            || views.and_then(|r| r.get(self.after.id)) != expected
        {
            return Err(CommandError::Other(
                "The saved view changed. Review it again.".into(),
            ));
        }
        // Validate a candidate before publishing. A command can outlive an
        // intervening edit or be offered to a different document.
        let next = reset.map(|id| {
            let mut entries = views.map(|r| r.entries.clone()).unwrap_or_default();
            match replacement {
                Some(v) => {
                    if let Some(existing) = entries.iter_mut().find(|e| e.id == v.id) {
                        existing.clone_from(v)
                    } else {
                        entries.push(v.clone())
                    }
                }
                None => entries.retain(|e| e.id != self.after.id),
            }
            SceneViews {
                default_view_id: id,
                entries,
            }
        });
        if let Some(next) = &next {
            next.validate(scene.crop, &mut BTreeSet::new())
                .map_err(CommandError::Other)?;
        }
        scene.views = next;
        scene.revision = self.previous_revision + u64::from(!undo);
        project.refresh_schema_version();
        Ok(())
    }
}

impl Command for EditSceneView {
    fn label(&self) -> String {
        self.label.into()
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn write_targets(&self) -> Vec<WriteTarget> {
        let prefix = format!("/scenes/{}/views", self.scene);
        let mut writes = Vec::new();
        if self.before.as_ref() != Some(&self.after) {
            writes.push(WriteTarget {
                layer_id: None,
                path: format!("{prefix}/entries/{}", self.after.id.0),
            });
        }
        if Some(self.new_default) != self.old_default {
            writes.push(WriteTarget {
                layer_id: None,
                path: format!("{prefix}/default_view_id"),
            });
        }
        writes
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.change(project, false)
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.change(project, true)
    }
}
