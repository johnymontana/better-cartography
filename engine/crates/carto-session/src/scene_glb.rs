//! Portable GLB delivery. The review covers the entire clip, including
//! slopes hidden from a saved camera. The registration stays in the receipt.
use crate::{
    Session, SessionError,
    scene_profile::ResolvedProfile,
    scene_surface::{
        SceneWindow,
        build::{
            BuildReceipt, BuildValidation, MAX_ARTIFACT_BYTES, PreparedSceneBuild, SceneBuild,
        },
        native_window,
    },
    scene_transfer::{DistributionManifest, TransferApproval},
    scene_view::target,
    terrain_source::problem,
};
use carto_core::{
    Bbox, LayerId,
    scene::Scene,
    scene_profile::{ProfileSettings, PublishProfile, PublishTarget, PublishUnits, TransferMode},
    terrain::ProcessingGrid,
};
use carto_terrain::TerrainReadControl;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

mod geometry;
pub(crate) mod kit;
mod material;
mod sidecars;
pub use crate::scene_surface::build::kit::{
    IssuedSceneKit, PreparedSceneKit, SceneKit, verify_scene_kit,
};
pub use kit::{KitOptions, KitReport};
pub(crate) use material::MaterialSelection;
pub use material::{GlbComponents, GlbMaterial};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlbMetrics {
    pub vertices: u32,
    pub triangles: u32,
    pub decoded_bytes: u64,
    pub max_coordinate_error_m: f64,
    pub max_simplification_error_m: f64,
    /// East, north and physical height of the local model origin.
    pub origin_m: [f64; 3],
    pub height_factor: f64,
    pub pivot_m: f64,
}

pub struct GlbBuild {
    selection: Option<MaterialSelection>,
    build: SceneBuild,
    approval: TransferApproval,
    credits: DistributionManifest,
    scratch: u64,
}

fn invalid(message: impl Into<String>) -> SessionError {
    problem("/profile", "invalid", message)
}

pub(crate) fn geometry_only(settings: &ProfileSettings, terrain: LayerId) -> bool {
    settings.target == PublishTarget::Model
        && settings.units == PublishUnits::Metres
        && settings.layers.iter().any(|rule| {
            rule.layer_id == terrain && rule.required && rule.mode == TransferMode::Preserve
        })
        && settings.layers.iter().all(|rule| {
            rule.layer_id == terrain || (!rule.required && rule.mode == TransferMode::Omit)
        })
}

pub(crate) fn sample_window(
    grid: &ProcessingGrid,
    clip: Bbox,
) -> Result<(SceneWindow, u64), SessionError> {
    let window = native_window(grid, clip)
        .map_err(|_| invalid("Choose a model clip containing native terrain sample centres."))?;
    if window.width < 2 || window.height < 2 {
        return Err(invalid(
            "Include at least two native rows and columns in the model clip.",
        ));
    }
    // There is no overview substitution or implicit simplification. Sample
    // every source point so a void between two coarse points cannot disappear.
    let scratch = geometry::scratch_bytes(u64::from(window.width) * u64::from(window.height))
        .map_err(invalid)?;
    Ok((window, scratch))
}

pub(crate) fn check_profile(
    scene: &Scene,
    resolved: &ResolvedProfile,
) -> Result<u64, SessionError> {
    let settings = &resolved.profile.settings;
    if !geometry_only(settings, scene.surface.layer) {
        return Err(invalid(
            "Choose a model profile in metres. Preserve the required terrain and explicitly omit water and other layers for geometry-only GLB.",
        ));
    }
    let (_, scratch) = sample_window(&scene.surface.grid, settings.clip)?;
    Ok(scratch)
}

impl Session {
    /// Inspect the same model constraints and rights as the job. Neither
    /// permission nor the status of external source files is inferred here.
    pub fn validate_scene_glb(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
    ) -> Result<BuildValidation, SessionError> {
        let resolved = self.resolve_scene_profile(scene_id, profile_id, expected_revision)?;
        check_profile(target(&self.project, scene_id)?, &resolved)?;
        let plan = self.transfer_plan(scene_id, &resolved)?;
        if let Some(reason) = plan.elements.into_iter().find_map(|e| e.blocker) {
            return Err(problem("/approval", "permission", reason));
        }
        Ok(BuildValidation {
            revision: expected_revision,
            fingerprint: resolved.fingerprint,
            artifact_limit: resolved.profile.settings.byte_limit.min(MAX_ARTIFACT_BYTES),
            dependencies: resolved.dependencies.len() as u32,
        })
    }

    pub fn capture_scene_glb(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        approval: &TransferApproval,
        control: TerrainReadControl,
    ) -> Result<GlbBuild, SessionError> {
        control.check_cancelled()?;
        let transfer =
            self.authorize_scene_transfer(scene_id, profile_id, expected_revision, approval)?;
        let scratch = check_profile(target(&self.project, scene_id)?, &transfer.resolved)?;
        let build = self.capture_glb_surface(
            scene_id,
            expected_revision,
            control,
            transfer.resolved,
            None,
        )?;
        Ok(GlbBuild {
            selection: None,
            build,
            approval: approval.clone(),
            credits: transfer.manifest,
            scratch,
        })
    }
}

