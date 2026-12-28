//! A native sheet owns one retained review. Work and Stop run without the
//! engine lock; History admission is held only for the final group edit.
use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::profile::{PreparedProfile, ProfileCapture};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

fn failed(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

#[derive(uniffi::Object)]
pub struct RouteProfileJob {
    pending: Mutex<Option<ProfileCapture>>,
    ready: Mutex<Option<PreparedProfile>>,
    stop: Arc<AtomicBool>,
}
#[uniffi::export]
impl RouteProfileJob {
    pub fn run(&self) -> Result<String, EngineError> {
        let capture = self
            .pending
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Profile already started"))?;
        let result = capture.prepare(self.stop.clone())?;
        let text = serde_json::to_string(
            &serde_json::json!({"report":result.report(),"positions":result.preview_positions()}),
        )
        .map_err(failed)?;
        let mut slot = self.ready.lock().map_err(failed)?;
        if self.stop.load(Ordering::Acquire) {
            return Err(failed("Profile cancelled"));
        }
        *slot = Some(result);
        Ok(text)
    }
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut slot) = self.ready.lock() {
            slot.take();
        }
    }
}
#[uniffi::export]
impl Engine {
    pub fn describe_route_profile(&self, art_id: String) -> Result<String, EngineError> {
        let id = art_id.parse().map_err(failed)?;
        let value = self.with(|s| s.profile_describe(id))?;
        serde_json::to_string(&value).map_err(failed)
    }
    pub fn prepare_route_profile(
        &self,
        incarnation: String,
        revision: u64,
        request_json: String,
    ) -> Result<Arc<RouteProfileJob>, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(failed)?;
        let capture = self.with(|s| {
            s.check_page_snapshot(&incarnation, revision)?;
            s.capture_profile(request)
        })?;
        Ok(Arc::new(RouteProfileJob {
            pending: Mutex::new(Some(capture)),
            ready: Mutex::default(),
            stop: Arc::default(),
        }))
    }
    pub fn apply_route_profile(
        &self,
        admission: Arc<NativeEditAdmission>,
        job: Arc<RouteProfileJob>,
    ) -> Result<String, EngineError> {
        let stage = job
            .ready
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Review the profile before applying"))?;
        self.with_native_edit(&admission, |s| {
            s.insert_profile(stage).map(|id| id.to_string())
        })
    }
    pub fn detach_route_profile(
        &self,
        admission: Arc<NativeEditAdmission>,
        art_id: String,
        revision: u64,
    ) -> Result<bool, EngineError> {
        let id = art_id.parse().map_err(failed)?;
        self.with_native_edit(&admission, |s| s.detach_profile(id, revision))
    }
}
