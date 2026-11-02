//! Real controlled Terrain v1 jobs. Fixtures create native data, never handler
//! outcomes; every call goes through the production controlled dispatcher.
use super::*;
use carto_terrain::{
    NativeResourceAdmission, NativeResourceGrant, NativeResourceRequest, TerrainMemoryBudget,
    TerrainReadError,
};
use carto_testkit::terrain::http::{HttpResource, TerrainHttpServer};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

const CEILING: Duration = Duration::from_secs(30);
const URL: &str = "https://terrain.invalid/controlled-job.tif";
const ROWS: [&str; 9] = [
    "terrain.benchmark.run",
    "terrain.classes.run",
    "terrain.contours.run",
    "terrain.layer.import",
    "terrain.layer_url.import",
    "terrain.mask.verify",
    "terrain.pipeline.run",
    "terrain.source.verify",
    "terrain.surface.run",
];
#[derive(Clone, Copy, Debug)]
enum Entry {
    Invoke,
    Prepare,
}
impl Entry {
    fn call(
        self,
        s: &mut Session,
        run: &crate::AgentRunControl,
        request: InvokeRequest,
    ) -> Outcome {
        match self {
            Self::Invoke => s.invoke_agent_controlled(run, request),
            Self::Prepare => match s.prepare_agent_invocation(run, request) {
                crate::PreparedInvocation::Complete(result) => result.outcome().clone(),
                _ => panic!("terrain jobs retain their documented inline worker contract"),
            },
        }
    }
}
#[derive(Default)]
struct Probe {
    used: Arc<AtomicU64>,
    live: Arc<AtomicUsize>,
    requests: Mutex<Vec<NativeResourceRequest>>,
    armed: AtomicBool,
    refuse: AtomicBool,
    hold: Mutex<Option<(mpsc::Sender<NativeResourceRequest>, mpsc::Receiver<()>)>>,
}
#[derive(Debug)]
struct Grant {
    used: Arc<AtomicU64>,
    live: Arc<AtomicUsize>,
    bytes: u64,
}
impl NativeResourceGrant for Grant {}
impl Drop for Grant {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::AcqRel);
        self.live.fetch_sub(1, Ordering::AcqRel);
    }
}
impl NativeResourceAdmission for Probe {
    fn reserve(
        &self,
        request: NativeResourceRequest,
    ) -> Result<Arc<dyn NativeResourceGrant>, TerrainReadError> {
        self.requests.lock().unwrap().push(request);
        if self.refuse.load(Ordering::Acquire) {
            return Err(TerrainReadError::ResourceRefused {
                reason: "actual host grant refused for controlled terrain test".into(),
                scope_id: request.context.scope_id(),
                capacity_epoch: 1,
            });
        }
        self.used.fetch_add(request.bytes, Ordering::AcqRel);
        self.live.fetch_add(1, Ordering::AcqRel);
        let grant = Arc::new(Grant {
            used: self.used.clone(),
            live: self.live.clone(),
            bytes: request.bytes,
        });
        if self.armed.swap(false, Ordering::AcqRel)
            && let Some((reached, release)) = self.hold.lock().unwrap().take()
        {
            reached.send(request).unwrap();
            release
                .recv_timeout(CEILING)
                .expect("release actual resource admission");
        }
        Ok(grant)
    }
    fn capacity_epoch(&self, _: u64) -> u64 {
        0
    }
}
struct Fixture {
    _directory: tempfile::TempDir,
    session: Session,
    request: InvokeRequest,
    server: TerrainHttpServer,
    resolutions: Arc<AtomicUsize>,
    probe: Arc<Probe>,
    budget: TerrainMemoryBudget,
    control: TerrainReadControl,
    baseline_jobs: Vec<JobRecord>,
}
impl Fixture {
    fn new(row: &str) -> Self {
        let (directory, mut session, terrain) = terrain_session();
        let path = directory.path().join("dem.tif");
        if matches!(
            row,
            "terrain.classes.run" | "terrain.contours.run" | "terrain.surface.run"
        ) {
            // Keep a real live database before generation so rejected SQL
            // publication must clean its committed table in that same DB.
            lakes(&mut session, &terrain, directory.path());
        }
        let args = match row {
            "terrain.layer.import" => import_args(&path),
            "terrain.layer_url.import" => json!({
                "url":URL,"vertical_unit":"metres","copy_into_map":false,
                "processing_crs":"EPSG:2056","resolution":10.0,
                "map_scale_denominator":25000.0,"name":"Remote relief"
            }),
            "terrain.surface.run" => json!({
                "source_layer_id":terrain, "azimuth_deg":315., "altitude_deg":45., "z_factor":1.,
                "fill_small_voids":false, "contour_interval_m":20., "name":"Controlled surface", "add_to_map":true
            }),
            "terrain.contours.run" => json!({
                "source_layer_id":terrain,"interval_m":20.0,"name":"Controlled contours"
            }),
            "terrain.classes.run" => json!({
                "source_layer_id":terrain,"kind":"slope", "boundaries":[0.0,15.0,90.0],
                "name":"Controlled slope"
            }),
            "terrain.mask.verify" => {
                lakes(&mut session, &terrain, directory.path());
                let args = json!({"layer_id":terrain,"shade":node_ref(&session,&terrain,0),
                    "polygon_layer":lakes_id(&session),"feather":60.0});
                result(call(&mut session, "terrain.lake_flattening.add", args));
                json!({"layer_id":terrain})
            }
            "terrain.source.verify" => json!({"layer_id":terrain}),
            "terrain.pipeline.run" => json!({
                "dem":path,"vertical_unit":"metres","processing_crs":"EPSG:2056",
                "origin_x":2600000.0,"origin_y":1200000.0,"resolution":10.0,
                "width":16,"height":16,"backend":"cpu","tile_size":8
            }),
            "terrain.benchmark.run" => json!({
                "width":32,"height":32,"tile_size":16,"backend":"cpu"
            }),
            _ => panic!("unexpected row {row}"),
        };
        session.take_change_events();
        let server = TerrainHttpServer::start();
        server.set(
            "/dem.tif",
            HttpResource::new(std::fs::read(path).unwrap(), "\"terrain-v1\"", "image/tiff"),
        );
        let resolutions = Arc::new(AtomicUsize::new(0));
        let url = server.url("/dem.tif");
        let resolved = resolutions.clone();
        session.terrain_job_test_url_resolver = Some(Arc::new(move |logical| {
            assert_eq!(logical, URL);
            resolved.fetch_add(1, Ordering::AcqRel);
            Ok(url.clone())
        }));
        let probe = Arc::new(Probe::default());
        // Native vector-mask preparation reserves a 64 MiB geometry window
        // plus descriptor/projection overhead; the positive fixture must fit
        // that real contract. The exact 64 MiB refusal is tested separately.
        let budget = TerrainMemoryBudget::new(128 << 20, 512 << 20).unwrap();
        assert_eq!(budget.limit(), 128 << 20);
        budget.install_resources(probe.clone()).unwrap();
        let control = budget.control();
        session.terrain_job_test_control = Some(control.clone());
        session.terrain_source_validation_control = Some(control.clone());
        let baseline_jobs = session.job_list();
        Self {
            _directory: directory,
            session,
            request: InvokeRequest::new(row, args)
                .with_idempotency_key(Some(format!("controlled {row}"))),
            server,
            resolutions,
            probe,
            budget,
            control,
            baseline_jobs,
        }
    }
    fn job_records(&self) -> Vec<JobRecord> {
        self.session
            .job_list()
            .into_iter()
            .filter(|record| {
                !self
                    .baseline_jobs
                    .iter()
                    .any(|before| before.id == record.id)
            })
            .collect()
    }
    fn authorize(&mut self, entry: Entry, run: &crate::AgentRunControl) {
        if self.request.operation_id != "terrain.layer_url.import" {
            return;
        }
        let resolutions = self.resolutions.load(Ordering::Acquire);
        let http = self.server.requests().len();
        let acquisitions = self.probe.requests.lock().unwrap().len();
        let jobs = self.session.job_list();
        let outcome = entry.call(&mut self.session, run, self.request.clone());
        let Outcome::NeedsApproval {
            approval_id, scope, ..
        } = outcome
        else {
            panic!("actual Network approval required: {}", outcome.to_json());
        };
        assert_eq!(scope, "terrain.layer_url.import");
        assert_eq!(self.resolutions.load(Ordering::Acquire), resolutions);
        assert_eq!(self.server.requests().len(), http);
        assert_eq!(self.probe.requests.lock().unwrap().len(), acquisitions);
        assert_eq!(self.session.job_list(), jobs);
        self.assert_settled();
        self.session
            .grant_agent_approval(run, &approval_id)
            .unwrap();
        self.request.approval_id = Some(approval_id);
    }
    fn assert_no_acquisition(&self) {
        assert_eq!(self.resolutions.load(Ordering::Acquire), 0);
        assert!(self.server.requests().is_empty());
        assert!(self.probe.requests.lock().unwrap().is_empty());
        self.assert_settled();
    }
    fn assert_settled(&self) {
        let baseline: Vec<_> = self
            .session
            .job_list()
            .into_iter()
            .filter(|record| {
                self.baseline_jobs
                    .iter()
                    .any(|before| before.id == record.id)
            })
            .collect();
        assert_eq!(
            baseline, self.baseline_jobs,
            "fixture's actual native import job changed"
        );
        assert_eq!(self.probe.used.load(Ordering::Acquire), 0);
        assert_eq!(self.probe.live.load(Ordering::Acquire), 0);
        assert_eq!(self.budget.used_bytes(), 0);
        assert!(
            self.session
                .jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
    }
}

#[test]
fn controlled_terrain_jobs_complete_real_native_work_and_replay_one_physical_effect() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for row in ROWS {
            eprintln!("controlled positive {entry:?} {row}");
            let mut f = Fixture::new(row);
            let run = f
                .session
                .begin_agent_run(&f.session.document_id().to_string())
                .unwrap();
            f.authorize(entry, &run);
            let before = f.session.project_json().unwrap();
            let revision = f.session.revision();
            let layers = f.session.list_layers().len();
            let value = result(entry.call(&mut f.session, &run, f.request.clone()));
            let records = f.job_records();
            assert_eq!(records.len(), 1, "{entry:?} {row}");
            assert_eq!(records[0].operation_id.as_deref(), Some(row));
            assert_eq!(records[0].state, JobState::Completed, "{row}: {records:?}");
            f.assert_settled();
            match row {
                "terrain.layer.import" | "terrain.layer_url.import" => {
                    assert_eq!(value["layer"]["kind"], "terrain");
                    assert_eq!(f.session.list_layers().len(), layers + 1);
                }
                "terrain.surface.run" => {
                    assert_eq!(value["layer"]["kind"], "group");
                    assert_eq!(value["published"], true);
                    assert!(value["contour_count"].as_u64().unwrap() > 0);
                    assert_eq!(f.session.list_layers().len(), layers + 3);
                    let recipe = result(entry.call(
                        &mut f.session,
                        &run,
                        InvokeRequest::new(
                            "terrain.surface_recipe.get",
                            json!({"layer_id":value["layer"]["id"]}),
                        ),
                    ));
                    assert_eq!(
                        recipe["recipe"]["source_layer"],
                        f.request.arguments["source_layer_id"]
                    );
                }
                "terrain.contours.run" | "terrain.classes.run" => {
                    assert_eq!(value["layer"]["kind"], "vector");
                    assert!(value["feature_count"].as_u64().unwrap() > 0);
                    assert_eq!(f.session.list_layers().len(), layers + 1);
                    let id = value["layer"]["id"].as_str().unwrap();
                    let stored = f
                        .session
                        .terrain_vector_lineage(id)
                        .unwrap()
                        .unwrap()
                        .clone();
                    stored.validate().unwrap();
                    assert_eq!(
                        stored.input.source_layer.to_string(),
                        f.request.arguments["source_layer_id"].as_str().unwrap()
                    );
                    assert_eq!(value["feature_count"], stored.feature_count);
                    match &stored.product {
                        crate::derived_terrain::DerivedTerrainProduct::Contours(settings) => {
                            assert_eq!(row, "terrain.contours.run");
                            assert_eq!(
                                settings.interval_m(),
                                f.request.arguments["interval_m"].as_f64().unwrap()
                            );
                        }
                        crate::derived_terrain::DerivedTerrainProduct::ClassPolygons(settings) => {
                            assert_eq!(row, "terrain.classes.run");
                            assert_eq!(json!(settings.kind), f.request.arguments["kind"]);
                            assert_eq!(
                                json!(settings.boundaries_deg),
                                f.request.arguments["boundaries"]
                            );
                        }
                    }
                    let before_inspection = f.session.project_json().unwrap();
                    let inspected = result(entry.call(
                        &mut f.session,
                        &run,
                        InvokeRequest::new("terrain.vector_lineage.get", json!({"layer_id":id})),
                    ));
                    assert_eq!(inspected["lineage"], serde_json::to_value(&stored).unwrap());
                    assert_eq!(f.session.project_json().unwrap(), before_inspection);
                    assert_eq!(f.job_records(), records);
                }
                "terrain.source.verify" => assert_eq!(value["ready"], true),
                "terrain.mask.verify" => {
                    assert!(!value["dependencies"].as_array().unwrap().is_empty())
                }
                "terrain.pipeline.run" => {
                    assert_eq!(value["tiles"], 4);
                    assert!(value["valid_cells"].as_u64().unwrap() > 0);
                }
                "terrain.benchmark.run" => {
                    assert_eq!(value["cells"], 1024);
                    assert_eq!(value["tiles"], 4);
                    assert!(value["checksum"].as_f64().unwrap().is_finite());
                }
                _ => unreachable!(),
            }
            if row == "terrain.layer_url.import" {
                assert!(f.resolutions.load(Ordering::Acquire) > 0);
                assert!(
                    f.server
                        .requests()
                        .iter()
                        .any(|request| request.method == "GET" && request.status == 206)
                );
            } else {
                assert_eq!(f.resolutions.load(Ordering::Acquire), 0);
                assert!(f.server.requests().is_empty());
            }
            let snapshot = f.session.project_json().unwrap();
            let acquired = f.probe.requests.lock().unwrap().len();
            let http = f.server.requests().len();
            if row == "terrain.layer_url.import" {
                // Session policy approvals authorize one invocation. A consumed
                // approval never becomes permission for a retry; transport-level
                // cached operation receipts are a separate host contract.
                let consumed = entry.call(&mut f.session, &run, f.request.clone());
                assert!(
                    matches!(consumed, Outcome::Denied { ref reason_code, .. }
                    if reason_code == "policy.approval_unknown"),
                    "{}",
                    consumed.to_json()
                );
                assert_eq!(f.session.project_json().unwrap(), snapshot);
                assert_eq!(f.probe.requests.lock().unwrap().len(), acquired);
                assert_eq!(f.server.requests().len(), http);
                assert_eq!(f.job_records(), records);
                f.request.approval_id = None;
                f.authorize(entry, &run);
            }
            let replay = result(entry.call(&mut f.session, &run, f.request.clone()));
            assert_eq!(replay["id"], records[0].id.as_str());
            assert_eq!(replay["state"], "completed");
            assert_eq!(f.session.project_json().unwrap(), snapshot);
            assert_eq!(f.job_records().len(), 1);
            assert_eq!(
                f.probe.requests.lock().unwrap().len(),
                acquired,
                "{row}: replay reacquired source"
            );
            assert_eq!(f.server.requests().len(), http);
            if f.session.revision() != revision {
                assert_eq!(f.session.revision(), revision + 1);
                f.session.undo().unwrap();
                assert_eq!(
                    crate::revision::content_json(&f.session.project_json().unwrap()),
                    crate::revision::content_json(&before)
                );
                f.session.redo().unwrap();
                assert_eq!(
                    crate::revision::content_json(&f.session.project_json().unwrap()),
                    crate::revision::content_json(&snapshot)
                );
            } else {
                assert_eq!(snapshot, before, "{row}: read job changed document");
            }
            f.assert_settled();
        }
    }
}

