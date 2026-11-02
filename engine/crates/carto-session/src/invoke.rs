//! `Session::invoke` (#43, ADR 0012): the one typed entry through which the
//! agent, `Engine.invoke` and `carto capability invoke` run an operation of
//! the capability manifest by its stable id, and the structured outcome
//! every call ends in.
//!
//! The order is fixed: find the row, refuse a row that is not
//! `implemented` (`unavailable` with its state), validate the arguments
//! against the row's schema, ask #322's policy gate, check the cheap
//! prerequisites, check `expected_revision`, run the handler, and map what
//! it returns. Change events are not copied into the outcome: they keep
//! flowing through `take_change_events` (the FFI's observer, `carto
//! --events`), so an observer sees each commit exactly once; correlate by
//! `revision`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::capabilities::registry::{self, Registry, Reply};
use crate::capabilities::{Availability, Capability, Effect, Kind, Prerequisite};
use crate::{Session, SessionError};

/// One call of an operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct InvokeRequest {
    /// A manifest row id, e.g. `layer.opacity.set`.
    pub operation_id: String,
    /// The row's arguments as a JSON object; `{}` when it takes none.
    pub arguments: Value,
    /// The project revision the arguments were built against; refused as
    /// `stale_revision` before dispatch when the project is elsewhere.
    pub expected_revision: Option<u64>,
    /// Passed to #497's job registry as the retry key; ignored by rows
    /// that start no job.
    pub idempotency_key: Option<String>,
    /// The id of an approval the user granted for exactly this call
    /// (#322, `policy`): a call that needs approval runs only with it, and
    /// any call carrying one runs only when it matches a grant.
    #[serde(default)]
    pub approval_id: Option<String>,
}

impl InvokeRequest {
    pub fn new(operation_id: impl Into<String>, arguments: Value) -> InvokeRequest {
        InvokeRequest {
            operation_id: operation_id.into(),
            arguments,
            expected_revision: None,
            idempotency_key: None,
            approval_id: None,
        }
    }

    /// A whole request from JSON text: `{"operation_id": …, "arguments":
    /// {…}, "expected_revision"?: n, "idempotency_key"?: "…",
    /// "approval_id"?: "…"}` (`Engine.invoke_request`). Text that is not
    /// such an object is a `validation_error` with code `invalid_json` at
    /// path `""`; `arguments` defaults to `{}`.
    pub fn from_request_json(text: &str) -> Result<InvokeRequest, Outcome> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            operation_id: String,
            #[serde(default)]
            arguments: Option<Value>,
            #[serde(default)]
            expected_revision: Option<u64>,
            #[serde(default)]
            idempotency_key: Option<String>,
            #[serde(default)]
            approval_id: Option<String>,
        }
        let wire: Wire = serde_json::from_str(text).map_err(|e| {
            Outcome::problem(
                "",
                "invalid_json",
                format!("the request is not a JSON request object: {e}"),
            )
        })?;
        Ok(InvokeRequest {
            operation_id: wire.operation_id,
            arguments: wire
                .arguments
                .unwrap_or_else(|| Value::Object(Default::default())),
            expected_revision: wire.expected_revision,
            idempotency_key: wire.idempotency_key,
            approval_id: wire.approval_id,
        })
    }

    /// A request from JSON text. Text that is not JSON (including `NaN`,
    /// `Infinity` and numbers out of `f64` range, which JSON cannot hold)
    /// is a `validation_error` with code `invalid_json` at path `""`.
    pub fn from_json(
        operation_id: &str,
        arguments_json: &str,
        expected_revision: Option<u64>,
    ) -> Result<InvokeRequest, Outcome> {
        let arguments: Value = serde_json::from_str(arguments_json).map_err(|e| {
            Outcome::validation(vec![ValidationProblem {
                path: String::new(),
                code: "invalid_json".into(),
                message: format!("the arguments are not JSON: {e}"),
            }])
        })?;
        Ok(InvokeRequest {
            operation_id: operation_id.into(),
            arguments,
            expected_revision,
            idempotency_key: None,
            approval_id: None,
        })
    }

    /// The request with `key` as its retry key (#535). The key is #324's
    /// `OperationKey.description` of the tool call: opaque to the engine,
    /// which never parses, trims or rejects it and passes it unchanged to
    /// the handler (`Arguments::idempotency_key`) and through
    /// `capability.registry.run`. A #497 job row maps it to
    /// `JobRequest.idempotency_key`, so a retry gets the existing job back;
    /// rows that start no job ignore it. `None` clears it.
    pub fn with_idempotency_key(mut self, key: Option<String>) -> InvokeRequest {
        self.idempotency_key = key;
        self
    }
}

/// One problem with a call's arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationProblem {
    /// A JSON pointer into the arguments: `/opacity`, `/extent/min_x`, `""`
    /// for the whole object (or `/operation_id` for an unknown operation).
    pub path: String,
    /// `unknown_field`, `missing_required`, `type`, `range`, `enum`,
    /// `format`, `nonfinite`, `invalid_json`, `unknown_operation`,
    /// `missing_target`, `not_dispatchable`, `engine`, or `unavailable` for
    /// a well-formed value that asks for what is not implemented yet (a
    /// stroke aligned inside or outside, #894), its message naming the
    /// owning issue.
    pub code: String,
    pub message: String,
}

