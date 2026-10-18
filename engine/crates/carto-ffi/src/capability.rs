//! The capability registry through the FFI (#43, ADR 0012): the manifest,
//! one row's argument schema, and the one typed entry `invoke`. Outcomes
//! and schemas cross as JSON text; Swift decodes them (#502), so no UniFFI
//! record mirrors them.

use carto_session::capabilities::{self, registry};
use carto_session::policy::ScopeGrant;
use carto_session::{InvokeRequest, InvokeTransport, Outcome, PreparedInvocation};

use crate::{Engine, EngineError};

/// Construct the split-argument FFI request before entering the engine. The
/// retry key is opaque metadata; JSON and revision handling remain shared.
pub(super) fn request(
    operation_id: &str,
    arguments_json: &str,
    expected_revision: Option<u64>,
    idempotency_key: Option<String>,
) -> Result<InvokeRequest, Outcome> {
    InvokeRequest::from_json(operation_id, arguments_json, expected_revision)
        .map(|request| request.with_idempotency_key(idempotency_key))
}

#[uniffi::export]
impl Engine {
    /// `schemas/capabilities.json`: every operation with its availability,
    /// effect, arguments and bindings.
    pub fn capabilities_json(&self) -> String {
        capabilities::to_json_text().to_owned()
    }

    /// One row and its arguments' JSON Schema, as
    /// `{"capability": …, "argument_schema": …}`; fails for an unknown id.
    pub fn describe_capability(&self, id: String) -> Result<String, EngineError> {
        registry::describe_json(&id)
            .map(str::to_owned)
            .ok_or_else(|| EngineError::Failed(format!("no operation has the id {id:?}")))
    }

    /// Run operation `operation_id` with `arguments_json` (a JSON object)
    /// and return its outcome as JSON (`{"outcome": "success", …}`). Bad
    /// arguments, even text that is not JSON, are a `validation_error`
    /// outcome, never an error: this fails only when the engine lock is
    /// poisoned. Change events of what it commits reach the change observer
    /// after the lock is released, as every commit's do.
    ///
    /// `idempotency_key` is the call's retry key (#535): #324's
    /// `OperationKey.description` of the tool call, which #502 passes on
    /// every call and reuses when it retries after a crash or timeout. The
    /// engine passes it opaque and unchanged to the handler and through
    /// `capability.registry.run`; a #497 job row maps it to
    /// `JobRequest.idempotency_key` and returns the existing job for a
    /// repeated key, and every other row ignores it.
    /// Native agent runtime forwarding: declare Agent and queue its committed
    /// events under the same session lock, then restore the previous caller.
    /// No model argument selects an origin; policy and validation stay unchanged.
    pub fn invoke_agent(
        &self,
        operation_id: String,
        arguments_json: String,
        expected_revision: Option<u64>,
        idempotency_key: Option<String>,
    ) -> Result<String, EngineError> {
        let outcome = match request(
            &operation_id,
            &arguments_json,
            expected_revision,
            idempotency_key,
        ) {
            Ok(request) => self.invoke_agent_call(None, request)?,
            Err(invalid) => invalid.into(),
        };
        Ok(outcome.to_json())
    }

    /// Agent dispatch bound to the runner's immutable document UUID. Identity,
    /// revision, policy, commit attribution and event queuing share one lock.
    pub fn invoke_agent_for_document(
        &self,
        document_id: String,
        operation_id: String,
        arguments_json: String,
        expected_revision: Option<u64>,
        idempotency_key: Option<String>,
    ) -> Result<String, EngineError> {
        let outcome = match request(
            &operation_id,
            &arguments_json,
            expected_revision,
            idempotency_key,
        ) {
            Ok(request) => self.invoke_agent_call(Some(&document_id), request)?,
            Err(invalid) => invalid.into(),
        };
        Ok(outcome.to_json())
    }

    pub fn invoke(
        &self,
        operation_id: String,
        arguments_json: String,
        expected_revision: Option<u64>,
        idempotency_key: Option<String>,
    ) -> Result<String, EngineError> {
        let outcome = match request(
            &operation_id,
            &arguments_json,
            expected_revision,
            idempotency_key,
        ) {
            Ok(request) => self.with(|s| {
                let outcome = s.prepare_invocation(request);
                Ok(outcome)
            })?,
            Err(invalid) => PreparedInvocation::Complete(invalid.into()),
        };
        Ok(self.complete_prepared_invocation(outcome)?.to_json())
    }
}

/// The policy (#322) through the FFI: a whole request (with the approval
/// the user granted), and the host's side of approvals. Only the host calls
/// the approval functions, from the user's own act in the approval sheet
/// (#504/#45); the agent's tools never reach them.
#[uniffi::export]
impl Engine {
    /// Run one request given as JSON text, `{"operation_id": …,
    /// "arguments": {…}, "expected_revision"?: n, "idempotency_key"?: "…",
    /// "approval_id"?: "…"}`, and return its outcome as JSON, as
    /// [`invoke`](Self::invoke) does; text that is not such a request is a
    /// `validation_error` outcome.
    pub fn invoke_request(&self, request_json: String) -> Result<String, EngineError> {
        let outcome = match InvokeRequest::from_request_json(&request_json) {
            Ok(request) => self.with(|s| {
                let outcome = s.prepare_invocation(request);
                Ok(outcome)
            })?,
            Err(invalid) => PreparedInvocation::Complete(invalid.into()),
        };
        Ok(self.complete_prepared_invocation(outcome)?.to_json())
    }

