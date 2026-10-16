//! Thin host-only run-control forwarding. Controls cannot appear in tool JSON.

use std::sync::Arc;

use carto_session::InvokeRequest;

use crate::{Engine, EngineError};

#[derive(uniffi::Object)]
pub struct AgentRunControl {
    pub(crate) control: carto_session::AgentRunControl,
}

#[derive(uniffi::Object)]
pub struct DocumentLifecycleControl {
    pub(crate) control: carto_session::AgentDocumentControl,
}
#[uniffi::export]
impl DocumentLifecycleControl {
    pub fn document_id(&self) -> String {
        self.control.document_id().to_string()
    }
    pub fn incarnation_id(&self) -> String {
        self.control.incarnation_id().to_string()
    }
    pub fn is_closed(&self) -> bool {
        self.control.is_closed()
    }
    pub fn invalidate(&self) {
        self.control.invalidate();
    }
}

#[derive(uniffi::Enum)]
pub enum NativeEffectAdmission {
    Issued,
    Stopped,
    Replaced,
    StaleRevision { expected: u64, actual: u64 },
    StateChanged { revision: u64 },
    AlreadyIssued,
}

#[derive(uniffi::Enum)]
pub enum NativeSaveEffectPreparation {
    Prepared { proof: Arc<NativeEffectProof> },
    Existing { outcome_json: String },
}

#[derive(uniffi::Object)]
pub struct NativeEffectProof {
    pub(crate) proof: carto_session::AgentNativeEffectProof,
}

#[uniffi::export]
impl NativeEffectProof {
    /// Execute only this captured, actually authorized native request. No
    /// Engine.session lock or caller-controlled owner/transport fact is used.
    pub fn cancel_owner_job(&self) -> String {
        self.proof.cancel_owner_job().to_json()
    }

    pub fn close_document(&self, control: Arc<DocumentLifecycleControl>) -> NativeEffectAdmission {
        self.proof.close_document(&control.control).into()
    }
    /// Actual NSDocument callback evidence; invoke only off MainActor.
    pub fn finish_native_save(
        &self,
        result_json: Option<String>,
        diagnostic: Option<String>,
    ) -> String {
        let result = result_json.and_then(|text| serde_json::from_str(&text).ok());
        self.proof.finish_native_save(result, diagnostic).to_json()
    }

    /// No document engine lock: safe for the last native action admission on
    /// MainActor. Issued callbacks report actual completion after this returns.
    pub fn claim(&self) -> NativeEffectAdmission {
        self.proof.claim().into()
    }
}

impl From<carto_session::NativeEffectAdmission> for NativeEffectAdmission {
    fn from(value: carto_session::NativeEffectAdmission) -> Self {
        match value {
            carto_session::NativeEffectAdmission::Issued => NativeEffectAdmission::Issued,
            carto_session::NativeEffectAdmission::Stopped => NativeEffectAdmission::Stopped,
            carto_session::NativeEffectAdmission::Replaced => NativeEffectAdmission::Replaced,
            carto_session::NativeEffectAdmission::StaleRevision { expected, actual } => {
                NativeEffectAdmission::StaleRevision { expected, actual }
            }
            carto_session::NativeEffectAdmission::StateChanged { revision } => {
                NativeEffectAdmission::StateChanged { revision }
            }
            carto_session::NativeEffectAdmission::AlreadyIssued => {
                NativeEffectAdmission::AlreadyIssued
            }
        }
    }
}

#[uniffi::export]
impl AgentRunControl {
    /// Actual host close for the captured incarnation. Never Engine.session.
    pub fn invalidate_document(&self) {
        self.control.invalidate_document();
    }
    /// Immediate commit revocation; never acquires the document engine lock.
    pub fn stop(&self) -> bool {
        self.control.stop()
    }
    pub fn is_stopped(&self) -> bool {
        self.control.is_stopped()
    }
    pub fn document_id(&self) -> String {
        self.control.document_id().into()
    }
    pub fn cancel_job(&self, job_id: String) -> Result<bool, EngineError> {
        self.control.cancel_job(&job_id).map_err(Into::into)
    }
}