/// How a call ended, as ADR 0012 shows it (JSON tagged by `outcome`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// Done; `revision` is the project's after the call.
    Success {
        revision: u64,
        result: Value,
        summary: String,
    },
    /// An action that changed nothing (setting what was already set).
    Unchanged {
        revision: u64,
    },
    ValidationError {
        errors: Vec<ValidationProblem>,
    },
    StaleRevision {
        expected: u64,
        actual: u64,
    },
    /// Refused: `policy.<rule>` (#322) or `prerequisite.<name>`; `scope` is
    /// the operation id.
    Denied {
        reason_code: String,
        scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diagnostic: Option<String>,
    },
    NeedsInput {
        field: String,
        question: String,
    },
    NeedsApproval {
        approval_id: String,
        effect: Effect,
        scope: String,
    },
    /// Not callable: `state` is `pending-adapter` (with the `owner` issue),
    /// `host-only` or `unavailable` (with the `milestone`).
    Unavailable {
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        milestone: Option<String>,
    },
    Cancelled {
        job_id: Option<String>,
    },
    /// A job was started (#497); `kind` is the operation id.
    JobStarted {
        job_id: String,
        kind: String,
    },
    /// A job's progress in counts: `total` is null when unknown, never an
    /// invented percentage.
    JobProgress {
        job_id: String,
        stage: String,
        done: u64,
        total: Option<u64>,
    },
    /// The engine failed for a reason that is not one of the above; the
    /// message says why.
    Failed {
        message: String,
    },
}

impl Outcome {
    pub fn validation(errors: Vec<ValidationProblem>) -> Outcome {
        Outcome::ValidationError { errors }
    }

    pub(crate) fn problem(path: &str, code: &str, message: impl Into<String>) -> Outcome {
        Outcome::validation(vec![ValidationProblem {
            path: path.into(),
            code: code.into(),
            message: message.into(),
        }])
    }

    /// The `outcome` tag: `success`, `unchanged`, `validation_error`, ….
    pub fn name(&self) -> &'static str {
        match self {
            Outcome::Success { .. } => "success",
            Outcome::Unchanged { .. } => "unchanged",
            Outcome::ValidationError { .. } => "validation_error",
            Outcome::StaleRevision { .. } => "stale_revision",
            Outcome::Denied { .. } => "denied",
            Outcome::NeedsInput { .. } => "needs_input",
            Outcome::NeedsApproval { .. } => "needs_approval",
            Outcome::Unavailable { .. } => "unavailable",
            Outcome::Cancelled { .. } => "cancelled",
            Outcome::JobStarted { .. } => "job_started",
            Outcome::JobProgress { .. } => "job_progress",
            Outcome::Failed { .. } => "failed",
        }
    }

    /// `success` or `unchanged`: the call did what was asked.
    pub fn is_ok(&self) -> bool {
        matches!(self, Outcome::Success { .. } | Outcome::Unchanged { .. })
    }

    /// One line of JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("an outcome serializes")
    }
}

/// Host transport ownership around the unchanged Outcome wire. Clones share
/// both immutable payload and native output grant, never duplicate the payload.
/// Raw Rust callers may explicitly take the Outcome; that transfers allocation
/// responsibility to that caller. FFI keeps this wrapper through serialization.
#[derive(Debug, Clone)]
pub struct InvokeTransport {
    outcome: std::sync::Arc<Outcome>,
    native_output: Option<std::sync::Arc<carto_terrain::TerrainMemoryReservation>>,
}
impl PartialEq for InvokeTransport {
    fn eq(&self, other: &Self) -> bool {
        self.outcome == other.outcome
    }
}
impl From<Outcome> for InvokeTransport {
    fn from(outcome: Outcome) -> Self {
        Self::from_parts(outcome, None)
    }
}
impl InvokeTransport {
    pub fn outcome(&self) -> &Outcome {
        &self.outcome
    }
    pub fn to_json(&self) -> String {
        self.outcome.to_json()
    }
    /// Explicit raw-caller handoff. A receiver retaining/serializing this raw
    /// Outcome owns its transport allocations independently of the renderer.
    pub fn into_outcome(self) -> Outcome {
        self.into_parts().0
    }
    pub(crate) fn from_parts(
        outcome: Outcome,
        native_output: Option<std::sync::Arc<carto_terrain::TerrainMemoryReservation>>,
    ) -> Self {
        Self {
            outcome: std::sync::Arc::new(outcome),
            native_output,
        }
    }
    pub(crate) fn into_parts(
        self,
    ) -> (
        Outcome,
        Option<std::sync::Arc<carto_terrain::TerrainMemoryReservation>>,
    ) {
        (
            std::sync::Arc::try_unwrap(self.outcome).unwrap_or_else(|outcome| (*outcome).clone()),
            self.native_output,
        )
    }
}

// `Effect` is `Serialize` only in the manifest; an outcome read back (by a
// test, a runner) needs it the other way too.
impl<'de> Deserialize<'de> for Effect {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Effect, D::Error> {
        let name = String::deserialize(d)?;
        Effect::ALL
            .iter()
            .copied()
            .find(|e| serde_json::to_value(e).is_ok_and(|v| v == name.as_str()))
            .ok_or_else(|| serde::de::Error::custom(format!("unknown effect {name:?}")))
    }
}

/// The snake_case name of a prerequisite, as `prerequisite.<name>` uses it.
fn prerequisite_code(p: Prerequisite) -> String {
    let name = serde_json::to_value(p)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    format!("prerequisite.{name}")
}

fn denied(row: &Capability, p: Prerequisite) -> Outcome {
    Outcome::Denied {
        diagnostic: None,
        reason_code: prerequisite_code(p),
        scope: row.id.into(),
    }
}