struct HeldObserver {
    state: JobState,
    reached: Mutex<Option<mpsc::Sender<String>>>,
    release: Mutex<mpsc::Receiver<()>>,
}
impl JobObserver for HeldObserver {
    fn job_event(&self, event: &JobEvent) {
        if event.job.state == self.state
            && let Some(reached) = self.reached.lock().unwrap().take()
        {
            reached.send(event.job.id.to_string()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(CEILING)
                .expect("release held observer");
        }
    }
}
struct ArmWorker(Arc<Probe>);
impl JobObserver for ArmWorker {
    fn job_event(&self, event: &JobEvent) {
        if event.job.state == JobState::Running {
            self.0.armed.store(true, Ordering::Release);
        }
    }
}

#[test]
fn controlled_terrain_jobs_stop_independently_of_held_queued_observers_and_native_workers() {
    for row in ROWS {
        for hold_native in [false, true] {
            let mut f = Fixture::new(row);
            let run = f
                .session
                .begin_agent_run(&f.session.document_id().to_string())
                .unwrap();
            f.authorize(Entry::Invoke, &run);
            let before = f.session.project_json().unwrap();
            let undo = f.session.history.undo_step_id();
            let redo = f.session.history.redo_step_id();
            let registry = f.session.jobs();
            let (observed, observer_reached) = mpsc::channel();
            let (native, native_reached) = mpsc::channel();
            let (released, release) = mpsc::channel();
            if hold_native {
                *f.probe.hold.lock().unwrap() = Some((native, release));
                registry.set_observer(Some(Arc::new(ArmWorker(f.probe.clone()))));
            } else {
                registry.set_observer(Some(Arc::new(HeldObserver {
                    state: JobState::Queued,
                    reached: Mutex::new(Some(observed)),
                    release: Mutex::new(release),
                })));
            }
            let control = f.control.clone();
            let probe = f.probe.clone();
            let request = f.request.clone();
            let outcome = std::thread::scope(|scope| {
                let task = scope.spawn(|| Entry::Invoke.call(&mut f.session, &run, request));
                let id = if hold_native {
                    native_reached
                        .recv_timeout(CEILING)
                        .expect("actual worker resource boundary");
                    assert!(probe.live.load(Ordering::Acquire) > 0);
                    registry
                        .list()
                        .into_iter()
                        .find(|record| !record.state.is_terminal())
                        .unwrap()
                        .id
                        .to_string()
                } else {
                    observer_reached
                        .recv_timeout(CEILING)
                        .expect("held registration observer")
                };
                assert!(
                    registry
                        .retirement_snapshot()
                        .physical_live_job_ids
                        .contains(&id)
                );
                assert!(run.stop());
                assert!(
                    control.check_cancelled().is_err(),
                    "{row}: Stop cannot wait for a callback"
                );
                assert!(
                    registry
                        .retirement_snapshot()
                        .physical_live_job_ids
                        .contains(&id),
                    "{row}: physical lifetime ended before callback returned"
                );
                if hold_native {
                    assert!(
                        probe.live.load(Ordering::Acquire) > 0,
                        "{row}: grant released while callback is live"
                    );
                }
                released.send(()).unwrap();
                task.join().unwrap()
            });
            registry.set_observer(None);
            assert!(
                matches!(outcome, Outcome::Cancelled { .. }),
                "{row} hold_native={hold_native}: {}",
                outcome.to_json()
            );
            assert_eq!(f.session.project_json().unwrap(), before);
            assert_eq!(f.session.history.undo_step_id(), undo);
            assert_eq!(f.session.history.redo_step_id(), redo);
            let records = f.job_records();
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].state, JobState::Cancelled, "{row}: {records:?}");
            assert!(f.session.take_change_events().is_empty());
            f.assert_settled();
        }
    }
}

