//! Native result authoring. Inspection and preparation run on independently
//! captured database connections. Only acceptance re-enters the document.
use crate::{Engine, EngineError, NativeEditAdmission, TerrainOperationControl};
use carto_session::{SessionError, derived_result as result};
use std::sync::{Arc, Mutex};

fn failed(s: impl ToString) -> EngineError {
    EngineError::Failed(s.to_string())
}
fn json<T: serde::Serialize>(v: &T) -> Result<String, EngineError> {
    serde_json::to_string(v).map_err(failed)
}

#[derive(uniffi::Object)]
pub struct ExtractResultOperation {
    work: Mutex<Option<result::ExtractSnapshot>>,
    job_id: Option<String>,
    applied: Option<String>,
}
#[uniffi::export]
impl ExtractResultOperation {
    pub fn job_id(&self) -> Option<String> {
        self.job_id.clone()
    }
    pub fn applied_receipt(&self) -> Option<String> {
        self.applied.clone()
    }
    pub fn prepare(&self) -> Result<Arc<PreparedExtractResult>, EngineError> {
        let snapshot = self.work.lock().map_err(failed)?.take().ok_or_else(|| {
            failed("This request is already running or settled. Inspect its job or receipt.")
        })?;
        let prepared = snapshot.prepare()?;
        let preview = json(prepared.preview())?;
        Ok(Arc::new(PreparedExtractResult {
            work: Mutex::new(Some(prepared)),
            preview,
        }))
    }
}
#[derive(uniffi::Object)]
pub struct PreparedExtractResult {
    work: Mutex<Option<result::PreparedResult>>,
    preview: String,
}
impl PreparedExtractResult {
    fn take(&self) -> Result<result::PreparedResult, EngineError> {
        self.work
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("This preview was already used"))
    }
}
#[uniffi::export]
impl PreparedExtractResult {
    pub fn preview_json(&self) -> String {
        self.preview.clone()
    }
    pub fn discard(&self) -> Result<(), EngineError> {
        Ok(self.take()?.discard()?)
    }
}
#[uniffi::export]
impl Engine {
    pub fn extract_result_key_columns(
        &self,
        source_layer: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Vec<String>, EngineError> {
        let id = source_layer.parse().map_err(failed)?;
        let table = self.with(|s| s.snapshot_extract_table(id))?;
        Ok(table.key_columns(&control.control)?)
    }
    pub fn list_analysis_results(&self) -> Result<String, EngineError> {
        // Existing extraction UI reads this list. Each operation editor lists its own records.
        self.with(|s| {
            Ok(serde_json::to_string(
                &s.result_summaries()
                    .into_iter()
                    .filter(|r| r.operation == "extract_by_key_v1")
                    .collect::<Vec<_>>(),
            )?)
        })
    }
    pub fn analysis_result_descriptor(&self, result_id: String) -> Result<String, EngineError> {
        let id: result::ResultId = result_id.parse().map_err(failed)?;
        self.with(|s| {
            let result = s
                .inspect_results()
                .into_iter()
                .find(|r| r.id == id)
                .ok_or_else(|| SessionError::Other("Unknown analysis result".into()))?;
            Ok(serde_json::to_string(result)?)
        })
    }
    pub fn analysis_result_status(
        &self,
        result_id: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<String, EngineError> {
        let id: result::ResultId = result_id.parse().map_err(failed)?;
        let source = self.with(|s| s.snapshot_result_status(id))?;
        json(&source.read(&control.control)?)
    }
    pub fn estimate_extract_result(
        &self,
        source_layer: String,
        key_column: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<String, EngineError> {
        let id = source_layer.parse().map_err(failed)?;
        let work = self.with(|s| s.snapshot_extract_inspection(id, key_column))?;
        let (revision, estimate) = work.estimate(&control.control)?;
        json(&serde_json::json!({"revision":revision,"estimate":estimate}))
    }
    pub fn begin_extract_result(
        &self,
        request_json: String,
    ) -> Result<Arc<ExtractResultOperation>, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        operation(self.with(|s| s.begin_extract_result(request))?)
    }
    pub fn inspect_raster_at_points(
        &self,
        request_json: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<String, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        let work = self.with(|s| s.snapshot_point_samples(request))?;
        json(&work.read(&control.control)?)
    }
    pub fn begin_point_samples(
        &self,
        request_json: String,
    ) -> Result<Arc<ExtractResultOperation>, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        operation(self.with(|s| s.begin_sample_points(request))?)
    }
    pub fn sampled_point_results(&self) -> Result<String, EngineError> {
        self.with(|s| {
            Ok(serde_json::to_string(
                &s.result_summaries()
                    .into_iter()
                    .filter(|r| r.operation == "sample_points_v1")
                    .collect::<Vec<_>>(),
            )?)
        })
    }
    pub fn commit_extract_result_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        prepared: Arc<PreparedExtractResult>,
        accepted_digest: String,
    ) -> Result<String, EngineError> {
        let result = prepared.take()?;
        self.with_native_edit(&admission, |s| {
            Ok(serde_json::to_string(
                &s.commit_extract_result(result, &accepted_digest)?,
            )?)
        })
    }
}

fn operation(started: result::BeginExtract) -> Result<Arc<ExtractResultOperation>, EngineError> {
    let (work, job_id, applied) = match started {
        result::BeginExtract::Applied(receipt) => (None, None, Some(json(&receipt)?)),
        result::BeginExtract::Existing(record) => (None, Some(record.id.to_string()), None),
        result::BeginExtract::New(snapshot) => {
            let id = snapshot.job_id().map(ToString::to_string);
            (Some(snapshot), id, None)
        }
    };
    Ok(Arc::new(ExtractResultOperation {
        work: Mutex::new(work),
        job_id,
        applied,
    }))
}