impl GlbBuild {
    pub fn prepare(self, destination: &Path) -> Result<PreparedSceneBuild, SessionError> {
        self.build.prepare_glb(
            destination,
            self.scratch,
            serde_json::to_value(self.approval)?,
            self.selection.as_ref(),
            |surface, resolved, control, job| {
                control.check_cancelled()?;
                if let Some(selection) = &self.selection {
                    selection.check_surface(surface)?;
                } else if surface.textures.is_some() || !surface.features.is_empty() {
                    return Err(invalid(
                        "Unexpected appearance or feature data in the geometry build.",
                    ));
                }
                if !job.progress("encode terrain model", 2, Some(5)) {
                    return Err(SessionError::Cancelled);
                }
                let cancelled = || control.check_cancelled().is_err();
                let settings = &resolved.profile.settings;
                let model = if let Some(selection) = &self.selection {
                    geometry::encode_textured(surface, settings, selection.material, cancelled)
                        .map(|(bytes, metrics, components)| (bytes, metrics, Some(components)))
                        .map_err(|e| selection.writer_error(e))
                } else {
                    geometry::encode(surface, settings, cancelled)
                        .map(|(bytes, metrics)| (bytes, metrics, None))
                        .map_err(invalid)
                };
                control.check_cancelled()?;
                let (bytes, metrics, components) = model?;
                let credits = serde_json::to_vec_pretty(&self.credits)?;
                Ok((
                    vec![("terrain.glb", bytes), ("credits.json", credits)],
                    metrics,
                    components,
                ))
            },
        )
    }
}

impl GlbMetrics {
    /// Bind the reversible transform and measurements to the recorded profile
    /// and native grid. The folder reader separately verifies artifact bytes.
    pub(crate) fn check_receipt(&self, receipt: &BuildReceipt) -> Result<(), SessionError> {
        let profile: PublishProfile = serde_json::from_value(receipt.profile["profile"].clone())?;
        let settings = &profile.settings;
        let [west, north]: [f64; 2] =
            serde_json::from_value(receipt.registration["origin_center_m"].clone())?;
        let [cols, rows]: [u32; 2] =
            serde_json::from_value(receipt.registration["samples"].clone())?;
        let step: f64 = serde_json::from_value(receipt.registration["spacing_m"].clone())?;
        let n = u64::from(cols) * u64::from(rows);
        let expected_origin =
            geometry::model_origin(settings, [west, north], [cols, rows], step).map_err(invalid)?;
        let mismatch =
            || invalid("The geometry receipt is inconsistent. Keep the original and rebuild.");
        if let Some(components) = &receipt.components {
            components.check_receipt(receipt, self, settings, n)?;
        } else {
            let terrain = settings
                .layers
                .iter()
                .find(|r| r.required)
                .ok_or_else(mismatch)?;
            if !geometry_only(settings, terrain.layer_id) || receipt.water_fingerprint.is_some() {
                return Err(mismatch());
            }
        }
        let approval: TransferApproval =
            serde_json::from_value(receipt.decisions["approvals"].clone())?;
        if approval.layers.len() != settings.layers.len()
            || approval.fingerprint.len() != 64
            || !approval.fingerprint.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(mismatch());
        }
        let mut attribution = std::collections::BTreeSet::new();
        for (rule, choice) in settings.layers.iter().zip(&approval.layers) {
            if rule.layer_id.to_string() != choice.layer_id || !choice.losses_confirmed {
                return Err(mismatch());
            }
            if rule.mode != TransferMode::Omit {
                if !choice.rights_confirmed
                    || !choice.site_reviewed
                    || choice.attribution.is_empty()
                {
                    return Err(mismatch());
                }
                attribution.insert(choice.attribution.clone());
            } else if !choice.attribution.is_empty() {
                return Err(mismatch());
            }
        }
        let credits = serde_json::to_vec_pretty(&DistributionManifest {
            version: 1,
            attribution: attribution.into_iter().collect(),
        })?;
        let digest = format!("{:x}", Sha256::digest(credits));
        if !receipt
            .artifacts
            .iter()
            .any(|a| a.name == "credits.json" && a.sha256 == digest)
            || !receipt
                .artifacts
                .iter()
                .any(|a| a.name == "terrain.glb" && a.bytes > self.decoded_bytes)
            || profile.id.to_string() != receipt.profile_id
            || profile.fingerprint != receipt.fingerprint
            || receipt.profile["fingerprint"] != receipt.fingerprint
            || self.height_factor != settings.height_factor
            || self.pivot_m != settings.pivot_m
            || self.origin_m != expected_origin
            || self.vertices < 4
            || u64::from(self.vertices) > n
            || self.triangles < 2
            || !self.triangles.is_multiple_of(2)
            || self.triangles > settings.triangle_limit
            || self.triangles > 2 * (cols - 1) * (rows - 1)
            || self.decoded_bytes != 32 * u64::from(self.vertices) + 12 * u64::from(self.triangles)
            || receipt.artifact_bytes > settings.byte_limit
            || !(0.0..=0.01).contains(&self.max_coordinate_error_m)
            || self.max_simplification_error_m != 0.
        {
            return Err(mismatch());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
