use super::*;
use crate::{ExportSize, RasterExportOptions, RasterFormat};
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

const SQUARE: &str = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
    "geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}}]}"#;

/// Collects events and never calls back into the engine, as the observer
/// contract asks.
#[derive(Default)]
struct Recorder(Mutex<Vec<JobEvent>>);

impl JobObserver for Recorder {
    fn job_changed(&self, event: JobEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Recorder {
    fn states(&self, id: &str) -> Vec<JobState> {
        let mut out: Vec<JobState> = Vec::new();
        for e in self.0.lock().unwrap().iter().filter(|e| e.job.id == id) {
            if out.last() != Some(&e.job.state) {
                out.push(e.job.state);
            }
        }
        out
    }
}

/// Holds the export at its first step until released.
struct Gated {
    reached: Mutex<Option<mpsc::Sender<()>>>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl ExportListener for Gated {
    fn progress(&self, done: u32, _total: u32) -> bool {
        if done == 1 {
            if let Some(reached) = self.reached.lock().unwrap().take() {
                reached.send(()).unwrap();
            }
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .expect("the test releases the export");
        }
        true
    }

    fn cancel_requested(&self) -> bool {
        false
    }
}

fn engine_with_square(dir: &std::path::Path) -> Arc<Engine> {
    let path = dir.join("square.geojson");
    std::fs::write(&path, SQUARE).unwrap();
    let engine = Engine::new();
    engine
        .import_vector(path.to_string_lossy().into(), None)
        .unwrap();
    engine
}

/// The engine's jobs other than the fixture's import, which is a
/// `data.vector.import` job since #505.
fn exports(engine: &Engine) -> Vec<JobRecord> {
    engine
        .job_list()
        .into_iter()
        .filter(|r| r.operation_id.as_deref() != Some("data.vector.import"))
        .collect()
}

fn tall_png() -> RasterExportOptions {
    RasterExportOptions {
        format: RasterFormat::Png,
        size: ExportSize::Pixels {
            width: 64,
            height: 2048,
            dpi: 72.,
        },
        bits: 8,
        background: None,
        world_file: false,
        extent: None,
    }
}

#[test]
fn engine_job_observer_sees_export_lifecycle_and_cancel_job_acknowledges() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine_with_square(dir.path());
    let recorder = Arc::new(Recorder::default());
    engine.set_job_observer(Some(recorder.clone()));

    // A whole export: queued → running → completed with its file.
    let path = dir.path().join("whole.png");
    let job = engine.prepare_raster_export(tall_png()).unwrap();
    job.run(path.to_string_lossy().into(), None).unwrap();
    let records = exports(&engine);
    assert_eq!(records.len(), 1);
    let done = &records[0];
    assert_eq!(done.kind, JobKind::Export);
    assert_eq!(done.operation_id.as_deref(), Some("export.raster.run"));
    assert_eq!(done.label, "Export whole.png");
    assert_eq!(
        recorder.states(&done.id),
        [JobState::Queued, JobState::Running, JobState::Completed]
    );
    assert_eq!(done.outputs[0].path, path.to_string_lossy());
    assert!(done.outputs[0].published);
    assert_eq!(engine.job_record(done.id.clone()).as_ref(), Some(done));

    // Cancel while it runs, off the engine lock: acknowledged at once,
    // cancelled once the strip in progress is torn down, no file.
    let path = dir.path().join("cancelled.png");
    let job = engine.prepare_raster_export(tall_png()).unwrap();
    let (reached_tx, reached) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let listener: Arc<dyn ExportListener> = Arc::new(Gated {
        reached: Mutex::new(Some(reached_tx)),
        release: Mutex::new(release_rx),
    });
    let (done_tx, outcome) = mpsc::channel();
    let target = path.to_string_lossy().into_owned();
    std::thread::spawn(move || {
        let _ = done_tx.send(job.run(target, Some(listener)));
    });
    reached
        .recv_timeout(Duration::from_secs(5))
        .expect("the export starts");
    let running = engine
        .job_list()
        .into_iter()
        .find(|r| r.state == JobState::Running)
        .expect("a running job");
    assert!(engine.cancel_job(running.id.clone()).unwrap());
    assert_eq!(
        engine.job_record(running.id.clone()).unwrap().state,
        JobState::Cancelling
    );
    release.send(()).unwrap();
    let result = outcome
        .recv_timeout(Duration::from_secs(5))
        .expect("the export ends");
    assert!(result.is_err(), "cancelled");
    assert!(!path.exists());
    assert_eq!(
        recorder.states(&running.id),
        [
            JobState::Queued,
            JobState::Running,
            JobState::Cancelling,
            JobState::Cancelled
        ]
    );
    assert!(!engine.cancel_job(running.id.clone()).unwrap());
    assert!(engine.cancel_job("not-a-job".into()).is_err());
    let events = recorder.0.lock().unwrap();
    assert!(events.windows(2).all(|w| w[0].sequence < w[1].sequence));
}

#[test]
fn job_observer_survives_session_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine_with_square(dir.path());
    let recorder = Arc::new(Recorder::default());
    engine.set_job_observer(Some(recorder.clone()));
    // A capture registers a queued job; replacement refuses until it ends.
    let control = crate::MapExportControl::new().unwrap();
    let capture = engine
        .capture_map_raster_export(tall_png(), None, control)
        .unwrap();
    let queued = capture.job_id();
    assert_eq!(
        engine.job_record(queued.clone()).unwrap().state,
        JobState::Queued
    );
    let identity = engine.document_id();
    assert!(engine.new_project("Second".into()).is_err());
    assert_eq!(engine.document_id(), identity);
    assert_eq!(
        engine.job_record(queued.clone()).unwrap().state,
        JobState::Queued
    );
    assert!(engine.cancel_job(queued.clone()).unwrap());
    drop(capture);
    engine.new_project("Second".into()).unwrap();
    assert_eq!(
        recorder.states(&queued),
        [JobState::Queued, JobState::Cancelled]
    );
    assert!(exports(&engine).is_empty(), "a new session, a new registry");
    // The new session reports to the same observer.
    let path = dir.path().join("square.geojson");
    engine
        .import_vector(path.to_string_lossy().into(), None)
        .unwrap();
    let out = dir.path().join("second.png");
    engine
        .prepare_raster_export(tall_png())
        .unwrap()
        .run(out.to_string_lossy().into(), None)
        .unwrap();
    let records = exports(&engine);
    let last = records.last().unwrap();
    assert_eq!(last.state, JobState::Completed);
    assert_eq!(
        recorder.states(&last.id),
        [JobState::Queued, JobState::Running, JobState::Completed]
    );
    engine.set_job_observer(None);
    let before = recorder.0.lock().unwrap().len();
    engine
        .prepare_raster_export(tall_png())
        .unwrap()
        .run(out.to_string_lossy().into(), None)
        .unwrap();
    assert_eq!(recorder.0.lock().unwrap().len(), before);
}

#[test]
fn cancel_job_is_acknowledged_while_the_engine_lock_is_held() {
    let engine = Engine::new();
    let handle = match engine
        .job_registry()
        .register(core::JobSpec::export(
            "export.raster.run",
            core::JobRequest::default(),
        ))
        .unwrap()
    {
        core::JobTicket::New(handle) => handle,
        core::JobTicket::Existing(record) => panic!("{record:?}"),
    };
    handle.start().unwrap();
    let id = handle.id().to_string();
    // A long engine call (or an import the admission hook would hold)
    // owns the session lock.
    let guard = engine.session.lock().unwrap();
    let (acknowledged, answer) = mpsc::channel();
    let canceller = engine.clone();
    let job_id = id.clone();
    std::thread::spawn(move || {
        let _ = acknowledged.send(canceller.cancel_job(job_id));
    });
    let outcome = answer
        .recv_timeout(Duration::from_secs(5))
        .expect("cancel does not wait for the engine lock");
    assert!(outcome.unwrap());
    assert!(handle.cancel_requested());
    drop(guard);
    assert_eq!(
        engine.job_record(id.clone()).unwrap().state,
        JobState::Cancelling
    );
    drop(handle);
    assert_eq!(
        engine.job_record(id.clone()).unwrap().state,
        JobState::Cancelled
    );
    // A new session brings a new registry: the old job is unknown to it.
    engine.new_project("Second".into()).unwrap();
    assert!(engine.cancel_job(id).is_err());
}

/// An export prepared before the session is replaced (revert, open) runs
/// as a job of the engine's current registry, where `job_list` and
/// `cancel_job` reach it, and its events stop with `set_job_observer(None)`.
#[test]
fn export_prepared_before_session_replacement_runs_in_the_current_registry() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine_with_square(dir.path());
    let old = engine.job_registry();
    let prepared = engine.prepare_raster_export(tall_png()).unwrap();
    engine.new_project("Second".into()).unwrap();
    let recorder = Arc::new(Recorder::default());
    engine.set_job_observer(Some(recorder.clone()));
    let out = dir.path().join("replaced.png");
    prepared.run(out.to_string_lossy().into(), None).unwrap();
    assert!(
        old.list()
            .iter()
            .all(|r| r.operation_id.as_deref() == Some("data.vector.import")),
        "the closed registry took no job"
    );
    let records = exports(&engine);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].state, JobState::Completed);
    assert_eq!(
        recorder.states(&records[0].id),
        [JobState::Queued, JobState::Running, JobState::Completed]
    );
    engine.set_job_observer(None);
    let before = recorder.0.lock().unwrap().len();
    let square = dir.path().join("square.geojson");
    engine
        .import_vector(square.to_string_lossy().into(), None)
        .unwrap();
    let prepared = engine.prepare_raster_export(tall_png()).unwrap();
    engine.new_project("Third".into()).unwrap();
    prepared.run(out.to_string_lossy().into(), None).unwrap();
    assert_eq!(recorder.0.lock().unwrap().len(), before);
}

