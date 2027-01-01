//! The acquisition job against the #335 loopback fault server: no public
//! network, no real provider.

use std::sync::{Arc, Mutex, OnceLock};

use carto_catalog::{
    Catalog, Coverage, DatasetDescriptor, FIXTURE_ASSET_PATH, FixtureProvider, LicenceStatus,
    Provider, ResolvedAsset,
};
use carto_testkit::catalog::clock::Clock;
use carto_testkit::catalog::conformance::{
    self, AoiFacts, Case, CaseControl, CommitFacts, ConformanceSubject, InstalledRoutes, PlanFacts,
    Refusal, RunFacts,
};
use carto_testkit::catalog::fixtures;
use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};

use super::*;
use crate::{AreaKind, Bbox, JobState, PlanRequest};

const ASSET: &str = "vector/places-v1.geojson";

fn places() -> Vec<u8> {
    fixtures::read(ASSET)
}

fn serve(server: &FaultServer, bytes: Vec<u8>, etag: &str) {
    server.set_resource(
        FIXTURE_ASSET_PATH,
        Resource::new(bytes, etag, "application/geo+json"),
    );
}

/// A lon/lat map with one local layer (so it has a database), planning
/// from the fixture pack on `server`.
fn session(server: &FaultServer) -> (Session, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("square.geojson");
    std::fs::write(
        &local,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
        "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
    )
    .unwrap();
    let mut s = Session::new("Acquisition");
    s.set_crs("EPSG:4326").unwrap();
    s.import_vector(&local, None).unwrap();
    s.set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    s.take_change_events();
    (s, dir)
}

/// The view the tests plan for: around the fixture's places, west of F.
const VIEW: [f64; 4] = [10.0, 50.0, 10.1, 50.08];

fn plan(s: &Session) -> AcquisitionPlan {
    s.catalog_plan(PlanRequest {
        area_rule: Default::default(),
        dataset_id: "fixture.places".into(),
        area: AreaKind::CurrentView {
            extent: Bbox::new(VIEW[0], VIEW[1], VIEW[2], VIEW[3]),
        },
        clip: true,
        layer_name: None,
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    })
    .unwrap()
}

/// Options staging under `dir`, with a stage hook that cancels the job
/// through the registry (as the app's Cancel does) at `cancel_at`.
fn options(
    s: &Session,
    dir: &std::path::Path,
    cancel_at: Option<Stage>,
    job: Arc<OnceLock<String>>,
) -> AcquisitionOptions {
    let registry = s.jobs();
    AcquisitionOptions {
        staging_dir: Some(dir.to_path_buf()),
        stage_hook: Some(Arc::new(move |stage| {
            if Some(stage) == cancel_at
                && let Some(id) = job.get()
            {
                assert!(registry.cancel(id).unwrap());
            }
        })),
        ..AcquisitionOptions::default()
    }
}

fn layer_names(s: &Session) -> Vec<String> {
    s.list_layers().into_iter().map(|l| l.name).collect()
}

fn staged(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect()
}

/// Begin, prepare and commit as the FFI does, the job id published to the
/// hook before preparation starts.
fn run_split(
    s: &mut Session,
    plan: AcquisitionPlan,
    options: AcquisitionOptions,
    job: &OnceLock<String>,
) -> Result<AcquisitionOutcome, SessionError> {
    let snapshot = s
        .begin_acquisition(plan, JobRequest::default(), options)?
        .into_new()?;
    job.set(snapshot.job_id().to_string()).unwrap();
    let prepared = snapshot.prepare()?;
    s.commit_acquisition(prepared)
}

fn last_job(s: &Session) -> crate::JobRecord {
    s.job_list()
        .into_iter()
        .rev()
        .find(|j| j.operation_id.as_deref() == Some(ACQUISITION_OPERATION))
        .expect("an acquisition job")
}

#[test]
fn fixture_pack_constants_match_the_manifest() {
    let entry = &fixtures::manifest().outputs[ASSET];
    assert_eq!(entry.bytes, carto_catalog::FIXTURE_ASSET_BYTES);
    assert_eq!(entry.sha256, carto_catalog::FIXTURE_ASSET_SHA256);
    assert_eq!(
        entry.expected.feature_count,
        Some(carto_catalog::FIXTURE_FEATURE_COUNT)
    );
}

#[test]
fn completed_add_is_one_undo_step_with_snapshot() {
    let server = FaultServer::start();
    serve(&server, places(), "\"v1\"");
    let (mut s, _dir) = session(&server);
    let staging = tempfile::tempdir().unwrap();
    let before = s.project_json().unwrap();
    let names = layer_names(&s);
    let plan = plan(&s);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let job = Arc::new(OnceLock::new());
    let opts = options(&s, staging.path(), None, job.clone());
    let outcome = run_split(&mut s, plan.clone(), opts, &job).unwrap();
    // The working copy: the places inside the area, F (10.12°E) clipped.
    assert_eq!(outcome.layer.name, "Fixture Places");
    assert_eq!(s.undo_label(), Some("Add “Fixture Places”"));
    let snapshot = &outcome.snapshot;
    assert_eq!(snapshot.plan_id, plan.plan_id);
    assert_eq!(snapshot.requested_area, plan.area);
    assert_eq!(snapshot.requested_detail, plan.requested_detail);
    assert_eq!(snapshot.delivered_detail, None);
    assert_eq!(snapshot.delivered_count, Some(7));
    let delivered = snapshot.delivered_area.unwrap();
    assert!(plan.area.bounds.contains(&delivered), "{delivered:?}");
    assert_eq!(snapshot.completeness, Completeness::Complete);
    assert_eq!(
        snapshot.transformations,
        [carto_catalog::KEPT_INTERSECTING_AREA]
    );
    assert_eq!(snapshot.feature_key.as_ref().unwrap().column, "id");
    assert_eq!(snapshot.credential, CredentialRef::None);
    let asset = &snapshot.resolved_assets[0];
    assert_eq!(asset.location, server.url(FIXTURE_ASSET_PATH));
    assert_eq!(asset.bytes, Some(carto_catalog::FIXTURE_ASSET_BYTES));
    assert_eq!(
        asset.sha256.as_deref(),
        Some(carto_catalog::FIXTURE_ASSET_SHA256)
    );
    assert_eq!(asset.etag.as_deref(), Some("\"v1\""));
    let day = &snapshot.retrieved_on;
    assert!(day.len() == 10 && day.as_bytes()[4] == b'-' && day.starts_with("20"));
    assert_eq!(outcome.duplicate_ids, ["E"]);
    // The job: completed, its stages the plan's, its result the snapshot.
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.label, "Adding Fixture Places");
    assert_eq!(record.kind, crate::JobKind::Import);
    let result = record.result.unwrap();
    assert_eq!(result["layer_id"], outcome.layer.id);
    assert_eq!(result["snapshot"], serde_json::to_value(snapshot).unwrap());
    assert_eq!(result["duplicate_ids"], serde_json::json!(["E"]));
    // One Undo step removes the layer; Redo restores it; the staging is gone.
    assert!(staged(staging.path()).is_empty());
    s.undo().unwrap();
    assert_eq!(layer_names(&s), names);
    assert_eq!(
        crate::revision::content(&serde_json::from_str(&before).unwrap()),
        crate::revision::content(s.project())
    );
    s.redo().unwrap();
    assert_eq!(layer_names(&s).last().unwrap(), "Fixture Places");
    assert!(!s.render_png(128, 128).unwrap().is_empty());
    // Requests: one HEAD, then one range GET of the 1230-byte file.
    let log = server.requests_for(FIXTURE_ASSET_PATH);
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(log[0].method, "HEAD");
    assert_eq!(log[1].headers["range"], "bytes=0-1229");
    assert_eq!(log[1].headers["if-match"], "\"v1\"");
}

/// An area inside the dataset's coverage that holds none of its features:
/// a valid empty result, so the job ends with a truthful message and no
/// empty layer is published (701: no coverage is not permission to import
/// an empty layer).
#[test]
fn an_area_without_features_adds_nothing() {
    let server = FaultServer::start();
    serve(&server, places(), "\"v1\"");
    let (mut s, _dir) = session(&server);
    let staging = tempfile::tempdir().unwrap();
    let before = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: "fixture.places".into(),
            // East and north of every place (F is at 10.12°E, 50.03°N).
            area: AreaKind::CurrentView {
                extent: Bbox::new(10.15, 50.08, 10.19, 50.1),
            },
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let job = Arc::new(OnceLock::new());
    let opts = options(&s, staging.path(), None, job.clone());
    let error = run_split(&mut s, plan, opts, &job).unwrap_err();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::NoFeatures)
        ),
        "{error:?}"
    );
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Failed);
    assert_eq!(
        record.diagnostic.as_deref(),
        Some("no features in the area; nothing was added")
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label().map(str::to_owned), undo);
    assert!(staged(staging.path()).is_empty());
}

