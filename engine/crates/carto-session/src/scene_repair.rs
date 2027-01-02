//! A replacement is a proposal until the author accepts an exact, current match.
//! Preserve the binding ID and world anchor even when rekeying a split feature.
use crate::{Session, SessionError, scene_view::target, terrain_source::problem};
use carto_core::scene_feature::{SceneFeature, SetSceneFeatures};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureAddress {
    pub layer_id: String,
    pub key_column: String,
    pub key: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairRequest {
    pub feature_id: String,
    #[serde(default)]
    pub replacement: Option<FeatureAddress>,
    #[serde(default)]
    pub suppress: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct RepairReview {
    pub revision: u64,
    pub signature: String,
    pub status: String,
    pub message: String,
    pub anchor: [f64; 2],
    pub candidate_anchor: Option<[f64; 2]>,
    pub views: Vec<String>,
    pub can_apply: bool,
}

fn preserve(old: &SceneFeature, mut candidate: SceneFeature) -> Result<SceneFeature, SessionError> {
    if old.role != candidate.role {
        return Err(problem(
            "/replacement",
            "type",
            "Choose the same geometry role as the original feature.",
        ));
    }
    candidate.id = old.id;
    candidate.anchor = old.anchor;
    candidate.height = old.height;
    candidate.visible = old.visible;
    candidate.suppressed = false;
    candidate.style_scale_denominator = old.style_scale_denominator;
    Ok(candidate)
}

impl Session {
    fn propose_feature_repair(
        &self,
        scene_id: &str,
        r: &RepairRequest,
    ) -> Result<(RepairReview, Option<SceneFeature>), SessionError> {
        let scene = target(&self.project, scene_id)?;
        let old = scene
            .features
            .iter()
            .find(|f| f.id.to_string() == r.feature_id)
            .ok_or_else(|| {
                problem(
                    "/feature_id",
                    "missing_target",
                    "Choose an existing feature in this scene.",
                )
            })?;
        let mut candidate_anchor = None;
        let (status, message, next) = if r.suppress {
            if r.replacement.is_some() {
                return Err(problem(
                    "/replacement",
                    "conflict",
                    "Choose suppression or a replacement.",
                ));
            }
            let mut disabled = old.clone();
            disabled.suppressed = true;
            ("suppress","Stop drawing this feature. Keep its identity, anchor, height and visibility settings for later repair.".to_owned(),Some(disabled))
        } else {
            let (layer, column, key) = match &r.replacement {
                None => (old.layer, old.key_column.as_str(), old.key.as_str()),
                Some(a) => (
                    self.existing_layer(&a.layer_id)?,
                    a.key_column.as_str(),
                    a.key.as_str(),
                ),
            };
            let result = self
                .resolve_scene_feature(scene, layer, column, key, old.height)
                .and_then(|candidate| {
                    if scene.features.iter().any(|other| {
                        other.id != old.id
                            && other.layer == candidate.layer
                            && other.key_column == candidate.key_column
                            && other.key == candidate.key
                    }) {
                        return Err(problem(
                            "/replacement",
                            "conflict",
                            "That feature already belongs to this scene. Choose a different match.",
                        ));
                    }
                    candidate_anchor = Some(candidate.anchor);
                    preserve(old, candidate)
                });
            match result {
                Err(error) => ("unresolved", error.to_string(), None),
                Ok(candidate) => {
                    let (state, note) = if old.layer != candidate.layer
                        || old.key_column != candidate.key_column
                        || old.key != candidate.key
                    {
                        (
                            "replacement",
                            "You selected a different source or key. Confirm the match before relinking.",
                        )
                    } else if old.geometry_hash != candidate.geometry_hash {
                        (
                            "geometry_changed",
                            "The key still exists but its geometry changed. Check the proposed location before accepting.",
                        )
                    } else if old.source_version != candidate.source_version {
                        (
                            "source_changed",
                            "The identity and geometry match. Refresh the source and style.",
                        )
                    } else if old.suppressed {
                        (
                            "restore",
                            "Resume drawing with the original visibility setting.",
                        )
                    } else {
                        (
                            "current",
                            "This feature still matches its original geometry and source.",
                        )
                    };
                    (state, note.to_owned(), Some(candidate))
                }
            }
        };
        let revision = self.revision();
        let bytes = serde_json::to_vec(&(scene.id, revision, r, old, &next, candidate_anchor))
            .map_err(|e| SessionError::Other(e.to_string()))?;
        let signature = format!("{:x}", Sha256::digest(bytes));
        let views = scene
            .views
            .iter()
            .flat_map(|v| &v.entries)
            .map(|v| v.name.clone())
            .collect();
        let can_apply = next.as_ref().is_some_and(|n| n != old);
        Ok((
            RepairReview {
                revision,
                signature,
                status: status.into(),
                message,
                anchor: old.anchor,
                candidate_anchor,
                views,
                can_apply,
            },
            next,
        ))
    }

    pub fn review_scene_repair(
        &self,
        scene_id: &str,
        request: RepairRequest,
    ) -> Result<RepairReview, SessionError> {
        Ok(self.propose_feature_repair(scene_id, &request)?.0)
    }
    pub fn apply_scene_repair(
        &mut self,
        scene_id: &str,
        request: RepairRequest,
        signature: &str,
        expected_revision: u64,
    ) -> Result<bool, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let (proof, candidate) = self.propose_feature_repair(scene_id, &request)?;
        if proof.signature != signature {
            return Err(problem(
                "/signature",
                "stale",
                "The proposal or its source changed. Review this match again.",
            ));
        }
        let new = candidate.ok_or_else(|| problem("/replacement", "unresolved", proof.message))?;
        if !proof.can_apply {
            return Ok(false);
        }
        let scene = target(&self.project, scene_id)?;
        let mut features = scene.features.clone();
        let current = features
            .iter_mut()
            .find(|f| f.id == new.id)
            .ok_or_else(|| problem("/feature_id", "missing_target", "The feature was removed."))?;
        *current = new;
        let edit = SetSceneFeatures::new(scene, features);
        self.commit_scene_edit(Box::new(edit))?;
        Ok(true)
    }
}
