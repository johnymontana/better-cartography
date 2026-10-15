//! #592: authoritative admission records remain visible while delivery stalls.

use super::*;

struct BlockFirstObserver {
    entered: Mutex<Option<mpsc::Sender<()>>>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl JobObserver for BlockFirstObserver {
    fn job_changed(&self, _event: JobEvent) {
        if let Some(entered) = self.entered.lock().unwrap().take() {
            entered.send(()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .expect("release the blocked observer");
        }
    }
}

fn new_handle(ticket: core::JobTicket) -> core::JobHandle {
    match ticket {
        core::JobTicket::New(handle) => handle,
        core::JobTicket::Existing(_) => panic!("a new registration"),
    }
}

fn snapshot_read_with_timeout(engine: &Arc<Engine>) -> JobAdmissionSnapshot {
    let reading = engine.clone();
    let (send, result) = mpsc::channel();
    let reader = std::thread::spawn(move || send.send(reading.job_admission_snapshot()).unwrap());
    let snapshot = result
        .recv_timeout(Duration::from_secs(5))
        .expect("the registry snapshot never waits for the engine mutex");
    reader.join().unwrap();
    snapshot
}

#[test]
fn admission_snapshot_preserves_real_admitted_and_held_jobs_while_events_are_blocked() {
    let engine = Engine::new();
    let policy = Policy::new(Admission::Admit);
    engine.set_job_admission(Some(policy.clone()));
    let (entered_tx, entered) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    engine.set_job_observer(Some(Arc::new(BlockFirstObserver {
        entered: Mutex::new(Some(entered_tx)),
        release: Mutex::new(release_rx),
    })));
    let registry = engine.job_registry();
    let registering = registry.clone();
    let first = std::thread::spawn(move || {
        new_handle(
            registering
                .register(core::JobSpec::export(
                    "export.raster.run",
                    core::JobRequest::default(),
                ))
                .unwrap(),
        )
    });
    entered
        .recv_timeout(Duration::from_secs(5))
        .expect("first queued event blocks");
    *policy.answer.lock().unwrap() = Admission::Hold;
    let held = new_handle(
        registry
            .register(core::JobSpec::export(
                "export.raster.run",
                core::JobRequest::default(),
            ))
            .unwrap(),
    );
    *policy.answer.lock().unwrap() = Admission::Admit;
    let running = new_handle(
        registry
            .register(core::JobSpec::export(
                "export.raster.run",
                core::JobRequest::default(),
            ))
            .unwrap(),
    );
    running
        .start()
        .expect("an admitted job starts despite delayed delivery");

    // Deliberately hold the engine mutex: the public FFI snapshot must only
    // acquire the registry mutex, even when queued delivery has not occurred.
    let session_guard = engine.session.lock().unwrap();
    let snapshot = snapshot_read_with_timeout(&engine);
    assert_eq!(snapshot.jobs.len(), 3);
    assert!(!snapshot.closed);
    assert_eq!(snapshot.jobs[0].job.state, JobState::Queued);
    assert!(!snapshot.jobs[0].held);
    assert_eq!(snapshot.jobs[1].job.id, held.id().as_str());
    assert!(snapshot.jobs[1].held);
    assert_eq!(snapshot.jobs[2].job.id, running.id().as_str());
    assert_eq!(snapshot.jobs[2].job.state, JobState::Running);
    assert!(!snapshot.jobs[2].held);
    let asked = policy.asked.lock().unwrap();
    for ((request, _), entry) in asked.iter().zip(&snapshot.jobs) {
        assert_eq!(request.registry_id, snapshot.registry_id);
        assert_eq!(request.job_id, entry.job.id);
    }
    assert_ne!(
        asked[1].0.job_id, asked[2].0.job_id,
        "identical metadata is not identity"
    );
    drop(asked);
    assert!(registry.cancel(held.id().as_str()).unwrap());
    let cancelled = snapshot_read_with_timeout(&engine);
    assert!(cancelled.sequence > snapshot.sequence);
    let held_entry = cancelled
        .jobs
        .iter()
        .find(|e| e.job.id == held.id().as_str())
        .unwrap();
    assert_eq!(held_entry.job.state, JobState::Cancelled);
    assert!(!held_entry.held, "a terminal job is never held");
    drop(session_guard);
    release.send(()).unwrap();
    let first = first.join().unwrap();
    assert_eq!(first.id().as_str(), snapshot.jobs[0].job.id);
    running.finish(Ok(()), Vec::new(), None).unwrap();
}

struct BlockAdmission {
    entered: Mutex<Option<mpsc::Sender<JobAdmissionRequest>>>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl JobAdmission for BlockAdmission {
    fn registration_aborted(&self, _request: JobAdmissionRequest) {}
    fn admit(&self, request: JobAdmissionRequest, _live: Vec<JobRecord>) -> Admission {
        self.entered
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(request)
            .unwrap();
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .expect("release admission");
        Admission::Hold
    }
}

#[test]
fn admission_snapshot_waits_for_atomic_registration_before_proving_presence() {
    let engine = Engine::new();
    let (entered_tx, entered) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    engine.set_job_admission(Some(Arc::new(BlockAdmission {
        entered: Mutex::new(Some(entered_tx)),
        release: Mutex::new(release_rx),
    })));
    let registry = engine.job_registry();
    let registering = std::thread::spawn(move || {
        new_handle(
            registry
                .register(core::JobSpec::export(
                    "export.raster.run",
                    core::JobRequest::default(),
                ))
                .unwrap(),
        )
    });
    let request = entered
        .recv_timeout(Duration::from_secs(5))
        .expect("admission under registry lock");
    let session_guard = engine.session.lock().unwrap();
    let reading = engine.clone();
    let (snapshot_tx, result) = mpsc::channel();
    let snapshot_thread = std::thread::spawn(move || {
        snapshot_tx.send(reading.job_admission_snapshot()).unwrap();
    });
    assert!(
        result.recv_timeout(Duration::from_millis(100)).is_err(),
        "a mid-registration snapshot waits for the registry lock"
    );
    release.send(()).unwrap();
    let snapshot = result
        .recv_timeout(Duration::from_secs(5))
        .expect("registry-only read while engine remains locked");
    assert_eq!(snapshot.registry_id, request.registry_id);
    assert_eq!(snapshot.jobs.len(), 1);
    assert_eq!(snapshot.jobs[0].job.id, request.job_id);
    assert!(snapshot.jobs[0].held);
    drop(session_guard);
    snapshot_thread.join().unwrap();
    let handle = registering.join().unwrap();
    assert_eq!(handle.id().as_str(), request.job_id);
}

#[test]
fn admission_snapshot_identity_changes_on_session_replacement_and_marks_old_registry_closed() {
    let engine = Engine::new();
    let registry = engine.job_registry();
    let handle = new_handle(
        registry
            .register(core::JobSpec::export(
                "export.raster.run",
                core::JobRequest::default(),
            ))
            .unwrap(),
    );
    handle.start().unwrap();
    handle.finish(Ok(()), Vec::new(), None).unwrap();
    let before = engine.job_admission_snapshot();
    engine.new_project("Replacement".into()).unwrap();
    let replacement = engine.job_admission_snapshot();
    assert_ne!(before.registry_id, replacement.registry_id);
    assert!(replacement.jobs.is_empty());
    assert!(!replacement.closed);
    let old = registry.admission_snapshot();
    assert_eq!(before.registry_id, old.registry_id);
    assert!(old.closed);
    assert_eq!(old.sequence, before.sequence);
    assert_eq!(old.jobs[0].job.state, core::JobState::Completed);
    assert!(!old.jobs[0].held);
    // Absence in the replacement registry does not answer for a pending
    // request carrying the old registry's identity.
}