#[uniffi::export]
impl Engine {
    pub fn authorize_agent_user_constraint_request(
        &self,
        control: Arc<AgentRunControl>,
        request_json: String,
        user_event_id: i64,
    ) -> Result<String, EngineError> {
        let request = InvokeRequest::from_request_json(&request_json)
            .map_err(|outcome| EngineError::Failed(outcome.to_json()))?;
        let receipt = self
            .with(|session| {
                Ok(session.authorize_agent_user_constraint_request(
                    &control.control,
                    &request,
                    user_event_id,
                ))
            })?
            .map_err(|outcome| EngineError::Failed(outcome.to_json()))?;
        serde_json::to_string(&receipt).map_err(|error| EngineError::Failed(error.to_string()))
    }

    pub fn authorize_agent_host_context_request(
        &self,
        control: Arc<AgentRunControl>,
        request_json: String,
    ) -> Result<String, EngineError> {
        let request = InvokeRequest::from_request_json(&request_json)
            .map_err(|outcome| EngineError::Failed(outcome.to_json()))?;
        let receipt = self
            .with(|session| {
                Ok(session.authorize_agent_host_context_request(&control.control, &request))
            })?
            .map_err(|outcome| EngineError::Failed(outcome.to_json()))?;
        serde_json::to_string(&receipt).map_err(|error| EngineError::Failed(error.to_string()))
    }

    /// Host-only durable-fact bootstrap. The opaque run remains separate from
    /// the serialized facts; no approval or execution lease can be restored.
    pub fn restore_agent_constraint_facts(
        &self,
        control: Arc<AgentRunControl>,
        facts_json: String,
        expected_revision: u64,
    ) -> Result<String, EngineError> {
        self.with(|session| {
            Ok(session
                .restore_agent_constraint_facts(&control.control, &facts_json, expected_revision)
                .to_json())
        })
    }

    /// Cached current lifecycle token; no Engine.session acquisition on Close.
    pub fn document_lifecycle_control(&self) -> Arc<DocumentLifecycleControl> {
        let control = self
            .native_document
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        Arc::new(DocumentLifecycleControl { control })
    }
    /// Off MainActor only. An old queued close cannot touch a replacement epoch.
    pub fn close_agent_document_resources(&self, control: Arc<DocumentLifecycleControl>) -> bool {
        self.with_infallible(|session| session.close_agent_document_resources(&control.control))
    }

    pub fn prepare_native_host_request_controlled(
        &self,
        control: Arc<AgentRunControl>,
        request_json: String,
    ) -> Result<String, EngineError> {
        let request = match InvokeRequest::from_request_json(&request_json) {
            Ok(request) => request,
            Err(outcome) => return Ok(serde_json::json!({"outcome":outcome}).to_string()),
        };
        self.with(|session| {
            serde_json::to_string(
                &session.prepare_native_host_request_controlled(&control.control, request),
            )
            .map_err(Into::into)
        })
    }

    pub fn prepare_native_effect(
        &self,
        control: Arc<AgentRunControl>,
        request_json: String,
        effect_key: String,
    ) -> Result<Arc<NativeEffectProof>, EngineError> {
        let request = InvokeRequest::from_request_json(&request_json)
            .map_err(|outcome| EngineError::Failed(outcome.to_json()))?;
        let proof = self
            .with(|session| {
                Ok(session.prepare_native_effect(&control.control, request, &effect_key))
            })?
            .map_err(|outcome| EngineError::Failed(outcome.to_json()))?;
        Ok(Arc::new(NativeEffectProof { proof }))
    }
    pub fn prepare_native_save_effect(
        &self,
        control: Arc<AgentRunControl>,
        request_json: String,
        effect_key: String,
        destination: String,
    ) -> Result<NativeSaveEffectPreparation, EngineError> {
        let request = match InvokeRequest::from_request_json(&request_json) {
            Ok(request) => request,
            Err(outcome) => {
                return Ok(NativeSaveEffectPreparation::Existing {
                    outcome_json: outcome.to_json(),
                });
            }
        };
        self.with(|session| {
            Ok(
                match session.prepare_native_save_effect(
                    &control.control,
                    request,
                    &effect_key,
                    std::path::Path::new(&destination),
                ) {
                    carto_session::NativeSaveEffectPreparation::Prepared(proof) => {
                        NativeSaveEffectPreparation::Prepared {
                            proof: Arc::new(NativeEffectProof { proof }),
                        }
                    }
                    carto_session::NativeSaveEffectPreparation::Existing(outcome) => {
                        NativeSaveEffectPreparation::Existing {
                            outcome_json: outcome.to_json(),
                        }
                    }
                },
            )
        })
    }