#[test]
fn controlled_terrain_preflight_stop_and_close_retain_real_grants_without_registering_a_job() {
    for row in [
        "terrain.classes.run",
        "terrain.contours.run",
        "terrain.mask.verify",
        "terrain.source.verify",
    ] {
        for close in [false, true] {
            let mut f = Fixture::new(row);
            let run = f
                .session
                .begin_agent_run(&f.session.document_id().to_string())
                .unwrap();
            let document = f.session.agent_document_control();
            let before = f.session.project_json().unwrap();
            let registry = f.session.jobs();
            let baseline_jobs = f.baseline_jobs.clone();
            let request = f.request.clone();
            let control = f.control.clone();
            let probe = f.probe.clone();
            let (reached, native) = mpsc::channel();
            let (released, release) = mpsc::channel();
            *f.probe.hold.lock().unwrap() = Some((reached, release));
            f.probe.armed.store(true, Ordering::Release);
            let outcome = std::thread::scope(|scope| {
                let task = scope.spawn(|| Entry::Invoke.call(&mut f.session, &run, request));
                native
                    .recv_timeout(CEILING)
                    .expect("actual descriptor preflight resource");
                assert_eq!(
                    registry.list(),
                    baseline_jobs,
                    "{row}: registration preceded preflight"
                );
                assert!(probe.live.load(Ordering::Acquire) > 0);
                if close {
                    document.invalidate();
                } else {
                    assert!(run.stop());
                }
                assert!(
                    control.check_cancelled().is_err(),
                    "{row}: token waited for native callback"
                );
                assert!(
                    probe.live.load(Ordering::Acquire) > 0,
                    "{row}: physical grant released early"
                );
                assert_eq!(registry.list(), baseline_jobs);
                released.send(()).unwrap();
                task.join().unwrap()
            });
            assert!(
                matches!(outcome, Outcome::Cancelled { job_id: None }),
                "{row}: {}",
                outcome.to_json()
            );
            assert_eq!(f.session.project_json().unwrap(), before);
            assert!(f.job_records().is_empty());
            assert!(f.session.take_change_events().is_empty());
            f.assert_settled();
        }
    }
}

