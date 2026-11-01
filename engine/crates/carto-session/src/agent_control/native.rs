//! Controlled native preparation and opaque final issuance proofs. No AppKit,
//! filesystem publication or callback belongs in these admission methods.
use super::*;
use sha2::{Digest, Sha256};

#[cfg(test)]
mod owner_cancel_tests;

#[derive(Debug)]
pub(super) struct NativeOwnerCancellationSnapshot {
    registry: Arc<crate::JobRegistry>,
    document_id: carto_core::DocumentId,
    job_id: String,
    completed: std::sync::OnceLock<Outcome>,
    execution: Mutex<()>,
}

#[derive(Debug)]
pub(super) struct NativeSaveCheckpoint {
    job: Mutex<Option<crate::JobHandle>>,
    issued: Arc<AtomicBool>,
    binding: serde_json::Value,
    destination: std::path::PathBuf,
    completed: std::sync::OnceLock<Outcome>,
    pub(super) initial_package: bool,
}
impl NativeSaveCheckpoint {
    pub(super) fn mark_issued(&self) {
        self.issued.store(true, Ordering::Release);
    }
}
pub enum NativeSaveEffectPreparation {
    Prepared(AgentNativeEffectProof),
    Existing(Outcome),
}
impl AgentNativeEffectProof {
    /// Off MainActor and off Engine.session. Resolve one authenticated owner,
    /// then admit issuance against the original document/run/revision before
    /// sending cancellation to that exact target. No model-supplied owner facts.
    pub fn cancel_owner_job(&self) -> Outcome {
        let Some(snapshot) = &self.state.owner_cancel else {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.not_owner_cancellation".into(),
                scope: self.state.operation_id.clone(),
            };
        };
        // This private off-main callback is one-shot, including failed target
        // preparation. Reusing it cannot resolve a different owner after an
        // unknown transport result. Stop uses independent admission locks.
        let _execution = snapshot
            .execution
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(outcome) = snapshot.completed.get() {
            return outcome.clone();
        }
        let outcome = self.cancel_owner_job_once(snapshot);
        let _ = snapshot.completed.set(outcome.clone());
        outcome
    }

    fn cancel_owner_job_once(&self, snapshot: &NativeOwnerCancellationSnapshot) -> Outcome {
        if self.control.is_stopped() {
            return Outcome::Cancelled { job_id: None };
        }
        if self.control.epoch.invalidated.load(Ordering::Acquire) {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_changed".into(),
                scope: self.state.operation_id.clone(),
            };
        }
        let prepared = match snapshot
            .registry
            .prepare_owner_cancellation(snapshot.document_id, &snapshot.job_id)
        {
            Ok(prepared) => prepared,
            Err(error) => {
                return Outcome::Failed {
                    message: format!(
                        "Cancellation was not issued because its exact owner target could not be prepared: {error}"
                    ),
                };
            }
        };
        match self.claim() {
            NativeEffectAdmission::Issued => {}
            NativeEffectAdmission::Stopped => return Outcome::Cancelled { job_id: None },
            NativeEffectAdmission::StaleRevision { expected, actual } => {
                return Outcome::StaleRevision { expected, actual };
            }
            NativeEffectAdmission::Replaced | NativeEffectAdmission::StateChanged { .. } => {
                return Outcome::Denied {
                    diagnostic: None,
                    reason_code: "host.document_closed_or_changed".into(),
                    scope: self.state.operation_id.clone(),
                };
            }
            NativeEffectAdmission::AlreadyIssued => {
                return snapshot
                    .completed
                    .get()
                    .cloned()
                    .unwrap_or_else(|| Outcome::Denied {
                        diagnostic: None,
                        reason_code: "host.owner_cancellation_in_flight".into(),
                        scope: self.state.operation_id.clone(),
                    });
            }
        }
        match prepared.cancel() {
            Ok(receipt) => match serde_json::to_value(&receipt) {
                Ok(result) if receipt.state == crate::JobState::UnknownEffect => Outcome::Denied {
                    reason_code: "host.owner_cancellation_unacknowledged".into(),
                    scope: self.state.operation_id.clone(),
                    diagnostic: Some(format!(
                        "Cancellation was not acknowledged; the original effect remains unknown. Actual owner receipt: {result}. Inspect the original job; no effect was retried"
                    )),
                },
                Ok(result) => Outcome::Success {
                    revision: self.version.revision,
                    result,
                    summary: format!(
                        "Job cancellation observed: {}; physical completion {:?}; acknowledgement {}. Published output is not undone",
                        receipt.state.as_str(),
                        receipt.physical_completion,
                        receipt.acknowledged
                    ),
                },
                Err(error) => Outcome::Failed {
                    message: error.to_string(),
                },
            },
            Err(error) => Outcome::Failed {
                message: error.to_string(),
            },
        }
    }

    /// Actual callback reconciliation. Call off MainActor; no engine or commit
    /// mutex is held while journaling/delivering this real checkpoint outcome.
    pub fn finish_native_save(
        &self,
        result: Option<serde_json::Value>,
        diagnostic: Option<String>,
    ) -> Outcome {
        let Some(checkpoint) = self.state.checkpoint.get() else {
            return Outcome::Failed {
                message: "Native proof owns no save checkpoint".into(),
            };
        };
        let job = checkpoint
            .job
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(job) = job else {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.native_save_completion_consumed".into(),
                scope: self.state.operation_id.clone(),
            };
        };
        let issued = checkpoint.issued.load(Ordering::Acquire);
        let verified = result.as_ref().is_some_and(|result| {
            let document = result
                .get("document_id")
                .and_then(serde_json::Value::as_str);
            let written = result
                .get("written_revision")
                .and_then(serde_json::Value::as_str)
                .and_then(|v| v.parse::<u64>().ok());
            let ordinary = document == Some(self.control.document_id())
                && written == Some(self.version.revision);
            let fork = self.state.operation_id == "host.document.save_as"
                && document.is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
                && written == self.version.revision.checked_add(1);
            self.state.applied.load(Ordering::Acquire)
                && result.get("saved").and_then(serde_json::Value::as_bool) == Some(true)
                && result
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .map(std::path::Path::new)
                    == Some(checkpoint.destination.as_path())
                && (ordinary || fork)
        });
        job.record_native_callback(checkpoint.binding.clone(), result.clone());
        let outputs = vec![crate::JobOutput {
            path: checkpoint.destination.clone(),
            published: issued && verified,
        }];
        if let Some(result) = result.filter(|_| issued && verified) {
            let written = result
                .get("written_revision")
                .and_then(serde_json::Value::as_str)
                .and_then(|v| v.parse().ok())
                .expect("verified actual native revision");
            let outcome = Outcome::Success {
                revision: written,
                result,
                summary: "Native package callback confirmed the actual write".into(),
            };
            let value =
                serde_json::json!({"native_binding":checkpoint.binding,"native_outcome":outcome});
            let _ = checkpoint.completed.set(outcome.clone());
            let _ = job.finish(Ok(()), outputs, Some(value));
            outcome
        } else if issued {
            let message=diagnostic.unwrap_or_else(||"Issued native save has no verified successful callback; inspect its target before using another operation key".into());
            let outcome = Outcome::Failed {
                message: message.clone(),
            };
            let _ = checkpoint.completed.set(outcome.clone());
            job.finish_unknown(message, outputs, None);
            outcome
        } else {
            let _ = checkpoint
                .completed
                .set(Outcome::Cancelled { job_id: None });
            let _ = job.finish::<()>(
                Err(SessionError::Cancelled),
                Vec::new(),
                Some(serde_json::json!({"native_binding":checkpoint.binding})),
            );
            Outcome::Cancelled { job_id: None }
        }
    }
}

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
            applied: AtomicBool::new(false),
            checkpoint: std::sync::OnceLock::new(),
            owner_cancel: if prepared.request.operation_id == "job.owner.cancel" {
                let id = prepared
                    .request
                    .arguments
                    .get("job_id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        Outcome::problem("/job_id", "required", "An existing job UUID is required")
                    })?;
                let _: crate::JobId = id.parse().map_err(|_| {
                    Outcome::problem("/job_id", "format", "A valid job UUID is required")
                })?;
                Some(NativeOwnerCancellationSnapshot {
                    registry: self.jobs(),
                    document_id: self.document_id(),
                    job_id: id.to_owned(),
                    completed: std::sync::OnceLock::new(),
                    execution: Mutex::new(()),
                })
            } else {
                None
            },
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
                        diagnostic: None,
                        reason_code: "host.native_effect_key_mismatch".into(),
                        scope: prepared.request.operation_id,
                    });
                }
                existing.clone()
            } else {
                if effects.len() >= 512 {
                    return Err(Outcome::Denied {
                        diagnostic: None,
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
        let proof = AgentNativeEffectProof {
            control: control.clone(),
            state,
            clock,
            version,
        };
        if prepared.request.operation_id == "document.project.open_blank"
            && let Some(path) = prepared
                .request
                .arguments
                .get("package_path")
                .and_then(serde_json::Value::as_str)
        {
            self.prepare_native_initial_package_checkpoint(
                &proof,
                effect_key,
                std::path::Path::new(path),
            )?;
        }
        Ok(proof)
    }
    /// Native callback checkpoint. Both job publication and startup are run
    /// owned before observers, and happen off MainActor before final issuance.
    pub fn prepare_native_save_effect(
        &mut self,
        control: &AgentRunControl,
        request: InvokeRequest,
        effect_key: &str,
        destination: &std::path::Path,
    ) -> NativeSaveEffectPreparation {
        let denied = |message: &str| {
            NativeSaveEffectPreparation::Existing(Outcome::Denied {
                diagnostic: None,
                reason_code: message.into(),
                scope: request.operation_id.clone(),
            })
        };
        if !destination.is_absolute() || destination.as_os_str().len() > 4096 {
            return denied("host.invalid_native_save_destination");
        }
        if !matches!(
            request.operation_id.as_str(),
            "host.document.save"
                | "host.document.save_as"
                | "document.package.save"
                | "host.document.close"
        ) {
            return denied("host.native_save_scope");
        }
        if let Some(path) = request
            .arguments
            .get("path")
            .and_then(serde_json::Value::as_str)
            && std::path::Path::new(path) != destination
        {
            return denied("host.destination_mismatch");
        }
        let proof = match self.prepare_native_effect(control, request, effect_key) {
            Ok(proof) => proof,
            Err(outcome) => return NativeSaveEffectPreparation::Existing(outcome),
        };
        let binding = serde_json::json!({"document_id":control.document_id,"revision":proof.version.revision,"request":serde_json::from_str::<serde_json::Value>(&proof.state.request).expect("normalized native request"),"destination":destination});
        if let Some(checkpoint) = proof.state.checkpoint.get() {
            return if checkpoint.binding == binding {
                if let Some(outcome) = checkpoint.completed.get() {
                    NativeSaveEffectPreparation::Existing(outcome.clone())
                } else if proof.state.issued.load(Ordering::Acquire) {
                    NativeSaveEffectPreparation::Existing(Outcome::Failed{message:"Native save checkpoint is already issued; await/inspect its actual callback before any new operation".into()})
                } else {
                    NativeSaveEffectPreparation::Prepared(proof)
                }
            } else {
                NativeSaveEffectPreparation::Existing(Outcome::Denied {
                    diagnostic: None,
                    reason_code: "host.native_checkpoint_binding_mismatch".into(),
                    scope: proof.state.operation_id.clone(),
                })
            };
        }
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let normalized: serde_json::Value =
            serde_json::from_str(&proof.state.request).expect("normalized native request");
        let operation_key = normalized
            .get("idempotency_key")
            .and_then(serde_json::Value::as_str)
            .expect("keyed native request");
        hash.update(operation_key.len().to_le_bytes());
        hash.update(operation_key);
        hash.update(effect_key.len().to_le_bytes());
        hash.update(effect_key);
        let key = format!("native-save:{:x}", hash.finalize());
        let operation = match proof.state.operation_id.as_str() {
            "host.document.save" => "host.document.save",
            "host.document.save_as" => "host.document.save_as",
            "host.document.close" => "host.document.close",
            _ => "document.package.save",
        };
        let request = crate::JobRequest {
            idempotency_key: Some(key),
            label: Some("Native package save".into()),
        };
        let ticket = self.jobs.register_for_agent(
            crate::JobSpec::export_to(operation, destination, request).run_inline(),
            control,
        );
        let job = match ticket {
            Ok(crate::JobTicket::New(job)) => job,
            Ok(crate::JobTicket::Existing(record)) => {
                if record
                    .result
                    .as_ref()
                    .and_then(|value| value.get("native_binding"))
                    != Some(&binding)
                {
                    return NativeSaveEffectPreparation::Existing(Outcome::Denied {
                        diagnostic: None,
                        reason_code: "host.native_checkpoint_binding_mismatch".into(),
                        scope: operation.into(),
                    });
                }
                if record.state == crate::JobState::Completed
                    && let Some(value) = record
                        .result
                        .as_ref()
                        .and_then(|value| value.get("native_outcome"))
                    && let Ok(outcome) = serde_json::from_value(value.clone())
                {
                    return NativeSaveEffectPreparation::Existing(outcome);
                }
                return NativeSaveEffectPreparation::Existing(Outcome::Failed {
                    message: format!(
                        "Native save job {} already {}; inspect its recorded outcome before any new operation: {}",
                        record.id.as_str(),
                        record.state.as_str(),
                        record
                            .diagnostic
                            .as_deref()
                            .unwrap_or("no verified terminal callback")
                    ),
                });
            }
            Err(error) => {
                return NativeSaveEffectPreparation::Existing(Outcome::Failed {
                    message: error.to_string(),
                });
            }
        };
        if let Err(error) = job.start() {
            return NativeSaveEffectPreparation::Existing(Outcome::Failed {
                message: error.to_string(),
            });
        }
        job.record_native_prepared(
            vec![crate::JobOutput {
                path: destination.to_path_buf(),
                published: false,
            }],
            binding.clone(),
        );
        let checkpoint = Arc::new(NativeSaveCheckpoint {
            issued: job.external_issued_flag(),
            job: Mutex::new(Some(job)),
            binding,
            destination: destination.to_path_buf(),
            completed: std::sync::OnceLock::new(),
            initial_package: false,
        });
        let _ = proof.state.checkpoint.set(checkpoint);
        NativeSaveEffectPreparation::Prepared(proof)
    }

    fn prepare_native_initial_package_checkpoint(
        &mut self,
        proof: &AgentNativeEffectProof,
        effect_key: &str,
        destination: &std::path::Path,
    ) -> Result<(), Outcome> {
        if let Some(checkpoint) = proof.state.checkpoint.get() {
            if checkpoint.initial_package && checkpoint.destination == destination {
                return Ok(());
            }
            return Err(Outcome::Denied {
                diagnostic: None,
                reason_code: "host.native_checkpoint_binding_mismatch".into(),
                scope: proof.state.operation_id.clone(),
            });
        }
        let normalized: serde_json::Value =
            serde_json::from_str(&proof.state.request).expect("normalized native request");
        let key = normalized
            .get("idempotency_key")
            .and_then(serde_json::Value::as_str)
            .expect("keyed native request");
        let mut hash = Sha256::new();
        hash.update(key.len().to_le_bytes());
        hash.update(key);
        hash.update(effect_key.len().to_le_bytes());
        hash.update(effect_key);
        let binding = serde_json::json!({"document_id":proof.control.document_id,"revision":proof.version.revision,"request":normalized,"destination":destination});
        let request = crate::JobRequest {
            idempotency_key: Some(format!("native-initial-package:{:x}", hash.finalize())),
            label: Some("Initial native package output".into()),
        };
        let job = match self.jobs.register_for_agent(
            crate::JobSpec::export_to("document.project.open_blank", destination, request)
                .run_inline(),
            &proof.control,
        ) {
            Ok(crate::JobTicket::New(job)) => job,
            Ok(crate::JobTicket::Existing(record)) => {
                if record
                    .result
                    .as_ref()
                    .and_then(|value| value.get("native_binding"))
                    != Some(&binding)
                {
                    return Err(Outcome::Denied {
                        diagnostic: None,
                        reason_code: "host.native_checkpoint_binding_mismatch".into(),
                        scope: proof.state.operation_id.clone(),
                    });
                }
                return Err(Outcome::Failed {
                    message: format!(
                        "Initial package job {} is already {}; inspect its original output and recorded result before using a new operation key",
                        record.id.as_str(),
                        record.state.as_str()
                    ),
                });
            }
            Err(error) => {
                return Err(Outcome::Failed {
                    message: error.to_string(),
                });
            }
        };
        job.start().map_err(|error| Outcome::Failed {
            message: error.to_string(),
        })?;
        job.record_native_prepared(
            vec![crate::JobOutput {
                path: destination.to_path_buf(),
                published: false,
            }],
            binding.clone(),
        );
        let checkpoint = Arc::new(NativeSaveCheckpoint {
            issued: job.external_issued_flag(),
            job: Mutex::new(Some(job)),
            binding,
            destination: destination.to_path_buf(),
            completed: std::sync::OnceLock::new(),
            initial_package: true,
        });
        let _ = proof.state.checkpoint.set(checkpoint);
        Ok(())
    }

    pub(crate) fn initial_package_checkpoint_job_id(&self) -> Option<String> {
        let checkpoint = self
            .active_native_document_effect
            .as_ref()?
            .state
            .checkpoint
            .get()?;
        if !checkpoint.initial_package {
            return None;
        }
        checkpoint
            .job
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|job| job.id().to_string())
    }

    /// The already-admitted native effect owns its staged file checkpoint. Close
    /// and newer manual state still win until the final owned issuance mark.
    pub(crate) fn write_native_initial_package(
        &mut self,
        replacement: &mut Session,
        destination: &std::path::Path,
    ) -> Result<bool, SessionError> {
        let Some(proof) = self.active_native_document_effect.clone() else {
            return Ok(false);
        };
        let Some(checkpoint) = proof
            .state
            .checkpoint
            .get()
            .filter(|checkpoint| checkpoint.initial_package)
            .cloned()
        else {
            return Ok(false);
        };
        if checkpoint.destination != destination {
            return Err(SessionError::Other(
                "Initial package destination differs from its exact checkpoint".into(),
            ));
        }
        let job = checkpoint
            .job
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .ok_or_else(|| {
                SessionError::Other("Initial package checkpoint already consumed".into())
            })?;
        let prepared = (|| {
            let contents = replacement
                .complete_package_write(replacement.snapshot_package_write()?.prepare()?)?;
            let stage = crate::publication::PublicationStage::new(destination)?;
            let original = destination.exists().then_some(destination);
            let manifest = contents.write_contents(stage.candidate(), original)?;
            Ok::<_, SessionError>((contents, stage, manifest))
        })();
        let (contents, mut stage, manifest) = match prepared {
            Ok(value) => value,
            Err(error) => {
                return job.finish::<bool>(
                    Err(error),
                    vec![],
                    Some(serde_json::json!({"native_binding":checkpoint.binding})),
                );
            }
        };
        #[cfg(test)]
        if let Some(gate) = self.native_initial_package_before_issuance.take() {
            gate.wait();
            gate.wait();
        }
        let publication = proof.control.epoch.publication();
        if let Err(refusal) = self.probe_native_effect(&proof, proof.operation_id()) {
            drop(publication);
            return job.finish::<bool>(
                Err(SessionError::Other(
                    refusal.outcome(proof.operation_id()).to_json(),
                )),
                vec![],
                Some(serde_json::json!({"native_binding":checkpoint.binding})),
            );
        }
        stage.mark_issued();
        job.mark_external_issued();
        drop(publication);
        job.record_external_issued(stage.outputs(), Some(stage.recovery_directory()));
        match stage.publish() {
            Ok(()) => {
                replacement.record_package_write(&contents, stage.destination().to_path_buf());
                let outcome = Outcome::Success { revision:contents.project().revision, result:serde_json::json!({"manifest":manifest,"document_id":contents.project().document_id,"written_revision":contents.project().revision,"path":stage.destination(),"rollback_scope":"document-only"}), summary:"Initial package output published; final document replacement remains separately validated".into() };
                let _ = checkpoint.completed.set(outcome.clone());
                job.finish(Ok(true),stage.outputs(),Some(serde_json::json!({"native_binding":checkpoint.binding,"native_outcome":outcome})))
            }
            Err(failure) if failure.published => {
                let message = format!(
                    "Initial native package has an unknown external effect: {}; inspect outputs/recovery before another operation key",
                    failure.error
                );
                job.finish_unknown(message.clone(), stage.outputs(), failure.recovery_directory);
                Err(SessionError::Other(message))
            }
            Err(failure) => job.finish::<bool>(
                Err(failure.error),
                stage.outputs(),
                Some(serde_json::json!({"native_binding":checkpoint.binding})),
            ),
        }
    }

    /// Apply only the exact issued native document effect. This is host-only;
    /// a model cannot mint a proof or select an arbitrary replacement request.
    /// The real handler remains shared with CLI/registry dispatch. Actual native
    /// issuance already owns its authority, even if Stop follows that checkpoint.
    pub fn apply_native_document_effect(
        &mut self,
        proof: &AgentNativeEffectProof,
        revert_path: Option<&str>,
    ) -> Outcome {
        let outcome = self.apply_native_document_effect_inner(proof, revert_path);
        // Busy/stale/closed preflight can fail before taking the prepared file
        // owner. Its absence is proven: no publication issuance mark occurred.
        if let Some(checkpoint) = proof
            .state
            .checkpoint
            .get()
            .filter(|checkpoint| checkpoint.initial_package)
            && !checkpoint.issued.load(Ordering::Acquire)
        {
            let job = checkpoint
                .job
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(job) = job {
                let _=job.finish::<()>(Err(SessionError::Other(outcome.to_json())),vec![],Some(serde_json::json!({"native_binding":checkpoint.binding,"native_outcome":outcome})));
            }
        }
        outcome
    }
    fn apply_native_document_effect_inner(
        &mut self,
        proof: &AgentNativeEffectProof,
        revert_path: Option<&str>,
    ) -> Outcome {
        let scope = proof.state.operation_id.as_str();
        if let Err(outcome) = self.validate_native_effect(proof, scope) {
            return outcome;
        }
        let mut request = match InvokeRequest::from_request_json(&proof.state.request) {
            Ok(request) => request,
            Err(outcome) => return outcome,
        };
        match scope {
            "document.package.open" | "document.project.open_blank" if revert_path.is_none() => (),
            "host.document.revert" => {
                let Some(path) = revert_path
                    .filter(|path| self.package_dir() == Some(std::path::Path::new(path)))
                else {
                    return Outcome::Denied {
                        diagnostic: None,
                        reason_code: "host.saved_package_mismatch".into(),
                        scope: scope.into(),
                    };
                };
                request.operation_id = "document.package.open".into();
                request.arguments = serde_json::json!({"path":path});
            }
            _ => {
                return Outcome::Denied {
                    diagnostic: None,
                    reason_code: "host.native_document_effect_scope".into(),
                    scope: scope.into(),
                };
            }
        }
        let (row, mut arguments) = match crate::invoke::resolve(
            &request,
            crate::capabilities::registry::Registry::PRODUCTION,
        ) {
            Ok(value) => value,
            Err(outcome) => return outcome,
        };
        if proof
            .state
            .applied
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.native_effect_already_applied".into(),
                scope: scope.into(),
            };
        }
        arguments.set_idempotency_key(request.idempotency_key.clone());
        let Some(handler) = crate::capabilities::registry::handler(row.id) else {
            return Outcome::Failed {
                message: "Native document handler is unavailable".into(),
            };
        };
        // No policy remint: the proof retains the exact schema/policy-normalized
        // request that the native user admitted. No ambient approval is created.
        let previous = self.active_native_document_effect.replace(proof.clone());
        let result = handler(self, &mut arguments);
        self.active_native_document_effect = previous;
        match result {
            Ok(crate::capabilities::registry::Reply::Outcome(outcome)) => outcome,
            Ok(crate::capabilities::registry::Reply::Transport(transport)) => {
                transport.into_outcome()
            }
            Ok(crate::capabilities::registry::Reply::Value { result, summary }) => {
                Outcome::Success {
                    revision: self.revision(),
                    result,
                    summary,
                }
            }
            Err(error) => crate::invoke::outcome_of_error(row, &request.arguments, error),
        }
    }

    pub fn snapshot_package_write_for_native_effect(
        &self,
        proof: &AgentNativeEffectProof,
    ) -> Result<crate::PackageWriteSnapshot, SessionError> {
        let scope = proof.state.operation_id.as_str();
        if !matches!(
            scope,
            "host.document.save"
                | "host.document.save_as"
                | "document.package.save"
                | "host.document.close"
        ) {
            return Err(SessionError::Other(
                "Native proof does not own a package write".into(),
            ));
        }
        self.validate_native_effect(proof, scope)
            .map_err(|outcome| SessionError::Other(outcome.to_json()))?;
        let snapshot = self.snapshot_package_write()?;
        let publication = proof.control.epoch.publication();
        if let Err(refusal) = self.probe_native_effect(proof, scope) {
            drop(publication);
            return Err(SessionError::Other(refusal.outcome(scope).to_json()));
        }
        let consumed = proof
            .state
            .applied
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err();
        drop(publication);
        if consumed {
            return Err(SessionError::Other(
                "Native issued writer proof was already consumed".into(),
            ));
        }
        Ok(snapshot)
    }

    pub fn set_native_host_context_for_effect(
        &mut self,
        proof: &AgentNativeEffectProof,
        context: crate::HostContext,
    ) -> Outcome {
        if let Err(outcome) = self.validate_native_effect(proof, "host.selection.set") {
            return outcome;
        }
        if context.document_id != self.document_id().to_string()
            || context.revision != proof.version.revision
        {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.native_context_binding_mismatch".into(),
                scope: "host.selection.set".into(),
            };
        }
        let prepared = match self.prepare_host_context(context) {
            Ok(prepared) => prepared,
            Err(error) => {
                return Outcome::Failed {
                    message: error.to_string(),
                };
            }
        };
        #[cfg(test)]
        if let Some(gate) = self.native_context_before_publication.take() {
            gate.wait();
            gate.wait();
        }
        let publication = proof.control.epoch.publication();
        if let Err(refusal) = self.probe_native_effect(proof, "host.selection.set") {
            drop(publication);
            return refusal.outcome("host.selection.set");
        }
        if proof
            .state
            .applied
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            drop(publication);
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.native_effect_already_applied".into(),
                scope: "host.selection.set".into(),
            };
        }
        let displaced = std::mem::replace(&mut self.context, prepared);
        self.history.revision_clock().publish(self.revision());
        drop(publication);
        drop(displaced);
        self.invoke_for_document(
            &self.document_id().to_string(),
            InvokeRequest {
                expected_revision: Some(proof.version.revision),
                ..InvokeRequest::new("host.selection.get", serde_json::json!({}))
            },
        )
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
                selected_art_ids: Vec::new(),
                active_page_id: None,
                selected_text_range: None,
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
    fn blank_proof(
        session: &mut Session,
        control: &AgentRunControl,
        key: &str,
    ) -> AgentNativeEffectProof {
        let mut request = InvokeRequest {
            expected_revision: Some(session.revision()),
            idempotency_key: Some(key.into()),
            ..InvokeRequest::new(
                "document.project.open_blank",
                json!({"name":"Native replacement"}),
            )
        };
        let prepared = session.prepare_native_host_request_controlled(control, request.clone());
        if let Outcome::NeedsApproval { approval_id, .. } = prepared.outcome {
            session.grant_agent_approval(control, &approval_id).unwrap();
            request.approval_id = Some(approval_id);
        }
        session
            .prepare_native_effect(control, request, "replace")
            .unwrap()
    }
    #[test]
    fn issued_native_replacement_revalidates_manual_edits_and_same_uuid_incarnation() {
        let mut session = Session::new("Keep manual work");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let proof = blank_proof(&mut session, &control, "manual-before-replace");
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        session.set_crs("EPSG:4326").unwrap();
        let before = session.project_json().unwrap();
        assert!(matches!(
            session.apply_native_document_effect(&proof, None),
            Outcome::StaleRevision { .. }
        ));
        assert_eq!(session.project_json().unwrap(), before);
        let proof = blank_proof(&mut session, &control, "same-uuid-replace");
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        session.load_project_json(&before).unwrap();
        let replaced = session.project_json().unwrap();
        assert!(
            matches!(session.apply_native_document_effect(&proof,None),Outcome::Denied{ref reason_code,..} if reason_code=="host.document_closed_or_replaced")
        );
        assert_eq!(session.project_json().unwrap(), replaced);
    }
    #[test]
    fn issued_native_replacement_is_authoritative_after_stop_but_never_applies_twice() {
        let mut session = Session::new("Original");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let proof = blank_proof(&mut session, &control, "issued-then-stop");
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        control.stop();
        assert!(matches!(
            session.apply_native_document_effect(&proof, None),
            Outcome::Success { .. }
        ));
        assert_eq!(session.document_info().name, "Native replacement");
        assert!(matches!(
            session.apply_native_document_effect(&proof, None),
            Outcome::Denied { .. }
        ));
    }
    #[test]
    fn failed_native_document_apply_consumes_its_issued_proof() {
        let mut session = Session::new("No retry");
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing.bcarto");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let mut request = InvokeRequest {
            expected_revision: Some(session.revision()),
            idempotency_key: Some("failed-native-open".into()),
            ..InvokeRequest::new("document.package.open", json!({"path":missing}))
        };
        let prepared = session.prepare_native_host_request_controlled(&control, request.clone());
        if let Outcome::NeedsApproval { approval_id, .. } = prepared.outcome {
            session
                .grant_agent_approval(&control, &approval_id)
                .unwrap();
            request.approval_id = Some(approval_id);
        }
        let proof = session
            .prepare_native_effect(&control, request, "open")
            .unwrap();
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        assert!(matches!(
            session.apply_native_document_effect(&proof, None),
            Outcome::Failed { .. }
        ));
        assert!(
            matches!(session.apply_native_document_effect(&proof,None),Outcome::Denied{ref reason_code,..} if reason_code=="host.native_effect_already_applied")
        );
        assert_eq!(session.document_info().name, "No retry");
    }
    #[test]
    fn actual_document_close_invalidates_late_replacement_and_writer_but_retained_output_survives()
    {
        let mut session = Session::new("Close native owner");
        let directory = tempfile::tempdir().unwrap();
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let replacement = blank_proof(&mut session, &control, "close-replacement");
        let revision = session.revision();
        let request = |key: &str| InvokeRequest {
            expected_revision: Some(revision),
            idempotency_key: Some(key.into()),
            ..InvokeRequest::new("host.document.save", json!({}))
        };
        let retained = session
            .prepare_native_effect(&control, request("retained-writer"), "save")
            .unwrap();
        let late = session
            .prepare_native_effect(&control, request("late-writer"), "save")
            .unwrap();
        assert_eq!(replacement.claim(), NativeEffectAdmission::Issued);
        assert_eq!(retained.claim(), NativeEffectAdmission::Issued);
        assert_eq!(late.claim(), NativeEffectAdmission::Issued);
        let contents = session
            .complete_package_write(
                session
                    .snapshot_package_write_for_native_effect(&retained)
                    .unwrap()
                    .prepare()
                    .unwrap(),
            )
            .unwrap();
        control.invalidate_document();
        assert!(matches!(
            session.apply_native_document_effect(&replacement, None),
            Outcome::Denied { .. }
        ));
        assert!(
            session
                .snapshot_package_write_for_native_effect(&late)
                .is_err()
        );
        let output = directory.path().join("already-owned.bcarto");
        contents.write_contents(&output, None).unwrap();
        assert_eq!(
            Session::open_package(&output).unwrap().document_info().name,
            "Close native owner"
        );
        assert_eq!(session.document_info().name, "Close native owner");
    }
    fn save_request(session: &Session, key: &str) -> InvokeRequest {
        InvokeRequest {
            expected_revision: Some(session.revision()),
            idempotency_key: Some(key.into()),
            ..InvokeRequest::new("host.document.save", json!({}))
        }
    }
    #[test]
    fn native_save_checkpoint_preserves_actual_callback_after_stop_and_replays_exact_binding() {
        let mut session = Session::new("Native checkpoint");
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("saved.bcarto");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let request = save_request(&session, "native-key");
        let NativeSaveEffectPreparation::Prepared(proof) =
            session.prepare_native_save_effect(&control, request.clone(), "save", &output)
        else {
            panic!()
        };
        assert_eq!(session.jobs.list().len(), 1);
        assert_eq!(session.jobs.list()[0].state, crate::JobState::Running);
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        control.stop();
        let contents = session
            .complete_package_write(
                session
                    .snapshot_package_write_for_native_effect(&proof)
                    .unwrap()
                    .prepare()
                    .unwrap(),
            )
            .unwrap();
        contents.write_contents(&output, None).unwrap();
        let actual = json!({"saved":true,"path":output,"document_id":contents.project().document_id,"written_revision":contents.project().revision.to_string()});
        assert!(
            matches!(proof.finish_native_save(Some(actual.clone()),None),Outcome::Success{result,..} if result==actual)
        );
        assert_eq!(session.jobs.list()[0].state, crate::JobState::Completed);
        let next = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        assert!(
            matches!(session.prepare_native_save_effect(&next,request.clone(),"save",&output),NativeSaveEffectPreparation::Existing(Outcome::Success{result,..}) if result==actual)
        );
        assert!(
            matches!(session.prepare_native_save_effect(&next,request,"save",&directory.path().join("other.bcarto")),NativeSaveEffectPreparation::Existing(Outcome::Denied{ref reason_code,..}) if reason_code=="host.native_checkpoint_binding_mismatch")
        );
        assert_eq!(session.jobs.list().len(), 1);
    }
    #[test]
    fn native_save_actual_callback_after_registry_close_reaches_original_observer_and_journal() {
        #[derive(Default)]
        struct Observer(Mutex<Vec<crate::JobEvent>>);
        impl crate::JobObserver for Observer {
            fn job_event(&self, event: &crate::JobEvent) {
                self.0.lock().unwrap().push(event.clone());
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("actual.bcarto");
        let mut session = Session::new("Actual closed save");
        let project = session.project_json().unwrap();
        session.set_job_journal_directory(Some(directory.path().join("journal")));
        let original_observer = Arc::new(Observer::default());
        session.set_job_observer(Some(original_observer.clone()));
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let request = save_request(&session, "actual-closed-save");
        let NativeSaveEffectPreparation::Prepared(proof) =
            session.prepare_native_save_effect(&control, request, "save", &output)
        else {
            panic!("prepared actual save")
        };
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        let prepared = session
            .snapshot_package_write_for_native_effect(&proof)
            .unwrap()
            .prepare()
            .unwrap();
        let contents = session.complete_package_write(prepared).unwrap();
        let registry = session.jobs();
        let id = registry.list()[0].id.to_string();
        registry.close();
        let replacement = Session::new("Independent replacement");
        let replacement_observer = Arc::new(Observer::default());
        replacement.set_job_observer(Some(replacement_observer.clone()));
        assert_eq!(
            registry.record(&id).unwrap().state,
            crate::JobState::UnknownEffect
        );
        contents.write_contents(&output, None).unwrap();
        let actual = json!({"saved":true,"path":output,"document_id":contents.project().document_id,"written_revision":contents.project().revision.to_string()});
        assert!(
            matches!(proof.finish_native_save(Some(actual.clone()),None),Outcome::Success{result,..} if result == actual)
        );
        assert_eq!(
            registry.record(&id).unwrap().state,
            crate::JobState::Completed
        );
        assert!(
            original_observer
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|event| event.job.id.as_str() == id
                    && event.job.state == crate::JobState::Completed)
        );
        assert!(replacement_observer.0.lock().unwrap().is_empty());
        assert!(
            registry
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
        drop(session);
        let mut reopened = Session::new("Read durable callback");
        reopened.load_project_json(&project).unwrap();
        reopened.set_job_journal_directory(Some(directory.path().join("journal")));
        let current = reopened
            .begin_agent_run(&reopened.document_id().to_string())
            .unwrap();
        assert!(
            matches!(reopened.prepare_native_save_effect(&current,save_request(&reopened,"actual-closed-save"),"save",&output),NativeSaveEffectPreparation::Existing(Outcome::Success{result,..}) if result == actual)
        );
    }

    #[test]
    fn initial_native_package_close_before_issuance_keeps_old_document_and_no_public_file() {
        let mut session = Session::new("Keep original");
        let before = session.project_json().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("never.bcarto");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let mut request = InvokeRequest {
            expected_revision: Some(session.revision()),
            idempotency_key: Some("closed-initial-package".into()),
            ..InvokeRequest::new(
                "document.project.open_blank",
                json!({"name":"Candidate","package_path":destination}),
            )
        };
        let prepared = session.prepare_native_host_request_controlled(&control, request.clone());
        if let Outcome::NeedsApproval { approval_id, .. } = prepared.outcome {
            session
                .grant_agent_approval(&control, &approval_id)
                .unwrap();
            request.approval_id = Some(approval_id);
        }
        let proof = session
            .prepare_native_effect(&control, request, "primary")
            .unwrap();
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        let registry = session.jobs();
        let gate = Arc::new(Barrier::new(2));
        session.native_initial_package_before_issuance = Some(gate.clone());
        let worker = std::thread::spawn(move || {
            let outcome = session.apply_native_document_effect(&proof, None);
            (session, outcome)
        });
        gate.wait();
        control.invalidate_document();
        gate.wait();
        let (session, outcome) = worker.join().unwrap();
        assert!(matches!(
            outcome,
            Outcome::Failed { .. } | Outcome::Denied { .. }
        ));
        assert_eq!(session.project_json().unwrap(), before);
        assert!(!destination.exists());
        let record = &registry.list()[0];
        assert!(!record.outputs.iter().any(|output| output.published));
        assert!(
            registry
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
    }

    #[test]
    fn initial_native_package_is_known_when_close_wins_only_final_document_replacement() {
        let mut session = Session::new("Keep original after actual output");
        let before = session.project_json().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("actual.bcarto");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let mut request = InvokeRequest {
            expected_revision: Some(session.revision()),
            idempotency_key: Some("known-initial-package".into()),
            ..InvokeRequest::new(
                "document.project.open_blank",
                json!({"name":"Actual candidate","package_path":destination}),
            )
        };
        let prepared = session.prepare_native_host_request_controlled(&control, request.clone());
        if let Outcome::NeedsApproval { approval_id, .. } = prepared.outcome {
            session
                .grant_agent_approval(&control, &approval_id)
                .unwrap();
            request.approval_id = Some(approval_id);
        }
        let proof = session
            .prepare_native_effect(&control, request, "primary")
            .unwrap();
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        control.stop(); // This original native action and its file owner already issued.
        let registry = session.jobs();
        let gate = Arc::new(Barrier::new(2));
        session.native_replacement_before_publication = Some(gate.clone());
        let worker = std::thread::spawn(move || {
            let outcome = session.apply_native_document_effect(&proof, None);
            (session, outcome)
        });
        gate.wait();
        control.invalidate_document();
        gate.wait();
        let (session, outcome) = worker.join().unwrap();
        assert!(matches!(
            outcome,
            Outcome::Failed { .. } | Outcome::Denied { .. }
        ));
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(
            Session::open_package(&destination)
                .unwrap()
                .document_info()
                .name,
            "Actual candidate"
        );
        let record = &registry.list()[0];
        assert_eq!(record.state, crate::JobState::Completed);
        assert!(record.outputs[0].published);
        assert!(
            record
                .result
                .as_ref()
                .unwrap()
                .get("native_binding")
                .is_some()
        );
        assert!(
            registry
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
    }

    #[test]
    fn native_save_unknown_checkpoint_survives_restart_and_never_mints_another_effect() {
        let directory = tempfile::tempdir().unwrap();
        let journal = directory.path().join("journal");
        let output = directory.path().join("unknown.bcarto");
        let mut session = Session::new("Persisted native unknown");
        session.set_job_journal_directory(Some(journal.clone()));
        let request = save_request(&session, "unknown-native-key");
        let saved = session.project_json().unwrap();
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let NativeSaveEffectPreparation::Prepared(proof) =
            session.prepare_native_save_effect(&control, request.clone(), "save", &output)
        else {
            panic!()
        };
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        assert!(matches!(
            proof.finish_native_save(
                None,
                Some("Actual callback could not prove publication".into())
            ),
            Outcome::Failed { .. }
        ));
        assert_eq!(session.jobs.list()[0].state, crate::JobState::UnknownEffect);
        drop(proof);
        drop(control);
        drop(session);
        let mut reopened = Session::new("Reopen actual identity");
        reopened.load_project_json(&saved).unwrap();
        reopened.set_job_journal_directory(Some(journal));
        let control = reopened
            .begin_agent_run(&reopened.document_id().to_string())
            .unwrap();
        assert!(
            matches!(reopened.prepare_native_save_effect(&control,request,"save",&output),NativeSaveEffectPreparation::Existing(Outcome::Failed{ref message}) if message.contains("unknown_effect"))
        );
        assert!(!output.exists());
        assert_eq!(reopened.jobs.list().len(), 1);
        assert_eq!(
            reopened.jobs.list()[0].state,
            crate::JobState::UnknownEffect
        );
    }
    #[test]
    fn native_checkpoint_before_issue_cancel_is_clean_and_stop_never_waits_for_callback_io() {
        let mut session = Session::new("No native issuance");
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("cancelled.bcarto");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let request = save_request(&session, "cancel-native");
        let NativeSaveEffectPreparation::Prepared(proof) =
            session.prepare_native_save_effect(&control, request, "save", &output)
        else {
            panic!()
        };
        // Even if another thread holds callback reconciliation metadata, claim
        // and immediate Stop use only the control/clock/atomic ownership flags.
        let checkpoint = proof.state.checkpoint.get().unwrap();
        let held = checkpoint.job.lock().unwrap();
        control.stop();
        assert_eq!(proof.claim(), NativeEffectAdmission::Stopped);
        drop(held);
        assert!(matches!(
            proof.finish_native_save(None, None),
            Outcome::Cancelled { .. }
        ));
        assert_eq!(session.jobs.list()[0].state, crate::JobState::Cancelled);
        assert!(!output.exists());
    }
    #[test]
    fn native_close_acknowledgement_does_not_wait_for_entered_session_replacement_work() {
        let mut session = Session::new("Keep closed target");
        let before = session.project_json().unwrap();
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let proof = blank_proof(&mut session, &control, "close-held-worker");
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        let gate = Arc::new(Barrier::new(2));
        session.native_replacement_before_publication = Some(gate.clone());
        let worker = std::thread::spawn(move || {
            let outcome = session.apply_native_document_effect(&proof, None);
            (session, outcome)
        });
        gate.wait();
        let (ack, sent) = std::sync::mpsc::channel();
        let closer = std::thread::spawn(move || {
            control.invalidate_document();
            ack.send(()).unwrap();
        });
        sent.recv_timeout(std::time::Duration::from_secs(2))
            .expect("Close must not wait for entered Session I/O/preparation");
        gate.wait();
        closer.join().unwrap();
        let (session, outcome) = worker.join().unwrap();
        assert!(
            matches!(outcome,Outcome::Failed{ref message} if message.contains("host.document_closed_or_replaced"))
        );
        assert_eq!(session.project_json().unwrap(), before);
    }
    #[test]
    fn old_close_owner_cannot_invalidate_a_reopened_equal_uuid_epoch() {
        let mut session = Session::new("Equal UUID reopen");
        let old = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let json = session.project_json().unwrap();
        session.load_project_json(&json).unwrap();
        let current = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let proof = session
            .prepare_native_effect(&current, request(&session), "current-close")
            .unwrap();
        old.invalidate_document();
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        assert!(!current.is_stopped());
        assert!(
            session
                .validate_native_effect(&proof, "host.document.close")
                .is_ok()
        );
    }
    #[test]
    fn native_context_preparation_cannot_publish_after_captured_close() {
        let mut session = Session::new("No closed selection");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let native = InvokeRequest {
            expected_revision: Some(session.revision()),
            idempotency_key: Some("closed-selection".into()),
            ..InvokeRequest::new("host.selection.set", json!({"layer_ids":[]}))
        };
        let proof = session
            .prepare_native_effect(&control, native, "selection")
            .unwrap();
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        let context = crate::HostContext {
            document_id: session.document_id().to_string(),
            revision: session.revision(),
            selected_layer_ids: vec![],
            selected_feature_ids: vec![],
            selected_label_ids: vec![],
            selected_art_ids: Vec::new(),
            active_page_id: None,
            selected_text_range: None,
            view_extent: crate::Bbox::new(0., 0., 1., 1.),
            canvas_size: (800, 600),
        };
        let gate = Arc::new(Barrier::new(2));
        session.native_context_before_publication = Some(gate.clone());
        let worker = std::thread::spawn(move || {
            let outcome = session.set_native_host_context_for_effect(&proof, context);
            (session, outcome)
        });
        gate.wait();
        control.invalidate_document();
        gate.wait();
        let (mut session, outcome) = worker.join().unwrap();
        assert!(
            matches!(outcome,Outcome::Denied{ref reason_code,..} if reason_code=="host.document_closed_or_replaced")
        );
        assert!(session.host_context().is_none());
        assert!(session.take_change_events().is_empty());
    }
    #[test]
    fn issued_selection_cannot_overwrite_newer_manual_context_at_the_same_revision() {
        let mut session = Session::new("Preserve newer selection");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let revision = session.revision();
        let proof = session
            .prepare_native_effect(
                &control,
                InvokeRequest {
                    expected_revision: Some(revision),
                    idempotency_key: Some("old-selection".into()),
                    ..InvokeRequest::new("host.selection.set", json!({"layer_ids":[]}))
                },
                "selection",
            )
            .unwrap();
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        let older = crate::HostContext {
            document_id: session.document_id().to_string(),
            revision,
            selected_layer_ids: vec![],
            selected_feature_ids: vec![],
            selected_label_ids: vec![],
            selected_art_ids: Vec::new(),
            active_page_id: None,
            selected_text_range: None,
            view_extent: crate::Bbox::new(0., 0., 1., 1.),
            canvas_size: (800, 600),
        };
        let mut newer = older.clone();
        newer.view_extent = crate::Bbox::new(10., 10., 20., 20.);
        assert!(matches!(
            session.set_native_host_context(newer, revision),
            Outcome::Success { .. } | Outcome::Unchanged { .. }
        ));
        assert_eq!(session.revision(), revision);
        let before = serde_json::to_value(session.host_context().unwrap()).unwrap();
        let outcome = session.set_native_host_context_for_effect(&proof, older);
        assert!(
            matches!(outcome, Outcome::Denied { ref reason_code, .. } if reason_code == "host.native_effect_state_changed")
        );
        assert_eq!(
            serde_json::to_value(session.host_context().unwrap()).unwrap(),
            before
        );
        assert!(session.take_change_events().is_empty());
    }

    #[test]
    fn issued_native_close_refuses_changed_revision_and_replacement_token() {
        let mut session = Session::new("Close exact scope");
        let original = session.agent_document_control();
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let proof = session
            .prepare_native_effect(&control, request(&session), "close-target")
            .unwrap();
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        session.set_crs("EPSG:4326").unwrap();
        assert!(matches!(
            proof.close_document(&original),
            NativeEffectAdmission::StaleRevision { .. }
        ));
        assert!(!control.is_stopped());
        let json = session.project_json().unwrap();
        session.load_project_json(&json).unwrap();
        let replacement = session.agent_document_control();
        assert!(!replacement.same_document(&original));
        assert_eq!(
            proof.close_document(&replacement),
            NativeEffectAdmission::Replaced
        );
        let current = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let proof = session
            .prepare_native_effect(&current, request(&session), "current-close")
            .unwrap();
        assert_eq!(proof.claim(), NativeEffectAdmission::Issued);
        assert_eq!(
            proof.close_document(&replacement),
            NativeEffectAdmission::Issued
        );
        assert!(current.is_stopped());
        assert!(
            session
                .begin_agent_run(&session.document_id().to_string())
                .is_err()
        );
    }
}
