//! Facts about the label pass, independent of the glyphs a backend draws.
use crate::LayerId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LabelState {
    Placed,
    Unplaced,
    Hidden,
    Clipped,
    Suppressed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LabelReason {
    Automatic,
    ManualPosition,
    HiddenByEditor,
    DuplicateName,
    OutsideViewport,
    CannotMeasure,
    ShieldLimit,
    NoCandidate,
    LabelCollision,
    Obstacle,
    NoFreePosition,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LabelDecision {
    /// Stable within a feature and style class (rule and symbol layer indices).
    pub id: String,
    pub layer_id: LayerId,
    pub feature_id: i64,
    pub rule: usize,
    pub symbol: usize,
    /// At most 128 Unicode scalar values.
    pub text: String,
    pub state: LabelState,
    pub reason: LabelReason,
    /// Any hand edit, including text only or hidden.
    pub overridden: bool,
    /// Count of copies as drawn, including repeats.
    pub placed: usize,
    /// Count of automatic placement groups with in-view candidates.
    pub candidates: usize,
    /// First observed collision against the final arrangement, or duplicate owner.
    pub other_label: Option<String>,
    /// Scene-local obstacle index, owning layer when known, and scene-space bounds.
    pub obstacle: Option<usize>,
    pub obstacle_layer: Option<LayerId>,
    pub obstacle_box: Option<[f32; 4]>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct LabelDiagnostics {
    /// Totals count feature/class requests, not individual repeated copies.
    pub total: usize,
    pub placed: usize,
    pub unplaced: usize,
    pub hidden: usize,
    pub clipped: usize,
    pub suppressed: usize,
    pub truncated: bool,
    /// The evidence budget was reached, so some blockers may be unspecified.
    pub evidence_limited: bool,
    /// At most 256 rows. Problems first, then layer order, class and feature ID.
    pub decisions: Vec<LabelDecision>,
    /// Ephemeral, requested only for a particular page proof. Keep these
    /// results separate from the ordinary diagnostics contract and budget.
    #[serde(skip)]
    pub required_names: Vec<RequiredName>,
}

/// Count every match, retaining at most three stable choices per query.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RequiredName {
    pub count: usize,
    pub examples: Vec<RequiredLabel>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RequiredLabel {
    pub id: String,
    pub layer_id: LayerId,
    pub feature_id: i64,
    pub state: LabelState,
    pub reason: LabelReason,
    pub pinned: bool,
    pub overridden: bool,
    pub opacity: f32,
    /// Union of placement boxes (including repeats), in frame coordinates.
    pub bounds: Option<[f32; 4]>,
}