/// The JSON pointer of the argument holding `id` (a layer id the engine
/// did not find): `/layer_id`, `/layer_ids/1`, or `/layer_id` when no
/// argument holds it.
fn path_of_id(arguments: &Value, id: &str) -> String {
    if let Value::Object(map) = arguments {
        for (name, value) in map {
            match value {
                Value::String(s) if s == id => return format!("/{name}"),
                Value::Array(items) => {
                    if let Some(i) = items.iter().position(|v| v == id) {
                        return format!("/{name}/{i}");
                    }
                }
                _ => {}
            }
        }
    }
    "/layer_id".into()
}

/// The caller's problems an engine error stands for, at their JSON
/// pointers: a [`SessionError::Validation`]'s own, and a style the engine
/// refused (#327). Semantic checks retain the field's `/style<pointer>`
/// in `SessionError::Validation`; a legacy `StyleError` without a pointer
/// reports at `/style` (`type` for JSON, `range` for semantic errors).
/// Any other error is not the caller's input.
pub(crate) fn validation_problems(e: SessionError) -> Result<Vec<ValidationProblem>, SessionError> {
    match e {
        SessionError::Validation(problems) => Ok(problems),
        SessionError::Style(e) => {
            let code = match e {
                carto_core::StyleError::Json(_) => "type",
                carto_core::StyleError::Invalid(_) => "range",
            };
            Ok(vec![ValidationProblem {
                path: "/style".into(),
                code: code.into(),
                message: e.to_string(),
            }])
        }
        other => Err(other),
    }
}

/// The outcome of a handler's error.
pub(crate) fn outcome_of_error(row: &Capability, arguments: &Value, e: SessionError) -> Outcome {
    match e {
        SessionError::StaleRevision { expected, actual } => {
            Outcome::StaleRevision { expected, actual }
        }
        SessionError::LayerNotFound(id) => Outcome::problem(
            &path_of_id(arguments, &id),
            "missing_target",
            format!("no layer has the id {id}"),
        ),
        SessionError::PageNotFound(id) => Outcome::problem(
            &path_of_id(arguments, &id),
            "missing_target",
            format!("no page has the id {id}"),
        ),
        SessionError::ArtNotFound(id) => Outcome::problem(
            &path_of_id(arguments, &id),
            "missing_target",
            format!("no artwork has the id {id}"),
        ),
        SessionError::SwatchNotFound(id) => Outcome::problem(
            &path_of_id(arguments, &id),
            "missing_target",
            format!("no swatch has the id {id}"),
        ),
        SessionError::Constraint(diagnostic) => Outcome::Denied {
            reason_code: "policy.constraint".into(),
            scope: row.id.into(),
            diagnostic: Some(diagnostic.chars().take(768).collect()),
        },
        SessionError::Locked(_) => denied(row, Prerequisite::Unlocked),
        SessionError::TerrainReadOnly => denied(row, Prerequisite::TerrainWritable),
        SessionError::NoDatabase => denied(row, Prerequisite::Database),
        SessionError::NotVectorLayer(_) => denied(row, Prerequisite::VectorLayer),
        SessionError::NotRasterLayer(_) => denied(row, Prerequisite::RasterLayer),
        SessionError::Cancelled
        | SessionError::Command(carto_core::command::CommandError::Cancelled) => {
            Outcome::Cancelled { job_id: None }
        }
        e @ (SessionError::Validation(_) | SessionError::Style(_)) => {
            match validation_problems(e) {
                Ok(problems) => Outcome::validation(problems),
                Err(other) => Outcome::Failed {
                    message: other.to_string(),
                },
            }
        }
        other => Outcome::Failed {
            message: other.to_string(),
        },
    }
}

pub(crate) struct DispatchReady {
    pub row: &'static Capability,
    pub arguments: registry::Arguments,
    pub handler: registry::Handler,
}
pub(crate) struct DispatchFailure {
    pub outcome: Outcome,
    pub arguments: Option<Box<registry::Arguments>>,
}

impl Session {
    /// Run one operation of the capability manifest by id (ADR 0012): the
    /// arguments are validated against the row's schema before anything
    /// runs, `expected_revision` is checked before dispatch, and every
    /// call ends in an [`Outcome`]; nothing panics or is dropped. Change
    /// events of what it commits are delivered as every commit's are
    /// ([`take_change_events`](Self::take_change_events)), not in the
    /// outcome.
    pub fn invoke(&mut self, request: InvokeRequest) -> Outcome {
        self.invoke_transport(request).into_outcome()
    }

    /// The host/FFI form of invoke, retaining native output through JSON
    /// serialization. The operation, policy, source and wire are identical.
    pub fn invoke_transport(&mut self, request: InvokeRequest) -> InvokeTransport {
        self.dispatch_transport(request, Registry::PRODUCTION).0
    }

