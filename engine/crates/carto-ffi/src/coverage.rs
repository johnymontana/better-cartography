//! One immutable worker capture per inspection or scale representation. Native
//! Apply consumes the exact preview. Stop does not acquire the session lock.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_core::coverage::CoverageRequest;
use carto_session::derived::coverage::{CoverageCapture, PreparedCoverage};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

fn fail(e: impl ToString) -> EngineError {
    EngineError::Failed(e.to_string())
}

#[derive(uniffi::Object)]
pub struct CoverageJob {
    cancel: Arc<AtomicBool>,
    capture: Mutex<Option<(CoverageCapture, Option<CoverageRequest>)>>,
    ready: Mutex<Option<PreparedCoverage>>,
}

#[uniffi::export]
impl CoverageJob {
    pub fn run(&self) -> Result<String, EngineError> {
        let (capture, request) = self
            .capture
            .lock()
            .map_err(fail)?
            .take()
            .ok_or_else(|| fail("The coverage operation has already run."))?;
        let json = if let Some(request) = request {
            let prepared = capture.prepare(request, self.cancel.clone())?;
            let text = serde_json::to_string(prepared.preview()).map_err(fail)?;
            let mut slot = self.ready.lock().map_err(fail)?;
            if self.cancel.load(Ordering::Acquire) {
                return Err(fail("Coverage preview cancelled."));
            }
            *slot = Some(prepared);
            text
        } else {
            serde_json::to_string(&capture.inspect(self.cancel.clone())?).map_err(fail)?
        };
        Ok(json)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        if let Ok(mut ready) = self.ready.lock() {
            ready.take();
        }
        if let Ok(mut capture) = self.capture.lock() {
            capture.take();
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn prepare_coverage(
        &self,
        layer_id: String,
        request_json: Option<String>,
    ) -> Result<Arc<CoverageJob>, EngineError> {
        let request = request_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(fail)?;
        let capture = self.with(|s| s.capture_coverage(&layer_id))?;
        Ok(Arc::new(CoverageJob {
            cancel: Arc::default(),
            capture: Mutex::new(Some((capture, request))),
            ready: Mutex::new(None),
        }))
    }

    pub fn commit_coverage_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        job: Arc<CoverageJob>,
    ) -> Result<String, EngineError> {
        let prepared = job
            .ready
            .lock()
            .map_err(fail)?
            .take()
            .ok_or_else(|| fail("Review a scale representation before applying."))?;
        self.with_native_edit(&admission, |s| {
            s.insert_coverage(prepared)
                .map(|value| value.layer_id.to_string())
        })
    }
}
