//! Versioned delivery settings and the specific dependencies the author approved.
//! A profile edit never creates a page, touches terrain or overwrites an artifact.
use crate::{Session, SessionError, scene_view::target, terrain_source::problem};
use carto_core::{LayerId, LayerKind, scene::Scene, scene_profile::*, scene_view::ScenePose};
use carto_data::quote_ident;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize)]
pub struct ResolvedProfile {
    pub profile: PublishProfile,
    pub fingerprint: String,
    pub pose: Option<ScenePose>,
    pub dependencies: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProfileSummary {
    pub profile: PublishProfile,
    pub current_fingerprint: Option<String>,
    pub stale: bool,
    pub reason: Option<String>,
    pub dependencies: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProfileLayer {
    pub layer_id: LayerId,
    pub name: String,
    pub role: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SceneProfileCatalog {
    pub scene_id: String,
    pub revision: u64,
    pub profiles: Vec<ProfileSummary>,
    pub layers: Vec<ProfileLayer>,
    pub clip: carto_core::Bbox,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProfileEdit {
    Create {
        name: String,
        settings: ProfileSettings,
    },
    Update {
        id: Uuid,
        name: String,
        settings: ProfileSettings,
    },
    Duplicate {
        id: Uuid,
        name: String,
    },
    Delete {
        id: Uuid,
    },
}

fn invalid(e: impl ToString) -> SessionError {
    problem("/profile", "invalid", e.to_string())
}

fn bound_layers(session: &Session, scene: &Scene) -> Result<Vec<(LayerId, String)>, SessionError> {
    let mut layers = vec![(scene.surface.layer, "Terrain".into())];
    if let Some(water) = scene
        .appearance
        .filter(|a| a.water_visible)
        .and_then(|a| a.water_layer)
    {
        layers.push((water, "Water".into()));
    }
    if scene.appearance.is_some()
        && let Some(LayerKind::Terrain { document }) =
            session.project.layer(scene.surface.layer).map(|l| &l.kind)
    {
        for mask in crate::terrain_masks::describe_terrain_masks(&session.project, document)? {
            if !layers.iter().any(|(id, _)| *id == mask.layer) {
                layers.push((mask.layer, "Terrain mask".into()));
            }
        }
    }
    for feature in scene.features.iter().filter(|f| f.visible && !f.suppressed) {
        if !layers.iter().any(|(id, _)| *id == feature.layer) {
            layers.push((feature.layer, "Feature".into()));
        }
    }
    Ok(layers)
}

/// A new import's display name or an unrelated camera is never a content key.
/// Hash the multiset of polygon geometries rather than any row ID. Local
/// table queries go through the same guarded project SELECT as the editor.
fn shoreline(session: &Session, layer: LayerId) -> Result<String, SessionError> {
    let request = crate::terrain_masks::request(&session.project, layer, None)?;
    let table = quote_ident(&request.table);
    let column = quote_ident(&request.geometry_column);
    let db = session.db.as_ref().ok_or(SessionError::NoDatabase)?;
    let query = format!(
        "SELECT system.main.count(*) AS n, system.main.count(*) FILTER(WHERE NOT valid) AS bad, system.main.sha256(system.main.string_agg(h, '' ORDER BY h)) AS digest
        FROM (SELECT system.main.sha256(system.main.hex(system.main.ST_AsWKB({column}))) AS h,
        (system.main.ST_IsValid({column}) AND NOT system.main.ST_IsEmpty({column}) AND system.main.ST_GeometryType({column}) IN ('POLYGON','MULTIPOLYGON')) AS valid FROM {table}
        WHERE {column} IS NOT NULL LIMIT 65537) AS polygons"
    );
    let row = db
        .query_json(&query)?
        .into_iter()
        .next()
        .ok_or_else(|| invalid("Water geometry could not be verified."))?;
    let value: serde_json::Value = serde_json::from_str(&row)?;
    if value["n"].as_u64().is_none_or(|n| n == 0 || n > 65536) || value["bad"].as_u64() != Some(0) {
        return Err(invalid(
            "Choose a mask with 1–65,536 valid, nonempty polygons before publishing.",
        ));
    }
    Ok(serde_json::to_string(&(&request.source_crs, row))?)
}

type Masks = BTreeMap<LayerId, String>;

fn resolve(
    session: &Session,
    scene: &Scene,
    profile: &PublishProfile,
    masks: &mut Masks,
) -> Result<ResolvedProfile, SessionError> {
    let settings = &profile.settings;
    let pose = settings.validate(scene).map_err(invalid)?;
    let clip = settings.clip;
    if let Some(view_crop) = pose.and_then(|v| v.crop)
        && (clip.max_x <= view_crop.min_x
            || clip.min_x >= view_crop.max_x
            || clip.max_y <= view_crop.min_y
            || clip.min_y >= view_crop.max_y)
    {
        return Err(invalid(
            "The profile clip must overlap the saved view crop.",
        ));
    }
    if !scene.surface.is_current(&session.project) {
        return Err(invalid(
            "Repair the terrain generation in Manage Scene before publishing.",
        ));
    }
    let mut dependencies = vec![format!("Terrain · {}", scene.surface.layer)];
    if let Some(id) = settings.view_id {
        let name = &scene
            .views
            .as_ref()
            .and_then(|r| r.get(id))
            .ok_or_else(|| invalid("Choose a valid saved view."))?
            .name;
        dependencies.push(format!("Saved view · {name}"));
    }
    let layers = bound_layers(session, scene)?;
    if !settings
        .layers
        .iter()
        .any(|r| r.layer_id == scene.surface.layer && r.required && r.mode != TransferMode::Omit)
    {
        return Err(invalid("Include the current terrain as a required layer."));
    }
    for (id, role) in &layers {
        if !settings.layers.iter().any(|r| r.layer_id == *id) {
            return Err(invalid(format!(
                "Choose a transfer rule for {role} before publishing."
            )));
        }
    }
    let mut hash = Sha256::new();
    hash.update(b"publish-profile-v1\0heightfield-v1\0registered-appearance-v1\0");
    serde_json::to_writer(&mut hash, &(scene.id, &scene.surface, settings, pose))?;
    let water = scene
        .appearance
        .filter(|a| a.water_visible)
        .and_then(|a| a.water_layer);
    for rule in &settings.layers {
        if rule.mode == TransferMode::Omit {
            continue;
        }
        if !layers.iter().any(|(id, _)| *id == rule.layer_id) {
            return Err(invalid(format!(
                "Layer {} is no longer in the scene. Update this profile.",
                rule.layer_id
            )));
        }
        let layer = session.project.layer(rule.layer_id).ok_or_else(|| {
            invalid(format!(
                "Restore layer {} or update this profile.",
                rule.layer_id
            ))
        })?;
        if rule.layer_id == scene.surface.layer {
            if let LayerKind::Terrain { document } = &layer.kind
                && let Some(style) = scene.appearance
            {
                for mask in
                    crate::terrain_masks::describe_terrain_masks(&session.project, document)?
                {
                    if mask.filter.is_some() {
                        return Err(invalid(
                            "Flatten filtered terrain masks to reviewed polygon layers before publishing.",
                        ));
                    }
                    if !settings
                        .layers
                        .iter()
                        .any(|r| r.layer_id == mask.layer && r.mode != TransferMode::Omit)
                    {
                        return Err(invalid(
                            "A terrain mask affects the surface. Include it in the transfer review or remove it from the style.",
                        ));
                    }
                    if let std::collections::btree_map::Entry::Vacant(e) = masks.entry(mask.layer) {
                        e.insert(shoreline(session, mask.layer)?);
                    }
                    serde_json::to_writer(&mut hash, &(mask.layer, &masks[&mask.layer]))?;
                }
                let mut recipe = document.pipeline.clone();
                crate::scene_appearance::resolve_profile_style(
                    &mut recipe,
                    style.palette,
                    style.shaded,
                );
                serde_json::to_writer(
                    &mut hash,
                    &(
                        style.palette,
                        style.shaded,
                        scene.style_scale_denominator,
                        &recipe,
                    ),
                )?;
                dependencies.push(format!("Terrain style · {:?}", style.palette));
            }
        } else {
            dependencies.push(format!("{} · {:?}", layer.name, rule.mode));
            if Some(rule.layer_id) == water {
                if let std::collections::btree_map::Entry::Vacant(e) = masks.entry(rule.layer_id) {
                    e.insert(shoreline(session, rule.layer_id)?);
                }
                serde_json::to_writer(&mut hash, &(&masks[&rule.layer_id], &layer.source))?;
            }
        }
    }
    // Retain global display order across layers. Hash the reviewed feature,
    // never the transient UUID assigned during re-resolution.
    for feature in scene.features.iter().filter(|f| {
        f.visible
            && !f.suppressed
            && settings
                .layers
                .iter()
                .any(|r| r.layer_id == f.layer && r.mode != TransferMode::Omit)
    }) {
        let live = session.resolve_scene_feature(
            scene,
            feature.layer,
            &feature.key_column,
            &feature.key,
            feature.height,
        )?;
        if live.geometry_hash != feature.geometry_hash
            || live.source_version != feature.source_version
            || live.role != feature.role
        {
            return Err(invalid(
                "A feature has changed. Use Review Feature Links before updating this profile.",
            ));
        }
        serde_json::to_writer(&mut hash, feature)?;
    }
    Ok(ResolvedProfile {
        profile: profile.clone(),
        fingerprint: format!("{:x}", hash.finalize()),
        pose,
        dependencies,
    })
}

impl Session {
    pub fn scene_profiles(&self, scene_id: &str) -> Result<SceneProfileCatalog, SessionError> {
        let scene = target(&self.project, scene_id)?;
        let mut masks = Masks::new();
        let profiles = scene.profiles.iter().map(|p| {
            let (current_fingerprint, dependencies, reason) = match resolve(self, scene, p, &mut masks) {
                Ok(value) => {
                    let reason = (value.fingerprint != p.fingerprint).then(|| {
                        "Inputs changed. Review the current dependencies and save the profile again.".into()
                    });
                    (Some(value.fingerprint), value.dependencies, reason)
                }
                Err(e) => (None, vec![], Some(e.to_string())),
            };
            ProfileSummary {profile: p.clone(), stale: reason.is_some(), reason, current_fingerprint, dependencies}
        }).collect();
        let layers = bound_layers(self, scene)?
            .into_iter()
            .map(|(id, role)| ProfileLayer {
                layer_id: id,
                role,
                name: self
                    .project
                    .layer(id)
                    .map(|l| l.name.clone())
                    .unwrap_or_else(|| "Missing layer".into()),
            })
            .collect();
        Ok(SceneProfileCatalog {
            scene_id: scene.id.to_string(),
            revision: self.revision(),
            profiles,
            layers,
            clip: scene.crop,
        })
    }

    pub fn resolve_scene_profile(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
    ) -> Result<ResolvedProfile, SessionError> {
        self.check_revision(Some(expected_revision))?;
        let scene = target(&self.project, scene_id)?;
        let id = Uuid::parse_str(profile_id).map_err(|_| invalid("Choose a valid profile ID."))?;
        let p = scene
            .profiles
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| invalid("Choose a profile from this scene."))?;
        let result = resolve(self, scene, p, &mut Masks::new())?;
        if result.fingerprint != p.fingerprint {
            return Err(problem(
                "/profile_id",
                "stale",
                "Profile inputs changed. Review and save the profile before building.",
            ));
        }
        Ok(result)
    }

    pub fn edit_scene_profile(
        &mut self,
        scene_id: &str,
        edit: ProfileEdit,
        expected_revision: u64,
    ) -> Result<Option<String>, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let scene = target(&self.project, scene_id)?;
        let mut profiles = scene.profiles.clone();
        let find = |id| {
            scene
                .profiles
                .iter()
                .position(|p| p.id == id)
                .ok_or_else(|| invalid("Choose a profile from this scene."))
        };
        let blank = |name: String, settings| PublishProfile {
            id: Uuid::new_v4(),
            name: name.trim().into(),
            revision: 1,
            fingerprint: String::new(),
            settings,
        };
        let index = match edit {
            ProfileEdit::Create { name, settings } => {
                profiles.push(blank(name, settings));
                Some(profiles.len() - 1)
            }
            ProfileEdit::Duplicate { id, name } => {
                let settings = profiles[find(id)?].settings.clone();
                profiles.push(blank(name, settings));
                Some(profiles.len() - 1)
            }
            ProfileEdit::Delete { id } => {
                profiles.remove(find(id)?);
                None
            }
            ProfileEdit::Update { id, name, settings } => {
                let i = find(id)?;
                let p = &mut profiles[i];
                p.name = name.trim().into();
                p.settings = settings;
                Some(i)
            }
        };
        let result = if let Some(i) = index {
            let p = &mut profiles[i];
            p.fingerprint = resolve(self, scene, p, &mut Masks::new())?.fingerprint;
            if let Some(previous) = scene.profiles.get(i) {
                if previous == p {
                    return Ok(None);
                }
                p.revision = p
                    .revision
                    .checked_add(1)
                    .ok_or_else(|| invalid("Profile revision exhausted."))?;
            }
            Some(p.id.to_string())
        } else {
            None
        };
        self.commit_scene_edit(Box::new(ChangeSceneProfiles::new(scene, profiles)))?;
        Ok(result)
    }
}
