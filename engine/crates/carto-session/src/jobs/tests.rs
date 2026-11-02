//! The job registry over real exports and imports (#497). Every wait on a
//! worker is bounded (`recv_timeout`), never a fixed sleep before a cancel.

use super::*;
use crate::map_export::{ExportCommitState, MapExportControl, MapExportFormat, MapExportOptions};
use crate::{Bbox, ExportSize, RasterExportOptions, RasterFormat};
use carto_terrain::TerrainReadControl;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

// A hang guard, not a latency bound: every wait on it is for a spawned worker
// or an export strip that is deliberately held by the test. Under load from
// other builds a worker has taken more than 5 s to reach its first strip (#567).
const WAIT: Duration = Duration::from_secs(60);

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

#[test]
fn run_owned_cancel_cannot_borrow_same_uuid_replacement_registry_with_a_colliding_job_id() {
    let mut original = Session::new("Original owned work");
    let project = original.project_json().unwrap();
    let control = original
        .begin_agent_run(&original.document_id().to_string())
        .unwrap();
    let registry = original.jobs();
    let handle = new_handle(
        registry
            .register_for_agent(
                JobSpec::import("data.raster.import", JobRequest::default()),
                &control,
            )
            .unwrap(),
    );
    let id = handle.id().clone();
    let mut replacement = Session::new("Replacement");
    replacement.load_project_json(&project).unwrap();
    assert_eq!(replacement.document_id(), original.document_id());
    let new_registry = replacement.jobs();
    assert!(!Arc::ptr_eq(&registry, &new_registry));
    // A deterministic collision fixture proves routing uses registry ownership,
    // rather than relying on UUID job IDs being unlikely to collide.
    let mut record = registry.record(id.as_str()).unwrap();
    record.label = "Replacement's independent job".into();
    new_registry.shared.lock().insert(record, (None, false));
    original.load_project_json(&project).unwrap();
    assert!(
        control.is_stopped(),
        "actual same-UUID reload invalidates the old control"
    );
    // Stop's worker may already have cancelled the old queued job. Either way,
    // the explicit cleanup reports its real terminal state and never the new one.
    control.cancel_job(id.as_str()).unwrap();
    assert_eq!(
        registry.record(id.as_str()).unwrap().state,
        JobState::Cancelled
    );
    assert!(!control.cancel_job(id.as_str()).unwrap());
    assert_eq!(
        new_registry.record(id.as_str()).unwrap().state,
        JobState::Queued
    );
    assert!(matches!(
        control.cancel_job("unowned"),
        Err(SessionError::JobNotFound(_))
    ));
    assert!(
        new_registry.cancel(id.as_str()).unwrap(),
        "ordinary manual cancellation is unchanged"
    );
    assert_eq!(
        new_registry.record(id.as_str()).unwrap().state,
        JobState::Cancelled
    );
}

#[test]
fn prepared_registration_moves_large_metadata_and_events_without_copying_at_publication() {
    let observer = Arc::new(Recorder::default());
    let mut table = Table {
        observer: Some(observer),
        ..Default::default()
    };
    let label = "label".repeat(512 * 1024);
    let key = "retry".repeat(512 * 1024);
    let label_pointer = label.as_ptr();
    let key_pointer = key.as_ptr();
    let record = JobRecord {
        id: JobId::new(),
        kind: JobKind::Import,
        operation_id: Some("data.raster.import".into()),
        request_sha256: None,
        idempotency_key: Some(key),
        label,
        state: JobState::Queued,
        cancel_requested: false,
        progress: None,
        outputs: Vec::new(),
        result: None,
        diagnostic: None,
        recovery_directory: None,
    };
    let prepared = table.prepare_registration(record, None, false);
    let event = &prepared.event.targets[0].as_ref().unwrap().1;
    let event_label_pointer = event.job.label.as_ptr();
    let event_key_pointer = event.job.idempotency_key.as_ref().unwrap().as_ptr();
    let control = carto_core::command::CommitControl::default();
    let mut permit = control.admit().unwrap();
    let id = table.publish_registration(prepared);
    permit.published();
    drop(permit);
    let actual = &table.jobs[&id].record;
    assert_eq!(actual.label.as_ptr(), label_pointer);
    assert_eq!(
        actual.idempotency_key.as_ref().unwrap().as_ptr(),
        key_pointer
    );
    let published = &table.outbox[0].1;
    assert_eq!(published.job.label.as_ptr(), event_label_pointer);
    assert_eq!(
        published.job.idempotency_key.as_ref().unwrap().as_ptr(),
        event_key_pointer
    );
    assert_eq!(published.sequence, table.sequence);
    assert_eq!(published.job.label, actual.label);
    assert_eq!(published.job.idempotency_key, actual.idempotency_key);
    let mut running = actual.clone();
    running.state = JobState::Running;
    let event = table.prepare_job_event(running);
    let event_label_pointer = event.targets[0].as_ref().unwrap().1.job.label.as_ptr();
    let event_key_pointer = event.targets[0]
        .as_ref()
        .unwrap()
        .1
        .job
        .idempotency_key
        .as_ref()
        .unwrap()
        .as_ptr();
    let mut permit = control.admit().unwrap();
    table.jobs.get_mut(&id).unwrap().record.state = JobState::Running;
    table.publish_job_event(event);
    permit.published();
    drop(permit);
    let running = &table.outbox[1].1;
    assert_eq!(running.job.label.as_ptr(), event_label_pointer);
    assert_eq!(
        running.job.idempotency_key.as_ref().unwrap().as_ptr(),
        event_key_pointer
    );
    assert_eq!(running.sequence, table.sequence);
    assert_eq!(running.job.state, table.jobs[&id].record.state);
}

