//! Actual public controlled dispatch, with a private per-Session native control.
//! No fake handler, global runtime hook, environment change or inspection job.
use super::*;
use carto_terrain::{
    NativeResourceAdmission, NativeResourceGrant, NativeResourceRequest, TerrainMemoryBudget,
    TerrainReadError,
};
use carto_testkit::terrain::http::{HttpResource, ResponseGate, TerrainHttpServer};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

const CEILING: Duration = Duration::from_secs(30);
// NativeRaster::read_block's decoded values+validity charge, inside statistics
// after native open and scratch admission: this fixture is exactly 16×16.
const DECODED_WINDOW_BYTES: u64 = 16 * 16 * 9;
const LOGICAL_URL: &str = "https://terrain.invalid/inspection-stop.tif";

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
                crate::PreparedInvocation::Complete(value) => value.outcome().clone(),
                _ => panic!("source inspection is inline immutable work"),
            },
        }
    }
}
#[derive(Clone, Copy, Debug)]
enum Route {
    Local,
    Url,
}

struct Source {
    dir: tempfile::TempDir,
    path: std::path::PathBuf,
    server: TerrainHttpServer,
    resolutions: Arc<AtomicUsize>,
}
impl Source {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dem.tif");
        gradient_geotiff(&path);
        // Establish the fixture's real block layout independently, rather
        // than assign a source stage from a reservation ordinal alone.
        let dataset = gdal::Dataset::open(&path).unwrap();
        assert_eq!(dataset.rasterband(1).unwrap().block_size(), (16, 16));
        dataset.close().unwrap();
        let server = TerrainHttpServer::start();
        server.set(
            "/dem.tif",
            HttpResource::new(std::fs::read(&path).unwrap(), "\"source-v1\"", "image/tiff"),
        );
        Self {
            dir,
            path,
            server,
            resolutions: Arc::new(AtomicUsize::new(0)),
        }
    }
    fn attach(&self, s: &mut Session, control: &TerrainReadControl) {
        s.terrain_inspection_test_control = Some(control.clone());
        let url = self.server.url("/dem.tif");
        let resolutions = self.resolutions.clone();
        s.terrain_inspection_test_url_resolver = Some(Arc::new(move |logical| {
            assert_eq!(
                logical, LOGICAL_URL,
                "real HTTPS logical input reaches the existing resolver"
            );
            resolutions.fetch_add(1, Ordering::AcqRel);
            Ok(url.clone())
        }));
    }
    fn request(&self, route: Route) -> InvokeRequest {
        match route {
            Route::Local => {
                let mut source = TerrainSourceRequest::linked(self.path.to_str().unwrap());
                source.vertical_unit = Some(VerticalUnit::Metres);
                InvokeRequest::new("terrain.source.describe", json!({"source":source}))
            }
            Route::Url => InvokeRequest::new(
                "terrain.source_url.describe",
                json!({"url":LOGICAL_URL,"vertical_unit":"metres"}),
            ),
        }
    }
    fn assert_no_acquisition(&self, probe: &Probe) {
        assert_eq!(self.resolutions.load(Ordering::Acquire), 0);
        assert!(self.server.requests().is_empty());
        assert!(probe.requests.lock().unwrap().is_empty());
        assert_eq!(probe.used.load(Ordering::Acquire), 0);
    }
    fn assert_conditional_native_ranges(&self) {
        let requests = self.server.requests();
        assert!(!requests.is_empty());
        assert!(
            requests.iter().any(|r| r.method == "GET"
                && r.status == 206
                && r.headers
                    .get("if-match")
                    .is_some_and(|v| v == "\"source-v1\"")
                && r.headers.contains_key("range")),
            "native source open must have consumed real conditional range data before statistics admission"
        );
        assert!(
            requests
                .iter()
                .filter(|r| r.method == "GET")
                .all(|r| r.headers.contains_key("range"))
        );
    }
}