    /// Authorized replay through the same atomic agent attribution boundary.
    /// The request retains its exact arguments, approval, revision and retry key.
    pub fn invoke_agent_request(&self, request_json: String) -> Result<String, EngineError> {
        let outcome = match InvokeRequest::from_request_json(&request_json) {
            Ok(request) => self.invoke_agent_call(None, request)?,
            Err(invalid) => invalid.into(),
        };
        Ok(outcome.to_json())
    }

    pub fn invoke_agent_request_for_document(
        &self,
        document_id: String,
        request_json: String,
    ) -> Result<String, EngineError> {
        let outcome = match InvokeRequest::from_request_json(&request_json) {
            Ok(request) => self.invoke_agent_call(Some(&document_id), request)?,
            Err(invalid) => invalid.into(),
        };
        Ok(outcome.to_json())
    }

    pub fn prepare_native_host_request_for_document(
        &self,
        document_id: String,
        request_json: String,
    ) -> Result<String, EngineError> {
        let request = match InvokeRequest::from_request_json(&request_json) {
            Ok(request) => request,
            Err(invalid) => return Ok(serde_json::json!({"outcome":invalid}).to_string()),
        };
        self.with(|s| {
            Ok(serde_json::to_string(
                &s.prepare_native_host_request_for_document(&document_id, request),
            )?)
        })
    }

    /// Native-only schema/policy preparation of one host request. No AppKit
    /// action or consent happens here; the model's manifest invocation stays
    /// unavailable for these host-only rows.
    pub fn prepare_native_host_request(&self, request_json: String) -> Result<String, EngineError> {
        let request = match InvokeRequest::from_request_json(&request_json) {
            Ok(request) => request,
            Err(invalid) => return Ok(serde_json::json!({"outcome":invalid}).to_string()),
        };
        self.with(|s| {
            Ok(serde_json::to_string(
                &s.prepare_native_host_request(request),
            )?)
        })
    }

    /// The calls waiting for the user's approval, oldest first, as a JSON
    /// array of `PendingApproval` (`approval_id`, `operation_id`, `effect`,
    /// `reason_code`, `targets`, `destination`, `estimated_bytes`,
    /// `revision`, `summary`).
    pub fn pending_approvals_json(&self) -> String {
        let pending = self.with_infallible(|s| s.pending_approvals());
        serde_json::to_string(&pending).unwrap_or_else(|_| "[]".into())
    }

    /// Grant the staged call `approval_id` because the user approved it;
    /// returns its `PendingApproval` as JSON. Fails when no such call is
    /// waiting or the document changed since it was staged.
    pub fn grant_approval(&self, approval_id: String) -> Result<String, EngineError> {
        let granted = self
            .with(|s| Ok(s.grant_approval(&approval_id)))?
            .map_err(|e| EngineError::Failed(e.to_string()))?;
        serde_json::to_string(&granted).map_err(|e| EngineError::Failed(e.to_string()))
    }

    /// The user declined or cancelled `approval_id`: it can no longer run.
    /// `false` when nothing was waiting or granted under it.
    pub fn revoke_approval(&self, approval_id: String) -> bool {
        self.with_infallible(|s| s.revoke_approval(&approval_id))
    }

    /// Let the exact calls a `ScopeGrant` (JSON: `operations`, `targets`,
    /// `effects`, `max_bytes`, `revision`) covers run without staging, from
    /// the user's own request. Fails on JSON that is not a `ScopeGrant`.
    pub fn grant_scope_json(&self, scope_json: String) -> Result<(), EngineError> {
        let scope: ScopeGrant = serde_json::from_str(&scope_json)
            .map_err(|e| EngineError::Failed(format!("not a scope grant: {e}")))?;
        self.with_infallible(|s| s.grant_scope(scope));
        Ok(())
    }

    /// Host-only (#556): attest a fresh durable user event and authorize its
    /// exact constraint request without another approval sheet. Never call
    /// from model output, compaction or restored constraint facts. Returns
    /// `TrustedRequestAuthorization` as JSON; attach only its approval_id
    /// to the unchanged request and use `invoke_request`.
    pub fn authorize_user_constraint_request(
        &self,
        request_json: String,
        user_event_id: i64,
    ) -> Result<String, EngineError> {
        let request = InvokeRequest::from_request_json(&request_json)
            .map_err(|e| EngineError::Failed(e.to_json()))?;
        let authorization = self
            .with(|s| Ok(s.authorize_user_constraint_request(&request, user_event_id)))?
            .map_err(|e| EngineError::Failed(e.to_json()))?;
        serde_json::to_string(&authorization).map_err(|e| EngineError::Failed(e.to_string()))
    }

