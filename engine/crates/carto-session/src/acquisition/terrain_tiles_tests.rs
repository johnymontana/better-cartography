//! AWS Terrain Tiles (#352) end to end against the #335 loopback fault
//! server: the bundled descriptor rebased onto it, serving the committed
//! 16-pixel Terrarium fixture tiles (`testdata/catalog-fixtures/tiles/
//! terrarium/{z}/{x}/{y}.png`) at `/{z}/{x}/{y}.png`. No public network.

use std::sync::{Arc, Mutex, OnceLock};

use carto_catalog::Stage;
use carto_testkit::catalog::fixtures;
use carto_testkit::catalog::server::{Fault, FaultServer, Resource};

use super::*;
use crate::{AreaKind, Bbox, JobState, PlanRequest};

const DATASET: &str = "aws.terrain-tiles";
const LAYER: &str = "AWS Terrain Tiles";

/// The north-western quarter of the world at z2: exactly tiles x 0–1, y 0–1.
const QUARTER: [f64; 4] = [-170.0, 5.0, -10.0, 80.0];

/// The z2 fixture tiles in row-major order and their literal heights.
const Z2: [(u32, u32, f64); 4] = [(0, 0, 200.25), (1, 0, 210.0), (0, 1, 220.0), (1, 1, 230.0)];

fn tile(z: u8, x: u32, y: u32) -> Vec<u8> {
    fixtures::read(&format!("tiles/terrarium/{z}/{x}/{y}.png"))
}

fn route(z: u8, x: u32, y: u32) -> String {
    format!("/{z}/{x}/{y}.png")
}

fn serve(server: &FaultServer, z: u8, x: u32, y: u32) {
    server.set_resource(
        &route(z, x, y),
        Resource::new(tile(z, x, y), &format!("\"t-{z}-{x}-{y}\""), "image/png"),
    );
}

/// A lon/lat map whose Terrain Tiles read 16-pixel tiles from `server`,
/// which serves every committed z1 and z2 fixture tile.
fn session(server: &FaultServer) -> Session {
    for (x, y, _) in Z2 {
        serve(server, 2, x, y);
    }
    serve(server, 1, 0, 0);
    serve(server, 1, 1, 0);
    let mut s = Session::new("Terrain Tiles");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(-180.0, -85.0, 180.0, 85.0))
        .unwrap();
    s.set_catalog_terrain_tiles(Some(&server.base_url()), Some(16))
        .unwrap();
    s.take_change_events();
    s
}

fn plan_at(s: &Session, area: [f64; 4], zoom: u8) -> AcquisitionPlan {
    s.catalog_plan(PlanRequest {
        area_rule: Default::default(),
        dataset_id: DATASET.into(),
        area: AreaKind::CurrentView {
            extent: Bbox::new(area[0], area[1], area[2], area[3]),
        },
        clip: true,
        layer_name: None,
        credential: CredentialRef::None,
        zoom: Some(zoom),
        service_options: None,
        ogc_imagery: None,
    })
    .unwrap()
}