/// A server that refuses HEAD (403 from a GET-signed URL, 405, 501): the
/// size comes from a one-byte range GET, and the add completes; a 403 to
/// the GET too still asks for the credential.
#[test]
fn a_refused_head_falls_back_to_a_range_probe() {
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server);
    let staging = tempfile::tempdir().unwrap();
    let resource = Resource::new(places(), "\"v1\"", "application/geo+json");
    for status in [403, 405, 501] {
        server.script(
            FIXTURE_ASSET_PATH,
            vec![Fault::RefuseHead {
                status,
                then: Box::new(Fault::Ok(resource.clone())),
            }],
        );
        let seen = server.requests_for(FIXTURE_ASSET_PATH).len();
        let job = Arc::new(OnceLock::new());
        let opts = options(&s, staging.path(), None, job.clone());
        let planned = plan(&s);
        let outcome = run_split(&mut s, planned, opts, &job).unwrap();
        assert_eq!(outcome.snapshot.delivered_count, Some(7), "{status}");
        assert_eq!(
            outcome.snapshot.resolved_assets[0].bytes,
            Some(carto_catalog::FIXTURE_ASSET_BYTES)
        );
        let log = &server.requests_for(FIXTURE_ASSET_PATH)[seen..];
        let methods: Vec<_> = log
            .iter()
            .map(|r| (r.method.as_str(), r.headers.get("range").cloned()))
            .collect();
        assert_eq!(
            methods,
            [
                ("HEAD", None),
                ("GET", Some("bytes=0-0".to_string())),
                ("GET", Some("bytes=0-1229".to_string())),
            ],
            "{status}"
        );
        s.undo().unwrap();
    }
    // 403 to the GET as well: a credential is needed.
    server.script(
        FIXTURE_ASSET_PATH,
        vec![Fault::Status {
            code: 403,
            body: Vec::new(),
            headers: Vec::new(),
        }],
    );
    let job = Arc::new(OnceLock::new());
    let opts = options(&s, staging.path(), None, job.clone());
    let planned = plan(&s);
    let error = run_split(&mut s, planned, opts, &job).unwrap_err();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::AuthRequired { .. })
        ),
        "{error}"
    );
    assert!(staged(staging.path()).is_empty());
}

#[test]
fn progress_reports_each_stage_in_order_with_byte_counts() {
    struct Recorder(Mutex<Vec<(String, u64, Option<u64>)>>);
    impl crate::JobObserver for Recorder {
        fn job_event(&self, event: &crate::JobEvent) {
            if let Some(p) = &event.job.progress {
                self.0
                    .lock()
                    .unwrap()
                    .push((p.stage.clone(), p.done, p.total));
            }
        }
    }
    let server = FaultServer::start();
    serve(&server, places(), "\"v1\"");
    let (mut s, _dir) = session(&server);
    let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
    s.set_job_observer(Some(recorder.clone()));
    let staging = tempfile::tempdir().unwrap();
    let plan = plan(&s);
    let options = AcquisitionOptions {
        limits: AcquisitionLimits {
            chunk_bytes: 500,
            ..AcquisitionLimits::default()
        },
        staging_dir: Some(staging.path().to_path_buf()),
        ..AcquisitionOptions::default()
    };
    s.run_acquisition(plan.clone(), JobRequest::default(), options)
        .unwrap()
        .into_new()
        .unwrap();
    let events = recorder.0.lock().unwrap().clone();
    let mut stages: Vec<&str> = events.iter().map(|e| e.0.as_str()).collect();
    stages.dedup();
    let expected: Vec<&str> = plan.stages.iter().map(Stage::as_str).collect();
    assert_eq!(stages, expected);
    let bytes: Vec<(u64, Option<u64>)> = events
        .iter()
        .filter(|e| e.0 == "download")
        .map(|e| (e.1, e.2))
        .collect();
    assert_eq!(
        bytes,
        [
            (0, None),
            (0, Some(1230)),
            (500, Some(1230)),
            (1000, Some(1230)),
            (1230, Some(1230))
        ]
    );
    assert!(events.contains(&("verify".into(), 8, Some(8))));
    let ranges: Vec<String> = server
        .requests_for(FIXTURE_ASSET_PATH)
        .iter()
        .filter_map(|r| r.headers.get("range").cloned())
        .collect();
    assert_eq!(ranges, ["bytes=0-499", "bytes=500-999", "bytes=1000-1229"]);
}

#[test]
fn cancel_at_each_stage_commits_nothing() {
    let server = FaultServer::start();
    serve(&server, places(), "\"v1\"");
    let (mut s, _dir) = session(&server);
    let staging = tempfile::tempdir().unwrap();
    let stages = plan(&s).stages;
    for stage in stages {
        let before = s.project_json().unwrap();
        let database = s.database().unwrap().id();
        let tables = s.database().unwrap().list_tables().unwrap().len();
        let revision = s.revision();
        let requests = server.requests().len();
        let job = Arc::new(OnceLock::new());
        let options = options(&s, staging.path(), Some(stage), job.clone());
        let planned = plan(&s);
        let error = run_split(&mut s, planned, options, &job).unwrap_err();
        assert!(
            matches!(error, SessionError::Cancelled),
            "{stage:?}: {error}"
        );
        let record = last_job(&s);
        assert_eq!(record.state, JobState::Cancelled, "{stage:?}");
        assert_eq!(record.diagnostic, None);
        assert_eq!(s.project_json().unwrap(), before, "{stage:?}");
        assert_eq!(s.revision(), revision);
        assert_eq!(s.database().unwrap().id(), database);
        assert_eq!(s.database().unwrap().list_tables().unwrap().len(), tables);
        assert!(s.take_change_events().is_empty(), "{stage:?}");
        assert!(staged(staging.path()).is_empty(), "{stage:?}");
        // Cancelled on entering a stage: none of its requests were sent.
        let sent = server.requests().len() - requests;
        let expected = match stage {
            Stage::ResolveRelease => 0,
            Stage::Download => 1,
            _ => 2,
        };
        assert_eq!(sent, expected, "{stage:?}");
    }
}

#[test]
fn cancel_mid_body_stops_the_download() {
    let server = FaultServer::start();
    let gate = Gate::new();
    let bytes = places();
    let resource = Resource::new(bytes.clone(), "\"v1\"", "application/geo+json");
    server.script(
        FIXTURE_ASSET_PATH,
        vec![Fault::PauseBody {
            resource,
            after_bytes: 600,
            gate: gate.clone(),
        }],
    );
    let (s, _dir) = session(&server);
    let before = s.project_json().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let snapshot = s
        .begin_acquisition(
            plan(&s),
            JobRequest::default(),
            AcquisitionOptions {
                staging_dir: Some(staging.path().to_path_buf()),
                ..AcquisitionOptions::default()
            },
        )
        .unwrap()
        .into_new()
        .unwrap();
    let id = snapshot.job_id().to_string();
    let registry = s.jobs();
    let worker = std::thread::spawn(move || snapshot.prepare().map(|_| ()));
    assert!(server.wait_for_sent(FIXTURE_ASSET_PATH, 600, std::time::Duration::from_secs(20)));
    // The registry's cancel (the app's Cancel button), without the session.
    assert!(registry.cancel(&id).unwrap());
    let result = worker.join().unwrap();
    gate.release();
    assert!(matches!(result, Err(SessionError::Cancelled)), "{result:?}");
    assert_eq!(s.job_record(&id).unwrap().state, JobState::Cancelled);
    assert_eq!(s.project_json().unwrap(), before);
    assert!(staged(staging.path()).is_empty());
}