    pub fn invoke_transport_for_document(
        &mut self,
        document_id: &str,
        request: InvokeRequest,
    ) -> InvokeTransport {
        if document_id != self.document_id().to_string() {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_replaced".into(),
                scope: request.operation_id,
            }
            .into();
        }
        self.invoke_transport(request)
    }

    /// Native caller binding. The engine holds its session lock across this
    /// identity check and dispatch; a revision alone cannot identify a document.
    pub fn invoke_for_document(&mut self, document_id: &str, request: InvokeRequest) -> Outcome {
        if document_id != self.document_id().to_string() {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_replaced".into(),
                scope: request.operation_id,
            };
        }
        self.invoke(request)
    }

    /// [`invoke`](Self::invoke) through `registry`, also returning the
    /// arguments the handler read (for conformance).
    #[cfg(test)]
    pub(crate) fn dispatch(
        &mut self,
        request: InvokeRequest,
        registry: Registry,
    ) -> (Outcome, Option<registry::Arguments>) {
        let (transport, arguments) = self.dispatch_transport(request, registry);
        (transport.into_outcome(), arguments)
    }

    pub(crate) fn prepare_dispatch(
        &mut self,
        request: &InvokeRequest,
        registry: Registry,
    ) -> Result<DispatchReady, DispatchFailure> {
        let (row, mut arguments) = match resolve(request, registry) {
            Ok(resolved) => resolved,
            Err(outcome) => {
                return Err(DispatchFailure {
                    outcome,
                    arguments: None,
                });
            }
        };
        if let Err(refused) = self.guard_agent_scope_request(row, request, arguments.values()) {
            return Err(DispatchFailure {
                outcome: refused,
                arguments: Some(Box::new(arguments)),
            });
        }
        if let Err(refused) = self.guard_agent_dispatch(row) {
            return Err(DispatchFailure {
                outcome: refused,
                arguments: Some(Box::new(arguments)),
            });
        }
        let Some(handler) = registry::handler(row.id) else {
            let message = format!("{} is implemented but has no handler", row.id);
            return Err(DispatchFailure {
                outcome: Outcome::Failed { message },
                arguments: None,
            });
        };
        arguments.set_idempotency_key(request.idempotency_key.clone());
        arguments.set_approval_id(request.approval_id.clone());
        if let Err(outcome) = self.guard_agent_dispatch(row) {
            return Err(DispatchFailure {
                outcome,
                arguments: Some(Box::new(arguments)),
            });
        }
        // #322 policy gate: the one call site.
        if let Some(refused) = crate::policy::gate(self, row, request, &arguments) {
            return Err(DispatchFailure {
                outcome: refused,
                arguments: Some(Box::new(arguments)),
            });
        }
        // Prerequisites that need no engine call; the others are reported
        // when the engine refuses.
        if row.prerequisites.contains(&Prerequisite::Database) && self.db.is_none() {
            return Err(DispatchFailure {
                outcome: denied(row, Prerequisite::Database),
                arguments: Some(Box::new(arguments)),
            });
        }
        if let Err(e) = self.check_revision(request.expected_revision) {
            return Err(DispatchFailure {
                outcome: outcome_of_error(row, &request.arguments, e),
                arguments: Some(Box::new(arguments)),
            });
        }
        Ok(DispatchReady {
            row,
            arguments,
            handler,
        })
    }

    pub(crate) fn dispatch_transport(
        &mut self,
        request: InvokeRequest,
        registry: Registry,
    ) -> (InvokeTransport, Option<registry::Arguments>) {
        let DispatchReady {
            row,
            arguments,
            handler,
        } = match self.prepare_dispatch(&request, registry) {
            Ok(ready) => ready,
            Err(failure) => return (failure.outcome.into(), failure.arguments.map(|args| *args)),
        };
        self.dispatch_ready_transport(
            request,
            DispatchReady {
                row,
                arguments,
                handler,
            },
        )
    }

    pub(crate) fn dispatch_ready_transport(
        &mut self,
        request: InvokeRequest,
        ready: DispatchReady,
    ) -> (InvokeTransport, Option<registry::Arguments>) {
        let DispatchReady {
            row,
            mut arguments,
            handler,
        } = ready;
        let before = self.revision();
        let mut native_output = None;
        let outcome = match handler(self, &mut arguments) {
            Ok(Reply::Value { result, summary }) => {
                let revision = self.revision();
                if row.kind == Kind::Action && revision == before {
                    Outcome::Unchanged { revision }
                } else {
                    Outcome::Success {
                        revision,
                        result,
                        summary,
                    }
                }
            }
            Ok(Reply::Outcome(outcome)) => outcome,
            Ok(Reply::Transport(transport)) => {
                let (outcome, grant) = transport.into_parts();
                native_output = grant;
                outcome
            }
            // A given argument the handler's type cannot hold is the
            // caller's error, reported where it is.
            Err(e) => match arguments.take_decode_problem() {
                Some(problem) => Outcome::validation(vec![problem]),
                None => outcome_of_error(row, &request.arguments, e),
            },
        };
        // A granted approval is used once: by a call that did what was
        // asked. After `failed` or `cancelled` the same call may retry.
        if let Some(id) = request.approval_id.as_deref()
            && matches!(
                outcome,
                Outcome::Success { .. } | Outcome::Unchanged { .. } | Outcome::JobStarted { .. }
            )
        {
            self.approvals.consume(id);
        }
        (
            InvokeTransport::from_parts(outcome, native_output),
            Some(arguments),
        )
    }
}