#[test]
fn controlled_terrain_jobs_keep_factual_completion_when_stop_follows_terminal_publication() {
    for row in ROWS {
        let mut f = Fixture::new(row);
        let run = f
            .session
            .begin_agent_run(&f.session.document_id().to_string())
            .unwrap();
        f.authorize(Entry::Invoke, &run);
        let registry = f.session.jobs();
        let (observed, reached) = mpsc::channel();
        let (released, release) = mpsc::channel();
        registry.set_observer(Some(Arc::new(HeldObserver {
            state: JobState::Completed,
            reached: Mutex::new(Some(observed)),
            release: Mutex::new(release),
        })));
        let request = f.request.clone();
        let outcome = std::thread::scope(|scope| {
            let task = scope.spawn(|| Entry::Invoke.call(&mut f.session, &run, request));
            let id = match reached.recv_timeout(CEILING) {
                Ok(id) => id,
                Err(error) => {
                    let _ = released.send(());
                    let outcome = task.join().unwrap();
                    panic!(
                        "{row}: actual completed terminal event {error}; outcome={}",
                        outcome.to_json()
                    );
                }
            };
            assert!(
                registry
                    .retirement_snapshot()
                    .physical_live_job_ids
                    .contains(&id)
            );
            assert!(run.stop());
            assert_eq!(registry.record(&id).unwrap().state, JobState::Completed);
            released.send(()).unwrap();
            task.join().unwrap()
        });
        registry.set_observer(None);
        assert!(
            matches!(outcome, Outcome::Success { .. }),
            "{row}: {}",
            outcome.to_json()
        );
        assert_eq!(f.job_records()[0].state, JobState::Completed);
        f.assert_settled();
    }
}

