//! Explicit scene bindings. Source SQL and physical coordinates stay in the
//! originating project. Row numbers and generated triangles are never keys.
use crate::{
    LayerId, LayerKind, Project, SceneId, VectorSource,
    command::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget},
    scene::Scene,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_FEATURES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneRole {
    Marker,
    Route,
    Area,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum SceneHeight {
    Ground,
    Relative { metres: f64 },
    Absolute { metres: f64 },
}

impl SceneHeight {
    pub fn validate(self) -> Result<(), String> {
        match self {
            Self::Ground => Ok(()),
            Self::Relative { metres } | Self::Absolute { metres }
                if metres.is_finite() && metres.abs() <= 100_000. =>
            {
                Ok(())
            }
            _ => Err("Use a finite height in metres between −100000 and 100000.".into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneFeature {
    pub id: Uuid,
    pub layer: LayerId,
    pub key_column: String,
    pub key: String,
    pub geometry_hash: String,
    pub source_version: String,
    pub role: SceneRole,
    pub height: SceneHeight,
    pub style_scale_denominator: f64,
    pub visible: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suppressed: bool,
    /// Easting, northing in the scene grid, independent of triangle topology.
    pub anchor: [f64; 2],
}

pub fn validate_key(column: &str, key: &str) -> Result<(), String> {
    if column.trim().is_empty()
        || column.len() > 256
        || column.eq_ignore_ascii_case("rowid")
        || column.chars().any(char::is_control)
        || key.trim().is_empty()
        || key.chars().any(char::is_control)
        || key.len() > crate::feature_override::MAX_KEY_BYTES
    {
        return Err("Choose a persistent source column and a nonempty feature key. Row numbers cannot be used.".into());
    }
    Ok(())
}

pub(crate) fn validate_features(features: &[SceneFeature]) -> Result<(), String> {
    if features.len() > MAX_FEATURES {
        return Err(format!(
            "A scene supports up to {MAX_FEATURES} selected features."
        ));
    }
    let hash = |s: &str| {
        s.len() == 64
            && s.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    };
    for (i, f) in features.iter().enumerate() {
        validate_key(&f.key_column, &f.key)?;
        f.height.validate()?;
        if f.id.is_nil()
            || f.layer.0.is_nil()
            || !hash(&f.geometry_hash)
            || !hash(&f.source_version)
            || !f.style_scale_denominator.is_finite()
            || f.style_scale_denominator <= 0.
            || !f.anchor.iter().all(|v| v.is_finite())
            || (f.role == SceneRole::Area && f.height != SceneHeight::Ground)
        {
            return Err("Invalid scene feature or height. Areas must drape on the terrain.".into());
        }
        if features[..i].iter().any(|p| {
            p.id == f.id || (p.layer == f.layer && p.key_column == f.key_column && p.key == f.key)
        }) {
            return Err("This feature is already included in the scene.".into());
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct SetSceneFeatures {
    scene: SceneId,
    revision: u64,
    before: Vec<SceneFeature>,
    after: Vec<SceneFeature>,
}

impl SetSceneFeatures {
    pub fn new(scene: &Scene, after: Vec<SceneFeature>) -> Self {
        Self {
            scene: scene.id,
            revision: scene.revision,
            before: scene.features.clone(),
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
            (&self.after, &self.before, next, self.revision)
        } else {
            (&self.before, &self.after, self.revision, next)
        };
        if scene.revision != old || &scene.features != from || from == to {
            return Err(CommandError::Other(
                "The scene selection changed. Review it again.".into(),
            ));
        }
        scene.features.clone_from(to);
        scene.revision = new;
        project.refresh_schema_version();
        Ok(())
    }
}

impl Command for SetSceneFeatures {
    fn label(&self) -> String {
        "Edit Scene Layers".into()
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: None,
            path: format!("/scenes/{}/features", self.scene),
        }]
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        validate_features(&self.after).map_err(CommandError::Other)?;
        let scene = project
            .scene(self.scene)
            .ok_or_else(|| CommandError::Other("Scene no longer exists.".into()))?;
        if project.lock_holder(scene.surface.layer).is_some() {
            return Err(CommandError::Other(
                "Unlock this terrain before editing scene layers.".into(),
            ));
        }
        for feature in self
            .after
            .iter()
            .filter(|f| f.visible && !f.suppressed && !self.before.contains(f))
        {
            if !matches!(
                project.layer(feature.layer).map(|l| &l.kind),
                Some(LayerKind::Vector {
                    source: VectorSource::Table { .. },
                    ..
                })
            ) {
                return Err(CommandError::Other(
                    "Choose a project vector table for this feature.".into(),
                ));
            }
        }
        self.replace(project, false)
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.replace(project, true)
    }
}
