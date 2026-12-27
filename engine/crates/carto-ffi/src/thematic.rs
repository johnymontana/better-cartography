//! A sheet holds only one review at a time. Its source is captured under
//! the engine lock. Preparation and Stop do not acquire that lock.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::thematic::{PreparedThematic, ThematicCapture};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

fn failed(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

#[derive(uniffi::Object)]
pub struct ThematicOperation {
    cancel: Arc<AtomicBool>,
    capture: Mutex<Option<ThematicCapture>>,
    ready: Mutex<Option<PreparedThematic>>,
}

#[uniffi::export]
impl ThematicOperation {
    /// Run on a worker. Only the report crosses into the native host.
    pub fn prepare(&self) -> Result<String, EngineError> {
        let capture = self
            .capture
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("This classification has already started."))?;
        let prepared = capture.prepare(self.cancel.clone())?;
        let report = serde_json::to_string(prepared.preview()).map_err(failed)?;
        let mut slot = self.ready.lock().map_err(failed)?;
        if self.cancel.load(Ordering::Acquire) {
            return Err(failed("Classification cancelled."));
        }
        *slot = Some(prepared);
        Ok(report)
    }

    /// The same cancellation token interrupts the private database queries,
    /// threshold estimation, and refuses publication of a late result.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        if let Ok(mut slot) = self.ready.lock() {
            slot.take();
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn thematic_catalog(&self, layer_id: String) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(&s.thematic_catalog(&layer_id)?)?))
    }

    pub fn thematic_preset(&self, layer_id: String) -> Result<String, EngineError> {
        self.with(|s| {
            Ok(serde_json::to_string_pretty(
                &s.thematic_preset(&layer_id)?,
            )?)
        })
    }

    pub fn thematic_rebind(
        &self,
        layer_id: String,
        spec_json: String,
        request_json: String,
    ) -> Result<String, EngineError> {
        let spec = serde_json::from_str(&spec_json).map_err(failed)?;
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        self.with(|s| {
            Ok(serde_json::to_string(
                &s.thematic_rebind(&layer_id, spec, request)?,
            )?)
        })
    }

    pub fn thematic_inspect(&self, layer_id: String) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(&s.thematic_inspect(&layer_id)?)?))
    }

    pub fn thematic_sizes(
        &self,
        layer_id: String,
        probe_json: String,
    ) -> Result<String, EngineError> {
        let probe = serde_json::from_str(&probe_json).map_err(failed)?;
        self.with(|s| Ok(serde_json::to_string(&s.thematic_sizes(&layer_id, probe)?)?))
    }

    pub fn thematic_capture(
        &self,
        layer_id: String,
        expected_revision: u64,
        spec_json: String,
    ) -> Result<Arc<ThematicOperation>, EngineError> {
        let spec = serde_json::from_str(&spec_json).map_err(failed)?;
        let capture = self.with(|s| {
            s.check_revision(Some(expected_revision))?;
            s.capture_thematic(&layer_id, spec)
        })?;
        Ok(Arc::new(ThematicOperation {
            cancel: Arc::default(),
            capture: Mutex::new(Some(capture)),
            ready: Mutex::new(None),
        }))
    }

    pub fn thematic_apply(
        &self,
        admission: Arc<NativeEditAdmission>,
        operation: Arc<ThematicOperation>,
    ) -> Result<bool, EngineError> {
        let prepared = operation
            .ready
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Prepare and review this classification before applying."))?;
        self.with_native_edit(&admission, |s| s.insert_thematic(prepared))
    }

    pub fn thematic_detach(
        &self,
        admission: Arc<NativeEditAdmission>,
        layer_id: String,
        expected_revision: u64,
    ) -> Result<bool, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.thematic_detach(&layer_id, expected_revision)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn thematic_native_review_is_single_use_and_cancellable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("thematic.geojson");
        std::fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":8},"geometry":{"type":"Point","coordinates":[1,2]}}]}"#).unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(path.to_string_lossy().into_owned(), None)
            .unwrap()
            .id;
        let spec=json!({"value_sql":"n * 2","method":"quantile","classes":3,"units":"","low":"#abc","high":"#000","null_color":"#999","invalid_color":"#ccc"}).to_string();
        let capture = || {
            engine
                .thematic_capture(layer.clone(), engine.revision(), spec.clone())
                .unwrap()
        };
        let cancelled = capture();
        cancelled.cancel();
        assert!(cancelled.prepare().is_err());
        let operation = capture();
        let report: Value = serde_json::from_str(&operation.prepare().unwrap()).unwrap();
        assert_eq!(report["summary"]["minimum"], 16.0);
        let control = engine.document_lifecycle_control();
        let token = control.begin_native_edit().unwrap();
        assert!(
            engine
                .thematic_apply(token.clone(), operation.clone())
                .unwrap()
        );
        assert!(engine.thematic_apply(token.clone(), operation).is_err());
        let inspected: Value =
            serde_json::from_str(&engine.thematic_inspect(layer.clone()).unwrap()).unwrap();
        assert_eq!(inspected["binding"]["classes"], report["classes"]);
        assert_eq!(inspected["binding"]["summary"], report["summary"]);
        assert!(
            engine
                .thematic_detach(token.clone(), layer, engine.revision())
                .unwrap()
        );
        token.finish();
    }
}

#[cfg(test)]
mod magnitude_tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn magnitude_sizes_ffi_uses_saved_reference() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("magnitude.geojson");
        std::fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":4},"geometry":{"type":"Point","coordinates":[1,2]}}]}"#).unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(path.to_string_lossy().into_owned(), None)
            .unwrap()
            .id;
        let spec = json!({"value_sql":"n","method":"equal_interval","classes":1,"units":"people","low":"#abc","high":"#000","null_color":"#999","invalid_color":"#ccc",
            "size":{"reference_value":4,"reference_pt":6,"minimum_pt":1,"maximum_pt":12,"decimals":0}});
        let work = engine
            .thematic_capture(layer.clone(), engine.revision(), spec.to_string())
            .unwrap();
        let preview: Value = serde_json::from_str(&work.prepare().unwrap()).unwrap();
        assert_eq!(preview["sizes"]["entries"][0]["diameter_pt"], 12.0);
        let token = engine
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        assert!(engine.thematic_apply(token.clone(), work).unwrap());
        token.finish();
        let result: Value = serde_json::from_str(
            &engine
                .thematic_sizes(layer, json!({"values":[1,4,null]}).to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(result["entries"][0]["diameter_pt"], 6.0);
        assert_eq!(result["entries"][1], preview["sizes"]["entries"][0]);
        assert_eq!(result["entries"][2]["status"], "omitted");
    }
}
