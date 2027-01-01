//! Prepare tiles outside the engine mutex. A reviewed private file can
//! cross native edit admission once or be discarded without publication.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::raster_prepare::{PreparedRaster, RasterCapture};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

fn failed(error: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(error.to_string())
}

#[derive(uniffi::Object)]
pub struct RasterPreparationJob {
    stop: Arc<AtomicBool>,
    progress: Arc<AtomicU64>,
    capture: Mutex<Option<RasterCapture>>,
    preview: Mutex<Option<PreparedRaster>>,
}
#[uniffi::export]
impl RasterPreparationJob {
    pub fn run(&self) -> Result<String, EngineError> {
        let prepared = self
            .capture
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("This preview has already started or been cancelled"))?
            .prepare()?;
        let json = serde_json::to_string(prepared.report()).map_err(failed)?;
        let mut preview = self.preview.lock().map_err(failed)?;
        if self.stop.load(Ordering::Acquire) {
            return Err(failed("Raster preparation cancelled"));
        }
        *preview = Some(prepared);
        Ok(json)
    }
    pub fn progress_percent(&self) -> u64 {
        self.progress.load(Ordering::Acquire)
    }
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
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
    pub fn raster_input_info(&self, layer_id: String) -> Result<String, EngineError> {
        let id = layer_id.parse().map_err(failed)?;
        let (facts, legend) = self.with(|s| {
            let facts = s.raster_input(id)?;
            let legend = s
                .project()
                .layer(id)
                .and_then(carto_core::raster_style::class_legend);
            Ok((facts, legend))
        })?;
        let mut info = serde_json::to_value(facts).map_err(failed)?;
        if let Some(legend) = legend {
            info["class_legend"] = serde_json::to_value(legend).map_err(failed)?;
        }
        serde_json::to_string(&info).map_err(failed)
    }
    pub fn estimate_raster_preparation(&self, request_json: String) -> Result<String, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        let estimate = self.with(|s| s.raster_estimate(request))?;
        serde_json::to_string(&estimate).map_err(failed)
    }
    pub fn prepared_rasters(&self) -> Result<String, EngineError> {
        let review = self.with(|s| Ok(s.raster_review()))?;
        let results = review.inspect(&AtomicBool::default()).map_err(failed)?;
        serde_json::to_string(&results).map_err(failed)
    }
    pub fn prepare_raster(
        &self,
        request_json: String,
    ) -> Result<Arc<RasterPreparationJob>, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        let stop = Arc::new(AtomicBool::default());
        let progress = Arc::new(AtomicU64::default());
        let capture = self.with(|s| s.capture_raster(request, stop.clone(), progress.clone()))?;
        Ok(Arc::new(RasterPreparationJob {
            stop,
            progress,
            capture: Mutex::new(Some(capture)),
            preview: Mutex::default(),
        }))
    }
    pub fn commit_prepared_raster_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        job: Arc<RasterPreparationJob>,
    ) -> Result<String, EngineError> {
        let prepared = job
            .preview
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Prepare a raster before adding it"))?;
        self.with_native_edit(&admission, |s| {
            s.insert_prepared_raster(prepared).map(|id| id.to_string())
        })
    }
    pub fn export_prepared_raster(
        &self,
        layer_id: String,
        path: String,
    ) -> Result<bool, EngineError> {
        let id = layer_id.parse().map_err(failed)?;
        self.with(|s| s.export_prepared_raster(id, Path::new(&path)))
    }
}
