//! Portable publishing intent. A fingerprint marks the exact inputs the
//! author reviewed, never a promise that a file was built or remains on disk.
use crate::{
    Bbox, LayerId, Project, SceneId,
    command::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget},
    scene::{Scene, validate_scene_name},
    scene_view::{ScenePose, SceneViewId},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishTarget {
    Model,
    Page,
    Web,
    Relief,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishUnits {
    Metres,
    Inches,
    Millimetres,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishQuality {
    Draft,
    Final,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransferMode {
    Preserve,
    Bake,
    Approximate,
    Sidecar,
    Omit,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransferRule {
    pub layer_id: LayerId,
    pub required: bool,
    pub mode: TransferMode,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishSize {
    pub width: f64,
    pub height: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ppi: Option<u32>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileSettings {
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    pub target: PublishTarget,
    pub units: PublishUnits,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<PublishSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_id: Option<SceneViewId>,
    /// Always in the terrain processing grid, independent of destination units.
    pub clip: Bbox,
    #[schemars(range(min = 0.5, max = 4.0))]
    pub height_factor: f64,
    pub pivot_m: f64,
    pub quality: PublishQuality,
    #[schemars(range(min = 1, max = 8589934592_u64))]
    pub byte_limit: u64,
    #[schemars(range(min = 1, max = 20000000))]
    pub triangle_limit: u32,
    #[schemars(length(min = 1, max = 512))]
    pub layers: Vec<TransferRule>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishProfile {
    pub id: Uuid,
    #[schemars(length(min = 1, max = 256))]
    pub name: String,
    #[schemars(range(min = 1))]
    pub revision: u64,
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub fingerprint: String,
    pub settings: ProfileSettings,
}

impl PublishTarget {
    pub fn units(self) -> PublishUnits {
        match self {
            Self::Page => PublishUnits::Inches,
            Self::Relief => PublishUnits::Millimetres,
            Self::Model | Self::Web => PublishUnits::Metres,
        }
    }
}

impl ProfileSettings {
    pub fn validate(&self, scene: &Scene) -> Result<Option<ScenePose>, String> {
        if self.version != 1 {
            return Err(
                "Unsupported profile version. Recreate the profile using version 1.".into(),
            );
        }
        let size_ok = match (self.target, &self.size) {
            (PublishTarget::Page | PublishTarget::Relief, Some(size)) => {
                let bounded = |v: f64| v.is_finite() && (0.01..=10000.).contains(&v);
                bounded(size.width)
                    && bounded(size.height)
                    && if self.target == PublishTarget::Page {
                        size.ppi.is_some_and(|p| (1..=9600).contains(&p))
                    } else {
                        size.ppi.is_none()
                    }
            }
            (PublishTarget::Model | PublishTarget::Web, None) => true,
            _ => false,
        };
        if !size_ok {
            return Err("Choose finite physical dimensions for pages and relief, plus a page resolution in ppi. Omit physical sizes for model and web.".into());
        }
        if self.units != self.target.units() {
            return Err(
                "Use inches for the page, millimetres for relief or metres for models and web."
                    .into(),
            );
        }
        let pose = self
            .view_id
            .map(|id| {
                scene
                    .views
                    .as_ref()
                    .and_then(|r| r.get(id))
                    .map(|v| v.pose)
                    .ok_or("Choose a saved view from this scene.")
            })
            .transpose()?;
        match self.target {
            PublishTarget::Page | PublishTarget::Web if pose.is_none() => {
                return Err("Choose a saved view for the page or web presentation.".into());
            }
            PublishTarget::Relief if pose.is_some() => {
                return Err("A physical relief uses its crop, without a camera.".into());
            }
            _ => {}
        }
        let clip = self.clip;
        let full = scene.crop;
        if !clip.is_valid()
            || clip.min_x < full.min_x
            || clip.max_x > full.max_x
            || clip.min_y < full.min_y
            || clip.max_y > full.max_y
        {
            return Err("Choose increasing clip bounds inside the scene in grid metres.".into());
        }
        if !(0.5..=4.).contains(&self.height_factor) || !self.pivot_m.is_finite() {
            return Err("Use 0.5–4× height and a finite elevation pivot in metres.".into());
        }
        if !(1..=8_589_934_592).contains(&self.byte_limit)
            || !(1..=20_000_000).contains(&self.triangle_limit)
        {
            return Err("Set positive limits of up to 8 GiB and 20 million triangles.".into());
        }
        let mut ids = BTreeSet::new();
        if !(1..=512).contains(&self.layers.len())
            || self
                .layers
                .iter()
                .any(|r| r.layer_id.0.is_nil() || !ids.insert(r.layer_id))
        {
            return Err("Choose one rule per layer and at most 512 layers.".into());
        }
        if self
            .layers
            .iter()
            .any(|r| r.required && r.mode == TransferMode::Omit)
        {
            return Err(
                "A required layer cannot be omitted. Change its transfer rule first.".into(),
            );
        }
        Ok(pose)
    }
}

pub(crate) fn validate_profiles(scene: &Scene, ids: &mut BTreeSet<Uuid>) -> Result<(), String> {
    let mut names = BTreeSet::new();
    if scene.profiles.len() > 128 {
        return Err("Keep at most 128 publishing profiles in one scene.".into());
    }
    for p in &scene.profiles {
        validate_scene_name(&p.name)?;
        if p.id.is_nil()
            || !ids.insert(p.id)
            || p.revision == 0
            || !names.insert(p.name.to_lowercase())
        {
            return Err(
                "Choose distinct publishing profile names, IDs and positive revisions.".into(),
            );
        }
        if p.fingerprint.len() != 64
            || !p
                .fingerprint
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("Invalid publishing profile fingerprint.".into());
        }
        p.settings.validate(scene)?;
    }
    Ok(())
}

#[derive(Debug)]
pub struct ChangeSceneProfiles {
    scene: SceneId,
    revision: u64,
    before: Vec<PublishProfile>,
    after: Vec<PublishProfile>,
}

impl ChangeSceneProfiles {
    pub fn new(scene: &Scene, after: Vec<PublishProfile>) -> Self {
        Self {
            scene: scene.id,
            revision: scene.revision,
            before: scene.profiles.clone(),
            after,
        }
    }
    fn change(&self, project: &mut Project, undo: bool) -> Result<(), CommandError> {
        let next = self
            .revision
            .checked_add(1)
            .ok_or_else(|| CommandError::Other("Scene revision exhausted.".into()))?;
        let (from, to, old, new) = if undo {
            (&self.after, &self.before, next, self.revision)
        } else {
            (&self.before, &self.after, self.revision, next)
        };
        let mut ids = project
            .scenes
            .iter()
            .filter(|s| s.id != self.scene)
            .flat_map(|s| s.profiles.iter().map(|p| p.id))
            .collect();
        let scene = project
            .scenes
            .iter_mut()
            .find(|s| s.id == self.scene)
            .ok_or_else(|| CommandError::Other("Scene removed. Review profiles again.".into()))?;
        if scene.revision != old || &scene.profiles != from || from == to {
            return Err(CommandError::Other(
                "Scene changed. Review profiles again.".into(),
            ));
        }
        let mut candidate = scene.clone();
        candidate.profiles.clone_from(to);
        validate_profiles(&candidate, &mut ids).map_err(CommandError::Other)?;
        scene.profiles = candidate.profiles;
        scene.revision = new;
        project.refresh_schema_version();
        Ok(())
    }
}
impl Command for ChangeSceneProfiles {
    fn label(&self) -> String {
        "Edit Scene Publishing Profiles".into()
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: None,
            path: format!("/scenes/{}/profiles", self.scene),
        }]
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.change(p, false)
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.change(p, true)
    }
}