fn square_session(dir: &Path) -> Session {
    let path = dir.join("square.geojson");
    std::fs::write(&path, SQUARE).unwrap();
    let mut session = Session::new("jobs");
    session.import_vector(&path, None).unwrap();
    session
}

/// The session's jobs other than the fixture's own import: the plain
/// `import_vector` of [`square_session`] is a `data.vector.import` job
/// since #505.
fn listed(session: &Session) -> Vec<JobRecord> {
    session
        .job_list()
        .into_iter()
        .filter(|r| r.operation_id.as_deref() != Some("data.vector.import"))
        .collect()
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
    // Issued work may report its planned output; only verified completion
    // marks it published.
    assert!(
        events[..events.len() - 1].iter().all(|e| e
            .job
            .outputs
            .iter()
            .all(|output| !output.published))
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
    assert!(
        !path.exists(),
        "preparation stays private before final issuance"
    );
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
    assert_eq!(listed(&session).len(), 1);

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
    fn admit(
        &self,
        spec: &JobSpec,
        live: &[JobRecord],
        _identity: &JobAdmissionIdentity,
    ) -> Admission {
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
    // A closed registry takes no new job and keeps no observer: a job
    // object that outlived its session cannot reach it unseen.
    match registry.register(JobSpec::export("export.raster.run", JobRequest::default())) {
        Err(SessionError::JobRefused { reason }) => assert_eq!(reason, "session closed"),
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("a closed registry registered a job"),
    }
    registry.set_observer(Some(recorder.clone()));
    registry.reconcile_terrain_jobs(
        &[terrain_status(
            LayerId::new(),
            "late",
            TerrainRenderStage::Executing,
        )],
        |id| id.to_string(),
    );
    assert_eq!(recorder.events().len(), events.len());
    assert_eq!(registry.list().len(), 3);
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

/// A mirrored terrain status of `layer` for registry-level tests.
fn terrain_status(layer: LayerId, request: &str, stage: TerrainRenderStage) -> TerrainRenderStatus {
    TerrainRenderStatus {
        layer,
        generation: 1,
        request_id: request.to_string(),
        quality: carto_core::terrain::TerrainQuality::Preview,
        available_quality: None,
        displayed_quality: None,
        stage,
        compatible_fallback: false,
        diagnostic: None,
        statistics: None,
    }
}

/// The mirrored terrain render jobs.
fn terrain_jobs(session: &Session) -> Vec<JobRecord> {
    session
        .jobs()
        .list()
        .into_iter()
        .filter(|r| r.kind == JobKind::TerrainRender)
        .collect()
}

#[test]
fn terrain_churn_never_evicts_a_keyed_export_record() {
    let dir = tempfile::tempdir().unwrap();
    let session = square_session(dir.path());
    let path = dir.path().join("kept.png");
    let request = || JobRequest {
        idempotency_key: Some("op:run:1".into()),
        label: None,
    };
    let job = session.prepare_raster_export(&png_options()).unwrap();
    let Started::New(_) = job
        .run_registered(&session.jobs(), request(), &path, &mut |_| true)
        .unwrap()
    else {
        panic!("a new export");
    };
    let first = listed(&session)[0].clone();
    assert_eq!(first.state, JobState::Completed);
    assert_eq!(first.label, "Export kept.png");

    // A canvas pan or zoom per request: each supersedes the one before,
    // ending it cancelled. Far more than one ring's worth.
    let layer = LayerId::new();
    for n in 0..(TERMINAL_RECORDS * 2 + 5) {
        session.mirror_terrain_jobs(&[terrain_status(
            layer,
            &format!("canvas:{n}"),
            TerrainRenderStage::Executing,
        )]);
    }
    let terrain = terrain_jobs(&session);
    assert_eq!(
        terrain.len(),
        TERMINAL_RECORDS + 1,
        "the last 64 terrain records and the live one"
    );
    std::fs::remove_file(&path).unwrap();
    match session
        .prepare_raster_export(&png_options())
        .unwrap()
        .run_registered(&session.jobs(), request(), &path, &mut |_| true)
        .unwrap()
    {
        Started::Existing(record) => assert_eq!(record, first),
        Started::New(_) => panic!("the retry ran the export a second time"),
    }
    assert!(!path.exists(), "the retry wrote nothing");
    assert_eq!(session.job_record(first.id.as_str()), Some(first.clone()));
    // The list keeps the order jobs ended in: the export first (after the
    // fixture's own import, which ended before it).
    let all = session.jobs().list();
    let finished: Vec<_> = all
        .iter()
        .filter(|r| {
            r.state.is_terminal() && r.operation_id.as_deref() != Some("data.vector.import")
        })
        .collect();
    assert_eq!(finished[0].id, first.id);
}

#[test]
fn unkeyed_import_churn_preserves_keyed_export_and_import_retries() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = square_session(dir.path());
    let source = dir.path().join("square.geojson");
    let path = dir.path().join("kept.png");
    let request = |key: &str| JobRequest {
        idempotency_key: Some(key.into()),
        ..Default::default()
    };
    assert!(matches!(
        session
            .prepare_raster_export(&png_options())
            .unwrap()
            .run_registered(&session.jobs(), request("export:kept"), &path, &mut |_| {
                true
            })
            .unwrap(),
        Started::New(_)
    ));
    let export = listed(&session)[0].clone();
    let layer = session
        .import_vector_job(&source, Some("Keyed import"), request("import:kept"))
        .unwrap()
        .into_new()
        .unwrap();
    let import = session.existing_job(&request("import:kept")).unwrap();
    assert_eq!(import.result.as_ref().unwrap()["layer_id"], layer.id);
    let recorder = observed(&session);
    for n in 0..(TERMINAL_RECORDS * 2) {
        // Both public unkeyed routes register real inline import jobs.
        if n % 2 == 0 {
            session.import_vector(&source, None).unwrap();
        } else {
            session.import_file(&source, None).unwrap();
        }
    }
    let project = session.project_json().unwrap();
    let events = recorder.events();
    let completed: Vec<_> = events
        .iter()
        .filter(|event| event.job.state == JobState::Completed)
        .collect();
    assert_eq!(completed.len(), TERMINAL_RECORDS * 2);
    assert!(
        completed.iter().all(|event| {
            event.job.kind == JobKind::Import && event.job.idempotency_key.is_none()
        })
    );
    assert_increasing(&events);
    let records = session.jobs().list();
    assert_eq!(records.len(), TERMINAL_RECORDS + 2);
    assert_eq!(records[0], export);
    assert_eq!(records[1], import);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_file(&source).unwrap();

    match session
        .prepare_raster_export(&png_options())
        .unwrap()
        .run_registered(&session.jobs(), request("export:kept"), &path, &mut |_| {
            true
        })
        .unwrap()
    {
        Started::Existing(record) => assert_eq!(record, export),
        Started::New(_) => panic!("unkeyed imports caused a second export"),
    }
    match session
        .import_vector_job(&source, Some("Second import"), request("import:kept"))
        .unwrap()
    {
        Started::Existing(record) => assert_eq!(record, import),
        Started::New(_) => panic!("unkeyed imports caused a second keyed import"),
    }
    assert!(!path.exists(), "the export retry wrote nothing");
    assert_eq!(
        session.project_json().unwrap(),
        project,
        "no second import or revision"
    );
    assert_eq!(recorder.events(), events, "retries emitted no new job");
}

#[test]
fn keyed_unkeyed_and_canvas_windows_are_bounded_and_keep_live_jobs() {
    let session = Session::new("Independent terminal windows");
    let registry = session.jobs();
    let recorder = observed(&session);
    let queued = new_handle(
        registry
            .register(JobSpec::export(
                "export.raster.run",
                JobRequest {
                    idempotency_key: Some("live:key".into()),
                    ..Default::default()
                },
            ))
            .unwrap(),
    );
    let running = new_handle(
        registry
            .register(JobSpec::import("data.vector.import", JobRequest::default()))
            .unwrap(),
    );
    running.start().unwrap();
    let mut keyed = Vec::new();
    let mut unkeyed = Vec::new();
    let layer = LayerId::new();
    for n in 0..(TERMINAL_RECORDS * 2) {
        let request = JobRequest {
            // An empty but present key has the same retention guarantee.
            idempotency_key: Some(if n == TERMINAL_RECORDS * 2 - 1 {
                String::new()
            } else {
                format!("keyed:{n}")
            }),
            ..Default::default()
        };
        let spec = match n % 4 {
            0 => JobSpec::export("export.raster.run", request),
            1 => JobSpec::import("data.vector.import", request),
            2 => {
                let mut spec = JobSpec::import("terrain.pipeline.run", request);
                spec.kind = JobKind::Terrain;
                spec
            }
            _ => JobSpec::terrain_render(request),
        };
        let handle = new_handle(registry.register(spec).unwrap());
        let id = handle.id().clone();
        handle.start().unwrap();
        match n % 4 {
            0 => handle
                .finish(Ok(()), Vec::new(), Some(serde_json::json!({"index": n})))
                .unwrap(),
            1 => assert!(
                handle
                    .finish::<()>(
                        Err(SessionError::Other(format!("failed:{n}"))),
                        Vec::new(),
                        None
                    )
                    .is_err()
            ),
            2 => assert!(
                handle
                    .finish::<()>(Err(SessionError::Cancelled), Vec::new(), None)
                    .is_err()
            ),
            _ => handle.finish_unknown(format!("inspect:{n}"), Vec::new(), None),
        }
        keyed.push(registry.record(id.as_str()).unwrap());

        let mut spec = JobSpec::import("terrain.pipeline.run", JobRequest::default());
        spec.kind = JobKind::Terrain;
        let handle = new_handle(registry.register(spec).unwrap());
        let id = handle.id().clone();
        handle.finish(Ok(()), Vec::new(), None).unwrap();
        unkeyed.push(registry.record(id.as_str()).unwrap());
        session.mirror_terrain_jobs(&[terrain_status(
            layer,
            &format!("canvas:{n}"),
            TerrainRenderStage::Executing,
        )]);
    }
    session.mirror_terrain_jobs(&[]);
    let listed = registry.list();
    assert_eq!(listed.len(), 2 + TERMINAL_RECORDS * 3);
    assert_eq!(listed[0].id, *queued.id());
    assert_eq!(listed[0].state, JobState::Queued);
    assert_eq!(listed[1].id, *running.id());
    assert_eq!(listed[1].state, JobState::Running);
    let retained_keyed: Vec<_> = listed
        .iter()
        .filter(|record| record.state.is_terminal() && record.idempotency_key.is_some())
        .cloned()
        .collect();
    assert_eq!(retained_keyed, keyed[TERMINAL_RECORDS..]);
    let retained_unkeyed: Vec<_> = listed
        .iter()
        .filter(|record| record.kind == JobKind::Terrain && record.idempotency_key.is_none())
        .cloned()
        .collect();
    assert_eq!(retained_unkeyed, unkeyed[TERMINAL_RECORDS..]);
    assert_eq!(
        listed
            .iter()
            .filter(
                |record| record.kind == JobKind::TerrainRender && record.idempotency_key.is_none()
            )
            .count(),
        TERMINAL_RECORDS
    );
    // Merging the windows preserves actual terminal event order, including
    // failed/cancelled/unknown outcomes and caller-keyed terrain renders.
    let ids: HashSet<_> = listed
        .iter()
        .skip(2)
        .map(|record| record.id.clone())
        .collect();
    let events = recorder.events();
    let ended: Vec<_> = events
        .iter()
        .filter(|event| event.job.state.is_terminal() && ids.contains(&event.job.id))
        .map(|event| event.job.clone())
        .collect();
    assert_eq!(listed[2..], ended);
    assert_increasing(&events);
    for expected in &retained_keyed {
        let request = JobRequest {
            idempotency_key: expected.idempotency_key.clone(),
            ..Default::default()
        };
        match registry
            .register(JobSpec::export("export.raster.run", request))
            .unwrap()
        {
            JobTicket::Existing(record) => assert_eq!(record, *expected),
            JobTicket::New(_) => panic!("a retained key was replayed"),
        }
    }
    assert!(registry.record(keyed[0].id.as_str()).is_none());
    // Later keyed jobs, unlike unkeyed churn, can expire the bounded window.
    new_handle(
        registry
            .register(JobSpec::export(
                "export.raster.run",
                JobRequest {
                    idempotency_key: keyed[0].idempotency_key.clone(),
                    ..Default::default()
                },
            ))
            .unwrap(),
    )
    .finish(Ok(()), Vec::new(), None)
    .unwrap();
    queued.finish(Ok(()), Vec::new(), None).unwrap();
    running.finish(Ok(()), Vec::new(), None).unwrap();
}

#[test]
fn a_superseded_terrain_render_is_never_recorded_completed() {
    let session = Session::new("terrain");
    let layer = LayerId::new();
    session.mirror_terrain_jobs(&[terrain_status(layer, "c", TerrainRenderStage::Executing)]);
    let c = terrain_jobs(&session)[0].clone();
    // d replaced c and finished before the next poll.
    session.mirror_terrain_jobs(&[terrain_status(layer, "d", TerrainRenderStage::Ready)]);
    let ended = session.jobs().record(c.id.as_str()).unwrap();
    assert_eq!(ended.state, JobState::Cancelled);
    assert_eq!(
        ended.diagnostic.as_deref(),
        Some("superseded by a newer terrain render request")
    );
    assert_ne!(
        ended.progress.as_ref().map(|p| p.stage.as_str()),
        Some("ready"),
        "not d's result"
    );
    // A failed newer request is not c's outcome either.
    session.mirror_terrain_jobs(&[terrain_status(layer, "e", TerrainRenderStage::Executing)]);
    let e = terrain_jobs(&session)
        .into_iter()
        .find(|r| !r.state.is_terminal())
        .unwrap();
    session.mirror_terrain_jobs(&[terrain_status(layer, "f", TerrainRenderStage::Failed)]);
    assert_eq!(
        session.jobs().record(e.id.as_str()).unwrap().state,
        JobState::Cancelled
    );
    // The controller's rename of a cancelled request still ends the job
    // with the cancelled status.
    session.mirror_terrain_jobs(&[terrain_status(layer, "g", TerrainRenderStage::Executing)]);
    let g = terrain_jobs(&session)
        .into_iter()
        .find(|r| !r.state.is_terminal())
        .unwrap();
    session.mirror_terrain_jobs(&[terrain_status(
        layer,
        "g-cancelled",
        TerrainRenderStage::Cancelled,
    )]);
    let renamed = session.jobs().record(g.id.as_str()).unwrap();
    assert_eq!(renamed.state, JobState::Cancelled);
    assert_eq!(renamed.progress.unwrap().stage, "cancelled");
}

/// Every change of state `recorder` saw for each job is a transition of
/// the state machine ([`JobState::can_become`]).
fn assert_legal_transitions(recorder: &Recorder) {
    let mut last: HashMap<JobId, JobState> = HashMap::new();
    for event in recorder.events() {
        if let Some(before) = last.insert(event.job.id.clone(), event.job.state)
            && before != event.job.state
        {
            assert!(
                before.can_become(event.job.state),
                "job {} went {} -> {}",
                event.job.id,
                before.as_str(),
                event.job.state.as_str()
            );
        }
    }
}

#[test]
fn the_state_machine_rejects_queued_to_completed() {
    use JobState::*;
    assert!(!Queued.can_become(Completed));
    assert!(!Queued.can_become(Cancelling));
    assert!(!Queued.can_become(UnknownEffect));
    assert!(Queued.can_become(Running));
    assert!(Queued.can_become(Cancelled));
    assert!(Queued.can_become(Failed));
    assert!(Running.can_become(Completed));
    assert!(Cancelling.can_become(Completed));
    assert!(!Cancelling.can_become(Running));
    for terminal in [Completed, Failed, Cancelled, UnknownEffect] {
        for next in [Queued, Running, Cancelling, Completed, Failed, Cancelled] {
            assert!(!terminal.can_become(next));
        }
    }

    // The registry refuses the change itself: the record stays queued and
    // no event is emitted.
    let registry = JobRegistry::new();
    let recorder = Arc::new(Recorder::default());
    registry.set_observer(Some(recorder.clone()));
    let handle = new_handle(
        registry
            .register(JobSpec::export("map.export", JobRequest::default()))
            .unwrap(),
    );
    let id = handle.id().clone();
    let changed = registry
        .shared
        .lock()
        .update(&id, |r| r.state = JobState::Completed);
    assert!(!changed, "queued -> completed is refused");
    assert_eq!(registry.record(id.as_str()).unwrap().state, Queued);
    assert_eq!(recorder.states(&id), [Queued]);

    // A handle finished without `start` passes through running.
    handle.finish(Ok(()), Vec::new(), None).unwrap();
    assert_eq!(recorder.states(&id), [Queued, Running, Completed]);
    assert_legal_transitions(&recorder);
}

#[test]
fn a_terrain_render_mirrored_from_queued_to_ready_passes_through_running() {
    let session = Session::new("terrain");
    let recorder = observed(&session);
    let layer = LayerId::new();
    // Queued, then finished before the next reconcile: the mirror never
    // saw it executing.
    session.mirror_terrain_jobs(&[terrain_status(layer, "a", TerrainRenderStage::Queued)]);
    let a = terrain_jobs(&session)[0].clone();
    assert_eq!(a.state, JobState::Queued);
    session.mirror_terrain_jobs(&[terrain_status(layer, "a", TerrainRenderStage::Ready)]);
    let ended = session.jobs().record(a.id.as_str()).unwrap();
    assert_eq!(ended.state, JobState::Completed);
    assert_eq!(ended.progress.unwrap().stage, "ready");
    assert_eq!(
        recorder.states(&a.id),
        [JobState::Queued, JobState::Running, JobState::Completed]
    );

    // Waiting for capacity, then failed: queued -> failed is legal and
    // direct.
    session.mirror_terrain_jobs(&[terrain_status(
        layer,
        "b",
        TerrainRenderStage::WaitingForCapacity,
    )]);
    let b = terrain_jobs(&session)
        .into_iter()
        .find(|r| !r.state.is_terminal())
        .unwrap();
    session.mirror_terrain_jobs(&[terrain_status(layer, "b", TerrainRenderStage::Failed)]);
    assert_eq!(recorder.states(&b.id), [JobState::Queued, JobState::Failed]);

    // A full run: queued, preparing, executing, waiting again, ready.
    for stage in [
        TerrainRenderStage::Queued,
        TerrainRenderStage::Preparing,
        TerrainRenderStage::Executing,
        TerrainRenderStage::WaitingForCapacity,
        TerrainRenderStage::Ready,
    ] {
        session.mirror_terrain_jobs(&[terrain_status(layer, "c", stage)]);
    }
    let c = terrain_jobs(&session)
        .into_iter()
        .find(|r| r.progress.as_ref().is_some_and(|p| p.stage == "ready") && r.id != a.id)
        .unwrap();
    assert_eq!(
        recorder.states(&c.id),
        [JobState::Queued, JobState::Running, JobState::Completed]
    );
    // A queued render the controller renamed as cancelled: queued ->
    // cancelled.
    session.mirror_terrain_jobs(&[terrain_status(layer, "d", TerrainRenderStage::Queued)]);
    let d = terrain_jobs(&session)
        .into_iter()
        .find(|r| !r.state.is_terminal())
        .unwrap();
    session.mirror_terrain_jobs(&[terrain_status(
        layer,
        "d-cancelled",
        TerrainRenderStage::Cancelled,
    )]);
    assert_eq!(
        recorder.states(&d.id),
        [JobState::Queued, JobState::Cancelled]
    );
    assert_legal_transitions(&recorder);
}

#[test]
fn closed_terrain_renderer_ends_live_terrain_jobs_on_the_next_list() {
    // `Session::new` has no terrain renderer, as after
    // `close_terrain_authoring`: a job mirrored earlier must not stay live.
    let mut session = Session::new("closed");
    let layer = LayerId::new();
    session.mirror_terrain_jobs(&[terrain_status(layer, "c", TerrainRenderStage::Executing)]);
    let live = terrain_jobs(&session)[0].clone();
    assert_eq!(live.state, JobState::Running);
    let listed = session.job_list();
    let ended = listed.iter().find(|r| r.id == live.id).unwrap();
    assert_eq!(ended.state, JobState::Cancelled);
    assert_eq!(
        ended.diagnostic.as_deref(),
        Some("the terrain renderer stopped before the render finished")
    );
    // And it is no longer a cancel target that cannot be cancelled.
    assert!(!session.cancel_job(live.id.as_str()).unwrap());
}

/// Holds every job.
struct HoldAll;

impl JobAdmission for HoldAll {
    fn admit(
        &self,
        _spec: &JobSpec,
        _live: &[JobRecord],
        _identity: &JobAdmissionIdentity,
    ) -> Admission {
        Admission::Hold
    }
}

#[test]
fn an_inline_job_is_refused_rather_than_held() {
    let dir = tempfile::tempdir().unwrap();
    let path = dem(dir.path());
    let mut session = Session::new("inline");
    session.project.crs = carto_core::Crs::Epsg { code: 3857 };
    session.set_job_admission(Some(Arc::new(HoldAll)));
    let (done, finished) = mpsc::channel();
    let prepared = crate::prepare_raster_import(&path).unwrap();
    std::thread::spawn(move || {
        let outcome = session
            .import_prepared_raster_job(prepared, None, JobRequest::default())
            .map(|_| ());
        let _ = done.send((outcome, session));
    });
    let (outcome, session) = finished
        .recv_timeout(WAIT)
        .expect("an inline import never blocks on a hold");
    match outcome {
        Err(SessionError::JobRefused { reason }) => assert!(reason.contains("inline"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert!(session.list_layers().is_empty());
    assert!(session.job_list().is_empty(), "a refused job is no record");
    // A job started off the lock can still be held.
    let held = new_handle(
        session
            .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
            .unwrap(),
    );
    assert!(session.jobs().release(held.id().as_str()));
    held.finish(Ok(()), Vec::new(), None).unwrap();
}

#[test]
fn an_error_after_a_cancel_request_is_failed_and_cancelled_publishes_nothing() {
    let session = Session::new("finish");
    let start = || {
        let handle = new_handle(
            session
                .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
                .unwrap(),
        );
        handle.start().unwrap();
        handle
    };
    let registry = session.jobs();
    // A real failure after a late cancel keeps its diagnostic and outputs.
    let handle = start();
    let id = handle.id().clone();
    assert!(registry.cancel(id.as_str()).unwrap());
    let image = PathBuf::from("/tmp/map.png");
    let _ = handle.finish::<()>(
        Err(SessionError::Other("writing map.pgw: disk full".into())),
        published(std::slice::from_ref(&image)),
        None,
    );
    let record = registry.record(id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Failed);
    assert_eq!(
        record.diagnostic.as_deref(),
        Some("writing map.pgw: disk full")
    );
    assert_eq!(record.outputs, published(std::slice::from_ref(&image)));
    // A cancellation error that reports a published output is not cancelled.
    let handle = start();
    let id = handle.id().clone();
    let _ = handle.finish::<()>(
        Err(SessionError::Cancelled),
        published(std::slice::from_ref(&image)),
        None,
    );
    let record = registry.record(id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Failed);
    assert!(record.diagnostic.unwrap().contains("published"));
    // A clean cancel: cancelled, no diagnostic, nothing published.
    let handle = start();
    let id = handle.id().clone();
    assert!(registry.cancel(id.as_str()).unwrap());
    let _ = handle.finish::<()>(
        Err(SessionError::Terrain(
            carto_terrain::TerrainReadError::Cancelled,
        )),
        Vec::new(),
        None,
    );
    let record = registry.record(id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Cancelled);
    assert_eq!(record.diagnostic, None);
    assert!(record.outputs.is_empty());
}

fn tall_map_options() -> MapExportOptions {
    MapExportOptions {
        size: ExportSize::Pixels {
            width: 64,
            height: 2048,
            dpi: 72.,
        },
        extent: Some(Bbox::new(0., 0., 1., 32.)),
        ..map_options()
    }
}

/// Run a map export on a worker, hold it at the strip `at` picks, cancel
/// it through `Session::cancel_job` and let it go on.
fn cancel_map_export_at(at: fn(u32, u32) -> bool) {
    let dir = tempfile::tempdir().unwrap();
    let mut session = square_session(dir.path());
    let recorder = observed(&session);
    let control = map_control();
    let target = dir.path().join("kept.png");
    std::fs::write(&target, b"existing").unwrap();
    let job = session
        .finish_map_export(
            session
                .capture_map_export(tall_map_options(), &control)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap();
    let id = job.job_id().unwrap().clone();
    let (at_strip, reached) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let (done, result) = mpsc::channel();
    let worker_target = target.clone();
    std::thread::spawn(move || {
        let mut held = false;
        let outcome = job.run(&worker_target, &mut |p| {
            if !held && at(p.done_rows, p.total_rows) {
                held = true;
                at_strip.send((p.done_rows, p.total_rows)).unwrap();
                released
                    .recv_timeout(WAIT)
                    .expect("the test releases the worker");
            }
            true
        });
        let _ = done.send(outcome);
    });
    let (done_rows, total_rows) = reached.recv_timeout(WAIT).expect("the export runs");
    assert!(total_rows > 1, "{total_rows} strips");
    assert_eq!(
        session.job_record(id.as_str()).unwrap().progress,
        Some(JobProgress {
            stage: "rows".into(),
            done: done_rows.into(),
            total: Some(total_rows.into())
        })
    );
    assert!(session.cancel_job(id.as_str()).unwrap(), "acknowledged");
    let acknowledged = session.job_record(id.as_str()).unwrap();
    assert_eq!(acknowledged.state, JobState::Cancelling);
    assert!(
        control.terrain().check_cancelled().is_err(),
        "the cancel reached the export control"
    );
    release.send(()).unwrap();
    let outcome = result.recv_timeout(WAIT).expect("the export ends");
    assert!(outcome.cancelled);
    assert_eq!(outcome.publication.state, ExportCommitState::Uncommitted);
    assert!(outcome.publication.files.is_empty());
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"existing",
        "target unchanged"
    );
    let record = session.job_record(id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Cancelled);
    assert!(record.outputs.is_empty());
    assert_eq!(
        recorder.states(&id),
        [
            JobState::Queued,
            JobState::Running,
            JobState::Cancelling,
            JobState::Cancelled
        ]
    );
    let events = recorder.events();
    let last = events.iter().rposition(|e| e.job.id == id).unwrap();
    assert!(events[last].job.state.is_terminal(), "no late event");
    assert_increasing(&events);
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "kept.png" && name != "square.geojson")
        .collect();
    assert!(leftovers.is_empty(), "no late file: {leftovers:?}");
}

#[test]
fn map_export_cancelled_through_the_registry_at_row_one_publishes_nothing() {
    cancel_map_export_at(|done, _| done == 1);
}

#[test]
fn map_export_cancelled_through_the_registry_at_the_publish_boundary_publishes_nothing() {
    // The last strip is written: the next step is publication.
    cancel_map_export_at(|done, total| done == total);
}

#[test]
fn captured_registration_retirement_acknowledges_entered_admission_and_aborts_its_grant() {
    struct GatedAdmission {
        entered: Mutex<Option<mpsc::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
        aborted: std::sync::atomic::AtomicUsize,
    }
    impl JobAdmission for GatedAdmission {
        fn admit(&self, _: &JobSpec, _: &[JobRecord], _: &JobAdmissionIdentity) -> Admission {
            self.entered
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send(())
                .unwrap();
            self.release.lock().unwrap().recv_timeout(WAIT).unwrap();
            Admission::Admit
        }
        fn registration_aborted(&self, _: &JobSpec, _: &JobAdmissionIdentity) {
            self.aborted
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
    }
    let registry = Arc::new(JobRegistry::new());
    let owner = Arc::new(JobHookRegistration::default());
    let (entered, reached) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let hook = Arc::new(GatedAdmission {
        entered: Mutex::new(Some(entered)),
        release: Mutex::new(gate),
        aborted: Default::default(),
    });
    registry.set_host_hooks(NativeJobHooks {
        registration: Some(owner.clone()),
        observer: None,
        admission: Some(hook.clone()),
    });
    let worker_registry = registry.clone();
    let worker = std::thread::spawn(move || {
        worker_registry.register(JobSpec::export("export.raster.run", JobRequest::default()))
    });
    reached.recv_timeout(WAIT).unwrap();
    let close_owner = owner.clone();
    let (closed, acknowledgement) = mpsc::channel();
    let close = std::thread::spawn(move || {
        close_owner.retire();
        closed.send(()).unwrap();
    });
    let immediate = acknowledgement.recv_timeout(Duration::from_secs(2)).is_ok();
    // Always unblock the worker, including a deliberately broken negative control.
    release.send(()).unwrap();
    close.join().unwrap();
    assert!(matches!(
        worker.join().unwrap(),
        Err(SessionError::JobRefused { .. })
    ));
    assert!(
        immediate,
        "retirement waited for admission holding registry Table"
    );
    assert_eq!(hook.aborted.load(std::sync::atomic::Ordering::Acquire), 1);
    let snapshot = registry.retirement_snapshot_for(&owner);
    assert!(
        snapshot.settled && snapshot.physical_live_job_ids.is_empty() && snapshot.jobs.is_empty()
    );
    registry.clear_host_hooks(&owner);
    assert!(matches!(
        registry.register(JobSpec::export("export.raster.run", JobRequest::default())),
        Err(SessionError::JobRefused { .. })
    ));
}

#[test]
fn retirement_tracks_initial_callback_and_stops_a_released_held_job_before_start() {
    struct Hold;
    impl JobAdmission for Hold {
        fn admit(&self, _: &JobSpec, _: &[JobRecord], _: &JobAdmissionIdentity) -> Admission {
            Admission::Hold
        }
    }
    struct GatedObserver {
        entered: Mutex<Option<mpsc::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl JobObserver for GatedObserver {
        fn job_event(&self, _: &JobEvent) {
            if let Some(entered) = self.entered.lock().unwrap().take() {
                entered.send(()).unwrap();
                self.release.lock().unwrap().recv_timeout(WAIT).unwrap();
            }
        }
    }
    let registry = Arc::new(JobRegistry::new());
    let owner = Arc::new(JobHookRegistration::default());
    let (entered, reached) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    registry.set_host_hooks(NativeJobHooks {
        registration: Some(owner.clone()),
        observer: Some(Arc::new(GatedObserver {
            entered: Mutex::new(Some(entered)),
            release: Mutex::new(gate),
        })),
        admission: Some(Arc::new(Hold)),
    });
    let worker_registry = registry.clone();
    let worker = std::thread::spawn(move || {
        new_handle(
            worker_registry
                .register(JobSpec::export("export.raster.run", JobRequest::default()))
                .unwrap(),
        )
    });
    reached.recv_timeout(WAIT).unwrap();
    let pending = registry.retirement_snapshot_for(&owner);
    assert!(!pending.settled);
    assert_eq!(pending.physical_live_job_ids.len(), 1);
    let id = pending.jobs[0].job.id.to_string();
    assert!(registry.release(&id));
    owner.retire();
    release.send(()).unwrap();
    let handle = worker.join().unwrap();
    assert!(matches!(handle.start(), Err(SessionError::Cancelled)));
    assert_eq!(registry.record(&id).unwrap().state, JobState::Cancelled);
    assert_eq!(
        registry
            .retirement_snapshot_for(&owner)
            .physical_live_job_ids,
        vec![id]
    );
    drop(handle);
    let settled = registry.retirement_snapshot_for(&owner);
    assert!(settled.settled && settled.physical_live_job_ids.is_empty());
}

#[test]
fn physical_handle_survives_logical_unknown_and_actual_issued_callback_updates_original_journal() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new("Issued callback survives close");
    session.set_job_journal_directory(Some(dir.path().to_path_buf()));
    let registry = session.jobs();
    let original_observer = Arc::new(Recorder::default());
    registry.set_observer(Some(original_observer.clone()));
    let project = session.project_json().unwrap();
    let request = JobRequest {
        idempotency_key: Some("issued-close-key".into()),
        ..Default::default()
    };
    let handle = new_handle(
        registry
            .register(JobSpec::export("document.save", request.clone()))
            .unwrap(),
    );
    let id = handle.id().to_string();
    handle.start().unwrap();
    handle.mark_external_issued();
    registry.close();
    let replacement_observer = Arc::new(Recorder::default());
    let replacement_registry = JobRegistry::new();
    replacement_registry.set_observer(Some(replacement_observer.clone()));
    assert_eq!(registry.record(&id).unwrap().state, JobState::UnknownEffect);
    assert_eq!(
        registry.retirement_snapshot().physical_live_job_ids,
        vec![id.clone()]
    );
    let output = dir.path().join("actual.bcarto");
    handle
        .finish(
            Ok(()),
            published(std::slice::from_ref(&output)),
            Some(serde_json::json!({"saved":true,"path":output})),
        )
        .unwrap();
    let actual = registry.record(&id).unwrap();
    assert_eq!(actual.state, JobState::Completed);
    assert_eq!(actual.result.as_ref().unwrap()["saved"], true);
    assert_eq!(
        original_observer.events().last().unwrap().job.state,
        JobState::Completed
    );
    assert!(replacement_observer.events().is_empty());
    assert!(
        registry
            .retirement_snapshot()
            .physical_live_job_ids
            .is_empty()
    );
    // A fresh process/session reads the verified original key; it cannot replay
    // filesystem publication merely because close once recorded unknown.
    drop(session);
    let mut reopened = Session::new("Inspect callback");
    reopened.load_project_json(&project).unwrap();
    reopened.set_job_journal_directory(Some(dir.path().to_path_buf()));
    assert!(
        matches!(reopened.jobs().register(JobSpec::export("document.save", request)).unwrap(), JobTicket::Existing(record) if record.state == JobState::Completed && record.id.as_str() == id)
    );
}

#[test]
fn closed_issued_callbacks_survive_terminal_ring_eviction_until_actual_handle_drop() {
    let directory = tempfile::tempdir().unwrap();
    let mut session = Session::new("Many issued callbacks");
    session.set_job_journal_directory(Some(directory.path().to_path_buf()));
    let registry = session.jobs();
    let recorder = Arc::new(Recorder::default());
    registry.set_observer(Some(recorder.clone()));
    let mut handles = Vec::new();
    for index in 0..(TERMINAL_RECORDS + 6) {
        let handle = new_handle(
            registry
                .register(JobSpec::export(
                    "document.save",
                    JobRequest {
                        idempotency_key: Some(format!("issued-ring-{index}")),
                        ..Default::default()
                    },
                ))
                .unwrap(),
        );
        handle.start().unwrap();
        handle.mark_external_issued();
        handles.push(handle);
    }
    let first = handles[0].id().to_string();
    registry.close();
    assert_eq!(
        registry.record(&first).unwrap().state,
        JobState::UnknownEffect
    );
    assert_eq!(
        registry.retirement_snapshot().physical_live_job_ids.len(),
        TERMINAL_RECORDS + 6
    );
    let callback = handles.remove(0);
    callback
        .finish(
            Ok(()),
            Vec::new(),
            Some(serde_json::json!({"verified":true})),
        )
        .unwrap();
    assert!(
        recorder
            .events()
            .iter()
            .any(|event| event.job.id.as_str() == first && event.job.state == JobState::Completed)
    );
    let journal = crate::job_journal::JobJournal::read_all(directory.path(), session.document_id());
    assert!(
        journal
            .iter()
            .any(|record| record.id.as_str() == first && record.state == JobState::Completed)
    );
    assert!(
        registry.record(&first).is_none(),
        "evicted record ends when its actual handle drops"
    );
    for handle in handles {
        handle.finish(Ok(()), Vec::new(), None).unwrap();
    }
    assert!(
        registry
            .retirement_snapshot()
            .physical_live_job_ids
            .is_empty()
    );
    let table = registry.shared.lock();
    assert!(table.physically_retained_terminal.is_empty());
    assert_eq!(table.jobs.len(), TERMINAL_RECORDS);
}