    /// Host-only runner scope, returned as JSON {scope_id, document_id}.
    /// Keep scope_id outside model tools/transcripts. This gives no ambient
    /// invoke permission: every sync request needs its own exact lease.
    pub fn grant_host_context_scope(&self) -> String {
        let scope = self.with_infallible(|s| s.grant_host_context_scope());
        serde_json::to_string(&scope).unwrap_or_default()
    }

    /// Host-only: mint one exact trusted-built `host.context.set` request
    /// from the runner scope. Returns `TrustedRequestAuthorization` JSON.
    /// Model calls cannot borrow this scope or substitute a selection.
    pub fn authorize_host_context_request(
        &self,
        scope_id: String,
        request_json: String,
    ) -> Result<String, EngineError> {
        let request = InvokeRequest::from_request_json(&request_json)
            .map_err(|e| EngineError::Failed(e.to_json()))?;
        let authorization = self
            .with(|s| Ok(s.authorize_host_context_request(&scope_id, &request)))?
            .map_err(|e| EngineError::Failed(e.to_json()))?;
        serde_json::to_string(&authorization).map_err(|e| EngineError::Failed(e.to_string()))
    }

    /// Detach the trusted synchronizer and invalidate its outstanding leases.
    pub fn revoke_host_context_scope(&self) -> bool {
        self.with_infallible(|s| s.revoke_host_context_scope())
    }
}

