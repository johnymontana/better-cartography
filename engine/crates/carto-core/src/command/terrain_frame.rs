//! One reversible edit per complete camera gesture, reset or relink.
//! The scene itself is never a write target of a page-local edit.
use super::{ChangeFacet, ChangeSet, Command, CommandError};
mod label;
use crate::{
    Project, SceneId,
    art::{ArtId, ArtKind, terrain_frame},
    scene_mesh::SceneCamera,
    scene_view::SceneViewId,
};
pub use label::SetTerrainLabel;

#[derive(Debug)]
pub struct SetTerrainFrame {
    id: ArtId,
    before: ArtKind,
    after: ArtKind,
    view_revision: u64,
    requirements_revision: Option<(SceneId, u64)>,
    label: &'static str,
}

impl SetTerrainFrame {
    pub fn prepare(
        project: &Project,
        id: ArtId,
        scene_id: SceneId,
        view_id: SceneViewId,
        camera_override: Option<SceneCamera>,
    ) -> Result<Option<Self>, String> {
        check_lock(project, id)?;
        let node = project.art(id).ok_or("Terrain frame not found.")?;
        let ArtKind::TerrainFrame {
            w,
            h,
            scene_id: old_scene,
            view_id: old_view,
            ref labels,
            ref required_features,
            ..
        } = node.kind
        else {
            return Err("Choose a terrain frame.".into());
        };
        let after = ArtKind::TerrainFrame {
            w,
            h,
            scene_id,
            view_id,
            camera_override,
            labels: labels.clone(),
            required_features: required_features.clone(),
        };
        after.validate()?;
        let view_revision = terrain_frame::editable(project, &after)?;
        if node.kind == after {
            return Ok(None);
        }
        let label = if (old_scene, old_view) != (scene_id, view_id) {
            "Relink Terrain Frame"
        } else if camera_override.is_none() {
            "Reset Terrain Frame Camera"
        } else {
            "Edit Terrain Frame Camera"
        };
        Ok(Some(Self {
            id,
            before: node.kind.clone(),
            after,
            view_revision,
            requirements_revision: None,
            label,
        }))
    }

    /// Replace a frame's complete print brief in one undoable edit. A
    /// comparison by itself never calls this command. Clearing a broken
    /// requirement must not need the old vector layer or a terrain read.
    pub fn require(
        project: &Project,
        id: ArtId,
        ids: &[uuid::Uuid],
    ) -> Result<Option<Self>, String> {
        check_lock(project, id)?;
        let before = &project.art(id).ok_or("Terrain frame not found.")?.kind;
        let view_revision = terrain_frame::editable(project, before)?;
        let mut after = before.clone();
        let ArtKind::TerrainFrame {
            scene_id,
            required_features,
            ..
        } = &mut after
        else {
            return Err("Choose a terrain frame.".into());
        };
        if ids.len() > terrain_frame::MAX_REQUIRED_FEATURES {
            return Err("Require at most eight landmarks in one frame.".into());
        }
        let scene = project.scene(*scene_id).ok_or("Scene not found.")?;
        let mut updated = Vec::with_capacity(ids.len());
        for feature_id in ids {
            let f = scene
                .features
                .iter()
                .find(|f| {
                    f.id == *feature_id
                        && terrain_frame::TerrainRequirement::eligible(f)
                        && project.layer(f.layer).is_some()
                })
                .ok_or("Choose visible ground markers or areas from the frame’s scene.")?;
            let item = terrain_frame::TerrainRequirement::new(scene.id, f);
            if required_features
                .iter()
                .any(|prior| prior.feature_id == f.id && *prior != item)
            {
                return Err(
                    "Remove the changed requirement before selecting its replacement.".into(),
                );
            }
            updated.push(item);
        }
        *required_features = updated;
        after.validate()?;
        if *before == after {
            return Ok(None);
        }
        Ok(Some(Self {
            id,
            before: before.clone(),
            after,
            view_revision,
            requirements_revision: Some((scene.id, scene.revision)),
            label: "Set Required Terrain Features",
        }))
    }

    fn replace(
        &self,
        project: &mut Project,
        expected: &ArtKind,
        next: &ArtKind,
    ) -> Result<(), CommandError> {
        let node = project
            .art_mut(self.id)
            .filter(|n| n.kind == *expected)
            .ok_or_else(|| {
                CommandError::Other("The terrain frame changed. Review it again.".into())
            })?;
        node.kind.clone_from(next);
        if self.requirements_revision.is_some() {
            project.refresh_schema_version();
        }
        Ok(())
    }
}

fn check_lock(project: &Project, id: ArtId) -> Result<(), String> {
    if let Some(node) = project.effective_lock(id) {
        return Err(format!(
            "Unlock “{}” before editing the terrain frame.",
            node.name
        ));
    }
    Ok(())
}

impl Command for SetTerrainFrame {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }
    fn label(&self) -> String {
        self.label.into()
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        check_lock(project, self.id).map_err(CommandError::Other)?;
        if terrain_frame::editable(project, &self.after).map_err(CommandError::Other)?
            != self.view_revision
            || self.requirements_revision.is_some_and(|(id, revision)| {
                project
                    .scene(id)
                    .is_none_or(|scene| scene.revision != revision)
            })
        {
            return Err(CommandError::Other(
                "The saved view changed. Review the terrain frame again.".into(),
            ));
        }
        self.replace(project, &self.before, &self.after)
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        // Reverting a repair restores the original unresolved IDs.
        self.replace(project, &self.after, &self.before)
    }
}