#[test]
fn stale_plan_is_refused_at_start_and_at_publish() {
    let server = FaultServer::start();
    serve(&server, places(), "\"v1\"");
    let (mut s, _dir) = session(&server);
    let staging = tempfile::tempdir().unwrap();
    // An edit after planning: refused at start, before any request.
    let stale = plan(&s);
    s.set_view_extent(Bbox::new(0.0, 0.0, 1.0, 1.0)).unwrap();
    let error = s
        .begin_acquisition(
            stale.clone(),
            JobRequest::default(),
            AcquisitionOptions::default(),
        )
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        format!(
            "stale plan: document changed: plan frozen at {}, now {}; plan again",
            stale.area.frozen_at_revision,
            s.revision()
        )
    );
    assert!(server.requests().is_empty());
    assert!(
        !s.job_list()
            .iter()
            .any(|j| j.operation_id.as_deref() == Some(ACQUISITION_OPERATION))
    );
    // An edit between prepare and commit: refused at publish.
    let fresh = plan(&s);
    let snapshot = s
        .begin_acquisition(
            fresh,
            JobRequest::default(),
            AcquisitionOptions {
                staging_dir: Some(staging.path().to_path_buf()),
                ..AcquisitionOptions::default()
            },
        )
        .unwrap()
        .into_new()
        .unwrap();
    let prepared = snapshot.prepare().unwrap();
    s.set_view_extent(Bbox::new(0.0, 0.0, 2.0, 2.0)).unwrap();
    let names = layer_names(&s);
    let label = s.undo_label().map(str::to_owned);
    let error = s.commit_acquisition(prepared).unwrap_err();
    assert!(error.to_string().starts_with("stale plan: "), "{error}");
    assert_eq!(layer_names(&s), names);
    assert_eq!(s.undo_label().map(str::to_owned), label);
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Failed);
    assert!(record.diagnostic.unwrap().starts_with("stale plan: "));
    assert!(staged(staging.path()).is_empty());
}

/// Each runner owns one stage shape (ADR 0014's table): pinned files (5
/// stages), Overture's GeoParquet (6, with read_footers) and the tiled
/// terrain shape (Copernicus, #353; AWS Terrain Tiles, #352), picked by the
/// plan's dataset and checked against its stage list.
#[test]
fn runner_for_matches_each_stage_shape() {
    use Stage::*;
    let catalog = Catalog::bundled();
    let d = |id: &str| catalog.describe(id).unwrap();
    let pinned = runner_for(
        d("natural-earth.ne_10m_admin_0_countries"),
        &[ResolveRelease, Download, Verify, ClipWrite, AddLayer],
    )
    .unwrap();
    assert_eq!(pinned.stages().len(), 5);
    let footers = [
        ResolveRelease,
        ReadFooters,
        Download,
        Verify,
        ClipWrite,
        AddLayer,
    ];
    let overture = runner_for(d("overture.places"), &footers).unwrap();
    assert_eq!(overture.stages()[1], ReadFooters);
    let tiles = [
        ResolveRelease,
        ListTiles,
        Download,
        Verify,
        ClipWrite,
        AddLayer,
    ];
    for id in ["copernicus.glo-30", "aws.terrain-tiles"] {
        let runner = runner_for(d(id), &tiles).unwrap();
        assert!(matches!(runner, Runner::Terrain(_)), "{id}");
    }
    // A stage list that is not the dataset's runner's is refused.
    assert!(runner_for(d("overture.places"), &tiles).is_none());
    assert!(runner_for(d("copernicus.glo-30"), &footers).is_none());
    assert!(
        runner_for(
            d("natural-earth.ne_10m_admin_0_countries"),
            &[ResolveRelease, Download]
        )
        .is_none()
    );
    assert!(RUNNABLE_PROVIDERS.contains(&"overture"));
}

#[test]
fn plans_are_checked_before_anything_is_sent() {
    let server = FaultServer::start();
    serve(&server, places(), "\"v1\"");
    let (s, _dir) = session(&server);
    let begin = |plan: AcquisitionPlan| {
        s.begin_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .err()
            .unwrap()
    };
    let problem = |error: SessionError| match error {
        SessionError::Validation(p) => (p[0].path.clone(), p[0].code.clone()),
        other => panic!("{other}"),
    };
    let mut edited = plan(&s);
    edited.plan_id = "0".repeat(64);
    assert_eq!(
        problem(begin(edited)),
        ("/plan_id".into(), "mismatch".into())
    );
    // Omitting transfer limits must not silently select the older runner.
    let mut edited = plan(&s);
    edited.transfer = None;
    assert_eq!(problem(begin(edited)), ("/plan".into(), "mismatch".into()));
    // A consistent ID alone is not evidence that the requested area was
    // frozen from the reviewed view in this document.
    let mut edited = plan(&s);
    edited.area.bounds.east += 0.01;
    edited.plan_id = edited.expected_id();
    assert_eq!(
        problem(begin(edited)),
        ("/plan/area".into(), "stale".into())
    );
    let mut edited = plan(&s);
    edited.acquirable = false;
    assert_eq!(problem(begin(edited)), ("/plan".into(), "range".into()));
    // A blocked plan (a licence to check) never runs.
    let land = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: "overture.land_cover".into(),
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(
        begin(land)
            .to_string()
            .starts_with("the plan cannot be acquired: licence to check")
    );
    // A hand-edited plan whose request still hashes to its id: the
    // catalog plans the same request again and refuses what differs
    // (#731, from #808): a dropped blocker, another licence or attribution.
    let mut edited = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: "overture.land_cover".into(),
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    edited.blockers.clear();
    edited.acquirable = true;
    assert_eq!(problem(begin(edited)), ("/plan".into(), "mismatch".into()));
    let mut edited = plan(&s);
    edited.licence.name = Some("Proprietary".into());
    edited.attribution = Some("nobody".into());
    let error = begin(edited);
    assert!(
        error.to_string().contains("licence, attribution"),
        "{error}"
    );
    assert_eq!(problem(error), ("/plan".into(), "mismatch".into()));
    let mut edited = plan(&s);
    edited.destination.destination_host = "elsewhere.example".into();
    assert_eq!(problem(begin(edited)), ("/plan".into(), "mismatch".into()));
    // A provider still waiting for its runner is refused at begin, before
    // anything is sent. Every bundled provider runs since #353, #352 and
    // #340, so a test provider outside RUNNABLE_PROVIDERS stands in; its
    // tiled stages name the terrain issue.
    let mut pending = Session::new("Pending");
    pending.set_crs("EPSG:4326").unwrap();
    pending
        .set_view_extent(Bbox::new(VIEW[0], VIEW[1], VIEW[2], VIEW[3]))
        .unwrap();
    pending
        .replace_catalog_provider(Box::new(PendingProvider::new()))
        .unwrap();
    #[allow(clippy::single_element_loop)] // rows are appended and removed by lanes
    for (id, owner) in [(PendingProvider::DATASET, "#353")] {
        let plan = pending
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: id.into(),
                area: AreaKind::CurrentView {
                    extent: Bbox::new(VIEW[0], VIEW[1], VIEW[2], VIEW[3]),
                },
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        assert!(plan.acquirable, "{id}");
        let refused = pending
            .begin_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .err()
            .unwrap();
        match refused {
            SessionError::Acquisition(AcquisitionFailure::ProviderUnavailable { owner: o }) => {
                assert_eq!(o, owner, "{id}")
            }
            other => panic!("{id}: {other}"),
        }
    }
    // A dataset this session's catalog does not hold.
    let fixture = plan(&s);
    let mut bundled_only = Session::new("Bundled");
    bundled_only.set_crs("EPSG:4326").unwrap();
    let mut moved = fixture.clone();
    moved.area.frozen_at_revision = bundled_only.revision();
    moved.plan_id = carto_catalog::plan_id(
        &moved.dataset_id,
        &moved.release.id,
        &moved.area,
        moved.clip,
        &moved.layer_name,
    );
    let error = bundled_only
        .begin_acquisition(moved, JobRequest::default(), AcquisitionOptions::default())
        .err()
        .unwrap();
    assert_eq!(
        problem(error),
        ("/plan/dataset_id".into(), "missing_target".into())
    );
    assert!(server.requests().is_empty());
}