#[test]
fn controlled_terrain_import_and_vector_jobs_stop_after_application_without_retaining_private_effects()
 {
    for row in [
        "terrain.layer.import",
        "terrain.layer_url.import",
        "terrain.contours.run",
        "terrain.surface.run",
        "terrain.classes.run",
    ] {
        let mut f = Fixture::new(row);
        if row == "terrain.layer.import" {
            // A valid extra TIFF tag changes its physical identity. The new
            // managed lease must not be confused with the fixture's old copy.
            let path = f._directory.path().join("dem.tif");
            let dataset = gdal::Dataset::open_ex(
                &path,
                gdal::DatasetOptions {
                    open_flags: gdal::GdalOpenFlags::GDAL_OF_RASTER
                        | gdal::GdalOpenFlags::GDAL_OF_UPDATE,
                    ..Default::default()
                },
            )
            .unwrap();
            dataset
                .rasterband(1)
                .unwrap()
                .set_no_data_value(Some(-9999.0))
                .unwrap();
            dataset.close().unwrap();
        }
        let run = f
            .session
            .begin_agent_run(&f.session.document_id().to_string())
            .unwrap();
        f.authorize(Entry::Invoke, &run);
        let before = f.session.project_json().unwrap();
        let assets = f.session.terrain_assets.retained_file_paths();
        let tables = f.session.db.as_ref().map(|db| {
            db.list_tables()
                .unwrap()
                .into_iter()
                .map(|table| table.name)
                .collect::<Vec<_>>()
        });
        let registry = f.session.jobs();
        let (entered, reached) = mpsc::channel();
        let (released, release) = mpsc::channel();
        f.session.terrain_job_before_publication =
            Some(Arc::new(crate::jobs::TerrainJobPublicationGate {
                entered,
                release: Mutex::new(release),
            }));
        let request = f.request.clone();
        let outcome = std::thread::scope(|scope| {
            let task = scope.spawn(|| Entry::Invoke.call(&mut f.session, &run, request));
            reached
                .recv_timeout(CEILING)
                .expect("actual commands and SQL reached final publication");
            let live = registry.retirement_snapshot().physical_live_job_ids;
            assert_eq!(live.len(), 1);
            assert!(run.stop());
            assert!(f.control.check_cancelled().is_err());
            assert_eq!(registry.retirement_snapshot().physical_live_job_ids, live);
            released.send(()).unwrap();
            task.join().unwrap()
        });
        assert!(
            matches!(outcome, Outcome::Cancelled { .. }),
            "{row}: {}",
            outcome.to_json()
        );
        assert_eq!(
            f.session.project_json().unwrap(),
            before,
            "{row}: uncompensated model"
        );
        assert_eq!(
            f.session.terrain_assets.retained_file_paths(),
            assets,
            "{row}: retained unreferenced private input"
        );
        assert_eq!(
            f.session.db.as_ref().map(|db| db
                .list_tables()
                .unwrap()
                .into_iter()
                .map(|table| table.name)
                .collect::<Vec<_>>()),
            tables,
            "{row}: committed-but-unaccepted SQL generation leaked"
        );
        assert_eq!(f.job_records()[0].state, JobState::Cancelled);
        assert!(f.session.take_change_events().is_empty());
        f.assert_settled();
    }
}

#[test]
fn controlled_terrain_jobs_reject_stopped_stale_closed_foreign_and_preview_before_acquisition() {
    for row in ROWS {
        for refusal in ["stop", "stale", "close", "foreign", "preview"] {
            let mut f = Fixture::new(row);
            let mut request = f.request.clone();
            let run = if refusal == "preview" {
                f.session
                    .begin_agent_run_scoped(
                        &f.session.document_id().to_string(),
                        Some(vec!["layer.tree.list".into()]),
                        false,
                    )
                    .unwrap()
            } else if refusal == "foreign" {
                let foreign = Session::new("Unrelated map");
                foreign
                    .begin_agent_run(&foreign.document_id().to_string())
                    .unwrap()
            } else {
                f.session
                    .begin_agent_run(&f.session.document_id().to_string())
                    .unwrap()
            };
            if refusal == "stop" {
                run.stop();
            }
            if refusal == "stale" {
                request.expected_revision = Some(f.session.revision() - 1);
                if row == "terrain.layer_url.import" {
                    // Policy is evaluated before revision preconditions; obtain
                    // real consent for this exact stale request, then prove it
                    // still cannot acquire a source or register a job.
                    f.request = request;
                    f.authorize(Entry::Invoke, &run);
                    request = f.request.clone();
                }
            }
            if refusal == "close" {
                f.session.agent_document_control().invalidate();
            }
            let before = f.session.project_json().unwrap();
            let outcome = Entry::Invoke.call(&mut f.session, &run, request);
            assert!(
                match refusal {
                    "stop" => matches!(outcome, Outcome::Cancelled { .. }),
                    "stale" => matches!(outcome, Outcome::StaleRevision { .. }),
                    "close" | "foreign" => matches!(outcome, Outcome::Denied { .. }),
                    "preview" =>
                        matches!(outcome, Outcome::Unavailable { ref state, .. } if state == "outside-interactive-preview"),
                    _ => unreachable!(),
                },
                "{row} {refusal}: {}",
                outcome.to_json()
            );
            assert_eq!(f.session.project_json().unwrap(), before);
            assert!(f.job_records().is_empty());
            f.assert_no_acquisition();
        }
    }
}

