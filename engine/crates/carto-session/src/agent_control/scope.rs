//! Immutable trusted-client tool scope; neither scope nor its exception is JSON
//! authority. Check actual constraints and normalized requests under Session.
use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::*;

#[derive(Debug, Default)]
pub(super) struct AgentDispatchScope {
    allowed: Option<BTreeSet<&'static str>>,
    refuse_constrained_mutations: bool,
}

impl AgentRunControl {
    pub(crate) fn allows_capability(&self, id: &str) -> bool {
        self.state
            .dispatch_scope
            .allowed
            .as_ref()
            .is_none_or(|ids| ids.contains(id))
    }

    fn scope_refusal(&self, id: &str) -> Option<Outcome> {
        (!self.allows_capability(id)).then(|| Outcome::Unavailable {
            state: "outside-interactive-preview".into(),
            owner: None,
            milestone: Some("M3.1 Full Agent".into()),
        })
    }
}

impl Session {
    /// The host selects an immutable scope once, before inference. IDs resolve
    /// to production static rows; no caller strings or mutable shared registry
    /// definitions remain in the control. Full-mode construction is unchanged.
    pub fn begin_agent_run_scoped(
        &self,
        document_id: &str,
        allowed_operation_ids: Option<Vec<String>>,
        refuse_constrained_mutations: bool,
    ) -> Result<AgentRunControl, SessionError> {
        let allowed = allowed_operation_ids
            .map(|ids| {
                if ids.len() > crate::capabilities::manifest().len() {
                    return Err(SessionError::Other("Too many scoped capability IDs".into()));
                }
                ids.into_iter()
                    .map(|id| {
                        crate::capabilities::find(&id)
                            .map(|row| row.id)
                            .ok_or_else(|| {
                                SessionError::Other("Unknown scoped capability ID".into())
                            })
                    })
                    .collect::<Result<BTreeSet<_>, _>>()
            })
            .transpose()?;
        self.begin_agent_run_in(
            document_id,
            AgentDispatchScope {
                allowed,
                refuse_constrained_mutations,
            },
        )
    }

    pub(crate) fn guard_agent_scope_request(
        &self,
        row: &Capability,
        request: &InvokeRequest,
        arguments: &Map<String, Value>,
    ) -> Result<(), Outcome> {
        let Some(control) = self.active_agent_run() else {
            return Ok(());
        };
        if control.is_stopped() {
            return Err(Outcome::Cancelled { job_id: None });
        }
        // Only an exact, current trusted host-context lease minted through this
        // opaque run may bypass its model tool scope. Generic approval, a native
        // UI scope, another run's lease or altered/replayed arguments cannot.
        let trusted_context = self.is_agent_host_context_request(&control, row, request, arguments);
        if !trusted_context {
            self.check_agent_scope_for_control(&control, row.id)?;
            if row.id == "capability.registry.describe"
                && let Some(id) = arguments.get("id").and_then(Value::as_str)
                && let Some(refused) = control.scope_refusal(id)
            {
                return Err(refused);
            }
            if matches!(row.id, "agent.changeset.begin" | "agent.proposal.begin")
                && let Some(steps) = arguments.get("steps").and_then(Value::as_array)
            {
                for step in steps.iter().chain(
                    arguments
                        .get("alternative_steps")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                ) {
                    if let Some(operation) = step.get("operation").and_then(Value::as_str) {
                        self.check_agent_scope_for_control(&control, operation)?;
                    }
                }
            }
            if matches!(row.id, "agent.changeset.commit" | "agent.changeset.revert")
                && let Some(operation_id) = arguments.get("operation_id").and_then(Value::as_str)
                && let Some(record) = self.change_set(operation_id)
            {
                for step in &record.steps {
                    self.check_agent_scope_for_control(&control, &step.operation)?;
                }
            }
        }
        Ok(())
    }