fn plan(s: &Session) -> AcquisitionPlan {
    plan_at(s, QUARTER, 2)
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

/// The terrain document of layer `id` and every height of its managed
/// mosaic, row by row, with its size.
fn heights(
    s: &Session,
    id: &str,
) -> (
    carto_core::terrain::TerrainDocument,
    Vec<f64>,
    (usize, usize),
) {
    let layer = s.existing_layer(id).unwrap();
    let carto_core::LayerKind::Terrain { document } = &s.project.layer(layer).unwrap().kind else {
        panic!("{id} is not a terrain layer");
    };
    let control = crate::terrain::TerrainReadControl::new(64 << 20).unwrap();
    let store = s
        .terrain_assets
        .materialize(&document.managed_files, &control)
        .unwrap();
    let root = store.root().unwrap();
    // The mosaic, and the manifest recording its identity.
    let tifs: Vec<_> = document
        .managed_files
        .iter()
        .filter(|f| f.path.ends_with(".tif"))
        .collect();
    assert_eq!(tifs.len(), 1, "{:?}", document.managed_files);
    let path = root.path().join(&tifs[0].path);
    let dataset = gdal::Dataset::open(&path).unwrap();
    let size = dataset.raster_size();
    let values = dataset
        .rasterband(1)
        .unwrap()
        .read_as::<f64>((0, 0), size, size, None)
        .unwrap()
        .data()
        .to_vec();
    (document.clone(), values, size)
}

/// The acceptance of #352 on loopback: the plan at a zoom names its tile
/// count and byte bound, Add fetches exactly those tiles, and one undoable
/// terrain layer appears with its source record.
#[test]
fn terrain_tiles_add_is_one_undo_step_with_snapshot() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
    s.set_job_observer(Some(recorder.clone()));
    let before = s.project_json().unwrap();
    let plan = plan(&s);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.zoom, Some(2));
    assert_eq!(plan.release.id, "unpinned");
    assert!(!plan.release.pinned);
    assert_eq!(plan.credential, CredentialRef::None);
    assert_eq!(plan.estimates.requests.value, Some(4));
    assert_eq!(plan.estimates.download_bytes.value, Some(4 * 262_144));
    assert!(server.requests().is_empty(), "planning sends nothing");

    let staging = tempfile::tempdir().unwrap();
    let outcome = s
        .run_acquisition(
            plan.clone(),
            JobRequest::default(),
            staging_options(staging.path()),
        )
        .unwrap()
        .into_new()
        .unwrap();

    // Exactly the four tiles, row by row from the north, one GET each, no
    // credential.
    let log = server.requests();
    let routes: Vec<&str> = log.iter().map(|r| r.route.as_str()).collect();
    assert_eq!(
        routes,
        ["/2/0/0.png", "/2/1/0.png", "/2/0/1.png", "/2/1/1.png"]
    );
    assert!(log.iter().all(|r| r.method == "GET"));
    assert!(log.iter().all(|r| !r.headers.contains_key("authorization")));
    assert_eq!(Some(log.len() as u64), plan.estimates.requests.value);

    // Stages in order: tiles listed, bytes counted, tiles verified.
    let events = recorder.0.lock().unwrap().clone();
    let mut stages: Vec<&str> = events.iter().map(|e| e.0.as_str()).collect();
    stages.dedup();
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
    let listed = events.iter().rev().find(|e| e.0 == "list_tiles").unwrap();
    assert_eq!((listed.1, listed.2), (0, Some(4)));
    let downloaded = events.iter().rev().find(|e| e.0 == "download").unwrap();
    assert_eq!((downloaded.1, downloaded.2), (4 * 852, None));
    let verified = events.iter().rev().find(|e| e.0 == "verify").unwrap();
    assert_eq!((verified.1, verified.2), (4, Some(4)));

    // The source snapshot: one asset per tile, measured; no feature count.
    let snapshot = &outcome.snapshot;
    assert_eq!(snapshot.dataset_id, DATASET);
    assert_eq!(snapshot.provider_id, "aws");
    assert_eq!(snapshot.release, plan.release);
    assert_eq!(snapshot.plan_id, plan.plan_id);
    assert_eq!(snapshot.requested_detail, plan.requested_detail);
    assert_eq!(
        snapshot.delivered_detail.as_deref(),
        Some(
            "z2 Terrarium tiles: 626172.14 m per pixel at the equator (Web Mercator), not \
             resampled; source resolution varies by region"
        )
    );
    assert_eq!(snapshot.delivered_count, None);
    assert_eq!(snapshot.completeness, Completeness::Complete);
    let manifest = fixtures::manifest();
    assert_eq!(snapshot.resolved_assets.len(), 4);
    for (asset, (x, y, _)) in snapshot.resolved_assets.iter().zip(Z2) {
        let entry = &manifest.outputs[&format!("tiles/terrarium/2/{x}/{y}.png")];
        assert_eq!(asset.location, server.url(&route(2, x, y)));
        assert_eq!(asset.bytes, Some(852));
        assert_eq!(asset.sha256.as_deref(), Some(entry.sha256.as_str()));
        assert_eq!(
            asset.etag.as_deref(),
            Some(format!("\"t-2-{x}-{y}\"").as_str())
        );
        assert!(asset.last_modified.is_some());
    }
    assert_eq!(
        snapshot.transformations,
        [
            "decoded Terrarium RGB to metres (R·256 + G + B/256 − 32768)",
            "mosaicked 4 tiles at z2 into one EPSG:3857 grid",
            "cropped to the area's pixels, not resampled",
        ]
    );
    let delivered = snapshot.delivered_area.unwrap();
    assert!(delivered.contains(&plan.area.bounds), "{delivered:?}");
    assert!(
        snapshot
            .attribution
            .as_deref()
            .unwrap()
            .starts_with("Mapzen; ")
    );
    assert_eq!(snapshot.credential, CredentialRef::None);
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Completed);
    let result = record.result.unwrap();
    assert_eq!(result["snapshot"], serde_json::to_value(snapshot).unwrap());
    assert_eq!(result["layer_id"], outcome.layer.id);
    assert_eq!(result["duplicate_ids"], serde_json::json!([]));

    // One managed terrain layer at the tiles' own pixel size, offline.
    let (document, values, (w, h)) = heights(&s, &outcome.layer.id);
    let grid = &document.processing.as_ref().unwrap().grid;
    assert_eq!(grid.crs, carto_core::Crs::Epsg { code: 3857 });
    assert_eq!(
        grid.resolution_m,
        40_075_016.685_578_49 / 64.0,
        "the processing grid is the tiles' pixels: nothing is resampled"
    );
    assert_eq!((grid.width, grid.height), (w as u64, h as u64));
    assert!(matches!(
        document.sources[0].location,
        carto_core::terrain::TerrainLocation::Managed { .. }
    ));
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert_eq!((min, max), (200.25, 230.0));
    assert_eq!(values[0], 200.25);
    assert_eq!(values[values.len() - 1], 230.0);
    for v in &values {
        assert!(Z2.iter().any(|(_, _, h)| h == v), "{v} is a tile height");
    }
    let layer = s.existing_layer(&outcome.layer.id).unwrap();
    match &s.project.layer(layer).unwrap().source {
        Some(carto_core::LayerSource::Catalog { snapshot: stored }) => {
            assert_eq!(stored, &serde_json::to_value(snapshot).unwrap());
        }
        other => panic!("the layer's source: {other:?}"),
    }
    assert_eq!(staged(staging.path()), 0, "staging is removed");

    // One Undo step adds and removes it; Redo restores it.
    assert_eq!(s.undo_label(), Some("Add “AWS Terrain Tiles”"));
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
    assert_eq!(
        crate::revision::content(&serde_json::from_str(&before).unwrap()),
        crate::revision::content(s.project())
    );
    s.redo().unwrap();
    assert_eq!(s.list_layers().last().unwrap().name, LAYER);
    assert_eq!(server.requests().len(), 4, "Redo sends nothing");

    // Reopen in a new session with no server and no provider override.
    let package = staging.path().join("terrarium.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    drop(server);
    let _offline = carto_data::http::NetworkDenied::enter();
    let reopened = Session::open_package(&package).unwrap();
    let source = reopened.layer_source(&outcome.layer.id).unwrap().unwrap();
    assert_eq!(source.snapshot, *snapshot);
    assert!(
        source
            .snapshot
            .delivered_detail
            .unwrap()
            .starts_with("z2 Terrarium tiles")
    );
    let grid = reopened
        .terrain_document(&outcome.layer.id)
        .unwrap()
        .processing
        .as_ref()
        .unwrap();
    assert_eq!(grid.grid.resolution_m, 40_075_016.685_578_49 / 64.0);
}