#[derive(Default)]
struct Probe {
    used: Arc<AtomicU64>,
    requests: Mutex<Vec<NativeResourceRequest>>,
    hold: Mutex<Option<(mpsc::Sender<NativeResourceRequest>, mpsc::Receiver<()>)>>,
}
#[derive(Debug)]
struct Grant {
    used: Arc<AtomicU64>,
    bytes: u64,
}
impl NativeResourceGrant for Grant {}
impl Drop for Grant {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}
impl NativeResourceAdmission for Probe {
    fn reserve(
        &self,
        request: NativeResourceRequest,
    ) -> Result<Arc<dyn NativeResourceGrant>, TerrainReadError> {
        self.requests.lock().unwrap().push(request);
        self.used.fetch_add(request.bytes, Ordering::AcqRel);
        let grant = Arc::new(Grant {
            used: self.used.clone(),
            bytes: request.bytes,
        });
        let held = if request.bytes == DECODED_WINDOW_BYTES {
            self.hold.lock().unwrap().take()
        } else {
            None
        };
        if let Some((reached, release)) = held {
            reached.send(request).unwrap();
            release
                .recv_timeout(CEILING)
                .expect("native admission callback must be released");
        }
        Ok(grant)
    }
    fn capacity_epoch(&self, _: u64) -> u64 {
        0
    }
}
fn resources(probe: &Arc<Probe>) -> (TerrainMemoryBudget, TerrainReadControl) {
    let budget = TerrainMemoryBudget::new(32 * 1024 * 1024, 128 * 1024 * 1024).unwrap();
    budget.install_resources(probe.clone()).unwrap();
    let control = budget.control();
    (budget, control)
}
fn session() -> Session {
    let mut s = Session::new("controlled source inspection");
    s.set_crs("EPSG:2056").unwrap();
    s.set_crs("EPSG:3857").unwrap();
    s.undo().unwrap();
    assert!(s.undo_label().is_some() && s.redo_label().is_some());
    s.take_change_events();
    s
}
struct Snapshot {
    project: String,
    revision: u64,
    undo: Option<String>,
    redo: Option<String>,
    jobs: Vec<JobRecord>,
}
impl Snapshot {
    fn capture(s: &mut Session) -> Self {
        assert!(s.take_change_events().is_empty());
        Self {
            project: s.project_json().unwrap(),
            revision: s.revision(),
            undo: s.undo_label().map(str::to_owned),
            redo: s.redo_label().map(str::to_owned),
            jobs: s.jobs().list(),
        }
    }
    fn assert_document(&self, s: &mut Session) {
        assert_eq!(s.project_json().unwrap(), self.project);
        assert_eq!(s.revision(), self.revision);
        assert_eq!(s.undo_label(), self.undo.as_deref());
        assert_eq!(s.redo_label(), self.redo.as_deref());
        assert!(s.take_change_events().is_empty());
    }
    fn assert_all(&self, s: &mut Session) {
        self.assert_document(s);
        assert_eq!(s.jobs().list(), self.jobs);
    }
}
fn approve(
    entry: Entry,
    s: &mut Session,
    run: &crate::AgentRunControl,
    request: InvokeRequest,
    source: &Source,
    probe: &Probe,
) -> InvokeRequest {
    let Outcome::NeedsApproval {
        approval_id, scope, ..
    } = entry.call(s, run, request.clone())
    else {
        panic!("actual Network approval required")
    };
    assert_eq!(scope, "terrain.source_url.describe");
    source.assert_no_acquisition(probe);
    s.grant_agent_approval(run, &approval_id).unwrap();
    InvokeRequest {
        approval_id: Some(approval_id),
        ..request
    }
}
fn assert_observations(value: &Value) {
    assert_eq!(value["driver"], "GTiff");
    assert_eq!(value["source"]["size"], json!([16, 16]));
    assert_eq!(value["statistics"]["sampled_positions"], 256);
    assert_eq!(value["statistics"]["valid_samples"], 256);
    assert_eq!(value["statistics"]["minimum_metres"], -50.);
    assert_eq!(value["statistics"]["maximum_metres"], 205.);
    assert_eq!(value["statistics"]["mean_metres"], 77.5);
}

