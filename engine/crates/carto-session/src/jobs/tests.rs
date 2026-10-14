//! The job registry over real exports and imports (#497). Every wait on a
//! worker is bounded (`recv_timeout`), never a fixed sleep before a cancel.

use super::*;
use crate::map_export::{ExportCommitState, MapExportControl, MapExportFormat, MapExportOptions};
use crate::{Bbox, ExportSize, RasterExportOptions, RasterFormat};
use carto_terrain::TerrainReadControl;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(5);

const SQUARE: &str = r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
    "properties": {}, "geometry": {"type": "Polygon",
    "coordinates": [[[0, 0], [30, 0], [30, 30], [0, 30], [0, 0]]]}}]}"#;

/// The Rust fake observer: every event, in delivery order.
#[derive(Default)]
struct Recorder(Mutex<Vec<JobEvent>>);

impl JobObserver for Recorder {
    fn job_event(&self, event: &JobEvent) {
        self.0.lock().unwrap().push(event.clone());
    }
}

impl Recorder {
    fn events(&self) -> Vec<JobEvent> {
        self.0.lock().unwrap().clone()
    }

    fn states(&self, id: &JobId) -> Vec<JobState> {
        let mut states: Vec<JobState> = Vec::new();
        for event in self.events().iter().filter(|e| &e.job.id == id) {
            if states.last() != Some(&event.job.state) {
                states.push(event.job.state);
            }
        }
        states
    }
}

fn observed(session: &Session) -> Arc<Recorder> {
    let recorder = Arc::new(Recorder::default());
    session.set_job_observer(Some(recorder.clone()));
    recorder
}

fn square_session(dir: &Path) -> Session {
    let path = dir.join("square.geojson");
    std::fs::write(&path, SQUARE).unwrap();
    let mut session = Session::new("jobs");
    session.import_vector(&path, None).unwrap();
    session
}

fn png_options() -> RasterExportOptions {
    RasterExportOptions {
        format: RasterFormat::Png,
        size: ExportSize::Pixels {
            width: 64,
            height: 64,
            dpi: 72.0,
        },
        ..RasterExportOptions::default()
    }
}

fn assert_increasing(events: &[JobEvent]) {
    for pair in events.windows(2) {
        assert!(
            pair[0].sequence < pair[1].sequence,
            "sequence {} then {}",
            pair[0].sequence,
            pair[1].sequence
        );
    }
}

fn new_handle(ticket: JobTicket) -> JobHandle {
    match ticket {
        JobTicket::New(handle) => handle,
        JobTicket::Existing(record) => panic!("expected a new job, got {record:?}"),
    }
}

#[test]
fn raster_export_job_reports_queued_running_completed_with_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let session = square_session(dir.path());
    let recorder = observed(&session);
    let path = dir.path().join("map.png");
    let mut job = session.prepare_raster_export(&png_options()).unwrap();
    job.tile = 16;
    let handle = new_handle(
        session
            .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
            .unwrap(),
    );
    let id = handle.id().clone();
    assert_eq!(
        session.job_record(id.as_str()).unwrap().state,
        JobState::Queued
    );
    let mut heard = Vec::new();
    let export = job
        .run_job(handle, &path, &mut |p| {
            heard.push(p.done_rows);
            true
        })
        .unwrap();
    assert_eq!(heard, [1, 2, 3, 4], "the listener still hears every strip");
    assert_eq!(export.files, std::slice::from_ref(&path));
    assert_eq!(
        recorder.states(&id),
        [JobState::Queued, JobState::Running, JobState::Completed]
    );
    let events = recorder.events();
    assert_increasing(&events);
    let progress: Vec<_> = events
        .iter()
        .filter_map(|e| e.job.progress.clone())
        .map(|p| (p.stage, p.done, p.total))
        .collect();
    assert_eq!(progress.last(), Some(&("strips".to_string(), 4, Some(4))));
    let record = session.job_record(id.as_str()).unwrap();
    assert_eq!(record.kind, JobKind::Export);
    assert_eq!(record.operation_id.as_deref(), Some("export.raster.run"));
    assert_eq!(
        record.outputs,
        [JobOutput {
            path: path.clone(),
            published: true
        }]
    );
    // Only the terminal event carries outputs.
    assert!(
        events[..events.len() - 1]
            .iter()
            .all(|e| e.job.outputs.is_empty())
    );
    // The event is the record flattened, with its sequence.
    let json = serde_json::to_value(events.last().unwrap()).unwrap();
    assert_eq!(json["state"], "completed");
    assert_eq!(json["kind"], "export");
    assert_eq!(json["id"], id.as_str());
    assert!(json["sequence"].is_u64());
    assert!(json["outputs"][0]["published"].as_bool().unwrap());

    // The session's own export entry points are jobs too.
    let svg = dir.path().join("map.svg");
    session
        .export_svg(&svg, 100, 100, &crate::SvgExportOptions::default())
        .unwrap();
    let records = session.job_list();
    let last = records.last().unwrap();
    assert_eq!(last.operation_id.as_deref(), Some("export.svg.run"));
    assert_eq!(last.label, "Export map.svg");
    assert_eq!(last.state, JobState::Completed);
    assert_eq!(last.outputs[0].path, svg);
}

