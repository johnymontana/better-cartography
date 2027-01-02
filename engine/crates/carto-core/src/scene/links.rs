//! References point from a scene to one prepared terrain layer and from its
//! camera reset to an owned view. The types forbid scene-to-scene edges.
use super::{Scene, SceneId, SurfaceBinding, validate_scene_name};
use crate::art::terrain_frame::check_unused;
use crate::command::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget};
use crate::scene_view::SceneViewId;
use crate::{LayerId, Project};
use uuid::Uuid;

pub(crate) fn distinct_name(
    project: &Project,
    own: Option<SceneId>,
    name: &str,
) -> Result<(), String> {
    let folded = name.to_lowercase();
    if project
        .scenes
        .iter()
        .any(|s| Some(s.id) != own && s.name.to_lowercase() == folded)
    {
        return Err("Choose a distinct 3D scene name.".into());
    }
    Ok(())
}

impl Project {
    /// Guard actual removals, including groups and the inverse of AddLayer.
    /// Moving a layer or ungrouping it only detaches it temporarily.
    pub(crate) fn check_scene_consumers(&self, id: LayerId) -> Result<(), CommandError> {
        let Some(layer) = self.layer(id) else {
            return Ok(());
        };
        let users: Vec<_> = self
            .scenes
            .iter()
            .filter(|s| {
                layer.find(s.surface.layer).is_some()
                    || s.features.iter().any(|f| layer.find(f.layer).is_some())
                    || s.profiles
                        .iter()
                        .flat_map(|p| &p.settings.layers)
                        .any(|r| layer.find(r.layer_id).is_some())
                    || s.appearance
                        .and_then(|a| a.water_layer)
                        .is_some_and(|id| layer.find(id).is_some())
            })
            .map(|s| s.name.as_str())
            .collect();
        if users.is_empty() {
            return Ok(());
        }
        Err(CommandError::Other(format!(
            "Layer used by {}. In 3D Scenes, change the terrain, water, feature or publishing profile selection before removing this layer.",
            users.join(", ")
        )))
    }
}

#[derive(Debug, Clone)]
pub enum SceneChange {
    Duplicate {
        name: String,
    },
    Delete,
    Rebind {
        layer: LayerId,
    },
    RemoveView {
        id: SceneViewId,
        replacement: Option<SceneViewId>,
    },
}

impl SceneChange {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Duplicate { .. } => "Duplicate 3D Scene",
            Self::Delete => "Delete 3D Scene",
            Self::Rebind { .. } => "Rebind Scene Terrain",
            Self::RemoveView { .. } => "Delete Saved View",
        }
    }
}

// A hidden water layer still belongs to the scene and must remain selectable.
fn water_resolves(project: &Project, scene: &Scene) -> bool {
    scene
        .appearance
        .and_then(|a| a.water_layer)
        .is_none_or(|id| {
            matches!(
                project.layer(id).map(|layer| &layer.kind),
                Some(crate::LayerKind::Vector {
                    source: crate::VectorSource::Table { .. },
                    ..
                })
            )
        })
}

fn independent_copy(scene: &Scene, name: String) -> Scene {
    let mut copy = scene.clone();
    copy.name = name;
    copy.id = SceneId::new();
    copy.revision = 1;
    for f in &mut copy.features {
        f.id = Uuid::new_v4();
    }
    for profile in &mut copy.profiles {
        profile.id = Uuid::new_v4();
        profile.revision = 1;
    }
    if let Some(views) = &mut copy.views {
        let old_default = views.default_view_id;
        for view in &mut views.entries {
            let new = SceneViewId(Uuid::new_v4());
            if view.id == old_default {
                views.default_view_id = new;
            }
            for profile in &mut copy.profiles {
                if profile.settings.view_id == Some(view.id) {
                    profile.settings.view_id = Some(new);
                }
            }
            view.id = new;
            view.revision = 1;
        }
    }
    copy
}

