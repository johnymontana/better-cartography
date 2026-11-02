//! Run private analysis work outside the host's document lock. On return,
//! bind its report or publication to the same incarnation, run and approval.
use crate::{
    AgentDocumentControl, AgentRunControl, ChangeOrigin, InvokeRequest, InvokeTransport, Outcome,
    Session, SessionError,
    capabilities::{Capability, Kind, registry::Registry},
    invoke::outcome_of_error,
};
use serde_json::Value;

type Report = (Value, &'static str);
type Finish = Box<dyn FnOnce(&mut Session) -> Result<Report, SessionError> + Send>;
type Worker = Box<dyn FnOnce() -> Result<Finish, SessionError> + Send>;

struct Target {
    row: &'static Capability,
    request: InvokeRequest,
    registry: Registry,
    document: AgentDocumentControl,
    revision: u64,
    agent: Option<AgentRunControl>,
    origin: ChangeOrigin,
}

pub struct AnalysisInvocation {
    target: Target,
    worker: Worker,
}
pub struct CompletedAnalysisInvocation {
    target: Target,
    finish: Finish,
}

impl AnalysisInvocation {
    pub(crate) fn new<T: Send + 'static>(
        session: &Session,
        row: &'static Capability,
        request: InvokeRequest,
        registry: Registry,
        work: impl FnOnce() -> Result<T, SessionError> + Send + 'static,
        finish: impl FnOnce(&mut Session, T) -> Result<Report, SessionError> + Send + 'static,
    ) -> Self {
        let target = Target {
            row,
            request,
            registry,
            document: session.agent_document_control(),
            revision: session.revision(),
            agent: session.active_agent_run(),
            origin: session.change_origin(),
        };
        Self {
            target,
            worker: Box::new(move || {
                let staged = work()?;
                Ok(Box::new(move |session| finish(session, staged)))
            }),
        }
    }

    pub fn run(self) -> Result<CompletedAnalysisInvocation, InvokeTransport> {
        let finish = (self.worker)().map_err(|err| {
            InvokeTransport::from(outcome_of_error(
                self.target.row,
                &self.target.request.arguments,
                err,
            ))
        })?;
        Ok(CompletedAnalysisInvocation {
            target: self.target,
            finish,
        })
    }
}

impl CompletedAnalysisInvocation {
    pub fn origin(&self) -> ChangeOrigin {
        self.target.origin
    }

    pub fn finish(self, session: &mut Session) -> InvokeTransport {
        let target = self.target;
        if target.document.is_closed()
            || !target
                .document
                .same_document(&session.agent_document_control())
        {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_replaced".into(),
                scope: target.row.id.into(),
            }
            .into();
        }
        if let Some(agent) = &target.agent
            && let Err(outcome) = session.check_agent_control(agent, target.row.id)
        {
            return outcome.into();
        }
        if session.revision() != target.revision {
            return Outcome::StaleRevision {
                expected: target.revision,
                actual: session.revision(),
            }
            .into();
        }
        let previous = target.agent.as_ref().map(|agent| {
            let run = session.active_agent_control.replace(agent.clone());
            let gate = session.history.set_commit_control(Some(agent.commit()));
            (run, gate)
        });
        let outcome = match session.prepare_dispatch(&target.request, target.registry) {
            Err(failure) => failure.outcome,
            Ok(_) => match (self.finish)(session) {
                Ok((result, summary)) => {
                    if let Some(id) = &target.request.approval_id {
                        session.approvals.consume(id);
                    }
                    let revision = session.revision();
                    if target.row.kind == Kind::Action && revision == target.revision {
                        Outcome::Unchanged { revision }
                    } else {
                        Outcome::Success {
                            revision,
                            result,
                            summary: summary.into(),
                        }
                    }
                }
                Err(err) => outcome_of_error(target.row, &target.request.arguments, err),
            },
        };
        if let Some((run, gate)) = previous {
            session.history.set_commit_control(gate);
            session.active_agent_control = run;
        }
        outcome.into()
    }
}
