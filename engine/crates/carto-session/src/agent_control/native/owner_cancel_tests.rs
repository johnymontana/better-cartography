//! Actual registry, native issuance and authenticated OS transport controls.
use super::*;
use crate::{JobHandle, JobRequest, JobSpec, JobState, JobTicket};
use serde_json::json;
use std::sync::atomic::AtomicUsize;

fn work(owner: &Session, calls: Arc<AtomicUsize>) -> JobHandle {
    match owner
        .register_job(
            JobSpec::export("export.raster.run", JobRequest::default()).on_cancel(move || {
                calls.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .unwrap()
    {
        JobTicket::New(handle) => {
            handle.start().unwrap();
            handle
        }
        JobTicket::Existing(_) => panic!("unkeyed work is new"),
    }
}

fn proof(
    session: &mut Session,
    control: &AgentRunControl,
    id: &str,
    key: &str,
) -> AgentNativeEffectProof {
    let mut request = InvokeRequest {
        expected_revision: Some(session.revision()),
        idempotency_key: Some(key.into()),
        ..InvokeRequest::new("job.owner.cancel", json!({"job_id":id}))
    };
    let prepared = session.prepare_native_host_request_controlled(control, request.clone());
    if let Outcome::NeedsApproval { approval_id, .. } = prepared.outcome {
        session.grant_agent_approval(control, &approval_id).unwrap();
        request.approval_id = Some(approval_id);
    }
    session
        .prepare_native_effect(control, request, "primary")
        .unwrap()
}

fn reader(owner: &Session, root: &std::path::Path) -> Session {
    let mut reader = Session::new("Native reader");
    reader
        .load_project_json(&owner.project_json().unwrap())
        .unwrap();
    reader.set_job_journal_directory(Some(root.to_owned()));
    reader
}

fn value(outcome: Outcome) -> serde_json::Value {
    if let Outcome::Success { result, .. } = outcome {
        result
    } else {
        panic!("expected actual cancellation receipt: {outcome:?}")
    }
}

#[test]
fn native_owner_cancel_keeps_exact_receipt_and_physical_pending_without_repeating_hooks() {
    for remote in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let mut owner = Session::new("Native owner");
        owner.set_job_journal_directory(Some(root.path().to_owned()));
        let calls = Arc::new(AtomicUsize::new(0));
        let running = work(&owner, calls.clone());
        let mut client = remote.then(|| reader(&owner, root.path()));
        let session = client.as_mut().unwrap_or(&mut owner);
        let before = session.project_json().unwrap();
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let cancel = proof(session, &control, running.id().as_str(), "native-cancel");
        let outcome = cancel.cancel_owner_job();
        let first = value(outcome.clone());
        assert_eq!(first["job_id"], running.id().as_str());
        assert_eq!(first["acknowledged"], true);
        assert_eq!(first["state"], "cancelling");
        assert_eq!(first["physical_completion"], "pending");
        assert!(first["target"]["entry_nonce"].is_string());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            cancel.cancel_owner_job(),
            outcome,
            "same proof replays actual evidence"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        running
            .finish::<()>(Err(SessionError::Cancelled), Vec::new(), None)
            .unwrap_err();
        let done = value(
            proof(
                session,
                &control,
                first["job_id"].as_str().unwrap(),
                "native-observe-terminal",
            )
            .cancel_owner_job(),
        );
        assert_eq!(done["acknowledged"], false);
        assert_eq!(done["state"], "cancelled");
        assert_eq!(done["physical_completion"], "settled");
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn native_owner_cancel_old_permission_cannot_target_after_stop_close_replacement_or_edit() {
    for invalidation in ["stop", "close", "same-uuid", "new-uuid", "revision"] {
        let root = tempfile::tempdir().unwrap();
        let mut owner = Session::new("Owner");
        owner.set_job_journal_directory(Some(root.path().to_owned()));
        let calls = Arc::new(AtomicUsize::new(0));
        let running = work(&owner, calls.clone());
        let mut client = reader(&owner, root.path());
        let control = client
            .begin_agent_run(&client.document_id().to_string())
            .unwrap();
        let cancel = proof(&mut client, &control, running.id().as_str(), invalidation);
        match invalidation {
            "stop" => {
                control.stop();
            }
            "close" => client.agent_document_control().invalidate(),
            "same-uuid" => client
                .load_project_json(&client.project_json().unwrap())
                .unwrap(),
            "new-uuid" => client
                .replace_document(Session::new("Replacement"))
                .unwrap(),
            _ => {
                client.set_crs("EPSG:4326").unwrap();
            }
        }
        assert!(matches!(
            cancel.cancel_owner_job(),
            Outcome::Cancelled { .. } | Outcome::Denied { .. } | Outcome::StaleRevision { .. }
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            owner.jobs().record(running.id().as_str()).unwrap().state,
            JobState::Running
        );
        running.finish::<()>(Ok(()), Vec::new(), None).unwrap();
    }
}

#[test]
fn native_owner_cancel_collision_and_missing_transport_issue_nothing() {
    let root = tempfile::tempdir().unwrap();
    let mut first = Session::new("First");
    first.set_job_journal_directory(Some(root.path().to_owned()));
    let second = reader(&first, root.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let running = work(&first, calls.clone());
    let collision =
        crate::jobs::with_test_job_id(running.id().clone(), || work(&second, calls.clone()));
    let mut client = reader(&first, root.path());
    let control = client
        .begin_agent_run(&client.document_id().to_string())
        .unwrap();
    assert!(matches!(
        proof(&mut client, &control, running.id().as_str(), "collision").cancel_owner_job(),
        Outcome::Failed { .. }
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    running.finish::<()>(Ok(()), Vec::new(), None).unwrap();
    collision.finish::<()>(Ok(()), Vec::new(), None).unwrap();
    let missing = work(&first, calls.clone());
    let registry = first
        .jobs()
        .own_cancellation_receipt(missing.id().as_str())
        .unwrap()
        .target
        .unwrap()
        .registry_id;
    let address = std::fs::read_dir(root.path().join(first.document_id().to_string()))
        .unwrap()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()?.to_str()? != "jsonl" {
                return None;
            }
            let text = std::fs::read_to_string(path).ok()?;
            serde_json::from_str::<crate::JournalHeader>(text.lines().next()?)
                .ok()?
                .cancel
        })
        .find(|address| address.registry_id == registry)
        .unwrap();
    std::fs::remove_file(&address.endpoint).unwrap();
    let cancel = proof(
        &mut client,
        &control,
        missing.id().as_str(),
        "missing-transport",
    );
    let failed = cancel.cancel_owner_job();
    assert!(matches!(failed, Outcome::Failed { .. }));
    assert_eq!(
        cancel.cancel_owner_job(),
        failed,
        "a failed proof never resolves another owner on retry"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    missing.finish::<()>(Ok(()), Vec::new(), None).unwrap();
}
