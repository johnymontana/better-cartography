//! Native refresh owns the same reviewed source generation as the typed worker.
use crate::{Engine, EngineError, NativeEditAdmission, TerrainOperationControl};
use carto_session::local_intake::{ReviewedTableRefresh, TableRefreshRequest};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(uniffi::Object)]
pub struct ReviewedWorkbookRefresh {
    prepared: Mutex<Option<ReviewedTableRefresh>>,
    report: String,
}
#[uniffi::export]
impl ReviewedWorkbookRefresh {
    pub fn report_json(&self) -> String {
        self.report.clone()
    }
}
#[uniffi::export]
impl Engine {
    pub fn preview_workbook_refresh(
        &self,
        request_json: String,
        path: String,
        scratch_directory: Option<String>,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<ReviewedWorkbookRefresh>, EngineError> {
        let request: TableRefreshRequest =
            serde_json::from_str(&request_json).map_err(|e| EngineError::Failed(e.to_string()))?;
        let scratch = scratch_directory
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let work = self.with(|s| {
            s.capture_table_refresh(request, Path::new(&path), &scratch, control.control.clone())
        })?;
        let prepared = work.run()?;
        let report = serde_json::to_string(&prepared.report)
            .map_err(|e| EngineError::Failed(e.to_string()))?;
        Ok(Arc::new(ReviewedWorkbookRefresh {
            prepared: Mutex::new(Some(prepared)),
            report,
        }))
    }
    pub fn apply_workbook_refresh_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        reviewed: Arc<ReviewedWorkbookRefresh>,
        digest: String,
    ) -> Result<String, EngineError> {
        self.with_native_edit(&admission, |s| {
            let prepared = reviewed
                .prepared
                .lock()
                .map_err(|_| {
                    carto_session::SessionError::Other("Refresh handle unavailable".into())
                })?
                .take()
                .ok_or_else(|| {
                    carto_session::SessionError::Other(
                        "This refresh has already been settled".into(),
                    )
                })?;
            s.apply_table_refresh(prepared, &digest)
                .map(|id| id.to_string())
        })
    }
}
