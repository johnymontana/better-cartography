//! #612: native entrypoints must reach the same registry/admission as invoke.

use super::*;
use crate::{
    ClassOperation, ClassOptions, ContourOperation, ContourOptions, PreparedClasses,
    PreparedContours, TerrainClassKind, TerrainImportOptions, TerrainOperationControl,
    TerrainSourceLocationSpec, TerrainSourceSpec, TerrainUnitSpec,
};
use std::path::{Path, PathBuf};

// Independent hang ceiling for deliberately held callbacks, not a latency claim.
const WAIT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
enum Generation {
    Contours,
    Classes,
}

impl Generation {
    fn operation_id(self) -> &'static str {
        match self {
            Self::Contours => "terrain.contours.run",
            Self::Classes => "terrain.classes.run",
        }
    }

    fn begin(
        self,
        engine: &Engine,
        source: &str,
        control: Arc<TerrainOperationControl>,
    ) -> Result<NativeOperation, EngineError> {
        match self {
            Self::Contours => engine
                .begin_contours(
                    ContourOptions {
                        source_layer_id: source.into(),
                        interval: 100.,
                        base: 25.,
                        feet: false,
                        index_every: 3,
                        index_offset: -1,
                        simplify_tolerance_m: None,
                        aoi: None,
                        replace_layer_id: None,
                        parent_id: None,
                    },
                    control,
                )
                .map(NativeOperation::Contours),
            Self::Classes => engine
                .begin_classes(
                    ClassOptions {
                        source_layer_id: source.into(),
                        kind: TerrainClassKind::Slope,
                        boundaries_deg: vec![0., 15., 30., 90.],
                        aoi: None,
                        replace_layer_id: None,
                        parent_id: None,
                    },
                    control,
                )
                .map(NativeOperation::Classes),
        }
    }
}

enum NativeOperation {
    Contours(Arc<ContourOperation>),
    Classes(Arc<ClassOperation>),
}

impl NativeOperation {
    fn prepare(&self) -> Result<NativePrepared, EngineError> {
        match self {
            Self::Contours(operation) => operation.prepare().map(NativePrepared::Contours),
            Self::Classes(operation) => operation.prepare().map(NativePrepared::Classes),
        }
    }
}

enum NativePrepared {
    Contours(Arc<PreparedContours>),
    Classes(Arc<PreparedClasses>),
}

impl NativePrepared {
    fn commit(self, engine: &Engine) -> Result<crate::LayerSummary, EngineError> {
        match self {
            Self::Contours(prepared) => {
                engine.commit_prepared_contours(prepared, "Contours".into())
            }
            Self::Classes(prepared) => engine.commit_prepared_classes(prepared, "Classes".into()),
        }
    }
}

fn fixture() -> (tempfile::TempDir, PathBuf, Arc<Engine>) {
    let directory = tempfile::tempdir().unwrap();
    let dem = directory.path().join("dem.tif");
    carto_data::raster::test_rasters::write_gradient(&dem);
    let engine = Engine::new();
    engine.set_job_journal_directory(Some(directory.path().join("jobs").to_string_lossy().into()));
    (directory, dem, engine)
}

fn import(engine: &Engine, dem: &Path) -> String {
    let operation = engine
        .begin_terrain_import(
            TerrainImportOptions {
                sources: vec![TerrainSourceSpec {
                    location: TerrainSourceLocationSpec::LinkedFile {
                        path: dem.to_string_lossy().into(),
                    },
                    band: 1,
                    assume_horizontal_crs: None,
                    assume_vertical_unit: Some(TerrainUnitSpec::Metres),
                    attribution: "Synthetic gradient".into(),
                }],
                copy_into_map: true,
                processing_crs: "EPSG:3857".into(),
                resolution_m: 100_000.,
                map_scale_denominator: 25_000.,
                parent_id: None,
            },
            TerrainOperationControl::new().unwrap(),
        )
        .unwrap();
    engine
        .commit_prepared_terrain(operation.prepare().unwrap(), "Elevation".into())
        .unwrap()
        .id
}

fn latest_request(policy: &Policy, generation: Generation) -> JobAdmissionRequest {
    policy
        .asked
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(request, _)| request.operation_id.as_deref() == Some(generation.operation_id()))
        .unwrap()
        .0
        .clone()
}

fn physical(receipt: &JobRegistrationControl, id: &str) -> bool {
    receipt
        .job_retirement_snapshots()
        .iter()
        .any(|snapshot| snapshot.physical_live_job_ids.iter().any(|job| job == id))
}