/// Two engines (two app documents, or the app and another process) of the
/// same package under one journal root (#538): B lists A's export while it
/// runs and once it completed, and B's `cancel_job` of it is refused while it
/// runs and `false` once it is terminal. B's root is set before it opens the
/// package: the journal applies to later sessions.
#[test]
fn engine_job_list_includes_journaled_jobs_of_another_engine() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let a = engine_with_square(dir.path());
    let package = dir.path().join("shared.bcarto");
    a.save_package(package.to_string_lossy().into()).unwrap();
    a.set_job_journal_directory(Some(root.to_string_lossy().into()));
    let b = Engine::new();
    b.set_job_journal_directory(Some(root.to_string_lossy().into()));
    b.open_package(package.to_string_lossy().into()).unwrap();
    assert_eq!(a.document_id(), b.document_id());
    assert!(b.job_list().is_empty());

    let path = dir.path().join("shared.png");
    let job = a.prepare_raster_export(tall_png()).unwrap();
    let (reached_tx, reached) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let listener: Arc<dyn ExportListener> = Arc::new(Gated {
        reached: Mutex::new(Some(reached_tx)),
        release: Mutex::new(release_rx),
    });
    let (done_tx, outcome) = mpsc::channel();
    let target = path.to_string_lossy().into_owned();
    std::thread::spawn(move || {
        let _ = done_tx.send(job.run(target, Some(listener)));
    });
    reached
        .recv_timeout(Duration::from_secs(5))
        .expect("the export starts");
    let seen = b.job_list();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].state, JobState::Running);
    assert_eq!(seen[0].label, "Export shared.png");
    assert!(
        b.job_admission_snapshot().jobs.is_empty(),
        "host admission counts exclude another engine's journal records"
    );
    let id = seen[0].id.clone();
    assert_eq!(a.job_record(id.clone()).unwrap().state, JobState::Running);
    let refused = b.cancel_job(id.clone()).unwrap_err().to_string();
    assert!(refused.contains("another process"), "{refused}");

    release.send(()).unwrap();
    outcome
        .recv_timeout(Duration::from_secs(5))
        .expect("the export ends")
        .unwrap();
    let record = b.job_record(id.clone()).expect("B reads A's record");
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.outputs[0].path, path.to_string_lossy());
    assert_eq!(b.job_list().len(), 1);
    assert!(!b.cancel_job(id).unwrap(), "already finished");
}

