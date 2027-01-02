//! Page-independent, authored 3D terrain scenes. Only the reference to a
//! particular generation of prepared elevation belongs here. No rendered
//! tiles, page coordinates, credentials or external file paths are copied.

pub mod links;

use std::collections::BTreeSet;
use std::{fmt, str::FromStr};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::command::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget};
use crate::terrain::{
    ProcessingGrid, TerrainLocation, TerrainSourceId, VerticalReference, VerticalUnit,
};
use crate::{Bbox, Crs, LayerId, LayerKind, Project};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct SceneId(pub Uuid);

impl SceneId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for SceneId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for SceneId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for SceneId {
    type Err = uuid::Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s).map(Self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneSource {
    pub id: TerrainSourceId,
    /// As acquired. The processing grid decodes heights into metres.
    pub vertical_unit: VerticalUnit,
    pub vertical_reference: VerticalReference,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SurfaceBinding {
    pub layer: LayerId,
    /// Processing coordinates are metres. This grid also defines the
    /// coordinate system of the crop even after a map projection change.
    pub grid: ProcessingGrid,
    /// Ordered in original-elevation mosaic order.
    #[schemars(length(min = 1, max = 1024))]
    pub sources: Vec<SceneSource>,
    /// Content identity of the prepared elevation inputs, independent of
    /// layer names, visibility, shading and the current map viewport.
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub generation: String,
}

impl SurfaceBinding {
    pub fn from_layer(project: &Project, layer: LayerId) -> Result<Self, String> {
        let selected = project.layer(layer).ok_or("Terrain layer is missing.")?;
        let LayerKind::Terrain { document } = &selected.kind else {
            return Err("Choose a prepared terrain layer.".into());
        };
        document.validate_storage().map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        })?;
        let (Some(processing), Some(preprocessing)) =
            (&document.processing, &document.preprocessing)
        else {
            return Err("Prepare the terrain grid and elevation sources first.".into());
        };

        // Keys include the full physical decoding and the ordered dependency
        // manifests. A styling-only edit must not detach the surface.
        let mut digest = Sha256::new();
        digest.update(b"carto-scene-surface-v1\0");
        serde_json::to_writer(&mut digest, &(&processing.grid, preprocessing))
            .map_err(|error| error.to_string())?;
        let mut sources = Vec::with_capacity(document.sources.len());
        for source in &document.sources {
            let (Some(revision), Some(prepared), Some(_)) = (
                &source.revision,
                &source.preparation,
                source.band.sample_type,
            ) else {
                return Err("Prepare all terrain sources before creating a scene.".into());
            };
            let tile_decode = match &source.location {
                TerrainLocation::LegacyRaster { .. } => {
                    return Err("Resolve legacy raster inputs as prepared elevation first.".into());
                }
                TerrainLocation::TerrainTiles {
                    encoding,
                    tile_size,
                    ..
                } => Some((encoding, tile_size)),
                _ => None,
            };
            serde_json::to_writer(
                &mut digest,
                &(
                    source.id,
                    revision,
                    &source.horizontal_crs,
                    source.geo_transform,
                    source.size,
                    &source.band,
                    prepared,
                    tile_decode,
                ),
            )
            .map_err(|error| error.to_string())?;
            sources.push(SceneSource {
                id: source.id,
                vertical_unit: source.band.vertical_unit,
                vertical_reference: source.band.vertical_reference.clone(),
            });
        }
        let binding = Self {
            layer,
            grid: processing.grid.clone(),
            sources,
            generation: format!("{:x}", digest.finalize()),
        };
        binding.validate()?;
        Ok(binding)
    }

    /// The full footprint of a validated grid, including outer cell edges.
    pub fn extent(&self) -> Bbox {
        self.grid.extent_unchecked()
    }

    /// Compare durable metadata only. No external asset is opened on load.
    /// Unavailable or replaced sources leave the authored binding intact.
    pub fn is_current(&self, project: &Project) -> bool {
        Self::from_layer(project, self.layer).is_ok_and(|current| current == *self)
    }

    fn validate(&self) -> Result<(), String> {
        self.grid.validate().map_err(|e| e.to_string())?;
        if self.layer.0.is_nil()
            || !(1..=1024).contains(&self.sources.len())
            || self.generation.len() != 64
            || !self
                .generation
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("Invalid scene terrain binding or source generation.".into());
        }
        let mut ids = BTreeSet::new();
        for source in &self.sources {
            if source.id.0.is_nil() || !ids.insert(source.id) {
                return Err("Scene elevation source IDs must be nonempty and unique.".into());
            }
            if source.vertical_unit == VerticalUnit::Unknown
                || matches!(&source.vertical_reference, VerticalReference::Named { name }
                    if name.trim().is_empty() || name.chars().any(char::is_control))
            {
                return Err("Invalid scene elevation unit or vertical reference.".into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub id: SceneId,
    #[schemars(length(min = 1, max = 256))]
    pub name: String,
    #[schemars(range(min = 1))]
    pub revision: u64,
    pub surface: SurfaceBinding,
    /// Back to front in scene order. New map layers stay out by default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1, max = 64))]
    pub features: Vec<crate::scene_feature::SceneFeature>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "crate::scene_appearance::SceneAppearance")]
    pub appearance: Option<crate::scene_appearance::SceneAppearance>,
    /// Display CRS captured on creation, distinct from the metric grid CRS.
    pub project_crs: Crs,
    /// Within surface.grid, in its processing coordinates.
    pub crop: Bbox,
    #[schemars(extend("exclusiveMinimum" = 0))]
    pub style_scale_denominator: f64,
    /// Omitted on writer 32. A registry always owns at least one saved pose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "crate::scene_view::SceneViews")]
    pub views: Option<crate::scene_view::SceneViews>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1, max = 128))]
    pub profiles: Vec<crate::scene_profile::PublishProfile>,
}