#[test]
fn controlled_terrain_writes_check_locks_and_readonly_before_source_acquisition() {
    for row in [
        "terrain.layer.import",
        "terrain.layer_url.import",
        "terrain.contours.run",
        "terrain.surface.run",
        "terrain.classes.run",
    ] {
        for read_only in [false, true] {
            let mut f = Fixture::new(row);
            if read_only {
                f.session.set_terrain_edit_permission(false);
            } else {
                let terrain = f
                    .session
                    .list_layers()
                    .into_iter()
                    .find(|layer| layer.kind == "terrain")
                    .unwrap()
                    .id;
                if matches!(row, "terrain.layer.import" | "terrain.layer_url.import") {
                    let parent = f
                        .session
                        .group_layers(&[terrain], "Locked destination")
                        .unwrap()
                        .id;
                    f.session.set_layer_locked(&parent, true).unwrap();
                    f.request.arguments["parent_id"] = json!(parent);
                } else {
                    f.session.set_layer_locked(&terrain, true).unwrap();
                }
            }
            f.session.take_change_events();
            let run = f
                .session
                .begin_agent_run(&f.session.document_id().to_string())
                .unwrap();
            f.authorize(Entry::Invoke, &run);
            let before = f.session.project_json().unwrap();
            let outcome = Entry::Invoke.call(&mut f.session, &run, f.request.clone());
            assert_eq!(
                outcome,
                denied(
                    row,
                    if read_only {
                        "terrain_writable"
                    } else {
                        "unlocked"
                    }
                )
            );
            assert_eq!(f.session.project_json().unwrap(), before);
            assert!(
                f.job_records().is_empty(),
                "{row} read_only={read_only}: {:?}",
                f.job_records()
            );
            f.assert_no_acquisition();
        }
    }
}

#[test]
fn controlled_terrain_mask_reports_actual_bounded_memory_refusal_without_effects() {
    let mut f = Fixture::new("terrain.mask.verify");
    let budget = TerrainMemoryBudget::new(64 << 20, 256 << 20).unwrap();
    assert_eq!(budget.limit(), 64 << 20);
    budget.install_resources(f.probe.clone()).unwrap();
    f.control = budget.control();
    f.session.terrain_job_test_control = Some(f.control.clone());
    f.session.terrain_source_validation_control = Some(f.control.clone());
    f.budget = budget;
    let run = f
        .session
        .begin_agent_run(&f.session.document_id().to_string())
        .unwrap();
    let before = f.session.project_json().unwrap();
    let outcome = Entry::Invoke.call(&mut f.session, &run, f.request.clone());
    assert!(
        matches!(&outcome, Outcome::Failed { message } if message.contains("terrain memory budget exceeded")),
        "{}",
        outcome.to_json()
    );
    assert_eq!(f.job_records().len(), 1);
    assert_eq!(f.job_records()[0].state, JobState::Failed);
    assert_eq!(f.session.project_json().unwrap(), before);
    assert!(f.session.take_change_events().is_empty());
    f.assert_settled();
}

struct RefuseJob;
impl crate::JobAdmission for RefuseJob {
    fn admit(
        &self,
        spec: &JobSpec,
        _live: &[JobRecord],
        _identity: &crate::JobAdmissionIdentity,
    ) -> crate::Admission {
        assert!(
            spec.inline,
            "controlled jobs never block Session awaiting release"
        );
        crate::Admission::Refuse {
            reason: "actual host heavy-job admission denied".into(),
        }
    }
}
#[test]
fn controlled_terrain_jobs_preserve_actual_host_job_and_native_resource_refusals() {
    for row in ROWS {
        for job_refusal in [false, true] {
            let mut f = Fixture::new(row);
            let run = f
                .session
                .begin_agent_run(&f.session.document_id().to_string())
                .unwrap();
            f.authorize(Entry::Invoke, &run);
            if job_refusal {
                f.session.set_job_admission(Some(Arc::new(RefuseJob)));
            } else {
                f.probe.refuse.store(true, Ordering::Release);
            }
            let before = f.session.project_json().unwrap();
            let outcome = Entry::Invoke.call(&mut f.session, &run, f.request.clone());
            assert!(
                matches!(&outcome, Outcome::Failed { message } if message.contains(
                    if job_refusal { "actual host heavy-job admission denied" }
                    else { "actual host grant refused for controlled terrain test" }
                )) || (job_refusal && matches!(&outcome, Outcome::Denied { .. })),
                "{row} job_refusal={job_refusal}: {}",
                outcome.to_json()
            );
            assert_eq!(f.session.project_json().unwrap(), before);
            assert!(f.session.take_change_events().is_empty());
            if job_refusal {
                assert!(f.job_records().is_empty());
                assert!(
                    f.server.requests().is_empty(),
                    "admission denied before remote opening"
                );
            } else {
                assert!(
                    !f.probe.requests.lock().unwrap().is_empty(),
                    "{row}: never reached actual native resource admission"
                );
                assert!(
                    f.job_records()
                        .iter()
                        .all(|record| record.state.is_terminal())
                );
            }
            f.assert_settled();
        }
    }
}

