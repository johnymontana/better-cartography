//! Native geographic inspection and reviewed edits over the shared session implementation.
use crate::{Engine, EngineError, NativeEditAdmission, TerrainOperationControl};
use carto_session::geographic_fork::{BeginGeographicEdit, ReviewedGeographicEdit};
use std::sync::{Arc, Mutex};

fn error(s: impl ToString) -> EngineError {
    EngineError::Failed(s.to_string())
}

#[derive(uniffi::Object)]
pub struct PreparedGeographicEdit {
    stage: Mutex<Option<ReviewedGeographicEdit>>,
    review: String,
    previous: Option<String>,
}
#[uniffi::export]
impl PreparedGeographicEdit {
    pub fn preview_json(&self) -> String {
        self.review.clone()
    }
    pub fn applied_layer(&self) -> Option<String> {
        self.previous.clone()
    }
    pub fn discard(&self) -> Result<(), EngineError> {
        self.stage.lock().map_err(error)?.take();
        Ok(())
    }
}
#[uniffi::export]
impl Engine {
    pub fn geographic_forks(&self) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(&s.geographic_forks())?))
    }
    pub fn geographic_inspection(
        &self,
        layer: String,
        query_json: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<String, EngineError> {
        let layer = layer.parse().map_err(error)?;
        let query = serde_json::from_str(&query_json).map_err(error)?;
        let work = self.with(|s| s.snapshot_geographic_inspection(layer))?;
        let (revision, page) = work.read(query, &control.control)?;
        serde_json::to_string(&serde_json::json!({"revision":revision,"page":page})).map_err(error)
    }
    pub fn prepare_geographic_edit(
        &self,
        request_json: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<PreparedGeographicEdit>, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(error)?;
        let captured =
            self.with(|s| s.begin_geographic_edit_controlled(request, control.control.clone()))?;
        let (stage, review, previous) = match captured {
            BeginGeographicEdit::Applied(layer) => (None, String::new(), Some(layer.to_string())),
            BeginGeographicEdit::New(work) => {
                let stage = work.prepare()?;
                let review = serde_json::to_string(&stage.review).map_err(error)?;
                (Some(stage), review, None)
            }
        };
        Ok(Arc::new(PreparedGeographicEdit {
            stage: Mutex::new(stage),
            review,
            previous,
        }))
    }
    pub fn commit_geographic_edit_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        prepared: Arc<PreparedGeographicEdit>,
        accepted_digest: String,
    ) -> Result<String, EngineError> {
        let stage = prepared
            .stage
            .lock()
            .map_err(error)?
            .take()
            .ok_or_else(|| error("The geographic preview was already settled."))?;
        self.with_native_edit(&admission, |s| {
            Ok(s.commit_geographic_edit(stage, &accepted_digest)?
                .to_string())
        })
    }
}
