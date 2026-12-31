//! Copernicus GLO-30 (#353) end to end against the #335 loopback fault
//! server: the bundled descriptor rebased onto it with
//! [`Session::set_catalog_copernicus_base_url`], serving the committed
//! 512 × 512 window of the pinned N46 E007 tile
//! (`testdata/downloads/terrain/alps-mattertal.tif`) at the tile's path. No
//! public network. The window tests are skipped (and pass) when it is not
//! fetched; the `copernicus_fixture_tile_*` tests run everywhere on the
//! committed 8 × 8 `testdata/catalog-fixtures/raster/dem-nodata.tif`, and
//! the full-size test on tiles it writes with GDAL.

use std::sync::{Arc, Mutex, OnceLock};

use carto_catalog::{CopernicusTileIndex, Stage, TileCell, copernicus_rebased_with_index};
use carto_testkit::catalog::server::{FaultServer, Resource};

use super::*;
use crate::{AreaKind, Bbox, JobState, PlanRequest};

const DATASET: &str = "copernicus.glo-30";
const ROUTE: &str =
    "/Copernicus_DSM_COG_10_N46_00_E007_00_DEM/Copernicus_DSM_COG_10_N46_00_E007_00_DEM.tif";
const BYTES: u64 = 1_049_710;
const ETAG: &str = "\"glo30-n46-e007\"";
/// The area: inside the window, west of Zermatt.
const AREA: [f64; 4] = [7.52, 46.10, 7.62, 46.22];
const ATTRIBUTION: &str = "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © \
                           Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by \
                           the European Union and ESA; all rights reserved";

/// The committed window, or `None` (with a note) when absent.
fn window() -> Option<Vec<u8>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/downloads/terrain/alps-mattertal.tif");
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            eprintln!(
                "skipped: {} is absent (testdata/terrain/fetch.py --fetch alps-mattertal)",
                path.display()
            );
            None
        }
    }
}

/// A lon/lat map viewing the area, its Copernicus catalog reading from
/// `server`, which serves `bytes` as the N46 E007 tile.
fn session(server: &FaultServer, bytes: Vec<u8>) -> Session {
    server.set_resource(ROUTE, Resource::new(bytes, ETAG, "image/tiff"));
    let mut s = Session::new("Copernicus");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]))
        .unwrap();
    s.set_catalog_copernicus_base_url(Some(&server.base_url()))
        .unwrap();
    s.take_change_events();
    s
}