    pub fn apply_native_document_effect(
        &self,
        proof: Arc<NativeEffectProof>,
        path: Option<String>,
    ) -> Result<String, EngineError> {
        self.with(|session| {
            let previous = session.change_origin();
            session.set_change_origin(carto_session::ChangeOrigin::Agent);
            let outcome = session.apply_native_document_effect(&proof.proof, path.as_deref());
            session.set_change_origin(previous);
            Ok(outcome.to_json())
        })
    }
    pub fn set_native_host_context_for_effect(
        &self,
        proof: Arc<NativeEffectProof>,
        json: String,
    ) -> Result<String, EngineError> {
        let context =
            serde_json::from_str(&json).map_err(|error| EngineError::Failed(error.to_string()))?;
        self.with(|session| {
            Ok(session
                .set_native_host_context_for_effect(&proof.proof, context)
                .to_json())
        })
    }

    pub fn revoke_agent_approval(
        &self,
        control: Arc<AgentRunControl>,
        approval_id: String,
    ) -> bool {
        self.with_infallible(|session| {
            session.revoke_agent_approval(&control.control, &approval_id)
        })
    }

    /// Deferred cleanup after immediate Stop. Exact owner matching means a late
    /// cleanup cannot remove a newer run's identical payload/revision grant.
    pub fn revoke_agent_approvals(&self, control: Arc<AgentRunControl>) -> u64 {
        self.with_infallible(|session| session.revoke_agent_approvals(&control.control))
    }

    pub fn grant_agent_approval(
        &self,
        control: Arc<AgentRunControl>,
        approval_id: String,
    ) -> Result<String, EngineError> {
        let approval = self
            .with(|session| Ok(session.grant_agent_approval(&control.control, &approval_id)))?
            .map_err(|outcome| EngineError::Failed(outcome.to_json()))?;
        serde_json::to_string(&approval).map_err(|error| EngineError::Failed(error.to_string()))
    }

    pub fn begin_agent_run(
        &self,
        document_id: String,
    ) -> Result<Arc<AgentRunControl>, EngineError> {
        let control = self.with(|session| session.begin_agent_run(&document_id))?;
        Ok(Arc::new(AgentRunControl { control }))
    }

    /// Immutable trusted-client scope. Never a manifest/model argument; the full
    /// constructor above retains its existing behavior and manifest contract.
    pub fn begin_agent_run_scoped(
        &self,
        document_id: String,
        allowed_operation_ids: Option<Vec<String>>,
        refuse_constrained_mutations: bool,
    ) -> Result<Arc<AgentRunControl>, EngineError> {
        let control = self.with(|session| {
            session.begin_agent_run_scoped(
                &document_id,
                allowed_operation_ids,
                refuse_constrained_mutations,
            )
        })?;
        Ok(Arc::new(AgentRunControl { control }))
    }

    pub fn invoke_agent_controlled(
        &self,
        control: Arc<AgentRunControl>,
        operation_id: String,
        arguments_json: String,
        expected_revision: Option<u64>,
        idempotency_key: Option<String>,
    ) -> Result<String, EngineError> {
        let request = match crate::capability::request(
            &operation_id,
            &arguments_json,
            expected_revision,
            idempotency_key,
        ) {
            Ok(request) => request,
            Err(outcome) => return Ok(outcome.to_json()),
        };
        Ok(self
            .invoke_agent_controlled_call(&control, request)?
            .to_json())
    }

    pub fn invoke_agent_request_controlled(
        &self,
        control: Arc<AgentRunControl>,
        request_json: String,
    ) -> Result<String, EngineError> {
        let request = match InvokeRequest::from_request_json(&request_json) {
            Ok(request) => request,
            Err(outcome) => return Ok(outcome.to_json()),
        };
        Ok(self
            .invoke_agent_controlled_call(&control, request)?
            .to_json())
    }
}

