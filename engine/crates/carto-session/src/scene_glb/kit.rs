//! Artist kits always start from the authorized, relightable terrain model.
//! The author chooses any location disclosure separately for this delivery.
use super::*;
use crate::{
    scene_surface::{SceneSurface, build::BuildArtifact},
    scene_transfer::{TransferPlan, approve},
};

mod manifest;
pub(crate) use manifest::{ALLOWED, KitManifest};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KitOptions {
    pub geographic: bool,
    pub height: bool,
    pub normals: bool,
    pub occlusion: bool,
    pub camera: bool,
    pub annotations: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KitReport {
    pub options: KitOptions,
    pub width: u32,
    pub height: u32,
    pub spacing_m: f64,
    pub height_factor: f64,
    pub vertices: u32,
    pub triangles: u32,
    pub routes: u32,
    pub water: bool,
    pub artifact_bytes: u64,
    pub files: Vec<BuildArtifact>,
    pub omissions: Vec<String>,
    pub manifest_sha256: String,
}

impl KitOptions {
    fn validate(self, routes: bool) -> Result<(), SessionError> {
        if self.height && !self.geographic {
            return Err(invalid(
                "The height GeoTIFF reveals the location. Authorize geographic sharing separately or remove the height file.",
            ));
        }
        if self.annotations && !routes {
            return Err(invalid(
                "Route captions require an authorized ground route. Other annotations cannot be transferred.",
            ));
        }
        Ok(())
    }

    fn describe(self) -> String {
        let mut included = vec![
            "relightable GLB",
            "unshaded tint",
            "validity mask",
            "handoff manifest",
        ];
        if self.height {
            included.push("original height GeoTIFF");
        }
        if self.normals {
            included.push("model-space normals");
        }
        if self.occlusion {
            included.push("local occlusion");
        }
        if self.camera {
            included.push("one unnamed local camera");
        }
        if self.annotations {
            included.push("generated route captions");
        }
        let disclosure = if self.geographic {
            "Authorize sharing the real-world CRS, origin, elevations and bounds. The recipient can recover the location."
        } else {
            "Withhold geographic registration and absolute heights. The terrain may still be recognizable."
        };
        format!("Artist kit with {}. {disclosure}", included.join(", "))
    }
}

pub(crate) struct KitGrant {
    pub options: KitOptions,
    pub selection: MaterialSelection,
    pub credits: DistributionManifest,
}

impl Session {
    fn kit_review(
        &self,
        scene_id: &str,
        profile_id: &str,
        revision: u64,
        options: KitOptions,
    ) -> Result<(MaterialSelection, TransferPlan), SessionError> {
        let (selection, mut plan) =
            self.material_review(scene_id, profile_id, revision, GlbMaterial::Relightable)?;
        options.validate(!selection.routes.is_empty())?;
        let scene = target(&self.project, scene_id)?;
        if options.geographic
            && !matches!(scene.surface.grid.crs, carto_core::Crs::Epsg { code } if code > 0)
        {
            return Err(invalid(
                "Geographic sharing requires a projected EPSG grid. Custom CRS text remains private.",
            ));
        }
        let profile = scene
            .profiles
            .iter()
            .find(|p| p.id.to_string() == profile_id)
            .ok_or_else(|| invalid("Choose an artist kit profile."))?;
        if options.camera && profile.settings.view_id.is_none() {
            return Err(invalid(
                "Choose a saved camera in the model profile before including a camera.",
            ));
        }
        for item in &mut plan.elements {
            if item.mode == TransferMode::Omit {
                continue;
            }
            if item.layer_id == selection.terrain.to_string() {
                item.consequence = format!(
                    "{} Include all terrain faces inside the clip, even behind the camera, at {}× height.",
                    options.describe(),
                    profile.settings.height_factor
                );
            } else if item.mode == TransferMode::Bake {
                item.consequence
                    .push_str(" Also share the registered water coverage mask.");
            } else {
                item.consequence
                    .push_str(" Also share the clipped route paths in local metres.");
            }
        }
        plan.excluded
            .push("Authored annotations, original names, source keys and attributes".into());
        let mut hash = Sha256::new();
        hash.update(b"scene-artist-kit/1\0");
        serde_json::to_writer(
            &mut hash,
            &(&plan.fingerprint, options, &plan.elements, &plan.excluded),
        )?;
        plan.fingerprint = format!("{:x}", hash.finalize());
        plan.template.fingerprint.clone_from(&plan.fingerprint);
        Ok((selection, plan))
    }

    pub fn scene_kit_plan(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        options: KitOptions,
    ) -> Result<TransferPlan, SessionError> {
        let (_, plan) = self.kit_review(scene_id, profile_id, expected_revision, options)?;
        if plan.elements.iter().all(|e| e.blocker.is_none()) {
            self.resolve_scene_profile(scene_id, profile_id, expected_revision)?;
        }
        Ok(plan)
    }

    pub fn validate_scene_kit(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        options: KitOptions,
    ) -> Result<BuildValidation, SessionError> {
        let (_, plan) = self.kit_review(scene_id, profile_id, expected_revision, options)?;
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

    pub(crate) fn grant_scene_kit(
        &self,
        scene_id: &str,
        profile_id: &str,
        revision: u64,
        options: KitOptions,
        approval: &TransferApproval,
    ) -> Result<(ResolvedProfile, KitGrant), SessionError> {
        if self.active_agent_run().is_some() {
            return Err(problem(
                "/approval",
                "permission",
                "Only the author can approve an artist kit.",
            ));
        }
        let (selection, plan) = self.kit_review(scene_id, profile_id, revision, options)?;
        let credits = approve(&plan, approval)?;
        let resolved = self.resolve_scene_profile(scene_id, profile_id, revision)?;
        Ok((
            resolved,
            KitGrant {
                options,
                selection,
                credits,
            },
        ))
    }

    pub fn authorize_scene_kit(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        options: KitOptions,
        approval: &TransferApproval,
    ) -> Result<DistributionManifest, SessionError> {
        Ok(self
            .grant_scene_kit(scene_id, profile_id, expected_revision, options, approval)?
            .1
            .credits)
    }
}

pub(crate) type KitFiles = Vec<(&'static str, Vec<u8>)>;

impl KitGrant {
    pub(crate) fn scratch(&self, s: &SceneSurface) -> Result<u64, SessionError> {
        let n = u64::from(s.width) * u64::from(s.height);
        let routes = !self.selection.routes.is_empty();
        geometry::textured_scratch_bytes(n, self.selection.water.is_some(), routes)
            .map_err(invalid)?
            .checked_add(sidecars::scratch_bytes(n, routes, self.options))
            .and_then(|v| v.checked_add(4 << 20))
            .ok_or_else(|| invalid("Artist kit exceeds the working memory limit."))
    }

    pub(crate) fn encode(
        &self,
        surface: &SceneSurface,
        profile: &ResolvedProfile,
        control: &TerrainReadControl,
    ) -> Result<(KitManifest, KitFiles), SessionError> {
        control.check_cancelled()?;
        self.selection.check_surface(surface)?;
        let mut settings = profile.profile.settings.clone();
        if !self.options.geographic {
            // The profile pivot may be sea level. Use a sample in this clip
            // as local zero so even the vertex bytes carry relative heights.
            // Routes, captions and the camera share the resulting model origin.
            let height = surface
                .heights_m
                .iter()
                .flatten()
                .next()
                .ok_or_else(|| invalid("No terrain elevations in the model clip."))?;
            settings.pivot_m = f64::from(*height);
        }
        let model = geometry::encode_textured(surface, &settings, GlbMaterial::Relightable, || {
            control.check_cancelled().is_err()
        });
        control.check_cancelled()?;
        let (bytes, terrain, parts) = model.map_err(|e| self.selection.writer_error(e))?;
        if parts.water != self.selection.water.is_some()
            || parts.routes as usize != self.selection.routes.len()
        {
            return Err(invalid(
                "The exported components differ from the approved layer selection.",
            ));
        }
        let mut files = sidecars::encode(surface, &bytes, &terrain, &parts, self.options, control)?;
        control.check_cancelled()?;
        files.push(("terrain.glb", bytes));
        if self.options.camera {
            let camera = profile
                .pose
                .ok_or_else(|| invalid("Restore the reviewed camera."))?
                .camera;
            camera.validate().map_err(invalid)?;
            let [east, north, pivot] = terrain.origin_m;
            let target = [
                camera.target_e_m - east,
                (camera.target_h_m - pivot) * terrain.height_factor,
                north - camera.target_n_m,
            ];
            if !target.iter().all(|value| value.is_finite()) {
                return Err(invalid("The camera does not fit in the local model frame."));
            }
            files.push(("camera.json", serde_json::to_vec_pretty(&serde_json::json!({
                "version":1, "projection":"orthographic", "target_xyz_m":target,
                "heading_clockwise_from_north_deg":camera.heading_deg, "depression_deg":camera.depression_deg,
                "width_m":camera.width_m
            }))?));
        }
        let manifest = KitManifest::new(self, surface, &settings, terrain, parts)?;
        Ok((manifest, files))
    }
}