#[test]
fn cancel_is_acknowledged_before_teardown_and_leaves_no_file_or_late_event() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = square_session(dir.path());
    let recorder = observed(&session);
    let path = dir.path().join("cancelled.png");
    let mut job = session.prepare_raster_export(&png_options()).unwrap();
    job.tile = 16;
    let handle = new_handle(
        session
            .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
            .unwrap(),
    );
    let id = handle.id().clone();
    let (at_strip, reached) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let (done, result) = mpsc::channel();
    let worker_path = path.clone();
    std::thread::spawn(move || {
        let outcome = job.run_job(handle, &worker_path, &mut |p| {
            if p.done_rows == 1 {
                at_strip.send(()).unwrap();
                released
                    .recv_timeout(WAIT)
                    .expect("the test releases the worker");
            }
            true
        });
        let _ = done.send(outcome);
    });
    reached
        .recv_timeout(WAIT)
        .expect("the export reaches strip 1");
    assert!(session.cancel_job(id.as_str()).unwrap(), "acknowledged");
    let acknowledged = session.job_record(id.as_str()).unwrap();
    assert_eq!(acknowledged.state, JobState::Cancelling);
    assert!(acknowledged.cancel_requested);
    assert!(path.exists(), "teardown has not run yet");
    // A second cancel is still acknowledged and changes nothing.
    assert!(session.cancel_job(id.as_str()).unwrap());
    release.send(()).unwrap();
    let outcome = result.recv_timeout(WAIT).expect("the export ends");
    assert!(
        matches!(outcome, Err(SessionError::Cancelled)),
        "{outcome:?}"
    );
    let record = session.job_record(id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Cancelled);
    assert!(record.outputs.is_empty());
    assert!(!path.exists(), "the partial image is deleted");
    assert_eq!(
        recorder.states(&id),
        [
            JobState::Queued,
            JobState::Running,
            JobState::Cancelling,
            JobState::Cancelled
        ]
    );
    assert_increasing(&recorder.events());
    // Cancelling a finished job is refused, an unknown one an error.
    assert!(!session.cancel_job(id.as_str()).unwrap());
    assert!(matches!(
        session.cancel_job("no-such-job"),
        Err(SessionError::JobNotFound(_))
    ));

    // A terminal record never changes: late progress and a late finish of a
    // job cancelled while queued are ignored, and emit nothing.
    let late = new_handle(
        session
            .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
            .unwrap(),
    );
    assert!(session.cancel_job(late.id().as_str()).unwrap());
    let cancelled = session.job_record(late.id().as_str()).unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled, "queued: at once");
    let before = recorder.events().len();
    assert!(!late.progress("strips", 1, Some(4)));
    assert!(matches!(late.start(), Err(SessionError::Cancelled)));
    let late_id = late.id().clone();
    late.finish(Ok(()), published(std::slice::from_ref(&path)), None)
        .unwrap();
    assert_eq!(session.job_record(late_id.as_str()).unwrap(), cancelled);
    assert_eq!(recorder.events().len(), before, "no late event");
}

