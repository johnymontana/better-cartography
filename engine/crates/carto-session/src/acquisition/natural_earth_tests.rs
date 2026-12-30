//! Natural Earth (#339) end to end against the #335 loopback fault server:
//! the bundled descriptors rebased onto it with
//! [`Session::set_catalog_natural_earth_base_url`], serving the committed
//! `testdata/natural-earth` file the release pins. No public network.
//! Skipped (and passing) when `testdata/fetch.sh` has not fetched it.

use std::sync::{Arc, Mutex, OnceLock};

use carto_catalog::{NATURAL_EARTH_REV, Stage};
use carto_testkit::catalog::server::{FaultServer, Resource};

use super::*;
use crate::{AreaKind, Bbox, JobState, PlanRequest};

const DATASET: &str = "natural-earth.ne_110m_admin_0_countries";
const ROUTE: &str = "/ne_110m_admin_0_countries.geojson";
const BYTES: u64 = 838_726;
const SHA256: &str = "6866c877d39cba9c357620878839b336d569f8c662d3cfab4cb1dbe2d39c977f";
const FEATURES: u64 = 177;
const ETAG: &str = "\"ne-ca96624a\"";

/// The pinned 1:110m countries file, or `None` (with a note) when absent.
fn countries() -> Option<Vec<u8>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            eprintln!(
                "skipped: {} is absent (run testdata/fetch.sh)",
                path.display()
            );
            None
        }
    }
}

/// A lon/lat world map with one local layer (so it has a database), its
/// Natural Earth catalog reading from `server`, which serves `bytes`.
fn session(server: &FaultServer, bytes: Vec<u8>) -> (Session, tempfile::TempDir) {
    server.set_resource(ROUTE, Resource::new(bytes, ETAG, "application/geo+json"));
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("square.geojson");
    std::fs::write(
        &local,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
        "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
    )
    .unwrap();
    let mut s = Session::new("Natural Earth");
    s.set_crs("EPSG:4326").unwrap();
    s.import_vector(&local, None).unwrap();
    s.set_view_extent(Bbox::new(-180.0, -90.0, 180.0, 90.0))
        .unwrap();
    s.set_catalog_natural_earth_base_url(Some(&server.base_url()))
        .unwrap();
    s.take_change_events();
    (s, dir)
}

fn plan(s: &Session, area: AreaKind) -> AcquisitionPlan {
    s.catalog_plan(PlanRequest {
        area_rule: Default::default(),
        dataset_id: DATASET.into(),
        area,
        clip: true,
        layer_name: None,
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    })
    .unwrap()
}

/// Western Europe: a part of the world, not all of it.
const EUROPE: [f64; 4] = [-10.0, 40.0, 20.0, 55.0];

fn europe() -> AreaKind {
    AreaKind::CurrentView {
        extent: Bbox::new(EUROPE[0], EUROPE[1], EUROPE[2], EUROPE[3]),
    }
}

