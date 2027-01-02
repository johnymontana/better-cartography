//! Scene-local display choices. A water mask is a horizontal coverage
//! attribute only. It never supplies a vertical level or rewrites the DEM.
use crate::{
    LayerId, LayerKind, Project, SceneId, VectorSource,
    command::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget},
    scene::Scene,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScenePalette {
    Linked,
    Alpine,
    Parchment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneAppearance {
    pub palette: ScenePalette,
    pub shaded: bool,
    pub water_layer: Option<LayerId>,
    pub water_visible: bool,
}

impl SceneAppearance {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.water_layer.is_some_and(|l| l.0.is_nil())
            || (self.water_visible && self.water_layer.is_none())
        {
            return Err("Select a water polygon layer before showing lake fill.".into());
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct SetSceneAppearance {
    scene: SceneId,
    revision: u64,
    before: Option<SceneAppearance>,
    after: Option<SceneAppearance>,
}

impl SetSceneAppearance {
    pub fn new(scene: &Scene, after: Option<SceneAppearance>) -> Self {
        Self {
            scene: scene.id,
            revision: scene.revision,
            before: scene.appearance,
            after,
        }
    }

    fn replace(&self, project: &mut Project, undo: bool) -> Result<(), CommandError> {
        let next = self
            .revision
            .checked_add(1)
            .ok_or_else(|| CommandError::Other("Scene revision exhausted.".into()))?;
        let scene = project
            .scenes
            .iter_mut()
            .find(|s| s.id == self.scene)
            .ok_or_else(|| CommandError::Other("Scene no longer exists.".into()))?;
        let (from, to, old, new) = if undo {
            (self.after, self.before, next, self.revision)
        } else {
            (self.before, self.after, self.revision, next)
        };
        if scene.revision != old || scene.appearance != from || from == to {
            return Err(CommandError::Other(
                "Scene appearance changed. Reload the scene first.".into(),
            ));
        }
        scene.appearance = to;
        scene.revision = new;
        project.refresh_schema_version();
        Ok(())
    }
}

impl Command for SetSceneAppearance {
    fn label(&self) -> String {
        "Change Scene Appearance".into()
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: None,
            path: format!("/scenes/{}/appearance", self.scene),
        }]
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let scene = project
            .scene(self.scene)
            .ok_or_else(|| CommandError::Other("Scene no longer exists.".into()))?;
        if project.lock_holder(scene.surface.layer).is_some() {
            return Err(CommandError::Other(
                "Unlock the terrain layer before changing this appearance.".into(),
            ));
        }
        if let Some(value) = self.after {
            value.validate().map_err(CommandError::Other)?;
            if !scene.surface.is_current(project) {
                return Err(CommandError::Other(
                    "Restore the original terrain layer before changing appearance.".into(),
                ));
            }
            if let Some(id) = value.water_layer
                && !matches!(
                    project.layer(id).map(|layer| &layer.kind),
                    Some(LayerKind::Vector {
                        source: VectorSource::Table { .. },
                        ..
                    })
                )
            {
                return Err(CommandError::Other(
                    "Choose an imported project polygon table for water.".into(),
                ));
            }
        }
        self.replace(project, false)
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.replace(project, true)
    }
}