    /// Final domain publication from a previously prepared controlled worker
    /// must check the originating immutable scope and current constraints here.
    /// Stop/epoch admission remains its existing separate contract. Recording an
    /// already-issued external callback is evidence, not a new domain mutation.
    pub(crate) fn check_agent_scope_for_control(
        &self,
        control: &AgentRunControl,
        operation_id: &str,
    ) -> Result<(), Outcome> {
        if let Some(refused) = control.scope_refusal(operation_id) {
            return Err(refused);
        }
        if control.state.dispatch_scope.refuse_constrained_mutations
            // The wrapper performs no mutation itself. Its normalized inner row
            // passes this same gate, including policy/native preparation paths.
            && operation_id != "capability.registry.run"
            && crate::capabilities::find(operation_id).is_none_or(|row| row.kind != Kind::Inspect)
            && self
                .constraints()
                .iter()
                .any(|constraint| constraint.is_live(self.revision()))
        {
            return Err(Outcome::Unavailable {
                state: "preview-active-constraints".into(),
                owner: Some("#602".into()),
                milestone: Some("M3.1 Full Agent".into()),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::session_with_layer;
    use serde_json::json;

    fn scoped(session: &Session, ids: &[&str]) -> AgentRunControl {
        session
            .begin_agent_run_scoped(
                &session.document_id().to_string(),
                Some(ids.iter().map(|id| (*id).to_string()).collect()),
                true,
            )
            .unwrap()
    }

    fn constrained(
        session: &Session,
        active: bool,
        expires: Option<u64>,
    ) -> crate::ConstraintRecord {
        serde_json::from_value(json!({
            "id":"", "kind":"restrict_region", "text":"Keep edits inside this region",
            "value":null, "scope":{"document_id":session.document_id().to_string(),
                "layer_ids":[], "region":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},"stale_layer_ids":[]},
            "provenance":{"source":"user_explicit","event_id":1,"stated_at_revision":session.revision()},
            "lifetime":{"kind":"document","expires_at_revision":expires},"active":active,
        })).unwrap()
    }

    fn outside(outcome: &Outcome) -> bool {
        matches!(outcome, Outcome::Unavailable {state,..} if state == "outside-interactive-preview")
    }

    #[test]
    fn scope_filters_discovery_and_rejects_direct_nested_and_prepared_calls() {
        let (mut session, _dir, layer) = session_with_layer();
        let prepared = crate::ChangeSetSpec {
            operation_id: "before-preview".into(),
            label: "Earlier full edit".into(),
            expected_revision: None,
            reads: Vec::new(),
            steps: vec![crate::ChangeStep {
                operation: "layer.opacity.set".into(),
                arguments: json!({"layer_id":layer,"opacity":0.3}),
            }],
        };
        session.begin_change_set(prepared).unwrap();
        let control = scoped(
            &session,
            &[
                "layer.tree.list",
                "layer.opacity.set",
                "capability.registry.list",
                "capability.registry.describe",
                "capability.registry.run",
            ],
        );
        let before = session.revision();
        let hidden =
            InvokeRequest::new("layer.name.set", json!({"layer_id":layer,"name":"hidden"}));
        assert!(outside(
            &session.invoke_agent_controlled(&control, hidden.clone())
        ));
        let nested = InvokeRequest::new(
            "capability.registry.run",
            json!({
                "id":"layer.name.set","arguments":hidden.arguments,"expected_revision":before,
            }),
        );
        assert!(outside(&session.invoke_agent_controlled(&control, nested)));
        assert!(outside(&session.invoke_agent_controlled(
            &control,
            InvokeRequest::new(
                "agent.changeset.commit",
                json!({"operation_id":"before-preview"})
            )
        )));
        assert_eq!(session.revision(), before);
        assert_eq!(
            session.change_set("before-preview").unwrap().state,
            crate::ChangeSetState::Prepared
        );
        let listed = session.invoke_agent_controlled(
            &control,
            InvokeRequest::new("capability.registry.list", json!({})),
        );
        let Outcome::Success { result, .. } = listed else {
            panic!("actual scoped registry result")
        };
        let operations = result["operations"].as_array().unwrap();
        assert_eq!(operations.len(), 5);
        assert!(
            operations
                .iter()
                .all(|row| control.allows_capability(row["id"].as_str().unwrap()))
        );
        assert!(outside(&session.invoke_agent_controlled(
            &control,
            InvokeRequest::new(
                "capability.registry.describe",
                json!({"id":"layer.name.set"})
            )
        )));
        assert!(
            session
                .invoke_agent_controlled(
                    &control,
                    InvokeRequest::new(
                        "layer.opacity.set",
                        json!({"layer_id":layer,"opacity":0.5})
                    )
                )
                .is_ok()
        );
        assert_eq!(session.layer(&layer).unwrap().opacity, 0.5);
        assert!(
            session.invoke(hidden).is_ok(),
            "native/manual mode is independent"
        );
    }

    #[test]
    fn allowed_change_set_wrappers_cannot_prepare_commit_or_revert_excluded_steps() {
        let (mut session, _dir, layer) = session_with_layer();
        let hidden = crate::ChangeSetSpec {
            operation_id: "full-hidden-step".into(),
            label: "Full name edit".into(),
            expected_revision: None,
            reads: Vec::new(),
            steps: vec![crate::ChangeStep {
                operation: "layer.name.set".into(),
                arguments: json!({"layer_id":layer,"name":"Full edit"}),
            }],
        };
        session.begin_change_set(hidden).unwrap();
        let control = scoped(
            &session,
            &[
                "agent.changeset.begin",
                "agent.changeset.commit",
                "agent.changeset.revert",
                "layer.opacity.set",
            ],
        );
        let before = session.revision();
        let hidden_begin = InvokeRequest::new(
            "agent.changeset.begin",
            json!({
                "operation_id":"preview-hidden-step","label":"Hidden name edit",
                "steps":[{"operation":"layer.name.set","arguments":{"layer_id":layer,"name":"Hidden"}}],
            }),
        );
        assert!(outside(
            &session.invoke_agent_controlled(&control, hidden_begin)
        ));
        assert!(session.change_set("preview-hidden-step").is_none());
        assert!(outside(&session.invoke_agent_controlled(
            &control,
            InvokeRequest::new(
                "agent.changeset.commit",
                json!({"operation_id":"full-hidden-step"})
            )
        )));
        assert_eq!(session.revision(), before);
        session.commit_change_set("full-hidden-step").unwrap();
        let full_revision = session.revision();
        assert!(outside(&session.invoke_agent_controlled(
            &control,
            InvokeRequest::new(
                "agent.changeset.revert",
                json!({"operation_id":"full-hidden-step"})
            )
        )));
        assert_eq!(session.revision(), full_revision);
        assert_eq!(session.layer(&layer).unwrap().name, "Full edit");
        let allowed = InvokeRequest::new(
            "agent.changeset.begin",
            json!({
                "operation_id":"allowed-step","label":"Allowed opacity",
                "steps":[{"operation":"layer.opacity.set","arguments":{"layer_id":layer,"opacity":0.5}}],
            }),
        );
        assert!(session.invoke_agent_controlled(&control, allowed).is_ok());
        assert!(
            session
                .invoke_agent_controlled(
                    &control,
                    InvokeRequest::new(
                        "agent.changeset.commit",
                        json!({"operation_id":"allowed-step"})
                    )
                )
                .is_ok()
        );
        assert_eq!(session.layer(&layer).unwrap().opacity, 0.5);
    }

    #[test]
    fn actual_live_constraints_refuse_mutation_but_not_reads_or_expired_records() {
        let (mut session, _dir, layer) = session_with_layer();
        let control = scoped(&session, &["layer.opacity.set", "layer.tree.list"]);
        let record = session
            .add_constraint(constrained(&session, true, None))
            .unwrap();
        let request =
            InvokeRequest::new("layer.opacity.set", json!({"layer_id":layer,"opacity":0.4}));
        let before = session.revision();
        assert!(
            matches!(session.invoke_agent_controlled(&control, request.clone()),
            Outcome::Unavailable {state,owner,..} if state == "preview-active-constraints" && owner.as_deref() == Some("#602"))
        );
        assert_eq!(session.revision(), before);
        assert!(
            session
                .invoke_agent_controlled(&control, InvokeRequest::new("layer.tree.list", json!({})))
                .is_ok()
        );
        session.remove_constraint(&record.id).unwrap();
        session
            .add_constraint(constrained(&session, false, None))
            .unwrap();
        session
            .add_constraint(constrained(&session, true, Some(before - 1)))
            .unwrap();
        assert!(session.invoke_agent_controlled(&control, request).is_ok());
        assert_eq!(session.layer(&layer).unwrap().opacity, 0.4);
    }

    #[test]
    fn approval_replay_and_native_preparation_keep_the_originating_scope() {
        let (mut session, _dir, layer) = session_with_layer();
        let control = scoped(&session, &["layer.tree.remove", "layer.tree.list"]);
        let request = InvokeRequest::new("layer.tree.remove", json!({"layer_ids":[layer]}));
        let Outcome::NeedsApproval { approval_id, .. } =
            session.invoke_agent_controlled(&control, request.clone())
        else {
            panic!("actual owned approval must stage before constraints")
        };
        session
            .grant_agent_approval(&control, &approval_id)
            .unwrap();
        session
            .add_constraint(constrained(&session, true, None))
            .unwrap();
        let mut replay = request;
        replay.approval_id = Some(approval_id);
        assert!(matches!(session.invoke_agent_controlled(&control,replay),
            Outcome::Unavailable {state,..} if state == "preview-active-constraints"));
        assert!(session.layer(&layer).is_ok());
        let native = InvokeRequest::new("host.file.pick_import", json!({}))
            .with_idempotency_key(Some("native".into()));
        assert!(outside(
            &session
                .prepare_native_host_request_controlled(&control, native.clone())
                .outcome
        ));
        let wrapped = InvokeRequest::new(
            "capability.registry.run",
            json!({"id":native.operation_id,"arguments":native.arguments}),
        );
        assert!(outside(
            &session
                .prepare_native_host_request_controlled(&control, wrapped)
                .outcome
        ));
    }

    #[test]
    fn only_current_exact_run_owned_host_context_lease_bypasses_preview_scope() {
        let mut session = Session::new("Trusted scoped context");
        let control = scoped(&session, &["layer.tree.list"]);
        session
            .add_constraint(constrained(&session, true, None))
            .unwrap();
        let request = InvokeRequest::new(
            "host.context.set",
            json!({"context":{
                "document_id":session.document_id().to_string(), "revision":session.revision(),
                "selected_layer_ids":[],"selected_feature_ids":[],"selected_label_ids":[],
                "view_extent":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},"canvas_size":[800,600],
            }}),
        )
        .with_idempotency_key(Some("trusted-context".into()));
        assert!(outside(
            &session.invoke_agent_controlled(&control, request.clone())
        ));
        let lease = session
            .authorize_agent_host_context_request(&control, &request)
            .unwrap();
        let mut replay = request.clone();
        replay.approval_id = Some(lease.approval_id);
        let other = scoped(&session, &["layer.tree.list"]);
        assert!(outside(
            &session.invoke_agent_controlled(&other, replay.clone())
        ));
        let mut changed = replay.clone();
        changed.arguments["context"]["canvas_size"] = json!([801, 600]);
        assert!(outside(&session.invoke_agent_controlled(&control, changed)));
        assert!(
            session
                .invoke_agent_controlled(&control, replay.clone())
                .is_ok()
        );
        assert!(
            outside(&session.invoke_agent_controlled(&control, replay)),
            "one-use authority stays consumed"
        );
        assert!(session.host_context().is_some());
        assert!(control.stop());
        assert!(
            session
                .authorize_agent_host_context_request(&control, &request)
                .is_err()
        );
        assert!(matches!(
            session.invoke_agent_controlled(&control, request),
            Outcome::Cancelled { .. }
        ));
    }

    #[test]
    fn scoped_controls_cannot_rebind_after_same_uuid_replacement_or_invalid_mint() {
        let mut session = Session::new("Scoped identity");
        let document = session.document_id().to_string();
        assert!(
            session
                .begin_agent_run_scoped(&document, Some(vec!["fake.operation".into()]), true)
                .is_err()
        );
        assert!(
            session
                .begin_agent_run_scoped("wrong document", Some(Vec::new()), true)
                .is_err()
        );
        let control = scoped(&session, &["layer.tree.list"]);
        let saved = session.project_json().unwrap();
        session.load_project_json(&saved).unwrap();
        assert_eq!(session.document_id().to_string(), document);
        assert!(control.is_stopped());
        assert!(matches!(
            session.invoke_agent_controlled(
                &control,
                InvokeRequest::new("layer.tree.list", json!({}))
            ),
            Outcome::Denied { .. }
        ));
        let full = session.begin_agent_run(&document).unwrap();
        assert!(full.allows_capability("layer.name.set"));
        assert!(full.allows_capability("capability.registry.run"));
    }
}