#[cfg(test)]
mod style_validation_tests;

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use crate::{ChangeEvent, ChangeObserver, Engine};

    #[derive(Default)]
    struct Events(Mutex<Vec<ChangeEvent>>);

    impl ChangeObserver for Events {
        fn document_changed(&self, event: ChangeEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    fn outcome(text: &str) -> Value {
        serde_json::from_str(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn ffi_request_builder_preserves_supplied_and_absent_idempotency_keys() {
        for key in [
            None,
            Some("op:ffi:1".into()),
            Some(String::new()),
            Some("  op:ffi:α\\\"\n\0  ".into()),
        ] {
            for revision in [None, Some(17), Some(u64::MAX)] {
                let request = super::request(
                    "layer.opacity.set",
                    r#"{"layer_id":"target","opacity":0.5}"#,
                    revision,
                    key.clone(),
                )
                .unwrap();
                assert_eq!(request.idempotency_key, key);
                assert_eq!(request.expected_revision, revision);
                assert_eq!(request.operation_id, "layer.opacity.set");
                assert_eq!(
                    request.arguments,
                    json!({"layer_id":"target","opacity":0.5})
                );
                assert_eq!(request.approval_id, None);
            }
        }
    }

    #[test]
    fn ffi_request_builder_preserves_invalid_json_and_defers_shape_validation() {
        for text in ["{", "NaN", "1e999"] {
            let Err(carto_session::Outcome::ValidationError { errors }) =
                super::request("document.revision.get", text, Some(7), Some("retry".into()))
            else {
                panic!("invalid JSON became a request: {text}");
            };
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].path, "");
            assert_eq!(errors[0].code, "invalid_json");
        }
        // Row schemas validate argument shape after construction, as before.
        let request = super::request("document.revision.get", "[]", None, None).unwrap();
        assert_eq!(request.arguments, json!([]));
        assert_eq!(request.idempotency_key, None);
    }

    #[test]
    fn metadata_cache_ffi_reads_are_exact_owned_and_independent_across_documents() {
        let manifest = carto_session::capabilities::to_json_text().to_string();
        let description = carto_session::capabilities::registry::describe_json("layer.style.set")
            .unwrap()
            .to_string();
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let manifest = manifest.clone();
                let description = description.clone();
                std::thread::spawn(move || {
                    let engine = Engine::new();
                    for _ in 0..100 {
                        assert_eq!(engine.capabilities_json(), manifest);
                        assert_eq!(
                            engine
                                .describe_capability("layer.style.set".into())
                                .unwrap(),
                            description
                        );
                    }
                    let mut owned = outcome(
                        &engine
                            .describe_capability("layer.style.set".into())
                            .unwrap(),
                    );
                    owned["argument_schema"]["$defs"] = Value::Null;
                    owned["capability"]["id"] = json!("custom.reader.id");
                    assert_eq!(
                        engine
                            .describe_capability("layer.style.set".into())
                            .unwrap(),
                        description
                    );
                    assert_eq!(engine.capabilities_json(), manifest);
                    assert!(
                        engine
                            .describe_capability("unknown.metadata.id".into())
                            .is_err()
                    );
                    engine.document_id()
                })
            })
            .collect();
        let documents: std::collections::BTreeSet<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        assert_eq!(documents.len(), 8);
    }

    #[test]
    fn invoke_returns_outcome_json_and_delivers_events_to_the_observer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let events = Arc::new(Events::default());
        engine.set_change_observer(Some(events.clone()));
        let layer = engine
            .import_vector(path.to_string_lossy().into(), None)
            .unwrap();
        assert_eq!(events.0.lock().unwrap().len(), 1);

        let listed = outcome(
            &engine
                .invoke("layer.tree.list".into(), "{}".into(), Some(1), None)
                .unwrap(),
        );
        assert_eq!(listed["outcome"], "success");
        assert_eq!(listed["revision"], 1);
        assert_eq!(listed["result"][0]["id"], layer.id.as_str());
        let info = outcome(
            &engine
                .invoke("document.info.describe".into(), "{}".into(), None, None)
                .unwrap(),
        );
        assert_eq!(info["result"]["document_id"], engine.document_id());
        // Inspections commit nothing.
        assert_eq!(events.0.lock().unwrap().len(), 1);

        // A commit made outside invoke is seen by the next call's revision
        // check, and an inner run through capability.registry.run too.
        engine
            .set_layer_visibility(layer.id.clone(), false)
            .unwrap();
        assert_eq!(events.0.lock().unwrap().len(), 2);
        let stale = outcome(
            &engine
                .invoke("document.revision.get".into(), "{}".into(), Some(1), None)
                .unwrap(),
        );
        assert_eq!(
            stale,
            json!({"outcome": "stale_revision", "expected": 1, "actual": 2})
        );
        let run = outcome(
            &engine
                .invoke(
                    "capability.registry.run".into(),
                    json!({"id": "document.revision.get", "arguments": {"layer_id": layer.id}})
                        .to_string(),
                    None,
                    None,
                )
                .unwrap(),
        );
        assert_eq!(run["result"], 2);
        assert_eq!(events.0.lock().unwrap().len(), 2, "events are not repeated");
        // The observer heard each commit once, with its revision.
        let revisions: Vec<u64> = events
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.revision)
            .collect();
        assert_eq!(revisions, [1, 2]);

        // A shared adapter commits and delivers exactly one further event.
        let edited = outcome(
            &engine
                .invoke(
                    "layer.opacity.set".into(),
                    json!({"layer_id": layer.id, "opacity": 0.5}).to_string(),
                    None,
                    None,
                )
                .unwrap(),
        );
        assert_eq!(edited["outcome"], "success");
        assert_eq!(edited["revision"], 3);
        assert_eq!(engine.list_layers()[0].opacity, 0.5);
        assert_eq!(events.0.lock().unwrap().len(), 3);
        let undone = outcome(
            &engine
                .invoke("document.history.undo".into(), "{}".into(), Some(3), None)
                .unwrap(),
        );
        assert_eq!(undone["outcome"], "success");
        assert_eq!(engine.list_layers()[0].opacity, 1.0);
        assert_eq!(events.0.lock().unwrap().len(), 4);

        // Conversation exports remain outside this engine adapter.
        let pending = outcome(
            &engine
                .invoke("agent.history.export".into(), "{}".into(), None, None)
                .unwrap(),
        );
        assert_eq!(pending["outcome"], "unavailable");
        assert_eq!(pending["state"], "pending-adapter");

        // Discovery.
        let manifest = outcome(&engine.capabilities_json());
        assert!(manifest["operations"].as_array().unwrap().len() > 100);
        let described = outcome(
            &engine
                .describe_capability("layer.opacity.set".into())
                .unwrap(),
        );
        assert_eq!(described["capability"]["id"], "layer.opacity.set");
        assert_eq!(
            described["argument_schema"]["properties"]["opacity"]["x-unit"],
            "fraction"
        );
        assert!(
            engine
                .describe_capability("layer.opacity.sett".into())
                .is_err()
        );
    }

    #[test]
    fn invalid_argument_json_is_a_validation_error_not_an_engine_error() {
        let engine = Engine::new();
        for text in ["{", "NaN", r#"{"layer_id": 1e400}"#] {
            let o = outcome(
                &engine
                    .invoke("document.revision.get".into(), text.into(), None, None)
                    .unwrap(),
            );
            assert_eq!(o["outcome"], "validation_error", "{text}");
            assert_eq!(o["errors"][0]["code"], "invalid_json", "{text}");
            assert_eq!(o["errors"][0]["path"], "", "{text}");
        }
        let o = outcome(
            &engine
                .invoke(
                    "document.revision.get".into(),
                    r#"{"bogus": true}"#.into(),
                    None,
                    None,
                )
                .unwrap(),
        );
        assert_eq!(
            o,
            json!({"outcome": "validation_error", "errors": [
                {"path": "/bogus", "code": "unknown_field", "message": "unknown field \"bogus\""}
            ]})
        );
        let o = outcome(
            &engine
                .invoke("no.such.get".into(), "{}".into(), None, None)
                .unwrap(),
        );
        assert_eq!(o["errors"][0]["code"], "unknown_operation");
    }

    /// Compatibility for an inspection that ignores retry metadata. The request
    /// builder test above directly asserts the key, which this outcome cannot.
    #[test]
    fn idempotency_key_is_accepted_at_the_ffi() {
        let engine = Engine::new();
        let key = Some("op:ffi:1".to_string());
        let plain = engine
            .invoke("document.revision.get".into(), "{}".into(), None, None)
            .unwrap();
        let keyed = engine
            .invoke(
                "document.revision.get".into(),
                "{}".into(),
                None,
                key.clone(),
            )
            .unwrap();
        assert_eq!(outcome(&keyed)["outcome"], "success");
        assert_eq!(keyed, plain);
        let run = outcome(
            &engine
                .invoke(
                    "capability.registry.run".into(),
                    json!({"id": "document.revision.get", "arguments": {}}).to_string(),
                    None,
                    key,
                )
                .unwrap(),
        );
        assert_eq!(run["outcome"], "success");
        assert_eq!(run["result"], 0);
        // An empty key is passed as given, not rejected.
        let empty = engine
            .invoke(
                "document.revision.get".into(),
                "{}".into(),
                None,
                Some(String::new()),
            )
            .unwrap();
        assert_eq!(empty, plain);
    }

    /// The host's approval path (#322): a protection change is staged,
    /// listed, granted by the host and run once through `invoke_request`.
    #[test]
    fn approvals_are_staged_granted_and_used_through_the_ffi() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(path.to_string_lossy().into(), None)
            .unwrap();
        let request = json!({
            "operation_id": "layer.lock.set",
            "arguments": {"layer_id": layer.id, "locked": true},
        });
        let staged = outcome(&engine.invoke_request(request.to_string()).unwrap());
        assert_eq!(staged["outcome"], "needs_approval", "{staged}");
        assert_eq!(staged["scope"], "layer.lock.set");
        let id = staged["approval_id"].as_str().unwrap().to_string();
        assert_eq!(id.len(), 64);
        let pending: Value = serde_json::from_str(&engine.pending_approvals_json()).unwrap();
        assert_eq!(pending[0]["approval_id"], id.as_str());
        assert_eq!(pending[0]["reason_code"], "policy.protection_change");
        assert!(!engine.list_layers()[0].locked, "nothing ran");
        // A forged id is no grant.
        assert!(engine.grant_approval("forged".into()).is_err());
        let granted: Value =
            serde_json::from_str(&engine.grant_approval(id.clone()).unwrap()).unwrap();
        assert_eq!(granted["operation_id"], "layer.lock.set");
        let mut approved = request.clone();
        approved["approval_id"] = json!(id);
        let done = outcome(&engine.invoke_request(approved.to_string()).unwrap());
        assert_eq!(done["outcome"], "success", "{done}");
        assert!(engine.list_layers()[0].locked);
        // Used once.
        assert!(!engine.revoke_approval(id.clone()));
        let again = outcome(&engine.invoke_request(approved.to_string()).unwrap());
        assert_eq!(again["reason_code"], "policy.approval_unknown");
        // A scope grant from JSON; bad JSON is an error.
        assert!(engine.grant_scope_json("{}".into()).is_err());
        let scope = json!({
            "operations": ["layer.lock.set"],
            "targets": [layer.id],
            "effects": ["reversible_edit"],
            "max_bytes": null,
            "revision": engine.revision(),
        });
        engine.grant_scope_json(scope.to_string()).unwrap();
        let unlock = json!({
            "operation_id": "layer.lock.set",
            "arguments": {"layer_id": layer.id, "locked": false},
        });
        let done = outcome(&engine.invoke_request(unlock.to_string()).unwrap());
        assert_eq!(done["outcome"], "success", "{done}");
        // Text that is not a request is a validation error.
        let bad = outcome(&engine.invoke_request("{\"arguments\": {}}".into()).unwrap());
        assert_eq!(bad["errors"][0]["code"], "invalid_json");
    }

    /// #508: an assistant edit of a protected layer crosses the FFI as an
    /// ordinary staged approval with `policy.protected_layer`; one grant runs
    /// it once and the protection stays on.
    #[test]
    fn protected_layer_approvals_cross_the_ffi() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(path.to_string_lossy().into(), Some("Towns".into()))
            .unwrap();
        assert!(
            engine
                .set_layer_assistant_protected(layer.id.clone(), true)
                .unwrap()
        );
        let request = json!({
            "operation_id": "layer.opacity.set",
            "arguments": {"layer_id": layer.id, "opacity": 0.5},
        });
        let staged = outcome(&engine.invoke_request(request.to_string()).unwrap());
        assert_eq!(staged["outcome"], "needs_approval", "{staged}");
        let id = staged["approval_id"].as_str().unwrap().to_string();
        let pending: Value = serde_json::from_str(&engine.pending_approvals_json()).unwrap();
        assert_eq!(pending[0]["approval_id"], id.as_str());
        assert_eq!(pending[0]["reason_code"], "policy.protected_layer");
        assert_eq!(pending[0]["targets"], json!([layer.id]));
        assert!(
            pending[0]["summary"].as_str().unwrap().contains("“Towns”"),
            "{pending}"
        );
        assert_eq!(engine.list_layers()[0].opacity, 1.0, "nothing ran");
        engine.grant_approval(id.clone()).unwrap();
        let mut approved = request.clone();
        approved["approval_id"] = json!(id);
        let done = outcome(&engine.invoke_request(approved.to_string()).unwrap());
        assert_eq!(done["outcome"], "success", "{done}");
        let row = &engine.list_layers()[0];
        assert_eq!(row.opacity, 0.5);
        assert!(row.assistant_protected, "Allow Once keeps the protection");
        let again = outcome(&engine.invoke_request(approved.to_string()).unwrap());
        assert_eq!(again["reason_code"], "policy.approval_unknown");
        assert!(!engine.revoke_approval("unknown".into()));
    }

    #[test]
    fn trusted_host_authorizations_cross_ffi_without_a_model_bypass() {
        let engine = Engine::new();
        let document = engine.document_id();
        let mut request = json!({"operation_id": "agent.constraint.add", "arguments": {"record": {
            "kind": "preserve_manual_labels", "text": "keep my labels", "scope": {"document_id": document, "layer_ids": []},
            "provenance": {"source": "user_explicit", "event_id": 7}, "lifetime": {"kind": "document"}, "active": true,
        }}, "expected_revision": 0, "idempotency_key": "user-turn-7"});
        let plain = outcome(&engine.invoke_request(request.to_string()).unwrap());
        assert_eq!(plain["outcome"], "needs_approval");
        assert!(
            engine
                .authorize_user_constraint_request(request.to_string(), 8)
                .is_err()
        );
        let lease: Value = serde_json::from_str(
            &engine
                .authorize_user_constraint_request(request.to_string(), 7)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(lease["document_id"], document);
        assert_eq!(lease["user_event_id"], 7);
        request["approval_id"] = lease["approval_id"].clone();
        let done = outcome(&engine.invoke_request(request.to_string()).unwrap());
        assert_eq!(done["outcome"], "success", "{done}");
        let replay = outcome(&engine.invoke_request(request.to_string()).unwrap());
        assert_eq!(replay["reason_code"], "policy.approval_unknown");
        let scope: Value = serde_json::from_str(&engine.grant_host_context_scope()).unwrap();
        let mut context = json!({"operation_id": "host.context.set", "arguments": {"context": {
            "document_id": document, "revision": 0, "selected_layer_ids": [], "selected_feature_ids": [], "selected_label_ids": [],
            "view_extent": {"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1}, "canvas_size": [800, 600],
        }}});
        let untrusted = outcome(&engine.invoke_request(context.to_string()).unwrap());
        assert_eq!(
            untrusted["outcome"], "needs_approval",
            "the scope grants no ambient model privilege"
        );
        let lease: Value = serde_json::from_str(
            &engine
                .authorize_host_context_request(
                    scope["scope_id"].as_str().unwrap().into(),
                    context.to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        context["approval_id"] = lease["approval_id"].clone();
        assert_eq!(
            outcome(&engine.invoke_request(context.to_string()).unwrap())["outcome"],
            "success"
        );
        context.as_object_mut().unwrap().remove("approval_id");
        let lease: Value = serde_json::from_str(
            &engine
                .authorize_host_context_request(
                    scope["scope_id"].as_str().unwrap().into(),
                    context.to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        assert!(engine.revoke_host_context_scope());
        context["approval_id"] = lease["approval_id"].clone();
        assert_eq!(
            outcome(&engine.invoke_request(context.to_string()).unwrap())["reason_code"],
            "policy.approval_unknown"
        );
        assert!(
            engine
                .authorize_user_constraint_request("not JSON".into(), 7)
                .is_err()
        );
    }

    #[test]
    fn revoke_approval_cancels_both_trusted_ffi_lease_kinds() {
        let engine = Engine::new();
        let document = engine.document_id();
        let mut user = json!({"operation_id": "agent.constraint.add", "arguments": {"record": {
            "kind": "preserve_manual_labels", "text": "keep my labels", "scope": {"document_id": document, "layer_ids": []},
            "provenance": {"source": "user_explicit", "event_id": 7}, "lifetime": {"kind": "document"}, "active": true,
        }}});
        let lease: Value = serde_json::from_str(
            &engine
                .authorize_user_constraint_request(user.to_string(), 7)
                .unwrap(),
        )
        .unwrap();
        let id = lease["approval_id"].as_str().unwrap().to_string();
        assert!(engine.revoke_approval(id.clone()));
        assert!(!engine.revoke_approval(id.clone()));
        user["approval_id"] = json!(id);
        assert_eq!(
            outcome(&engine.invoke_request(user.to_string()).unwrap())["reason_code"],
            "policy.approval_unknown"
        );
        let scope: Value = serde_json::from_str(&engine.grant_host_context_scope()).unwrap();
        let mut context = json!({"operation_id": "host.context.set", "arguments": {"context": {
            "document_id": document, "revision": 0, "selected_layer_ids": [], "selected_feature_ids": [], "selected_label_ids": [],
            "view_extent": {"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1}, "canvas_size": [800, 600],
        }}});
        let lease: Value = serde_json::from_str(
            &engine
                .authorize_host_context_request(
                    scope["scope_id"].as_str().unwrap().into(),
                    context.to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let id = lease["approval_id"].as_str().unwrap().to_string();
        assert!(engine.revoke_approval(id.clone()));
        assert!(!engine.revoke_approval(id.clone()));
        assert!(!engine.revoke_approval("unknown".into()));
        context["approval_id"] = json!(id);
        assert_eq!(
            outcome(&engine.invoke_request(context.to_string()).unwrap())["reason_code"],
            "policy.approval_unknown"
        );
    }
}

impl Engine {
    fn invoke_agent_call(
        &self,
        document_id: Option<&str>,
        request: InvokeRequest,
    ) -> Result<InvokeTransport, EngineError> {
        let prepared = self.with(|s| {
            let previous = s.change_origin();
            s.set_change_origin(carto_session::ChangeOrigin::Agent);
            let result = match document_id {
                Some(target) => s.prepare_invocation_for_document(target, request),
                None => s.prepare_invocation(request),
            };
            // Event origins are stamped at drain time. Queue before restoring
            // the previous caller; the enclosing with drains nothing again.
            s.set_change_origin(carto_session::ChangeOrigin::Agent);
            self.queue_events(s);
            s.set_change_origin(previous);
            Ok(result)
        })?;
        self.complete_prepared_invocation(prepared)
    }
}

#[cfg(test)]
mod agent_origin_tests {
    use crate::{ChangeEvent, ChangeObserver, ChangeOrigin, Engine};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Events(Mutex<Vec<ChangeEvent>>);
    impl ChangeObserver for Events {
        fn document_changed(&self, event: ChangeEvent) {
            self.0.lock().unwrap().push(event);
        }
    }
    fn fixture() -> (Arc<Engine>, tempfile::TempDir, String, Arc<Events>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#).unwrap();
        let engine = Engine::new();
        let events = Arc::new(Events::default());
        engine.set_change_observer(Some(events.clone()));
        let id = engine
            .import_vector(path.to_string_lossy().into(), None)
            .unwrap()
            .id;
        (engine, dir, id, events)
    }
    fn decode(text: String) -> Value {
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn bound_agent_invocation_rejects_same_revision_replacement_after_precheck() {
        let engine = Engine::new();
        let events = Arc::new(Events::default());
        engine.set_change_observer(Some(events.clone()));
        let original = engine.document_id();
        let revision = engine.revision();
        let prechecked = Arc::new(std::sync::Barrier::new(2));
        let replaced = Arc::new(std::sync::Barrier::new(2));
        let worker = {
            let engine = engine.clone();
            let original = original.clone();
            let prechecked = prechecked.clone();
            let replaced = replaced.clone();
            std::thread::spawn(move || {
                // Deliberately interpose a replacement after the caller's
                // preflight but before its actual invocation lock is acquired.
                assert_eq!(engine.document_id(), original);
                prechecked.wait();
                replaced.wait();
                let direct = decode(
                    engine
                        .invoke_agent_for_document(
                            original.clone(),
                            "projection.crs.set".into(),
                            json!({"crs":"EPSG:4326"}).to_string(),
                            Some(revision),
                            Some("bound-direct".into()),
                        )
                        .unwrap(),
                );
                let approved = decode(engine.invoke_agent_request_for_document(original.clone(), json!({
                    "operation_id":"document.package.save", "arguments":{"path":"/tmp/never-bound-replacement.bcarto"},
                    "expected_revision":revision, "idempotency_key":"bound-authorized",
                }).to_string()).unwrap());
                let prepared = decode(engine.prepare_native_host_request_for_document(original.clone(), json!({
                    "operation_id":"document.package.save", "arguments":{"path":"/tmp/never-bound-prepared.bcarto"},
                    "expected_revision":revision, "idempotency_key":"bound-prepare",
                }).to_string()).unwrap());
                let selected = decode(engine.set_native_host_context(json!({
                    "document_id":original,"revision":revision,"selected_layer_ids":[],"selected_feature_ids":[],"selected_label_ids":[],
                    "view_extent":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},"canvas_size":[800,600],
                }).to_string(),revision).unwrap());
                for result in [&direct, &approved, &prepared["outcome"], &selected] {
                    assert_eq!(result["outcome"], "denied");
                    assert_eq!(result["reason_code"], "host.document_closed_or_replaced");
                }
            })
        };
        prechecked.wait();
        engine
            .new_project("Same revision replacement".into())
            .unwrap();
        assert_ne!(engine.document_id(), original);
        assert_eq!(engine.revision(), revision);
        replaced.wait();
        worker.join().unwrap();
        assert_eq!(engine.revision(), revision);
        assert_eq!(engine.pending_approvals_json(), "[]");
        assert!(engine.host_context_json().is_none());
        assert!(events.0.lock().unwrap().is_empty());
        assert_eq!(engine.change_origin(), ChangeOrigin::Manual);
        // The new document's own immutable binding still works.
        let actual = decode(
            engine
                .invoke_agent_for_document(
                    engine.document_id(),
                    "projection.crs.set".into(),
                    json!({"crs":"EPSG:4326"}).to_string(),
                    Some(revision),
                    Some("current-target".into()),
                )
                .unwrap(),
        );
        assert_eq!(actual["outcome"], "success");
        assert_eq!(
            events.0.lock().unwrap().last().unwrap().origin,
            ChangeOrigin::Agent
        );
    }

    #[test]
    fn atomic_agent_invocation_stamps_before_drain_and_restores_origin() {
        let (engine, _dir, id, events) = fixture();
        let result = decode(
            engine
                .invoke_agent(
                    "layer.opacity.set".into(),
                    json!({"layer_id":id,"opacity":0.5}).to_string(),
                    Some(1),
                    Some("agent-opacity".into()),
                )
                .unwrap(),
        );
        assert_eq!(result["outcome"], "success");
        assert_eq!(engine.change_origin(), ChangeOrigin::Manual);
        assert_eq!(
            events.0.lock().unwrap().last().unwrap().origin,
            ChangeOrigin::Agent
        );
        // Invalid arguments and staged approvals change neither the caller nor history.
        let invalid = decode(
            engine
                .invoke_agent("layer.opacity.set".into(), "{".into(), None, None)
                .unwrap(),
        );
        assert_eq!(invalid["outcome"], "validation_error");
        let arguments = json!({"layer_id":id,"locked":true});
        let staged = decode(
            engine
                .invoke_agent(
                    "layer.lock.set".into(),
                    arguments.to_string(),
                    Some(2),
                    Some("agent-lock".into()),
                )
                .unwrap(),
        );
        assert_eq!(staged["outcome"], "needs_approval");
        assert_eq!(engine.change_origin(), ChangeOrigin::Manual);
        assert_eq!(events.0.lock().unwrap().len(), 2);
        let approval = staged["approval_id"].as_str().unwrap();
        engine.grant_approval(approval.into()).unwrap();
        let request = json!({"operation_id":"layer.lock.set","arguments":arguments,"expected_revision":2,"idempotency_key":"agent-lock","approval_id":approval});
        let committed = decode(engine.invoke_agent_request(request.to_string()).unwrap());
        assert_eq!(committed["outcome"], "success");
        assert_eq!(
            events.0.lock().unwrap().last().unwrap().origin,
            ChangeOrigin::Agent
        );
        engine.set_layer_visibility(id.clone(), false).unwrap();
        assert_eq!(
            events.0.lock().unwrap().last().unwrap().origin,
            ChangeOrigin::Manual
        );
        assert_eq!(engine.change_origin(), ChangeOrigin::Manual);
        // A caller-declared CLI origin is restored as well.
        engine.set_change_origin(ChangeOrigin::Cli);
        let undone = decode(
            engine
                .invoke_agent_request(
                    json!({"operation_id":"document.history.undo","arguments":{}}).to_string(),
                )
                .unwrap(),
        );
        assert_eq!(undone["outcome"], "success");
        assert_eq!(
            events.0.lock().unwrap().last().unwrap().origin,
            ChangeOrigin::Agent
        );
        assert_eq!(engine.change_origin(), ChangeOrigin::Cli);
    }

    #[test]
    fn concurrent_native_edits_never_inherit_agent_attribution() {
        let (engine, _dir, id, events) = fixture();
        let gate = Arc::new(std::sync::Barrier::new(2));
        let native_engine = engine.clone();
        let native_id = id.clone();
        let native_gate = gate.clone();
        let native = std::thread::spawn(move || {
            native_gate.wait();
            for i in 0..8 {
                native_engine
                    .set_layer_visibility(native_id.clone(), i % 2 == 0)
                    .unwrap();
            }
        });
        let agent = std::thread::spawn(move || {
            gate.wait();
            for i in 0..8 {
                let outcome = decode(
                    engine
                        .invoke_agent(
                            "layer.name.set".into(),
                            json!({"layer_id":id,"name":format!("Agent {i}")}).to_string(),
                            None,
                            Some(format!("agent-{i}")),
                        )
                        .unwrap(),
                );
                assert_eq!(outcome["outcome"], "success");
            }
            assert_eq!(engine.change_origin(), ChangeOrigin::Manual);
        });
        native.join().unwrap();
        agent.join().unwrap();
        let events = events.0.lock().unwrap();
        assert_eq!(events.len(), 17);
        for event in events.iter().skip(1) {
            if event.label == "Rename layer" {
                assert_eq!(event.origin, ChangeOrigin::Agent);
            } else {
                assert_eq!(event.origin, ChangeOrigin::Manual);
            }
        }
        assert_eq!(
            events
                .iter()
                .filter(|e| e.origin == ChangeOrigin::Agent)
                .count(),
            8
        );
        assert!(
            events
                .windows(2)
                .all(|pair| pair[0].revision < pair[1].revision)
        );
    }
}
