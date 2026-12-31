//! A scene stores choices, never terrain pixels. Resolve the current linked
//! pipeline and all polygon dependencies for each verified surface read.
use crate::{
    DataVersion, Session, SessionError, scene_surface::SceneSurface, terrain_masks,
    terrain_source::problem,
};
use carto_core::{
    LayerKind, SceneId, VectorSource,
    scene::Scene,
    scene_appearance::{SceneAppearance, ScenePalette, SetSceneAppearance},
    terrain::{TerrainDocument, TerrainOperation},
};
#[cfg(test)]
use carto_data::Database;
use carto_data::{db::PendingDatabase, terrain::vector_masks::VectorMaskRequest};
use serde::Serialize;

#[cfg(test)]
mod tests;
mod textures;
pub(crate) use textures::pass as resolve_profile_style;
pub(crate) const LAKE_SRGB: [f64; 4] = [0.205, 0.517, 0.684, 1.];

#[derive(Debug, Clone, Serialize)]
pub struct SceneMaskSource {
    pub layer_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SceneAppearanceInfo {
    pub revision: u64,
    pub palette: String,
    pub shaded: bool,
    pub water_layer_id: Option<String>,
    pub water_visible: bool,
    pub candidates: Vec<SceneMaskSource>,
    pub warnings: Vec<String>,
}

/// Straight RGBA8, sRGB. Both texture passes and the linear coverage mask
/// share the exact dimensions and grid centres of the scene surface.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneTextures {
    pub color_space: String,
    /// Unlit terrain before the optional lake overlay. A material can use
    /// this and water_mask independently when a shoreline is replaced.
    pub land_albedo_rgba: Vec<u8>,
    /// The complete unlit scene including the selected lake fill.
    pub albedo_rgba: Vec<u8>,
    pub shaded_rgba: Vec<u8>,
    pub water_mask: Vec<u8>,
    /// Geometry dependency, independent of the current camera or light.
    pub water_fingerprint: Option<String>,
    pub warnings: Vec<String>,
    #[serde(skip)]
    data: Option<DataVersion>,
}

pub(crate) struct AppearanceCapture {
    document: TerrainDocument,
    style: SceneAppearance,
    db: Option<PendingDatabase>,
    version: Option<DataVersion>,
    requests: Vec<VectorMaskRequest>,
    water: Option<usize>,
    warnings: Vec<String>,
}

fn warnings(document: &TerrainDocument, style: SceneAppearance) -> Vec<String> {
    let mut messages = Vec::new();
    if style.water_visible {
        messages.push("Water is a polygon color mask. Lake levels are unverified and the terrain keeps its measured heights.".into());
    }
    let enabled = || {
        document
            .pipeline
            .nodes
            .iter()
            .filter(|n| n.enabled)
            .map(|n| &n.operation)
    };
    if enabled().any(|op| {
        matches!(
            op,
            TerrainOperation::LegacyUnresolved { .. }
                | TerrainOperation::LegacyUnresolvedPipeline { .. }
        )
    }) {
        messages.push("Unsupported terrain effects. Replace legacy nodes in Map before previewing this scene.".into());
    }
    if style.palette == ScenePalette::Linked
        && enabled().any(|op| matches!(op, TerrainOperation::ShadeToColorV1 { .. }))
    {
        messages.push("The map has a shade-only pass. Its neutral color is preserved. Choose Alpine or Parchment for elevation tint.".into());
    }
    if !enabled().any(|op| {
        matches!(
            op,
            TerrainOperation::ShadeToColorV1 { .. } | TerrainOperation::ModulateColorV1 { .. }
        )
    }) {
        messages.push(
            "No relief shading is defined in the terrain recipe. Both passes use the unlit color."
                .into(),
        );
    }
    messages
}

impl Session {
    fn appearance_scene(&self, id: &str) -> Result<&Scene, SessionError> {
        id.parse::<SceneId>()
            .ok()
            .and_then(|id| self.project.scene(id))
            .ok_or_else(|| problem("/scene_id", "missing_target", "3D scene not found."))
    }

