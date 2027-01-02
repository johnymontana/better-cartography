//! One delivery choice, tied to the transfer review. No grant or mode is
//! inferred from an existing geometry-only profile, or saved into the map.
use super::*;
use crate::{scene_surface::SceneSurface, scene_transfer::TransferPlan};
use carto_core::scene_feature::{SceneHeight, SceneRole};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlbMaterial {
    Baked,
    Relightable,
}

impl std::str::FromStr for GlbMaterial {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "baked" => Ok(Self::Baked),
            "relightable" => Ok(Self::Relightable),
            _ => Err("Choose baked or relightable."),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlbComponents {
    pub material: GlbMaterial,
    pub water: bool,
    pub routes: u32,
    pub route_vertices: u32,
    pub route_triangles: u32,
    /// Water draws the same terrain accessors with a separate alpha texture.
    pub water_vertices: u32,
    pub water_triangles: u32,
    pub texture_bytes: u64,
}

/// Private, in scene feature order. A layer can contain multiple routes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MaterialSelection {
    pub material: GlbMaterial,
    pub terrain: LayerId,
    pub water: Option<LayerId>,
    pub routes: Vec<LayerId>,
}

impl MaterialSelection {
    fn from_scene(
        scene: &Scene,
        settings: &ProfileSettings,
        material: GlbMaterial,
    ) -> Result<Self, SessionError> {
        let terrain = scene.surface.layer;
        let Some(style) = scene.appearance else {
            return Err(invalid(format!(
                "Terrain layer {terrain} has no material. Choose a scene palette before exporting."
            )));
        };
        let selected = |id| {
            settings
                .layers
                .iter()
                .any(|r| r.layer_id == id && r.mode != TransferMode::Omit)
        };
        let water = style
            .water_layer
            .filter(|&id| style.water_visible && selected(id));
        let mut routes = Vec::new();
        for f in scene
            .features
            .iter()
            .filter(|f| f.visible && !f.suppressed && selected(f.layer))
        {
            if f.role != SceneRole::Route
                || f.height != SceneHeight::Ground
                || water == Some(f.layer)
            {
                return Err(invalid(format!(
                    "Layer {} contains an unsupported object. Use only ground routes, or explicitly omit this layer.",
                    f.layer
                )));
            }
            routes.push(f.layer);
        }
        let result = Self {
            material,
            terrain,
            water,
            routes,
        };
        result.check_rules(settings)?;
        Ok(result)
    }

    fn check_rules(&self, settings: &ProfileSettings) -> Result<(), SessionError> {
        let includes = |id| {
            settings
                .layers
                .iter()
                .any(|r| r.layer_id == id && r.mode != TransferMode::Omit)
        };
        if settings.target != PublishTarget::Model
            || settings.units != PublishUnits::Metres
            || !includes(self.terrain)
            || self
                .water
                .is_some_and(|id| !includes(id) || id == self.terrain)
            || self.routes.len() > carto_core::scene_feature::MAX_FEATURES
            || self
                .routes
                .iter()
                .any(|&id| !includes(id) || Some(id) == self.water || id == self.terrain)
        {
            return Err(invalid(
                "Use a model profile in metres with required terrain and a transfer rule for every component.",
            ));
        }
        for rule in &settings.layers {
            let id = rule.layer_id;
            let allowed = if id == self.terrain {
                rule.mode == TransferMode::Preserve && rule.required
            } else if Some(id) == self.water {
                rule.mode == TransferMode::Bake
            } else if self.routes.contains(&id) {
                rule.mode == TransferMode::Preserve
            } else {
                rule.mode == TransferMode::Omit && !rule.required
            };
            if !allowed {
                return Err(invalid(format!(
                    "Review layer {id}. Preserve required terrain and visible ground routes, bake visible water, and explicitly omit other optional layers."
                )));
            }
        }
        Ok(())
    }

    fn scratch(&self, scene: &Scene, clip: Bbox) -> Result<u64, SessionError> {
        let (w, _) = sample_window(&scene.surface.grid, clip)?;
        geometry::textured_scratch_bytes(
            u64::from(w.width) * u64::from(w.height),
            self.water.is_some(),
            !self.routes.is_empty(),
        )
        .map_err(invalid)
    }