#[test]
fn retried_idempotency_key_returns_the_existing_job_and_writes_one_file() {
    let dir = tempfile::tempdir().unwrap();
    let session = square_session(dir.path());
    let path = dir.path().join("once.png");
    let request = || JobRequest {
        idempotency_key: Some("op:3f0c:1".into()),
        label: Some("Export once.png".into()),
    };
    let mut writes = 0;
    let mut export = || -> JobRecord {
        let spec = JobSpec::export("export.raster.run", request());
        match session.register_job(spec).unwrap() {
            JobTicket::New(handle) => {
                writes += 1;
                let id = handle.id().clone();
                session
                    .prepare_raster_export(&png_options())
                    .unwrap()
                    .run_job(handle, &path, &mut |_| true)
                    .unwrap();
                session.job_record(id.as_str()).unwrap()
            }
            JobTicket::Existing(record) => record,
        }
    };
    let first = export();
    std::fs::remove_file(&path).unwrap();
    let retried = export();
    assert_eq!(writes, 1, "one job");
    assert_eq!(retried, first, "the recorded outcome");
    assert!(!path.exists(), "the retry wrote nothing");
    assert_eq!(first.idempotency_key.as_deref(), Some("op:3f0c:1"));
    assert_eq!(first.label, "Export once.png");
    assert_eq!(session.job_list().len(), 1);

    // A live job with the key is returned too, still queued.
    let live = JobRequest {
        idempotency_key: Some("op:3f0c:2".into()),
        label: None,
    };
    let handle = new_handle(
        session
            .register_job(JobSpec::export("export.raster.run", live.clone()))
            .unwrap(),
    );
    match session
        .register_job(JobSpec::export("export.raster.run", live))
        .unwrap()
    {
        JobTicket::Existing(record) => {
            assert_eq!(&record.id, handle.id());
            assert_eq!(record.state, JobState::Queued);
        }
        JobTicket::New(_) => panic!("a second job for one key"),
    }
    drop(handle);
}

/// Refuses imports, holds exports.
struct Gate;

impl JobAdmission for Gate {
    fn admit(&self, spec: &JobSpec, live: &[JobRecord]) -> Admission {
        match spec.kind {
            JobKind::Import => Admission::Refuse {
                reason: format!("{} jobs already live", live.len()),
            },
            _ => Admission::Hold,
        }
    }
}

#[test]
fn admission_hook_can_refuse_and_hold_a_job() {
    let session = Session::new("admission");
    session.set_job_admission(Some(Arc::new(Gate)));
    let refused =
        session.register_job(JobSpec::import("data.raster.import", JobRequest::default()));
    match refused {
        Err(SessionError::JobRefused { reason }) => assert_eq!(reason, "0 jobs already live"),
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("the hook refused it"),
    }
    assert!(session.job_list().is_empty(), "a refused job is no record");

    let handle = new_handle(
        session
            .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
            .unwrap(),
    );
    let id = handle.id().clone();
    let registry = session.jobs();
    let (started, start) = mpsc::channel();
    std::thread::spawn(move || {
        let outcome = handle.start();
        let _ = started.send((outcome, handle));
    });
    assert!(
        start.recv_timeout(Duration::from_millis(200)).is_err(),
        "a held job does not start"
    );
    assert_eq!(
        registry.record(id.as_str()).unwrap().state,
        JobState::Queued
    );
    assert!(registry.release(id.as_str()));
    let (outcome, handle) = start.recv_timeout(WAIT).expect("released");
    outcome.unwrap();
    assert_eq!(
        registry.record(id.as_str()).unwrap().state,
        JobState::Running
    );
    assert!(!registry.release(id.as_str()), "no longer held");
    handle.finish(Ok(()), Vec::new(), None).unwrap();

    // A held job cancelled before release never starts.
    let held = new_handle(
        session
            .register_job(JobSpec::export("export.svg.run", JobRequest::default()))
            .unwrap(),
    );
    let held_id = held.id().clone();
    let (started, start) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = started.send(held.start());
    });
    assert!(registry.cancel(held_id.as_str()).unwrap());
    let outcome = start.recv_timeout(WAIT).expect("cancel wakes start");
    assert!(matches!(outcome, Err(SessionError::Cancelled)));
    assert_eq!(
        registry.record(held_id.as_str()).unwrap().state,
        JobState::Cancelled
    );
    session.set_job_admission(None);
    assert!(
        session
            .register_job(JobSpec::import("data.raster.import", JobRequest::default()))
            .is_ok()
    );
}

