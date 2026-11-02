//! Native scenario staging, sealed to the same history that supplied the options.
use crate::{
    DocumentLifecycleControl, Engine, EngineError, NativeEditAdmission, TerrainOperationControl,
};
use carto_session::observer_cohorts::ReviewedScenario;
use std::sync::{Arc, Mutex};
fn error(m: impl ToString) -> EngineError {
    EngineError::Failed(m.to_string())
}
#[derive(uniffi::Object)]
pub struct PreparedObserverScenario {
    stage: Mutex<Option<ReviewedScenario>>,
    review: String,
}
#[uniffi::export]
impl PreparedObserverScenario {
    pub fn preview_json(&self) -> String {
        self.review.clone()
    }
    pub fn discard(&self) -> Result<(), EngineError> {
        self.stage.lock().map_err(error)?.take();
        Ok(())
    }
}
#[uniffi::export]
impl Engine {
    pub fn preview_lookout_season_link(&self, draft_json: String) -> Result<String, EngineError> {
        let draft = serde_json::from_str(&draft_json).map_err(error)?;
        self.with(|s| {
            Ok(serde_json::to_string(
                &s.preview_lookout_season_link(draft)?,
            )?)
        })
    }
    pub fn documented_lookout_seasons(&self) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(s.documented_lookout_seasons()?)?))
    }
    pub fn observer_scenario_options(&self) -> Result<String, EngineError> {
        self.with(|s| {
            Ok(serde_json::to_string(&serde_json::json!({
                "revision":s.revision(),"saved":s.project().visibility.is_some(),
                "scenarios":s.visibility_settings().settings.scenarios,
                "forks":s.geographic_forks().iter().filter_map(|f|s.project().layer(f.layer_id)
                    .map(|l|serde_json::json!({"id":l.id,"name":l.name}))).collect::<Vec<_>>()
            }))?)
        })
    }
    pub fn audit_observer_scenario(
        &self,
        id: String,
        after: Option<String>,
        membership: Option<String>,
        history: Arc<DocumentLifecycleControl>,
        control: Arc<TerrainOperationControl>,
    ) -> Result<String, EngineError> {
        let filter = membership
            .map(|value| serde_json::from_value(serde_json::Value::String(value)))
            .transpose()
            .map_err(error)?;
        let work = self.with(|s| {
            if history.control.is_closed()
                || history.control.incarnation_id() != s.agent_document_control().incarnation_id()
            {
                return Err(carto_session::SessionError::Other(
                    "Reopen the source audit in the current document.".into(),
                ));
            }
            s.capture_observer_scenario(id)
        })?;
        serde_json::to_string(&work.audit(after, filter, &control.control)?).map_err(error)
    }
    pub fn inspect_observer_scenario(
        &self,
        id: String,
        after: Option<String>,
        control: Arc<TerrainOperationControl>,
    ) -> Result<String, EngineError> {
        let work = self.with(|s| s.capture_observer_scenario(id))?;
        serde_json::to_string(&work.read(after, &control.control)?).map_err(error)
    }
    pub fn prepare_observer_scenario(
        &self,
        request_json: String,
        history: Arc<DocumentLifecycleControl>,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<PreparedObserverScenario>, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(error)?;
        let work = self.with(|s| {
            if s.agent_document_control().incarnation_id() != history.control.incarnation_id()
                || history.control.is_closed()
            {
                return Err(carto_session::SessionError::Other(
                    "Reopen the scenario editor in the current document.".into(),
                ));
            }
            s.begin_observer_scenario(request, control.control.clone())
        })?;
        let stage = work.prepare()?;
        let review = serde_json::to_string(&stage.review).map_err(error)?;
        Ok(Arc::new(PreparedObserverScenario {
            stage: Mutex::new(Some(stage)),
            review,
        }))
    }
    pub fn commit_observer_scenario_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        preview: Arc<PreparedObserverScenario>,
        digest: String,
    ) -> Result<String, EngineError> {
        let stage = preview
            .stage
            .lock()
            .map_err(error)?
            .take()
            .ok_or_else(|| error("This scenario preview has been settled."))?;
        self.with_native_edit(&admission, |s| {
            Ok(s.commit_observer_scenario(stage, &digest)?.to_string())
        })
    }
}