fn plan_for(s: &Session, area: AreaKind) -> AcquisitionPlan {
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

fn plan(s: &Session) -> AcquisitionPlan {
    plan_for(s, AreaKind::MapExtent)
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

fn staging_options(dir: &std::path::Path) -> AcquisitionOptions {
    AcquisitionOptions {
        staging_dir: Some(dir.to_path_buf()),
        ..AcquisitionOptions::default()
    }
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

/// The plan lists the area's one tile from the bundled index and sends
/// nothing; download bytes stay unknown (only the job's HEADs measure them).
#[test]
fn copernicus_plan_lists_tiles_offline() {
    let server = FaultServer::start();
    let s = session(&server, Vec::new());
    let plan = plan(&s);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.credential, CredentialRef::None);
    assert_eq!(
        plan.requested_detail.as_deref(),
        Some("30 m (1 arc-second)")
    );
    assert_eq!(plan.release.id, "2021");
    assert_eq!(plan.licence.status, carto_catalog::LicenceStatus::Known);
    assert_eq!(plan.attribution.as_deref(), Some(ATTRIBUTION));
    let tiles = plan.estimates.tiles.as_ref().unwrap();
    assert_eq!(tiles.value, Some(1));
    assert_eq!(plan.estimates.download_bytes.value, None);
    assert_eq!(plan.estimates.requests.value, None);
    let stages: Vec<&str> = plan.stages.iter().map(Stage::as_str).collect();
    assert_eq!(
        stages,
        [
            "resolve_release",
            "list_tiles",
            "download",
            "verify",
            "clip_write",
            "add_layer"
        ]
    );
    assert!(server.requests().is_empty());
}

/// The acceptance of #353 on loopback: one undoable terrain layer with its
/// source snapshot and attribution; stages in order, one HEAD per tile,
/// the tile's bytes counted; saved and reopened offline.
#[test]
fn copernicus_add_is_one_undo_step_with_snapshot() {
    let Some(bytes) = window() else { return };
    let server = FaultServer::start();
    let mut s = session(&server, bytes);
    let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
    s.set_job_observer(Some(recorder.clone()));
    let hooked: Arc<Mutex<Vec<Stage>>> = Arc::default();
    let marks = hooked.clone();
    let staging = tempfile::tempdir().unwrap();
    let before = s.project_json().unwrap();
    let plan = plan(&s);
    let outcome = s
        .run_acquisition(
            plan.clone(),
            JobRequest::default(),
            AcquisitionOptions {
                stage_hook: Some(Arc::new(move |stage| marks.lock().unwrap().push(stage))),
                ..staging_options(staging.path())
            },
        )
        .unwrap()
        .into_new()
        .unwrap();

    // Stages in order, tiles then bytes counted.
    assert_eq!(hooked.lock().unwrap().as_slice(), plan.stages.as_slice());
    let events = recorder.0.lock().unwrap().clone();
    let last = |stage: &str| events.iter().rev().find(|e| e.0 == stage).cloned().unwrap();
    assert_eq!(last("list_tiles"), ("list_tiles".into(), 1, Some(1)));
    let received = outcome.snapshot.resolved_assets[0].bytes.unwrap();
    assert!(received > 0 && received <= BYTES);
    assert_eq!(last("download"), ("download".into(), received, None));
    assert_eq!(last("verify"), ("verify".into(), 1, Some(1)));
    let log = server.requests_for(ROUTE);
    assert_eq!(log.iter().filter(|r| r.method == "HEAD").count(), 1);
    assert!(log.len() > 1 && log.len() <= 1 + BYTES.div_ceil(256 * 1024) as usize);
    assert!(log[1..].iter().all(|r| r.headers["if-match"] == ETAG));

    // The snapshot.
    let snapshot = &outcome.snapshot;
    assert_eq!(snapshot.dataset_id, DATASET);
    assert_eq!(snapshot.provider_id, "copernicus");
    assert_eq!(snapshot.release.id, "2021");
    assert_eq!(snapshot.plan_id, plan.plan_id);
    assert_eq!(snapshot.requested_area, plan.area);
    assert_eq!(
        snapshot.requested_detail.as_deref(),
        Some("30 m (1 arc-second)")
    );
    assert_eq!(
        snapshot.delivered_detail.as_deref(),
        Some("1 arc-second source cells (≈30 m); native cells kept, not resampled")
    );
    assert_eq!(snapshot.delivered_count, None);
    assert_eq!(snapshot.completeness, Completeness::Complete);
    assert_eq!(
        snapshot.transformations,
        ["cropped each 1° tile to the area plus 2 source cells"]
    );
    let delivered = snapshot.delivered_area.unwrap();
    assert!(delivered.contains(&plan.area.bounds), "{delivered:?}");
    let px = 1.0 / 3600.0;
    assert!(
        delivered.west > plan.area.bounds.west - 4.0 * px,
        "{delivered:?}"
    );
    assert!(
        delivered.north < plan.area.bounds.north + 4.0 * px,
        "{delivered:?}"
    );
    assert_eq!(snapshot.resolved_assets.len(), 1);
    let asset = &snapshot.resolved_assets[0];
    assert_eq!(asset.location, server.url(ROUTE));
    assert_eq!(asset.bytes, Some(received));
    assert_eq!(asset.sha256, None, "a window is not a whole-file digest");
    assert_eq!(asset.etag.as_deref(), Some(ETAG));
    assert_eq!(snapshot.attribution_text().as_deref(), Some(ATTRIBUTION));
    assert_eq!(snapshot.credential, CredentialRef::None);
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Completed);
    let result = record.result.unwrap();
    assert_eq!(result["snapshot"], serde_json::to_value(snapshot).unwrap());
    assert_eq!(result["duplicate_ids"], serde_json::json!([]));
    assert_eq!(result["layer_id"], outcome.layer.id);

    // One terrain layer carrying its source; one Undo step.
    assert_eq!(outcome.layer.name, "Copernicus DEM GLO-30");
    assert_eq!(outcome.layer.kind, "terrain");
    let source = s.layer_source(&outcome.layer.id).unwrap().unwrap();
    assert_eq!(source.snapshot, *snapshot);
    assert_eq!(source.attribution_text.as_deref(), Some(ATTRIBUTION));
    let document = s.terrain_document(&outcome.layer.id).unwrap();
    assert_eq!(document.sources.len(), 1);
    assert!(matches!(
        document.sources[0].location,
        carto_core::terrain::TerrainLocation::Managed { .. }
    ));
    let provenance = &document.sources[0].provenance;
    assert_eq!(provenance.dataset, DATASET);
    assert_eq!(provenance.attribution, ATTRIBUTION);
    // Only an https location is kept in the terrain document.
    assert_eq!(provenance.source_url, None);
    assert_eq!(s.undo_label(), Some("Add “Copernicus DEM GLO-30”"));
    assert_eq!(staged(staging.path()), 0);
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
    assert_eq!(
        crate::revision::content(&serde_json::from_str(&before).unwrap()),
        crate::revision::content(s.project())
    );
    s.redo().unwrap();
    assert_eq!(s.list_layers().len(), 1);

    // Saved and reopened with the server gone: the managed copy is in the
    // package, and the source record with it.
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("glo30.bcarto");
    s.save_package(&package).unwrap();
    drop(server);
    let reopened = Session::open_package(&package).unwrap();
    let layers = reopened.list_layers();
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].kind, "terrain");
    let source = reopened.layer_source(&layers[0].id).unwrap().unwrap();
    assert_eq!(source.snapshot, *snapshot);
    let document = reopened.terrain_document(&layers[0].id).unwrap();
    assert!(!document.managed_files.is_empty());
    for file in &document.managed_files {
        assert!(package.join(&file.path).exists(), "{}", file.path);
    }
    // Its inputs are local: rendering and editing need no network.
    let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
    reopened
        .validate_local_terrain_input(&layers[0].id, &control)
        .unwrap();
}

/// Cancel on entering each stage: nothing is committed or left staged, and
/// that stage's requests are not sent.
#[test]
fn copernicus_cancel_at_each_stage_commits_nothing() {
    let Some(bytes) = window() else { return };
    let server = FaultServer::start();
    let mut s = session(&server, bytes);
    let staging = tempfile::tempdir().unwrap();
    let chunks = BYTES.div_ceil(256 * 1024) as usize;
    for stage in plan(&s).stages {
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let requests = server.requests().len();
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = s.jobs();
        let hook_job = job.clone();
        let options = AcquisitionOptions {
            stage_hook: Some(Arc::new(move |entered| {
                if entered == stage
                    && let Some(id) = hook_job.get()
                {
                    assert!(registry.cancel(id).unwrap());
                }
            })),
            ..staging_options(staging.path())
        };
        let snapshot = s
            .begin_acquisition(plan(&s), JobRequest::default(), options)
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
        assert_eq!(s.project_json().unwrap(), before, "{stage:?}");
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty(), "{stage:?}");
        assert_eq!(staged(staging.path()), 0, "{stage:?}");
        let sent = server.requests().len() - requests;
        match stage {
            Stage::ResolveRelease | Stage::ListTiles => assert_eq!(sent, 0),
            Stage::Download => assert_eq!(sent, 1),
            _ => assert!((2..=1 + chunks).contains(&sent), "{stage:?}"),
        }
    }
}

/// A tile the index lists that answers 404 is a failure, never taken for
/// ocean; nothing is published.
#[test]
fn copernicus_indexed_tile_404_fails_without_publishing() {
    let server = FaultServer::start();
    let mut s = session(&server, Vec::new());
    server.remove(ROUTE);
    let staging = tempfile::tempdir().unwrap();
    let before = s.project_json().unwrap();
    let error = s
        .run_acquisition(
            plan(&s),
            JobRequest::default(),
            staging_options(staging.path()),
        )
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::Transport {
                status: Some(404),
                ..
            })
        ),
        "{error}"
    );
    assert!(error.to_string().contains(ROUTE), "{error}");
    assert_eq!(last_job(&s).state, JobState::Failed);
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(staged(staging.path()), 0);
}