fn map_options() -> MapExportOptions {
    MapExportOptions {
        size: ExportSize::Pixels {
            width: 32,
            height: 32,
            dpi: 72.,
        },
        extent: Some(Bbox::new(0., 0., 32., 32.)),
        format: MapExportFormat::Raster {
            format: RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: false,
        },
        terrain_layer: None,
    }
}

fn map_control() -> MapExportControl {
    MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap())
}

#[test]
fn map_export_cancel_before_prepare_ends_cancelled_without_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = square_session(dir.path());
    let recorder = observed(&session);
    let control = map_control();
    let capture = match session
        .capture_map_export_job(map_options(), &control, JobRequest::default())
        .unwrap()
    {
        Started::New(capture) => capture,
        Started::Existing(record) => panic!("{record:?}"),
    };
    let id = capture.job_id().unwrap().clone();
    assert_eq!(
        session.job_record(id.as_str()).unwrap().state,
        JobState::Queued
    );
    assert!(session.cancel_job(id.as_str()).unwrap());
    assert!(
        control.terrain().check_cancelled().is_err(),
        "the job's cancel reaches the export control"
    );
    let record = session.job_record(id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Cancelled);
    let events = recorder.events().len();
    assert!(capture.prepare().is_err());
    assert_eq!(session.job_record(id.as_str()).unwrap(), record);
    assert_eq!(recorder.events().len(), events, "no late event");
    assert!(record.outputs.is_empty());
    assert_eq!(control.terrain().used_bytes(), 0);
    assert_eq!(
        recorder.states(&id),
        [JobState::Queued, JobState::Cancelled]
    );

    // A full run goes queued → running (prepare, rows) → completed with the
    // published file.
    let control = map_control();
    let path = dir.path().join("map.png");
    let job = session
        .finish_map_export(
            session
                .capture_map_export(map_options(), &control)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap();
    let id = job.job_id().unwrap().clone();
    let result = job.run(&path, &mut |_| true);
    assert_eq!(result.publication.state, ExportCommitState::Committed);
    let record = session.job_record(id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.outputs, published(std::slice::from_ref(&path)));
    let stages: Vec<String> = recorder
        .events()
        .iter()
        .filter(|e| e.job.id == id)
        .filter_map(|e| e.job.progress.as_ref().map(|p| p.stage.clone()))
        .collect();
    assert_eq!(stages.first().map(String::as_str), Some("prepare"));
    assert_eq!(stages.last().map(String::as_str), Some("rows"));

    // Cancelled from the listener (the app's path): cancelled, not failed.
    let control = map_control();
    let target = dir.path().join("kept.png");
    std::fs::write(&target, b"existing").unwrap();
    let job = session
        .finish_map_export(
            session
                .capture_map_export(map_options(), &control)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap();
    let id = job.job_id().unwrap().clone();
    let result = job.run(&target, &mut |_| false);
    assert!(result.cancelled);
    assert_eq!(std::fs::read(&target).unwrap(), b"existing");
    let record = session.job_record(id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Cancelled);
    assert!(record.outputs.is_empty());
}

#[test]
fn recovery_required_publication_is_unknown_effect() {
    let dir = tempfile::tempdir().unwrap();
    let session = Session::new("recovery");
    let recorder = observed(&session);
    let handle = new_handle(
        session
            .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
            .unwrap(),
    );
    handle.start().unwrap();
    let id = handle.id().clone();
    let files = vec![dir.path().join("map.pgw")];
    let recovery = dir.path().join(".carto-export-x");
    crate::map_export::record_outcome(
        handle,
        &crate::map_export::recovery_required_result(files.clone(), recovery.clone()),
    );
    let record = session.job_record(id.as_str()).unwrap();
    assert_eq!(record.state, JobState::UnknownEffect);
    assert_eq!(record.recovery_directory, Some(recovery));
    assert_eq!(record.outputs, published(&files));
    assert!(record.diagnostic.unwrap().contains("rollback failed"));
    assert_eq!(
        recorder.states(&id),
        [JobState::Queued, JobState::Running, JobState::UnknownEffect]
    );
}

/// A 32 × 32 GeoTIFF DEM in EPSG:3857.
fn dem(dir: &Path) -> std::path::PathBuf {
    use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
    let path = dir.join("dem.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 32, 32, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
        .unwrap();
    ds.set_geo_transform(&[0., 1., 0., 32., 0., -1.]).unwrap();
    ds.rasterband(1)
        .unwrap()
        .write((0, 0), (32, 32), &mut Buffer::new((32, 32), vec![1.; 1024]))
        .unwrap();
    ds.close().unwrap();
    path
}

fn terrain_spec(path: &Path) -> crate::terrain::TerrainImportSpec {
    use crate::terrain::*;
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(carto_core::terrain::VerticalUnit::Metres);
    TerrainImportSpec {
        sources: vec![source],
        ownership: crate::TerrainSourceOwnership::Linked,
        processing: TerrainGridRequest::SourceExtent {
            crs: carto_core::Crs::Epsg { code: 3857 },
            resolution_m: 1.,
        },
        preprocessing: initial_preprocessing(),
        map_scale_denominator: 25_000.,
        pipeline: None,
        parent: None,
        index: None,
    }
}

#[test]
fn prepared_imports_are_jobs_and_a_dropped_handle_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dem(dir.path());
    let mut session = Session::new("imports");
    session.project.crs = carto_core::Crs::Epsg { code: 3857 };
    let recorder = observed(&session);

    // A raster import is an inline job; a retry adds no second layer.
    let request = JobRequest {
        idempotency_key: Some("op:import:1".into()),
        label: None,
    };
    let import = |session: &mut Session| {
        session.import_prepared_raster_job(
            crate::prepare_raster_import(&path).unwrap(),
            Some("Heights"),
            request.clone(),
        )
    };
    let Started::New(layer) = import(&mut session).unwrap() else {
        panic!("a new import");
    };
    let Started::Existing(record) = import(&mut session).unwrap() else {
        panic!("the retry returns the recorded import");
    };
    assert_eq!(session.list_layers().len(), 1);
    assert_eq!(record.kind, JobKind::Import);
    assert_eq!(record.operation_id.as_deref(), Some("data.raster.import"));
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.label, "Import Heights");
    assert_eq!(
        record.result,
        Some(serde_json::json!({ "layer_id": layer.id }))
    );

    // A terrain import prepared and dropped uncommitted ends failed.
    let snapshot = session
        .snapshot_terrain_import_job(
            terrain_spec(&path),
            TerrainReadControl::new(64 << 20).unwrap(),
            JobRequest::default(),
        )
        .unwrap()
        .into_new()
        .unwrap();
    let dropped = snapshot.job_id().unwrap().clone();
    let prepared = snapshot.prepare().unwrap();
    assert_eq!(
        session.job_record(dropped.as_str()).unwrap().progress,
        Some(JobProgress {
            stage: "prepare".into(),
            done: 0,
            total: None
        })
    );
    drop(prepared);
    let record = session.job_record(dropped.as_str()).unwrap();
    assert_eq!(record.state, JobState::Failed);
    assert_eq!(
        record.diagnostic.as_deref(),
        Some("job handle dropped before completion")
    );

    // Committed, it completes with the new layer's id.
    let snapshot = session
        .snapshot_terrain_import(
            terrain_spec(&path),
            TerrainReadControl::new(64 << 20).unwrap(),
        )
        .unwrap();
    let id = snapshot.job_id().unwrap().clone();
    let prepared = snapshot.prepare().unwrap();
    let layer = session.commit_terrain_import(prepared, "Relief").unwrap();
    let record = session.job_record(id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.operation_id.as_deref(), Some("terrain.layer.import"));
    assert_eq!(
        record.result,
        Some(serde_json::json!({ "layer_id": layer.id }))
    );
    assert_eq!(
        recorder.states(&id),
        [JobState::Queued, JobState::Running, JobState::Completed]
    );

    // A cancelled import never adds its layer.
    let control = TerrainReadControl::new(64 << 20).unwrap();
    let snapshot = session
        .snapshot_terrain_import(terrain_spec(&path), control.clone())
        .unwrap();
    let id = snapshot.job_id().unwrap().clone();
    let prepared = snapshot.prepare().unwrap();
    assert!(session.cancel_job(id.as_str()).unwrap());
    assert!(
        control.check_cancelled().is_err(),
        "on_cancel reached the read control"
    );
    let layers = session.list_layers().len();
    assert!(session.commit_terrain_import(prepared, "Never").is_err());
    assert_eq!(session.list_layers().len(), layers);
    assert_eq!(
        session.job_record(id.as_str()).unwrap().state,
        JobState::Cancelled
    );
}

