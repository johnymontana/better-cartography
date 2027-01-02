//! A label is local to one frame. Its binding survives disappearance of
//! the source feature, and its reviewed endpoint is never projected onto a
//! substitute. Visibility is checked again by the caller on every solve.
use super::{MAX_ART_EXTENT_PT, SceneId, ScenePose};
use crate::{
    Color, LayerId,
    scene_feature::{MAX_FEATURES, SceneFeature, validate_key},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const LABEL_SIZE_PT: f64 = 11.;
pub const LABEL_WEIGHT: u16 = 500;
pub const LABEL_INK: Color = Color::rgb(26, 39, 56);
pub const LABEL_HALO: Color = Color::rgb(255, 252, 243);
pub const LABEL_HALO_PT: f64 = 1.3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainLabel {
    /// Scoped to a single placement. A copied frame has its own edit history.
    pub id: Uuid,
    pub scene_id: SceneId,
    pub feature_id: Uuid,
    pub layer_id: LayerId,
    pub key_column: String,
    pub key: String,
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub geometry_hash: String,
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub source_version: String,
    /// Easting and northing in the original scene's metre grid.
    pub anchor_m: [f64; 2],
    #[schemars(length(min = 1, max = 256))]
    pub text: String,
    #[schemars(range(min = -1000, max = 1000))]
    pub priority: i32,
    /// Left baseline in local frame points, before the page transform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_pt: Option<[f64; 2]>,
    pub pinned: bool,
    pub suppressed: bool,
    /// Desired leader, independent of its approval or current visibility.
    pub leader: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bend_pt: Option<[f64; 2]>,
    /// Keep the old endpoint for comparison while approval is stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_anchor_pt: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_pose: Option<ScenePose>,
    pub reviewed_size_pt: [f64; 2],
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub reviewed_generation: String,
}

impl TerrainLabel {
    /// Geometry and content versions matter even if a stable key was reused.
    pub fn matches_feature(&self, feature: &SceneFeature) -> bool {
        self.feature_id == feature.id
            && self.layer_id == feature.layer
            && self.key_column == feature.key_column
            && self.key == feature.key
            && self.geometry_hash == feature.geometry_hash
            && self.source_version == feature.source_version
    }

    /// Approval covers the original frame-local endpoint only. Drawing also
    /// requires the exact feature binding and a freshly verified clear ray.
    pub fn approved(
        &self,
        scene_id: SceneId,
        pose: ScenePose,
        size_pt: [f64; 2],
        generation: &str,
    ) -> bool {
        self.scene_id == scene_id
            && self.reviewed_pose == Some(pose)
            && self.approved_anchor_pt.is_some()
            && self.reviewed_size_pt == size_pt
            && self.reviewed_generation == generation
    }

    fn validate(&self) -> Result<(), String> {
        if self.id.is_nil()
            || self.scene_id.0.is_nil()
            || self.feature_id.is_nil()
            || self.layer_id.0.is_nil()
        {
            return Err(
                "Terrain lettering requires stable label, scene, feature and layer IDs.".into(),
            );
        }
        validate_key(&self.key_column, &self.key)?;
        for digest in [
            &self.geometry_hash,
            &self.source_version,
            &self.reviewed_generation,
        ] {
            if digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("Invalid terrain label source or geometry fingerprint.".into());
            }
        }
        if self.text.trim().is_empty()
            || self.text.chars().count() > 256
            || self
                .text
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        {
            return Err("Enter a single line of 1–256 printable characters.".into());
        }
        if !(-1000..=1000).contains(&self.priority) {
            return Err("Choose a label priority between −1000 and 1000.".into());
        }
        if self.pinned && self.baseline_pt.is_none() {
            return Err("Pin the label at a specific baseline.".into());
        }
        if !self.anchor_m.iter().all(|m| m.is_finite())
            || !self
                .reviewed_size_pt
                .iter()
                .all(|&x| x as f32 > 0. && x <= MAX_ART_EXTENT_PT)
            || [self.baseline_pt, self.bend_pt]
                .into_iter()
                .flatten()
                .flatten()
                .any(|pt| !pt.is_finite() || pt.abs() > MAX_ART_EXTENT_PT)
        {
            return Err(
                "Use finite grid metres and bounded frame points for terrain lettering.".into(),
            );
        }
        match (self.reviewed_pose, self.approved_anchor_pt) {
            (None, None) => Ok(()),
            (Some(pose), Some([x, y]))
                if (0.0..=self.reviewed_size_pt[0]).contains(&x)
                    && (0.0..=self.reviewed_size_pt[1]).contains(&y)
                    && pose.crop.is_none_or(|c| c.is_valid()) =>
            {
                pose.camera.validate()
            }
            _ => Err("Review the leader endpoint and its camera together inside the frame.".into()),
        }
    }
}

pub(super) fn validate(labels: &[TerrainLabel]) -> Result<(), String> {
    if labels.len() > MAX_FEATURES {
        return Err(format!(
            "A terrain frame supports at most {MAX_FEATURES} labels."
        ));
    }
    for (i, label) in labels.iter().enumerate() {
        label.validate()?;
        if labels[..i].iter().any(|earlier| {
            earlier.id == label.id
                || (earlier.scene_id, earlier.feature_id) == (label.scene_id, label.feature_id)
        }) {
            return Err(
                "Use unique label IDs and only one label per feature in each terrain frame.".into(),
            );
        }
    }
    Ok(())
}