#[test]
fn terrain_tiles_corrupt_tile_fails_verify_and_adds_nothing() {
    let server = FaultServer::start();
    let mut s = session(&server);
    server.script(
        "/2/1/1.png",
        vec![Fault::Malformed {
            mime: "image/png",
            body: b"\x89PNG\r\n\x1a\nnot a tile".to_vec(),
        }],
    );
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let undo = s.undo_label().map(str::to_owned);
    let staging = tempfile::tempdir().unwrap();
    let error = s
        .run_acquisition(
            plan(&s),
            JobRequest::default(),
            staging_options(staging.path()),
        )
        .err()
        .unwrap();
    let SessionError::Acquisition(failure) = &error else {
        panic!("{error}");
    };
    assert_eq!(failure.code(), "verify");
    let text = error.to_string();
    assert!(
        text.contains("tile 2/1/1 is not a 16×16 Terrarium PNG"),
        "{text}"
    );
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Failed);
    assert_eq!(record.diagnostic.as_deref(), Some(text.as_str()));
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert!(s.list_layers().is_empty());
    assert_eq!(s.undo_label().map(str::to_owned), undo);
    assert_eq!(staged(staging.path()), 0);
}

/// Cancel on entering each stage: nothing is committed, nothing is staged,
/// and the stage's requests are not sent.
#[test]
fn terrain_tiles_cancel_at_each_stage_commits_nothing() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let staging = tempfile::tempdir().unwrap();
    let stages = plan(&s).stages;
    assert_eq!(stages.len(), 6);
    for stage in stages {
        let before = s.project_json().unwrap();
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
        assert_eq!(record.diagnostic, None);
        assert_eq!(s.project_json().unwrap(), before, "{stage:?}");
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty(), "{stage:?}");
        assert_eq!(staged(staging.path()), 0, "{stage:?}");
        let sent = server.requests().len() - requests;
        let expected = match stage {
            Stage::ResolveRelease | Stage::ListTiles | Stage::Download => 0,
            _ => 4,
        };
        assert_eq!(sent, expected, "{stage:?}");
    }
    assert!(s.list_layers().is_empty());
}

