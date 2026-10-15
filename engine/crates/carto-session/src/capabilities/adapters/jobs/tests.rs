use super::*;
use crate::InvokeRequest;
use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::jobs::{
    INSPECTION_RECORD_BYTES, JobEvent, JobHandle, JobInspectionPage, JobObservationPage,
    JobObserver, JobOutput, JobRequest, JobSpec, JobState, JobTicket, OBSERVATION_RECORDS,
};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

fn handle(s: &Session, label: &str) -> JobHandle {
    match s
        .register_job(JobSpec::export("export.raster.run", JobRequest::default()).labelled(label))
        .unwrap()
    {
        JobTicket::New(handle) => handle,
        JobTicket::Existing(_) => panic!("fixture must register a new job"),
    }
}

fn result(s: &mut Session, operation: &str, arguments: Value) -> Value {
    match invoke_approved(s, InvokeRequest::new(operation, arguments)) {
        Outcome::Success { result, .. } => result,
        outcome => panic!("{operation}: {}", outcome.to_json()),
    }
}

fn identity(s: &Session) -> Value {
    json!({"document_id": s.document_id().to_string(), "registry_id": s.jobs().registry_id()})
}

fn page(s: &mut Session, arguments: Value) -> JobInspectionPage {
    serde_json::from_value(result(s, "job.registry.list", arguments)).unwrap()
}

fn poll(s: &mut Session, after: u64, limit: usize) -> JobObservationPage {
    let mut arguments = identity(s);
    arguments["after_sequence"] = json!(after);
    arguments["limit"] = json!(limit);
    serde_json::from_value(result(s, "job.registry.observe", arguments)).unwrap()
}

#[derive(Default)]
struct Recorder(Mutex<Vec<JobEvent>>);
impl JobObserver for Recorder {
    fn job_event(&self, event: &JobEvent) {
        self.0.lock().unwrap().push(event.clone());
    }
}