#[test]
fn native_import_contour_and_class_entrypoints_register_their_actual_job_kinds() {
    let (_directory, dem, engine) = fixture();
    let policy = Policy::new(Admission::Admit);
    let recorder = Arc::new(Recorder::default());
    let receipt = engine.attach_job_registration(Some(recorder.clone()), Some(policy.clone()));
    let source = import(&engine, &dem);
    {
        let asked = policy.asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        let request = &asked[0].0;
        assert_eq!(request.kind, JobKind::Import);
        assert_eq!(
            request.operation_id.as_deref(),
            Some("terrain.layer.import")
        );
        assert!(!request.inline);
        assert!(request.idempotency_key.is_none());
        assert_eq!(
            recorder.states(&request.job_id),
            [JobState::Queued, JobState::Running, JobState::Completed]
        );
        assert!(!physical(&receipt, &request.job_id));
    }
    for generation in [Generation::Contours, Generation::Classes] {
        let before = engine.project_json().unwrap();
        let operation = generation
            .begin(&engine, &source, TerrainOperationControl::new().unwrap())
            .unwrap();
        let request = latest_request(&policy, generation);
        assert_eq!(request.kind, JobKind::Terrain);
        assert!(!request.inline);
        assert!(request.idempotency_key.is_none());
        assert!(physical(&receipt, &request.job_id));
        let prepared = operation.prepare().unwrap();
        assert_eq!(engine.project_json().unwrap(), before);
        assert!(physical(&receipt, &request.job_id));
        assert_eq!(
            engine.job_record(request.job_id.clone()).unwrap().state,
            JobState::Running
        );
        let layer = prepared.commit(&engine).unwrap();
        let record = engine.job_record(request.job_id.clone()).unwrap();
        assert_eq!(record.kind, JobKind::Terrain);
        assert_eq!(record.state, JobState::Completed);
        let result: serde_json::Value =
            serde_json::from_str(record.result_json.as_deref().unwrap()).unwrap();
        assert_eq!(result["layer_id"], layer.id);
        assert_eq!(
            recorder.states(&request.job_id),
            [JobState::Queued, JobState::Running, JobState::Completed]
        );
        assert!(!physical(&receipt, &request.job_id));
        assert!(engine.undo().unwrap().is_some());
        assert_eq!(
            crate::content_json(&engine.project_json().unwrap()),
            crate::content_json(&before)
        );
        assert!(engine.redo().unwrap().is_some());
        assert!(engine.list_layers().iter().any(|row| row.id == layer.id));
    }
    assert_eq!(policy.asked.lock().unwrap().len(), 3);
}

struct PreparingGate {
    entered: Mutex<Option<mpsc::Sender<String>>>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl JobObserver for PreparingGate {
    fn job_changed(&self, event: JobEvent) {
        if event.job.kind == JobKind::Terrain
            && event
                .job
                .progress
                .as_ref()
                .is_some_and(|progress| progress.stage == "prepare")
            && let Some(entered) = self.entered.lock().unwrap().take()
        {
            entered.send(event.job.id).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(WAIT)
                .expect("release actual preparation callback");
        }
    }
}

#[test]
fn native_terrain_admission_hold_and_cancel_retain_the_actual_worker_until_settlement() {
    for generation in [Generation::Contours, Generation::Classes] {
        let (_directory, dem, engine) = fixture();
        let source = import(&engine, &dem);
        let before = engine.project_json().unwrap();
        let policy = Policy::new(Admission::Hold);
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let receipt = engine.attach_job_registration(
            Some(Arc::new(PreparingGate {
                entered: Mutex::new(Some(entered_tx)),
                release: Mutex::new(release_rx),
            })),
            Some(policy.clone()),
        );
        let control = TerrainOperationControl::new().unwrap();
        let operation = generation.begin(&engine, &source, control.clone()).unwrap();
        let request = latest_request(&policy, generation);
        let snapshot = receipt.job_admission_snapshot();
        let entry = snapshot
            .jobs
            .iter()
            .find(|entry| entry.job.id == request.job_id)
            .unwrap();
        assert!(entry.held);
        assert_eq!(entry.job.state, JobState::Queued);
        assert_eq!(entry.job.kind, JobKind::Terrain);
        assert!(!request.inline);
        assert!(physical(&receipt, &request.job_id));

        let (finished_tx, finished) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            assert!(finished_tx.send(operation.prepare()).is_ok());
        });
        assert!(receipt.release_job(request.job_id.clone()));
        assert_eq!(
            entered
                .recv_timeout(WAIT)
                .expect("actual worker preparation entered"),
            request.job_id
        );
        // This read completes while the preparation callback is held, proving
        // that the native worker did not retain Engine.with's document mutex.
        assert_eq!(engine.project_json().unwrap(), before);
        let session_guard = engine.session.lock().unwrap();
        let cancelling = receipt.clone();
        let id = request.job_id.clone();
        let (acknowledged_tx, acknowledged) = mpsc::channel();
        let cancel_worker = std::thread::spawn(move || {
            acknowledged_tx.send(cancelling.cancel_job(id)).unwrap();
        });
        assert!(
            acknowledged
                .recv_timeout(WAIT)
                .expect("registry cancellation needs no engine lock")
                .unwrap()
        );
        assert!(control.is_cancelled());
        let snapshot = receipt.job_admission_snapshot();
        let entry = snapshot
            .jobs
            .iter()
            .find(|entry| entry.job.id == request.job_id)
            .unwrap();
        assert_eq!(entry.job.state, JobState::Cancelling);
        assert!(entry.job.cancel_requested);
        assert!(
            physical(&receipt, &request.job_id),
            "acknowledgement cannot end the callback's physical owner"
        );
        drop(session_guard);
        cancel_worker.join().unwrap();
        release.send(()).unwrap();
        assert!(
            finished
                .recv_timeout(WAIT)
                .expect("cancelled preparation returns after callback release")
                .is_err()
        );
        worker.join().unwrap();
        assert_eq!(
            engine.job_record(request.job_id.clone()).unwrap().state,
            JobState::Cancelled
        );
        assert!(!physical(&receipt, &request.job_id));
        assert_eq!(engine.project_json().unwrap(), before);