/// A Swift-style admission hook (#325): decides from its own state, never
/// calls the engine, and records what it was asked.
struct Policy {
    answer: Mutex<Admission>,
    asked: Mutex<Vec<(JobAdmissionRequest, usize)>>,
}

impl Policy {
    fn new(answer: Admission) -> Arc<Self> {
        Arc::new(Policy {
            answer: Mutex::new(answer),
            asked: Mutex::new(Vec::new()),
        })
    }
}

impl JobAdmission for Policy {
    fn registration_aborted(&self, _request: JobAdmissionRequest) {}
    fn admit(&self, request: JobAdmissionRequest, live: Vec<JobRecord>) -> Admission {
        self.asked.lock().unwrap().push((request, live.len()));
        self.answer.lock().unwrap().clone()
    }
}

#[test]
fn admission_hook_holds_an_export_until_release_job() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine_with_square(dir.path());
    let policy = Policy::new(Admission::Hold);
    engine.set_job_admission(Some(policy.clone()));
    let path = dir.path().join("held.png");
    let job = engine.prepare_raster_export(tall_png()).unwrap();
    let (done_tx, outcome) = mpsc::channel();
    let target = path.to_string_lossy().into_owned();
    std::thread::spawn(move || {
        let _ = done_tx.send(job.run(target, None));
    });
    // The export registers and stays queued while held.
    let held = (0..500)
        .find_map(|_| {
            let found = exports(&engine).into_iter().next();
            if found.is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            found
        })
        .expect("the export registers");
    assert_eq!(held.state, JobState::Queued);
    assert!(
        outcome.recv_timeout(Duration::from_millis(200)).is_err(),
        "a held export does not run"
    );
    assert_eq!(
        engine.job_record(held.id.clone()).unwrap().state,
        JobState::Queued
    );
    {
        let asked = policy.asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        let (request, live) = &asked[0];
        assert_eq!(request.kind, JobKind::Export);
        assert_eq!(request.operation_id.as_deref(), Some("export.raster.run"));
        assert_eq!(request.label, "Export held.png");
        assert_eq!(request.job_id, held.id);
        assert_eq!(
            request.registry_id,
            engine.job_admission_snapshot().registry_id
        );
        assert!(!request.inline);
        assert_eq!(*live, 0);
    }
    assert!(engine.release_job(held.id.clone()));
    assert!(!engine.release_job(held.id.clone()), "released once");
    assert!(!engine.release_job("not-a-job".into()));
    outcome
        .recv_timeout(Duration::from_secs(10))
        .expect("the released export ends")
        .expect("the released export completes");
    assert_eq!(
        engine.job_record(held.id).unwrap().state,
        JobState::Completed
    );
    assert!(path.exists());
}