pub fn validate_scene_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 256
        || name.trim() != name
        || name.chars().any(char::is_control)
    {
        return Err(
            "Use a scene name of 1–256 printable bytes without surrounding whitespace.".into(),
        );
    }
    Ok(())
}

fn check_lock(project: &Project, layer: LayerId) -> Result<(), String> {
    if project.lock_holder(layer).is_some() {
        return Err("Unlock the terrain layer and its groups before creating a scene.".into());
    }
    Ok(())
}

impl Scene {
    pub fn new(
        project: &Project,
        layer: LayerId,
        name: String,
        crop: Option<Bbox>,
        style_scale_denominator: f64,
    ) -> Result<Self, String> {
        check_lock(project, layer)?;
        links::distinct_name(project, None, &name)?;
        let surface = SurfaceBinding::from_layer(project, layer)?;
        let scene = Self {
            id: SceneId::new(),
            name,
            revision: 1,
            appearance: None,
            features: Vec::new(),
            project_crs: project.crs.clone(),
            crop: crop.unwrap_or_else(|| surface.extent()),
            surface,
            style_scale_denominator,
            views: None,
            profiles: vec![],
        };
        scene.validate()?;
        Ok(scene)
    }

    fn validate(&self) -> Result<(), String> {
        validate_scene_name(&self.name)?;
        self.surface.validate()?;
        crate::scene_feature::validate_features(&self.features)?;
        if let Some(appearance) = &self.appearance {
            appearance.validate()?;
        }
        if self.id.0.is_nil() || self.revision == 0 {
            return Err("Invalid scene ID or revision.".into());
        }
        if !self.style_scale_denominator.is_finite() || self.style_scale_denominator <= 0. {
            return Err("Scene style scale requires a positive finite denominator.".into());
        }
        if matches!(&self.project_crs, Crs::Epsg { code: 0 })
            || matches!(&self.project_crs, Crs::Proj { definition } if definition.trim().is_empty())
        {
            return Err("Scene project CRS is missing or invalid.".into());
        }
        let full = self.surface.extent();
        if !self.crop.is_valid()
            || self.crop.min_x < full.min_x
            || self.crop.min_y < full.min_y
            || self.crop.max_x > full.max_x
            || self.crop.max_y > full.max_y
        {
            return Err(
                "Scene crop needs finite increasing bounds inside the prepared grid.".into(),
            );
        }
        Ok(())
    }
}

