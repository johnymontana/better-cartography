//! Native review and staging run off the UI thread without an Engine lock.
use crate::{Engine, EngineError};
use carto_session::delivery::{DataExportCapture, ReviewedExport, StagedDataExport};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

fn failed(s: impl ToString) -> EngineError {
    EngineError::Failed(s.to_string())
}

#[derive(uniffi::Object)]
pub struct DataExportJob {
    capture: Mutex<Option<DataExportCapture>>,
    review: Mutex<Option<ReviewedExport>>,
    staged: Mutex<Option<StagedDataExport>>,
    stop: Arc<AtomicBool>,
}
#[uniffi::export]
impl DataExportJob {
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub fn preview(&self) -> Result<String, EngineError> {
        let capture = self
            .capture
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Review already started"))?;
        let prepared = capture.prepare(self.stop.clone())?;
        let result = serde_json::to_string(prepared.report()).map_err(failed)?;
        *self.review.lock().map_err(failed)? = Some(prepared);
        Ok(result)
    }
    pub fn stage(&self, review: String, path: String, replace: bool) -> Result<(), EngineError> {
        let prepared = self
            .review
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Review the data export first"))?;
        let staged = prepared.stage(&review, Path::new(&path), replace)?;
        *self.staged.lock().map_err(failed)? = Some(staged);
        Ok(())
    }
}
#[uniffi::export]
impl Engine {
    pub fn prepare_data_export(
        &self,
        request_json: String,
    ) -> Result<Arc<DataExportJob>, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        let capture = self.with(|s| s.capture_data_export(request))?;
        Ok(Arc::new(DataExportJob {
            capture: Mutex::new(Some(capture)),
            review: Mutex::default(),
            staged: Mutex::default(),
            stop: Arc::default(),
        }))
    }
    pub fn publish_data_export(&self, job: Arc<DataExportJob>) -> Result<String, EngineError> {
        let staged = job
            .staged
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Stage the reviewed data export first"))?;
        let report = self.with(|s| s.publish_data_export(staged))?;
        serde_json::to_string(&report).map_err(failed)
    }
}