/// A cell the release has no tile for is named in the plan and the
/// snapshot and never requested.
#[test]
fn copernicus_ocean_cell_is_named_and_never_requested() {
    let Some(bytes) = window() else { return };
    let server = FaultServer::start();
    let mut s = session(&server, bytes);
    // Only N46 E007 has a tile; the area reaches into N45 E007.
    let index = CopernicusTileIndex::from_cells([TileCell { lat: 46, lon: 7 }]);
    s.replace_catalog_provider(Box::new(
        copernicus_rebased_with_index(&server.base_url(), index).unwrap(),
    ))
    .unwrap();
    s.set_view_extent(Bbox::new(7.52, 45.99, 7.62, 46.12))
        .unwrap();
    let plan = plan(&s);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let tiles = plan.estimates.tiles.as_ref().unwrap();
    assert_eq!(tiles.value, Some(1));
    assert!(
        tiles
            .reason
            .as_deref()
            .unwrap()
            .ends_with("no tile for N45_00_E007_00 (open ocean or unpublished)")
    );
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(
        outcome.snapshot.transformations,
        [
            "cropped each 1° tile to the area plus 2 source cells",
            "no tile in release 2021 for Copernicus_DSM_COG_10_N45_00_E007_00_DEM (open ocean or unpublished; \
             left empty)"
        ]
    );
    assert!(matches!(
        outcome.snapshot.completeness,
        Completeness::Partial { .. }
    ));
    assert!(server.requests().iter().all(|r| {
        r.route
            .starts_with("/Copernicus_DSM_COG_10_N46_00_E007_00_DEM/")
    }));
}

/// A tile whose grid lies outside its 1° cell fails Verify.
#[test]
fn copernicus_tile_outside_its_cell_fails_verify() {
    let Some(bytes) = window() else { return };
    let server = FaultServer::start();
    let mut s = session(&server, Vec::new());
    // The N46 E007 window served as N46 E008's tile.
    let route =
        "/Copernicus_DSM_COG_10_N46_00_E008_00_DEM/Copernicus_DSM_COG_10_N46_00_E008_00_DEM.tif";
    server.set_resource(route, Resource::new(bytes, ETAG, "image/tiff"));
    s.set_view_extent(Bbox::new(8.1, 46.1, 8.2, 46.2)).unwrap();
    let before = s.project_json().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let error = s
        .run_acquisition(
            plan(&s),
            JobRequest::default(),
            staging_options(staging.path()),
        )
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::Verify { .. })
        ),
        "{error}"
    );
    assert!(error.to_string().contains("outside its 1° cell"), "{error}");
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(staged(staging.path()), 0);
}

/// The HEADs' sizes over the cap fail before any body is read.
#[test]
fn copernicus_head_sizes_over_cap_fail_before_download() {
    let Some(bytes) = window() else { return };
    let server = FaultServer::start();
    let mut s = session(&server, bytes);
    // A whole-cell selection still preflights the full object.
    s.set_view_extent(Bbox::new(7., 46., 8., 47.)).unwrap();
    let error = s
        .run_acquisition(
            plan(&s),
            JobRequest::default(),
            AcquisitionOptions {
                limits: AcquisitionLimits {
                    max_download_bytes: 1_000_000,
                    ..AcquisitionLimits::default()
                },
                ..AcquisitionOptions::default()
            },
        )
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        format!("the download is larger than the 1000000-byte limit ({BYTES} bytes)")
    );
    assert!(server.requests().iter().all(|r| r.method == "HEAD"));
    assert!(s.list_layers().is_empty());
}

/// A plan made before an edit is refused before anything is sent, and no
/// job is registered.
#[test]
fn copernicus_stale_plan_is_refused() {
    let server = FaultServer::start();
    let mut s = session(&server, Vec::new());
    let stale = plan(&s);
    s.set_view_extent(Bbox::new(7.5, 46.1, 7.6, 46.2)).unwrap();
    let error = s
        .begin_acquisition(stale.clone(), JobRequest::default(), Default::default())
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
}

/// Without clip the whole tile is kept (here the committed window), and the
/// terrain budget still prepares it.
#[test]
fn copernicus_without_clip_keeps_the_whole_tile() {
    let Some(bytes) = window() else { return };
    let server = FaultServer::start();
    let mut s = session(&server, bytes);
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: DATASET.into(),
            area: AreaKind::MapExtent,
            clip: false,
            layer_name: Some("DEM".into()),
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert!(outcome.snapshot.transformations.is_empty());
    let delivered = outcome.snapshot.delivered_area.unwrap();
    assert!((delivered.west - 7.499_861).abs() < 1e-5, "{delivered:?}");
    assert!((delivered.north - 46.236_25).abs() < 1e-5, "{delivered:?}");
    assert_eq!(s.undo_label(), Some("Add “DEM”"));
}

/// The override is a test seam: http(s) only, `None` restores the bundled
/// catalog.
#[test]
fn copernicus_base_url_override_is_explicit_and_reversible() {
    let mut s = Session::new("Override");
    assert!(
        s.set_catalog_copernicus_base_url(Some("file:///tmp"))
            .is_err()
    );
    s.set_catalog_copernicus_base_url(Some("http://127.0.0.1:9"))
        .unwrap();
    let d = s.catalog().describe(DATASET).unwrap();
    assert_eq!(d.source_location, "http://127.0.0.1:9/");
    assert_eq!(d.network.destination_host, "127.0.0.1:9");
    s.set_catalog_copernicus_base_url(None).unwrap();
    assert_eq!(
        s.catalog().describe(DATASET).unwrap().source_location,
        "s3://copernicus-dem-30m/"
    );
}

