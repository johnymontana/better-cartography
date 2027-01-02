//! An explicit print brief belongs to a single frame. Keep the original
//! identities even across relinks or source replacement so a missing target
//! can be named and removed without accepting a substitute.
use crate::{
    LayerId, SceneId,
    scene_feature::{SceneFeature, SceneHeight, SceneRole, validate_key},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_REQUIRED_FEATURES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainRequirement {
    pub scene_id: SceneId,
    pub feature_id: Uuid,
    pub layer_id: LayerId,
    pub key_column: String,
    pub key: String,
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub geometry_hash: String,
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub source_version: String,
}

impl TerrainRequirement {
    pub fn eligible(f: &SceneFeature) -> bool {
        f.visible
            && !f.suppressed
            && f.height == SceneHeight::Ground
            && matches!(f.role, SceneRole::Marker | SceneRole::Area)
    }

    pub(crate) fn new(scene_id: SceneId, f: &SceneFeature) -> Self {
        Self {
            scene_id,
            feature_id: f.id,
            layer_id: f.layer,
            key_column: f.key_column.clone(),
            key: f.key.clone(),
            geometry_hash: f.geometry_hash.clone(),
            source_version: f.source_version.clone(),
        }
    }

    pub fn matches(&self, scene_id: SceneId, f: &SceneFeature) -> bool {
        self.scene_id == scene_id
            && self.feature_id == f.id
            && self.layer_id == f.layer
            && self.key_column == f.key_column
            && self.key == f.key
            && self.geometry_hash == f.geometry_hash
            && self.source_version == f.source_version
    }
}

pub(super) fn validate(items: &[TerrainRequirement]) -> Result<(), String> {
    if items.len() > MAX_REQUIRED_FEATURES {
        return Err("Require at most eight landmarks in one terrain frame.".into());
    }
    for (i, item) in items.iter().enumerate() {
        if item.feature_id.is_nil()
            || item.scene_id.0.is_nil()
            || item.layer_id.0.is_nil()
            || items[..i].iter().any(|a| a.feature_id == item.feature_id)
        {
            return Err("Use distinct, stable landmark identities.".into());
        }
        validate_key(&item.key_column, &item.key)?;
        for digest in [&item.geometry_hash, &item.source_version] {
            if digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("Invalid required feature fingerprint.".into());
            }
        }
    }
    Ok(())
}