    pub(super) fn check_surface(&self, surface: &SceneSurface) -> Result<(), SessionError> {
        let terrain = self.terrain;
        let Some(texture) = &surface.textures else {
            return Err(invalid(format!(
                "Missing terrain texture for layer {terrain}."
            )));
        };
        let count = surface.heights_m.len();
        let pixels = match self.material {
            GlbMaterial::Baked => &texture.shaded_rgba,
            GlbMaterial::Relightable => &texture.land_albedo_rgba,
        };
        if texture.color_space != "sRGB" || pixels.len() != count * 4 {
            return Err(invalid(format!(
                "Missing or unregistered sRGB texture for layer {terrain}."
            )));
        }
        if let Some(water) = self.water {
            if texture.water_fingerprint.is_none()
                || texture.water_mask.len() != count
                || !texture.water_mask.iter().any(|&v| v != 0)
            {
                return Err(invalid(format!(
                    "Water layer {water} has no usable mask in this clip. Adjust the clip or explicitly omit the layer."
                )));
            }
        } else if texture.water_fingerprint.is_some() || texture.water_mask.iter().any(|&v| v != 0)
        {
            return Err(invalid("Unreviewed water in the material build."));
        }
        if surface.features.len() != self.routes.len() {
            return Err(invalid("The reviewed route selection changed."));
        }
        Ok(())
    }

    pub(super) fn writer_error(&self, message: String) -> SessionError {
        let route = message
            .strip_prefix("Route ")
            .and_then(|s| s.split_once(':'))
            .and_then(|(index, _)| index.parse::<usize>().ok())
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| self.routes.get(i));
        let id = match route {
            Some(id) => *id,
            None if message.starts_with("No water") => self.water.unwrap_or(self.terrain),
            None => self.terrain,
        };
        invalid(format!("Layer {id}. {message}"))
    }
}

impl Session {
    // Check layer roles and distribution restrictions against the saved
    // settings before resolving the geometry of any selected vector source.
    pub(crate) fn material_review(
        &self,
        scene_id: &str,
        profile_id: &str,
        revision: u64,
        material: GlbMaterial,
    ) -> Result<(MaterialSelection, TransferPlan), SessionError> {
        self.check_revision(Some(revision))?;
        let scene = target(&self.project, scene_id)?;
        let profile = scene
            .profiles
            .iter()
            .find(|p| p.id.to_string() == profile_id)
            .ok_or_else(|| invalid("Choose a model profile in this scene."))?;
        profile.settings.validate(scene).map_err(invalid)?;
        let selection = MaterialSelection::from_scene(scene, &profile.settings, material)?;
        selection.scratch(scene, profile.settings.clip)?;
        for rule in profile
            .settings
            .layers
            .iter()
            .filter(|r| r.mode != TransferMode::Omit)
        {
            let id = rule.layer_id;
            let mut current = Some(id);
            while let Some(layer_id) = current {
                let layer = self
                    .project
                    .layer(layer_id)
                    .ok_or_else(|| invalid(format!("Restore missing layer {layer_id}.")))?;
                if !layer.visible || layer.opacity <= 0. {
                    return Err(invalid(format!(
                        "Layer {id} is hidden. Show it and review again, or explicitly omit it."
                    )));
                }
                if layer_id == id {
                    let overrides = &layer.feature_overrides.layer;
                    if selection.water == Some(id) && overrides.values().any(|v| v.hidden)
                        || scene.features.iter().any(|f| {
                            f.layer == id
                                && f.visible
                                && !f.suppressed
                                && overrides.get(&f.key).is_some_and(|v| v.hidden)
                        })
                    {
                        return Err(invalid(format!(
                            "Layer {id} contains hidden selections. Review its visibility before export."
                        )));
                    }
                }
                current = self.project.locate(layer_id).and_then(|(parent, _)| parent);
            }
        }
        let plan = self.review_transfer(scene_id, profile, Some(&selection))?;
        Ok((selection, plan))
    }

    pub fn scene_material_plan(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        material: GlbMaterial,
    ) -> Result<TransferPlan, SessionError> {
        let (_, plan) = self.material_review(scene_id, profile_id, expected_revision, material)?;
        if plan.elements.iter().all(|item| item.blocker.is_none()) {
            self.resolve_scene_profile(scene_id, profile_id, expected_revision)?;
        }
        Ok(plan)
    }

    pub fn validate_scene_material(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        material: GlbMaterial,
    ) -> Result<BuildValidation, SessionError> {
        let (_, plan) = self.material_review(scene_id, profile_id, expected_revision, material)?;
        for item in plan.elements {
            if let Some(reason) = item.blocker {
                return Err(problem(
                    "/approval",
                    "permission",
                    format!("Layer {}. {reason}", item.layer_id),
                ));
            }
        }
        let resolved = self.resolve_scene_profile(scene_id, profile_id, expected_revision)?;
        Ok(BuildValidation {
            revision: expected_revision,
            fingerprint: resolved.fingerprint,
            artifact_limit: resolved.profile.settings.byte_limit.min(MAX_ARTIFACT_BYTES),
            dependencies: resolved.dependencies.len() as u32,
        })
    }

