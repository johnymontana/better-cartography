//! Document-owned visibility assumptions (#990). Inspecting the Montana atlas
//! preset is pure. Accepting it stores only declared settings, in one undo step.

use carto_core::visibility::{SetVisibilitySettings, VisibilityEstimate, VisibilitySettings};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Session, SessionError, ValidationProblem};

/// The four sightline assumptions accepted together. Null observer height means
/// a source-backed eye height is required. Omission must not erase a fallback.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("required" = ["observer_height_m", "target_height_m", "max_distance_m", "curvature_coefficient"]))]
pub struct VisibilityAssumptions {
    #[serde(deserialize_with = "Option::deserialize")]
    pub observer_height_m: Option<f64>,
    pub target_height_m: f64,
    pub max_distance_m: f64,
    pub curvature_coefficient: f64,
}

/// Settings and revision from the same read of the document.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct VisibilityInspection {
    pub document_revision: u64,
    pub saved: bool,
    pub settings: VisibilitySettings,
    /// One entry in settings.regions order. Null means the grid has not been
    /// declared. A calculated planning estimate is not a measured workload.
    pub region_estimates: Vec<Option<VisibilityEstimate>>,
    /// Future viewshed operations must qualify their input and output before
    /// reporting availability. Inspecting or editing assumptions runs no job.
    pub calculation_available: bool,
}

impl Session {
    fn visibility_declaration(&self) -> VisibilitySettings {
        self.project
            .visibility
            .clone()
            .unwrap_or_else(|| VisibilitySettings::montana_atlas(self.document_id()))
    }

    pub fn visibility_settings(&self) -> VisibilityInspection {
        let settings = self.visibility_declaration();
        let region_estimates = settings
            .regions
            .iter()
            .map(|region| region.planning_estimate(settings.max_distance_m, &settings.limits))
            .collect();
        VisibilityInspection {
            document_revision: self.revision(),
            saved: self.project.visibility.is_some(),
            settings,
            region_estimates,
            calculation_available: false,
        }
    }

    pub fn set_visibility_settings(
        &mut self,
        assumptions: VisibilityAssumptions,
        expected_revision: u64,
    ) -> Result<bool, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let mut next = self.visibility_declaration();
        next.observer_height_m = assumptions.observer_height_m;
        next.target_height_m = assumptions.target_height_m;
        next.max_distance_m = assumptions.max_distance_m;
        next.curvature_coefficient = assumptions.curvature_coefficient;
        next.validate().map_err(|e| {
            SessionError::Validation(vec![ValidationProblem {
                path: format!("/assumptions/{}", e.field),
                code: e.code.as_str().into(),
                message: e.to_string(),
            }])
        })?;

        let previous = self.project.visibility.as_ref();
        if previous == Some(&next) {
            return Ok(false);
        }
        if let Some(saved) = previous {
            next.revision = saved.revision.checked_add(1).ok_or_else(|| {
                SessionError::Other("Visibility settings revision limit reached.".into())
            })?;
        }
        let command = SetVisibilitySettings::new(previous.cloned(), next);
        self.history.execute(&mut self.project, Box::new(command))?;
        Ok(true)
    }
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct VisibilitySchemas {
    season_link_draft: carto_catalog::lookout_seasons::SeasonLinkDraft,
    source_manifest: carto_catalog::lookout_seasons::SeasonManifest,
    source_audit: crate::observer_cohorts::ScenarioSourceAudit,
    scenario_applied: crate::observer_cohorts::ScenarioApplied,
    scenario_request: crate::observer_cohorts::ScenarioRequest,
    scenario_review: crate::observer_cohorts::ScenarioReview,
    scenario_inspection: crate::observer_cohorts::ScenarioInspection,
    inspection: VisibilityInspection,
    assumptions: VisibilityAssumptions,
}

pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<VisibilitySchemas>();
    let mut text = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    text.push('\n');
    text
}
