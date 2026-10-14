//! Controlled native preparation and opaque final issuance proofs. No AppKit,
//! filesystem publication or callback belongs in these admission methods.
use super::*;
use sha2::{Digest, Sha256};

impl Session {
    pub fn prepare_native_host_request_controlled(
        &mut self,
        control: &AgentRunControl,
        mut request: InvokeRequest,
    ) -> crate::NativeHostPreparation {
        if let Err(outcome) = self.check_agent_control(control, &request.operation_id) {
            return crate::NativeHostPreparation {
                document_id: self.document_id().to_string(),
                revision: self.revision(),
                request,
                outcome,
            };
        }
        // Freeze an omitted revision before schema/policy binding is calculated.
        // The normalized receipt is the only request later used for a proof;
        // refresh cannot retarget a pending nil-revision call after a manual edit.
        let revision = self.revision();
        request.expected_revision.get_or_insert(revision);
        if request.operation_id == "capability.registry.run"
            && let Some(arguments) = request.arguments.as_object_mut()
            && arguments
                .get("expected_revision")
                .is_none_or(serde_json::Value::is_null)
        {
            arguments.insert("expected_revision".into(), serde_json::json!(revision));
        }
        let previous = self.active_agent_control.replace(control.clone());
        let mut prepared =
            self.prepare_native_host_request_for_document(&control.document_id, request);
        self.active_agent_control = previous;
        if control.is_stopped() && matches!(prepared.outcome, Outcome::NeedsInput { .. }) {
            prepared.outcome = Outcome::Cancelled { job_id: None };
        }
        prepared
    }