/// Rebinding replaces the one surface. It does not transform or combine source
/// coordinates. A new grid must preserve all existing metre-space crops.
pub fn replacement_surface(
    project: &Project,
    scene: &Scene,
    layer: LayerId,
) -> Result<SurfaceBinding, String> {
    if project.lock_holder(layer).is_some() {
        return Err("Unlock the replacement terrain first.".into());
    }
    let next = SurfaceBinding::from_layer(project, layer)?;
    if next == scene.surface {
        return Err("Choose a different terrain layer or a new prepared generation.".into());
    }
    if next.grid.crs != scene.surface.grid.crs {
        return Err("Prepare replacement terrain in the scene's existing grid CRS.".into());
    }
    let bbox = next.extent();
    let c = scene.crop;
    if c.min_x < bbox.min_x || c.min_y < bbox.min_y || c.max_x > bbox.max_x || c.max_y > bbox.max_y
    {
        return Err("The replacement terrain must cover the full scene crop.".into());
    }
    let datum = &scene.surface.sources[0].vertical_reference;
    if scene
        .surface
        .sources
        .iter()
        .chain(&next.sources)
        .any(|s| &s.vertical_reference != datum)
        || (matches!(datum, crate::terrain::VerticalReference::Unknown)
            && (scene.surface.sources.len() != 1 || next.sources.len() != 1))
    {
        return Err("The replacement must preserve the scene's vertical reference.".into());
    }
    Ok(next)
}

fn remove_view(
    scene: &mut Scene,
    id: SceneViewId,
    replacement: Option<SceneViewId>,
) -> Result<(), String> {
    if let Some(profile) = scene
        .profiles
        .iter()
        .find(|p| p.settings.view_id == Some(id))
    {
        return Err(format!(
            "Choose another view for profile “{}” in Publish before removing this view.",
            profile.name
        ));
    }
    let registry = scene
        .views
        .as_mut()
        .ok_or("This scene has no saved views.")?;
    if registry
        .get(id)
        .ok_or("Saved view not found in this scene.")?
        .locked
    {
        return Err("Unlock the saved view before removing it.".into());
    }
    match (id == registry.default_view_id, replacement) {
        (true, Some(next)) if next != id && registry.get(next).is_some() => {
            registry.default_view_id = next
        }
        (true, None) if registry.entries.len() == 1 => {
            scene.views = None;
            return Ok(());
        }
        (true, _) => return Err("Choose another view in this scene for Reset Camera.".into()),
        (false, Some(_)) => return Err("This view is not the Reset Camera destination.".into()),
        (false, None) => {}
    }
    registry.entries.retain(|v| v.id != id);
    Ok(())
}

/// Undo restores the original order, IDs and links verbatim, including a
/// previously unresolved reference in a project opened for repair.
#[derive(Debug)]
pub struct ChangeSceneLinks {
    source: Scene,
    after: Option<Scene>,
    action: SceneChange,
    index: usize,
}

impl ChangeSceneLinks {
    pub fn prepare(project: &Project, scene: SceneId, action: SceneChange) -> Result<Self, String> {
        let index = project
            .scenes
            .iter()
            .position(|s| s.id == scene)
            .ok_or("3D scene not found.")?;
        let source = &project.scenes[index];
        let after = match &action {
            SceneChange::Duplicate { name } => {
                validate_scene_name(name)?;
                distinct_name(project, None, name)?;
                if !water_resolves(project, source) {
                    return Err("Repair the scene’s water selection before duplicating it.".into());
                }
                if !source.surface.is_current(project) {
                    return Err("Repair the scene's terrain link before duplicating it.".into());
                }
                Some(independent_copy(source, name.clone()))
            }
            SceneChange::Delete => {
                check_unused(project, scene, None)?;
                if source
                    .views
                    .as_ref()
                    .is_some_and(|r| r.entries.iter().any(|v| v.locked))
                {
                    return Err("Unlock the scene's saved views before deleting it.".into());
                }
                None
            }
            edit => {
                let mut next = source.clone();
                next.revision = next
                    .revision
                    .checked_add(1)
                    .ok_or("Scene revision exhausted.")?;
                match edit {
                    SceneChange::Rebind { layer } => {
                        next.surface = replacement_surface(project, source, *layer)?;
                        for rule in next
                            .profiles
                            .iter_mut()
                            .flat_map(|p| &mut p.settings.layers)
                        {
                            if rule.layer_id == source.surface.layer {
                                rule.layer_id = *layer;
                            }
                        }
                    }
                    SceneChange::RemoveView { id, replacement } => {
                        check_unused(project, scene, Some(*id))?;
                        remove_view(&mut next, *id, *replacement)?
                    }
                    _ => unreachable!(),
                }
                Some(next)
            }
        };
        Ok(Self {
            source: source.clone(),
            after,
            action,
            index,
        })
    }