impl Project {
    pub fn scene(&self, id: SceneId) -> Option<&Scene> {
        self.scenes.iter().find(|scene| scene.id == id)
    }
}

pub(crate) fn validate_scenes(scenes: &[Scene]) -> Result<(), String> {
    let mut ids = BTreeSet::new();
    let mut views = BTreeSet::new();
    let mut profiles = BTreeSet::new();
    for scene in scenes {
        if !ids.insert(scene.id) {
            return Err("Duplicate scene ID.".into());
        }
        scene.validate()?;
        crate::scene_profile::validate_profiles(scene, &mut profiles)?;
        if let Some(registry) = &scene.views {
            registry.validate(scene.crop, &mut views)?;
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct CreateScene(Scene);

impl CreateScene {
    pub fn new(scene: Scene) -> Self {
        Self(scene)
    }
}

impl Command for CreateScene {
    fn label(&self) -> String {
        "Create 3D Scene".into()
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: None,
            path: format!("/scenes/{}", self.0.id),
        }]
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let scene = &self.0;
        links::distinct_name(project, None, &scene.name).map_err(CommandError::Other)?;
        scene.validate().map_err(CommandError::Other)?;
        check_lock(project, scene.surface.layer).map_err(CommandError::Other)?;
        if project.scene(scene.id).is_some() {
            return Err(CommandError::Other("Duplicate scene ID.".into()));
        }
        if scene.revision != 1
            || !scene.profiles.is_empty()
            || scene.views.is_some()
            || scene.appearance.is_some()
            || !scene.features.is_empty()
            || scene.project_crs != project.crs
            || !scene.surface.is_current(project)
        {
            return Err(CommandError::Other(
                "The scene or prepared terrain changed. Review it again.".into(),
            ));
        }
        crate::derived::validate_identities(&project.layers).map_err(CommandError::Other)?;
        project.scenes.push(scene.clone());
        project.refresh_schema_version();
        Ok(())
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if project.scenes.last() != Some(&self.0) {
            return Err(CommandError::Other("The created scene changed.".into()));
        }
        crate::art::terrain_frame::check_unused(project, self.0.id, None)
            .map_err(CommandError::Other)?;
        project.scenes.pop();
        project.refresh_schema_version();
        Ok(())
    }
}

#[derive(Debug)]
pub struct RenameScene {
    id: SceneId,
    name: String,
    previous: Option<(String, u64)>,
}

impl RenameScene {
    pub fn new(id: SceneId, name: String) -> Self {
        Self {
            id,
            name,
            previous: None,
        }
    }

    fn scene<'a>(&self, project: &'a mut Project) -> Result<&'a mut Scene, CommandError> {
        project
            .scenes
            .iter_mut()
            .find(|scene| scene.id == self.id)
            .ok_or_else(|| CommandError::Other("Scene not found.".into()))
    }
}

impl Command for RenameScene {
    fn label(&self) -> String {
        "Rename 3D Scene".into()
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: None,
            path: format!("/scenes/{}/name", self.id),
        }]
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        validate_scene_name(&self.name).map_err(CommandError::Other)?;
        links::distinct_name(project, Some(self.id), &self.name).map_err(CommandError::Other)?;
        let scene = self.scene(project)?;
        if self.name == scene.name {
            return Err(CommandError::Other(
                "The scene already has this name.".into(),
            ));
        }
        let revision = scene
            .revision
            .checked_add(1)
            .ok_or_else(|| CommandError::Other("Scene revision exhausted.".into()))?;
        self.previous = Some((
            std::mem::replace(&mut scene.name, self.name.clone()),
            scene.revision,
        ));
        scene.revision = revision;
        Ok(())
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let scene = self.scene(project)?;
        let Some((name, revision)) = &self.previous else {
            return Err(CommandError::Other("Scene has no previous name.".into()));
        };
        if scene.name != self.name || scene.revision != revision + 1 {
            return Err(CommandError::Other("The renamed scene changed.".into()));
        }
        scene.name.clone_from(name);
        scene.revision = *revision;
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod view_tests;

#[cfg(test)]
mod links_tests;