    /// Call off MainActor, after the actual native user decision. The prepared
    /// request is normalized by the same Rust schema/policy service as invoke.
    /// A subeffect key is host-only; one key cannot be reminted for a new request.
    pub fn prepare_native_effect(
        &mut self,
        control: &AgentRunControl,
        request: InvokeRequest,
        effect_key: &str,
    ) -> Result<AgentNativeEffectProof, Outcome> {
        if effect_key.is_empty() || effect_key.len() > 512 {
            return Err(Outcome::problem(
                "",
                "invalid_native_effect_key",
                "Native effect keys contain 1–512 bytes",
            ));
        }
        let prepared = self.prepare_native_host_request_controlled(control, request);
        if !matches!(&prepared.outcome, Outcome::NeedsInput { field, .. } if field == "native_host_action")
        {
            return Err(prepared.outcome);
        }
        self.check_agent_control(control, &prepared.request.operation_id)?;
        let request = crate::policy::canonical_json(
            &serde_json::to_value(&prepared.request).map_err(|error| Outcome::Failed {
                message: error.to_string(),
            })?,
        );
        // Hash the typed pair outside admission. HashMap publication then hashes
        // only 32 bytes, even for caller-sized original operation keys. Typed JSON
        // also prevents newline/None/empty-key concatenation ambiguities.
        let ownership_key = crate::policy::canonical_json(&serde_json::json!({
            "operation_key": prepared.request.idempotency_key,
            "effect_key": effect_key,
        }));
        let key: [u8; 32] = Sha256::digest(ownership_key.as_bytes()).into();
        let candidate = Arc::new(NativeEffectState {
            request: request.clone(),
            operation_id: prepared.request.operation_id.clone(),
            issued: AtomicBool::new(false),
        });
        let state = {
            // Acquire metadata before the cancellation gate. No observer, SQL,
            // journal or destructor runs under either metadata publication.
            let mut effects = control
                .state
                .native_effects
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(existing) = effects.get(&key) {
                if existing.request != request {
                    return Err(Outcome::Denied {
                        reason_code: "host.native_effect_key_mismatch".into(),
                        scope: prepared.request.operation_id,
                    });
                }
                existing.clone()
            } else {
                if effects.len() >= 512 {
                    return Err(Outcome::Denied {
                        reason_code: "host.native_effect_capacity".into(),
                        scope: prepared.request.operation_id,
                    });
                }
                effects.reserve(1);
                let _permit = control
                    .state
                    .commit
                    .admit()
                    .map_err(|_| Outcome::Cancelled { job_id: None })?;
                effects.insert(key, candidate.clone());
                candidate
            }
        };
        let clock = self.history.revision_clock();
        let version = clock.version();
        Ok(AgentNativeEffectProof {
            control: control.clone(),
            state,
            clock,
            version,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::command::{Command, CommandError, RenameLayer};
    use serde_json::json;
    use std::sync::Barrier;

    fn request(session: &Session) -> InvokeRequest {
        InvokeRequest {
            expected_revision: Some(session.revision()),
            idempotency_key: Some("run/native-close".into()),
            ..InvokeRequest::new("host.document.close", json!({}))
        }
    }

    #[test]
    fn native_ownership_hashes_bounded_typed_keys_before_admission() {
        let mut session = Session::new("Typed issuance ownership");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let mut first = request(&session);
        first.idempotency_key = Some("A\nB".into());
        let first = session.prepare_native_effect(&control, first, "C").unwrap();
        let mut second = request(&session);
        second.idempotency_key = Some("A".into());
        let second = session
            .prepare_native_effect(&control, second, "B\nC")
            .unwrap();
        let mut large = request(&session);
        large.idempotency_key = Some("large native operation key".repeat(64 * 1024));
        let large = session
            .prepare_native_effect(&control, large, "large")
            .unwrap();
        assert_eq!(control.state.native_effects.lock().unwrap().len(), 3);
        assert_eq!(first.claim(), NativeEffectAdmission::Issued);
        assert_eq!(second.claim(), NativeEffectAdmission::Issued);
        assert!(control.stop());
        assert_eq!(large.claim(), NativeEffectAdmission::Stopped);
    }

    #[derive(Debug)]
    struct HeldManualRename {
        command: RenameLayer,
        gate: Arc<Barrier>,
    }
    impl Command for HeldManualRename {
        fn label(&self) -> String {
            self.command.label()
        }
        fn changes(&self) -> carto_core::command::ChangeSet {
            self.command.changes()
        }
        fn apply(&mut self, project: &mut carto_core::Project) -> Result<(), CommandError> {
            self.command.apply(project)?;
            self.gate.wait();
            self.gate.wait();
            Ok(())
        }
        fn revert(&mut self, project: &mut carto_core::Project) -> Result<(), CommandError> {
            self.command.revert(project)
        }
    }

    #[test]
    fn manual_publication_and_native_claim_have_actual_revision_order_before_event_delivery() {
        let (mut session, _directory, layer) =
            crate::capabilities::conformance::session_with_layer();
        session.take_change_events();
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let native = request(&session);
        let issued_first = session
            .prepare_native_effect(&control, native.clone(), "before-manual")
            .unwrap();
        let manual_first = session
            .prepare_native_effect(&control, native, "after-manual")
            .unwrap();
        let revision = session.revision();
        let gate = Arc::new(Barrier::new(2));
        let worker = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                session
                    .history
                    .execute(
                        &mut session.project,
                        Box::new(HeldManualRename {
                            command: RenameLayer::new(layer.parse().unwrap(), "Manual green"),
                            gate,
                        }),
                    )
                    .unwrap();
                session
            })
        };
        gate.wait();
        // The manual value is applied, but its revision has not published.
        // No Engine/session lock is acquired by this actual opaque claim.
        assert_eq!(issued_first.claim(), NativeEffectAdmission::Issued);
        gate.wait();
        let mut session = worker.join().unwrap();
        assert_eq!(session.revision(), revision + 1);
        assert_eq!(
            manual_first.claim(),
            NativeEffectAdmission::StaleRevision {
                expected: revision,
                actual: revision + 1,
            }
        );
        assert!(
            matches!(session.validate_native_effect(&issued_first, "host.document.close"),
            Err(Outcome::StaleRevision { expected, actual }) if expected == revision && actual == revision + 1)
        );
        assert_eq!(session.project.layers[0].name, "Manual green");
        // Clock assertions happened before any queued change was delivered.
        assert_eq!(session.take_change_events().len(), 1);
    }

