//! Preview privately off the main thread. Publish only the exact bytes that
//! generated the reviewed report, through the original engine.
use crate::{Engine, EngineError};
use carto_session::gpx::{GpxCapture, PreparedGpx};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

fn failed(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

#[derive(uniffi::Object)]
pub struct GpxExportJob {
    pending: Mutex<Option<GpxCapture>>,
    prepared: Mutex<Option<PreparedGpx>>,
    stop: Arc<AtomicBool>,
}

#[uniffi::export]
impl GpxExportJob {
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub fn preview(&self) -> Result<String, EngineError> {
        let capture = self
            .pending
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("GPX preview already started"))?;
        let ready = capture.prepare(self.stop.clone())?;
        let report = serde_json::to_string(ready.report()).map_err(failed)?;
        *self.prepared.lock().map_err(failed)? = Some(ready);
        Ok(report)
    }
}

#[uniffi::export]
impl Engine {
    pub fn prepare_gpx(
        &self,
        layer_id: String,
        mapping_json: String,
    ) -> Result<Arc<GpxExportJob>, EngineError> {
        let layer = layer_id.parse().map_err(failed)?;
        let mapping = serde_json::from_str(&mapping_json).map_err(failed)?;
        let capture = self.with(|s| s.capture_gpx(layer, mapping))?;
        Ok(Arc::new(GpxExportJob {
            pending: Mutex::new(Some(capture)),
            prepared: Mutex::default(),
            stop: Arc::default(),
        }))
    }
    pub fn export_gpx(
        &self,
        job: Arc<GpxExportJob>,
        review: String,
        path: String,
    ) -> Result<bool, EngineError> {
        let prepared = job
            .prepared
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Review the GPX export first"))?;
        self.with(|s| s.publish_gpx(prepared, &review, Path::new(&path)))
    }
}
