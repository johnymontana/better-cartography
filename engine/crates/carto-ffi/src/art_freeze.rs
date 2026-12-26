//! A sheet holds only one review at a time. Its source is captured under
//! the engine lock. Preparation and Stop do not acquire that lock.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::{FreezeCapture, FreezeRequest, PreparedFreeze};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

fn failed(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

#[derive(uniffi::Object)]
pub struct FreezeOperation {
    cancel: Arc<AtomicBool>,
    capture: Mutex<Option<FreezeCapture>>,
    ready: Mutex<Option<PreparedFreeze>>,
}

#[uniffi::export]
impl FreezeOperation {
    /// Run on a worker. Only the report crosses into the native host.
    pub fn prepare(&self) -> Result<String, EngineError> {
        let capture = self
            .capture
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("This freeze has already started."))?;
        let prepared = capture.prepare(self.cancel.clone())?;
        let report = serde_json::to_string(prepared.report()).map_err(failed)?;
        let mut slot = self.ready.lock().map_err(failed)?;
        if self.cancel.load(Ordering::Acquire) {
            return Err(failed("Freeze cancelled."));
        }
        *slot = Some(prepared);
        Ok(report)
    }

    /// The same cancellation token interrupts the private database queries,
    /// the label pass and conversion, and refuses publication of a late result.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        if let Ok(mut slot) = self.ready.lock() {
            slot.take();
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn art_freeze_capture(
        &self,
        incarnation: String,
        revision: u64,
        request_json: String,
    ) -> Result<Arc<FreezeOperation>, EngineError> {
        let request: FreezeRequest = serde_json::from_str(&request_json).map_err(failed)?;
        let capture = self.with(|s| {
            s.check_page_snapshot(&incarnation, revision)?;
            s.capture_freeze(request)
        })?;
        Ok(Arc::new(FreezeOperation {
            cancel: Arc::default(),
            capture: Mutex::new(Some(capture)),
            ready: Mutex::new(None),
        }))
    }

    /// Consume the reviewed tree exactly once. Return its new group's id
    /// directly, so no fallible JSON decoding follows a native commit.
    pub fn art_freeze_apply(
        &self,
        admission: Arc<NativeEditAdmission>,
        operation: Arc<FreezeOperation>,
    ) -> Result<String, EngineError> {
        let prepared = operation
            .ready
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Prepare and review this copy before applying."))?;
        self.with_native_edit(&admission, |s| {
            s.insert_freeze(prepared)
                .map(|result| result.group.to_string())
        })
    }
}