fn staged(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

fn last_job(s: &Session) -> crate::JobRecord {
    s.job_list()
        .into_iter()
        .rev()
        .find(|j| j.operation_id.as_deref() == Some(ACQUISITION_OPERATION))
        .expect("an acquisition job")
}

/// Every progress event's (stage, done, total).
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

/// The acceptance of #339 on loopback: a world map adds 1:110m countries
/// for its map extent as one undoable layer with its source snapshot, the
/// stages and byte counts reported, the requests the plan disclosed.
#[test]
fn natural_earth_add_is_one_undo_step_with_snapshot() {
    let Some(bytes) = countries() else { return };
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server, bytes);
    let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
    s.set_job_observer(Some(recorder.clone()));
    let before = s.project_json().unwrap();
    let names: Vec<String> = s.list_layers().into_iter().map(|l| l.name).collect();
    let plan = plan(&s, AreaKind::MapExtent);
    // What the plan disclosed before anything was sent.
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.licence.name.as_deref(), Some("Public domain"));
    assert_eq!(plan.attribution.as_deref(), Some("Made with Natural Earth"));
    assert_eq!(plan.credential, CredentialRef::None);
    assert_eq!(plan.requested_detail.as_deref(), Some("1:110m"));
    assert_eq!(plan.estimates.features.value, Some(FEATURES));
    assert_eq!(plan.estimates.download_bytes.value, Some(BYTES));
    assert!(server.requests().is_empty());

    let staging = tempfile::tempdir().unwrap();
    let outcome = s
        .run_acquisition(
            plan.clone(),
            JobRequest::default(),
            AcquisitionOptions {
                staging_dir: Some(staging.path().to_path_buf()),
                ..AcquisitionOptions::default()
            },
        )
        .unwrap()
        .into_new()
        .unwrap();

    // Stages in order, bytes counted to the measured size.
    let events = recorder.0.lock().unwrap().clone();
    let mut stages: Vec<&str> = events.iter().map(|e| e.0.as_str()).collect();
    stages.dedup();
    assert_eq!(
        stages,
        [
            "resolve_release",
            "download",
            "verify",
            "clip_write",
            "add_layer"
        ]
    );
    let last_download = events.iter().rev().find(|e| e.0 == "download").unwrap();
    assert_eq!((last_download.1, last_download.2), (BYTES, Some(BYTES)));

    // The source snapshot.
    let snapshot = &outcome.snapshot;
    assert_eq!(snapshot.dataset_id, DATASET);
    assert_eq!(snapshot.provider_id, "natural-earth");
    assert_eq!(snapshot.release.id, NATURAL_EARTH_REV);
    assert_eq!(snapshot.plan_id, plan.plan_id);
    assert_eq!(snapshot.requested_area, plan.area);
    assert_eq!(snapshot.requested_detail.as_deref(), Some("1:110m"));
    assert!(
        snapshot
            .delivered_detail
            .as_deref()
            .unwrap()
            .contains("Natural Earth de facto")
    );
    assert_eq!(snapshot.delivered_count, Some(FEATURES));
    assert!(snapshot.delivered_area.is_some());
    assert_eq!(snapshot.completeness, Completeness::Complete);
    let asset = &snapshot.resolved_assets[0];
    assert_eq!(asset.location, server.url(ROUTE));
    assert_eq!(asset.bytes, Some(BYTES));
    assert_eq!(asset.sha256.as_deref(), Some(SHA256));
    assert_eq!(asset.etag.as_deref(), Some(ETAG));
    assert_eq!(snapshot.feature_key.as_ref().unwrap().column, "NE_ID");
    assert_eq!(
        snapshot.licence.attribution.as_deref(),
        Some("Made with Natural Earth")
    );
    assert_eq!(
        snapshot.attribution.as_deref(),
        Some("Made with Natural Earth")
    );
    assert_eq!(snapshot.credential, CredentialRef::None);
    assert!(
        outcome.duplicate_ids.is_empty(),
        "{:?}",
        outcome.duplicate_ids
    );
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(
        record.result.unwrap()["snapshot"],
        serde_json::to_value(snapshot).unwrap()
    );

    // One HEAD, then 256 KiB ranges: exactly the plan's requests estimate.
    let log = server.requests_for(ROUTE);
    let methods: Vec<&str> = log.iter().map(|r| r.method.as_str()).collect();
    assert_eq!(methods, ["HEAD", "GET", "GET", "GET", "GET"]);
    assert_eq!(Some(log.len() as u64), plan.estimates.requests.value);
    assert_eq!(log[1].headers["range"], "bytes=0-262143");
    assert_eq!(log[4].headers["range"], "bytes=786432-838725");
    assert!(log[1..].iter().all(|r| r.headers["if-match"] == ETAG));

    // One Undo step adds and removes the layer; Redo restores it.
    assert_eq!(outcome.layer.name, "Admin 0 Countries (1:110m)");
    assert_eq!(s.undo_label(), Some("Add “Admin 0 Countries (1:110m)”"));
    assert_eq!(staged(staging.path()), 0);
    s.undo().unwrap();
    let after: Vec<String> = s.list_layers().into_iter().map(|l| l.name).collect();
    assert_eq!(after, names);
    assert_eq!(
        crate::revision::content(&serde_json::from_str(&before).unwrap()),
        crate::revision::content(s.project())
    );
    s.redo().unwrap();
    assert_eq!(
        s.list_layers().last().unwrap().name,
        "Admin 0 Countries (1:110m)"
    );
    assert!(!s.render_png(128, 64).unwrap().is_empty());
}

