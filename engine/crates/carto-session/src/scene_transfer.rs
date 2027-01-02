//! Local, per-request transfer review. Distribution writers receive only a
//! minimal credit manifest and cropped sample planes. A profile is never a grant.
use crate::{
    Session, SessionError,
    scene_glb::{GlbMaterial, MaterialSelection},
    scene_profile::ResolvedProfile,
    scene_surface::SceneSurface,
    scene_view::target,
};
use carto_catalog::UseDecision;
use carto_core::{
    LayerKind, LayerSource,
    scene_profile::{PublishProfile, PublishTarget, PublishUnits, TransferMode},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

fn refused(message: &str) -> SessionError {
    crate::terrain_source::problem("/approval", "permission", message)
}

#[derive(Debug, Clone, Serialize)]
pub struct TransferElement {
    pub layer_id: String,
    pub name: String,
    pub role: String,
    pub mode: TransferMode,
    pub required: bool,
    pub consequence: String,
    pub credit: Option<String>,
    pub blocker: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerApproval {
    pub layer_id: String,
    pub attribution: String,
    pub rights_confirmed: bool,
    pub losses_confirmed: bool,
    pub site_reviewed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferApproval {
    pub fingerprint: String,
    pub layers: Vec<LayerApproval>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TransferPlan {
    pub revision: u64,
    pub fingerprint: String,
    pub elements: Vec<TransferElement>,
    pub excluded: Vec<String>,
    pub template: TransferApproval,
}

/// The only transferable metadata. No diagnostic, UUID, field, layer title,
/// source URI, file name, profile name or camera record is copied here.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DistributionManifest {
    pub version: u32,
    pub attribution: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AuthorizedTransfer {
    pub resolved: ResolvedProfile,
    pub manifest: DistributionManifest,
    scene_id: String,
    revision: u64,
    generation: String,
    water: bool,
    guide_modes: bool,
}

pub(crate) fn public_credit(s: &str) -> bool {
    !s.is_empty()
        && s.trim() == s
        && s.len() <= 360
        && s.chars()
            .all(|c| c.is_alphanumeric() || " .,+&'()©–—-".contains(c))
        && !s.contains("..")
        && !s.split(|c: char| !c.is_alphanumeric()).any(|word| {
            let lower = word.to_ascii_lowercase();
            [
                "token",
                "password",
                "credential",
                "exif",
                "secret",
                "private",
                "authorization",
                "bearer",
            ]
            .contains(&lower.as_str())
        })
        && s.split(|c: char| !c.is_alphanumeric() && c != '.')
            .all(public_credit_word)
}

// Keep initials and decimal versions. A filename or host can have several
// dots, and trailing punctuation must not hide its extension.
fn public_credit_word(word: &str) -> bool {
    let word = word.trim_end_matches('.');
    if !word.contains('.') {
        return true;
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let version = word.strip_prefix(['v', 'V']).unwrap_or(word);
    (version.split('.').count() <= 3 && version.split('.').all(digits))
        || word
            .split('.')
            .all(|part| part.len() == 1 && part.as_bytes()[0].is_ascii_uppercase())
}

fn decision(permission: &carto_catalog::EditionRights) -> bool {
    [
        permission.processing,
        permission.printing,
        permission.embedding,
        permission.redistribution,
    ]
    .into_iter()
    .all(|d| d == UseDecision::Allowed)
}

fn consequence(mode: TransferMode) -> &'static str {
    match mode {
        TransferMode::Preserve => "Retain the sampled surface. No editable source attributes.",
        TransferMode::Bake => "Flatten appearance to pixels. No editable styling.",
        TransferMode::Approximate => {
            "A proxy would replace exact geometry. Unsupported in this writer."
        }
        TransferMode::Sidecar => "A separate file would be required. Unsupported in this writer.",
        TransferMode::Omit => "Leave this optional layer out of every output.",
    }
}

pub(crate) fn disposition(
    session: &Session,
    id: carto_core::LayerId,
    local_vector: bool,
    mode: TransferMode,
) -> Result<Option<String>, String> {
    let layer = session
        .project
        .layer(id)
        .ok_or("Restore this layer before sharing.")?;
    // A local table is not evidence that all its inputs are local. Verify
    // editable masks again at admission, before issuing any external effect.
    if layer.derived_result.is_some() {
        if local_vector && mode == TransferMode::Bake {
            crate::derived::editable::verify_local_water(session, layer).map_err(|_| {
                "Cannot verify this water layer. Use an editable copy made from an unchanged local polygon source in this build. Catalog and refreshed copies need separate rights review."
            })?;
            return Ok(None);
        }
        return Err("Review all source editions for this derived result. This experiment cannot transfer it.".into());
    }
    if let Some(report) = session
        .layer_source(&id.to_string())
        .map_err(|_| "Unreadable catalog rights. Review this edition in Catalog.")?
    {
        if !decision(&report.rights) {
            return Err("Catalog rights do not clear processing, print, embedding and redistribution together.".into());
        }
        let credit = report
            .attribution_text
            .filter(|c| public_credit(c))
            .ok_or("Catalog attribution is missing or unsuitable for public metadata.")?;
        return Ok(Some(credit));
    }
    match &layer.kind {
        LayerKind::Terrain {document}=>{
            let mut credits=BTreeSet::new();
            for source in &document.sources {
                let p=&source.provenance;
                // Unknown licences, links to licence documents and prohibitions
                // are not replaced by a blanket acknowledgement.
                if !matches!(p.license.trim().to_ascii_lowercase().as_str(),
                    "u.s. public domain"|"u.s. public domain (usgs-authored data)"|"public domain"|"cc0"|"cc0-1.0"|"cc0 1.0") {
                    return Err("Terrain rights unresolved. Supply a reviewed source with applicable redistribution terms.".into())
                }
                if !public_credit(&p.attribution){return Err("Terrain needs a safe, verified public credit.".into())}
                credits.insert(p.attribution.clone());
            }
            let text=credits.into_iter().collect::<Vec<_>>().join(" – ");
            if !public_credit(&text){return Err("Review the terrain attribution before delivery.".into())}
            Ok(Some(text))
        }
        LayerKind::Vector {
            source: carto_core::VectorSource::Table { derived: None, table, .. },
            ..
        } if local_vector
            && !carto_data::derived_vector::is_generation_table(table)
            && matches!(layer.source, None | Some(LayerSource::LocalFileV1 { .. })) => {
            // This is the author's own local vector table. No provider
            // permission is inferred. Require an explicit statement AND
            // independently entered, reviewed credit, with no default text.
            Ok(None)
        }
        _=>Err("Unsupported site, derived source or feature layer. Omit it or review its source first.".into()),
    }
}

pub(crate) fn approve(
    plan: &TransferPlan,
    approval: &TransferApproval,
) -> Result<DistributionManifest, SessionError> {
    if approval.fingerprint != plan.fingerprint || approval.layers.len() != plan.elements.len() {
        return Err(refused(
            "The reviewed content changed. Review every layer again.",
        ));
    }
    let mut attribution = BTreeSet::new();
    for (item, choice) in plan.elements.iter().zip(&approval.layers) {
        if let Some(blocker) = &item.blocker {
            return Err(refused(blocker));
        }
        if item.layer_id != choice.layer_id || !choice.losses_confirmed {
            return Err(refused(
                "Confirm the exact layer order and any loss or omission.",
            ));
        }
        if item.mode == TransferMode::Omit {
            if item.required || !choice.attribution.is_empty() {
                return Err(refused(
                    "A required layer cannot be omitted. Never include excluded metadata.",
                ));
            }
            continue;
        }
        if !choice.rights_confirmed || !choice.site_reviewed {
            return Err(refused(
                "Review publication rights and confirm this area contains no private or recognizable site requiring redaction.",
            ));
        }
        if !public_credit(&choice.attribution)
            || item
                .credit
                .as_ref()
                .is_some_and(|c| c != &choice.attribution)
        {
            return Err(refused(
                "Supply an approved public credit with no paths, links, credentials or fields. Preserve provider credits exactly.",
            ));
        }
        attribution.insert(choice.attribution.clone());
    }
    if attribution.is_empty() {
        return Err(refused("At least one authorized layer is required."));
    }
    Ok(DistributionManifest {
        version: 1,
        attribution: attribution.into_iter().collect(),
    })
}

impl Session {
    pub(crate) fn transfer_plan(
        &self,
        scene_id: &str,
        resolved: &ResolvedProfile,
    ) -> Result<TransferPlan, SessionError> {
        self.review_transfer(scene_id, &resolved.profile, None)
    }

    pub(crate) fn review_transfer(
        &self,
        scene_id: &str,
        profile: &PublishProfile,
        selection: Option<&MaterialSelection>,
    ) -> Result<TransferPlan, SessionError> {
        let scene = target(&self.project, scene_id)?;
        let geometry_only = crate::scene_glb::geometry_only(&profile.settings, scene.surface.layer);
        let water = scene
            .appearance
            .filter(|a| a.water_visible)
            .and_then(|a| a.water_layer);
        let mut elements = Vec::new();
        for rule in &profile.settings.layers {
            let layer_id = rule.layer_id;
            let layer = self.project.layer(layer_id);
            let is_terrain = layer_id == scene.surface.layer;
            let is_water = water == Some(layer_id);
            let is_route = selection.is_some_and(|s| s.routes.contains(&layer_id));
            let features = scene
                .features
                .iter()
                .any(|f| f.layer == layer_id && f.visible && !f.suppressed);
            let role = if is_terrain {
                "Terrain"
            } else if is_water && !features {
                "Water mask"
            } else if is_route {
                "Route"
            } else {
                "Scene features"
            };
            let mut item = TransferElement {
                layer_id: layer_id.to_string(),
                name: layer
                    .map(|l| l.name.clone())
                    .unwrap_or_else(|| "Missing layer".into()),
                role: role.into(),
                mode: rule.mode,
                required: rule.required,
                consequence: consequence(rule.mode).into(),
                credit: None,
                blocker: None,
            };
            if let Some(selection) = selection {
                if is_terrain {
                    let treatment = match selection.material {
                        GlbMaterial::Baked => {
                            "Bake relief into an unlit material. Viewers without KHR_materials_unlit may light the relief twice."
                        }
                        GlbMaterial::Relightable => {
                            "Embed unshaded terrain tint for relighting in the receiving app."
                        }
                    };
                    item.consequence = format!(
                        "Export all slopes in the clip, including hidden faces, at {}× height about {} m. {treatment} Keep the location receipt private.",
                        profile.settings.height_factor, profile.settings.pivot_m
                    );
                } else if is_route {
                    let count = selection
                        .routes
                        .iter()
                        .filter(|&&id| id == layer_id)
                        .count();
                    let noun = if count == 1 { "route" } else { "routes" };
                    item.consequence = format!(
                        "Export {count} visible ground {noun} as named ribbons clipped to valid terrain. Width is a quarter cell, raised 1 m. No attributes or source names."
                    );
                } else if is_water && rule.mode == TransferMode::Bake {
                    item.consequence = "Rasterize water as a separate replaceable texture 0.5 m above the terrain for display. Lake levels remain unverified.".into();
                }
            } else if geometry_only && is_terrain {
                item.consequence = format!(
                    "Export every terrain face in the full clip, including hidden slopes, at {}× height about {} m. The GLB omits water, colors, other objects and cameras. Keep the location receipt private.",
                    profile.settings.height_factor, profile.settings.pivot_m
                );
            } else if profile.settings.target == PublishTarget::Page {
                if is_terrain && rule.mode == TransferMode::Preserve {
                    item.consequence = "The private GLB includes the entire clipped terrain at 1× in metres, even outside the view. The proof uses the page height factor.".into();
                } else if is_water && rule.mode == TransferMode::Bake {
                    item.consequence = "Water becomes pixels in both the proof and replaceable GLB base color. No editable polygons.".into();
                }
            }
            if rule.mode == TransferMode::Omit {
                if is_terrain
                    || (is_water && !geometry_only && selection.is_none())
                    || rule.required
                {
                    item.blocker=Some("The current renderer consumes this layer. Disable its source first or include it explicitly.".into())
                }
            } else if !is_route && (features || !(is_water || is_terrain)) {
                item.blocker=Some("This writer cannot safely transfer features, labels, fonts or site data. Omit this layer or separate it from the water source.".into());
            } else if matches!(rule.mode, TransferMode::Approximate | TransferMode::Sidecar) {
                item.blocker =
                    Some("Change to a supported representation before continuing.".into());
            } else if let Some(carto_core::Layer {
                kind: LayerKind::Terrain { document },
                ..
            }) = layer
                && !crate::terrain_masks::describe_terrain_masks(&self.project, document)?
                    .is_empty()
            {
                item.blocker=Some("The terrain recipe consumes additional vector masks. Remove them before sharing.".into());
            } else {
                match disposition(self, layer_id, is_water || is_route, rule.mode) {
                    Ok(credit) => {
                        item.credit = credit;
                        if layer.is_some_and(|l| l.derived_result.is_some()) {
                            item.consequence.push_str(" Confirm rights and credit for both the original water and your local edits.");
                        }
                    }
                    Err(reason) => item.blocker = Some(reason),
                }
            }
            elements.push(item);
        }
        let excluded = vec![
            "All source fields and feature IDs".into(),
            "Page lettering, fonts and labels".into(),
            "Original photos, embedded files, metadata and source paths".into(),
        ];
        let revision = self.revision();
        let mut hash = Sha256::new();
        hash.update(b"scene-transfer-review/1\0");
        if let Some(selection) = selection {
            hash.update(b"scene-terrain-material/1\0");
            serde_json::to_writer(&mut hash, selection)?;
        }
        serde_json::to_writer(
            &mut hash,
            &(
                self.document_id().to_string(),
                scene_id,
                profile.id,
                profile.revision,
                &profile.fingerprint,
                revision,
                &elements,
                &excluded,
            ),
        )?;
        for rule in &profile.settings.layers {
            if rule.mode != TransferMode::Omit
                && let Some(layer) = self.project.layer(rule.layer_id)
            {
                serde_json::to_writer(&mut hash, &layer.source)?;
                if let Some(derived) = &layer.derived_result {
                    serde_json::to_writer(
                        &mut hash,
                        &(
                            &derived.source_snapshot,
                            &derived.content_snapshot,
                            &derived.operation_id,
                        ),
                    )?;
                }
                if let LayerKind::Terrain { document } = &layer.kind {
                    for source in &document.sources {
                        serde_json::to_writer(&mut hash, &(&source.revision, &source.provenance))?;
                    }
                }
            }
        }
        let fingerprint = format!("{:x}", hash.finalize());
        let template = TransferApproval {
            fingerprint: fingerprint.clone(),
            layers: elements
                .iter()
                .map(|e| LayerApproval {
                    layer_id: e.layer_id.clone(),
                    attribution: e.credit.clone().unwrap_or_default(),
                    rights_confirmed: false,
                    losses_confirmed: false,
                    site_reviewed: false,
                })
                .collect(),
        };
        Ok(TransferPlan {
            revision,
            fingerprint,
            elements,
            excluded,
            template,
        })
    }

    pub fn scene_transfer_plan(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
    ) -> Result<TransferPlan, SessionError> {
        let resolved = self.resolve_scene_profile(scene_id, profile_id, expected_revision)?;
        self.transfer_plan(scene_id, &resolved)
    }

    pub fn authorize_scene_transfer(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        approval: &TransferApproval,
    ) -> Result<AuthorizedTransfer, SessionError> {
        if self.active_agent_run().is_some() {
            return Err(refused(
                "Only the author can approve a delivery in Studio or the CLI.",
            ));
        }
        let resolved = self.resolve_scene_profile(scene_id, profile_id, expected_revision)?;
        let scene = target(&self.project, scene_id)?;
        let plan = self.transfer_plan(scene_id, &resolved)?;
        let manifest = approve(&plan, approval)?;
        let guide_modes = resolved.profile.settings.layers.iter().all(|rule| {
            if rule.layer_id == scene.surface.layer {
                rule.mode == TransferMode::Preserve
            } else if scene.appearance.and_then(|a| a.water_layer) == Some(rule.layer_id) {
                rule.mode == TransferMode::Bake
            } else {
                rule.mode == TransferMode::Omit
            }
        });
        let water = scene.appearance.is_some_and(|a| a.water_visible)
            && !crate::scene_glb::geometry_only(&resolved.profile.settings, scene.surface.layer);
        Ok(AuthorizedTransfer {
            guide_modes,
            resolved,
            manifest,
            scene_id: scene.id.to_string(),
            revision: expected_revision,
            generation: scene.surface.generation.clone(),
            water,
        })
    }

    pub fn authorize_scene_material(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        material: GlbMaterial,
        approval: &TransferApproval,
    ) -> Result<AuthorizedTransfer, SessionError> {
        if self.active_agent_run().is_some() {
            return Err(refused(
                "Only the author can approve a delivery in Studio or the CLI.",
            ));
        }
        let (selection, plan) =
            self.material_review(scene_id, profile_id, expected_revision, material)?;
        let manifest = approve(&plan, approval)?;
        let resolved = self.resolve_scene_profile(scene_id, profile_id, expected_revision)?;
        let scene = target(&self.project, scene_id)?;
        Ok(AuthorizedTransfer {
            resolved,
            manifest,
            scene_id: scene.id.to_string(),
            revision: expected_revision,
            generation: scene.surface.generation.clone(),
            water: selection.water.is_some(),
            guide_modes: false,
        })
    }
}

impl AuthorizedTransfer {
    pub fn authorize_guide_probe(&self) -> Result<(), SessionError> {
        let settings = &self.resolved.profile.settings;
        let size_ok = settings
            .size
            .as_ref()
            .is_some_and(|v| v.width == 12. && v.height == 8. && v.ppi == Some(300));
        let covered = self.resolved.pose.is_some_and(|p| {
            p.show_colors
                && p.crop.is_none_or(|b| {
                    let c = settings.clip;
                    b.min_x <= c.min_x
                        && b.max_x >= c.max_x
                        && b.min_y <= c.min_y
                        && b.max_y >= c.max_y
                })
        });
        if !self.guide_modes {
            return Err(refused(
                "For this experiment, preserve the terrain geometry, bake water into both images and omit other layers.",
            ));
        }
        if settings.target != PublishTarget::Page
            || settings.units != PublishUnits::Inches
            || !size_ok
            || !covered
            || !self.water
        {
            return Err(refused(
                "Choose a 12 × 8 inch page at 300 ppi with a color view covering the profile clip and a visible, reviewed water mask.",
            ));
        }
        Ok(())
    }
}

impl AuthorizedTransfer {
    /// Operate only on a revalidated, registered worker result. Repack every
    /// plane even for a full-size clip. Never copy hidden colors into gaps.
    /// Registration remains private, only pixel arrays may enter the writer.
    pub fn crop_surface(&self, s: &SceneSurface) -> Result<SceneSurface, SessionError> {
        if s.scene_id != self.scene_id
            || s.generation != self.generation
            || s.revision != self.revision
        {
            return Err(refused(
                "These samples were not reviewed. Refresh the surface and review it again.",
            ));
        }
        let out = repack(s, self.resolved.profile.settings.clip)?;
        if self.water
            != out
                .textures
                .as_ref()
                .is_some_and(|t| t.water_fingerprint.is_some())
            || self.water
                && out
                    .textures
                    .as_ref()
                    .is_none_or(|t| t.water_mask.iter().all(|&v| v == 0))
        {
            return Err(refused(
                "The reviewed water source is missing or outside this sample window. Check the profile clip and mask.",
            ));
        }
        Ok(out)
    }
}

fn repack(s: &SceneSurface, b: carto_core::Bbox) -> Result<SceneSurface, SessionError> {
    let invalid = || {
        refused(
            "Expected registered, finite terrain and texture planes with at least two rows and columns in the reviewed clip.",
        )
    };
    let step = s.resolution_m * f64::from(s.stride);
    if !(2..=257).contains(&s.width)
        || !(2..=257).contains(&s.height)
        || !step.is_finite()
        || step <= 0.
        || !b.is_valid()
    {
        return Err(invalid());
    }
    let count = (s.width * s.height) as usize;
    if s.heights_m.len() != count
        || s.rgba.len() != count * 4
        || s.textures.as_ref().is_some_and(|t| {
            t.land_albedo_rgba.len() != count * 4
                || t.albedo_rgba.len() != count * 4
                || t.shaded_rgba.len() != count * 4
                || t.water_mask.len() != count
        })
    {
        return Err(invalid());
    }
    let east = |x: u32| s.easting_m + f64::from(x) * step;
    let north = |y: u32| s.northing_m - f64::from(y) * step;
    let cols: Vec<_> = (0..s.width)
        .filter(|&x| (b.min_x..=b.max_x).contains(&east(x)))
        .collect();
    let rows: Vec<_> = (0..s.height)
        .filter(|&y| (b.min_y..=b.max_y).contains(&north(y)))
        .collect();
    if cols.len() < 2 || rows.len() < 2 {
        return Err(invalid());
    }
    let mut result = s.clone();
    result.features.clear();
    result.width = cols.len() as u32;
    result.height = rows.len() as u32;
    result.easting_m = east(cols[0]);
    result.northing_m = north(rows[0]);
    result.x =
        s.x.checked_add(cols[0].checked_mul(s.stride).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
    result.y =
        s.y.checked_add(rows[0].checked_mul(s.stride).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
    let mut indices = Vec::with_capacity(cols.len() * rows.len());
    for y in rows {
        for &x in &cols {
            indices.push((y * s.width + x) as usize);
        }
    }
    result.heights_m = indices.iter().map(|&i| s.heights_m[i]).collect();
    if result.heights_m.iter().flatten().any(|h| !h.is_finite()) {
        return Err(invalid());
    }
    result.valid_count = result.heights_m.iter().flatten().count() as u32;
    if result.valid_count < 3 {
        return Err(invalid());
    }
    let pack = |plane: &[u8], channels: usize| {
        let mut buf = vec![0; indices.len() * channels];
        for (&i, dest) in indices.iter().zip(buf.chunks_exact_mut(channels)) {
            let src = &plane[i * channels..(i + 1) * channels];
            if s.heights_m[i].is_some() && (channels != 4 || src[3] != 0) {
                dest.copy_from_slice(src);
            }
        }
        buf
    };
    result.rgba = pack(&s.rgba, 4);
    if let Some(t) = &mut result.textures {
        t.land_albedo_rgba = pack(&t.land_albedo_rgba, 4);
        t.albedo_rgba = pack(&t.albedo_rgba, 4);
        t.shaded_rgba = pack(&t.shaded_rgba, 4);
        t.water_mask = pack(&t.water_mask, 1);
        t.warnings.clear();
    }
    Ok(result)
}

#[cfg(test)]
mod editable_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::test_support::terrain_session;

    #[test]
    fn public_credits_reject_embedded_names_and_punctuated_secrets() {
        for credit in [
            "U.S. Geological Survey, 3D Elevation Program 1 arc-second DEM, tile n44w111",
            "A.B. Smith & Co. (CC0 1.0)",
            "© Natural Earth v5.1.1",
        ] {
            assert!(public_credit(credit), "{credit}");
        }
        for credit in [
            "Survey – survey.2026.jpg",
            "© maps.example.com",
            "Host 192.0.2.1",
            "Map (tile.v2.jp2)",
            "photo.jpg.",
            "token, abc",
            "Photo (EXIF)",
            "Map — BEARER-abc",
            "Owner's Password+abc",
        ] {
            assert!(!public_credit(credit), "{credit}");
        }
    }

    #[test]
    fn transfer_excludes_private_names_fields_and_unauthorized_assets() {
        let denied = TransferElement {
            layer_id: "private-id".into(),
            name: "/private/photos/secret.jpg".into(),
            role: "Photo".into(),
            mode: TransferMode::Omit,
            required: false,
            consequence: "EXIF secret".into(),
            credit: None,
            blocker: None,
        };
        let allowed = TransferElement {
            layer_id: "terrain-id".into(),
            name: "Secret guide".into(),
            role: "Terrain".into(),
            mode: TransferMode::Preserve,
            required: true,
            consequence: "Source".into(),
            credit: Some("U.S. Geological Survey, 3D Elevation Program".into()),
            blocker: None,
        };
        let template = TransferApproval {
            fingerprint: "old".into(),
            layers: vec![
                LayerApproval {
                    layer_id: allowed.layer_id.clone(),
                    attribution: allowed.credit.clone().unwrap(),
                    rights_confirmed: true,
                    losses_confirmed: true,
                    site_reviewed: true,
                },
                LayerApproval {
                    layer_id: denied.layer_id.clone(),
                    attribution: String::new(),
                    rights_confirmed: false,
                    losses_confirmed: true,
                    site_reviewed: false,
                },
            ],
        };
        let mut plan = TransferPlan {
            revision: 7,
            fingerprint: template.fingerprint.clone(),
            elements: vec![allowed, denied],
            excluded: vec!["Nested assets".into()],
            template,
        };
        let mut grant = plan.template.clone();
        let manifest = approve(&plan, &grant).unwrap();
        assert_eq!(
            serde_json::to_value(manifest).unwrap(),
            serde_json::json!({"version":1,"attribution":["U.S. Geological Survey, 3D Elevation Program"]})
        );
        for bad in [
            "secret",
            "https://example.com",
            "private/secret",
            "token=abc",
            "x.png",
            "EXIF",
            "foo\nbar",
            "photo.jpg",
        ] {
            assert!(!public_credit(bad));
        }
        grant.layers[0].site_reviewed = false;
        assert!(approve(&plan, &grant).is_err());
        grant.layers[0].site_reviewed = true;
        plan.elements[1].required = true;
        assert!(approve(&plan, &grant).is_err());
        plan.elements[1].required = false;
        plan.elements[0].blocker = Some("Missing rights".into());
        assert!(approve(&plan, &grant).is_err());
        plan.elements[0].blocker = None;
        plan.fingerprint = "changed-water".into();
        assert!(approve(&plan, &grant).is_err());
    }

    #[test]
    fn transfer_repack_discards_hidden_pixels_on_every_color_plane() {
        let (_dir, mut session, layer) = terrain_session();
        let id = session
            .create_terrain_scene(&layer, "Guide", None, None, session.revision())
            .unwrap()
            .scene_id;
        session
            .set_scene_appearance(&id, "alpine", true, None, false, session.revision())
            .unwrap();
        let mut s = session
            .inspect_scene_surface(&id, None, session.revision())
            .unwrap();
        let b = carto_core::Bbox::new(
            s.easting_m + 10.,
            s.northing_m - 40.,
            s.easting_m + 40.,
            s.northing_m - 10.,
        );
        s.heights_m[17] = None;
        let t = s.textures.as_mut().unwrap();
        for plane in [
            &mut s.rgba,
            &mut t.albedo_rgba,
            &mut t.land_albedo_rgba,
            &mut t.shaded_rgba,
        ] {
            plane[..8].copy_from_slice(b"secret!!");
            plane[68..72].fill(255);
        }
        t.water_mask[17] = 255;
        let output = repack(&s, b).unwrap();
        assert_eq!(
            (output.x, output.y, output.width, output.height),
            (1, 1, 4, 4)
        );
        let t = output.textures.unwrap();
        assert_eq!(t.water_mask[0], 0);
        for p in [
            output.rgba,
            t.albedo_rgba,
            t.land_albedo_rgba,
            t.shaded_rgba,
        ] {
            assert_eq!(p.len(), 64);
            assert_eq!(&p[..4], &[0; 4]);
            assert!(!p.windows(8).any(|v| v == b"secret!!"));
        }
        s.rgba.pop();
        assert!(repack(&s, b).is_err());
    }
}