#[test]
fn closing_the_session_marks_live_jobs_unknown_effect() {
    let session = Session::new("closing");
    let recorder = observed(&session);
    let registry = session.jobs();
    let queued = new_handle(
        session
            .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
            .unwrap(),
    );
    let running = new_handle(
        session
            .register_job(JobSpec::import("data.raster.import", JobRequest::default()))
            .unwrap(),
    );
    running.start().unwrap();
    let finished = new_handle(
        session
            .register_job(JobSpec::export("export.svg.run", JobRequest::default()))
            .unwrap(),
    );
    let finished_id = finished.id().clone();
    finished.finish(Ok(()), Vec::new(), None).unwrap();
    let (queued_id, running_id) = (queued.id().clone(), running.id().clone());
    drop(session);
    let queued_record = registry.record(queued_id.as_str()).unwrap();
    assert_eq!(queued_record.state, JobState::Cancelled);
    let running_record = registry.record(running_id.as_str()).unwrap();
    assert_eq!(running_record.state, JobState::UnknownEffect);
    assert_eq!(
        running_record.diagnostic.as_deref(),
        Some("the session closed before the job finished")
    );
    assert_eq!(
        registry.record(finished_id.as_str()).unwrap().state,
        JobState::Completed
    );
    // Every job has a terminal event; later reports change nothing.
    let events = recorder.events();
    for id in [&queued_id, &running_id, &finished_id] {
        let last = events.iter().rev().find(|e| &e.job.id == id).unwrap();
        assert!(last.job.state.is_terminal(), "{id}");
    }
    // Closing does not stop detached work (an export outlives its session).
    assert!(running.progress("commit", 1, None));
    running.finish(Ok(()), Vec::new(), None).unwrap();
    drop(queued);
    assert_eq!(
        registry.record(running_id.as_str()).unwrap(),
        running_record
    );
    assert_eq!(registry.record(queued_id.as_str()).unwrap(), queued_record);
    assert_eq!(recorder.events().len(), events.len());
}