mod admission_snapshot;
mod terrain_native;

#[test]
fn admission_hook_refuses_and_an_inline_hold_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine_with_square(dir.path());
    let policy = Policy::new(Admission::Refuse {
        reason: "memory pressure critical".into(),
    });
    engine.set_job_admission(Some(policy.clone()));
    let out = dir.path().join("refused.png");
    let refused = engine
        .prepare_raster_export(tall_png())
        .unwrap()
        .run(out.to_string_lossy().into(), None);
    let message = format!("{:?}", refused.expect_err("refused"));
    assert!(message.contains("memory pressure critical"), "{message}");
    assert!(exports(&engine).is_empty(), "a refused job is not recorded");
    assert!(!out.exists());
    // An inline job (it runs under the engine lock) cannot wait: the
    // registry refuses a Hold of it rather than block.
    *policy.answer.lock().unwrap() = Admission::Hold;
    let inline = engine.job_registry().register(
        core::JobSpec::import("data.import.raster", core::JobRequest::default()).run_inline(),
    );
    match inline {
        Err(core::SessionError::JobRefused { reason }) => {
            assert!(reason.contains("inline"), "{reason}")
        }
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("an inline hold must be refused"),
    }
    let asked = policy.asked.lock().unwrap();
    let (last, _) = asked.last().unwrap();
    assert!(last.inline);
    assert_eq!(last.kind, JobKind::Import);
}

