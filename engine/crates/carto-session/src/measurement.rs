//! Shared inspection and the single document measurement-policy command (#431).
use crate::{Session, SessionError, ValidationProblem};
pub use carto_core::measurement::{
    MeasurementRecipe, MeasurementRecord, MeasurementRequest, MeasurementSource, PolicyInspection,
    ProcessingCrsInspection,
};
use carto_core::{
    Bbox, LayerKind, VectorSource,
    measurement::{MeasurementPolicy, SetMeasurementPolicy},
};
use carto_data::measurement;
use sha2::{Digest, Sha256};

fn invalid(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}
fn problem(error: measurement::MeasurementError) -> SessionError {
    invalid("/measurement", error.code, error.message)
}

impl Session {
    pub fn measurement_policy(&self) -> PolicyInspection {
        PolicyInspection {
            revision: self.project.revision,
            stored: self.project.measurement_policy.is_some(),
            policy: self.project.measurement_policy.clone().unwrap_or_default(),
        }
    }
    pub fn set_measurement_policy(
        &mut self,
        expected_revision: u64,
        policy: MeasurementPolicy,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        self.check_revision(Some(expected_revision))?;
        policy
            .validate()
            .map_err(|m| invalid("/policy", "invalid_policy", m))?;
        if let Some(crs) = &policy.processing_crs {
            measurement::validate_processing_crs(crs).map_err(problem)?;
        }
        if self.project.measurement_policy.as_ref() == Some(&policy) {
            return Ok(false);
        }
        self.execute_command(Some(Box::new(SetMeasurementPolicy::new(policy))))
    }
    pub fn inspect_processing_crs(
        &self,
        source_crs: &str,
        extent: Bbox,
        target_crs: Option<&str>,
    ) -> Result<ProcessingCrsInspection, SessionError> {
        measurement::inspect_processing_crs(source_crs, extent, target_crs).map_err(problem)
    }
    pub fn inspect_measurement(
        &self,
        req: MeasurementRequest,
    ) -> Result<MeasurementRecord, SessionError> {
        let policy = req
            .policy
            .unwrap_or_else(|| self.measurement_policy().policy);
        let (measurement, digest) = match &req.source {
            MeasurementSource::Wkt { wkt, source_crs } => (
                measurement::measure(wkt, source_crs, policy).map_err(problem)?,
                Sha256::digest(wkt.as_bytes()),
            ),
            MeasurementSource::Feature {
                layer_id,
                feature_id,
            } => {
                let id = self.existing_layer(layer_id)?;
                let layer = self
                    .project
                    .layer(id)
                    .ok_or_else(|| SessionError::LayerNotFound(layer_id.clone()))?;
                let LayerKind::Vector {
                    source:
                        VectorSource::Table {
                            table,
                            geometry_column,
                            crs,
                            ..
                        },
                    ..
                } = &layer.kind
                else {
                    return Err(invalid(
                        "/source/layer_id",
                        "table_geometry_required",
                        "select an imported vector feature",
                    ));
                };
                let wkb = self
                    .database()
                    .ok_or(SessionError::NoDatabase)?
                    .measurement_feature(table, geometry_column, *feature_id)?
                    .ok_or_else(|| {
                        invalid(
                            "/source/feature_id",
                            "missing_feature",
                            "select an existing feature with geometry",
                        )
                    })?;
                (
                    measurement::measure_wkb(&wkb, &crs.to_auth_string(), policy)
                        .map_err(problem)?,
                    Sha256::digest(&wkb),
                )
            }
        };
        let recipe = MeasurementRecipe {
            version: 1,
            document_id: self.project.document_id,
            document_revision: self.project.revision,
            source: req.source,
            source_geometry_sha256: format!("{digest:x}"),
            policy: measurement.policy.clone(),
        };
        Ok(MeasurementRecord {
            measurement,
            recipe,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::invoke_approved;
    use crate::invoke::{InvokeRequest, Outcome};
    use serde_json::json;
    #[test]
    fn imported_feature_measurement_is_independent_of_map_crs_and_leaves_source_bytes_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("equator.geojson");
        std::fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[10,0],[11,0]]}}]}"#).unwrap();
        let mut session = Session::new("Feature metric");
        let layer_id = session.import_vector(&path, None).unwrap().id;
        let id = session.existing_layer(&layer_id).unwrap();
        let LayerKind::Vector {
            source:
                VectorSource::Table {
                    table,
                    geometry_column,
                    ..
                },
            ..
        } = &session.project.layer(id).unwrap().kind
        else {
            panic!("imported feature has no table")
        };
        let (table, column) = (table.clone(), geometry_column.clone());
        let original = session
            .database()
            .unwrap()
            .measurement_feature(&table, &column, 0)
            .unwrap()
            .unwrap();
        let req = MeasurementRequest {
            source: MeasurementSource::Feature {
                layer_id,
                feature_id: 0,
            },
            policy: None,
        };
        let before = session.project.revision;
        let first = session.inspect_measurement(req.clone()).unwrap();
        assert_eq!(session.project.revision, before);
        assert!((first.measurement.length_m - 111_319.490_793_274).abs() < 0.001);
        session.set_crs("EPSG:4326").unwrap();
        let revision = session.project.revision;
        let second = session.inspect_measurement(req).unwrap();
        assert_eq!(second.measurement.length_m, first.measurement.length_m);
        assert_eq!(session.project.revision, revision);
        assert_eq!(
            session
                .database()
                .unwrap()
                .measurement_feature(&table, &column, 0)
                .unwrap()
                .unwrap(),
            original
        );
    }

    #[test]
    fn measurement_adapters_share_policy_and_refuse_stale_edits() {
        let mut session = Session::new("Measurements");
        let initial = session.project_json().unwrap();
        let req = json!({"source":{"type":"wkt","source_crs":"EPSG:4326","wkt":"LINESTRING(179.5 0,-179.5 0)"}});
        let got = session
            .inspect_measurement(serde_json::from_value(req.clone()).unwrap())
            .unwrap();
        let Outcome::Success { result, .. } = session.invoke(InvokeRequest::new(
            "projection.measurement.get",
            json!({"request":req}),
        )) else {
            panic!("measurement inspection refused")
        };
        assert_eq!(result, serde_json::to_value(&got).unwrap());
        assert_eq!(initial, session.project_json().unwrap());
        let policy = MeasurementPolicy {
            tolerance_m: 0.1,
            ..Default::default()
        };
        let outcome = invoke_approved(
            &mut session,
            InvokeRequest::new(
                "projection.measurement_policy.set",
                json!({"expected_revision":0,"policy":policy}),
            ),
        );
        assert!(
            matches!(outcome, Outcome::Success { .. }),
            "{}",
            outcome.to_json()
        );
        assert!(session.set_measurement_policy(0, policy.clone()).is_err());
        session.set_terrain_edit_permission(false);
        assert!(session.set_measurement_policy(1, policy.clone()).is_err());
        session.set_terrain_edit_permission(true);
        let json = session.project_json().unwrap();
        let saved = carto_core::Project::from_json(&json).unwrap();
        assert_eq!(saved.measurement_policy, Some(policy.clone()));
        assert_eq!(saved.schema_version, 9);
        session.undo().unwrap();
        assert!(!session.measurement_policy().stored);
        assert_eq!(session.project.schema_version, 6);
        session.redo().unwrap();
        assert_eq!(session.measurement_policy().policy, policy);
        session.set_crs("EPSG:4326").unwrap();
        assert_eq!(session.measurement_policy().policy, policy);
        for version in [6, 7, 8, 10] {
            let mut file = serde_json::to_value(&saved).unwrap();
            file["schema_version"] = json!(version);
            assert!(carto_core::Project::from_json(&file.to_string()).is_err());
        }
    }
}