    pub fn result_id(&self) -> Option<SceneId> {
        self.after.as_ref().map(|s| s.id)
    }

    fn duplicate(&self) -> bool {
        matches!(self.action, SceneChange::Duplicate { .. })
    }

    fn transition(&self, project: &mut Project, undo: bool) -> Result<(), CommandError> {
        if (!undo || self.duplicate()) && project.scenes.get(self.index) != Some(&self.source) {
            return Err(CommandError::Other(
                "The scene changed. Review its references again.".into(),
            ));
        }
        if !undo {
            if self.duplicate() && !water_resolves(project, &self.source) {
                return Err(CommandError::Other(
                    "The scene’s water selection changed. Review it again.".into(),
                ));
            }
            if let Some(after) = &self.after
                && matches!(
                    self.action,
                    SceneChange::Rebind { .. } | SceneChange::Duplicate { .. }
                )
                && !after.surface.is_current(project)
            {
                return Err(CommandError::Other(
                    "The prepared terrain changed. Review its references again.".into(),
                ));
            }
            if let SceneChange::Rebind { layer } = self.action
                && project.lock_holder(layer).is_some()
            {
                return Err(CommandError::Other(
                    "Unlock the replacement terrain first.".into(),
                ));
            }
        }
        let before = (!self.duplicate()).then_some(&self.source);
        let (expected, new) = if undo {
            (self.after.as_ref(), before)
        } else {
            (before, self.after.as_ref())
        };
        let index = self.index + usize::from(self.duplicate());
        if index > project.scenes.len()
            || expected.is_some() && project.scenes.get(index) != expected
        {
            return Err(CommandError::Other(
                "The scene changed. Review its references again.".into(),
            ));
        }
        if let Some(scene) = new {
            if expected.is_none() && project.scene(scene.id).is_some() {
                return Err(CommandError::Other("Duplicate scene ID.".into()));
            }
            if self.duplicate() {
                distinct_name(project, None, &scene.name).map_err(CommandError::Other)?;
            }
        }
        // A frame can be placed between preparation and application, or
        // retained when compensating an earlier duplication.
        match (expected, new) {
            (None, Some(scene)) => project.scenes.insert(index, scene.clone()),
            (Some(scene), None) => {
                check_unused(project, scene.id, None).map_err(CommandError::Other)?;
                project.scenes.remove(index);
            }
            (Some(_), Some(scene)) => {
                if !undo && let SceneChange::RemoveView { id, .. } = self.action {
                    check_unused(project, scene.id, Some(id)).map_err(CommandError::Other)?;
                }
                project.scenes[index].clone_from(scene);
            }
            (None, None) => unreachable!(),
        }
        project.refresh_schema_version();
        Ok(())
    }
}

impl Command for ChangeSceneLinks {
    fn label(&self) -> String {
        self.action.label().into()
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn write_targets(&self) -> Vec<WriteTarget> {
        let target = self.result_id().unwrap_or(self.source.id);
        vec![WriteTarget {
            layer_id: None,
            path: format!("/scenes/{target}"),
        }]
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.transition(project, false)
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.transition(project, true)
    }
}