#[test]
fn admission_hook_survives_session_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine_with_square(dir.path());
    let policy = Policy::new(Admission::Admit);
    engine.set_job_admission(Some(policy.clone()));
    engine.new_project("Second".into()).unwrap();
    let square = dir.path().join("square.geojson");
    engine
        .import_vector(square.to_string_lossy().into(), None)
        .unwrap();
    let out = dir.path().join("second.png");
    engine
        .prepare_raster_export(tall_png())
        .unwrap()
        .run(out.to_string_lossy().into(), None)
        .unwrap();
    // The import (an inline import job since #505) and the export.
    assert_eq!(
        policy.asked.lock().unwrap().len(),
        2,
        "the new session asks"
    );
    engine.set_job_admission(None);
    engine
        .prepare_raster_export(tall_png())
        .unwrap()
        .run(out.to_string_lossy().into(), None)
        .unwrap();
    assert_eq!(
        policy.asked.lock().unwrap().len(),
        2,
        "None admits without asking"
    );
}

/// The export sheet's listener (`ExportProgressRelay`): Cancel sets a flag
/// that `progress` and `cancel_requested` read.
#[derive(Default)]
struct Relay {
    cancelled: std::sync::atomic::AtomicBool,
    progressed: std::sync::atomic::AtomicBool,
}

impl ExportListener for Relay {
    fn progress(&self, _done: u32, _total: u32) -> bool {
        self.progressed
            .store(true, std::sync::atomic::Ordering::Release);
        !self.cancel_requested()
    }

    fn cancel_requested(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Acquire)
    }
}

fn first_job(engine: &Engine) -> JobRecord {
    (0..500)
        .find_map(|_| {
            let found = exports(engine).into_iter().next();
            if found.is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            found
        })
        .expect("the export registers")
}

/// A job #325 holds is cancelled by the same cancel the UI sends (the
/// listener's flag for an SVG or raster export), at once: no release, no
/// file, `queued → cancelled`.
#[test]
fn a_held_export_is_cancelled_through_its_listener() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine_with_square(dir.path());
    let recorder = Arc::new(Recorder::default());
    engine.set_job_observer(Some(recorder.clone()));
    engine.set_job_admission(Some(Policy::new(Admission::Hold)));
    let path = dir.path().join("held.png");
    let job = engine.prepare_raster_export(tall_png()).unwrap();
    let relay = Arc::new(Relay::default());
    let listener: Arc<dyn ExportListener> = relay.clone();
    let (done_tx, outcome) = mpsc::channel();
    let target = path.to_string_lossy().into_owned();
    std::thread::spawn(move || {
        let _ = done_tx.send(job.run(target, Some(listener)));
    });
    let held = first_job(&engine);
    assert_eq!(held.state, JobState::Queued);
    assert!(outcome.recv_timeout(Duration::from_millis(100)).is_err());
    relay
        .cancelled
        .store(true, std::sync::atomic::Ordering::Release);
    let result = outcome
        .recv_timeout(Duration::from_secs(2))
        .expect("cancel does not wait for a release");
    assert!(result.is_err(), "cancelled");
    assert!(!path.exists());
    assert!(!relay.progressed.load(std::sync::atomic::Ordering::Acquire));
    let record = engine.job_record(held.id.clone()).unwrap();
    assert_eq!(record.state, JobState::Cancelled);
    assert!(record.cancel_requested);
    assert_eq!(
        recorder.states(&held.id),
        [JobState::Queued, JobState::Cancelled]
    );
    assert!(!engine.release_job(held.id), "no longer held");
}