/// Live smoke against the real bucket (opt-in: `CARTO_LIVE_CATALOG=1 cargo
/// test -p carto-session copernicus_live -- --ignored --nocapture`). Adds
/// GLO-30 for a small area by Zermatt, which reads a window of the N46 E007 tile
/// (about 42 MB), and prints what was delivered. Never part of a default
/// run: it contacts copernicus-dem-30m.s3.amazonaws.com.
#[test]
#[ignore = "contacts the real provider; set CARTO_LIVE_CATALOG=1 and pass --ignored"]
fn copernicus_live_smoke_over_zermatt() {
    if std::env::var("CARTO_LIVE_CATALOG").as_deref() != Ok("1") {
        eprintln!("skipped: set CARTO_LIVE_CATALOG=1 to contact the real bucket");
        return;
    }
    let mut s = Session::new("Zermatt");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(7.70, 46.00, 7.80, 46.05))
        .unwrap();
    let plan = plan(&s);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    let asset = &outcome.snapshot.resolved_assets[0];
    eprintln!(
        "live: {} bytes {:?} etag {:?} last-modified {:?} sha256 {:?}",
        asset.location, asset.bytes, asset.etag, asset.last_modified, asset.sha256
    );
    eprintln!(
        "live: delivered {:?}; {:?}",
        outcome.snapshot.delivered_area, outcome.snapshot.transformations
    );
    assert_eq!(
        asset.location,
        "https://copernicus-dem-30m.s3.amazonaws.com/Copernicus_DSM_COG_10_N46_00_E007_00_DEM/\
         Copernicus_DSM_COG_10_N46_00_E007_00_DEM.tif"
    );
    // Compare the window cost with the previously measured whole-object size.
    assert!(asset.bytes.is_some_and(|n| (1..41_776_750).contains(&n)));
    assert!(asset.etag.is_some() && asset.sha256.is_none());
    assert_eq!(s.undo_label(), Some("Add “Copernicus DEM GLO-30”"));
}

// The committed 8 × 8 fixture (`testdata/catalog-fixtures/raster/dem-nodata.tif`,
// Float32, EPSG:4326, 0.01° cells, 10.00–10.08 E / 50.00–50.08 N) served as
// the N50 E010 tile: the download → verify → crop → prepare → Undo/Redo →
// save/reopen path and Cancel at each stage run in every checkout, with no
// fetched window.

const SMALL_ROUTE: &str =
    "/Copernicus_DSM_COG_10_N50_00_E010_00_DEM/Copernicus_DSM_COG_10_N50_00_E010_00_DEM.tif";
const SMALL_ETAG: &str = "\"glo30-fixture-n50-e010\"";
const SMALL_SHA256: &str = "30c9f630720aeab1ff1891dc7b42c0d27bb51cf4e24eaf1ac8f000cb58feea04";
/// Inside the fixture, two of its cells in from every edge.
const SMALL_AREA: [f64; 4] = [10.02, 50.02, 10.06, 50.06];

fn small_tile() -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/catalog-fixtures/raster/dem-nodata.tif");
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// A lon/lat map viewing [`SMALL_AREA`], its Copernicus catalog reading
/// from `server`, which serves the committed fixture as the N50 E010 tile.
fn small_session(server: &FaultServer) -> (Session, u64) {
    let bytes = small_tile();
    let len = bytes.len() as u64;
    server.set_resource(SMALL_ROUTE, Resource::new(bytes, SMALL_ETAG, "image/tiff"));
    let mut s = Session::new("Copernicus fixture");
    s.set_crs("EPSG:4326").unwrap();
    let [w, so, e, n] = SMALL_AREA;
    s.set_view_extent(Bbox::new(w, so, e, n)).unwrap();
    s.set_catalog_copernicus_base_url(Some(&server.base_url()))
        .unwrap();
    s.take_change_events();
    (s, len)
}

/// #353's acceptance on the committed fixture: one terrain layer with its
/// snapshot, cropped on whole source cells, one Undo step, Redo, and saved
/// and reopened with the server gone.
#[test]
fn copernicus_fixture_tile_add_undo_redo_and_reopen() {
    let server = FaultServer::start();
    let (mut s, len) = small_session(&server);
    let staging = tempfile::tempdir().unwrap();
    let before = s.project_json().unwrap();
    let plan = plan(&s);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.estimates.tiles.as_ref().unwrap().value, Some(1));
    let outcome = s
        .run_acquisition(
            plan.clone(),
            JobRequest::default(),
            staging_options(staging.path()),
        )
        .unwrap()
        .into_new()
        .unwrap();
    let log = server.requests_for(SMALL_ROUTE);
    assert_eq!(log.iter().filter(|r| r.method == "HEAD").count(), 1);
    assert_eq!(log.len(), 2, "one HEAD and one ranged GET");

    let snapshot = &outcome.snapshot;
    assert_eq!(snapshot.dataset_id, DATASET);
    assert_eq!(snapshot.plan_id, plan.plan_id);
    assert_eq!(snapshot.completeness, Completeness::Complete);
    assert_eq!(snapshot.delivered_count, None);
    assert_eq!(
        snapshot.transformations,
        ["cropped each 1° tile to the area plus 2 source cells"]
    );
    // Cropped on whole 0.01° cells, two of them beyond the area: here the
    // whole fixture.
    let d = snapshot.delivered_area.unwrap();
    for (got, want) in [
        (d.west, 10.0),
        (d.south, 50.0),
        (d.east, 10.08),
        (d.north, 50.08),
    ] {
        assert!((got - want).abs() < 1e-9, "{d:?}");
    }
    assert_eq!(snapshot.resolved_assets.len(), 1);
    let asset = &snapshot.resolved_assets[0];
    assert_eq!(asset.location, server.url(SMALL_ROUTE));
    assert_eq!(asset.bytes, Some(len));
    assert_eq!(asset.sha256.as_deref(), Some(SMALL_SHA256));
    assert_eq!(asset.etag.as_deref(), Some(SMALL_ETAG));
    assert_eq!(snapshot.attribution_text().as_deref(), Some(ATTRIBUTION));
    let result = last_job(&s).result.unwrap();
    assert_eq!(result["snapshot"], serde_json::to_value(snapshot).unwrap());
    assert_eq!(result["duplicate_ids"], serde_json::json!([]));

    assert_eq!(outcome.layer.kind, "terrain");
    let source = s.layer_source(&outcome.layer.id).unwrap().unwrap();
    assert_eq!(source.snapshot, *snapshot);
    let document = s.terrain_document(&outcome.layer.id).unwrap();
    assert_eq!(document.sources.len(), 1);
    assert!(matches!(
        document.sources[0].location,
        carto_core::terrain::TerrainLocation::Managed { .. }
    ));
    assert_eq!(s.undo_label(), Some("Add “Copernicus DEM GLO-30”"));
    assert_eq!(staged(staging.path()), 0);
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
    assert_eq!(
        crate::revision::content(&serde_json::from_str(&before).unwrap()),
        crate::revision::content(s.project())
    );
    s.redo().unwrap();
    assert_eq!(s.list_layers().len(), 1);

    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("glo30-fixture.bcarto");
    s.save_package(&package).unwrap();
    drop(server);
    let reopened = Session::open_package(&package).unwrap();
    let layers = reopened.list_layers();
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].kind, "terrain");
    let source = reopened.layer_source(&layers[0].id).unwrap().unwrap();
    assert_eq!(source.snapshot, *snapshot);
    let document = reopened.terrain_document(&layers[0].id).unwrap();
    assert!(!document.managed_files.is_empty());
    for file in &document.managed_files {
        assert!(package.join(&file.path).exists(), "{}", file.path);
    }
    let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
    reopened
        .validate_local_terrain_input(&layers[0].id, &control)
        .unwrap();
}