/// The row of `request` and its validated arguments, or the outcome that
/// ends the call first: an unknown id, a row that is not `implemented`
/// (`unavailable` with its state), or arguments the row's schema refuses.
pub(crate) fn resolve(
    request: &InvokeRequest,
    registry: Registry,
) -> Result<(&'static Capability, registry::Arguments), Outcome> {
    let Some(row) = (registry.row)(&request.operation_id) else {
        return Err(Outcome::problem(
            "/operation_id",
            "unknown_operation",
            format!(
                "no operation has the id {:?}; capability.registry.list lists them",
                request.operation_id
            ),
        ));
    };
    let unavailable =
        |state: &str, owner: Option<&str>, milestone: Option<&str>| Outcome::Unavailable {
            state: state.into(),
            owner: owner.map(str::to_string),
            milestone: milestone.map(str::to_string),
        };
    match row.availability {
        Availability::Implemented => {}
        Availability::PendingAdapter { owner } => {
            return Err(unavailable("pending-adapter", Some(owner), None));
        }
        Availability::HostOnly => return Err(unavailable("host-only", None, None)),
        Availability::Unavailable { milestone } => {
            return Err(unavailable("unavailable", None, Some(milestone)));
        }
    }
    let arguments =
        registry::validate_in(row, &request.arguments, registry).map_err(Outcome::validation)?;
    Ok((row, arguments))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::capabilities::{self, fake, manifest};

    fn call(s: &mut Session, id: &str, arguments: Value) -> Outcome {
        s.dispatch(InvokeRequest::new(id, arguments), Registry::with_fakes())
            .0
    }

    #[test]
    fn outcomes_serialize_as_adr_0012_shows() {
        let uuid = "3f0c1b2a-0000-4000-8000-000000000001".to_string();
        let cases = [
            (
                Outcome::Success {
                    revision: 13,
                    result: json!({"document_id": "d", "parent_document_id": null}),
                    summary: "Document identity".into(),
                },
                r#"{"outcome":"success","revision":13,"result":{"document_id":"d","parent_document_id":null},"summary":"Document identity"}"#,
            ),
            (
                Outcome::Unchanged { revision: 12 },
                r#"{"outcome":"unchanged","revision":12}"#,
            ),
            (
                Outcome::problem("/opacity", "range", "1.5 is greater than the maximum of 1"),
                r#"{"outcome":"validation_error","errors":[{"path":"/opacity","code":"range","message":"1.5 is greater than the maximum of 1"}]}"#,
            ),
            (
                Outcome::StaleRevision {
                    expected: 11,
                    actual: 12,
                },
                r#"{"outcome":"stale_revision","expected":11,"actual":12}"#,
            ),
            (
                Outcome::Denied {
                    diagnostic: None,
                    reason_code: "prerequisite.unlocked".into(),
                    scope: "layer.opacity.set".into(),
                },
                r#"{"outcome":"denied","reason_code":"prerequisite.unlocked","scope":"layer.opacity.set"}"#,
            ),
            (
                Outcome::NeedsInput {
                    field: "layer_id".into(),
                    question: "Which layer named Rivers?".into(),
                },
                r#"{"outcome":"needs_input","field":"layer_id","question":"Which layer named Rivers?"}"#,
            ),
            (
                Outcome::NeedsApproval {
                    approval_id: uuid.clone(),
                    effect: Effect::StagedDestructiveEdit,
                    scope: "layer.tree.remove".into(),
                },
                r#"{"outcome":"needs_approval","approval_id":"3f0c1b2a-0000-4000-8000-000000000001","effect":"staged_destructive_edit","scope":"layer.tree.remove"}"#,
            ),
            (
                Outcome::Unavailable {
                    state: "pending-adapter".into(),
                    owner: Some("#328".into()),
                    milestone: None,
                },
                r##"{"outcome":"unavailable","state":"pending-adapter","owner":"#328"}"##,
            ),
            (
                Outcome::Unavailable {
                    state: "unavailable".into(),
                    owner: None,
                    milestone: Some("M3.5 #317/#477".into()),
                },
                r##"{"outcome":"unavailable","state":"unavailable","milestone":"M3.5 #317/#477"}"##,
            ),
            (
                Outcome::Cancelled { job_id: None },
                r#"{"outcome":"cancelled","job_id":null}"#,
            ),
            (
                Outcome::JobStarted {
                    job_id: uuid.clone(),
                    kind: "export.raster.run".into(),
                },
                r#"{"outcome":"job_started","job_id":"3f0c1b2a-0000-4000-8000-000000000001","kind":"export.raster.run"}"#,
            ),
            (
                Outcome::JobProgress {
                    job_id: uuid.clone(),
                    stage: "tiles".into(),
                    done: 12,
                    total: Some(40),
                },
                r#"{"outcome":"job_progress","job_id":"3f0c1b2a-0000-4000-8000-000000000001","stage":"tiles","done":12,"total":40}"#,
            ),
            (
                Outcome::JobProgress {
                    job_id: uuid,
                    stage: "rows".into(),
                    done: 3,
                    total: None,
                },
                r#"{"outcome":"job_progress","job_id":"3f0c1b2a-0000-4000-8000-000000000001","stage":"rows","done":3,"total":null}"#,
            ),
            (
                Outcome::Failed {
                    message: "writing /x.png: permission denied".into(),
                },
                r#"{"outcome":"failed","message":"writing /x.png: permission denied"}"#,
            ),
        ];
        let mut names = std::collections::BTreeSet::new();
        for (outcome, text) in cases {
            assert_eq!(outcome.to_json(), text);
            let back: Outcome = serde_json::from_str(text).unwrap();
            assert_eq!(back, outcome);
            assert_eq!(
                serde_json::from_str::<Value>(text).unwrap()["outcome"],
                outcome.name()
            );
            names.insert(outcome.name());
        }
        assert_eq!(names.len(), 12, "every variant is pinned: {names:?}");
    }

    #[test]
    fn fake_edit_bumps_revision_undoes_and_reports_unchanged() {
        let mut s = Session::new("Fake");
        assert_eq!(s.revision(), 0);
        let set = |s: &mut Session| call(s, "agent.fake_crs.set", json!({"crs": "EPSG:4326"}));
        let Outcome::Success {
            revision, result, ..
        } = set(&mut s)
        else {
            panic!("not a success");
        };
        assert_eq!((revision, result), (1, json!(true)));
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].revision, 1);
        // The same edit again changes nothing and commits nothing.
        assert_eq!(set(&mut s), Outcome::Unchanged { revision: 1 });
        assert!(s.take_change_events().is_empty());
        // It is one undo step.
        s.undo().unwrap();
        assert_eq!(s.revision(), 2);
        assert_eq!(s.crs(), "EPSG:3857");
        assert!(matches!(set(&mut s), Outcome::Success { revision: 3, .. }));
        // An engine refusal is reported, not panicked.
        let Outcome::Failed { message } =
            call(&mut s, "agent.fake_crs.set", json!({"crs": "EPSG:999999"}))
        else {
            panic!("an unknown CRS was accepted");
        };
        assert!(!message.is_empty());
        assert_eq!(s.revision(), 3);
    }

    #[test]
    fn stale_expected_revision_is_refused_before_dispatch() {
        let mut s = Session::new("Fake");
        let mut request = InvokeRequest::new("agent.fake_crs.set", json!({"crs": "EPSG:4326"}));
        request.expected_revision = Some(7);
        let (outcome, _) = s.dispatch(request.clone(), Registry::with_fakes());
        assert_eq!(
            outcome,
            Outcome::StaleRevision {
                expected: 7,
                actual: 0
            }
        );
        assert_eq!(s.crs(), "EPSG:3857", "nothing ran");
        assert_eq!(s.revision(), 0);
        request.expected_revision = Some(0);
        let (outcome, _) = s.dispatch(request, Registry::with_fakes());
        assert!(matches!(outcome, Outcome::Success { revision: 1, .. }));
        // Validation comes first: a stale call with bad arguments reports
        // the arguments.
        let mut bad = InvokeRequest::new("agent.fake_crs.set", json!({}));
        bad.expected_revision = Some(0);
        let (outcome, _) = s.dispatch(bad, Registry::with_fakes());
        assert_eq!(outcome.name(), "validation_error");
    }

    #[test]
    fn unavailable_and_pending_rows_report_their_state() {
        let mut s = Session::new("States");
        let mut seen = std::collections::BTreeSet::new();
        for row in manifest() {
            let expected = match row.availability {
                Availability::Implemented => continue,
                Availability::PendingAdapter { owner } => Outcome::Unavailable {
                    state: "pending-adapter".into(),
                    owner: Some(owner.into()),
                    milestone: None,
                },
                Availability::HostOnly => Outcome::Unavailable {
                    state: "host-only".into(),
                    owner: None,
                    milestone: None,
                },
                Availability::Unavailable { milestone } => Outcome::Unavailable {
                    state: "unavailable".into(),
                    owner: None,
                    milestone: Some(milestone.into()),
                },
            };
            // Whatever the arguments: such a row never runs.
            assert_eq!(s.invoke(InvokeRequest::new(row.id, json!({}))), expected);
            seen.insert(registry::state_name(&row.availability));
        }
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert_eq!(s.revision(), 0);
        // An unknown id, and a fake id outside the test registry.
        for id in ["layer.opacity.sett", "agent.fake_echo.get"] {
            let Outcome::ValidationError { errors } = s.invoke(InvokeRequest::new(id, json!({})))
            else {
                panic!("{id} was dispatched");
            };
            assert_eq!(errors[0].path, "/operation_id");
            assert_eq!(errors[0].code, "unknown_operation");
        }
        // Fakes: every non-success shape a handler can return.
        assert_eq!(
            call(&mut s, "agent.fake_input.get", json!({})),
            Outcome::NeedsInput {
                field: "layer_id".into(),
                question: "Which layer named Rivers?".into()
            }
        );
        assert_eq!(
            call(&mut s, "agent.fake_cancel.run", json!({})),
            Outcome::Cancelled { job_id: None }
        );
        assert_eq!(
            call(&mut s, "agent.fake_job.run", json!({})),
            Outcome::JobStarted {
                job_id: fake::JOB_ID.into(),
                kind: "agent.fake_job.run".into()
            }
        );
        assert_eq!(
            call(&mut s, "agent.fake_job.run", json!({"progress": true})),
            Outcome::JobProgress {
                job_id: fake::JOB_ID.into(),
                stage: "tiles".into(),
                done: 12,
                total: None
            }
        );
        // A staged destructive edit is held by the policy (#322), under the
        // hash of exactly this call.
        let staged = crate::policy::ApprovalBinding::of(
            fake::find("agent.fake_approval.set").unwrap(),
            &InvokeRequest::new("agent.fake_approval.set", json!({})),
        )
        .id();
        assert_eq!(staged.len(), 64);
        assert_eq!(
            call(&mut s, "agent.fake_approval.set", json!({})),
            Outcome::NeedsApproval {
                approval_id: staged,
                effect: Effect::StagedDestructiveEdit,
                scope: "agent.fake_approval.set".into()
            }
        );
        assert_eq!(
            call(&mut s, "agent.fake_database.get", json!({})),
            Outcome::Denied {
                diagnostic: None,
                reason_code: "prerequisite.database".into(),
                scope: "agent.fake_database.get".into()
            }
        );
        // The errors a handler may return, mapped.
        let row = fake::find("agent.fake_target.set").unwrap();
        let args = json!({"layer_id": "x"});
        for (e, expected) in [
            (
                SessionError::Locked("Rivers is locked".into()),
                "prerequisite.unlocked",
            ),
            (SessionError::NoDatabase, "prerequisite.database"),
            (
                SessionError::NotVectorLayer("x".into()),
                "prerequisite.vector_layer",
            ),
            (
                SessionError::NotRasterLayer("x".into()),
                "prerequisite.raster_layer",
            ),
        ] {
            assert_eq!(
                outcome_of_error(row, &args, e),
                Outcome::Denied {
                    diagnostic: None,
                    reason_code: expected.into(),
                    scope: row.id.into()
                }
            );
        }
        assert_eq!(
            outcome_of_error(row, &args, SessionError::Other("boom".into())),
            Outcome::Failed {
                message: "boom".into()
            }
        );
    }

    /// Discovery and dispatch work the same in every phase of a map
    /// (data, style, terrain, output): each row found through
    /// `capability.registry.list` is reachable through
    /// `capability.registry.run`, and a row that is not implemented yet
    /// says so with its owner or milestone instead of failing vaguely.
    #[test]
    fn routing_discovers_and_invokes_across_phases() {
        let mut s = Session::new("Phases");
        for domain in ["data", "style", "terrain", "export", "document", "layer"] {
            let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
                "capability.registry.list",
                json!({ "domain": domain }),
            )) else {
                panic!("{domain}: not listed");
            };
            let ops = result["operations"].as_array().unwrap();
            assert!(!ops.is_empty(), "{domain}");
            for op in ops {
                let id = op["id"].as_str().unwrap();
                let Outcome::Success {
                    result: described, ..
                } = s.invoke(InvokeRequest::new(
                    "capability.registry.describe",
                    json!({ "id": id }),
                ))
                else {
                    panic!("{id}: not described");
                };
                assert_eq!(described["capability"], *op);
                let outcome = s.invoke(InvokeRequest::new(
                    "capability.registry.run",
                    json!({"id": id, "arguments": {}}),
                ));
                match op["availability"]["state"].as_str().unwrap() {
                    "implemented" => assert!(
                        outcome.is_ok()
                            || outcome.name() == "validation_error"
                            || matches!(&outcome, Outcome::NeedsApproval { effect, scope, .. }
                                if scope == id && serde_json::to_value(effect).unwrap() == op["effect"]),
                        "{id}: {}",
                        outcome.to_json()
                    ),
                    state => {
                        let Outcome::Unavailable {
                            state: reported,
                            owner,
                            milestone,
                        } = outcome
                        else {
                            panic!("{id}: {}", outcome.to_json());
                        };
                        assert_eq!(reported, state, "{id}");
                        assert_eq!(owner.as_deref(), op["availability"]["owner"].as_str());
                        assert_eq!(
                            milestone.as_deref(),
                            op["availability"]["milestone"].as_str()
                        );
                    }
                }
            }
        }
        assert_eq!(s.revision(), 0, "discovery and refusals commit nothing");
    }

    #[test]
    fn missing_targets_point_at_the_argument() {
        let mut s = Session::new("Targets");
        let missing = "0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10";
        let Outcome::ValidationError { errors } = call(
            &mut s,
            "agent.fake_target.set",
            json!({"layer_id": missing}),
        ) else {
            panic!("a missing layer was found");
        };
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].path, "/layer_id");
        assert_eq!(errors[0].code, "missing_target");
        assert!(errors[0].message.contains(missing));
        // The pointer follows the argument that held the id.
        let row = fake::find("agent.fake_target.set").unwrap();
        let Outcome::ValidationError { errors } = outcome_of_error(
            row,
            &json!({"layer_ids": ["a", missing]}),
            SessionError::LayerNotFound(missing.into()),
        ) else {
            panic!();
        };
        assert_eq!(errors[0].path, "/layer_ids/1");
        // A display name is not an id: refused by the schema, never looked up.
        let Outcome::ValidationError { errors } = call(
            &mut s,
            "agent.fake_target.set",
            json!({"layer_id": "Rivers"}),
        ) else {
            panic!();
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/layer_id", "format")
        );
    }

    /// Integer arguments end in `success` or `validation_error`, never in
    /// `failed`: `1.0` is 1, `-1` and values beyond `u64` are range errors.
    #[test]
    fn integer_arguments_decode_or_are_validation_errors() {
        let mut s = Session::new("Integers");
        let check = |s: &mut Session, args: Value| {
            s.invoke(InvokeRequest::new("document.revision.check", args))
        };
        for given in [json!(0), json!(0.0), json!(0e3)] {
            assert_eq!(
                check(&mut s, json!({ "expected_revision": given })),
                Outcome::Success {
                    revision: 0,
                    result: Value::Null,
                    summary: "The revision is current".into()
                },
                "{given}"
            );
        }
        assert_eq!(
            check(&mut s, json!({"expected_revision": 1e2})),
            Outcome::StaleRevision {
                expected: 100,
                actual: 0
            }
        );
        for given in [json!(-1), json!(1e30)] {
            let Outcome::ValidationError { errors } =
                check(&mut s, json!({ "expected_revision": given }))
            else {
                panic!("{given} was not refused");
            };
            assert_eq!(
                (errors[0].path.as_str(), errors[0].code.as_str()),
                ("/expected_revision", "range"),
                "{given}: {errors:?}"
            );
        }
        // Through run, both the inner argument and run's own.
        let outcome = s.invoke(InvokeRequest::new(
            "capability.registry.run",
            json!({"id": "document.revision.get", "arguments": {}, "expected_revision": 0.0}),
        ));
        assert!(outcome.is_ok(), "{}", outcome.to_json());
        let outcome = s.invoke(InvokeRequest::new(
            "capability.registry.run",
            json!({"id": "document.revision.check", "arguments": {"expected_revision": -1}}),
        ));
        assert_eq!(outcome.name(), "validation_error", "{}", outcome.to_json());
    }

    #[test]
    fn idempotency_key_reaches_the_handler_through_run() {
        let mut s = Session::new("Keys");
        let key = "op:3f0c1b2a-0000-4000-8000-000000000001:1";
        let started = |job_id: &str| Outcome::JobStarted {
            job_id: job_id.into(),
            kind: "agent.fake_job.run".into(),
        };
        let mut direct = InvokeRequest::new("agent.fake_job.run", json!({}));
        direct.idempotency_key = Some(key.into());
        assert_eq!(s.dispatch(direct, Registry::with_fakes()).0, started(key));
        let mut through_run = InvokeRequest::new(
            "capability.registry.run",
            json!({"id": "agent.fake_job.run", "arguments": {}}),
        );
        through_run.idempotency_key = Some(key.into());
        assert_eq!(
            s.dispatch(through_run, Registry::with_fakes()).0,
            started(key)
        );
        // No key: the handler sees none.
        assert_eq!(
            call(&mut s, "agent.fake_job.run", json!({})),
            started(fake::JOB_ID)
        );
    }

    #[test]
    fn same_key_twice_is_the_same_job() {
        // The fake job row echoes the key it read as its job id, standing in
        // for #497's registry returning the existing job for a retried key.
        let mut s = Session::new("Retries");
        let key = "op:3f0c1b2a-0000-4000-8000-000000000002:7";
        let keyed = |key: Option<&str>| {
            InvokeRequest::from_json("agent.fake_job.run", "{}", None)
                .unwrap()
                .with_idempotency_key(key.map(str::to_string))
        };
        let started = |job_id: &str| Outcome::JobStarted {
            job_id: job_id.into(),
            kind: "agent.fake_job.run".into(),
        };
        let first = s.dispatch(keyed(Some(key)), Registry::with_fakes()).0;
        let second = s.dispatch(keyed(Some(key)), Registry::with_fakes()).0;
        assert_eq!(first, started(key));
        assert_eq!(second, first);
        let through_run = InvokeRequest::from_json(
            "capability.registry.run",
            r#"{"id": "agent.fake_job.run", "arguments": {}}"#,
            None,
        )
        .unwrap()
        .with_idempotency_key(Some(key.into()));
        assert_eq!(s.dispatch(through_run, Registry::with_fakes()).0, first);
        // The key is opaque: an empty one is passed as given.
        assert_eq!(
            s.dispatch(keyed(Some("")), Registry::with_fakes()).0,
            started("")
        );
        // None leaves no key, and the handler sees none.
        assert_eq!(keyed(None).idempotency_key, None);
        assert_eq!(
            s.dispatch(keyed(None), Registry::with_fakes()).0,
            started(fake::JOB_ID)
        );
    }

    #[test]
    fn registry_run_dispatches_one_level_only() {
        let mut s = Session::new("Run");
        let outcome = s.invoke(InvokeRequest::new(
            "capability.registry.run",
            json!({"id": "document.revision.get", "arguments": {}}),
        ));
        assert_eq!(
            outcome,
            Outcome::Success {
                revision: 0,
                result: json!(0),
                summary: "Project revision 0".into()
            }
        );
        // The inner call's expected revision is checked.
        let outcome = s.invoke(InvokeRequest::new(
            "capability.registry.run",
            json!({"id": "document.revision.get", "arguments": {}, "expected_revision": 4}),
        ));
        assert_eq!(
            outcome,
            Outcome::StaleRevision {
                expected: 4,
                actual: 0
            }
        );
        // The inner call's arguments are validated against the inner row.
        let Outcome::ValidationError { errors } = s.invoke(InvokeRequest::new(
            "capability.registry.run",
            json!({"id": "document.revision.get", "arguments": {"bogus": 1}}),
        )) else {
            panic!();
        };
        assert_eq!(errors[0].path, "/bogus");
        // run cannot run itself.
        let Outcome::ValidationError { errors } = s.invoke(InvokeRequest::new(
            "capability.registry.run",
            json!({"id": "capability.registry.run", "arguments": {"id": "document.revision.get", "arguments": {}}}),
        )) else {
            panic!("run dispatched run");
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/id", "not_dispatchable")
        );
        // Through the fake registry, run reaches fakes too.
        assert_eq!(
            call(
                &mut s,
                "capability.registry.run",
                json!({"id": "agent.fake_cancel.run", "arguments": {}})
            ),
            Outcome::Cancelled { job_id: None }
        );
        // An unavailable inner row is reported as such.
        let pending = manifest()
            .iter()
            .find(|r| matches!(r.availability, Availability::PendingAdapter { .. }))
            .unwrap();
        assert_eq!(
            s.invoke(InvokeRequest::new(
                "capability.registry.run",
                json!({"id": pending.id, "arguments": {}})
            ))
            .name(),
            "unavailable"
        );
        assert!(capabilities::find("capability.registry.run").is_some());
    }
}