#[test]
fn terrain_tiles_missing_tile_and_size_cap_fail_without_publishing() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let before = s.project_json().unwrap();
    let staging = tempfile::tempdir().unwrap();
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
        .err()
        .unwrap()
    };
    // A missing tile (404), S3's 403 for a missing key and a server error
    // each fail at once, naming the tile; no credential is asked for.
    for (code, what) in [
        (404, "not found"),
        (403, "refused"),
        (503, "the server failed"),
    ] {
        server.script(
            "/2/0/1.png",
            vec![Fault::Status {
                code,
                body: Vec::new(),
                headers: Vec::new(),
            }],
        );
        let error = run(&mut s, AcquisitionLimits::default());
        let SessionError::Acquisition(AcquisitionFailure::Transport { status, message }) = &error
        else {
            panic!("{code}: {error}");
        };
        assert_eq!(*status, Some(code));
        assert!(message.starts_with("tile 2/0/1 ("), "{message}");
        assert!(message.contains(what), "{message}");
        assert_eq!(last_job(&s).state, JobState::Failed);
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(staged(staging.path()), 0);
    }
    serve(&server, 2, 0, 1);
    // The running total is held to the download cap.
    let error = run(
        &mut s,
        AcquisitionLimits {
            max_download_bytes: 3 * 852,
            ..AcquisitionLimits::default()
        },
    );
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::SizeCap {
                bytes: 3408,
                cap: 2556
            })
        ),
        "{error}"
    );
    // A tile larger than the per-tile limit fails the download too.
    server.set_resource(
        "/2/1/0.png",
        Resource::new(
            vec![0u8; carto_catalog::XYZ_TILE_BYTE_LIMIT as usize + 1],
            "\"big\"",
            "image/png",
        ),
    );
    let error = run(&mut s, AcquisitionLimits::default());
    assert_eq!(
        match &error {
            SessionError::Acquisition(failure) => failure.code(),
            _ => "",
        },
        "size_cap",
        "{error}"
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert!(s.list_layers().is_empty());
    assert_eq!(staged(staging.path()), 0);
}

/// The two z1 fixture tiles meet at the prime meridian: 100 m to the
/// west, −12.5 m (below the sea) to the east, joined without a gap. (The
/// area stays within 180° of longitude: terrain preparation refuses a
/// wider region until split regions exist.)
#[test]
fn terrain_tiles_z1_tiles_mosaic_across_the_seam() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let plan = plan_at(&s, [-40.0, 10.0, 40.0, 60.0], 1);
    assert_eq!(plan.estimates.requests.value, Some(2));
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    let routes: Vec<String> = server.requests().into_iter().map(|r| r.route).collect();
    assert_eq!(routes, ["/1/0/0.png", "/1/1/0.png"]);
    let (document, values, (w, h)) = heights(&s, &outcome.layer.id);
    let grid = &document.processing.as_ref().unwrap().grid;
    assert_eq!(grid.resolution_m, 40_075_016.685_578_49 / 32.0);
    // The crop keeps whole pixels on both sides of the seam, symmetric.
    assert_eq!(w % 2, 0, "{w}");
    for row in 0..h {
        assert_eq!(values[row * w + w / 2 - 1], 100.0, "row {row}");
        assert_eq!(values[row * w + w / 2], -12.5, "row {row}");
        assert_eq!(values[row * w], 100.0);
        assert_eq!(values[row * w + w - 1], -12.5);
    }
    assert_eq!(
        outcome.snapshot.transformations[1],
        "mosaicked 2 tiles at z1 into one EPSG:3857 grid"
    );
}