/// Cancel on entering each stage, on the committed fixture: nothing is
/// committed or left staged, and that stage's requests are not sent.
#[test]
fn copernicus_fixture_tile_cancel_at_each_stage_commits_nothing() {
    let server = FaultServer::start();
    let (mut s, _) = small_session(&server);
    let staging = tempfile::tempdir().unwrap();
    for stage in plan(&s).stages {
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let requests = server.requests().len();
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = s.jobs();
        let hook_job = job.clone();
        let options = AcquisitionOptions {
            stage_hook: Some(Arc::new(move |entered| {
                if entered == stage
                    && let Some(id) = hook_job.get()
                {
                    assert!(registry.cancel(id).unwrap());
                }
            })),
            ..staging_options(staging.path())
        };
        let snapshot = s
            .begin_acquisition(plan(&s), JobRequest::default(), options)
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
        assert_eq!(last_job(&s).state, JobState::Cancelled, "{stage:?}");
        assert_eq!(s.project_json().unwrap(), before, "{stage:?}");
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty(), "{stage:?}");
        assert_eq!(staged(staging.path()), 0, "{stage:?}");
        let sent = server.requests().len() - requests;
        let expected = match stage {
            Stage::ResolveRelease | Stage::ListTiles => 0,
            Stage::Download => 1,
            _ => 2,
        };
        assert_eq!(sent, expected, "{stage:?}");
    }
    assert!(s.list_layers().is_empty());
}

/// A full-size synthetic GLO-30 tile for `cell`: 3600 × 3600 Float32 cells
/// of one arc-second, EPSG:4326, DEFLATE-compressed.
fn full_size_tile(dir: &std::path::Path, cell: TileCell) -> Vec<u8> {
    use gdal::DriverManager;
    use gdal::raster::{Buffer, RasterCreationOptions};
    use gdal::spatial_ref::SpatialRef;
    const N: usize = 3600;
    const STRIP: usize = 120;
    let path = dir.join(format!("{}.tif", cell.short_name()));
    let options = RasterCreationOptions::from_iter(["COMPRESS=DEFLATE", "TILED=YES"]);
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type_with_options::<f32, _>(&path, N, N, 1, &options)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(4326).unwrap())
        .unwrap();
    use gdal::Metadata;
    ds.set_metadata_item("AREA_OR_POINT", "Point", "").unwrap();
    ds.set_geo_transform(&[
        f64::from(cell.lon) - 0.5 / 3600.,
        1.0 / 3600.0,
        0.0,
        f64::from(cell.lat) + 1.0 + 0.5 / 3600.,
        0.0,
        -1.0 / 3600.0,
    ])
    .unwrap();
    let strip: Vec<f32> = (0..N * STRIP)
        .map(|i| 1000.0 + (i % N) as f32 * 0.25)
        .collect();
    {
        let mut band = ds.rasterband(1).unwrap();
        for y in (0..N).step_by(STRIP) {
            let mut buffer = Buffer::new((N, STRIP), strip.clone());
            band.write((0, y as isize), (N, STRIP), &mut buffer)
                .unwrap();
        }
    }
    ds.close().unwrap();
    std::fs::read(&path).unwrap()
}

/// An area wholly covering four full-size 1° tiles (#353 review): the
/// download, crop and terrain preparation fit the acquisition's 128 MiB
/// terrain budget, so a plan the tile cap allows does not fail late in
/// clip_write. The binding limit is the download cap, which stops at
/// list_tiles from the HEAD sizes, before any body is read.
#[test]
fn copernicus_full_size_tiles_prepare_within_the_terrain_budget() {
    let tiles = tempfile::tempdir().unwrap();
    let server = FaultServer::start();
    let mut cells = Vec::new();
    let mut total = 0u64;
    for lat in 46..48 {
        for lon in 7..9 {
            let cell = TileCell { lat, lon };
            let bytes = full_size_tile(tiles.path(), cell);
            total += bytes.len() as u64;
            let name = carto_catalog::copernicus_tile_name(cell);
            server.set_resource(
                &format!("/{name}/{name}.tif"),
                Resource::new(bytes, ETAG, "image/tiff"),
            );
            cells.push(cell);
        }
    }
    let mut s = Session::new("Four tiles");
    s.set_crs("EPSG:4326").unwrap();
    s.replace_catalog_provider(Box::new(
        copernicus_rebased_with_index(&server.base_url(), CopernicusTileIndex::from_cells(cells))
            .unwrap(),
    ))
    .unwrap();
    s.set_view_extent(Bbox::new(7.0, 46.0, 9.0, 48.0)).unwrap();
    let plan = plan(&s);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.estimates.tiles.as_ref().unwrap().value, Some(4));

    // Over the download cap: refused at list_tiles, only HEADs sent.
    let error = s
        .run_acquisition(
            plan.clone(),
            JobRequest::default(),
            AcquisitionOptions {
                limits: AcquisitionLimits {
                    max_download_bytes: total - 1,
                    ..AcquisitionLimits::default()
                },
                ..AcquisitionOptions::default()
            },
        )
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::SizeCap { .. })
        ),
        "{error}"
    );
    assert!(server.requests().iter().all(|r| r.method == "HEAD"));
    assert!(s.list_layers().is_empty());

    // Under it: the whole 2° square is prepared and added.
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(outcome.layer.kind, "terrain");
    assert_eq!(outcome.snapshot.resolved_assets.len(), 4);
    assert_eq!(
        s.terrain_document(&outcome.layer.id).unwrap().sources.len(),
        4
    );
    let d = outcome.snapshot.delivered_area.unwrap();
    assert!(
        (d.west + 0.5 / 3600. - 7.0).abs() < 1e-6 && (d.north - 0.5 / 3600. - 48.0).abs() < 1e-6,
        "{d:?}"
    );
}

