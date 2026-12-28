//! The native workspace holds one detached capture and one reviewed result.
//! Only the final hand-off to History needs a native edit admission.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::derived::{DerivedCapture, DerivedRequest, PreparedDerived};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

fn failed(error: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(error.to_string())
}

fn request(json: &str) -> Result<DerivedRequest, EngineError> {
    serde_json::from_str(json).map_err(failed)
}

#[derive(uniffi::Object)]
pub struct DerivedResultJob {
    cancelled: Arc<AtomicBool>,
    capture: Mutex<Option<DerivedCapture>>,
    preview: Mutex<Option<PreparedDerived>>,
}

#[uniffi::export]
impl DerivedResultJob {
    /// Take the input once. Neither Stop nor painting the map waits on this query.
    pub fn run(&self) -> Result<String, EngineError> {
        let input = self
            .capture
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("This extract has already started or been discarded."))?;
        let prepared = input.prepare(Arc::clone(&self.cancelled))?;
        let report = serde_json::to_string(prepared.report()).map_err(failed)?;
        let mut preview = self.preview.lock().map_err(failed)?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err(failed("Extract cancelled."));
        }
        *preview = Some(prepared);
        Ok(report)
    }

    /// Invalidates a late preview as well as interrupting ongoing work.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Ok(mut capture) = self.capture.lock() {
            capture.take();
        }
        if let Ok(mut preview) = self.preview.lock() {
            preview.take();
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn suggest_spatial_crs(
        &self,
        layer_id: String,
        key_column: String,
    ) -> Result<String, EngineError> {
        let id = layer_id.parse().map_err(failed)?;
        let suggestion = self.with(|s| s.suggest_spatial_crs(id, &key_column))?;
        serde_json::to_string(&suggestion).map_err(failed)
    }

    pub fn derived_results(&self) -> Result<String, EngineError> {
        let results = self.with(|session| session.derived_list())?;
        serde_json::to_string(&results).map_err(failed)
    }

    pub fn estimate_derived_result(&self, request_json: String) -> Result<String, EngineError> {
        let input = request(&request_json)?;
        let estimate = self.with(|session| session.derived_estimate(input))?;
        serde_json::to_string(&estimate).map_err(failed)
    }

    pub fn prepare_derived_result(
        &self,
        request_json: String,
    ) -> Result<Arc<DerivedResultJob>, EngineError> {
        let input = request(&request_json)?;
        let capture = self.with(|session| session.capture_derived(input))?;
        Ok(Arc::new(DerivedResultJob {
            cancelled: Arc::default(),
            capture: Mutex::new(Some(capture)),
            preview: Mutex::new(None),
        }))
    }

    pub fn commit_derived_result_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        job: Arc<DerivedResultJob>,
    ) -> Result<String, EngineError> {
        let prepared = job
            .preview
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Run and review an extract before adding it to the map."))?;
        if job.cancelled.load(Ordering::Acquire) {
            return Err(failed("Extract cancelled."));
        }
        self.with_native_edit(&admission, |session| {
            session
                .insert_derived(prepared)
                .map(|result| result.layer.to_string())
        })
    }
}

/// A one-shot, read-only inspection on its own connection. The UI can stop
/// the worker independently of the document's session lock.
#[derive(uniffi::Object)]
pub struct GeometryCheckJob {
    cancel: Arc<AtomicBool>,
    capture: Mutex<Option<carto_session::derived::GeometryCapture>>,
}

#[uniffi::export]
impl GeometryCheckJob {
    pub fn run(&self) -> Result<String, EngineError> {
        let work = self
            .capture
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Geometry check cancelled or already started"))?;
        serde_json::to_string(&work.run()?).map_err(failed)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        if let Ok(mut work) = self.capture.lock() {
            work.take();
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn prepare_geometry_check(
        &self,
        request_json: String,
    ) -> Result<Arc<GeometryCheckJob>, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        let cancel = Arc::default();
        let capture = self.with(|s| s.capture_geometry(request, Arc::clone(&cancel)))?;
        Ok(Arc::new(GeometryCheckJob {
            cancel,
            capture: Mutex::new(Some(capture)),
        }))
    }
}