        // A queued held job acknowledges cancellation immediately, while its
        // captured snapshot still physically owns the registered handle.
        let queued_control = TerrainOperationControl::new().unwrap();
        let queued = generation
            .begin(&engine, &source, queued_control.clone())
            .unwrap();
        let queued_request = latest_request(&policy, generation);
        assert!(receipt.cancel_job(queued_request.job_id.clone()).unwrap());
        assert!(queued_control.is_cancelled());
        assert_eq!(
            engine
                .job_record(queued_request.job_id.clone())
                .unwrap()
                .state,
            JobState::Cancelled
        );
        assert!(physical(&receipt, &queued_request.job_id));
        assert!(queued.prepare().is_err());
        assert!(!physical(&receipt, &queued_request.job_id));
        assert_eq!(engine.project_json().unwrap(), before);
    }
}

#[test]
fn native_terrain_admission_refusal_and_abandoned_owners_have_truthful_outcomes() {
    for generation in [Generation::Contours, Generation::Classes] {
        let (_directory, dem, engine) = fixture();
        let source = import(&engine, &dem);
        let before = engine.project_json().unwrap();
        let policy = Policy::new(Admission::Refuse {
            reason: "test pressure refusal".into(),
        });
        let receipt = engine.attach_job_registration(None, Some(policy.clone()));
        assert!(
            generation
                .begin(&engine, &source, TerrainOperationControl::new().unwrap())
                .is_err()
        );
        assert_eq!(latest_request(&policy, generation).kind, JobKind::Terrain);
        assert!(
            receipt
                .job_admission_snapshot()
                .jobs
                .iter()
                .all(|entry| entry.job.operation_id.as_deref() != Some(generation.operation_id()))
        );
        assert!(
            receipt
                .job_retirement_snapshots()
                .iter()
                .all(|snapshot| snapshot.physical_live_job_ids.is_empty())
        );
        assert_eq!(engine.project_json().unwrap(), before);

        *policy.answer.lock().unwrap() = Admission::Admit;
        let queued = generation
            .begin(&engine, &source, TerrainOperationControl::new().unwrap())
            .unwrap();
        let queued_request = latest_request(&policy, generation);
        assert!(physical(&receipt, &queued_request.job_id));
        drop(queued);
        assert_eq!(
            engine
                .job_record(queued_request.job_id.clone())
                .unwrap()
                .state,
            JobState::Failed
        );
        assert!(!physical(&receipt, &queued_request.job_id));

        let operation = generation
            .begin(&engine, &source, TerrainOperationControl::new().unwrap())
            .unwrap();
        let prepared_request = latest_request(&policy, generation);
        assert_ne!(
            prepared_request.job_id, queued_request.job_id,
            "fresh native calls never coalesce without a key"
        );
        let prepared = operation.prepare().unwrap();
        drop(prepared);
        assert_eq!(
            engine
                .job_record(prepared_request.job_id.clone())
                .unwrap()
                .state,
            JobState::Failed
        );
        assert!(!physical(&receipt, &prepared_request.job_id));
        assert_eq!(engine.project_json().unwrap(), before);
    }
}