    #[test]
    fn stopped_replaced_and_repeated_native_proofs_never_issue_new_effects() {
        let mut session = Session::new("Native issuance");
        let document = session.document_id().to_string();
        let control = session.begin_agent_run(&document).unwrap();
        let native = request(&session);
        let proof = session
            .prepare_native_effect(&control, native.clone(), "close")
            .unwrap();
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        let replay = session
            .prepare_native_effect(&control, native.clone(), "close")
            .unwrap();
        assert_eq!(replay.claim(), NativeEffectAdmission::AlreadyIssued);
        assert!(
            session
                .validate_native_effect(&proof, "host.document.close")
                .is_ok()
        );
        assert!(matches!(
            session.validate_native_effect(&proof, "host.document.open"),
            Err(Outcome::Denied { .. })
        ));
        let stopped = session
            .prepare_native_effect(&control, native.clone(), "not-yet-issued")
            .unwrap();
        control.stop();
        assert_eq!(stopped.claim(), NativeEffectAdmission::Stopped);
        // Issued completion is still real even if Stop arrives afterward.
        assert!(
            session
                .validate_native_effect(&proof, "host.document.close")
                .is_ok()
        );

        let replacement_control = session.begin_agent_run(&document).unwrap();
        let replacement = session
            .prepare_native_effect(&replacement_control, native, "replacement")
            .unwrap();
        let project = session.project_json().unwrap();
        session.load_project_json(&project).unwrap();
        assert_eq!(session.document_id().to_string(), document);
        assert_eq!(replacement.claim(), NativeEffectAdmission::Replaced);
        assert!(matches!(
            session.validate_native_effect(&proof, "host.document.close"),
            Err(Outcome::Denied { .. })
        ));
    }

    #[test]
    fn commandless_publication_invalidates_prepared_native_state_without_inventing_a_revision() {
        let mut session = Session::new("Native context proof");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let proof = session
            .prepare_native_effect(&control, request(&session), "context")
            .unwrap();
        session
            .set_host_context(crate::HostContext {
                document_id: session.document_id().to_string(),
                revision: session.revision(),
                selected_layer_ids: vec![],
                selected_feature_ids: vec![],
                selected_label_ids: vec![],
                view_extent: crate::Bbox::new(0., 0., 1., 1.),
                canvas_size: (800, 600),
            })
            .unwrap();
        assert_eq!(session.revision(), 0);
        assert_eq!(
            proof.claim(),
            NativeEffectAdmission::StateChanged { revision: 0 }
        );
        assert!(session.take_change_events().is_empty());
    }

    #[test]
    fn omitted_native_revision_and_registry_wrapper_are_frozen_before_policy_and_proof() {
        let mut session = Session::new("Frozen native revision");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let original = InvokeRequest {
            idempotency_key: Some("run/omitted-native-revision".into()),
            ..InvokeRequest::new(
                "capability.registry.run",
                json!({"id":"host.document.close","arguments":{}}),
            )
        };
        let prepared = session.prepare_native_host_request_controlled(&control, original.clone());
        assert_eq!(prepared.request.operation_id, "host.document.close");
        assert_eq!(prepared.request.expected_revision, Some(0));
        let proof = session
            .prepare_native_effect(&control, original.clone(), "close")
            .unwrap();
        session.set_crs("EPSG:4326").unwrap();
        assert!(session.revision() > 0);
        assert!(matches!(
            proof.claim(),
            NativeEffectAdmission::StaleRevision { expected: 0, .. }
        ));
        assert!(
            matches!(session.prepare_native_effect(&control, original, "close"),
            Err(Outcome::Denied { ref reason_code, .. }) if reason_code == "host.native_effect_key_mismatch")
        );
        assert!(matches!(
            session.prepare_native_effect(&control, prepared.request, "close"),
            Err(Outcome::StaleRevision { expected: 0, .. })
        ));
    }
}