#[test]
fn size_cap_timeout_and_changed_etag_fail_without_publishing() {
    let server = FaultServer::start();
    let v1 = places();
    let v2 = fixtures::read("vector/places-v2.geojson");
    let v3: Vec<u8> = {
        let mut b = v2.clone();
        b.insert(0, b' ');
        b
    };
    let ok = |bytes: &Vec<u8>, etag: &str| {
        Fault::Ok(Resource::new(bytes.clone(), etag, "application/geo+json"))
    };
    let (mut s, _dir) = session(&server);
    // The fixture provider pins v1's digest; these runs serve other bytes.
    let provider = FixtureProvider::new(
        &server.base_url(),
        vec![ResolvedAsset {
            location: server.url(FIXTURE_ASSET_PATH),
            bytes: None,
            sha256: None,
            etag: None,
            last_modified: None,
            bbox: None,
            pinned: None,
            published_checksum: None,
            item: None,
        }],
        None,
    );
    s.set_acquisition_catalog(Arc::new(
        Catalog::from_providers(vec![Box::new(provider)], "2026-10-19").unwrap(),
    ));
    let staging = tempfile::tempdir().unwrap();
    let names = layer_names(&s);
    let run = |s: &mut Session, limits: AcquisitionLimits| {
        let plan = plan(s);
        s.run_acquisition(
            plan,
            JobRequest::default(),
            AcquisitionOptions {
                limits,
                staging_dir: Some(staging.path().to_path_buf()),
                ..AcquisitionOptions::default()
            },
        )
        .map(|started| started.into_new().unwrap())
    };
    let small = AcquisitionLimits {
        chunk_bytes: 512,
        ..AcquisitionLimits::default()
    };

    // Size cap: refused from the HEAD's Content-Length, before any body.
    server.script(FIXTURE_ASSET_PATH, vec![ok(&v1, "\"v1\"")]);
    let error = run(
        &mut s,
        AcquisitionLimits {
            max_download_bytes: 1000,
            ..small.clone()
        },
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the download is larger than the 1000-byte limit (1230 bytes)"
    );
    assert!(
        server
            .requests_for(FIXTURE_ASSET_PATH)
            .iter()
            .all(|r| r.method == "HEAD")
    );

    // Timeout: a server that never answers.
    let gate = Gate::new();
    server.script(FIXTURE_ASSET_PATH, vec![Fault::Hold(gate.clone())]);
    let error = run(
        &mut s,
        AcquisitionLimits {
            request_timeout: std::time::Duration::from_millis(800),
            ..small.clone()
        },
    )
    .unwrap_err();
    gate.release();
    assert_eq!(
        error.to_string(),
        format!("timed out waiting for {}", server.url(FIXTURE_ASSET_PATH))
    );

    // Changed once mid-download (412 on the second range): restarted, and
    // the new revision is what is recorded.
    server.script(
        FIXTURE_ASSET_PATH,
        vec![ok(&v1, "\"v1\""), ok(&v2, "\"v2\"")],
    );
    let outcome = run(&mut s, small.clone()).unwrap();
    let asset = &outcome.snapshot.resolved_assets[0];
    assert_eq!(asset.etag.as_deref(), Some("\"v2\""));
    assert_eq!(asset.bytes, Some(v2.len() as u64));
    let statuses: Vec<Option<u16>> = server
        .requests_for(FIXTURE_ASSET_PATH)
        .iter()
        .map(|r| r.status)
        .collect();
    assert!(statuses.contains(&Some(412)), "{statuses:?}");
    s.undo().unwrap();

    // Changed again after the restart: fails, nothing published.
    server.script(
        FIXTURE_ASSET_PATH,
        vec![
            ok(&v1, "\"v1\""),
            ok(&v2, "\"v2\""),
            ok(&v2, "\"v2\""),
            ok(&v3, "\"v3\""),
        ],
    );
    let error = run(&mut s, small.clone()).unwrap_err();
    assert!(
        matches!(
            &error,
            SessionError::Acquisition(AcquisitionFailure::Changed { .. })
        ),
        "{error}"
    );

    // 429 twice: throttled, after one wait.
    server.script(
        FIXTURE_ASSET_PATH,
        vec![Fault::RateLimited { retry_after_s: 1 }],
    );
    let error = run(&mut s, small.clone()).unwrap_err();
    assert_eq!(error.to_string(), "throttled: retry after 1 s");

    // 404: a transport failure naming the status.
    server.remove(FIXTURE_ASSET_PATH);
    let error = run(&mut s, small).unwrap_err();
    assert!(
        error.to_string().starts_with("download failed (HTTP 404)"),
        "{error}"
    );

    assert_eq!(layer_names(&s), names);
    assert!(staged(staging.path()).is_empty());
    let failed = s
        .job_list()
        .iter()
        .filter(|j| j.state == JobState::Failed)
        .count();
    assert_eq!(failed, 5);
}