impl Engine {
    fn invoke_agent_controlled_call(
        &self,
        control: &AgentRunControl,
        request: InvokeRequest,
    ) -> Result<carto_session::InvokeTransport, EngineError> {
        self.invoke_agent_controlled_call_with(control, request, || {})
    }

    /// Injection holds real Rust admission while testing Stop, without a global
    /// test hook or a sleep. Production preparation uses the same session lock.
    fn invoke_agent_controlled_call_with(
        &self,
        control: &AgentRunControl,
        request: InvokeRequest,
        before_dispatch: impl FnOnce(),
    ) -> Result<carto_session::InvokeTransport, EngineError> {
        let prepared = self.with(|session| {
            let previous = session.change_origin();
            session.set_change_origin(carto_session::ChangeOrigin::Agent);
            before_dispatch();
            let result = session.prepare_agent_invocation(&control.control, request);
            // Attribution is stamped at drain, while Agent is still declared.
            self.queue_events(session);
            session.set_change_origin(previous);
            Ok(result)
        })?;
        self.complete_prepared_invocation(prepared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeEvent, ChangeObserver, ChangeOrigin};
    use carto_session::Outcome;
    use serde_json::{Value, json};
    use std::sync::{Barrier, Mutex};

    #[derive(Default)]
    struct Events(Mutex<Vec<ChangeEvent>>);
    impl ChangeObserver for Events {
        fn document_changed(&self, event: ChangeEvent) {
            self.0.lock().unwrap().push(event);
        }
    }
    fn fixture() -> (Arc<Engine>, tempfile::TempDir, String, Arc<Events>) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("point.geojson");
        std::fs::write(&file,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#).unwrap();
        let engine = Engine::new();
        let id = engine
            .import_vector(file.to_string_lossy().into(), None)
            .unwrap()
            .id;
        let events = Arc::new(Events::default());
        engine.set_change_observer(Some(events.clone()));
        (engine, dir, id, events)
    }

    #[test]
    fn actual_ffi_scoped_binding_refuses_hidden_calls_without_changing_manifest() {
        let (engine, _dir, layer, events) = fixture();
        let manifest = engine.capabilities_json();
        let control = engine
            .begin_agent_run_scoped(
                engine.document_id(),
                Some(vec!["layer.opacity.set".into(), "layer.tree.list".into()]),
                true,
            )
            .unwrap();
        let before = engine.revision();
        let hidden: Value = serde_json::from_str(
            &engine
                .invoke_agent_controlled(
                    control.clone(),
                    "layer.name.set".into(),
                    json!({"layer_id":layer,"name":"hidden"}).to_string(),
                    Some(before),
                    Some("hidden-key".into()),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(hidden["outcome"], "unavailable");
        assert_eq!(hidden["state"], "outside-interactive-preview");
        let allowed: Value = serde_json::from_str(
            &engine
                .invoke_agent_controlled(
                    control.clone(),
                    "layer.opacity.set".into(),
                    json!({"layer_id":layer,"opacity":0.4}).to_string(),
                    Some(before),
                    Some("allowed-key".into()),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(allowed["outcome"], "success");
        assert_eq!(engine.revision(), before + 1);
        assert_eq!(events.0.lock().unwrap().len(), 1);
        assert_eq!(
            engine.capabilities_json(),
            manifest,
            "full registry wire/pin stays exact"
        );
        assert!(!manifest.contains("begin_agent_run_scoped"));
        assert!(control.stop());
        let stopped: Value = serde_json::from_str(&engine.invoke_agent_request_controlled(control,
            json!({"operation_id":"layer.opacity.set","arguments":{"layer_id":layer,"opacity":0.8},
                "expected_revision":before + 1,"idempotency_key":"after-stop"}).to_string()).unwrap()).unwrap();
        assert_eq!(stopped["outcome"], "cancelled");
        assert_eq!(engine.revision(), before + 1);
    }

    #[test]
    fn stop_storm_revokes_a_call_already_inside_rust_with_the_engine_locked() {
        let (engine, _dir, id, events) = fixture();
        let revision = engine.revision();
        let control = engine.begin_agent_run(engine.document_id()).unwrap();
        let gate = Arc::new(Barrier::new(2));
        let worker = {
            let engine = engine.clone();
            let control = control.clone();
            let gate = gate.clone();
            let id = id.clone();
            std::thread::spawn(move || {
                engine
                    .invoke_agent_controlled_call_with(
                        &control,
                        InvokeRequest::new(
                            "layer.opacity.set",
                            json!({"layer_id":id,"opacity":0.2}),
                        ),
                        || {
                            gate.wait();
                            gate.wait();
                        },
                    )
                    .unwrap()
            })
        };
        gate.wait();
        let first = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..32)
                .map(|_| {
                    let control = &control;
                    scope.spawn(move || control.stop())
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .filter(|first| *first)
                .count()
        });
        assert_eq!(first, 1);
        assert!(control.is_stopped());
        // Rust still owns Engine.session: no pre-call Swift check can solve this.
        gate.wait();
        assert!(matches!(
            worker.join().unwrap().into_outcome(),
            Outcome::Cancelled { job_id: None }
        ));
        assert_eq!(engine.revision(), revision);
        assert_eq!(engine.list_layers()[0].opacity, 1.0);
        assert!(events.0.lock().unwrap().is_empty());
        assert_eq!(engine.change_origin(), ChangeOrigin::Manual);
        engine.set_layer_opacity(id, 0.7).unwrap();
        assert_eq!(engine.list_layers()[0].opacity, 0.7);
        assert_eq!(
            events.0.lock().unwrap().last().unwrap().origin,
            ChangeOrigin::Manual
        );
    }

    #[test]
    fn public_controlled_invocation_preserves_real_commit_origin_and_stopped_replay() {
        let (engine, _dir, id, events) = fixture();
        let control = engine.begin_agent_run(engine.document_id()).unwrap();
        let decode = |text: String| serde_json::from_str::<Value>(&text).unwrap();
        let result = decode(
            engine
                .invoke_agent_controlled(
                    control.clone(),
                    "layer.opacity.set".into(),
                    json!({"layer_id":id,"opacity":0.4}).to_string(),
                    Some(engine.revision()),
                    Some("run/1".into()),
                )
                .unwrap(),
        );
        assert_eq!(result["outcome"], "success");
        assert_eq!(events.0.lock().unwrap().len(), 1);
        assert_eq!(events.0.lock().unwrap()[0].origin, ChangeOrigin::Agent);
        let revision = engine.revision();
        control.stop();
        let replay=decode(engine.invoke_agent_request_controlled(control,json!({"operation_id":"document.history.undo","arguments":{},"expected_revision":revision,"idempotency_key":"run/2"}).to_string()).unwrap());
        assert_eq!(replay["outcome"], "cancelled");
        assert_eq!(engine.revision(), revision);
        assert!(!engine.capabilities_json().contains("begin_agent_run"));
        engine.undo().unwrap();
        assert_eq!(engine.list_layers()[0].opacity, 1.0);
    }

    #[test]
    fn public_trusted_host_leases_use_the_same_control_and_survive_only_exact_cleanup() {
        let engine = Engine::new();
        let old = engine.begin_agent_run(engine.document_id()).unwrap();
        let mut request = json!({"operation_id":"host.context.set", "arguments":{"context":{
            "document_id":engine.document_id(), "revision":engine.revision(),
            "selected_layer_ids":[], "selected_feature_ids":[], "selected_label_ids":[],
            "view_extent":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},"canvas_size":[800,600]
        }}, "expected_revision":engine.revision(), "idempotency_key":"trusted-context"});
        let old_receipt: Value = serde_json::from_str(
            &engine
                .authorize_agent_host_context_request(old.clone(), request.to_string())
                .unwrap(),
        )
        .unwrap();
        let current = engine.begin_agent_run(engine.document_id()).unwrap();
        let receipt: Value = serde_json::from_str(
            &engine
                .authorize_agent_host_context_request(current.clone(), request.to_string())
                .unwrap(),
        )
        .unwrap();
        assert_ne!(old_receipt["approval_id"], receipt["approval_id"]);
        assert!(old.stop());
        assert_eq!(engine.revoke_agent_approvals(old.clone()), 1);
        assert!(
            engine
                .authorize_agent_host_context_request(old.clone(), request.to_string())
                .is_err()
        );
        assert!(
            !engine.revoke_agent_approval(old, receipt["approval_id"].as_str().unwrap().into())
        );
        request["approval_id"] = receipt["approval_id"].clone();
        let result: Value = serde_json::from_str(
            &engine
                .invoke_agent_request_controlled(current.clone(), request.to_string())
                .unwrap(),
        )
        .unwrap();
        assert!(matches!(
            result["outcome"].as_str(),
            Some("success" | "unchanged")
        ));
        assert_eq!(engine.revoke_agent_approvals(current.clone()), 0);
        let mut constraint = json!({"operation_id":"agent.constraint.add", "arguments":{"record":{
            "id":"", "kind":"preserve_manual_labels", "text":"keep my labels", "value":null,
            "scope":{"document_id":engine.document_id(),"layer_ids":[],"region":null,"stale_layer_ids":[]},
            "provenance":{"source":"user_explicit","event_id":7,"stated_at_revision":engine.revision()},
            "lifetime":{"kind":"document","expires_at_revision":null}, "active":true
        }}, "expected_revision":engine.revision(),"idempotency_key":"actual-user-7"});
        let receipt: Value = serde_json::from_str(
            &engine
                .authorize_agent_user_constraint_request(current.clone(), constraint.to_string(), 7)
                .unwrap(),
        )
        .unwrap();
        constraint["approval_id"] = receipt["approval_id"].clone();
        let result: Value = serde_json::from_str(
            &engine
                .invoke_agent_request_controlled(current.clone(), constraint.to_string())
                .unwrap(),
        )
        .unwrap();
        assert!(matches!(
            result["outcome"].as_str(),
            Some("success" | "unchanged")
        ));
        current.stop();
        constraint.as_object_mut().unwrap().remove("approval_id");
        assert!(
            engine
                .authorize_agent_user_constraint_request(current, constraint.to_string(), 8)
                .is_err()
        );
    }
    #[test]
    fn cached_close_token_acknowledges_while_session_is_entered_and_old_cleanup_cannot_retarget() {
        let engine = Engine::new();
        let original = engine.document_id();
        let json = engine.project_json().unwrap();
        let gate = Arc::new(std::sync::Barrier::new(2));
        let worker = {
            let engine = engine.clone();
            let gate = gate.clone();
            std::thread::spawn(move || {
                engine.with(|session| {
                    gate.wait();
                    gate.wait();
                    session.load_project_json(&json)
                })
            })
        };
        gate.wait();
        let (ack, received) = std::sync::mpsc::channel();
        let closer = {
            let engine = engine.clone();
            std::thread::spawn(move || {
                let token = engine.document_lifecycle_control();
                token.invalidate();
                ack.send(token).unwrap();
            })
        };
        let acknowledged = received.recv_timeout(std::time::Duration::from_secs(2));
        // Always release entered work, even in a negative control that wrongly
        // makes the cached accessor wait on Engine.session.
        gate.wait();
        let late_replacement = worker.join().unwrap();
        closer.join().unwrap();
        let old = acknowledged
            .expect("Close token capture/revocation cannot wait for entered engine work");
        assert!(
            late_replacement.is_err(),
            "entered legacy read cannot publish after close wins"
        );
        assert_eq!(engine.document_id(), original);
        assert!(engine.close_agent_document_resources(old));
        let engine = Engine::new();
        let json = engine.project_json().unwrap();
        let original = engine.document_id();
        let old = engine.document_lifecycle_control();
        engine.load_project_json(json).unwrap();
        old.invalidate();
        assert!(!engine.close_agent_document_resources(old.clone()));
        let current = engine.document_lifecycle_control();
        assert!(!old.control.same_document(&current.control));
        let error = engine
            .begin_terrain_edit(uuid::Uuid::new_v4().to_string())
            .err()
            .unwrap();
        assert!(!error.to_string().contains("cancelled"));
        let run = engine.begin_agent_run(original).unwrap();
        assert!(!run.is_stopped());
        current.invalidate();
        assert!(engine.close_agent_document_resources(current));
        assert!(
            engine
                .begin_terrain_edit(uuid::Uuid::new_v4().to_string())
                .err()
                .unwrap()
                .to_string()
                .contains("cancelled")
        );
    }
}

#[cfg(test)]
#[path = "external_query_tests.rs"]
mod external_query_tests;