#[test]
fn controlled_terrain_local_routes_never_inherit_network_authority_from_source_descriptors() {
    for row in [
        "terrain.source.verify",
        "terrain.mask.verify",
        "terrain.contours.run",
        "terrain.surface.run",
        "terrain.classes.run",
    ] {
        let mut f = Fixture::new(row);
        let terrain = f
            .session
            .list_layers()
            .into_iter()
            .find(|layer| layer.kind == "terrain")
            .unwrap()
            .id;
        let Some(carto_core::LayerKind::Terrain { document }) = f
            .session
            .project
            .layer_mut(terrain.parse().unwrap())
            .map(|layer| &mut layer.kind)
        else {
            panic!("terrain fixture")
        };
        document.sources[0].location = TerrainLocation::Https { url: URL.into() };
        let run = f
            .session
            .begin_agent_run(&f.session.document_id().to_string())
            .unwrap();
        let before = f.session.project_json().unwrap();
        assert_eq!(
            Entry::Invoke.call(&mut f.session, &run, f.request.clone()),
            denied(row, "network")
        );
        assert_eq!(f.session.project_json().unwrap(), before);
        assert!(f.job_records().is_empty());
        f.assert_no_acquisition();
    }
    for row in ["terrain.layer.import", "terrain.pipeline.run"] {
        let mut f = Fixture::new(row);
        let vrt = f._directory.path().join("remote-child.vrt");
        remote_child_vrt(&vrt, URL);
        if row == "terrain.layer.import" {
            f.request.arguments = import_args(&vrt);
            f.request.arguments["copy_into_map"] = json!(false);
        } else {
            f.request.arguments["dem"] = json!(vrt);
        }
        let run = f
            .session
            .begin_agent_run(&f.session.document_id().to_string())
            .unwrap();
        let before = f.session.project_json().unwrap();
        let outcome = Entry::Invoke.call(&mut f.session, &run, f.request.clone());
        assert_eq!(
            problems(&outcome),
            vec![(
                if row == "terrain.layer.import" {
                    "/sources"
                } else {
                    "/dem"
                }
                .into(),
                "enum".into()
            )]
        );
        assert_eq!(f.session.project_json().unwrap(), before);
        assert_eq!(f.resolutions.load(Ordering::Acquire), 0);
        assert!(f.server.requests().is_empty());
        assert!(
            f.job_records()
                .iter()
                .all(|record| record.state == JobState::Failed)
        );
        f.assert_settled();
    }
    let mut f = Fixture::new("terrain.layer_url.import");
    let run = f
        .session
        .begin_agent_run(&f.session.document_id().to_string())
        .unwrap();
    f.authorize(Entry::Invoke, &run);
    let mut altered = f.request.clone();
    altered.arguments["url"] = json!("https://terrain.invalid/unapproved-other.tif");
    assert!(
        matches!(Entry::Invoke.call(&mut f.session,&run,altered),Outcome::Denied { reason_code,.. } if reason_code.starts_with("policy.approval_"))
    );
    f.assert_no_acquisition();
}

#[test]
fn controlled_terrain_jobs_report_real_missing_and_changed_inputs_without_document_effects() {
    for row in [
        "terrain.layer.import",
        "terrain.pipeline.run",
        "terrain.source.verify",
        "terrain.contours.run",
        "terrain.surface.run",
        "terrain.classes.run",
    ] {
        for changed in [false, true] {
            let mut f = Fixture::new(row);
            let path = if matches!(row, "terrain.layer.import" | "terrain.pipeline.run") {
                f._directory.path().join("dem.tif")
            } else {
                f.session
                    .terrain_assets
                    .retained_file_paths()
                    .into_iter()
                    .find(|path| path.extension().is_some_and(|ext| ext == "tif"))
                    .unwrap()
            };
            if changed {
                let mut bytes = std::fs::read(&path).unwrap();
                if matches!(row, "terrain.layer.import" | "terrain.pipeline.run") {
                    // The fresh-import/pipeline rows have no recorded hash;
                    // make an actual malformed file rather than claim any
                    // externally changed but valid file must be refused.
                    bytes.truncate(7);
                } else {
                    *bytes.last_mut().unwrap() ^= 1;
                }
                std::fs::write(&path, bytes).unwrap();
            } else {
                std::fs::remove_file(&path).unwrap();
            }
            let run = f
                .session
                .begin_agent_run(&f.session.document_id().to_string())
                .unwrap();
            let before = f.session.project_json().unwrap();
            let outcome = Entry::Invoke.call(&mut f.session, &run, f.request.clone());
            if row == "terrain.source.verify" {
                let value = result(outcome);
                assert_eq!(value["ready"], false);
                assert!(!value["diagnostics"].as_array().unwrap().is_empty());
                assert_eq!(
                    f.job_records()[0].state,
                    JobState::Completed,
                    "actual verification completed with a bad-input finding"
                );
            } else {
                assert!(
                    matches!(outcome, Outcome::Failed { .. }),
                    "{row}: {}",
                    outcome.to_json()
                );
                assert!(
                    f.job_records()
                        .iter()
                        .all(|record| record.state == JobState::Failed)
                );
            }
            assert_eq!(f.session.project_json().unwrap(), before);
            assert!(f.session.take_change_events().is_empty());
            assert_eq!(f.resolutions.load(Ordering::Acquire), 0);
            assert!(f.server.requests().is_empty());
            f.assert_settled();
        }
    }
}