/// A route corridor's terrain add records the envelope crop only with clip
/// (#778): without it the tile is kept whole and the snapshot says nothing
/// about a crop.
#[test]
fn copernicus_corridor_envelope_note_only_with_clip() {
    let server = FaultServer::start();
    let (mut s, _) = small_session(&server);
    let staging = tempfile::tempdir().unwrap();
    let corridor = AreaKind::RouteCorridor {
        line: vec![[10.03, 50.03], [10.05, 50.05]],
        distance_m: 500.0,
        feature: None,
    };
    for clip in [true, false] {
        let plan = s
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: DATASET.into(),
                area: corridor.clone(),
                clip,
                layer_name: Some(format!("DEM clip {clip}")),
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        assert!(plan.acquirable, "{:?}", plan.blockers);
        assert!(plan.area.footprint.is_some());
        let outcome = s
            .run_acquisition(plan, JobRequest::default(), staging_options(staging.path()))
            .unwrap()
            .into_new()
            .unwrap();
        let transformations = &outcome.snapshot.transformations;
        let noted = transformations
            .iter()
            .any(|t| t.starts_with("cropped to the area's envelope"));
        assert_eq!(noted, clip, "clip {clip}: {transformations:?}");
        assert_eq!(
            transformations
                .iter()
                .any(|t| t == "cropped each 1° tile to the area plus 2 source cells"),
            clip,
            "clip {clip}: {transformations:?}"
        );
    }
}

/// What a comparison states before the add (#779) is what the add records:
/// `planned_delivery` and the snapshot's delivered detail come from the same
/// constant. The fixture area lies above 50° N, so the plan-time statement
/// carries the spacing qualifier, and the snapshot appends the spacing the
/// runner measured from the tile to the same text.
#[test]
fn copernicus_planned_delivery_matches_the_snapshot() {
    let server = FaultServer::start();
    let (mut s, _) = small_session(&server);
    let staging = tempfile::tempdir().unwrap();
    let plan = plan(&s);
    let descriptor = s.catalog().describe(DATASET).unwrap().clone();
    let planned = super::planned_delivery(&descriptor, &plan);
    assert!(
        planned
            .reason
            .as_deref()
            .is_some_and(|r| r.starts_with("above 50° latitude")),
        "{planned:?}"
    );
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), staging_options(staging.path()))
        .unwrap()
        .into_new()
        .unwrap();
    let planned = planned.value.unwrap();
    let delivered = outcome.snapshot.delivered_detail.unwrap();
    assert_eq!(
        delivered,
        format!(
            "{planned}; above 50° latitude the longitudinal spacing is wider: N50_00_E010_00 36.0″"
        )
    );
}

#[test]
fn copernicus_resumes_verified_ranges_after_stop_and_reopen() {
    let server = FaultServer::start();
    let (mut s, bytes) = small_session(&server);
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("terrain.bcarto");
    let journal = dir.path().join("jobs");
    s.save_package(&package).unwrap();
    s.set_job_journal_directory(Some(journal.clone()));
    let reviewed = plan(&s);
    let registry = s.jobs();
    let key = Arc::new(OnceLock::<String>::new());
    let hook = key.clone();
    let options = AcquisitionOptions {
        stage_hook: Some(Arc::new(move |stage| {
            if stage == Stage::Verify {
                assert!(registry.cancel(hook.get().unwrap()).unwrap());
            }
        })),
        ..Default::default()
    };
    let snapshot = s
        .begin_acquisition(reviewed.clone(), JobRequest::default(), options)
        .unwrap()
        .into_new()
        .unwrap();
    key.set(snapshot.job_id().to_string()).unwrap();
    assert!(matches!(snapshot.prepare(), Err(SessionError::Cancelled)));
    assert!(s.list_layers().is_empty());
    let status = s.catalog_transfer_status(&reviewed.plan_id).unwrap();
    assert_eq!(status.attempt.unwrap().usage.checkpoint_bytes, bytes);
    drop(s);

    let mut s = Session::open_package(&package).unwrap();
    s.set_job_journal_directory(Some(journal.clone()));
    s.set_catalog_copernicus_base_url(Some(&server.base_url()))
        .unwrap();
    let added = s
        .resume_acquisition(
            reviewed.clone(),
            key.get().unwrap(),
            AcquisitionOptions::default(),
        )
        .unwrap();
    let log = server.requests_for(SMALL_ROUTE);
    assert_eq!(log.iter().filter(|r| r.method == "GET").count(), 1);
    assert_eq!(log.iter().filter(|r| r.method == "HEAD").count(), 2);
    let status = s.catalog_transfer_status(&reviewed.plan_id).unwrap();
    assert_eq!(status.attempt.unwrap().usage.reused_bytes, bytes);
    assert_eq!(status.delivery.unwrap().layer_id, added.layer.id);
    s.save_package(&package).unwrap();
    drop(s);
    drop(server);
    std::fs::remove_dir_all(journal).unwrap();
    let _denied = carto_data::http::NetworkDenied::enter();
    let reopened = Session::open_package(&package).unwrap();
    let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
    reopened
        .validate_local_terrain_input(&added.layer.id, &control)
        .unwrap();
}

#[test]
fn copernicus_rejects_an_ignored_range_at_the_headers() {
    use carto_testkit::catalog::server::Fault;
    for refuse_head in [false, true] {
        let server = FaultServer::start();
        let (mut s, _) = small_session(&server);
        let full = Fault::Status {
            code: 200,
            headers: vec![("ETag".into(), SMALL_ETAG.into())],
            body: vec![0; 1024 * 1024],
        };
        let response = if refuse_head {
            Fault::RefuseHead {
                status: 405,
                then: Box::new(full),
            }
        } else {
            full
        };
        server.script(SMALL_ROUTE, vec![response]);
        let err = s
            .run_acquisition(
                plan(&s),
                JobRequest::default(),
                AcquisitionOptions::default(),
            )
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.contains("HTTP 200")
                && err.contains("1048576 bytes")
                && err.contains(if refuse_head {
                    "1-byte range"
                } else {
                    "262144-byte range"
                }),
            "{err}"
        );
        assert!(s.list_layers().is_empty());
        assert_eq!(server.requests().len(), 2);
    }
}

