//! Prepared read-only invocation: shared validation/capture under Session,
//! immutable SQL/IR/render work outside its lock, exact-source finish under it.
use crate::capabilities::registry::Registry;
use crate::invoke::{DispatchReady, outcome_of_error};
use crate::map_export::{
    MapExportCapture, MapExportControl, MapExportJob, MapPreview, MapPreviewSource,
    PreparedMapExport,
};
use crate::{AgentRunControl, InvokeRequest, InvokeTransport, Outcome, Session, SessionError};

pub enum PreparedInvocation {
    Complete(InvokeTransport),
    Analysis(Box<crate::analysis_invocation::AnalysisInvocation>),
    LabelPreview(Box<crate::LabelPreviewWork>),
    LabelOverlap(Box<crate::LabelOverlapWork>),
    DatabaseQuery(Box<crate::DatabaseQueryInvocation>),
    Preview(Box<PreviewInvocation>),
    ProposalPreview(Box<crate::ProposalPreviewInvocation>),
    ProposalBegin(Box<crate::ProposalBeginInvocation>),
    ProposalRetry(Box<crate::ProposalRetryInvocation>),
    Output(Box<crate::OutputInvocation>),
    Extent(Box<crate::ExtentInvocation>),
}
pub struct PreviewInvocation {
    capture: MapExportCapture,
    target: PreviewTarget,
}
pub struct PreparedPreviewInvocation {
    prepared: PreparedMapExport,
    target: PreviewTarget,
}
pub struct RenderingPreviewInvocation {
    job: MapExportJob,
    target: PreviewTarget,
}
pub struct CompletedPreviewInvocation {
    preview: MapPreview,
    target: PreviewTarget,
}
struct PreviewTarget {
    request: InvokeRequest,
    row: &'static crate::capabilities::Capability,
    source: MapPreviewSource,
    document_id: String,
    revision: u64,
    control: MapExportControl,
    agent: Option<AgentRunControl>,
    // Retained across actual SQL, native/GPU work and final source check.
    _cancel: Option<crate::agent_control::AgentReadCancellationLease>,
    _read: crate::terrain::TerrainReadLease,
    gpu: bool,
}
impl PreviewTarget {
    fn check(&self, session: &Session) -> Result<(), Outcome> {
        if let Some(agent) = &self.agent {
            session.check_agent_control(agent, self.row.id)?;
        }
        self.control
            .terrain()
            .check_cancelled()
            .map_err(|_| Outcome::Cancelled { job_id: None })?;
        if session.document_id().to_string() != self.document_id {
            return Err(Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_replaced".into(),
                scope: self.row.id.into(),
            });
        }
        if session.revision() != self.revision {
            return Err(Outcome::StaleRevision {
                expected: self.revision,
                actual: session.revision(),
            });
        }
        self.source
            .check(session)
            .map_err(|error| outcome_of_error(self.row, &self.request.arguments, error))
    }
    fn failure(self, error: SessionError) -> InvokeTransport {
        if self.agent.as_ref().is_some_and(AgentRunControl::is_stopped)
            || self.control.terrain().check_cancelled().is_err()
        {
            return Outcome::Cancelled { job_id: None }.into();
        }
        outcome_of_error(self.row, &self.request.arguments, error).into()
    }
}
impl PreviewInvocation {
    /// Worker phase. SQL and terrain/mask source preparation use the captured
    /// private connection, with the exact owned Stop token, never the live DB.
    pub fn prepare(self) -> Result<PreparedPreviewInvocation, InvokeTransport> {
        match self.capture.prepare() {
            Ok(prepared) => Ok(PreparedPreviewInvocation {
                prepared,
                target: self.target,
            }),
            Err(error) => Err(self.target.failure(error)),
        }
    }
}
impl Session {
    /// Host orchestration seam for the same dispatcher. Non-preview operations
    /// complete here; previews return immutable work, with no ambient authority.
    pub fn prepare_invocation_for_document(
        &mut self,
        document_id: &str,
        request: InvokeRequest,
    ) -> PreparedInvocation {
        if document_id != self.document_id().to_string() {
            return PreparedInvocation::Complete(
                Outcome::Denied {
                    diagnostic: None,
                    reason_code: "host.document_closed_or_replaced".into(),
                    scope: request.operation_id,
                }
                .into(),
            );
        }
        self.prepare_invocation(request)
    }
    pub fn prepare_invocation(&mut self, request: InvokeRequest) -> PreparedInvocation {
        self.prepare_invocation_in(request, Registry::PRODUCTION)
    }
    pub(crate) fn prepare_invocation_in(
        &mut self,
        request: InvokeRequest,
        registry: Registry,
    ) -> PreparedInvocation {
        let DispatchReady {
            row,
            mut arguments,
            handler,
        } = match self.prepare_dispatch(&request, registry) {
            Ok(ready) => ready,
            Err(failure) => return PreparedInvocation::Complete(failure.outcome.into()),
        };
        if row.id == "capability.registry.run" {
            return match crate::capabilities::prepare_registry_target(&mut arguments) {
                Ok(inner) => self.prepare_invocation_in(inner, registry),
                Err(outcome) => PreparedInvocation::Complete(outcome.into()),
            };
        }
        if row.id == "label.preview.render" {
            return match serde_json::from_value::<crate::LabelPreviewOptions>(
                serde_json::Value::Object(arguments.values().clone()),
            ) {
                Ok(options) => match self.capture_label_preview(options) {
                    Ok(work) => PreparedInvocation::LabelPreview(Box::new(work)),
                    Err(error) => PreparedInvocation::Complete(error.into_outcome().into()),
                },
                Err(error) => PreparedInvocation::Complete(
                    Outcome::problem("/", "label_preview", error.to_string()).into(),
                ),
            };
        }
        if row.id == "agent.proposal.begin_labels" {
            return match serde_json::from_value::<crate::LabelOverlapRequest>(
                serde_json::Value::Object(arguments.values().clone()),
            ) {
                Ok(request) => match self.capture_label_overlap(request) {
                    Ok(work) => PreparedInvocation::LabelOverlap(Box::new(work)),
                    Err(error) => PreparedInvocation::Complete(error.into_outcome().into()),
                },
                Err(error) => PreparedInvocation::Complete(
                    Outcome::problem("/", "label_overlap", error.to_string()).into(),
                ),
            };
        }
        if row.id == "agent.proposal.begin" {
            return match crate::proposal::spec_from_arguments(&arguments) {
                Ok(spec) => match self.capture_proposal_begin(spec) {
                    Ok(Ok(work)) => PreparedInvocation::ProposalBegin(Box::new(work)),
                    Ok(Err(record)) => PreparedInvocation::Complete(
                        Outcome::Success {
                            revision: self.revision(),
                            result: serde_json::to_value(record).unwrap_or_default(),
                            summary: "Existing proposal receipt; not applied again".into(),
                        }
                        .into(),
                    ),
                    Err(e) => PreparedInvocation::Complete(e.into_outcome().into()),
                },
                Err(outcome) => PreparedInvocation::Complete(outcome.into()),
            };
        }
        if row.id == "agent.proposal.retry" {
            return match serde_json::from_value::<crate::ProposalRetrySpec>(
                serde_json::Value::Object(arguments.values().clone()),
            ) {
                Ok(spec) => match self.capture_proposal_retry(spec) {
                    Ok(work) => PreparedInvocation::ProposalRetry(Box::new(work)),
                    Err(error) => PreparedInvocation::Complete(error.into_outcome().into()),
                },
                Err(error) => PreparedInvocation::Complete(
                    Outcome::problem("/", "proposal", error.to_string()).into(),
                ),
            };
        }
        if row.id == "agent.proposal.preview" {
            let parsed = (|| -> Result<_, SessionError> {
                Ok((
                    arguments.str("operation_id")?,
                    crate::ProposalPreviewOptions {
                        width: arguments.get("width")?,
                        height: arguments.get("height")?,
                        extent: arguments.opt("extent")?,
                    },
                ))
            })();
            return match parsed {
                Ok((id, options)) => match self.capture_proposal_preview(&id, options) {
                    Ok(work) => PreparedInvocation::ProposalPreview(Box::new(work)),
                    Err(error) => PreparedInvocation::Complete(error.into_outcome().into()),
                },
                Err(error) => PreparedInvocation::Complete(
                    outcome_of_error(row, &request.arguments, error).into(),
                ),
            };
        }
        if matches!(
            row.id,
            "terrain.visibility.scenario.get"
                | "terrain.visibility.scenario.audit"
                | "terrain.visibility.scenario.preview"
                | "terrain.visibility.scenario.apply"
        ) {
            return match crate::observer_cohorts::ScenarioCall::capture(
                self,
                &mut arguments,
                row.id,
            ) {
                Ok(call) => PreparedInvocation::Analysis(Box::new(
                    crate::analysis_invocation::AnalysisInvocation::new(
                        self,
                        row,
                        request,
                        registry,
                        move || call.prepare(),
                        |session, done| done.finish(session),
                    ),
                )),
                Err(err) => PreparedInvocation::Complete(
                    outcome_of_error(row, &request.arguments, err).into(),
                ),
            };
        }
        if matches!(
            row.id,
            "data.geographic.get" | "data.geographic.preview" | "data.geographic.apply"
        ) {
            return match crate::geographic_fork::invocation::Call::capture(
                self,
                &mut arguments,
                row.id,
            ) {
                Ok(call) => PreparedInvocation::Analysis(Box::new(
                    crate::analysis_invocation::AnalysisInvocation::new(
                        self,
                        row,
                        request,
                        registry,
                        move || call.prepare(),
                        |session, done| done.finish(session),
                    ),
                )),
                Err(err) => PreparedInvocation::Complete(
                    outcome_of_error(row, &request.arguments, err).into(),
                ),
            };
        }
        if matches!(
            row.id,
            "data.geometry.check"
                | "data.geometry.preview_repair"
                | "data.geometry.apply_repair"
                | "data.result.preview"
                | "data.result.apply"
                | "data.result.check"
                | "data.result.check_estimate"
        ) {
            return match self.prepare_extract_invocation(
                row,
                request.clone(),
                &mut arguments,
                registry,
            ) {
                Ok(work) => PreparedInvocation::Analysis(Box::new(work)),
                Err(err) => PreparedInvocation::Complete(
                    match arguments.take_decode_problem() {
                        Some(problem) => Outcome::validation(vec![problem]),
                        None => outcome_of_error(row, &request.arguments, err),
                    }
                    .into(),
                ),
            };
        }
        if row.id == "data.database.query" {
            return match crate::database_read::prepare(self, &mut arguments) {
                Ok(query) => PreparedInvocation::DatabaseQuery(Box::new(query)),
                Err(error) => PreparedInvocation::Complete(
                    match arguments.take_decode_problem() {
                        Some(problem) => Outcome::validation(vec![problem]),
                        None => outcome_of_error(row, &request.arguments, error),
                    }
                    .into(),
                ),
            };
        }
        if matches!(row.id, "export.extent.check" | "export.extent_remote.check") {
            return match crate::output::prepare_extent(self, row.id, &mut arguments) {
                Ok(invocation) => invocation,
                Err(error) => PreparedInvocation::Complete(
                    match arguments.take_decode_problem() {
                        Some(problem) => Outcome::validation(vec![problem]),
                        None => outcome_of_error(row, &request.arguments, error),
                    }
                    .into(),
                ),
            };
        }
        if matches!(
            row.id,
            "export.raster.run"
                | "export.svg.run"
                | "export.raster_remote.run"
                | "export.svg_remote.run"
        ) {
            return match crate::output::prepare(self, row.id, &mut arguments) {
                Ok(invocation) => invocation,
                Err(error) => PreparedInvocation::Complete(
                    match arguments.take_decode_problem() {
                        Some(problem) => Outcome::validation(vec![problem]),
                        None => outcome_of_error(row, &request.arguments, error),
                    }
                    .into(),
                ),
            };
        }
        if !matches!(
            row.id,
            "render.png.render"
                | "render.svg.render"
                | "render.png_remote.render"
                | "render.svg_remote.render"
        ) {
            // The gateway has already validated and gated this request. Execute
            // with those exact resolved arguments, without a second policy call.
            return PreparedInvocation::Complete(
                self.dispatch_ready_transport(
                    request,
                    DispatchReady {
                        row,
                        arguments,
                        handler,
                    },
                )
                .0,
            );
        }
        let agent = self.active_agent_run();
        let control = match MapExportControl::preview() {
            Ok(control) => control,
            Err(error) => {
                return PreparedInvocation::Complete(
                    outcome_of_error(row, &request.arguments, error).into(),
                );
            }
        };
        let cancel = match agent
            .as_ref()
            .map(|agent| agent.track_read_cancellation(control.terrain().cancellation_token()))
            .transpose()
        {
            Ok(cancel) => cancel,
            Err(error) => {
                return PreparedInvocation::Complete(
                    outcome_of_error(row, &request.arguments, error).into(),
                );
            }
        };
        let input =
            match crate::capabilities::prepare_render_input(self, row.id, &mut arguments, &control)
            {
                Ok(input) => input,
                Err(error) => {
                    return PreparedInvocation::Complete(
                        match arguments.take_decode_problem() {
                            Some(problem) => Outcome::validation(vec![problem]),
                            None => outcome_of_error(row, &request.arguments, error),
                        }
                        .into(),
                    );
                }
            };
        match input {
            crate::capabilities::RenderInput::Immediate(transport) => {
                PreparedInvocation::Complete(transport)
            }
            crate::capabilities::RenderInput::Capture { capture, gpu } => {
                let source = match capture.preview_source() {
                    Ok(source) => source,
                    Err(error) => {
                        return PreparedInvocation::Complete(
                            outcome_of_error(row, &request.arguments, error).into(),
                        );
                    }
                };
                let read = match source.register(control.terrain()) {
                    Ok(read) => read,
                    Err(error) => {
                        return PreparedInvocation::Complete(
                            outcome_of_error(row, &request.arguments, error).into(),
                        );
                    }
                };
                PreparedInvocation::Preview(Box::new(PreviewInvocation {
                    capture: *capture,
                    target: PreviewTarget {
                        request,
                        row,
                        source,
                        document_id: self.document_id().to_string(),
                        revision: self.revision(),
                        control,
                        agent,
                        _cancel: cancel,
                        _read: read,
                        gpu,
                    },
                }))
            }
        }
    }
    /// Short exact-source barrier after off-lock preparation. No warnings are
    /// published yet: rendering may still fail, be stopped, or lose its source.
    pub fn finish_preview_preparation(
        &self,
        prepared: PreparedPreviewInvocation,
    ) -> Result<RenderingPreviewInvocation, InvokeTransport> {
        if let Err(outcome) = prepared.target.check(self) {
            return Err(outcome.into());
        }
        match self.finish_map_preview(prepared.prepared) {
            Ok(job) => Ok(RenderingPreviewInvocation {
                job,
                target: prepared.target,
            }),
            Err(error) => Err(prepared.target.failure(error)),
        }
    }
    /// Publish only the actual completed preview of this still-current source.
    /// Stale/Stop/refusal paths leave newer scene warnings untouched.
    pub fn finish_preview_invocation(
        &mut self,
        completed: CompletedPreviewInvocation,
    ) -> InvokeTransport {
        if let Err(outcome) = completed.target.check(self) {
            return outcome.into();
        }
        let transport = match crate::capabilities::complete_render_output(
            completed.target.row.id,
            completed.target.revision,
            completed.preview,
        ) {
            Ok(transport) => transport,
            Err(error) => return completed.target.failure(error),
        };
        self.last_warnings.replace(transport.1);
        if let Some(id) = completed.target.request.approval_id.as_deref() {
            self.approvals.consume(id);
        }
        transport.0
    }
}
impl RenderingPreviewInvocation {
    /// Worker phase. CPU strips and optional Metal rendering share immutable
    /// Final IR and keep all physical guards until CPU/GPU completion.
    pub fn render(self) -> Result<CompletedPreviewInvocation, InvokeTransport> {
        let result = if self.target.gpu {
            #[cfg(feature = "offscreen")]
            {
                self.job.render_preview_gpu()
            }
            #[cfg(not(feature = "offscreen"))]
            {
                Err(SessionError::Other(
                    "offscreen GPU backend not built".into(),
                ))
            }
        } else {
            self.job.render_preview()
        };
        match result {
            Ok(preview) => Ok(CompletedPreviewInvocation {
                preview,
                target: self.target,
            }),
            Err(error) => Err(self.target.failure(error)),
        }
    }
}
