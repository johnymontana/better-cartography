//! One detached read or import per job. Cancel closes both the worker
//! token and History publication permit, including after preparation.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::local::{LocalCapture, LocalPrepared, LocalStop, PreparedSheetJoin};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

fn failed(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

#[derive(uniffi::Object)]
pub struct LocalIntakeJob {
    stop: LocalStop,
    path: PathBuf,
    input: Mutex<Option<LocalCapture>>,
    prepared: Mutex<Option<LocalPrepared>>,
}

#[uniffi::export]
impl LocalIntakeJob {
    pub fn cancel(&self) {
        self.stop.cancel()
    }
    pub fn inspect(&self) -> Result<String, EngineError> {
        serde_json::to_string(&self.stop.inspect(&self.path)?).map_err(failed)
    }
    pub fn worksheet_names(&self) -> Result<Vec<String>, EngineError> {
        Ok(self.stop.worksheet_names(&self.path)?)
    }
    pub fn inspect_sheet(&self, options: String) -> Result<String, EngineError> {
        let options = serde_json::from_str(&options).map_err(failed)?;
        serde_json::to_string(&self.stop.inspect_with(&self.path, Some(&options))?).map_err(failed)
    }
    pub fn prepare(&self) -> Result<(), EngineError> {
        let input = self
            .input
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("No pending local import"))?;
        let ready = input.prepare(self.stop.clone())?;
        *self.prepared.lock().map_err(failed)? = Some(ready);
        Ok(())
    }
}

/// One sealed join, with the inspection job's cancellation token. Moving
/// this handle to the native edit never reopens the source workbook.
#[derive(uniffi::Object)]
pub struct SheetJoinJob {
    prepared: Mutex<Option<PreparedSheetJoin>>,
}

#[uniffi::export]
impl Engine {
    pub fn parquet_revision(
        &self,
        layer_id: String,
        job: Arc<LocalIntakeJob>,
    ) -> Result<String, EngineError> {
        let report = self.with(|s| s.parquet_revision(&layer_id, &job.path, &job.stop))?;
        serde_json::to_string(&report).map_err(failed)
    }

    pub fn kml_imports(&self) -> Result<String, EngineError> {
        let batches = self.with(|s| Ok(s.kml_imports()))?;
        serde_json::to_string(&batches).map_err(failed)
    }

    pub fn review_sheet_join(
        &self,
        layer_id: String,
        job: Arc<LocalIntakeJob>,
        mapping_json: Option<String>,
    ) -> Result<String, EngineError> {
        let mapping = mapping_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(failed)?;
        let capture = self.with(|s| s.capture_sheet_join(&layer_id))?;
        let report = capture.review(&job.path, mapping, &job.stop)?;
        serde_json::to_string(&report).map_err(failed)
    }

    pub fn prepare_sheet_join(
        &self,
        layer_id: String,
        job: Arc<LocalIntakeJob>,
        report_json: String,
    ) -> Result<Arc<SheetJoinJob>, EngineError> {
        let report = serde_json::from_str(&report_json).map_err(failed)?;
        let capture = self.with(|s| s.capture_sheet_join(&layer_id))?;
        let prepared = capture.prepare(&job.path, &report, &job.stop)?;
        Ok(Arc::new(SheetJoinJob {
            prepared: Mutex::new(Some(prepared)),
        }))
    }

    pub fn apply_sheet_join_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        job: Arc<SheetJoinJob>,
    ) -> Result<(), EngineError> {
        let prepared = job
            .prepared
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Prepare the spreadsheet join again"))?;
        self.with_native_edit(&admission, |s| s.publish_sheet_join(prepared))
    }

    pub fn local_inspector(&self, path: String) -> Arc<LocalIntakeJob> {
        Arc::new(LocalIntakeJob {
            stop: LocalStop::default(),
            path: path.into(),
            input: Mutex::default(),
            prepared: Mutex::default(),
        })
    }
    pub fn local_import(
        &self,
        path: String,
        selection_json: String,
    ) -> Result<Arc<LocalIntakeJob>, EngineError> {
        let path = PathBuf::from(path);
        let selection = serde_json::from_str(&selection_json).map_err(failed)?;
        let captured = self.with(|s| s.capture_local(&path, selection))?;
        Ok(Arc::new(LocalIntakeJob {
            stop: LocalStop::default(),
            path,
            input: Mutex::new(Some(captured)),
            prepared: Mutex::default(),
        }))
    }
    pub fn publish_local_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        job: Arc<LocalIntakeJob>,
    ) -> Result<String, EngineError> {
        let prepared = job
            .prepared
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Prepare an import first"))?;
        self.with_native_edit(&admission, |s| {
            s.publish_local(prepared).map(|layer| layer.id)
        })
    }
}
