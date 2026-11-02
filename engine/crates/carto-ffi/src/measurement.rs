//! Typed session measurements through UniFFI's JSON transport.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::SessionError;
use std::sync::Arc;

#[uniffi::export]
impl Engine {
    pub fn measurement_policy(&self) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(&s.measurement_policy())?))
    }
    pub fn set_measurement_policy(
        &self,
        admission: Arc<NativeEditAdmission>,
        expected_revision: u64,
        policy_json: String,
    ) -> Result<bool, EngineError> {
        let policy = serde_json::from_str(&policy_json).map_err(SessionError::from)?;
        self.with_native_edit(&admission, |s| {
            s.set_measurement_policy(expected_revision, policy)
        })
    }
    pub fn inspect_measurement(&self, request_json: String) -> Result<String, EngineError> {
        let req = serde_json::from_str(&request_json).map_err(SessionError::from)?;
        self.with(|s| Ok(serde_json::to_string(&s.inspect_measurement(req)?)?))
    }
    pub fn inspect_processing_crs(
        &self,
        source_crs: String,
        extent_json: String,
        target_crs: Option<String>,
    ) -> Result<String, EngineError> {
        let extent = serde_json::from_str(&extent_json).map_err(SessionError::from)?;
        self.with(|s| {
            Ok(serde_json::to_string(&s.inspect_processing_crs(
                &source_crs,
                extent,
                target_crs.as_deref(),
            )?)?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::measurement::MeasurementPolicy;
    use serde_json::{Value, json};

    #[test]
    fn measurement_ffi_forwards_records_and_refuses_an_invalidated_commit_admission() {
        let engine = Engine::new();
        let request =
            json!({"source":{"type":"wkt","wkt":"LINESTRING(0 0,1 0)","source_crs":"EPSG:4326"}});
        let measured: Value =
            serde_json::from_str(&engine.inspect_measurement(request.to_string()).unwrap())
                .unwrap();
        assert_eq!(measured["operation"]["target_crs"], "EPSG:4326");
        assert!((measured["length_m"].as_f64().unwrap() - 111_319.490_793_274).abs() < 0.001);
        let policy = serde_json::to_string(&MeasurementPolicy::default()).unwrap();
        let control = engine.document_lifecycle_control();
        let token = control.begin_native_edit().unwrap();
        assert!(
            engine
                .set_measurement_policy(token.clone(), 0, policy.clone())
                .unwrap()
        );
        token.finish();
        let next = control.begin_native_edit().unwrap();
        control.invalidate();
        assert!(
            engine
                .set_measurement_policy(next.clone(), 1, policy)
                .is_err()
        );
        next.finish();
        let saved: Value = serde_json::from_str(&engine.measurement_policy().unwrap()).unwrap();
        assert_eq!(saved["revision"], 1);
    }
}