fn serve_glo90_tile(
    dir: &std::path::Path,
    server: &FaultServer,
    cell: TileCell,
) -> (std::path::PathBuf, String, u64) {
    use carto_catalog::CopernicusProduct::Glo90;
    use gdal::raster::{Buffer, RasterCreationOptions};
    use gdal::spatial_ref::SpatialRef;
    use gdal::{DriverManager, Metadata};
    let name = Glo90.tile_name(cell);
    let [width, height] = Glo90.size(cell).map(|v| v as usize);
    let path = dir.join(format!("{name}.tif"));
    let options =
        RasterCreationOptions::from_iter(["TILED=YES", "BLOCKXSIZE=256", "BLOCKYSIZE=256"]);
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type_with_options::<f32, _>(&path, width, height, 1, &options)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(4326).unwrap())
        .unwrap();
    ds.set_metadata_item("AREA_OR_POINT", "Point", "").unwrap();
    let dx = 1. / width as f64;
    let dy = 1. / height as f64;
    ds.set_geo_transform(&[
        f64::from(cell.lon) - dx / 2.,
        dx,
        0.,
        f64::from(cell.lat) + 1. + dy / 2.,
        0.,
        -dy,
    ])
    .unwrap();
    let values = (0..width * height)
        .map(|i| (i as f32 - (width / 2) as f32) / 8.)
        .collect();
    let mut buffer = Buffer::new((width, height), values);
    ds.rasterband(1)
        .unwrap()
        .write((0, 0), (width, height), &mut buffer)
        .unwrap();
    ds.close().unwrap();
    let data = std::fs::read(&path).unwrap();
    let route = format!("/{name}/{name}.tif");
    let size = data.len() as u64;
    server.set_resource(&route, Resource::new(data, ETAG, "image/tiff"));
    (path, route, size)
}

/// An explicit limit covers all selected tiles. Each GET only reserves
/// its own interval, with or without a persistent checkpoint.
#[test]
fn copernicus_budgeted_whole_tiles_use_the_same_ranges_with_or_without_a_journal() {
    let dir = tempfile::tempdir().unwrap();
    let server = FaultServer::start();
    let full = [49, 50].map(|lat| serve_glo90_tile(dir.path(), &server, TileCell { lat, lon: 0 }));
    let request: PlanRequest = serde_json::from_value(serde_json::json!({
        "dataset_id": "copernicus.glo-90", "area": {"kind": "map_extent"}, "clip": true,
    }))
    .unwrap();
    let mut previous = None;
    for journal in [None, Some(dir.path().join("jobs"))] {
        let mut s = Session::new("Complete tiles");
        s.set_job_journal_directory(journal);
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(0., 49., 1., 51.)).unwrap();
        s.set_catalog_copernicus_base_url(Some(&server.base_url()))
            .unwrap();
        let plan = s
            .catalog_plan_with_limit(request.clone(), Some(64 * 1024 * 1024))
            .unwrap();
        let before = server.requests().len();
        let outcome = s
            .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap();
        assert_eq!(outcome.snapshot.resolved_assets.len(), 2);
        for (asset, (_, _, size)) in outcome.snapshot.resolved_assets.iter().zip(&full) {
            assert_eq!(asset.bytes, Some(*size));
            assert!(asset.sha256.is_some());
        }
        let ranges: Vec<_> = server.requests()[before..]
            .iter()
            .filter(|r| r.method == "GET")
            .map(|r| (r.route.clone(), r.headers["range"].clone()))
            .collect();
        assert!(ranges.len() > 2);
        if let Some(expected) = previous.replace(ranges.clone()) {
            assert_eq!(ranges, expected);
        }
    }
}

/// Each side gets a distinct plan. The post at 180° belongs to W180.
/// Only the reported coverage clamps the half-post outside the world.
#[test]
fn copernicus_date_line_reviews_acquire_only_the_chosen_side() {
    use carto_catalog::{GeographicBounds, TerrainOptionsRequest};
    let dir = tempfile::tempdir().unwrap();
    let server = FaultServer::start();
    let routes =
        [179, -180].map(|lon| serve_glo90_tile(dir.path(), &server, TileCell { lat: 65, lon }).1);
    let mut s = Session::new("Date line");
    s.set_crs("EPSG:4326").unwrap();
    s.set_catalog_copernicus_base_url(Some(&server.base_url()))
        .unwrap();
    let request = TerrainOptionsRequest {
        area: AreaKind::TypedBounds {
            bounds: GeographicBounds {
                west: 179.98,
                east: -179.98,
                south: 65.02,
                north: 65.03,
            },
        },
        max_download_bytes: Some(64 * 1024 * 1024),
        zoom: None,
        bare_earth: false,
        require_known_datum: true,
    };
    let options = s.catalog_terrain_options(request).unwrap();
    assert_eq!(options.parts.len(), 2);
    assert!(options.choices[1].eligible);
    assert!(server.requests().is_empty());
    for (index, bounds) in options.parts.into_iter().enumerate() {
        let plan = s
            .catalog_plan_with_limit(
                PlanRequest {
                    dataset_id: "copernicus.glo-90".into(),
                    area: AreaKind::TypedBounds { bounds },
                    area_rule: Default::default(),
                    layer_name: None,
                    clip: true,
                    credential: CredentialRef::None,
                    zoom: None,
                    service_options: None,
                    ogc_imagery: None,
                },
                Some(options.max_download_bytes),
            )
            .unwrap();
        let before = server.requests().len();
        let outcome = s
            .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap();
        let actual = outcome.snapshot.delivered_area.unwrap();
        assert!(actual.is_valid(), "{actual:?}");
        if index == 1 {
            assert_eq!(actual.west, -180.);
        }
        assert!(server.requests().len() > before);
        assert!(
            server.requests()[before..]
                .iter()
                .all(|r| r.route == routes[index])
        );
    }
    assert_eq!(s.list_layers().len(), 2);
}