/// The same for a map export, whose Cancel is `MapExportControl.cancel`
/// (a terrain import's `TerrainOperationControl.cancel` works the same
/// way): `prepare_captured_map_export` ends as cancelled while held.
#[test]
fn a_held_map_export_is_cancelled_through_its_control() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine_with_square(dir.path());
    let recorder = Arc::new(Recorder::default());
    engine.set_job_observer(Some(recorder.clone()));
    let policy = Policy::new(Admission::Hold);
    engine.set_job_admission(Some(policy.clone()));
    let control = crate::MapExportControl::new().unwrap();
    let capture = engine
        .capture_map_raster_export(tall_png(), None, control.clone())
        .unwrap();
    let id = capture.job_id();
    assert_eq!(policy.asked.lock().unwrap().len(), 1);
    let (done_tx, outcome) = mpsc::channel();
    let preparer = engine.clone();
    std::thread::spawn(move || {
        let _ = done_tx.send(preparer.prepare_captured_map_export(capture).map(|_| ()));
    });
    assert!(
        outcome.recv_timeout(Duration::from_millis(100)).is_err(),
        "a held map export does not prepare"
    );
    assert_eq!(
        engine.job_record(id.clone()).unwrap().state,
        JobState::Queued
    );
    control.cancel();
    let result = outcome
        .recv_timeout(Duration::from_secs(2))
        .expect("cancel does not wait for a release");
    let message = format!("{:?}", result.expect_err("cancelled"));
    assert!(message.to_lowercase().contains("cancel"), "{message}");
    assert_eq!(
        engine.job_record(id.clone()).unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(
        recorder.states(&id),
        [JobState::Queued, JobState::Cancelled]
    );
}

/// The same for a page range exported to one PDF (#901): Cancel in the
/// page export sheet sets the listener's flag, and the held
/// `export.pages.run` job ends as cancelled without a release.
#[test]
fn a_held_pages_export_is_cancelled_through_its_listener() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new();
    for size in [[144.0, 72.0], [72.0, 144.0]] {
        engine
            .page_add(serde_json::json!({ "size_pt": size }).to_string())
            .unwrap();
    }
    let recorder = Arc::new(Recorder::default());
    engine.set_job_observer(Some(recorder.clone()));
    engine.set_job_admission(Some(Policy::new(Admission::Hold)));
    let path = dir.path().join("held.pdf");
    let job = engine.prepare_pages_export("all".into(), false).unwrap();
    let relay = Arc::new(Relay::default());
    let listener: Arc<dyn ExportListener> = relay.clone();
    let (done_tx, outcome) = mpsc::channel();
    let target = path.to_string_lossy().into_owned();
    std::thread::spawn(move || {
        let _ = done_tx.send(job.run(target, Some(listener)));
    });
    let held = first_job(&engine);
    assert_eq!(held.operation_id.as_deref(), Some("export.pages.run"));
    assert_eq!(held.state, JobState::Queued);
    assert!(outcome.recv_timeout(Duration::from_millis(100)).is_err());
    relay
        .cancelled
        .store(true, std::sync::atomic::Ordering::Release);
    let result = outcome
        .recv_timeout(Duration::from_secs(2))
        .expect("cancel does not wait for a release");
    assert!(result.is_err(), "cancelled");
    assert!(!path.exists());
    assert!(!relay.progressed.load(std::sync::atomic::Ordering::Acquire));
    let record = engine.job_record(held.id.clone()).unwrap();
    assert_eq!(record.state, JobState::Cancelled);
    assert_eq!(
        recorder.states(&held.id),
        [JobState::Queued, JobState::Cancelled]
    );
    assert!(!engine.release_job(held.id), "no longer held");
}