#[test]
fn terrain_source_inspection_controlled_positive_matches_native_without_mutation() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for route in [Route::Local, Route::Url] {
            let source = Source::new();
            let mut s = session();
            let probe = Arc::new(Probe::default());
            let (budget, native) = resources(&probe);
            source.attach(&mut s, &native);
            let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
            let request = source.request(route);
            let request = match route {
                Route::Local => request,
                Route::Url => approve(entry, &mut s, &run, request, &source, &probe),
            };
            let before = Snapshot::capture(&mut s);
            let value = result(entry.call(&mut s, &run, request));
            assert_observations(&value);
            assert!(
                probe
                    .requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|r| r.bytes == DECODED_WINDOW_BYTES)
            );
            assert_eq!(budget.used_bytes(), 0);
            assert_eq!(probe.used.load(Ordering::Acquire), 0);
            assert!(native.check_cancelled().is_ok());
            match route {
                Route::Local => {
                    assert_eq!(source.resolutions.load(Ordering::Acquire), 0);
                    assert!(source.server.requests().is_empty());
                }
                Route::Url => source.assert_conditional_native_ranges(),
            }
            before.assert_all(&mut s);
            // Independent baseline uses the established uncontrolled/native inspector.
            let mut request = TerrainSourceRequest::linked(source.path.to_str().unwrap());
            request.vertical_unit = Some(VerticalUnit::Metres);
            let direct = result_json(
                &inspect_elevation_source(
                    &request,
                    &TerrainResolver::default(),
                    StatsMode::default(),
                    &read_control(),
                )
                .unwrap(),
            )
            .unwrap();
            assert_observations(&direct);
            for key in ["driver", "statistics", "warnings"] {
                assert_eq!(value[key], direct[key]);
            }
        }
    }
}

#[test]
fn terrain_source_inspection_prestopped_scoped_and_unapproved_calls_do_no_acquisition() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for route in [Route::Local, Route::Url] {
            let source = Source::new();
            let mut s = session();
            let probe = Arc::new(Probe::default());
            let (budget, native) = resources(&probe);
            source.attach(&mut s, &native);
            let scoped = s
                .begin_agent_run_scoped(
                    &s.document_id().to_string(),
                    Some(vec!["layer.tree.list".into()]),
                    false,
                )
                .unwrap();
            let before = Snapshot::capture(&mut s);
            assert!(
                matches!(entry.call(&mut s, &scoped, source.request(route)), Outcome::Unavailable { state, .. } if state == "outside-interactive-preview")
            );
            source.assert_no_acquisition(&probe);
            let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
            let request = source.request(route);
            let request = match route {
                Route::Local => request,
                Route::Url => {
                    let approved = approve(entry, &mut s, &run, request, &source, &probe);
                    let mut altered = approved.clone();
                    altered.arguments["url"] = json!("https://terrain.invalid/other.tif");
                    assert!(
                        matches!(entry.call(&mut s, &run, altered), Outcome::Denied { reason_code, .. } if reason_code.starts_with("policy.approval_"))
                    );
                    source.assert_no_acquisition(&probe);
                    approved
                }
            };
            assert!(run.stop());
            assert!(matches!(
                entry.call(&mut s, &run, request),
                Outcome::Cancelled { job_id: None }
            ));
            source.assert_no_acquisition(&probe);
            assert_eq!(budget.used_bytes(), 0);
            before.assert_all(&mut s);
        }
    }
}

#[test]
fn terrain_source_inspection_controlled_local_vrt_never_uses_the_network_resolver() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        let source = Source::new();
        let vrt = source.dir.path().join("remote-child.vrt");
        remote_child_vrt(&vrt, LOGICAL_URL);
        let mut s = session();
        let probe = Arc::new(Probe::default());
        let (budget, native) = resources(&probe);
        source.attach(&mut s, &native);
        let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let mut request = TerrainSourceRequest::linked(vrt.to_str().unwrap());
        request.vertical_unit = Some(VerticalUnit::Metres);
        let before = Snapshot::capture(&mut s);
        let outcome = entry.call(
            &mut s,
            &run,
            InvokeRequest::new("terrain.source.describe", json!({"source":request})),
        );
        assert_eq!(problems(&outcome), [("/source".into(), "enum".into())]);
        assert_eq!(source.resolutions.load(Ordering::Acquire), 0);
        assert!(source.server.requests().is_empty());
        assert_eq!(budget.used_bytes(), 0);
        assert_eq!(probe.used.load(Ordering::Acquire), 0);
        before.assert_all(&mut s);
    }
}