/// A smaller current view keeps the countries that reach into it, whole:
/// fewer than the release, and their extent reaches beyond the view.
#[test]
fn natural_earth_current_view_keeps_the_intersecting_countries() {
    let Some(bytes) = countries() else { return };
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server, bytes);
    let plan = plan(&s, europe());
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.estimates.features.value, None);
    let outcome = s
        .run_acquisition(plan.clone(), JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    let count = outcome.snapshot.delivered_count.unwrap();
    assert!(count > 0 && count < FEATURES, "{count}");
    let delivered = outcome.snapshot.delivered_area.unwrap();
    assert!(delivered.intersects(&plan.area.bounds), "{delivered:?}");
    // Whole features: Russia and France's overseas parts reach far beyond.
    assert!(!plan.area.bounds.contains(&delivered), "{delivered:?}");
    assert_eq!(
        outcome.snapshot.transformations,
        [carto_catalog::KEPT_INTERSECTING_AREA]
    );
}

/// Cancel on entering each stage: nothing is committed, nothing is staged,
/// and the stage's requests are not sent.
#[test]
fn natural_earth_cancel_at_each_stage_commits_nothing() {
    let Some(bytes) = countries() else { return };
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server, bytes);
    let staging = tempfile::tempdir().unwrap();
    let stages = plan(&s, europe()).stages;
    assert_eq!(stages.len(), 5);
    for stage in stages {
        let before = s.project_json().unwrap();
        let database = s.database().unwrap().id();
        let tables = s.database().unwrap().list_tables().unwrap().len();
        let revision = s.revision();
        let requests = server.requests().len();
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = s.jobs();
        let hook_job = job.clone();
        let options = AcquisitionOptions {
            staging_dir: Some(staging.path().to_path_buf()),
            stage_hook: Some(Arc::new(move |entered| {
                if entered == stage
                    && let Some(id) = hook_job.get()
                {
                    assert!(registry.cancel(id).unwrap());
                }
            })),
            ..AcquisitionOptions::default()
        };
        let snapshot = s
            .begin_acquisition(plan(&s, europe()), JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(snapshot.job_id().to_string()).unwrap();
        let error = snapshot
            .prepare()
            .and_then(|prepared| s.commit_acquisition(prepared))
            .unwrap_err();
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
        assert_eq!(staged(staging.path()), 0, "{stage:?}");
        let sent = server.requests().len() - requests;
        let expected = match stage {
            Stage::ResolveRelease => 0,
            Stage::Download => 1,
            // One HEAD and four 256 KiB ranges.
            _ => 5,
        };
        assert_eq!(sent, expected, "{stage:?}");
    }
}

/// Served bytes that differ from the pinned file by one byte fail Verify,
/// naming both digests, and publish nothing.
#[test]
fn natural_earth_changed_bytes_fail_verify() {
    let Some(mut bytes) = countries() else { return };
    // A space inside the JSON whitespace becomes a tab: still valid GeoJSON.
    let at = bytes
        .iter()
        .position(|b| *b == b' ')
        .expect("the file has a space");
    bytes[at] = b'\t';
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server, bytes.clone());
    let before = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    let staging = tempfile::tempdir().unwrap();
    let error = s
        .run_acquisition(
            plan(&s, AreaKind::MapExtent),
            JobRequest::default(),
            AcquisitionOptions {
                staging_dir: Some(staging.path().to_path_buf()),
                ..AcquisitionOptions::default()
            },
        )
        .err()
        .unwrap();
    let served = sha256_hex(&bytes);
    assert_ne!(served, SHA256);
    let text = error.to_string();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::Verify { .. })
        ),
        "{text}"
    );
    assert!(
        text.contains(SHA256) && text.contains(&served),
        "both digests: {text}"
    );
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Failed);
    assert_eq!(record.diagnostic.as_deref(), Some(text.as_str()));
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label().map(str::to_owned), undo);
    assert_eq!(staged(staging.path()), 0);
}

