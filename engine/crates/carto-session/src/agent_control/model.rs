//! A narrow native model-verification worker. Swift owns hashing; this handle
//! retains the actual originating job/physical lease until hashing settles.
use super::*;

#[derive(Debug)]
pub struct ModelVerificationJob {
    job: Mutex<Option<crate::JobHandle>>,
    publication: AgentNativeEffectProof,
    cancel_gate: CommitControl,
    id: String,
}
pub enum ModelVerificationPreparation {
    Prepared(Box<ModelVerificationJob>),
    Existing(Outcome),
}
impl ModelVerificationJob {
    pub fn id(&self) -> &str {
        &self.id
    }
    /// May wait for ResourceCoordinator admission. Call on a worker, never under
    /// Session or MainActor. Cancellation retains this handle until settlement.
    pub fn start(&self) -> Result<(), SessionError> {
        self.job
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .ok_or(SessionError::Cancelled)?
            .start()
    }
    /// The ModelManagement actor calls this immediately before record mutation,
    /// without an intervening await. Stop and manual revision changes win here.
    pub fn claim_publication(&self) -> NativeEffectAdmission {
        let Ok(mut permit) = self.cancel_gate.admit() else {
            return NativeEffectAdmission::Stopped;
        };
        let result = self.publication.claim();
        if result == NativeEffectAdmission::Issued {
            permit.published();
        }
        result
    }
    pub fn finish(
        &self,
        result: Option<serde_json::Value>,
        diagnostic: Option<String>,
        cancelled: bool,
    ) -> Outcome {
        let Some(job) = self
            .job
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        else {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "model.job_completion_consumed".into(),
                scope: "model.weights.verify".into(),
            };
        };
        if let Some(result) = result {
            if !self.publication.state.issued.load(Ordering::Acquire) {
                let _ = job.finish::<()>(Err(SessionError::Cancelled), vec![], None);
                return Outcome::Cancelled {
                    job_id: Some(self.id.clone()),
                };
            }
            let outcome = Outcome::Success { revision:self.publication.version.revision, result:result.clone(), summary:"Local model files were hashed against their pinned catalog; inspect all_ok and per-file results".into() };
            let _ = job.finish(Ok(()), vec![], Some(result));
            outcome
        } else if cancelled && !self.publication.state.issued.load(Ordering::Acquire) {
            let _ = job.finish::<()>(Err(SessionError::Cancelled), vec![], None);
            Outcome::Cancelled {
                job_id: Some(self.id.clone()),
            }
        } else {
            let message = diagnostic
                .unwrap_or_else(|| "Model verification ended without a verified report".into());
            let _ = job.finish::<()>(Err(SessionError::Other(message.clone())), vec![], None);
            Outcome::Failed { message }
        }
    }
}
impl Session {
    pub fn prepare_model_verification(
        &mut self,
        control: &AgentRunControl,
        request: InvokeRequest,
        on_cancel: Arc<dyn Fn() + Send + Sync>,
    ) -> ModelVerificationPreparation {
        let prepared = self.prepare_native_host_request_controlled(control, request);
        if prepared.request.operation_id != "model.weights.verify" {
            return ModelVerificationPreparation::Existing(Outcome::Denied {
                diagnostic: None,
                reason_code: "model.not_verification".into(),
                scope: prepared.request.operation_id,
            });
        }
        if !matches!(&prepared.outcome,Outcome::NeedsInput {field,..} if field=="native_host_action")
        {
            return ModelVerificationPreparation::Existing(prepared.outcome);
        }
        let publication = match self.prepare_native_effect(
            control,
            prepared.request.clone(),
            "model-verification-publication",
        ) {
            Ok(proof) => proof,
            Err(outcome) => return ModelVerificationPreparation::Existing(outcome),
        };
        let cancel_gate = CommitControl::default();
        let on_cancel_gate = cancel_gate.clone();
        let spec = crate::JobSpec::model_verification(crate::JobRequest {
            idempotency_key: prepared.request.idempotency_key,
            label: Some("Verify local model weights".into()),
        })
        .on_cancel(move || {
            on_cancel_gate.stop();
            on_cancel();
        });
        match self.jobs.register_for_agent(spec, control) {
            Ok(crate::JobTicket::New(job)) => {
                ModelVerificationPreparation::Prepared(Box::new(ModelVerificationJob {
                    id: job.id().to_string(),
                    job: Mutex::new(Some(job)),
                    publication,
                    cancel_gate,
                }))
            }
            Ok(crate::JobTicket::Existing(record)) => {
                ModelVerificationPreparation::Existing(Outcome::JobStarted {
                    job_id: record.id.to_string(),
                    kind: "model.weights.verify".into(),
                })
            }
            Err(error) => ModelVerificationPreparation::Existing(crate::invoke::outcome_of_error(
                crate::capabilities::find("model.weights.verify").expect("model row"),
                &prepared.request.arguments,
                error,
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn request(key: &str) -> InvokeRequest {
        InvokeRequest {
            idempotency_key: Some(key.into()),
            ..InvokeRequest::new("model.weights.verify", json!({"repo":"test/model"}))
        }
    }
    #[test]
    fn model_rows_validate_gate_and_truthfully_require_a_local_runtime() {
        let mut s = Session::new("Model boundary");
        for id in [
            "model.catalog.list",
            "model.provider.list",
            "model.profile.get",
        ] {
            assert!(
                matches!(s.invoke(InvokeRequest::new(id,json!({}))),Outcome::NeedsInput {field,..} if field=="model_host_runtime")
            );
            assert!(matches!(
                s.invoke(InvokeRequest::new(id, json!({"invented":true}))),
                Outcome::ValidationError { .. }
            ));
        }
        assert!(matches!(
            s.invoke(InvokeRequest::new("model.weights.verify", json!({}))),
            Outcome::ValidationError { .. }
        ));
        assert!(matches!(
            s.invoke(InvokeRequest::new(
                "model.profile.set",
                json!({"profile_id":"system"})
            )),
            Outcome::NeedsApproval { .. }
        ));
        crate::capabilities::conformance::assert_reads_every_argument(
            &mut s,
            "model.catalog.list",
            json!({"offset":1,"limit":1}),
        );
        for args in [
            json!({"offset":-1}),
            json!({"offset":4294967296_u64}),
            json!({"limit":0}),
            json!({"limit":17}),
        ] {
            assert!(matches!(
                s.invoke(InvokeRequest::new("model.catalog.list", args)),
                Outcome::ValidationError { .. }
            ));
        }
        crate::capabilities::conformance::assert_reads_every_argument(
            &mut s,
            "model.profile.set",
            json!({"profile_id":"system"}),
        );
        crate::capabilities::conformance::assert_reads_every_argument(
            &mut s,
            "model.weights.verify",
            json!({"repo":"test/model"}),
        );
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let prepared = s.prepare_native_host_request_controlled(&control, request("native"));
        assert!(
            matches!(prepared.outcome,Outcome::NeedsInput {field,..} if field=="native_host_action")
        );
        let bad = InvokeRequest {
            arguments: json!({"repo":7}),
            ..request("invalid")
        };
        assert!(matches!(
            s.prepare_native_host_request_controlled(&control, bad)
                .outcome,
            Outcome::ValidationError { .. }
        ));
    }
    #[test]
    fn model_job_stop_retains_worker_and_refuses_late_publication() {
        let mut s = Session::new("Actual worker ownership");
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let ModelVerificationPreparation::Prepared(job) = s.prepare_model_verification(
            &control,
            request("verify"),
            Arc::new(move || flag.store(true, Ordering::Release)),
        ) else {
            panic!("new worker")
        };
        job.start().unwrap();
        let id = job.id().to_owned();
        assert!(control.stop());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !cancelled.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(cancelled.load(Ordering::Acquire));
        assert_eq!(job.claim_publication(), NativeEffectAdmission::Stopped);
        assert!(
            !s.jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
        assert!(matches!(
            job.finish(None, None, true),
            Outcome::Cancelled { .. }
        ));
        assert!(
            s.jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
        assert_eq!(
            s.jobs().record(&id).unwrap().state,
            crate::JobState::Cancelled
        );
    }
    #[test]
    fn model_job_replay_payload_and_final_revision_are_bound() {
        let mut s = Session::new("Model replay");
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let ModelVerificationPreparation::Prepared(job) =
            s.prepare_model_verification(&control, request("verify"), Arc::new(|| {}))
        else {
            panic!("new worker")
        };
        assert!(matches!(
            s.prepare_model_verification(&control, request("verify"), Arc::new(|| {})),
            ModelVerificationPreparation::Existing(Outcome::JobStarted { .. })
        ));
        let changed = InvokeRequest {
            arguments: json!({"repo":"different/model"}),
            ..request("verify")
        };
        assert!(matches!(
            s.prepare_model_verification(&control, changed, Arc::new(|| {})),
            ModelVerificationPreparation::Existing(Outcome::Denied { .. })
        ));
        job.start().unwrap();
        s.set_view_extent(crate::Bbox::new(0., 0., 2., 2.)).unwrap();
        assert!(matches!(
            job.claim_publication(),
            NativeEffectAdmission::StaleRevision { .. }
        ));
        assert!(matches!(
            job.finish(None, None, true),
            Outcome::Cancelled { .. }
        ));
    }

    #[test]
    fn model_job_cancel_acknowledgement_revokes_publication_without_stopping_the_run() {
        let mut s = Session::new("Independent job cancel");
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let ModelVerificationPreparation::Prepared(job) =
            s.prepare_model_verification(&control, request("cancel-one-job"), Arc::new(|| {}))
        else {
            panic!("new worker")
        };
        job.start().unwrap();
        assert!(s.jobs().cancel(job.id()).unwrap());
        assert!(!control.is_stopped());
        assert_eq!(job.claim_publication(), NativeEffectAdmission::Stopped);
        assert!(
            !s.jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
        assert!(matches!(
            job.finish(None, None, true),
            Outcome::Cancelled { .. }
        ));
    }

    #[test]
    fn issued_model_publication_keeps_its_actual_completion_after_stop() {
        let mut s = Session::new("Issued model record");
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let ModelVerificationPreparation::Prepared(job) =
            s.prepare_model_verification(&control, request("issued-record"), Arc::new(|| {}))
        else {
            panic!("new worker")
        };
        job.start().unwrap();
        assert_eq!(job.claim_publication(), NativeEffectAdmission::Issued);
        assert!(control.stop());
        let report = json!({"all_ok":true,"commit":"exact-host-report"});
        assert!(
            matches!(job.finish(Some(report.clone()),None,false),Outcome::Success {result,..} if result==report)
        );
        assert_eq!(
            s.jobs().record(job.id()).unwrap().state,
            crate::JobState::Completed
        );
    }
}
