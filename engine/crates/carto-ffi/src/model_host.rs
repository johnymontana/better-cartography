//! Typed local model worker plumbing; policy, identity, jobs and Stop remain in
//! carto-session. No paths, provider selection or hashing is implemented here.
use crate::{AgentRunControl, Engine, EngineError, NativeEffectAdmission};
use std::sync::Arc;

#[uniffi::export(with_foreign)]
pub trait ModelVerificationCancellation: Send + Sync {
    fn cancelled(&self);
}

#[derive(uniffi::Object)]
pub struct ModelVerificationJob {
    job: carto_session::ModelVerificationJob,
}

#[uniffi::export]
impl ModelVerificationJob {
    pub fn id(&self) -> String {
        self.job.id().into()
    }
    pub fn start(&self) -> Result<(), EngineError> {
        self.job.start().map_err(Into::into)
    }
    pub fn claim_publication(&self) -> NativeEffectAdmission {
        self.job.claim_publication().into()
    }
    pub fn finish(
        &self,
        result_json: Option<String>,
        diagnostic: Option<String>,
        cancelled: bool,
    ) -> String {
        let result = result_json.and_then(|text| serde_json::from_str(&text).ok());
        self.job.finish(result, diagnostic, cancelled).to_json()
    }
}
#[derive(uniffi::Enum)]
pub enum ModelVerificationPreparation {
    Prepared { job: Arc<ModelVerificationJob> },
    Existing { outcome_json: String },
}
#[uniffi::export]
impl Engine {
    pub fn prepare_model_verification(
        &self,
        control: Arc<AgentRunControl>,
        request_json: String,
        cancellation: Arc<dyn ModelVerificationCancellation>,
    ) -> Result<ModelVerificationPreparation, EngineError> {
        let request = match carto_session::InvokeRequest::from_request_json(&request_json) {
            Ok(request) => request,
            Err(outcome) => {
                return Ok(ModelVerificationPreparation::Existing {
                    outcome_json: outcome.to_json(),
                });
            }
        };
        self.with(|session| {
            Ok(
                match session.prepare_model_verification(
                    &control.control,
                    request,
                    Arc::new(move || cancellation.cancelled()),
                ) {
                    carto_session::ModelVerificationPreparation::Prepared(job) => {
                        ModelVerificationPreparation::Prepared {
                            job: Arc::new(ModelVerificationJob { job: *job }),
                        }
                    }
                    carto_session::ModelVerificationPreparation::Existing(outcome) => {
                        ModelVerificationPreparation::Existing {
                            outcome_json: outcome.to_json(),
                        }
                    }
                },
            )
        })
    }
}