#[test]
fn fake_observer_receives_events_in_sequence_order() {
    let session = Session::new("order");
    let recorder = observed(&session);
    let (done, finished) = mpsc::channel();
    for worker in 0..4u64 {
        let handle = new_handle(
            session
                .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
                .unwrap(),
        );
        let done = done.clone();
        std::thread::spawn(move || {
            handle.start().unwrap();
            for step in 1..=50 {
                assert!(handle.progress("strips", step, Some(50)));
            }
            let _ = handle.finish(Ok(worker), Vec::new(), None);
            let _ = done.send(());
        });
    }
    for _ in 0..4 {
        finished.recv_timeout(WAIT).expect("a worker finishes");
    }
    let events = recorder.events();
    // 4 × (queued + running + 50 progress + completed).
    assert_eq!(events.len(), 4 * 53);
    assert_increasing(&events);
    assert_eq!(
        events.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        (events[0].sequence..events[0].sequence + 212).collect::<Vec<_>>(),
        "no event is lost or reordered"
    );
    for record in session.job_list() {
        assert_eq!(record.state, JobState::Completed);
        assert_eq!(record.progress.unwrap().done, 50);
    }
    // The ring keeps the last 64 terminal records.
    for _ in 0..TERMINAL_RECORDS {
        new_handle(
            session
                .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
                .unwrap(),
        )
        .finish(Ok(()), Vec::new(), None)
        .unwrap();
    }
    assert_eq!(session.job_list().len(), TERMINAL_RECORDS);
    session.set_job_observer(None);
    let quiet = recorder.events().len();
    let _ = session.register_job(JobSpec::export("export.raster.run", JobRequest::default()));
    assert_eq!(recorder.events().len(), quiet, "no observer, no event");
}

#[test]
fn job_schema_lists_records_and_defines_events() {
    let schema: serde_json::Value =
        serde_json::from_str(&JobRegistry::schema_file_contents()).unwrap();
    assert_eq!(schema["type"], "array");
    assert!(schema["$defs"]["JobRecord"].is_object());
    assert!(schema["$defs"]["JobEvent"].is_object());
}