#[test]
fn job_registry_pages_preserve_records_and_bound_details() {
    let mut s = Session::new("Registry pagination");
    let handles: Vec<_> = (0..7).map(|i| handle(&s, &format!("Export {i}"))).collect();
    let mut expected: Vec<_> = handles.iter().map(|h| h.id().to_string()).collect();
    expected.sort();
    let mut actual = Vec::new();
    let mut after = None;
    loop {
        let args = match after {
            Some(ref id) => json!({"after_job_id": id, "limit": 2}),
            None => json!({"limit": 2}),
        };
        let next = page(&mut s, args);
        assert_eq!(next.document_id, s.document_id().to_string());
        assert_eq!(next.registry_id, s.jobs().registry_id());
        assert!(next.jobs.len() <= 2);
        for inspection in next.jobs {
            assert!(!inspection.details_omitted);
            assert_eq!(
                inspection.record,
                s.job_record(inspection.record.id.as_str()).unwrap()
            );
            actual.push(inspection.record.id.to_string());
        }
        after = next.next_after_job_id;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(actual, expected);
    assert_eq!(actual.iter().collect::<BTreeSet<_>>().len(), expected.len());
    let id = handles[0].id().to_string();
    let direct = s
        .jobs()
        .inspection_page(s.document_id().to_string(), Some(&id), None, 16)
        .unwrap();
    assert_inspect_matches(
        &mut s,
        "job.registry.list",
        json!({"job_id": id}),
        serde_json::to_value(direct).unwrap(),
    );

    // An oversized native result is retained intact, while the capability
    // transport says explicitly that its bounded projection omits details.
    let large = handle(&s, &"\u{0001}🌋".repeat(20_000));
    let id = large.id().to_string();
    large.start().unwrap();
    let payload = json!({"large": "x".repeat(INSPECTION_RECORD_BYTES * 2)});
    large
        .finish(
            Ok(()),
            vec![JobOutput {
                path: "/tmp/registry-fixture.png".into(),
                published: true,
            }],
            Some(payload.clone()),
        )
        .unwrap();
    let native = s.job_record(&id).unwrap();
    assert_eq!(native.result, Some(payload));
    assert_eq!(native.outputs.len(), 1);
    let bounded = page(&mut s, json!({"job_id": id})).jobs.remove(0);
    assert!(bounded.details_omitted);
    assert_eq!(bounded.record.id, native.id);
    assert_eq!(bounded.record.state, JobState::Completed);
    assert!(bounded.record.outputs.is_empty());
    assert!(bounded.record.result.is_none());
    assert!(serde_json::to_vec(&bounded).unwrap().len() < INSPECTION_RECORD_BYTES);
    assert_eq!(s.revision(), 0);
    assert!(s.take_change_events().is_empty());
}

#[test]
fn job_registry_polling_preserves_native_observer_and_reports_gaps() {
    let mut s = Session::new("Registry event polling");
    let recorder = Arc::new(Recorder::default());
    s.set_job_observer(Some(recorder.clone()));
    let work = handle(&s, "Progress");
    work.start().unwrap();
    assert!(work.progress("strips", 1, Some(200)));
    let first = poll(&mut s, 0, 2);
    assert_eq!(first.events.len(), 2);
    assert!(!first.gap);
    assert!(first.next_sequence < first.latest_sequence);
    let second = poll(&mut s, first.next_sequence, 2);
    assert_eq!(second.events.len(), 1);
    assert_eq!(second.next_sequence, second.latest_sequence);
    let before = recorder.0.lock().unwrap().clone();
    let observed: Vec<_> = first
        .events
        .iter()
        .chain(&second.events)
        .map(|e| (e.sequence, e.inspection.record.clone()))
        .collect();
    assert_eq!(
        observed,
        before
            .iter()
            .map(|e| (e.sequence, e.job.clone()))
            .collect::<Vec<_>>()
    );
    let direct = s
        .jobs()
        .observation_page(s.document_id().to_string(), second.next_sequence, 8);
    let mut args = identity(&s);
    args["after_sequence"] = json!(second.next_sequence);
    assert_inspect_matches(
        &mut s,
        "job.registry.observe",
        args,
        serde_json::to_value(direct).unwrap(),
    );

    for done in 2..(OBSERVATION_RECORDS as u64 + 10) {
        assert!(work.progress("strips", done, Some(200)));
    }
    let latest = poll(&mut s, 0, 32);
    assert!(latest.gap);
    assert_eq!(latest.events.len(), 32);
    let mut cursor = latest.next_sequence;
    let mut sequences: Vec<_> = latest.events.iter().map(|e| e.sequence).collect();
    loop {
        let next = poll(&mut s, cursor, 32);
        assert!(!next.gap);
        sequences.extend(next.events.iter().map(|e| e.sequence));
        assert!(next.next_sequence >= cursor);
        cursor = next.next_sequence;
        if cursor == next.latest_sequence {
            break;
        }
    }
    assert_eq!(sequences.len(), OBSERVATION_RECORDS);
    assert!(sequences.windows(2).all(|w| w[0] + 1 == w[1]));
    let empty = poll(&mut s, cursor, 32);
    assert!(empty.events.is_empty());
    assert_eq!(empty.next_sequence, cursor);
    work.finish(Ok(()), Vec::new(), None).unwrap();
    let terminal = poll(&mut s, cursor, 32);
    assert_eq!(terminal.events.len(), 1);
    let native = recorder.0.lock().unwrap();
    assert_eq!(native.last().unwrap().job.state, JobState::Completed);
    assert_eq!(native.last().unwrap().sequence, terminal.events[0].sequence);
    assert!(
        native.len() > OBSERVATION_RECORDS,
        "polling did not replace or truncate the native observer"
    );
    assert_eq!(s.revision(), 0);
}

#[test]
fn job_registry_cancel_is_identity_bound_and_retains_physical_lifetime() {
    let mut s = Session::new("Registry cancellation");
    let work = handle(&s, "Running");
    let id = work.id().to_string();
    work.start().unwrap();
    let mut args = identity(&s);
    args["job_id"] = json!(id);
    let mut wrong = args.clone();
    wrong["document_id"] = json!(uuid::Uuid::new_v4().to_string());
    assert_eq!(
        s.invoke(InvokeRequest::new("job.registry.cancel", wrong))
            .name(),
        "validation_error"
    );
    let mut wrong = args.clone();
    wrong["registry_id"] = json!(uuid::Uuid::new_v4().to_string());
    assert_eq!(
        s.invoke(InvokeRequest::new("job.registry.cancel", wrong))
            .name(),
        "validation_error"
    );
    assert_eq!(s.job_record(&id).unwrap().state, JobState::Running);
    let mut stale = InvokeRequest::new("job.registry.cancel", args.clone());
    stale.expected_revision = Some(1);
    assert_eq!(
        s.invoke(stale),
        Outcome::StaleRevision {
            expected: 1,
            actual: 0
        }
    );
    assert_eq!(s.job_record(&id).unwrap().state, JobState::Running);
    assert_eq!(
        result(&mut s, "job.registry.cancel", args.clone()),
        json!(true)
    );
    let cancelling = s.job_record(&id).unwrap();
    assert!(cancelling.cancel_requested);
    assert_eq!(cancelling.state, JobState::Cancelling);
    assert!(
        s.jobs()
            .retirement_snapshot()
            .physical_live_job_ids
            .contains(&id)
    );
    assert!(matches!(
        work.finish::<()>(Err(SessionError::Cancelled), Vec::new(), None),
        Err(SessionError::Cancelled)
    ));
    assert_eq!(s.job_record(&id).unwrap().state, JobState::Cancelled);
    assert!(
        !s.jobs()
            .retirement_snapshot()
            .physical_live_job_ids
            .contains(&id)
    );
    assert_eq!(
        result(&mut s, "job.registry.cancel", args.clone()),
        json!(false)
    );
    assert_eq!(result(&mut s, "export.job.cancel", args), json!(false));

    // Same document UUID still does not authorize a different registry.
    let project = s.project_json().unwrap();
    let old_identity = identity(&s);
    let mut replacement = Session::new("Replacement");
    replacement.load_project_json(&project).unwrap();
    assert_eq!(replacement.document_id(), s.document_id());
    let mut args = old_identity;
    args["after_sequence"] = json!(0);
    assert_eq!(
        replacement
            .invoke(InvokeRequest::new("job.registry.observe", args))
            .name(),
        "validation_error"
    );
    assert_eq!(s.revision(), 0);
    assert!(s.take_change_events().is_empty());
}

#[test]
fn job_registry_adapters_consume_their_complete_arguments() {
    let mut s = Session::new("Registry argument conformance");
    let work = handle(&s, "Queued");
    // The mutually exclusive lookup/cursor pair is rejected after both have
    // been consumed. Successful lookup and paging are exercised separately.
    assert_reads_every_argument(
        &mut s,
        "job.registry.list",
        json!({"job_id": work.id().to_string(), "after_job_id": "", "limit": 1}),
    );
    let mut observe = identity(&s);
    observe["after_sequence"] = json!(0);
    observe["limit"] = json!(1);
    assert_reads_every_argument(&mut s, "job.registry.observe", observe);
    let mut cancel = identity(&s);
    cancel["job_id"] = json!(work.id().to_string());
    assert_reads_every_argument(&mut s, "job.registry.cancel", cancel.clone());
    assert_reads_every_argument(&mut s, "export.job.cancel", cancel);
    assert_eq!(
        s.job_record(work.id().as_str()).unwrap().state,
        JobState::Cancelled
    );
}

#[test]
fn job_registry_refuses_invalid_cursors_limits_and_unknown_targets() {
    let mut s = Session::new("Invalid registry calls");
    for limit in [0, 33, u64::MAX] {
        assert_eq!(
            s.invoke(InvokeRequest::new(
                "job.registry.list",
                json!({"limit": limit})
            ))
            .name(),
            "validation_error"
        );
        let mut args = identity(&s);
        args["limit"] = json!(limit);
        assert_eq!(
            s.invoke(InvokeRequest::new("job.registry.observe", args))
                .name(),
            "validation_error"
        );
    }
    let mut ahead = identity(&s);
    ahead["after_sequence"] = json!(1);
    assert_eq!(
        s.invoke(InvokeRequest::new("job.registry.observe", ahead))
            .name(),
        "validation_error"
    );
    assert_eq!(
        s.invoke(InvokeRequest::new(
            "job.registry.list",
            json!({"job_id": "unknown"})
        ))
        .name(),
        "validation_error"
    );
    let mut missing = identity(&s);
    missing["job_id"] = json!("unknown");
    assert_eq!(
        s.invoke(InvokeRequest::new("job.registry.cancel", missing))
            .name(),
        "validation_error"
    );
    assert!(s.job_list().is_empty());
    assert_eq!(s.revision(), 0);
}

#[test]
fn job_registry_foreign_journal_inspection_does_not_borrow_its_sequence_or_cancel_authority() {
    let root = tempfile::tempdir().unwrap();
    let mut owner = Session::new("Journal owner");
    let project = owner.project_json().unwrap();
    owner.set_job_journal_directory(Some(root.path().into()));
    let work = handle(&owner, "Foreign running");
    work.start().unwrap();
    let mut reader = Session::new("Journal reader");
    reader.load_project_json(&project).unwrap();
    reader.set_job_journal_directory(Some(root.path().into()));
    let visible = page(&mut reader, json!({"job_id": work.id().to_string()}));
    assert_eq!(visible.jobs[0].record.state, JobState::Running);
    let events = poll(&mut reader, 0, 8);
    assert!(
        events.events.is_empty(),
        "independent registry sequences must not be merged"
    );
    assert_eq!(events.latest_sequence, 0);
    let mut cancel = identity(&reader);
    cancel["job_id"] = json!(work.id().to_string());
    let outcome = invoke_approved(
        &mut reader,
        InvokeRequest::new("job.registry.cancel", cancel),
    );
    assert_ne!(
        outcome.name(),
        "success",
        "foreign live cancellation still needs #683 owner IPC"
    );
    assert_eq!(
        owner.job_record(work.id().as_str()).unwrap().state,
        JobState::Running
    );
    work.finish(Ok(()), Vec::new(), None).unwrap();
    let terminal = page(
        &mut reader,
        json!({"job_id": visible.jobs[0].record.id.to_string()}),
    );
    assert_eq!(terminal.jobs[0].record.state, JobState::Completed);
}

#[test]
fn job_registry_journal_pages_bound_details_and_preserve_native_retention() {
    let root = tempfile::tempdir().unwrap();
    let mut owner = Session::new("Large journal owner");
    let project = owner.project_json().unwrap();
    owner.set_job_journal_directory(Some(root.path().into()));
    let mut ids = Vec::new();
    let payload = json!({"large": "x".repeat(INSPECTION_RECORD_BYTES * 2)});
    for index in 0..(crate::jobs::TERMINAL_RECORDS + 5) {
        let work = handle(&owner, &format!("Large journal record {index}"));
        ids.push(work.id().to_string());
        work.finish(Ok(()), Vec::new(), Some(payload.clone()))
            .unwrap();
    }
    let mut reader = Session::new("Large journal reader");
    reader.load_project_json(&project).unwrap();
    reader.set_job_journal_directory(Some(root.path().into()));
    let mut expected: Vec<_> = reader
        .job_list()
        .into_iter()
        .map(|r| r.id.to_string())
        .collect();
    assert_eq!(expected.len(), crate::jobs::TERMINAL_RECORDS);
    expected.sort();
    let mut found = Vec::new();
    let mut after = None;
    loop {
        let arguments = match after {
            Some(ref id) => json!({"after_job_id": id, "limit": 1}),
            None => json!({"limit": 1}),
        };
        let next = page(&mut reader, arguments);
        assert_eq!(next.jobs.len(), 1);
        let inspection = &next.jobs[0];
        assert!(inspection.details_omitted);
        assert!(inspection.record.result.is_none());
        assert!(serde_json::to_vec(&next).unwrap().len() < INSPECTION_RECORD_BYTES);
        found.push(inspection.record.id.to_string());
        after = next.next_after_job_id;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(found, expected);
    // Exact native lookup intentionally reaches older journal records that
    // dropped out of the bounded recent-terminal list. Keep that contract.
    assert!(!found.contains(&ids[0]));
    let oldest = page(&mut reader, json!({"job_id": ids[0]}));
    assert_eq!(oldest.jobs[0].record.id.as_str(), ids[0]);
    assert!(oldest.jobs[0].details_omitted);
    assert_eq!(reader.job_record(&ids[0]).unwrap().result, Some(payload));
    assert_eq!(reader.revision(), 0);
}