    pub fn capture_scene_material(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        material: GlbMaterial,
        approval: &TransferApproval,
        control: TerrainReadControl,
    ) -> Result<GlbBuild, SessionError> {
        control.check_cancelled()?;
        let transfer = self.authorize_scene_material(
            scene_id,
            profile_id,
            expected_revision,
            material,
            approval,
        )?;
        let scene = target(&self.project, scene_id)?;
        let settings = &transfer.resolved.profile.settings;
        let selection = MaterialSelection::from_scene(scene, settings, material)?;
        let scratch = selection.scratch(scene, settings.clip)?;
        let build = self.capture_glb_surface(
            scene_id,
            expected_revision,
            control,
            transfer.resolved,
            Some(selection.clone()),
        )?;
        Ok(GlbBuild {
            build,
            approval: approval.clone(),
            credits: transfer.manifest,
            scratch,
            selection: Some(selection),
        })
    }
}

impl GlbComponents {
    pub(super) fn decoded_bytes(&self, geometry: &GlbMetrics) -> u64 {
        // Water instances the same terrain accessors. Count their storage once.
        geometry
            .decoded_bytes
            .saturating_add(self.texture_bytes)
            .saturating_add(
                u64::from(self.route_vertices) * 24 + u64::from(self.route_triangles) * 12,
            )
    }

    pub(crate) fn record(
        &self,
        decisions: &mut serde_json::Value,
        warnings: &mut Vec<String>,
        selection: &MaterialSelection,
        geometry: &GlbMetrics,
    ) -> Result<(), SessionError> {
        use serde_json::json;
        decisions["bindings"] = serde_json::to_value(selection)?;
        decisions["warning_codes"] = json!(["private_registration"]);
        decisions["omitted"] = json!([
            "labels",
            "camera",
            "source attributes",
            "unselected objects"
        ]);
        decisions["decoded_bytes"] = json!(self.decoded_bytes(geometry));
        decisions["texture_color_space"] = json!("sRGB color, linear alpha");
        if self.material == GlbMaterial::Baked {
            decisions["warning_codes"] = json!(["private_registration", "unlit_fallback"]);
            warnings.push("Viewers without KHR_materials_unlit may apply extra lighting to baked color. Choose Relightable for new lights.".into());
        }
        if self.water {
            warnings.push("Water is a texture overlay with a 0.5 m display offset. It does not measure lake elevation.".into());
        }
        if self.routes > 0 {
            warnings.push("Route ribbons follow valid terrain, raised by 1 m for display. Source attributes are excluded.".into());
        }
        Ok(())
    }

    pub(super) fn check_receipt(
        &self,
        receipt: &BuildReceipt,
        geometry: &GlbMetrics,
        settings: &ProfileSettings,
        samples: u64,
    ) -> Result<(), SessionError> {
        let selection: MaterialSelection =
            serde_json::from_value(receipt.decisions["bindings"].clone())?;
        selection.check_rules(settings)?;
        let extra = u64::from(self.route_triangles) + u64::from(self.water_triangles);
        let water_mesh = if self.water {
            (geometry.vertices, geometry.triangles)
        } else {
            (0, 0)
        };
        if self.material != selection.material
            || self.water != selection.water.is_some()
            || self.water != receipt.water_fingerprint.is_some()
            || self.routes as usize != selection.routes.len()
            || self.texture_bytes != samples * 4 * (1 + u64::from(self.water))
            || (self.water_vertices, self.water_triangles) != water_mesh
            || self.routes == 0 && (self.route_vertices != 0 || self.route_triangles != 0)
            || u64::from(self.route_vertices) != u64::from(self.route_triangles) * 3
            || self.route_triangles < self.routes
            || extra + u64::from(geometry.triangles) > u64::from(settings.triangle_limit)
            || self.decoded_bytes(geometry) != receipt.decisions["decoded_bytes"]
            || self.decoded_bytes(geometry) - self.texture_bytes > receipt.artifact_bytes
        {
            return Err(invalid(
                "The embedded materials or component counts do not match the reviewed profile.",
            ));
        }
        Ok(())
    }
}