#[test]
fn terrain_source_inspection_stop_during_approved_url_acquisition_prevents_statistics() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        let source = Source::new();
        let mut s = session();
        let probe = Arc::new(Probe::default());
        let (budget, native) = resources(&probe);
        source.attach(&mut s, &native);
        let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let request = approve(
            entry,
            &mut s,
            &run,
            source.request(Route::Url),
            &source,
            &probe,
        );
        let gate = ResponseGate::default();
        let mut resource = HttpResource::new(
            std::fs::read(&source.path).unwrap(),
            "\"source-v1\"",
            "image/tiff",
        );
        resource.before_headers = Some(gate.clone());
        source.server.set("/dem.tif", resource);
        let before = Snapshot::capture(&mut s);
        let worker_run = run.clone();
        let (complete, completed) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let outcome = entry.call(&mut s, &worker_run, request);
            complete
                .send((s, outcome))
                .unwrap_or_else(|_| panic!("inspection result receiver remains owned"));
        });
        assert!(
            source.server.wait_for_requests(1, CEILING),
            "actual approved native HTTP acquisition entered"
        );
        assert_eq!(source.resolutions.load(Ordering::Acquire), 1);
        assert!(budget.used_bytes() > 0);
        assert_eq!(probe.used.load(Ordering::Acquire), budget.used_bytes());
        let admissions = probe.requests.lock().unwrap().len();
        assert!(
            !probe
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.bytes == DECODED_WINDOW_BYTES)
        );
        assert!(run.stop());
        assert!(native.check_cancelled().is_err());
        // A 30 s hang ceiling, not a latency target. The real native client
        // must observe its cancellation token without a server response release.
        let (mut s, outcome) = completed
            .recv_timeout(CEILING)
            .expect("native URL acquisition must cancel while HTTP headers stay gated");
        assert!(matches!(outcome, Outcome::Cancelled { job_id: None }));
        assert_eq!(budget.used_bytes(), 0);
        assert_eq!(probe.used.load(Ordering::Acquire), 0);
        assert_eq!(
            probe.requests.lock().unwrap().len(),
            admissions,
            "no later source/statistics reservation after Stop"
        );
        let requests = source.server.requests();
        assert_eq!(requests.len(), 1);
        assert!(
            !requests[0].completed,
            "the server's header callback has not returned"
        );
        before.assert_all(&mut s);
        gate.release();
        worker.join().unwrap();
        assert_eq!(
            source.server.requests().len(),
            1,
            "no later conditional/statistics request after Stop"
        );
    }
}

struct GatedObserver {
    reached: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}