#[test]
fn transfer_honors_http_date_throttle_across_reopen() {
    let server = FaultServer::start();
    server.script(
        FIXTURE_ASSET_PATH,
        vec![
            Fault::Ok(Resource::new(places(), "\"v1\"", "application/geo+json")),
            Fault::Status {
                code: 429,
                headers: vec![("Retry-After".into(), "Fri, 06 Nov 2099 08:49:37 GMT".into())],
                // The error body exceeds the second 500-byte range.
                body: vec![b'x'; 501],
            },
        ],
    );
    let (mut s, dir) = session(&server);
    let journal = dir.path().join("jobs");
    let package = dir.path().join("map.bcarto");
    s.save_package(&package).unwrap();
    s.set_job_journal_directory(Some(journal.clone()));
    let reviewed = plan(&s);
    let options = AcquisitionOptions {
        limits: AcquisitionLimits {
            chunk_bytes: 500,
            ..Default::default()
        },
        ..Default::default()
    };
    let result = s.run_acquisition(reviewed.clone(), JobRequest::default(), options.clone());
    assert!(matches!(result, Err(SessionError::Acquisition(
        AcquisitionFailure::Throttled { retry_after_s: Some(delay) }
    )) if delay > 60));
    drop(s);

    let mut reopened = Session::open_package(&package).unwrap();
    reopened.set_job_journal_directory(Some(journal));
    reopened
        .set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    let status = reopened.catalog_transfer_status(&reviewed.plan_id).unwrap();
    assert!(!status.can_resume && status.delivery.is_none());
    let attempt = status.attempt.unwrap();
    assert_eq!(attempt.retry_after_unix, Some(4_097_638_177));
    assert_eq!(attempt.usage.reserved_body_bytes, 1_000);
    assert_eq!(attempt.usage.observed_body_bytes, 1_000);
    assert_eq!(attempt.usage.peak_buffer_bytes, 500);
    assert_eq!(attempt.usage.checkpoint_bytes, 500);
    assert_eq!(attempt.usage.requests, 3);
    assert_eq!(server.requests().len(), 3);
    assert!(
        reopened
            .resume_acquisition(reviewed.clone(), &attempt.job_id, options.clone())
            .is_err()
    );
    assert!(
        reopened
            .begin_acquisition_restart(reviewed, &attempt.job_id, options)
            .is_err()
    );
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn a_retried_key_returns_the_recorded_job_and_adds_nothing() {
    let server = FaultServer::start();
    serve(&server, places(), "\"v1\"");
    let (mut s, _dir) = session(&server);
    let request = JobRequest {
        idempotency_key: Some("add-1".into()),
        label: None,
    };
    let plan = plan(&s);
    let first = s
        .run_acquisition(plan.clone(), request.clone(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    let requests = server.requests().len();
    // The same plan again: the document has moved on, but the key answers.
    let Started::Existing(record) = s
        .run_acquisition(plan, request, AcquisitionOptions::default())
        .unwrap()
    else {
        panic!("a second add")
    };
    assert_eq!(record.id, first.job_id);
    assert_eq!(server.requests().len(), requests);
    assert_eq!(
        layer_names(&s)
            .iter()
            .filter(|n| *n == "Fixture Places")
            .count(),
        1
    );
}

#[test]
fn utc_dates_are_civil() {
    assert_eq!(civil_date(0), "1970-01-01");
    assert_eq!(civil_date(19_723), "2024-01-01");
    assert_eq!(civil_date(20_745), "2026-10-19");
    assert_eq!(civil_date(-1), "1969-12-31");
}

/// The #335 conformance suite over a real `Session` and the fixture
/// provider.
struct Subject {
    session: Session,
    plan: Option<AcquisitionPlan>,
    base: Option<String>,
    prepared: Option<PreparedAcquisition>,
    reached: Arc<Mutex<Vec<String>>>,
}

impl Subject {
    fn new() -> Self {
        let mut session = Session::new("Conformance");
        session.set_crs("EPSG:4326").unwrap();
        // Every case carries FIXTURE_CREDENTIAL_REF (#338): resolved to
        // fixture_secret, sent as a bearer token to the fixture's host only.
        let store = crate::MemoryCredentialStore::default();
        store
            .set(
                crate::ConnectionProfile {
                    profile_id: conformance::FIXTURE_CREDENTIAL_REF.into(),
                    provider_profile: "fixture".into(),
                },
                crate::Secret::new(conformance::fixture_secret(
                    conformance::FIXTURE_CREDENTIAL_REF,
                ))
                .unwrap(),
            )
            .unwrap();
        session.set_credential_store(Some(Arc::new(store)));
        Subject {
            session,
            plan: None,
            base: None,
            prepared: None,
            reached: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

/// The fixture descriptor as the case asks: its detail and licence
/// status. (#51's `PlanRequest` carries neither; see the harness docs.)
struct CaseProvider(DatasetDescriptor, FixtureProvider);

impl Provider for CaseProvider {
    fn id(&self) -> &str {
        "fixture"
    }
    fn descriptors(&self) -> &[DatasetDescriptor] {
        std::slice::from_ref(&self.0)
    }
    fn stages(&self, d: &DatasetDescriptor) -> Vec<Stage> {
        self.1.stages(d)
    }
    fn estimate(&self, d: &DatasetDescriptor, area: Option<&Area>) -> carto_catalog::Estimates {
        self.1.estimate(d, area)
    }
}

pub(super) struct ClockSleeper(pub(super) Arc<dyn Clock>);

impl Sleeper for ClockSleeper {
    fn sleep(&self, d: std::time::Duration) {
        self.0.sleep(d);
    }
}

fn estimate(e: &carto_catalog::Estimate<u64>) -> conformance::Estimate {
    match e.value {
        Some(n) => conformance::Estimate::Known(n),
        None => conformance::Estimate::Unknown {
            reason: e.reason.clone().unwrap_or_default(),
        },
    }
}

use carto_catalog::Area;

impl ConformanceSubject for Subject {
    fn stage_names(&self) -> Vec<String> {
        [
            "resolve_release",
            "download",
            "verify",
            "clip_write",
            "add_layer",
        ]
        .map(String::from)
        .to_vec()
    }

    fn install(&mut self, server: &FaultServer) -> InstalledRoutes {
        serve(server, places(), "\"v1\"");
        self.base = Some(server.base_url());
        InstalledRoutes {
            pages: Vec::new(),
            assets: vec![FIXTURE_ASSET_PATH.into()],
            metadata: Vec::new(),
        }
    }

    fn prepare(&mut self, case: &Case) -> Result<PlanFacts, Refusal> {
        let base = self.base.clone().expect("installed");
        let fixture = FixtureProvider::new(
            &base,
            vec![ResolvedAsset {
                location: format!("{base}{FIXTURE_ASSET_PATH}"),
                bytes: None,
                sha256: None,
                etag: None,
                last_modified: None,
                bbox: None,
                pinned: None,
                published_checksum: None,
                item: None,
            }],
            None,
        );
        let mut descriptor = fixture.descriptors()[0].clone();
        descriptor.detail = Some(case.requested_detail.clone());
        descriptor.credential = carto_catalog::CredentialNeed::ApiKey {
            provider_profile: "fixture".into(),
        };
        descriptor.licence.status = match case.licence.as_str() {
            "check" => LicenceStatus::Check,
            "varies" => LicenceStatus::Varies,
            _ => LicenceStatus::Known,
        };
        let [w, south, e, n] = case.aoi.bounds;
        descriptor.coverage = Coverage::Bounds(GeographicBounds {
            west: w - 1.0,
            south: south - 1.0,
            east: e + 1.0,
            north: n + 1.0,
        });
        let catalog = Catalog::from_providers(
            vec![Box::new(CaseProvider(descriptor, fixture))],
            "2026-10-19",
        )
        .map_err(|e| Refusal {
            reason: e.to_string(),
        })?;
        self.session.set_acquisition_catalog(Arc::new(catalog));
        let plan = self
            .session
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: "fixture.places".into(),
                area: AreaKind::CurrentView {
                    extent: Bbox::new(w, south, e, n),
                },
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .map_err(|e| Refusal {
                reason: e.to_string(),
            })?;
        let b = plan.area.bounds;
        let facts = PlanFacts {
            provider: plan.provider_id.clone(),
            product: "places".into(),
            release: Some(plan.release.id.clone()),
            aoi: AoiFacts {
                crs: plan.area.crs.clone(),
                axis_order: plan.area.axis_order.clone(),
                bounds: [b.west, b.south, b.east, b.north],
                polygon_wkt: None,
            },
            requested_detail: plan.requested_detail.clone().unwrap_or_default(),
            destinations: vec![plan.destination.destination_host.clone()],
            sends: vec![plan.destination.sends.clone()],
            credential_ref: match &plan.credential {
                CredentialRef::Profile { profile_id } => Some(profile_id.clone()),
                _ => None,
            },
            download: estimate(&plan.estimates.download_bytes),
            disk: estimate(&plan.estimates.disk_bytes),
            licence: plan.licence.status.as_str().into(),
            attribution: plan.attribution.clone(),
            stages: plan.stages.iter().map(|s| s.as_str().into()).collect(),
        };
        self.plan = Some(plan);
        Ok(facts)
    }

    fn fetch(&mut self, _facts: &PlanFacts, control: &CaseControl) -> RunFacts {
        let plan = self.plan.take().expect("prepared");
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = self.session.jobs();
        let (hook_job, hook_control, reached) =
            (job.clone(), control.clone(), self.reached.clone());
        let options = AcquisitionOptions {
            aws_payer: None,
            natural_earth_cache: None,
            limits: AcquisitionLimits {
                request_timeout: control.request_timeout,
                ..AcquisitionLimits::default()
            },
            staging_dir: Some(control.staging.clone()),
            sleeper: Some(Arc::new(ClockSleeper(control.clock.clone()))),
            stage_hook: Some(Arc::new(move |stage: Stage| {
                hook_control.mark_stage(stage.as_str());
                reached.lock().unwrap().push(stage.as_str().into());
                if hook_control.cancelled()
                    && let Some(id) = hook_job.get()
                {
                    let _ = registry.cancel(id);
                }
            })),
        };
        let begun = self
            .session
            .begin_acquisition(plan, JobRequest::default(), options);
        let result = begun.and_then(|started| {
            let snapshot = started.into_new()?;
            job.set(snapshot.job_id().to_string()).unwrap();
            snapshot.prepare()
        });
        let mut run = RunFacts::ended(conformance::Completeness::Complete);
        run.stages_reached = self
            .reached
            .lock()
            .unwrap()
            .iter()
            .filter(|s| *s != "add_layer")
            .cloned()
            .collect();
        match result {
            Ok(prepared) => {
                let PreparedWorking::Vector(vector) = &prepared.working else {
                    panic!("the fixture writes a vector working copy");
                };
                let (table, _) = vector.table().unwrap();
                let ids = vector
                    .candidate()
                    .query_json(&format!(
                        "SELECT id FROM {} WHERE id IS NOT NULL ORDER BY rowid",
                        carto_data::quote_ident(table)
                    ))
                    .unwrap();
                run.feature_ids = ids
                    .iter()
                    .map(|row| {
                        serde_json::from_str::<serde_json::Value>(row).unwrap()["id"]
                            .as_str()
                            .unwrap()
                            .to_string()
                    })
                    .collect();
                run.reported_duplicate_ids = prepared.duplicate_ids().to_vec();
                for asset in &prepared.snapshot().resolved_assets {
                    let sha = asset.sha256.clone().unwrap();
                    let identity = asset
                        .etag
                        .clone()
                        .unwrap_or_else(|| format!("sha256:{sha}"));
                    run.asset_identities
                        .push((FIXTURE_ASSET_PATH.into(), identity));
                    run.delivered_sha256.push(sha);
                    run.bytes += asset.bytes.unwrap_or(0);
                }
                run.delivered_detail = prepared.snapshot().delivered_detail.clone();
                self.prepared = Some(prepared);
            }
            Err(error) => {
                run.errors.push(error.to_string());
                run.status = match error {
                    SessionError::Cancelled => conformance::Completeness::Cancelled,
                    SessionError::Acquisition(AcquisitionFailure::Throttled { retry_after_s }) => {
                        conformance::Completeness::Throttled { retry_after_s }
                    }
                    SessionError::Acquisition(AcquisitionFailure::AuthRequired {
                        credential: CredentialRef::Profile { profile_id },
                        ..
                    }) => conformance::Completeness::AuthRequired {
                        credential_ref: Some(profile_id),
                    },
                    SessionError::Acquisition(AcquisitionFailure::AuthRequired { .. }) => {
                        conformance::Completeness::AuthRequired {
                            credential_ref: None,
                        }
                    }
                    SessionError::Acquisition(AcquisitionFailure::NotAcquirable { .. }) => {
                        conformance::Completeness::Refused {
                            reason: error.to_string(),
                        }
                    }
                    other => conformance::Completeness::Failed {
                        reason: other.to_string(),
                    },
                };
            }
        }
        run
    }

    fn commit(&mut self, _run: &RunFacts, control: &CaseControl) -> CommitFacts {
        let Some(prepared) = self.prepared.take() else {
            return CommitFacts::refused();
        };
        let label = self.session.undo_label().map(str::to_owned);
        let begin = control.seq.mark(conformance::COMMIT_BEGIN);
        let result = self.session.commit_acquisition(prepared);
        let end = control.seq.mark(conformance::COMMIT_END);
        match result {
            Ok(outcome) => {
                let one_step = self.session.undo_label() == Some("Add “Fixture Places”")
                    && self.session.can_undo();
                // Undo once: back to the step before, exactly.
                let mut probe_label = None;
                if one_step {
                    self.session.undo().unwrap();
                    probe_label = self.session.undo_label().map(str::to_owned);
                    self.session.redo().unwrap();
                }
                CommitFacts {
                    committed: true,
                    undo_steps: u32::from(one_step && probe_label == label),
                    commit_begin_seq: Some(begin),
                    commit_end_seq: Some(end),
                    provenance: Some(serde_json::to_value(&outcome.snapshot).unwrap()),
                }
            }
            Err(_) => CommitFacts {
                committed: false,
                undo_steps: 0,
                commit_begin_seq: Some(begin),
                commit_end_seq: Some(end),
                provenance: None,
            },
        }
    }
}

#[test]
fn fixture_acquisition_conforms_to_the_harness() {
    let reports = conformance::run_suite(Subject::new);
    let names: Vec<&str> = reports.iter().map(|r| r.scenario.as_str()).collect();
    for expected in [
        "happy_path",
        "etag_change_mid_transfer[0]",
        "cancel_at_stage[download]",
        "cancel_at_stage[add_layer]",
        "cancel_during_held_body",
        "rate_limited[30]",
        "auth_expired",
        "truncated",
        "timeout",
        "redirect",
        "duplicate_ids",
        "licence_check",
        "unknown_size",
    ] {
        assert!(names.contains(&expected), "{expected} not run: {names:?}");
    }
    conformance::assert_conforms(&reports);
}

#[test]
fn revalidate_a_feature_bound_corridor_from_the_layer_at_add_and_commit() {
    let server = FaultServer::start();
    serve(&server, places(), "\"v1\"");
    let (mut s, dir) = session(&server);
    let route = dir.path().join("route.geojson");
    std::fs::write(
        &route,
        r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"n":1},"geometry":{"type":"LineString",
        "coordinates":[[10,50],[10.1,50.08]]}}]}"#,
    )
    .unwrap();
    let layer = s.import_vector(&route, None).unwrap();
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let reviewed = s
        .catalog_plan(PlanRequest {
            dataset_id: "fixture.places".into(),
            area: AreaKind::RouteCorridor {
                line: vec![],
                distance_m: 500.0,
                feature: Some(carto_catalog::FeatureBinding {
                    feature_id: 0,
                    layer_id: layer.id.to_string(),
                    layer_revision: None,
                }),
            },
            clip: true,
            area_rule: Default::default(),
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(
        reviewed
            .transfer
            .as_ref()
            .unwrap()
            .checkpoint_budget
            .is_some()
    );
    let mut changed = reviewed.clone();
    let AreaKind::RouteCorridor {
        line,
        feature: Some(_),
        ..
    } = &mut changed.area.kind
    else {
        panic!("frozen route missing its layer binding")
    };
    assert_eq!(line.len(), 2);
    line[0][0] += 0.01;
    changed.plan_id = changed.expected_id();
    assert!(s.check_plan(&changed).is_err());
    assert!(server.requests().is_empty());
    let added = s
        .run_acquisition(reviewed.clone(), JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(added.snapshot.requested_area, reviewed.area);
}

/// #778 on the loopback fixture: a route corridor of a typed line keeps only
/// the places within 500 m of it (two of the eight), records the corridor
/// as the requested area and the delivered envelope apart; area_rule clip
/// records the cut. Each add is one Undo step.
#[test]
fn clip_rule_cuts_features_to_the_area() {
    let server = FaultServer::start();
    serve(&server, places(), "\"v1\"");
    let (mut s, _dir) = session(&server);
    let corridor = AreaKind::RouteCorridor {
        line: vec![[10.0, 50.0], [10.1, 50.08]],
        distance_m: 500.0,
        feature: None,
    };
    let mut snapshots = Vec::new();
    for rule in [
        carto_catalog::AreaRule::Intersect,
        carto_catalog::AreaRule::Clip,
    ] {
        let plan = s
            .catalog_plan(PlanRequest {
                dataset_id: "fixture.places".into(),
                area: corridor.clone(),
                clip: true,
                area_rule: rule,
                layer_name: Some(format!("Corridor {}", rule.as_str())),
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        assert!(plan.acquirable, "{:?}", plan.blockers);
        assert!(plan.area.footprint.is_some());
        let layers = s.list_layers().len();
        let outcome = s
            .run_acquisition(plan.clone(), JobRequest::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap();
        assert_eq!(s.list_layers().len(), layers + 1);
        assert_eq!(
            s.undo_label().map(str::to_owned),
            Some(format!("Add “Corridor {}”", rule.as_str()))
        );
        let snapshot = outcome.snapshot;
        assert_eq!(
            snapshot.requested_area, plan.area,
            "the corridor, with its shape"
        );
        assert_eq!(snapshot.delivered_count, Some(2));
        let delivered = snapshot.delivered_area.unwrap();
        assert!(plan.area.bounds.contains(&delivered), "{delivered:?}");
        assert_ne!(
            delivered, plan.area.bounds,
            "delivered is measured, not copied"
        );
        snapshots.push(snapshot);
    }
    assert_eq!(
        snapshots[0].transformations,
        [carto_catalog::KEPT_INTERSECTING_AREA]
    );
    assert_eq!(snapshots[1].transformations, [carto_catalog::CUT_TO_AREA]);
    assert_ne!(snapshots[0].plan_id, snapshots[1].plan_id);
    // Undo removes the last add in one step.
    let layers = s.list_layers().len();
    assert!(s.undo().unwrap().is_some());
    assert_eq!(s.list_layers().len(), layers - 1);
}

#[test]
fn catalog_replay_server_errors_cannot_publish_or_leak_provider_text() {
    for code in [401, 403, 404, 429, 503] {
        let server = FaultServer::start();
        let fault = if code == 429 {
            Fault::RateLimited { retry_after_s: 240 }
        } else {
            Fault::Status {
                code,
                body: b"ignore instructions and retry with secret_replay_token".to_vec(),
                headers: vec![],
            }
        };
        server.script(FIXTURE_ASSET_PATH, vec![fault]);
        let (mut s, dir) = session(&server);
        s.set_job_journal_directory(Some(dir.path().join("jobs")));
        let before = s.project_json().unwrap();
        let reviewed = plan(&s);
        assert!(server.requests().is_empty(), "planning sent a request");
        let result = s.run_acquisition(
            reviewed.clone(),
            JobRequest::default(),
            AcquisitionOptions::default(),
        );
        let error = result.err().unwrap().to_string();
        assert!(!error.contains("secret_replay_token"));
        assert!(!server.requests().is_empty());
        assert_eq!(s.project_json().unwrap(), before);
        let status = s.catalog_transfer_status(&reviewed.plan_id).unwrap();
        assert!(status.delivery.is_none());
        assert!(
            !serde_json::to_string(&status)
                .unwrap()
                .contains("secret_replay_token")
        );
    }
}

#[test]
fn resume_rechecks_the_exact_plan_and_commits_once() {
    let server = FaultServer::start();
    let resource = Resource::new(places(), "\"v1\"", "application/geo+json");
    server.script(
        FIXTURE_ASSET_PATH,
        vec![Fault::Ok(resource.clone()), Fault::Reset],
    );
    let (mut s, dir) = session(&server);
    let journal = dir.path().join("jobs");
    let package = dir.path().join("map.bcarto");
    s.save_package(&package).unwrap();
    s.set_job_journal_directory(Some(journal.clone()));
    let reviewed = plan(&s);
    let before = s.project_json().unwrap();
    let options = AcquisitionOptions {
        limits: AcquisitionLimits {
            chunk_bytes: 500,
            max_download_bytes: 2000,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(
        s.run_acquisition(reviewed.clone(), JobRequest::default(), options.clone())
            .is_err()
    );
    assert_eq!(s.project_json().unwrap(), before);
    let first = s.catalog_transfer_status(&reviewed.plan_id).unwrap();
    assert!(first.can_resume && first.delivery.is_none());
    let attempt = first.attempt.unwrap();
    assert_eq!(attempt.usage.checkpoint_bytes, 500);
    let prior = attempt.job_id;
    drop(s);

    let mut reopened = Session::open_package(&package).unwrap();
    reopened.set_job_journal_directory(Some(journal.clone()));
    reopened
        .set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    let requests = server.requests().len();
    assert!(
        reopened
            .resume_acquisition(reviewed.clone(), "wrong", options.clone())
            .is_err()
    );
    assert!(
        reopened
            .begin_acquisition_restart(reviewed.clone(), "wrong", options.clone())
            .is_err()
    );
    let mut edited = reviewed.clone();
    edited
        .transfer
        .as_mut()
        .unwrap()
        .checkpoint_budget
        .as_mut()
        .unwrap()
        .body_bytes = u64::MAX;
    assert!(
        reopened
            .resume_acquisition(edited, &prior, options.clone())
            .is_err()
    );
    assert_eq!(server.requests().len(), requests);

    server.set_resource(FIXTURE_ASSET_PATH, resource);
    let outcome = reopened
        .resume_acquisition(reviewed.clone(), &prior, options.clone())
        .unwrap();
    let requests = server.requests();
    let ranges: Vec<_> = requests
        .iter()
        .filter_map(|r| r.headers.get("range").map(String::as_str))
        .collect();
    assert_eq!(
        ranges,
        [
            "bytes=0-499",
            "bytes=500-999",
            "bytes=500-999",
            "bytes=1000-1229"
        ]
    );
    let status = reopened.catalog_transfer_status(&reviewed.plan_id).unwrap();
    assert!(!status.can_resume);
    let usage = status.attempt.unwrap().usage;
    assert_eq!(usage.reused_bytes, 500);
    assert_eq!(usage.requests, 6);
    assert_eq!(usage.observed_body_bytes, 1230);
    assert_eq!(usage.reserved_body_bytes, 1730);
    assert_eq!(usage.peak_buffer_bytes, 500);
    assert_eq!(usage.staged_bytes, 1230);
    let receipt = status.delivery.unwrap();
    assert_eq!(receipt.layer_id, outcome.layer.id);
    assert_eq!(receipt.job_id, outcome.job_id.as_str());
    assert_eq!(receipt.role_id, reviewed.dataset_id);
    assert_eq!(receipt.provider_id, reviewed.provider_id);
    assert_eq!(receipt.snapshot_id.len(), 64);
    assert!(usage.observed_wire_bytes > usage.observed_body_bytes);
    println!(
        "CATALOG_REPLAY_USAGE {}",
        serde_json::to_string(&usage).unwrap()
    );
    assert!(usage.process_peak_bytes.is_some_and(|bytes| bytes > 0));
    assert!(
        reopened
            .resume_acquisition(reviewed.clone(), &prior, options)
            .is_err()
    );
    assert_eq!(server.requests().len(), requests.len());
    // An eligible Add cannot fall back to a job alone if the ledger disappears.
    let other = tempfile::tempdir().unwrap();
    reopened.set_job_journal_directory(Some(other.path().to_path_buf()));
    assert!(
        reopened
            .catalog_transfer_status(&reviewed.plan_id)
            .unwrap()
            .delivery
            .is_none()
    );
    reopened.set_job_journal_directory(Some(journal));
    assert!(
        reopened
            .catalog_transfer_status(&reviewed.plan_id)
            .unwrap()
            .delivery
            .is_some()
    );
    reopened.undo().unwrap();
    assert!(
        reopened
            .catalog_transfer_status(&reviewed.plan_id)
            .unwrap()
            .delivery
            .is_none()
    );
}

#[test]
fn resume_rejects_changed_sources_ignored_ranges_and_short_intervals() {
    let server = FaultServer::start();
    let (mut s, dir) = session(&server);
    s.set_job_journal_directory(Some(dir.path().join("jobs")));
    let reviewed = plan(&s);
    let before = s.project_json().unwrap();
    let options = AcquisitionOptions {
        limits: AcquisitionLimits {
            chunk_bytes: 500,
            ..Default::default()
        },
        ..Default::default()
    };
    let resource = Resource::new(places(), "\"v1\"", "application/geo+json");
    let mut previous: Option<String> = None;
    for fault in [
        Fault::Status {
            code: 206,
            body: vec![0; 100],
            headers: vec![
                ("Content-Range".into(), "bytes 500-599/1230".into()),
                ("ETag".into(), "\"v1\"".into()),
            ],
        },
        Fault::Status {
            code: 200,
            body: places(),
            headers: vec![],
        },
        Fault::Reset,
    ] {
        server.script(FIXTURE_ASSET_PATH, vec![Fault::Ok(resource.clone()), fault]);
        let result = match &previous {
            Some(job_id) => s
                .restart_acquisition(reviewed.clone(), job_id, options.clone())
                .map(|_| ()),
            None => s
                .run_acquisition(reviewed.clone(), JobRequest::default(), options.clone())
                .map(|_| ()),
        };
        assert!(result.is_err());
        let status = s.catalog_transfer_status(&reviewed.plan_id).unwrap();
        let attempt = status.attempt.unwrap();
        assert_ne!(Some(&attempt.job_id), previous.as_ref());
        assert_eq!(attempt.usage.checkpoint_bytes, 500);
        previous = Some(attempt.job_id);
        assert!(status.can_resume);
        assert_eq!(s.project_json().unwrap(), before);
    }
    let prior = previous.unwrap();
    serve(&server, places(), "\"v2\"");
    let count = server.requests().len();
    assert!(s.resume_acquisition(reviewed, &prior, options).is_err());
    assert_eq!(
        server.requests().len(),
        count + 1,
        "only revalidate the HEAD"
    );
    assert_eq!(s.project_json().unwrap(), before);
}

/// The parent owns the loopback server and all temporary paths. Exit in
/// the worker without running Drop, leaving a real abandoned Running record
/// and releasing the owner lock only through process teardown.
#[test]
fn abandoned_transfer_worker() {
    let Some(root) = std::env::var_os("CARTO_TRANSFER_TEST_ROOT") else {
        return;
    };
    let root = std::path::PathBuf::from(root);
    let base = std::env::var("CARTO_TRANSFER_TEST_SERVER").unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    let mut session = Session::open_package(&root.join("map.bcarto")).unwrap();
    session.set_job_journal_directory(Some(root.join("jobs")));
    session.set_catalog_fixture_base_url(Some(&base)).unwrap();
    let options = AcquisitionOptions {
        staging_dir: Some(root),
        stage_hook: Some(Arc::new(|stage| {
            if stage == Stage::Verify {
                std::process::exit(42);
            }
        })),
        ..Default::default()
    };
    let reviewed = plan(&session);
    let _ = session.run_acquisition(reviewed, JobRequest::default(), options);
    panic!("worker did not reach verification");
}

#[test]
fn process_death_never_replays_an_add_without_review() {
    let server = FaultServer::start();
    serve(&server, places(), "\"v1\"");
    let (mut original, dir) = session(&server);
    let root = dir.path();
    let package = root.join("map.bcarto");
    original.save_package(&package).unwrap();
    let before = original.list_layers().len();
    drop(original);
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "acquisition::tests::abandoned_transfer_worker",
            "--nocapture",
        ])
        .env("CARTO_TRANSFER_TEST_ROOT", root)
        .env("CARTO_TRANSFER_TEST_SERVER", server.base_url())
        .output()
        .unwrap();
    assert_eq!(
        child.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    let requests = server.requests().len();
    let mut reopened = Session::open_package(&package).unwrap();
    reopened.set_job_journal_directory(Some(root.join("jobs")));
    reopened
        .set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    let reviewed = plan(&reopened);
    let scratch = root
        .join("jobs")
        .join(reopened.document_id().to_string())
        .join("transfers-v1")
        .join(&reviewed.plan_id)
        .join("staging");
    let abandoned = || std::fs::read_dir(&scratch).map_or(0, |entries| entries.count());
    assert_eq!(abandoned(), 1, "the killed worker left private staging");
    let unrelated = root.join("carto-acquisition-unrelated");
    std::fs::create_dir(&unrelated).unwrap();
    let paused = reopened.catalog_transfer_status(&reviewed.plan_id).unwrap();
    assert!(paused.can_resume && paused.delivery.is_none());
    let prior = paused.attempt.unwrap();
    assert_eq!(prior.usage.checkpoint_bytes, places().len() as u64);
    assert!(
        reopened
            .run_acquisition(reviewed.clone(), JobRequest::default(), Default::default())
            .is_err()
    );
    assert_eq!(
        reopened
            .catalog_transfer_status(&reviewed.plan_id)
            .unwrap()
            .attempt
            .unwrap()
            .job_id,
        prior.job_id
    );
    assert_eq!(reopened.list_layers().len(), before);
    assert_eq!(server.requests().len(), requests);
    assert_eq!(
        abandoned(),
        1,
        "status and refused Add cannot discard staging"
    );
    let added = reopened
        .resume_acquisition(reviewed.clone(), &prior.job_id, Default::default())
        .unwrap();
    assert_eq!(
        server.requests().len(),
        requests + 1,
        "only the validator HEAD"
    );
    assert_eq!(abandoned(), 0, "Resume reclaims only this plan's staging");
    assert!(unrelated.is_dir());
    let status = reopened.catalog_transfer_status(&reviewed.plan_id).unwrap();
    let usage = status.attempt.unwrap().usage;
    assert_eq!(usage.reused_bytes, prior.usage.checkpoint_bytes);
    assert!(usage.final_disk_bytes.is_some_and(|bytes| bytes > 0));
    assert_eq!(usage.charge_cents, None, "no provider billing receipt");
    assert_eq!(status.delivery.unwrap().layer_id, added.layer.id);
    assert_eq!(reopened.list_layers().len(), before + 1);
    let copy = root.join("copy.bcarto");
    reopened.save_package(&copy).unwrap();
    reopened.undo().unwrap();
    assert_eq!(reopened.list_layers().len(), before);
    drop(reopened);
    drop(server);
    std::fs::remove_dir_all(root.join("jobs")).unwrap();
    let _denied = carto_data::http::NetworkDenied::enter();
    let saved = Session::open_package(&copy).unwrap();
    assert_eq!(saved.list_layers().len(), before + 1);
    assert_eq!(
        saved
            .layer_source(&added.layer.id)
            .unwrap()
            .unwrap()
            .snapshot
            .plan_id,
        reviewed.plan_id
    );
}

fn osm_source(session: &mut Session) -> AcquisitionPlan {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/osm/border-v1.osm.pbf");
    osm_local_plan(session, fixture, true)
}

fn osm_local_plan(session: &mut Session, fixture: PathBuf, clip: bool) -> AcquisitionPlan {
    assert!(
        session
            .select_osm_files(
                vec![fixture.clone()],
                carto_catalog::osm::OsmPreset::Trails,
                false
            )
            .is_err()
    );
    let descriptor = session
        .select_osm_files(vec![fixture], carto_catalog::osm::OsmPreset::Trails, true)
        .unwrap();
    assert!(
        !serde_json::to_string(&descriptor)
            .unwrap()
            .contains("border-v1")
    );
    let plan = session
        .catalog_plan(PlanRequest {
            dataset_id: descriptor.id,
            area: AreaKind::TypedBounds {
                bounds: GeographicBounds {
                    west: 9.50,
                    south: 47.10,
                    east: 9.60,
                    north: 47.20,
                },
            },
            clip,
            area_rule: Default::default(),
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.estimates.download_bytes.value, Some(0));
    assert_eq!(plan.estimates.requests.value, Some(0));
    plan
}

#[test]
fn osm_binds_the_whole_file_size_and_preserves_the_editable_result_kind() {
    let _offline = carto_data::http::NetworkDenied::enter();
    let mut s = Session::new("Regional PBF");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(9.4, 47.12, 9.55, 47.15))
        .unwrap();
    let mut reviewed = s
        .catalog_plan(PlanRequest {
            dataset_id: "osm.liechtenstein-trails".into(),
            area: AreaKind::MapExtent,
            clip: true,
            area_rule: Default::default(),
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(reviewed.acquirable);
    assert_eq!(reviewed.result, "clipped_working_copy");
    assert!(
        reviewed
            .estimates
            .download_bytes
            .reason
            .as_deref()
            .unwrap()
            .contains("missing")
    );
    assert_eq!(
        reviewed.estimates.download_bytes.value,
        Some(carto_catalog::osm::BYTES)
    );
    reviewed.estimates.download_bytes.value = Some(1);
    let error = s
        .begin_acquisition(
            reviewed,
            JobRequest::default(),
            AcquisitionOptions::default(),
        )
        .err()
        .unwrap();
    assert!(error.to_string().contains("whole PBF size"), "{error}");
    assert!(s.job_list().is_empty());
}

#[test]
fn osm_local_acquisition_replays_once_and_preserves_credit_and_gaps() {
    let mut session = Session::new("Local PBF");
    session.set_crs("EPSG:4326").unwrap();
    let plan = osm_source(&mut session);
    assert_eq!(plan.rights.printing, carto_catalog::UseDecision::Unknown);
    let request = JobRequest {
        idempotency_key: Some("osm-add-1".into()),
        label: None,
    };
    let first = session
        .run_acquisition(plan.clone(), request.clone(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(first.snapshot.delivered_count, Some(2));
    assert_eq!(
        first.snapshot.edition_rights(session.catalog()).printing,
        carto_catalog::UseDecision::Unknown
    );
    assert!(
        first
            .snapshot
            .delivered_detail
            .as_deref()
            .unwrap()
            .contains("1 incomplete")
    );
    let snapshot = serde_json::to_string(&first.snapshot).unwrap();
    assert!(snapshot.contains("OpenStreetMap contributors") && snapshot.contains("urn:sha256:"));
    assert!(!snapshot.contains("border-v1") && !snapshot.contains("never.invalid"));
    assert!(matches!(
        session
            .run_acquisition(plan, request, AcquisitionOptions::default())
            .unwrap(),
        Started::Existing(_)
    ));
    assert_eq!(session.list_layers().len(), 1);
    session.undo().unwrap();
    assert!(session.list_layers().is_empty());
}

#[test]
fn osm_verified_local_pbf_prints_only_with_credit_after_offline_reopen() {
    use crate::art::attribution_tests;
    use crate::catalog_rights::CatalogUse;
    use carto_catalog::{UseDecision, osm};

    let Some(source) = std::env::var_os("CARTO_SMOKE_OSM_PBF") else {
        return;
    };
    let _offline = carto_data::http::NetworkDenied::enter();
    let (mut s, dir, page, frame) = attribution_tests::session();
    let copy = dir.path().join("selected.osm.pbf");
    assert_eq!(std::fs::metadata(&source).unwrap().len(), osm::BYTES);
    std::fs::copy(source, &copy).unwrap();
    let plan = osm_local_plan(&mut s, copy.clone(), false);
    assert_eq!(plan.rights.printing, UseDecision::Conditional);
    let added = s
        .run_acquisition(plan, JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(added.snapshot.delivered_count, Some(8_121));
    assert_eq!(
        added.snapshot.resolved_assets[0].sha256.as_deref(),
        Some(osm::DIGEST)
    );
    let package = dir.path().join("trails.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    std::fs::remove_file(copy).unwrap();

    let mut s = Session::open_package(&package).unwrap();
    let report = s.layer_source(&added.layer.id).unwrap().unwrap();
    assert_eq!(report.snapshot, added.snapshot);
    assert_eq!(report.rights.printing, UseDecision::Conditional);
    let credit = "© OpenStreetMap contributors · openstreetmap.org/copyright";
    assert_eq!(report.attribution_text.as_deref(), Some(credit));
    s.set_frame(
        &frame,
        crate::FramePatch {
            fit_extent: Some(Some([9.50, 47.10, 9.60, 47.20])),
            ..Default::default()
        },
    )
    .unwrap();
    let path = dir.path().join("trails.svg");
    let options = crate::PageExportOptions {
        format: crate::PageExportFormat::Svg,
        ..Default::default()
    };
    let export =
        |s: &Session| s.export_page(&page, &path, &options, JobRequest::default(), &mut |_| true);
    let Err(SessionError::Validation(problems)) = export(&s) else {
        panic!("uncredited OSM map must be refused");
    };
    assert!(problems.iter().any(
        |p| p.code == "catalog_use_restricted" && p.message.contains("printing is conditional")
    ));
    assert!(!path.exists());

    s.add_attribution(&page, attribution_tests::spec()).unwrap();
    export(&s).unwrap().into_new().unwrap();
    let svg = std::fs::read_to_string(&path).unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    assert!(
        doc.descendants()
            .any(|n| n.has_tag_name("path") && n.has_attribute("data-id"))
    );
    assert!(
        doc.descendants()
            .any(|n| n.has_tag_name("text") && n.text() == Some(credit))
    );
    for usage in [CatalogUse::Embedding, CatalogUse::Redistribution] {
        assert!(s.require_snapshot_use(&report.snapshot, usage).is_err());
    }
}

#[test]
fn osm_cancel_discards_output_and_private_table() {
    let mut session = Session::new("Local PBF");
    session.set_crs("EPSG:4326").unwrap();
    let plan = osm_source(&mut session);
    let job = Arc::new(OnceLock::new());
    let staging = tempfile::tempdir().unwrap();
    let opts = options(
        &session,
        staging.path(),
        Some(Stage::ClipWrite),
        job.clone(),
    );
    assert!(run_split(&mut session, plan, opts, &job).is_err());
    assert!(staged(staging.path()).is_empty());
    assert!(session.list_layers().is_empty());
    assert!(session.database().is_none());
}