#[test]
fn retired_native_registration_cannot_clear_or_cancel_newer_same_registry_owner() {
    let engine = Engine::new();
    let old_observer = Arc::new(Recorder::default());
    let old = engine.attach_job_registration(Some(old_observer), None);
    old.retire();
    let new_observer = Arc::new(Recorder::default());
    let new = engine.attach_job_registration(Some(new_observer.clone()), None);
    let registry = engine.job_registry();
    let handle = match registry
        .register(core::JobSpec::export(
            "export.raster.run",
            core::JobRequest::default(),
        ))
        .unwrap()
    {
        core::JobTicket::New(handle) => handle,
        core::JobTicket::Existing(_) => panic!("new fixture job"),
    };
    let id = handle.id().to_string();
    let old_snapshot = old.job_retirement_snapshots();
    assert!(old_snapshot.iter().all(|snapshot| snapshot.jobs.is_empty()
        && snapshot.physical_live_job_ids.is_empty()
        && snapshot.settled));
    assert!(
        old.clear_hooks(),
        "unrelated new owner must not retain old ledger"
    );
    assert!(old.cancel_job(id.clone()).is_err());
    assert!(!old.release_job(id.clone()));
    assert_eq!(
        new.job_retirement_snapshots()[0].physical_live_job_ids,
        vec![id.clone()]
    );
    handle.start().unwrap();
    handle.finish(Ok(()), vec![], None).unwrap();
    assert_eq!(
        new_observer.states(&id),
        vec![JobState::Queued, JobState::Running, JobState::Completed]
    );
    new.retire();
    assert!(new.clear_hooks());
    assert!(matches!(
        registry.register(core::JobSpec::export(
            "export.raster.run",
            core::JobRequest::default()
        )),
        Err(core::SessionError::JobRefused { .. })
    ));
}

#[test]
fn native_registration_retains_prior_registry_and_close_never_waits_for_entered_session() {
    let engine = Engine::new();
    let receipt = engine.attach_job_registration(None, None);
    let first = receipt.job_admission_snapshot().registry_id;
    let project = engine.project_json().unwrap();
    engine.new_project("Real replacement".into()).unwrap();
    let before_close = receipt.job_retirement_snapshots();
    assert_eq!(before_close.len(), 1);
    assert_ne!(before_close[0].registry_id, first);
    let (entered, reached) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let worker_engine = engine.clone();
    let worker = std::thread::spawn(move || {
        worker_engine.with_infallible(|session| {
            entered.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(10)).unwrap();
            session.load_project_json(&project).unwrap();
        })
    });
    reached.recv_timeout(Duration::from_secs(10)).unwrap();
    let closing = receipt.clone();
    let (closed, ack) = mpsc::channel();
    let close = std::thread::spawn(move || {
        closing.retire();
        closed.send(()).unwrap();
    });
    let immediate = ack.recv_timeout(Duration::from_secs(2)).is_ok();
    release.send(()).unwrap();
    close.join().unwrap();
    worker.join().unwrap();
    assert!(
        immediate,
        "close must not wait for an entered Session worker"
    );
    assert_eq!(
        receipt.job_retirement_snapshots().len(),
        1,
        "retired receipt cannot follow late equal-UUID replacement"
    );
    assert!(receipt.clear_hooks());
    // Even the late replacement inherited the retired owner tombstone.
    assert!(matches!(
        engine.job_registry().register(core::JobSpec::export(
            "export.raster.run",
            core::JobRequest::default()
        )),
        Err(core::SessionError::JobRefused { .. })
    ));
    let fresh = engine.attach_job_registration(None, None);
    assert_ne!(fresh.job_admission_snapshot().registry_id, first);
    assert_eq!(fresh.job_retirement_snapshots().len(), 1);
}

#[test]
fn native_registration_metadata_stays_bounded_across_many_same_uuid_and_new_replacements() {
    let engine = Engine::new();
    let receipt = engine.attach_job_registration(Some(Arc::new(Recorder::default())), None);
    let project = engine.project_json().unwrap();
    for index in 0..48 {
        if index % 2 == 0 {
            engine.load_project_json(project.clone()).unwrap();
        } else {
            engine.new_project(format!("Replacement {index}")).unwrap();
        }
        let snapshots = receipt.job_retirement_snapshots();
        assert_eq!(
            snapshots.len(),
            1,
            "quiescent old metadata must not accumulate"
        );
        assert!(snapshots[0].settled && snapshots[0].physical_live_job_ids.is_empty());
    }
    receipt.retire();
    assert!(receipt.clear_hooks());
}
