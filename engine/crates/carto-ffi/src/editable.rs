//! One immutable worker capture per inspection or geographic edit. Native
//! Apply consumes the exact preview. Stop does not acquire the session lock.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_core::editable::EditRequest;
use carto_session::derived::editable::{EditCapture, PreparedEdit};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

fn fail(e: impl ToString) -> EngineError {
    EngineError::Failed(e.to_string())
}

#[derive(uniffi::Object)]
pub struct EditableJob {
    cancel: Arc<AtomicBool>,
    capture: Mutex<Option<(EditCapture, Option<EditRequest>)>>,
    ready: Mutex<Option<PreparedEdit>>,
}

#[uniffi::export]
impl EditableJob {
    pub fn run(&self) -> Result<String, EngineError> {
        let (capture, request) = self
            .capture
            .lock()
            .map_err(fail)?
            .take()
            .ok_or_else(|| fail("The geographic operation has already run."))?;
        let json = if let Some(request) = request {
            let prepared = capture.prepare(request, self.cancel.clone())?;
            let text = serde_json::to_string(prepared.preview()).map_err(fail)?;
            let mut slot = self.ready.lock().map_err(fail)?;
            if self.cancel.load(Ordering::Acquire) {
                return Err(fail("Edit cancelled."));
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
    pub fn prepare_editable(
        &self,
        layer_id: String,
        request_json: Option<String>,
    ) -> Result<Arc<EditableJob>, EngineError> {
        let request = request_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(fail)?;
        let capture = self.with(|s| s.capture_editable(&layer_id))?;
        Ok(Arc::new(EditableJob {
            cancel: Arc::default(),
            capture: Mutex::new(Some((capture, request))),
            ready: Mutex::new(None),
        }))
    }

    pub fn commit_editable_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        job: Arc<EditableJob>,
    ) -> Result<String, EngineError> {
        let prepared = job
            .ready
            .lock()
            .map_err(fail)?
            .take()
            .ok_or_else(|| fail("Review a geographic edit before applying."))?;
        self.with_native_edit(&admission, |s| {
            s.insert_editable(prepared)
                .map(|value| value.layer_id.to_string())
        })
    }
}