fn constraint(s: &Session, layers: Vec<String>, kind: &str) -> crate::ConstraintRecord {
    serde_json::from_value(json!({"id":"","kind":kind,"text":"Explicit native QA constraint",
        "scope":{"document_id":s.document_id().to_string(),"layer_ids":layers,
            "region":if kind=="restrict_region" {json!({"min_x":0,"min_y":0,"max_x":1,"max_y":1})} else {Value::Null}},
        "provenance":{"source":"user_explicit","event_id":1},
        "lifetime":{"kind":"until_revoked"},"active":true})).unwrap()
}
#[test]
fn controlled_terrain_writes_refuse_unprovable_document_source_replacement_and_group_regions_before_acquisition()
 {
    for row in [
        "terrain.layer.import",
        "terrain.layer_url.import",
        "terrain.contours.run",
        "terrain.classes.run",
    ] {
        for scope in ["document", "source", "replacement", "destination"] {
            let mut f = Fixture::new(row);
            let terrain = f
                .session
                .list_layers()
                .into_iter()
                .find(|layer| layer.kind == "terrain")
                .unwrap()
                .id;
            let targets = match scope {
                "document" => vec![],
                "source" if matches!(row, "terrain.contours.run" | "terrain.classes.run") => {
                    vec![terrain]
                }
                "replacement" if matches!(row, "terrain.contours.run" | "terrain.classes.run") => {
                    let run = f
                        .session
                        .begin_agent_run(&f.session.document_id().to_string())
                        .unwrap();
                    let value = result(Entry::Invoke.call(&mut f.session, &run, f.request.clone()));
                    let id = value["layer"]["id"].as_str().unwrap().to_string();
                    f.request.arguments["replace_layer_id"] = json!(id);
                    f.request.idempotency_key = Some("constrained regeneration".into());
                    f.probe.requests.lock().unwrap().clear();
                    vec![id]
                }
                "destination" => {
                    if !f
                        .session
                        .list_layers()
                        .iter()
                        .any(|layer| layer.name == "lakes")
                    {
                        lakes(&mut f.session, &terrain, f._directory.path());
                    }
                    let group = f
                        .session
                        .group_layers(&[lakes_id(&f.session)], "Constrained destination")
                        .unwrap()
                        .id;
                    f.request.arguments["parent_id"] = json!(group);
                    vec![group]
                }
                _ => continue,
            };
            let record = constraint(&f.session, targets, "restrict_region");
            f.session.add_constraint(record).unwrap();
            f.session.take_change_events();
            let run = f
                .session
                .begin_agent_run(&f.session.document_id().to_string())
                .unwrap();
            f.authorize(Entry::Invoke, &run);
            let before = f.session.project_json().unwrap();
            let jobs = f.job_records();
            let outcome = Entry::Invoke.call(&mut f.session, &run, f.request.clone());
            assert!(
                matches!(outcome,Outcome::Denied{ref reason_code,..} if reason_code=="policy.constraint"),
                "{row}/{scope}: {}",
                outcome.to_json()
            );
            assert_eq!(f.session.project_json().unwrap(), before);
            assert_eq!(f.job_records(), jobs);
            f.assert_no_acquisition();
        }
    }
    for row in [
        "terrain.source.verify",
        "terrain.mask.verify",
        "terrain.pipeline.run",
        "terrain.benchmark.run",
    ] {
        let mut f = Fixture::new(row);
        let record = constraint(&f.session, vec![], "restrict_region");
        f.session.add_constraint(record).unwrap();
        let run = f
            .session
            .begin_agent_run(&f.session.document_id().to_string())
            .unwrap();
        let outcome = Entry::Invoke.call(&mut f.session, &run, f.request.clone());
        assert!(
            outcome.is_ok(),
            "{row}: a constraint does not forbid a read-only diagnostic: {}",
            outcome.to_json()
        );
        f.assert_settled();
    }
}
#[test]
fn controlled_terrain_regeneration_keeps_manual_labels_under_live_preservation_constraints() {
    for row in ["terrain.contours.run", "terrain.classes.run"] {
        let mut f = Fixture::new(row);
        let run = f
            .session
            .begin_agent_run(&f.session.document_id().to_string())
            .unwrap();
        let first = result(Entry::Invoke.call(&mut f.session, &run, f.request.clone()));
        let id = first["layer"]["id"].as_str().unwrap().to_string();
        f.session
            .set_label_override(
                &id,
                0,
                crate::LabelOverride {
                    text: Some("Manual label survives generation".into()),
                    position: Some([2600050.0, 1199950.0]),
                    ..Default::default()
                },
            )
            .unwrap();
        let labels = f.session.label_overrides(&id).unwrap();
        let record = constraint(&f.session, vec![id.clone()], "preserve_manual_labels");
        f.session.add_constraint(record).unwrap();
        f.request.arguments["replace_layer_id"] = json!(id);
        f.request.idempotency_key = Some("real regeneration preserving labels".into());
        let generation = result(Entry::Invoke.call(&mut f.session, &run, f.request.clone()));
        assert_eq!(generation["layer"]["id"], id);
        assert_eq!(f.session.label_overrides(&id).unwrap(), labels);
        assert_eq!(
            f.job_records().len(),
            2,
            "regeneration reached a second real worker"
        );
        assert!(
            f.job_records()
                .iter()
                .all(|job| job.state == JobState::Completed)
        );
        f.session.undo().unwrap();
        assert_eq!(f.session.label_overrides(&id).unwrap(), labels);
        f.session.redo().unwrap();
        assert_eq!(f.session.label_overrides(&id).unwrap(), labels);
        f.assert_settled();
    }
}

#[test]
fn controlled_terrain_url_denial_makes_no_requests_or_private_effects() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        let mut f = Fixture::new("terrain.layer_url.import");
        let run = f
            .session
            .begin_agent_run(&f.session.document_id().to_string())
            .unwrap();
        let before = f.session.project_json().unwrap();
        let undo = f.session.undo_label().map(str::to_owned);
        let redo = f.session.redo_label().map(str::to_owned);
        let assets = f.session.terrain_assets.retained_file_paths();
        let outcome = entry.call(&mut f.session, &run, f.request.clone());
        let Outcome::NeedsApproval {
            approval_id, scope, ..
        } = outcome
        else {
            panic!("actual URL import must request consent: {outcome:?}");
        };
        assert_eq!(scope, "terrain.layer_url.import");
        f.assert_no_acquisition();
        assert!(f.job_records().is_empty());
        assert!(f.session.revoke_approval(&approval_id));
        f.request.approval_id = Some(approval_id);
        let outcome = entry.call(&mut f.session, &run, f.request.clone());
        assert!(
            matches!(outcome, Outcome::Denied { ref reason_code, .. } if reason_code == "policy.approval_unknown"),
            "{outcome:?}"
        );
        f.assert_no_acquisition();
        assert!(f.job_records().is_empty());
        assert_eq!(f.session.project_json().unwrap(), before);
        assert_eq!(f.session.undo_label(), undo.as_deref());
        assert_eq!(f.session.redo_label(), redo.as_deref());
        assert_eq!(f.session.terrain_assets.retained_file_paths(), assets);
        assert!(f.session.take_change_events().is_empty());
    }
}
