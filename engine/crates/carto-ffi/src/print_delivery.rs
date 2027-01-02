//! A reviewed export keeps the registry and lifecycle of the document reviewed.
use std::path::Path;
use std::sync::Arc;

use carto_core::print_preset::ExportPreset;
use carto_session::{
    AgentDocumentControl, JobRegistry, JobRequest, PrintReview, Session, SessionError,
};

use crate::{
    DocumentLifecycleControl, Engine, EngineError, ExportListener, NativeEditAdmission,
    preflight::PreparedPreflightRemedy,
};

#[derive(uniffi::Object)]
pub struct ReviewedPrintJob {
    job: carto_session::PreparedPrintExport,
    registry: Arc<JobRegistry>,
    origin: AgentDocumentControl,
}

#[uniffi::export]
impl ReviewedPrintJob {
    pub fn run(
        &self,
        path: String,
        listener: Option<Arc<dyn ExportListener>>,
    ) -> Result<String, EngineError> {
        let stopped =
            || self.origin.is_closed() || listener.as_ref().is_some_and(|l| l.cancel_requested());
        if stopped() {
            return Err(SessionError::Cancelled.into());
        }
        let result = self
            .job
            .run(
                &self.registry,
                JobRequest::default(),
                Path::new(&path),
                &mut |p| {
                    !stopped()
                        && listener
                            .as_ref()
                            .is_none_or(|l| l.progress(p.done_rows, p.total_rows))
                },
                &stopped,
            )?
            .into_new()?;
        serde_json::to_string(&result).map_err(|e| EngineError::from(SessionError::from(e)))
    }
}
pub(super) fn verify_owner(
    s: &Session,
    owner: &DocumentLifecycleControl,
) -> Result<(), SessionError> {
    if owner.control.is_closed() || !owner.control.same_document(&s.agent_document_control()) {
        return Err(SessionError::Other(
            "The reviewed document was closed or replaced.".into(),
        ));
    }
    Ok(())
}

#[uniffi::export]
impl Engine {
    pub fn export_preset_list(
        &self,
        owner: Arc<DocumentLifecycleControl>,
    ) -> Result<String, EngineError> {
        self.with(|s| {
            verify_owner(s, &owner)?;
            Ok(serde_json::to_string(&s.export_preset_list())?)
        })
    }
    pub fn set_export_preset(
        &self,
        admission: Arc<NativeEditAdmission>,
        expected_revision: u64,
        name: String,
        preset_json: Option<String>,
    ) -> Result<bool, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.set_export_preset(
                expected_revision,
                name,
                preset_json
                    .as_deref()
                    .map(serde_json::from_str::<ExportPreset>)
                    .transpose()?,
            )
        })
    }
    pub fn inspect_print_preset(
        &self,
        owner: Arc<DocumentLifecycleControl>,
        name: String,
        draft_json: Option<String>,
    ) -> Result<String, EngineError> {
        let draft = draft_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(SessionError::from)?;
        let captured = self.with(|s| {
            verify_owner(s, &owner)?;
            s.capture_print_inspection(&name, draft)
        })?;
        let checked = captured.inspect()?;
        let review = self.with(|s| {
            verify_owner(s, &owner)?;
            s.finish_print_inspection(checked)
        })?;
        serde_json::to_string(&review).map_err(|e| EngineError::from(SessionError::from(e)))
    }
    pub fn accept_print_warning(
        &self,
        owner: Arc<DocumentLifecycleControl>,
        review_json: String,
        row: u32,
    ) -> Result<String, EngineError> {
        self.with(|s| {
            verify_owner(s, &owner)?;
            let mut review: PrintReview = serde_json::from_str(&review_json)?;
            if !review.preflight.is_current(s.document_id(), s.revision()) {
                return Err(SessionError::Other(
                    "This export review is out of date.".into(),
                ));
            }
            review.accept(row)?;
            Ok(serde_json::to_string(&review)?)
        })
    }
    pub fn prepare_print_remedy(
        &self,
        owner: Arc<DocumentLifecycleControl>,
        review_json: String,
        row: u32,
        choice: u32,
    ) -> Result<Arc<PreparedPreflightRemedy>, EngineError> {
        let review: PrintReview = serde_json::from_str(&review_json).map_err(SessionError::from)?;
        let (snapshot, document) = self.with(|s| {
            verify_owner(s, &owner)?;
            Ok((s.preflight_snapshot(), s.agent_document_control()))
        })?;
        PreparedPreflightRemedy::prepare(self, snapshot, document, |snapshot| {
            snapshot.print_remedy(&review, row, choice)
        })
    }
    pub fn prepare_reviewed_print(
        &self,
        owner: Arc<DocumentLifecycleControl>,
        name: String,
        review_json: Option<String>,
        draft_json: Option<String>,
    ) -> Result<Arc<ReviewedPrintJob>, EngineError> {
        self.with(|s| {
            verify_owner(s, &owner)?;
            let old: Option<PrintReview> = review_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?;
            let job = match draft_json.as_deref() {
                Some(raw) => s.prepare_reviewed_draft(serde_json::from_str(raw)?, old.as_ref())?,
                None => s.prepare_reviewed_export(&name, old.as_ref())?,
            };
            Ok(Arc::new(ReviewedPrintJob {
                job,
                registry: s.jobs(),
                origin: s.agent_document_control(),
            }))
        })
    }
}