/// The override is explicit and reversible, and the CLI's form (no tile
/// size) keeps the bundled 256-pixel tiles.
#[test]
fn terrain_tiles_base_url_override_is_explicit_and_reversible() {
    let mut s = Session::new("override");
    let bundled = s.catalog_describe(DATASET).unwrap();
    assert!(
        bundled
            .xyz
            .as_ref()
            .unwrap()
            .template
            .starts_with("https://elevation-tiles-prod")
    );
    s.set_catalog_terrain_tiles_base_url(Some("http://127.0.0.1:9/"))
        .unwrap();
    let rebased = s.catalog_describe(DATASET).unwrap();
    let xyz = rebased.xyz.unwrap();
    assert_eq!(xyz.template, "http://127.0.0.1:9/{z}/{x}/{y}.png");
    assert_eq!(xyz.tile_size, 256);
    assert_eq!(rebased.network.destination_host, "127.0.0.1:9");
    assert!(
        s.set_catalog_terrain_tiles_base_url(Some("file:///x"))
            .is_err()
    );
    s.set_catalog_terrain_tiles_base_url(None).unwrap();
    assert_eq!(s.catalog_describe(DATASET).unwrap(), bundled);
}

/// What a comparison states before the add (#779) is what the add records:
/// `planned_delivery` and the snapshot's delivered detail come from the same
/// function at the plan's zoom.
#[test]
fn terrain_tiles_planned_delivery_matches_the_snapshot() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let plan = plan(&s);
    let descriptor = s.catalog().describe(DATASET).unwrap().clone();
    let planned = super::planned_delivery(&descriptor, &plan);
    assert_eq!(planned.reason, None);
    let staging = tempfile::tempdir().unwrap();
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), staging_options(staging.path()))
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(outcome.snapshot.delivered_detail, planned.value);
}

#[test]
fn reviewed_tile_resume_revalidates_each_completed_tile_after_reopen() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("tiles.bcarto");
    s.save_package(&package).unwrap();
    let journal = dir.path().join("jobs");
    s.set_job_journal_directory(Some(journal.clone()));
    let reviewed = plan(&s);
    assert!(
        reviewed
            .transfer
            .as_ref()
            .unwrap()
            .checkpoint_budget
            .is_some()
    );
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
    let initial = s
        .begin_acquisition(reviewed.clone(), JobRequest::default(), options)
        .unwrap()
        .into_new()
        .unwrap();
    key.set(initial.job_id().to_string()).unwrap();
    assert!(matches!(initial.prepare(), Err(SessionError::Cancelled)));
    drop(s);

    let mut s = Session::open_package(&package).unwrap();
    s.set_job_journal_directory(Some(journal));
    s.set_catalog_terrain_tiles(Some(&server.base_url()), Some(16))
        .unwrap();
    let status = s.catalog_transfer_status(&reviewed.plan_id).unwrap();
    let bytes: u64 = Z2.iter().map(|&(x, y, _)| tile(2, x, y).len() as u64).sum();
    assert!(status.can_resume);
    assert_eq!(status.attempt.unwrap().usage.checkpoint_bytes, bytes);
    assert_eq!(
        server.requests().len(),
        4,
        "no probing until explicit Resume"
    );
    let result = s
        .resume_acquisition(reviewed.clone(), key.get().unwrap(), Default::default())
        .unwrap();
    for (x, y, _) in Z2 {
        let requests = server.requests_for(&route(2, x, y));
        let methods: Vec<_> = requests.iter().map(|r| r.method.as_str()).collect();
        assert_eq!(methods, ["GET", "HEAD"]);
    }
    let status = s.catalog_transfer_status(&reviewed.plan_id).unwrap();
    let usage = status.attempt.unwrap().usage;
    assert_eq!(usage.reused_bytes, bytes);
    assert_eq!(usage.staged_bytes, bytes);
    assert_eq!(usage.observed_body_bytes, bytes);
    assert_eq!(usage.requests, 8);
    let actual = s.terrain_document(&result.layer.id).unwrap();
    let saved: u64 = actual.managed_files.iter().map(|file| file.bytes).sum();
    assert_eq!(usage.final_disk_bytes, Some(saved));
    assert!(saved > 0);
}