/// The override is a test seam: http(s) only, `None` restores the bundled
/// catalog, and it replaces rather than composes with the fixture's.
#[test]
fn natural_earth_base_url_override_is_explicit_and_reversible() {
    let mut s = Session::new("Override");
    assert!(
        s.set_catalog_natural_earth_base_url(Some("file:///tmp"))
            .is_err()
    );
    s.set_catalog_natural_earth_base_url(Some("http://127.0.0.1:9"))
        .unwrap();
    let d = s.catalog().describe(DATASET).unwrap();
    assert_eq!(
        d.source_location,
        "http://127.0.0.1:9/ne_110m_admin_0_countries.geojson"
    );
    assert!(s.catalog().describe("overture.places").is_some());
    assert!(
        s.catalog()
            .describe(carto_catalog::FIXTURE_DATASET_ID)
            .is_none()
    );
    s.set_catalog_fixture_base_url(Some("http://127.0.0.1:9"))
        .unwrap();
    // The fixture's catalog is rebuilt from the bundled one: NE is not rebased.
    assert!(
        s.catalog()
            .describe(DATASET)
            .unwrap()
            .source_location
            .starts_with(carto_catalog::NATURAL_EARTH_RAW_BASE)
    );
    s.set_catalog_natural_earth_base_url(None).unwrap();
    assert!(
        s.catalog()
            .describe(DATASET)
            .unwrap()
            .source_location
            .starts_with(carto_catalog::NATURAL_EARTH_RAW_BASE)
    );
    assert!(
        s.catalog()
            .describe(carto_catalog::FIXTURE_DATASET_ID)
            .is_none()
    );
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// #778: typed bounds over western Europe with area_rule clip cut every
/// country to the bounds, so the delivered area lies inside the requested
/// one; intersect keeps them whole (Russia reaches far beyond).
#[test]
fn natural_earth_cut_keeps_countries_inside_the_bounds() {
    let Some(bytes) = countries() else { return };
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server, bytes);
    let bounds = carto_catalog::GeographicBounds {
        west: EUROPE[0],
        south: EUROPE[1],
        east: EUROPE[2],
        north: EUROPE[3],
    };
    let mut counts = Vec::new();
    for rule in [
        carto_catalog::AreaRule::Intersect,
        carto_catalog::AreaRule::Clip,
    ] {
        let plan = s
            .catalog_plan(PlanRequest {
                area_rule: rule,
                dataset_id: DATASET.into(),
                area: AreaKind::TypedBounds { bounds },
                clip: true,
                layer_name: Some(rule.as_str().into()),
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        assert!(plan.acquirable, "{:?}", plan.blockers);
        let outcome = s
            .run_acquisition(plan.clone(), JobRequest::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap();
        let delivered = outcome.snapshot.delivered_area.unwrap();
        let inside = bounds.contains(&GeographicBounds {
            west: delivered.west + 1e-9,
            south: delivered.south + 1e-9,
            east: delivered.east - 1e-9,
            north: delivered.north - 1e-9,
        });
        match rule {
            carto_catalog::AreaRule::Intersect => assert!(!inside, "{delivered:?}"),
            carto_catalog::AreaRule::Clip => {
                assert!(inside, "{delivered:?}");
                assert_eq!(
                    outcome.snapshot.transformations,
                    [carto_catalog::CUT_TO_AREA]
                );
            }
        }
        counts.push(outcome.snapshot.delivered_count.unwrap());
    }
    // A country touching the bounds only along an edge may drop out of the
    // cut; none is gained.
    assert!(counts[1] <= counts[0] && counts[1] > 10, "{counts:?}");
}

fn cached(dir: &std::path::Path) -> AcquisitionOptions {
    AcquisitionOptions {
        natural_earth_cache: Some(dir.into()),
        ..Default::default()
    }
}

fn world_layer(s: &Session, id: &str) -> AcquisitionPlan {
    s.catalog_plan(PlanRequest {
        dataset_id: id.into(),
        area: AreaKind::TypedBounds {
            bounds: carto_catalog::natural_earth::WORLD,
        },
        area_rule: Default::default(),
        clip: false,
        layer_name: None,
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    })
    .unwrap()
}

#[test]
fn natural_earth_prepare_offline_reuses_verified_file_and_names_corruption() {
    const NAME: &str = "ne_110m_rivers_lake_centerlines";
    let data = include_bytes!(
        "../../../../../testdata/natural-earth-examples/ne_110m_rivers_lake_centerlines.geojson"
    );
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server, vec![]);
    let cache = tempfile::tempdir().unwrap();
    let route = format!("/{NAME}.geojson");
    server.set_resource(
        &route,
        Resource::new(data.to_vec(), ETAG, "application/geo+json"),
    );
    let id = format!("natural-earth.{NAME}");
    let added = s
        .run_acquisition(
            world_layer(&s, &id),
            JobRequest::default(),
            cached(cache.path()),
        )
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(server.requests_for(&route).len(), 2);
    let hash = added.snapshot.resolved_assets[0].sha256.as_ref().unwrap();
    let _offline = carto_data::http::NetworkDenied::enter();
    s.run_offline_preparation(&added.layer.id, JobRequest::default(), cached(cache.path()))
        .unwrap()
        .into_new()
        .unwrap();
    let mut broken = data.to_vec();
    broken[10] ^= 1;
    std::fs::write(cache.path().join(hash), broken).unwrap();
    let Err(err) = s.run_acquisition(
        world_layer(&s, &id),
        JobRequest::default(),
        cached(cache.path()),
    ) else {
        panic!("a corrupt cache must not import offline")
    };
    let err = err.to_string();
    assert!(
        err.contains(hash) && err.contains(NAME) && err.contains("retry online"),
        "{err}"
    );
    assert!(!err.contains(&cache.path().display().to_string()));
    assert_eq!(server.requests_for(&route).len(), 2);
}

#[test]
fn natural_earth_refresh_checks_the_pinned_edition_before_contact() {
    const NAME: &str = "ne_110m_rivers_lake_centerlines";
    let data = include_bytes!(
        "../../../../../testdata/natural-earth-examples/ne_110m_rivers_lake_centerlines.geojson"
    );
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server, vec![]);
    let cache = tempfile::tempdir().unwrap();
    server.set_resource(
        &format!("/{NAME}.geojson"),
        Resource::new(data.to_vec(), ETAG, "application/geo+json"),
    );
    let added = s
        .run_acquisition(
            world_layer(&s, &format!("natural-earth.{NAME}")),
            JobRequest::default(),
            cached(cache.path()),
        )
        .unwrap()
        .into_new()
        .unwrap();
    let id = &added.layer.id;
    let _offline = carto_data::http::NetworkDenied::enter();
    let info = s.refresh_review(id).unwrap();
    assert!(info.can_compare && info.has_baseline);
    let layer = s.project.layer_mut(id.parse().unwrap()).unwrap();
    let Some(carto_core::LayerSource::Catalog { snapshot }) = &mut layer.source else {
        panic!("missing source")
    };
    snapshot["resolved_assets"][0]["sha256"] = "0".repeat(64).into();
    let before = s.project_json().unwrap();
    let info = s.refresh_review(id).unwrap();
    assert!(!info.can_compare && info.advice.contains("Natural Earth edition"));
    let result = s.begin_refresh_preview(id, JobRequest::default(), cached(cache.path()));
    assert!(
        matches!(result, Err(SessionError::Validation(problems)) if problems.iter().any(|p| p.code == "conflict"))
    );
    assert_eq!(s.project_json().unwrap(), before);
}

/// Optional public files, always served on loopback. The default tests
/// above need no public downloads or external network access.
#[test]
fn natural_earth_50m_world_pack_once_then_airplane_mode() {
    let Some(root) = std::env::var_os("NATURAL_EARTH_DIR").map(PathBuf::from) else {
        return;
    };
    let server = FaultServer::start();
    let cache = tempfile::tempdir().unwrap();
    let request = RecipePlanRequest {
        choices: Default::default(),
        recipe_id: "natural-earth-50m-de-facto".into(),
        area: AreaKind::TypedBounds {
            bounds: carto_catalog::natural_earth::WORLD,
        },
        keep_completed: false,
    };
    let catalog = Catalog::bundled();
    let roles = &catalog.recipe(&request.recipe_id).unwrap().roles;
    for role in roles {
        let name = format!(
            "{}.geojson",
            catalog.describe(&role.dataset_id).unwrap().product
        );
        server.set_resource(
            &format!("/{name}"),
            Resource::new(
                std::fs::read(root.join(name)).unwrap(),
                ETAG,
                "application/geo+json",
            ),
        );
    }
    let mut sent = 0;
    for pass in 0..3 {
        let (mut s, _dir) = session(&server, vec![]);
        let _offline = (pass == 2).then(carto_data::http::NetworkDenied::enter);
        let plan = s.catalog_recipe_plan(request.clone()).unwrap();
        assert!(plan.acquirable, "{:?}", plan.missing_roles);
        let outcome = s
            .run_recipe(plan, JobRequest::default(), cached(cache.path()))
            .unwrap()
            .into_new()
            .unwrap();
        assert_eq!(outcome.roles.len(), 5);
        for role in &outcome.roles {
            let source = role.snapshot.as_ref().unwrap();
            let detail = source.delivered_detail.as_deref().unwrap();
            assert!(detail.contains("1:50M") && detail.contains("edition"));
            if source.dataset_id.contains("countries") {
                assert!(detail.contains("de facto"));
            }
            let credit = source.attribution_text().unwrap();
            assert!(credit.contains("1:50M") && credit.contains("edition"));
            if pass == 2 && source.dataset_id.contains("countries") {
                let refreshed = s
                    .run_refresh(
                        role.layer_id.as_deref().unwrap(),
                        RefreshApplyRequest {
                            refresh_id: String::new(),
                            edits: EditPolicy::KeepMine,
                            mapping: None,
                            review: None,
                        },
                        JobRequest::default(),
                        cached(cache.path()),
                    )
                    .unwrap()
                    .into_new()
                    .unwrap();
                assert_eq!(refreshed.snapshot.attribution_text(), Some(credit));
                assert_eq!(refreshed.snapshot.release, source.release);
                assert_eq!(refreshed.snapshot.delivered_detail, source.delivered_detail);
            }
            let asset = &source.resolved_assets[0];
            let name = asset.location.rsplit('/').next().unwrap();
            let log = server.requests_for(&format!("/{name}"));
            assert_eq!(
                log.len() as u64,
                1 + asset.bytes.unwrap().div_ceil(256 * 1024)
            );
            assert_eq!(log.iter().filter(|r| r.method == "HEAD").count(), 1);
        }
        if pass == 0 {
            sent = server.requests().len();
        }
        assert_eq!(server.requests().len(), sent);
    }
}

#[test]
fn natural_earth_relief_uses_verified_pixel_edges() {
    let Some(root) = std::env::var_os("NATURAL_EARTH_DIR").map(PathBuf::from) else {
        return;
    };
    let server = FaultServer::start();
    let (mut s, _dir) = session(&server, vec![]);
    let cache = tempfile::tempdir().unwrap();
    server.set_resource(
        "/SR_50M.zip",
        Resource::new(
            std::fs::read(root.join("SR_50M.zip")).unwrap(),
            ETAG,
            "application/zip",
        ),
    );
    let plan = s
        .catalog_plan(PlanRequest {
            dataset_id: carto_catalog::natural_earth::RELIEF_ID.into(),
            area: europe(),
            area_rule: Default::default(),
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let added = s
        .run_acquisition(plan, JobRequest::default(), cached(cache.path()))
        .unwrap()
        .into_new()
        .unwrap();
    let b = added.snapshot.delivered_area.unwrap();
    assert_eq!([b.west, b.south, b.east, b.north], EUROPE);
    assert!(
        added
            .snapshot
            .delivered_detail
            .as_deref()
            .unwrap()
            .contains("2.0.0")
    );
}
