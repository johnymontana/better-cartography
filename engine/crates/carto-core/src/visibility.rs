//! Declarations for potential terrain visibility. This version stores assumptions;
//! it cannot assert calculated coverage, qualified sources or a staffed lookout.
//! Map coordinates, displaced symbols and page coordinates never supply an observer.
//! The reference preset is a plan and carries no real observer records.

use crate::terrain::{ProcessingGrid, VerticalReference, VerticalUnit};
use crate::{Crs, DocumentId, LayerId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod cohorts;
#[cfg(test)]
mod cohorts_tests;
mod estimate;
pub use estimate::{VisibilityEstimate, VisibilityGridEstimate};
mod validation;
pub use validation::{VisibilityError, VisibilityErrorCode};
mod command;
pub use command::SetVisibilitySettings;
#[cfg(test)]
mod tests;

pub const VISIBILITY_VERSION: u32 = 1;

// Version-one planning ceilings, pending measured workload qualification.
const MAX_WORKING_BYTES: u64 = 512 * 1024 * 1024;
const MAX_STAGING_BYTES: u64 = 128 * 1024 * 1024 * 1024;

/// The analysis and its scenario IDs are stable within a document and its copies.
/// Physical properties ending in `_m` refer to the metric analysis grid only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VisibilitySettings {
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    pub analysis_id: Uuid,
    pub revision: u64,
    /// A processing candidate. Its area of use, distortion and terrain units
    /// still need checking against the actual observations and buffered extent.
    pub processing_crs: Crs,
    pub axis_order: GridAxisOrder,
    pub horizontal_unit: VerticalUnit,
    pub vertical_unit: VerticalUnit,
    pub vertical_reference: VerticalReference,
    /// Fallback total eye height above local ground. None requires evidence.
    /// Tower, platform and eye heights must never be added a second time.
    pub observer_height_m: Option<f64>,
    pub target_height_m: f64,
    pub max_distance_m: f64,
    /// GDAL curvature coefficient. 0 disables curvature; 1 uses Earth's
    /// curvature without refraction. Store the coefficient itself, not k.
    pub curvature_coefficient: f64,
    pub validity_policy: VisibilityValidity,
    pub method: VisibilityMethod,
    /// Remains absent until software has actually performed the computation.
    pub executed_library_version: Option<String>,
    pub regions: Vec<VisibilityRegion>,
    pub scenarios: Vec<VisibilityScenario>,
    /// Named distance alternatives, independent of the currently edited run.
    pub sensitivity_distances_m: Vec<f64>,
    /// Physical page width and height, in millimetres.
    pub poster_mm: [f64; 2],
    pub limits: VisibilityPlanningLimits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GridAxisOrder {
    EastingNorthing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityValidity {
    /// Keep outside range separate. A missing elevation along a ray or a
    /// missing required observer cannot establish invisibility or an exact count.
    PreserveUnknownAndOutsideRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityMethod {
    GdalViewshedGenerate,
}

/// Planned resolution. Source acquisition and DEM preparation determine
/// aligned origins, dimensions, vertical datum and hashes in later stages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VisibilityRegion {
    pub name: String,
    pub resolution_m: f64,
    /// Absent until an origin, extent and alignment have been prepared.
    pub grid: Option<ProcessingGrid>,
    pub elevation: Option<VisibilitySnapshot>,
}

/// Content-addressed input, independent of its mutable layer display name or
/// path. For cohort inputs the hash covers the explicit membership and evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VisibilitySnapshot {
    pub layer_id: LayerId,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScenarioClaim {
    DocumentedSites,
    StandingStructures,
    HistoricalOperating,
    CurrentOperating,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VisibilityScenario {
    /// Local stable ID. It is not a display name, position or source row number.
    pub id: String,
    /// Intended evidence question, never a claim that the inventory is complete.
    /// A site can have successive structures, each with multiple observation
    /// episodes. Standing alone establishes neither a date nor operation.
    pub claim: ScenarioClaim,
    /// None means membership and completeness are unknown, not an empty cohort.
    pub membership: Option<VisibilitySnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cohort: Option<cohorts::CohortReceipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VisibilityPlanningLimits {
    /// Admission ceilings; neither is a whole-process measurement or guarantee.
    pub max_working_bytes: u64,
    pub max_staging_bytes: u64,
    /// Multiply grid spacing by this factor for an explicitly labelled
    /// preview. Preview cells cannot supply Final statistics or exports.
    pub preview_resolution_factor: u32,
}

impl VisibilitySettings {
    /// A stable, unsaved template. Inspecting a new document neither mutates
    /// it nor mints a different identity on each inspection. Save As retains
    /// the identity of a declaration already committed to the source document.
    pub fn montana_atlas(document_id: DocumentId) -> Self {
        let regions = [
            ("Montana", 30.0),
            ("Glacier/Northwest Montana", 10.0),
            ("Bitterroot/Missoula Valley", 10.0),
            ("Helena/Central Montana", 10.0),
            ("Beartooth/Absaroka", 10.0),
        ]
        .into_iter()
        .map(|(name, resolution_m)| VisibilityRegion {
            name: name.into(),
            resolution_m,
            grid: None,
            elevation: None,
        })
        .collect();
        let scenarios = [
            ("historical", ScenarioClaim::HistoricalOperating),
            ("current", ScenarioClaim::CurrentOperating),
        ]
        .into_iter()
        .map(|(id, claim)| VisibilityScenario {
            id: id.into(),
            claim,
            membership: None,
            cohort: None,
        })
        .collect();
        Self {
            version: VISIBILITY_VERSION,
            analysis_id: document_id.0,
            revision: 1,
            processing_crs: Crs::Epsg { code: 32100 },
            axis_order: GridAxisOrder::EastingNorthing,
            horizontal_unit: VerticalUnit::Metres,
            vertical_unit: VerticalUnit::Metres,
            vertical_reference: VerticalReference::Unknown,
            observer_height_m: None,
            target_height_m: 0.0,
            max_distance_m: 30_000.0,
            curvature_coefficient: 6.0 / 7.0,
            validity_policy: VisibilityValidity::PreserveUnknownAndOutsideRange,
            method: VisibilityMethod::GdalViewshedGenerate,
            executed_library_version: None,
            regions,
            scenarios,
            sensitivity_distances_m: vec![20_000.0, 30_000.0, 50_000.0],
            poster_mm: [594.0, 420.0],
            limits: VisibilityPlanningLimits {
                max_working_bytes: MAX_WORKING_BYTES,
                max_staging_bytes: MAX_STAGING_BYTES,
                preview_resolution_factor: 4,
            },
        }
    }
}