/// A native point tile with deliberately separate blocks. The 50° seam
/// belongs to the southern tile. The northern tile uses wider columns.
#[test]
fn copernicus_glo90_native_windows_keep_seam_posts_and_valid_zero() {
    use crate::catalog_rights::CatalogUse;
    use carto_core::terrain::TerrainLocation;
    use gdal::{Dataset, Metadata};
    let dir = tempfile::tempdir().unwrap();
    let server = FaultServer::start();
    let full = [49, 50].map(|lat| serve_glo90_tile(dir.path(), &server, TileCell { lat, lon: 0 }));
    let mut s = Session::new("Post spacing");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(0.49, 49.99, 0.51, 50.01))
        .unwrap();
    s.set_catalog_copernicus_base_url(Some(&server.base_url()))
        .unwrap();
    let plan = s
        .catalog_plan(PlanRequest {
            dataset_id: "copernicus.glo-90".into(),
            area: AreaKind::MapExtent,
            area_rule: Default::default(),
            layer_name: None,
            clip: true,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(plan.acquirable && server.requests().is_empty());
    assert!(
        plan.estimates
            .tiles
            .as_ref()
            .unwrap()
            .reason
            .as_ref()
            .unwrap()
            .contains("3″, 4.5″")
    );
    // The two full files total over 9 MiB. Both native windows fit in 3 MiB.
    let outcome = s
        .run_acquisition(
            plan,
            JobRequest::default(),
            AcquisitionOptions {
                limits: AcquisitionLimits {
                    max_download_bytes: 3 * 1024 * 1024,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap()
        .into_new()
        .unwrap();
    for ((_, route, size), asset) in full.iter().zip(&outcome.snapshot.resolved_assets) {
        let calls = server.requests_for(route);
        assert_eq!(calls[0].method, "HEAD");
        assert!(calls.len() > 1);
        assert!(
            calls[1..]
                .iter()
                .all(|r| r.headers["range"].starts_with("bytes=") && r.headers["if-match"] == ETAG)
        );
        assert!(asset.bytes.unwrap() < size / 2);
        assert!(asset.sha256.is_none());
    }
    drop(server);
    let package = dir.path().join("seam.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    let _offline = carto_data::http::NetworkDenied::enter();
    let reopened = Session::open_package(&package).unwrap();
    let snapshot = reopened
        .layer_source(&outcome.layer.id)
        .unwrap()
        .unwrap()
        .snapshot;
    assert_eq!(snapshot, outcome.snapshot);
    // The two products have different required credits even though they
    // share a provider. Reopening offline must preserve the distinction.
    let credit = snapshot.licence.attribution.as_deref().unwrap();
    assert!(credit.contains("WorldDEM™-90"));
    for usage in [
        CatalogUse::Printing(&[]),
        CatalogUse::Printing(&[ATTRIBUTION]),
        CatalogUse::Embedding,
    ] {
        assert!(reopened.require_snapshot_use(&snapshot, usage).is_err());
    }
    reopened
        .require_snapshot_use(&snapshot, CatalogUse::Printing(&[credit]))
        .unwrap();
    assert!(snapshot.delivered_detail.unwrap().contains("4.5″"));
    let doc = reopened.terrain_document(&outcome.layer.id).unwrap();
    assert_eq!(doc.sources.len(), 2);
    for (index, source) in doc.sources.iter().enumerate() {
        let TerrainLocation::Managed { file } = &source.location else {
            panic!("managed native window")
        };
        let copy = Dataset::open(package.join(&file.path)).unwrap();
        let original = Dataset::open(&full[index].0).unwrap();
        assert_eq!(
            copy.metadata_item("AREA_OR_POINT", "").as_deref(),
            Some("Point")
        );
        let t = copy.geo_transform().unwrap();
        let g = original.geo_transform().unwrap();
        assert!((t[1] - g[1]).abs() < 1e-12 && (t[5] - g[5]).abs() < 1e-12);
        let (col, row) = (
            original.raster_size().0 / 2,
            if index == 0 { 0 } else { 1199 },
        );
        let x = (0.5 - t[0]) / t[1] - 0.5;
        let y = (50. + index as f64 / 1200. - t[3]) / t[5] - 0.5;
        assert!((x - x.round()).abs() < 1e-7 && (y - y.round()).abs() < 1e-7);
        let sample = |ds: &Dataset, col: isize, row: isize| {
            ds.rasterband(1)
                .unwrap()
                .read_as::<f32>((col, row), (1, 1), (1, 1), None)
                .unwrap()
                .data()[0]
        };
        let height = sample(&copy, x.round() as isize, y.round() as isize);
        assert_eq!(height, sample(&original, col as isize, row));
        if index == 0 {
            assert_eq!(height, 0.);
            assert_eq!(copy.rasterband(1).unwrap().no_data_value(), None);
        }
    }
}

#[test]
fn copernicus_explicit_body_cap_is_bound_and_enforced_without_a_journal() {
    let server = FaultServer::start();
    let (mut s, bytes) = small_session(&server);
    let normal = plan(&s);
    let request: PlanRequest = serde_json::from_value(
        serde_json::json!({"dataset_id":DATASET,"area":{"kind":"map_extent"}}),
    )
    .unwrap();
    let limited = s.catalog_plan_with_limit(request, Some(bytes - 1)).unwrap();
    assert_ne!(limited.plan_id, normal.plan_id);
    assert_eq!(limited.plan_id, limited.expected_id());
    let mut edited = limited.clone();
    edited.transfer.as_mut().unwrap().max_download_bytes = Some(bytes);
    assert!(
        s.run_acquisition(edited, JobRequest::default(), AcquisitionOptions::default())
            .is_err()
    );
    assert!(server.requests().is_empty());
    let err = s
        .run_acquisition(
            limited,
            JobRequest::default(),
            AcquisitionOptions::default(),
        )
        .err()
        .unwrap();
    assert!(
        matches!(
            err,
            SessionError::Acquisition(AcquisitionFailure::SizeCap { .. })
        ),
        "{err}"
    );
    assert!(server.requests().iter().all(|r| r.method == "HEAD"));
    assert!(s.list_layers().is_empty());
}
