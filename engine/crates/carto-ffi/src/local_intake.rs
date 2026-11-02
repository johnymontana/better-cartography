//! Local intake handles own a frozen source and private output generation.
//! The next phase takes each handle once. Final Add uses its initiating window.
use crate::{Engine, EngineError, NativeEditAdmission, TerrainOperationControl};
use carto_session::{
    SessionError,
    local_intake::{
        InspectedIntake, LocalIntakeCapture, LocalSelection, PreparedIntake, RangeRequest,
    },
};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

fn failed(e: impl ToString) -> EngineError {
    EngineError::Failed(e.to_string())
}
fn take<T>(slot: &Mutex<Option<T>>) -> Result<T, EngineError> {
    slot.lock()
        .map_err(failed)?
        .take()
        .ok_or_else(|| failed("This intake stage has already been consumed"))
}
#[derive(uniffi::Object)]
pub struct LocalIntakeOperation {
    snapshot: Mutex<Option<LocalIntakeCapture>>,
    job: String,
}
#[uniffi::export]
impl LocalIntakeOperation {
    pub fn job_id(&self) -> String {
        self.job.clone()
    }
    pub fn inspect(&self) -> Result<Arc<InspectedLocalData>, EngineError> {
        let value = take(&self.snapshot)?.inspect()?;
        let report = serde_json::to_string(&value.inspection).map_err(failed)?;
        Ok(Arc::new(InspectedLocalData {
            data: Mutex::new(Some(value)),
            report,
        }))
    }
    pub fn discard(&self) -> Result<(), EngineError> {
        take(&self.snapshot)?.discard();
        Ok(())
    }
}
#[derive(uniffi::Object)]
pub struct InspectedLocalData {
    data: Mutex<Option<InspectedIntake>>,
    report: String,
}
#[uniffi::export]
impl InspectedLocalData {
    pub fn report_json(&self) -> String {
        self.report.clone()
    }
    pub fn preview_range(&self, request_json: String) -> Result<String, EngineError> {
        let request: RangeRequest = serde_json::from_str(&request_json).map_err(failed)?;
        let slot = self.data.lock().map_err(failed)?;
        let frozen = slot
            .as_ref()
            .ok_or_else(|| failed("Inspect the source before selecting a range"))?;
        serde_json::to_string(&frozen.preview_range(&request)?).map_err(failed)
    }
    pub fn prepare(&self, selection_json: String) -> Result<Arc<PreparedLocalData>, EngineError> {
        let request: LocalSelection = serde_json::from_str(&selection_json).map_err(failed)?;
        let value = take(&self.data)?.prepare(request)?;
        let report = serde_json::to_string(&value.review).map_err(failed)?;
        Ok(Arc::new(PreparedLocalData {
            data: Mutex::new(Some(value)),
            report,
        }))
    }
    pub fn discard(&self) -> Result<(), EngineError> {
        take(&self.data)?.discard();
        Ok(())
    }
}
#[derive(uniffi::Object)]
pub struct PreparedLocalData {
    data: Mutex<Option<PreparedIntake>>,
    report: String,
}
#[uniffi::export]
impl PreparedLocalData {
    pub fn review_json(&self) -> String {
        self.report.clone()
    }
    pub fn discard(&self) -> Result<(), EngineError> {
        take(&self.data)?.discard();
        Ok(())
    }
}
#[uniffi::export]
impl Engine {
    pub fn local_intake_matrix(&self) -> Result<String, EngineError> {
        serde_json::to_string(&carto_session::local_intake::intake_matrix()).map_err(failed)
    }
    pub fn local_intake_records(&self) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(&s.inspect_local_intakes())?))
    }
    pub fn begin_local_intake(
        &self,
        path: String,
        scratch_directory: Option<String>,
        operation_id: String,
        expected_revision: u64,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<LocalIntakeOperation>, EngineError> {
        let id = operation_id.parse().map_err(failed)?;
        let scratch = scratch_directory
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let snapshot = self.with(|s| {
            s.check_revision(Some(expected_revision))?;
            s.capture_local_intake(Path::new(&path), &scratch, id, control.control.clone())
        })?;
        let job = snapshot
            .job_id()
            .ok_or_else(|| failed("Missing local intake job"))?
            .to_string();
        Ok(Arc::new(LocalIntakeOperation {
            snapshot: Mutex::new(Some(snapshot)),
            job,
        }))
    }
    pub fn commit_local_intake_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        prepared: Arc<PreparedLocalData>,
        digest: String,
    ) -> Result<String, EngineError> {
        self.with_native_edit(&admission, |s| {
            let mut value = prepared
                .data
                .lock()
                .map_err(|_| SessionError::Other("Local intake handle unavailable".into()))?;
            let value = value.take().ok_or_else(|| {
                SessionError::Other("This intake was already accepted or discarded".into())
            })?;
            Ok(s.commit_local_intake(value, &digest)?.to_string())
        })
    }
}