    pub fn scene_appearance(&self, scene_id: &str) -> Result<SceneAppearanceInfo, SessionError> {
        let scene = self.appearance_scene(scene_id)?;
        let mut messages = Vec::new();
        if let Some(style) = scene.appearance {
            if let Some(LayerKind::Terrain { document }) =
                self.project.layer(scene.surface.layer).map(|l| &l.kind)
            {
                messages = warnings(document, style);
            }
            if let Some(id) = style.water_layer
                && terrain_masks::request(&self.project, id, None).is_err()
            {
                messages.push("The saved water source is missing. Restore it or choose another polygon layer.".into());
            }
        }
        // Metadata only. The worker validates actual polygon types and rings
        // in a single database snapshot, never scanning tables under lock.
        fn tables(layers: &[carto_core::Layer], out: &mut Vec<SceneMaskSource>) {
            for layer in layers {
                match &layer.kind {
                    LayerKind::Group { children } => tables(children, out),
                    LayerKind::Vector {
                        source: VectorSource::Table { .. },
                        ..
                    } => {
                        out.push(SceneMaskSource {
                            layer_id: layer.id.to_string(),
                            name: layer.name.clone(),
                        });
                    }
                    _ => (),
                }
            }
        }
        let mut candidates = Vec::new();
        tables(&self.project.layers, &mut candidates);
        Ok(SceneAppearanceInfo {
            revision: self.revision(),
            palette: match scene.appearance.map(|a| a.palette) {
                Some(ScenePalette::Alpine) => "alpine",
                Some(ScenePalette::Parchment) => "parchment",
                Some(ScenePalette::Linked) => "linked",
                None => "original",
            }
            .into(),
            shaded: scene.appearance.is_none_or(|s| s.shaded),
            water_layer_id: scene
                .appearance
                .and_then(|s| s.water_layer)
                .map(|id| id.to_string()),
            water_visible: scene.appearance.is_some_and(|s| s.water_visible),
            candidates,
            warnings: messages,
        })
    }

    pub fn set_scene_appearance(
        &mut self,
        scene_id: &str,
        palette: &str,
        shaded: bool,
        water_layer_id: Option<&str>,
        water_visible: bool,
        expected_revision: u64,
    ) -> Result<bool, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let scene = self.appearance_scene(scene_id)?;
        self.check_unlocked(scene.surface.layer)?;
        let style = if palette == "original" {
            if water_layer_id.is_some() || water_visible || !shaded {
                return Err(problem(
                    "/palette",
                    "conflict",
                    "Reset clears all scene appearance choices.",
                ));
            }
            None
        } else {
            let palette = match palette {
                "linked" => ScenePalette::Linked,
                "alpine" => ScenePalette::Alpine,
                "parchment" => ScenePalette::Parchment,
                _ => {
                    return Err(problem(
                        "/palette",
                        "format",
                        "Choose linked, alpine, parchment or original.",
                    ));
                }
            };
            let water_layer = water_layer_id
                .map(|raw| {
                    let layer = self.existing_layer(raw)?;
                    terrain_masks::request(&self.project, layer, None).map_err(|_| {
                        problem(
                            "/water_layer_id",
                            "type",
                            "Choose an imported polygon table for water.",
                        )
                    })?;
                    Ok::<_, SessionError>(layer)
                })
                .transpose()?;
            if water_visible && water_layer.is_none() {
                return Err(problem(
                    "/water_layer_id",
                    "missing_target",
                    "Select the lake polygon layer before enabling fill.",
                ));
            }
            Some(SceneAppearance {
                palette,
                shaded,
                water_layer,
                water_visible,
            })
        };
        if scene.appearance == style {
            return Ok(false);
        }
        self.commit_scene_edit(Box::new(SetSceneAppearance::new(scene, style)))?;
        Ok(true)
    }

    pub(crate) fn capture_scene_appearance(
        &self,
        scene: &Scene,
        document: &TerrainDocument,
    ) -> Result<Option<AppearanceCapture>, SessionError> {
        let Some(style) = scene.appearance else {
            return Ok(None);
        };
        let mut requests = terrain_masks::describe_terrain_masks(&self.project, document)?;
        let water = if let Some(layer) = style.water_layer.filter(|_| style.water_visible) {
            let request = terrain_masks::request(&self.project, layer, None)?;
            let index = requests
                .iter()
                .position(|r| *r == request)
                .unwrap_or_else(|| {
                    requests.push(request);
                    requests.len() - 1
                });
            Some(index)
        } else {
            None
        };
        let (db, version) = if requests.is_empty() {
            (None, None)
        } else {
            (
                Some(
                    self.db
                        .as_ref()
                        .ok_or(SessionError::NoDatabase)?
                        .pending_clone()?,
                ),
                self.mask_version(),
            )
        };
        let mut document = document.clone();
        document.map_scale_denominator = Some(scene.style_scale_denominator);
        let warnings = warnings(&document, style);
        Ok(Some(AppearanceCapture {
            document,
            style,
            db,
            version,
            requests,
            water,
            warnings,
        }))
    }

    pub(crate) fn check_scene_appearance(
        &self,
        surface: &SceneSurface,
    ) -> Result<(), SessionError> {
        if let Some(texture) = &surface.textures
            && texture.data.is_some()
            && texture.data != self.mask_version()
        {
            return Err(SessionError::Other(
                "Polygon data changed. Refresh the scene before using this texture.".into(),
            ));
        }
        Ok(())
    }
}