impl JobObserver for GatedObserver {
    fn job_event(&self, event: &JobEvent) {
        if event.job.state == JobState::Cancelling {
            self.reached.send(()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(CEILING)
                .expect("independent observer release");
        }
    }
}

#[test]
fn terrain_source_inspection_stop_reaches_native_while_callback_and_job_observer_are_held() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for route in [Route::Local, Route::Url] {
            let source = Source::new();
            let mut s = session();
            let probe = Arc::new(Probe::default());
            let (budget, native) = resources(&probe);
            let (reached, waiting) = mpsc::channel();
            let (release_native, released) = mpsc::channel();
            *probe.hold.lock().unwrap() = Some((reached, released));
            source.attach(&mut s, &native);
            let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
            let request = source.request(route);
            let request = match route {
                Route::Local => request,
                Route::Url => approve(entry, &mut s, &run, request, &source, &probe),
            };
            // Foundation-style independent registry owner/observer setup, not an
            // inspection job or actual import/export qualification claim.
            s.active_agent_control = Some(run.clone());
            let JobTicket::New(job) = s
                .register_job(JobSpec::import("data.raster.import", JobRequest::default()))
                .unwrap()
            else {
                panic!("new independent registry owner")
            };
            s.active_agent_control = None;
            job.start().unwrap();
            let registry = s.jobs();
            let (observer_reached, observer_waiting) = mpsc::channel();
            let (release_observer, observer_released) = mpsc::channel();
            registry.set_observer(Some(Arc::new(GatedObserver {
                reached: observer_reached,
                release: Mutex::new(observer_released),
            })));
            let before = Snapshot::capture(&mut s);
            let worker_run = run.clone();
            let (complete, completed) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let outcome = entry.call(&mut s, &worker_run, request);
                complete
                    .send((s, outcome))
                    .unwrap_or_else(|_| panic!("inspection result receiver remains owned"));
            });
            let held = waiting
                .recv_timeout(CEILING)
                .expect("actual decoded native-window admission reached");
            assert_eq!(held.bytes, DECODED_WINDOW_BYTES);
            let requests_at_hold = probe.requests.lock().unwrap().len();
            assert!(
                requests_at_hold >= 3,
                "metadata and native scratch remain owned before decoded statistics allocation"
            );
            let retained = budget.used_bytes();
            assert!(retained > DECODED_WINDOW_BYTES);
            assert_eq!(probe.used.load(Ordering::Acquire), retained);
            let network_at_hold = source.server.requests().len();
            if matches!(route, Route::Url) {
                source.assert_conditional_native_ranges();
            }
            assert!(run.stop());
            observer_waiting
                .recv_timeout(CEILING)
                .expect("actual independent registry observer held");
            assert!(
                native.check_cancelled().is_err(),
                "the exact active native token must be signalled before either callback returns"
            );
            assert_eq!(budget.used_bytes(), retained);
            assert_eq!(probe.used.load(Ordering::Acquire), retained);
            assert!(
                matches!(completed.try_recv(), Err(mpsc::TryRecvError::Empty)),
                "Stop acknowledgement is not physical completion"
            );
            assert_eq!(probe.requests.lock().unwrap().len(), requests_at_hold);
            assert_eq!(source.server.requests().len(), network_at_hold);
            assert!(
                !run.stop(),
                "a held registry callback cannot block repeated independent Stop"
            );
            release_native.send(()).unwrap();
            let (mut s, outcome) = completed
                .recv_timeout(CEILING)
                .expect("native callback returned while registry observer remains held");
            worker.join().unwrap();
            assert!(matches!(outcome, Outcome::Cancelled { job_id: None }));
            assert_eq!(budget.used_bytes(), 0);
            assert_eq!(probe.used.load(Ordering::Acquire), 0);
            assert_eq!(
                probe.requests.lock().unwrap().len(),
                requests_at_hold,
                "no later native reservation starts after Stop"
            );
            assert_eq!(
                source.server.requests().len(),
                network_at_hold,
                "no later source request starts after Stop"
            );
            before.assert_document(&mut s);
            let jobs = s.jobs().list();
            assert_eq!(jobs.len(), before.jobs.len());
            assert_eq!(
                jobs.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
                before.jobs.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
            );
            let mut expected = before.jobs.clone();
            expected[0].state = JobState::Cancelling;
            expected[0].cancel_requested = true;
            assert_eq!(
                jobs, expected,
                "only the independent preexisting job's legitimate Stop transition is allowed"
            );
            assert_eq!(
                registry.record(job.id().as_str()).unwrap().state,
                JobState::Cancelling
            );
            release_observer.send(()).unwrap();
            registry.set_observer(None);
            assert!(matches!(
                job.finish::<()>(Err(crate::SessionError::Cancelled), Vec::new(), None),
                Err(crate::SessionError::Cancelled)
            ));
            assert_eq!(
                registry.record(jobs[0].id.as_str()).unwrap().state,
                JobState::Cancelled
            );
        }
    }
}
