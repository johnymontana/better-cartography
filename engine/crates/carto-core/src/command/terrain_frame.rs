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
            label,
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
