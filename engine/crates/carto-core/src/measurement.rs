//! The project's horizontal measurement policy, independent of display projection.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementMethod {
    #[default]
    Ellipsoidal,
    Planar,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VerticalUnit {
    #[default]
    Unknown,
    Metres,
    InternationalFeet,
    UsSurveyFeet,
}

impl VerticalUnit {
    pub fn metres_per_unit(self) -> Option<f64> {
        match self {
            Self::Unknown => None,
            Self::Metres => Some(1.0),
            Self::InternationalFeet => Some(0.3048),
            Self::UsSurveyFeet => Some(1200.0 / 3937.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MeasurementPolicy {
    pub method: MeasurementMethod,
    /// For planar measurement and future operations that construct geometry.
    pub processing_crs: Option<String>,
    /// Physical comparison tolerance. Inspections retain full precision.
    pub tolerance_m: f64,
    /// Optional maximum published operation accuracy, in metres.
    pub max_accuracy_m: Option<f64>,
    pub vertical_unit: VerticalUnit,
    pub vertical_datum: Option<String>,
}

impl Default for MeasurementPolicy {
    fn default() -> Self {
        Self {
            method: MeasurementMethod::Ellipsoidal,
            processing_crs: None,
            tolerance_m: 0.001,
            max_accuracy_m: None,
            vertical_unit: VerticalUnit::Unknown,
            vertical_datum: None,
        }
    }
}

impl MeasurementPolicy {
    pub fn validate(&self) -> Result<(), String> {
        if !self.tolerance_m.is_finite() || self.tolerance_m <= 0.0 {
            return Err("tolerance_m must be a positive finite distance in metres".into());
        }
        if self
            .max_accuracy_m
            .is_some_and(|n| !n.is_finite() || n < 0.)
        {
            return Err("max_accuracy_m must be a finite nonnegative distance in metres".into());
        }
        if self.method == MeasurementMethod::Planar && self.processing_crs.is_none() {
            return Err("planar measurement requires an explicit projected processing_crs".into());
        }
        for (name, value, limit) in [
            ("processing_crs", &self.processing_crs, 16384),
            ("vertical_datum", &self.vertical_datum, 256),
        ] {
            if value
                .as_ref()
                .is_some_and(|s| s.trim().is_empty() || s.len() > limit || s.contains('\0'))
            {
                return Err(format!(
                    "{name} must contain 1 to {limit} bytes without NUL"
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct SetMeasurementPolicy {
    policy: MeasurementPolicy,
    previous: Option<MeasurementPolicy>,
}
impl SetMeasurementPolicy {
    pub fn new(policy: MeasurementPolicy) -> Self {
        Self {
            policy,
            previous: None,
        }
    }
}
impl crate::command::Command for SetMeasurementPolicy {
    fn label(&self) -> String {
        "Set measurement policy".into()
    }
    fn changes(&self) -> crate::command::ChangeSet {
        crate::command::ChangeSet::document(crate::command::ChangeFacet::Document)
    }
    fn apply(&mut self, project: &mut crate::Project) -> Result<(), crate::command::CommandError> {
        self.policy
            .validate()
            .map_err(crate::command::CommandError::Other)?;
        self.previous = project.measurement_policy.clone();
        project.set_measurement_policy(Some(self.policy.clone()));
        Ok(())
    }
    fn revert(&mut self, project: &mut crate::Project) -> Result<(), crate::command::CommandError> {
        project.set_measurement_policy(self.previous.take());
        Ok(())
    }
}

use crate::{Bbox, terrain::TerrainProjectionResource};
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CoordinateOperation {
    pub source_crs: String,
    pub target_crs: String,
    pub pipeline: String,
    pub accuracy_m: Option<f64>,
    pub area_of_interest_wgs84: Bbox,
    pub area_of_use_wgs84: Option<Bbox>,
    pub proj_version: String,
    pub proj_db_sha256: String,
    pub grids: Vec<TerrainProjectionResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProcessingCrsInspection {
    pub source_crs: String,
    pub target_crs: String,
    pub suggested: bool,
    pub extent_wgs84: Bbox,
    pub area_of_use_wgs84: Bbox,
    pub metres_per_unit: f64,
    pub max_sampled_scale_error: f64,
    pub scale_error_limit: f64,
    pub operation: CoordinateOperation,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MeasurementDimensions {
    pub has_z: bool,
    pub has_m: bool,
    pub measured_axes: String,
    /// User declaration in the saved or per-inspection policy.
    pub vertical_metres_per_unit: Option<f64>,
    /// Independently reported by the declared source CRS, when it includes a vertical component.
    pub source_vertical_unit: Option<String>,
    pub source_vertical_metres_per_unit: Option<f64>,
    pub source_vertical_datum: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Measurement {
    pub policy: MeasurementPolicy,
    pub source_crs: String,
    pub axis_order: String,
    pub ellipsoid: Option<String>,
    pub source_horizontal_unit: String,
    pub metres_per_source_unit: Option<f64>,
    pub radians_per_source_unit: Option<f64>,
    pub dimensions: MeasurementDimensions,
    pub length_m: f64,
    pub area_m2: f64,
    pub operation: CoordinateOperation,
    pub planar: Option<ProcessingCrsInspection>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MeasurementSource {
    Feature { layer_id: String, feature_id: i64 },
    Wkt { wkt: String, source_crs: String },
}
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MeasurementRequest {
    pub source: MeasurementSource,
    pub policy: Option<MeasurementPolicy>,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct PolicyInspection {
    pub revision: u64,
    pub stored: bool,
    pub policy: MeasurementPolicy,
}

/// The read-only record can be saved verbatim. A feature recipe identifies a
/// row in this exact document revision; later source edits require reinspection.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MeasurementRecipe {
    pub version: u32,
    pub document_id: crate::DocumentId,
    pub document_revision: u64,
    /// SHA-256 of the selected row’s original WKB, or of the supplied UTF-8 WKT.
    pub source_geometry_sha256: String,
    pub source: MeasurementSource,
    pub policy: MeasurementPolicy,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MeasurementRecord {
    #[serde(flatten)]
    pub measurement: Measurement,
    pub recipe: MeasurementRecipe,
}

/// Schema roots for controlled numerical inspections and their provenance.
#[derive(JsonSchema)]
pub struct MeasurementSchema {
    pub request: MeasurementRequest,
    pub result: MeasurementRecord,
    pub policy: PolicyInspection,
    pub processing: ProcessingCrsInspection,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Project, package, schema, visibility::VisibilitySettings};

    #[test]
    fn measurement_and_visibility_share_the_minimum_required_reader() {
        let mut project = Project::new("Montana");
        let visibility = VisibilitySettings::montana_atlas(project.document_id);
        let policy = MeasurementPolicy::default();
        let dir = tempfile::tempdir().unwrap();
        let validator = jsonschema::validator_for(&schema::project().to_value()).unwrap();
        for (v, m, version) in [
            (true, false, 7),
            (true, true, 9),
            (false, true, 9),
            (true, true, 9),
            (true, false, 7),
            (false, false, 6),
        ] {
            project.set_visibility(v.then(|| visibility.clone()));
            project.set_measurement_policy(m.then(|| policy.clone()));
            let wire = serde_json::to_value(&project).unwrap();
            assert_eq!(wire["schema_version"], version);
            assert!(validator.is_valid(&wire));
            assert_eq!(
                package::save(&project, dir.path()).unwrap().schema_version,
                version
            );
            assert_eq!(package::load(dir.path()).unwrap(), project);
            for wrong in [6, 7, 8, 9, 10].into_iter().filter(|n| *n != version) {
                let mut disguised = wire.clone();
                disguised["schema_version"] = wrong.into();
                assert!(!validator.is_valid(&disguised));
                assert!(Project::from_json(&disguised.to_string()).is_err());
            }
        }
    }
}
