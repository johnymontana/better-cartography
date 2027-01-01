//! USGS 3DEP (#354) end to end against the #335 loopback fault server: a
//! search of The National Map answered from the committed `tnm/` fixtures,
//! then the selected 1 arc-second file served from the committed 16 × 16
//! `raster/dem-4269-1as.tif` (EPSG:4269, 1″ cells, nodata -999999) at its
//! download path. The Tetons benchmark runs on the fetched window
//! `testdata/downloads/tetons/tetons-n44w111.tif` and is skipped (and
//! passes) when it is absent. No public network.

use std::sync::{Arc, OnceLock};

use carto_catalog::{Provider, Stage, UsgsProvider, usgs_rebased};
use carto_testkit::catalog::fixtures::read;
use carto_testkit::catalog::server::{Fault, FaultServer, Resource};

use super::*;
use crate::tnm::tests::{NARROW, json, route, serve_pages, session_at, tnm_body};
use crate::{AreaKind, Bbox, ElevationProductQuery, JobState, PlanRequest, TerrainReplacementSpec};

const DATASET: &str = "usgs.3dep-1as";
/// Where the selected n41w100 file (the newer version) is served.
const NEWER: &str =
    "/StagedProducts/Elevation/1/TIFF/historical/n41w100/USGS_1_n41w100_20240101.tif";
/// The older version of the same cell.
const OLDER: &str =
    "/StagedProducts/Elevation/1/TIFF/historical/n41w100/USGS_1_n41w100_20200101.tif";
const ETAG: &str = "\"3dep-fixture\"";
const ATTRIBUTION: &str = "U.S. Geological Survey, 3D Elevation Program";

fn dem() -> Vec<u8> {
    read("raster/dem-4269-1as.tif")
}

/// The fixture with its last cell changed: the same size, other bytes.
fn dem_changed() -> Vec<u8> {
    let mut bytes = dem();
    let n = bytes.len();
    bytes[n - 4..].copy_from_slice(&1234.5f32.to_le_bytes());
    bytes
}

/// A server answering the 1 arc-second search over [`NARROW`] (both pages)
/// and serving the fixture as the newer n41w100 file.
fn server() -> FaultServer {
    let server = FaultServer::start();
    serve_pages(
        &server,
        "3dep-1as",
        NARROW,
        &[
            tnm_body(&server, "products-1as-page-1.json"),
            tnm_body(&server, "products-1as-page-2.json"),
        ],
    );
    server.set_resource(NEWER, Resource::new(dem(), ETAG, "image/tiff"));
    server
}

/// A session over [`NARROW`] whose search has stored its selection.
fn searched(server: &FaultServer) -> Session {
    let mut s = session_at(server, NARROW);
    let found = s
        .catalog_query_elevation_products(ElevationProductQuery {
            project_id: None,
            utm_zone: None,
            dataset_id: DATASET.into(),
            area: AreaKind::MapExtent,
            accept: Vec::new(),
        })
        .unwrap();
    assert!(found.stored, "{:?}", found.conflicts);
    s.take_change_events();
    s
}

fn plan_named(s: &Session, dataset: &str, name: Option<&str>) -> AcquisitionPlan {
    s.catalog_plan(PlanRequest {
        area_rule: Default::default(),
        dataset_id: dataset.into(),
        area: AreaKind::MapExtent,
        clip: true,
        layer_name: name.map(str::to_owned),
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    })
    .unwrap()
}

fn plan(s: &Session) -> AcquisitionPlan {
    plan_named(s, DATASET, None)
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

fn add(s: &mut Session, plan: AcquisitionPlan) -> AcquisitionOutcome {
    s.run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap()
}

/// A USGS plan before any search is blocked with the remedy, and one whose
/// area left the searched one says to search again; nothing is sent.
#[test]
fn usgs_plan_without_selection_is_blocked_with_remedy() {
    let server = server();
    let s = session_at(&server, NARROW);
    let blocked = plan(&s);
    assert!(!blocked.acquirable);
    assert_eq!(
        blocked.blockers,
        [Blocker::AreaUnsupported {
            reason: "search The National Map for this area first \
                     (catalog.elevation_products.query)"
                .into()
        }]
    );
    assert_eq!(blocked.estimates.download_bytes.value, None);
    assert!(blocked.estimates.all_explained());
    assert!(server.requests().is_empty());
    // Searched, then the view moved beyond the searched area.
    let mut s = searched(&server);
    s.set_view_extent(Bbox::new(-99.9, 40.4, -99.8, 40.45))
        .unwrap();
    let moved = plan(&s);
    assert!(!moved.acquirable);
    let reason = moved.blockers[0].reason();
    assert!(
        reason.contains("the area changed since the search on ")
            && reason.ends_with("; search again"),
        "{reason}"
    );
    // A stale plan is refused before any request.
    let requests = server.requests().len();
    let error = s
        .begin_acquisition(moved, JobRequest::default(), Default::default())
        .err()
        .unwrap();
    assert!(error.to_string().starts_with("the plan cannot be acquired"));
    assert_eq!(server.requests().len(), requests);
}

/// After a search the plan names its release and estimates from TNM's
/// sizeInBytes: the bytes, one file, one HEAD plus one ranged GET per
/// 256 KiB; disk and features stay unknown with reasons.
#[test]
fn usgs_plan_estimates_from_size_in_bytes() {
    let server = server();
    let s = searched(&server);
    let plan = plan(&s);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let size = dem().len() as u64;
    assert_eq!(plan.estimates.download_bytes.value, Some(size));
    assert_eq!(plan.estimates.tiles.as_ref().unwrap().value, Some(1));
    assert_eq!(plan.estimates.requests.value, Some(2));
    assert_eq!(plan.estimates.disk_bytes.value, None);
    assert!(plan.estimates.all_explained());
    assert!(plan.release.id.starts_with("tnm-"));
    assert_eq!(plan.release.date.as_deref(), Some("2024-01-02"));
    assert_eq!(
        plan.requested_detail.as_deref(),
        Some("30 m (1 arc-second)")
    );
    assert_eq!(plan.licence.status, carto_catalog::LicenceStatus::Known);
    assert_eq!(plan.credential, CredentialRef::None);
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
    // Planning sent nothing beyond the search's two pages.
    assert_eq!(server.requests().len(), 2);
}

/// A 1/3 arc-second selection whose listed sizes exceed the 256 MiB cap is
/// blocked with the cap and the remedy, before any request.
#[test]
fn usgs_13as_over_cap_is_blocked() {
    let area = [-100.5, 40.2, -99.5, 40.8];
    let server = FaultServer::start();
    serve_pages(
        &server,
        "3dep-13as",
        area,
        &[tnm_body(&server, "products-mixed.json")],
    );
    let mut s = session_at(&server, area);
    let found = s
        .catalog_query_elevation_products(ElevationProductQuery {
            project_id: None,
            utm_zone: None,
            dataset_id: "usgs.3dep-13as".into(),
            area: AreaKind::MapExtent,
            accept: Vec::new(),
        })
        .unwrap();
    assert_eq!(found.candidates.len(), 1);
    assert_eq!(found.candidates[0].size_bytes, Some(415_445_573));
    assert!(found.stored);
    let requests = server.requests().len();
    let plan = plan_named(&s, "usgs.3dep-13as", None);
    assert!(!plan.acquirable);
    assert_eq!(
        plan.blockers[0].reason(),
        "area unsupported: the selected files total 415445573 bytes, above the 256 MiB download \
         limit; choose 1 arc-second (usgs.3dep-1as) or a smaller area; windowed reads are not in \
         this build"
    );
    assert_eq!(plan.estimates.download_bytes.value, Some(415_445_573));
    assert_eq!(server.requests().len(), requests);
}

/// #354's acceptance on the committed fixture: one terrain layer with its
/// source snapshot (sourceIds, URL, dates, sha256, delivered detail and the
/// selection rule), one Undo step, Redo, and saved and reopened with the
/// server gone.
#[test]
fn usgs_add_is_one_undo_step_with_snapshot() {
    let server = server();
    let mut s = searched(&server);
    let staging = tempfile::tempdir().unwrap();
    let before = s.project_json().unwrap();
    let plan = plan(&s);
    let outcome = s
        .run_acquisition(
            plan.clone(),
            JobRequest::default(),
            staging_options(staging.path()),
        )
        .unwrap()
        .into_new()
        .unwrap();
    let log = server.requests_for(NEWER);
    assert_eq!(log.iter().filter(|r| r.method == "HEAD").count(), 1);
    assert_eq!(log.len(), 2, "one HEAD and one ranged GET");
    assert_eq!(log[1].headers["if-match"], ETAG);
    assert!(
        server.requests_for(OLDER).is_empty(),
        "the older version is never read"
    );

    let snapshot = &outcome.snapshot;
    assert_eq!(snapshot.dataset_id, DATASET);
    assert_eq!(snapshot.provider_id, "usgs");
    assert_eq!(snapshot.plan_id, plan.plan_id);
    assert_eq!(snapshot.release, plan.release);
    assert_eq!(
        snapshot.requested_detail.as_deref(),
        Some("30 m (1 arc-second)")
    );
    assert_eq!(
        snapshot.delivered_detail.as_deref(),
        Some("1 arc-second source cells (≈30 m); native cells kept, not resampled")
    );
    assert_eq!(snapshot.completeness, Completeness::Complete);
    assert_eq!(
        snapshot.transformations,
        [
            "cropped each 1° tile to the area plus 2 source cells",
            "selected the newest publication per 1° cell (1 older versions listed, not used)"
        ]
    );
    assert_eq!(snapshot.resolved_assets.len(), 1);
    let asset = &snapshot.resolved_assets[0];
    assert_eq!(asset.location, server.url(NEWER));
    assert_eq!(asset.bytes, Some(dem().len() as u64));
    assert_eq!(
        asset.sha256.as_deref(),
        Some(crate::catalog_service::sha256_hex(&dem()).as_str())
    );
    assert_eq!(asset.etag.as_deref(), Some(ETAG));
    assert!(asset.last_modified.is_some());
    assert!(asset.bbox.is_some());
    let item = asset.item.as_ref().unwrap();
    assert_eq!(item.id, "fx1as0000000000000000002");
    assert_eq!(item.published.as_deref(), Some("2024-01-02"));
    assert_eq!(
        item.updated.as_deref(),
        Some("2024-02-01T10:00:00.000-07:00")
    );
    assert!(
        item.metadata_url
            .as_deref()
            .unwrap()
            .ends_with("/catalog/item/fx1as0000000000000000002")
    );
    assert_eq!(snapshot.attribution_text().as_deref(), Some(ATTRIBUTION));
    assert_eq!(snapshot.credential, CredentialRef::None);
    let result = last_job(&s).result.unwrap();
    assert_eq!(result["snapshot"], serde_json::to_value(snapshot).unwrap());
    assert_eq!(result["duplicate_ids"], serde_json::json!([]));

    assert_eq!(outcome.layer.name, "USGS 3DEP 1 arc-second");
    assert_eq!(outcome.layer.kind, "terrain");
    let source = s.layer_source(&outcome.layer.id).unwrap().unwrap();
    assert_eq!(source.snapshot, *snapshot);
    let document = s.terrain_document(&outcome.layer.id).unwrap();
    assert_eq!(document.sources.len(), 1);
    assert!(matches!(
        document.sources[0].location,
        carto_core::terrain::TerrainLocation::Managed { .. }
    ));
    // Processed in NAD83 / UTM 14N: no datum shift from NAD83 lon/lat.
    assert_eq!(
        document.processing.as_ref().unwrap().grid.crs,
        carto_core::Crs::Epsg { code: 26914 }
    );
    assert_eq!(s.undo_label(), Some("Add “USGS 3DEP 1 arc-second”"));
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
    let package = dir.path().join("3dep.bcarto");
    s.save_package(&package).unwrap();
    drop(server);
    let reopened = Session::open_package(&package).unwrap();
    let layers = reopened.list_layers();
    assert_eq!(layers.len(), 1);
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

/// An area over the fixture that reaches west past n41w100's listed edge
/// (-100.00166…) into n41w101, a cell The National Map does not list (the
/// `products-coastal.json` answer, as at a coast or the border).
const COASTAL: [f64; 4] = [-100.003, 40.4965, -99.996, 40.4995];

/// A gap in TNM's coverage is shown before Add (a non-blocking
/// `coverage_gap` naming the cell, the release note and the plan's tile
/// estimate), and the add is kept as one Undo step whose snapshot is
/// Partial, names the empty cell and records it as a transformation.
#[test]
fn usgs_coverage_gap_is_partial_and_named() {
    let server = FaultServer::start();
    serve_pages(
        &server,
        "3dep-1as",
        COASTAL,
        &[tnm_body(&server, "products-coastal.json")],
    );
    const ONLY: &str =
        "/StagedProducts/Elevation/1/TIFF/historical/n41w100/USGS_1_n41w100_20240101.tif";
    server.set_resource(ONLY, Resource::new(dem(), ETAG, "image/tiff"));
    let mut s = session_at(&server, COASTAL);
    let found = s
        .catalog_query_elevation_products(ElevationProductQuery {
            project_id: None,
            utm_zone: None,
            dataset_id: DATASET.into(),
            area: AreaKind::MapExtent,
            accept: Vec::new(),
        })
        .unwrap();
    let gap_text =
        "no 3DEP file listed for 1° cell n41w101 (The National Map lists none; left empty)";
    let gap = found
        .conflicts
        .iter()
        .find(|c| c.code == "coverage_gap")
        .expect("a coverage_gap conflict");
    assert!(!gap.blocking);
    assert!(gap.reason.starts_with(gap_text), "{}", gap.reason);
    assert!(found.stored, "a gap does not block: {:?}", found.conflicts);
    let note = found
        .selection
        .as_ref()
        .unwrap()
        .release
        .note
        .clone()
        .unwrap();
    assert!(note.ends_with(gap_text), "{note}");

    let plan = plan(&s);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let tiles = plan.estimates.tiles.as_ref().unwrap();
    assert_eq!(tiles.value, Some(1));
    assert!(
        tiles.reason.as_deref().unwrap().ends_with(gap_text),
        "{:?}",
        tiles.reason
    );

    let outcome = add(&mut s, plan.clone());
    let snapshot = &outcome.snapshot;
    assert_eq!(
        snapshot.completeness,
        Completeness::Partial {
            missing: gap_text.into()
        }
    );
    assert_eq!(
        snapshot.transformations,
        [
            "cropped each 1° tile to the area plus 2 source cells".to_string(),
            format!(
                "no tile in release {} for n41w101 (The National Map lists no 3DEP file there; \
                 left empty)",
                plan.release.id
            ),
            "selected the newest publication per 1° cell (0 older versions listed, not used)"
                .to_string(),
        ]
    );
    assert_eq!(snapshot.resolved_assets.len(), 1);
    let result = last_job(&s).result.unwrap();
    assert_eq!(result["snapshot"]["completeness"]["kind"], "partial");
    assert_eq!(
        s.layer_source(&outcome.layer.id)
            .unwrap()
            .unwrap()
            .snapshot
            .completeness,
        snapshot.completeness
    );
    assert_eq!(s.list_layers().len(), 1);
    assert_eq!(s.undo_label(), Some("Add “USGS 3DEP 1 arc-second”"));
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
}

/// Cancel on entering each of the six stages: nothing is committed or left
/// staged, and that stage's requests are not sent.
#[test]
fn usgs_cancel_at_each_stage_commits_nothing() {
    let server = server();
    let mut s = searched(&server);
    let staging = tempfile::tempdir().unwrap();
    let stages = plan(&s).stages;
    assert_eq!(stages.len(), 6);
    for stage in stages {
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let requests = server.requests_for(NEWER).len();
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
        let sent = server.requests_for(NEWER).len() - requests;
        let expected = match stage {
            Stage::ResolveRelease | Stage::ListTiles => 0,
            Stage::Download => 1,
            _ => 2,
        };
        assert_eq!(sent, expected, "{stage:?}");
    }
    assert!(s.list_layers().is_empty());
}

/// A transfer cut short publishes nothing and leaves nothing staged.
#[test]
fn usgs_interrupted_download_publishes_nothing() {
    let server = server();
    let mut s = searched(&server);
    server.script(
        NEWER,
        vec![Fault::Truncate {
            resource: Resource::new(dem(), ETAG, "image/tiff"),
            after_bytes: 100,
        }],
    );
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
    assert!(matches!(error, SessionError::Acquisition(_)), "{error}");
    assert_eq!(last_job(&s).state, JobState::Failed);
    assert_eq!(s.project_json().unwrap(), before);
    assert!(s.list_layers().is_empty());
    assert_eq!(staged(staging.path()), 0);
}

/// A HEAD whose length is not the listed sizeInBytes is `changed`, before
/// any body is read.
#[test]
fn usgs_head_size_differs_is_changed() {
    let server = server();
    let mut s = searched(&server);
    server.set_resource(
        NEWER,
        Resource::new(read("raster/dem-nodata.tif"), ETAG, "image/tiff"),
    );
    let error = s
        .run_acquisition(plan(&s), JobRequest::default(), Default::default())
        .err()
        .unwrap();
    assert!(
        matches!(
            &error,
            SessionError::Acquisition(AcquisitionFailure::Changed { location })
                if location == &server.url(NEWER)
        ),
        "{error}"
    );
    assert!(
        server
            .requests_for(NEWER)
            .iter()
            .all(|r| r.method == "HEAD")
    );
    assert!(s.list_layers().is_empty());
}

/// The selection with the newer file's listed size set to `size`.
fn searched_with_size(server: &FaultServer, size: usize) -> Session {
    let mut page: serde_json::Value =
        serde_json::from_slice(&tnm_body(server, "products-1as-page-1.json")).unwrap();
    page["items"][0]["sizeInBytes"] = size.into();
    server.set_resource(
        &route(server, "3dep-1as", NARROW, 0),
        json(serde_json::to_vec(&page).unwrap()),
    );
    searched(server)
}

/// A delivered file in another CRS (the EPSG:4326 fixture) or with another
/// pixel size fails Verify naming why; nothing is reinterpreted or added.
#[test]
fn usgs_verify_refuses_wrong_crs_or_pixel() {
    let server = server();
    let wrong_crs = read("raster/dem-nodata.tif");
    let mut s = searched_with_size(&server, wrong_crs.len());
    server.set_resource(NEWER, Resource::new(wrong_crs, ETAG, "image/tiff"));
    let error = s
        .run_acquisition(plan(&s), JobRequest::default(), Default::default())
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::Verify { .. })
        ),
        "{error}"
    );
    assert!(
        error.to_string().contains("is in EPSG:4326, not EPSG:4269"),
        "{error}"
    );
    assert!(s.list_layers().is_empty());

    // EPSG:4269 at 0.001° cells: not 1 arc-second.
    let dir = tempfile::tempdir().unwrap();
    let coarse = dir.path().join("coarse.tif");
    {
        use gdal::DriverManager;
        use gdal::raster::Buffer;
        use gdal::spatial_ref::SpatialRef;
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<f32, _>(&coarse, 4, 4, 1)
            .unwrap();
        ds.set_spatial_ref(&SpatialRef::from_epsg(4269).unwrap())
            .unwrap();
        ds.set_geo_transform(&[-100.0, 0.001, 0.0, 40.5, 0.0, -0.001])
            .unwrap();
        let mut band = ds.rasterband(1).unwrap();
        band.set_no_data_value(Some(-999_999.0)).unwrap();
        band.write(
            (0, 0),
            (4, 4),
            &mut Buffer::new((4, 4), vec![1500.0f32; 16]),
        )
        .unwrap();
    }
    let bytes = std::fs::read(&coarse).unwrap();
    let mut s = searched_with_size(&server, bytes.len());
    server.set_resource(NEWER, Resource::new(bytes, ETAG, "image/tiff"));
    let error = s
        .run_acquisition(plan(&s), JobRequest::default(), Default::default())
        .err()
        .unwrap();
    assert!(error.to_string().contains("pixel is 1.000e-3°"), "{error}");
    assert!(s.list_layers().is_empty());
}

/// Refresh is not this issue's: a newer publication is added as a new
/// layer with its own snapshot, then replaces the older layer's DEM through
/// `terrain.source.set` with `from_layer_id`. The layer then carries the
/// newer sourceIds and SHA-256 as one Undo step; Undo restores the older
/// record exactly; the newer layer's record is never rewritten.
#[test]
fn usgs_newer_selection_replaces_dem_via_terrain_source_set() {
    let server = server();
    // The 2020 publication alone first.
    let mut page: serde_json::Value =
        serde_json::from_slice(&tnm_body(&server, "products-1as-page-1.json")).unwrap();
    let older_item = page["items"][1].clone();
    page["items"] = serde_json::json!([older_item]);
    page["total"] = 1.into();
    server.set_resource(
        &route(&server, "3dep-1as", NARROW, 0),
        json(serde_json::to_vec(&page).unwrap()),
    );
    server.set_resource(OLDER, Resource::new(dem(), "\"older\"", "image/tiff"));
    server.set_resource(NEWER, Resource::new(dem_changed(), ETAG, "image/tiff"));
    let mut s = searched(&server);
    let p = plan_named(&s, DATASET, Some("DEM"));
    let old = add(&mut s, p);
    let old_snapshot = old.snapshot.clone();
    assert_eq!(
        old_snapshot.resolved_assets[0].item.as_ref().unwrap().id,
        "fx1as0000000000000000001"
    );

    // Searched again: both publications are listed; the newer is selected
    // and added as a new layer.
    serve_pages(
        &server,
        "3dep-1as",
        NARROW,
        &[
            tnm_body(&server, "products-1as-page-1.json"),
            tnm_body(&server, "products-1as-page-2.json"),
        ],
    );
    s.catalog_query_elevation_products(ElevationProductQuery {
        project_id: None,
        utm_zone: None,
        dataset_id: DATASET.into(),
        area: AreaKind::MapExtent,
        accept: Vec::new(),
    })
    .unwrap();
    let p = plan_named(&s, DATASET, Some("DEM 2024"));
    let new = add(&mut s, p);
    let new_snapshot = new.snapshot.clone();
    assert_ne!(new_snapshot.release.id, old_snapshot.release.id);
    let (old_asset, new_asset) = (
        &old_snapshot.resolved_assets[0],
        &new_snapshot.resolved_assets[0],
    );
    assert_ne!(old_asset.sha256, new_asset.sha256);
    assert_eq!(
        new_asset.item.as_ref().unwrap().id,
        "fx1as0000000000000000002"
    );

    // The older layer takes the newer DEM and its record.
    let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
    s.run_terrain_source_replacement(
        &old.layer.id,
        TerrainReplacementSpec {
            from_layer_id: Some(new.layer.id.clone()),
            // 1″ of latitude is 30.84 m, a little coarser than the 30 m
            // grid: #318 reports it and the user accepts it by code.
            accept: vec![crate::TerrainConflictCode::ResolutionCoarser],
            ..TerrainReplacementSpec::default()
        },
        control,
        JobRequest::default(),
    )
    .unwrap()
    .into_new()
    .unwrap();
    let replaced = s.layer_source(&old.layer.id).unwrap().unwrap();
    assert_eq!(replaced.snapshot, new_snapshot);
    assert_eq!(
        s.terrain_document(&old.layer.id).unwrap().sources[0].revision,
        s.terrain_document(&new.layer.id).unwrap().sources[0].revision
    );
    assert_eq!(
        s.layer_source(&new.layer.id).unwrap().unwrap().snapshot,
        new_snapshot
    );
    s.undo().unwrap();
    assert_eq!(
        s.layer_source(&old.layer.id).unwrap().unwrap().snapshot,
        old_snapshot
    );
}

/// The fetched Tetons window, or `None` (with a note) when absent.
fn tetons_window() -> Option<Vec<u8>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/downloads/tetons/tetons-n44w111.tif");
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            eprintln!(
                "skipped: {} is absent (testdata/fetch.sh --tetons)",
                path.display()
            );
            None
        }
    }
}

/// The committed window's identity (testdata/tetons/sources.json).
const WINDOW_SHA256: &str = "9183eb1f6939633ed425e91941e9cb2aa5f9f58ce5bcf915ba15bb45a8ae171f";
const WINDOW_BYTES: u64 = 12_971_409;
const TETONS_ROUTE: &str =
    "/StagedProducts/Elevation/1/TIFF/historical/n44w111/USGS_1_n44w111_20250122.tif";

/// The value of the band-1 cell whose centre is (lon, lat) in `path`.
fn height_at(path: &std::path::Path, lon: f64, lat: f64) -> f64 {
    let ds = gdal::Dataset::open(path).unwrap();
    let gt = ds.geo_transform().unwrap();
    let col = ((lon - gt[0]) / gt[1]).floor() as isize;
    let row = ((lat - gt[3]) / gt[5]).floor() as isize;
    let band = ds.rasterband(1).unwrap();
    let cell = band
        .read_as::<f32>((col, row), (1, 1), (1, 1), None)
        .unwrap();
    f64::from(cell.data()[0])
}

/// The pinned Tetons benchmark (`usgs.3dep-1as-tetons`, release 20250122)
/// imports the fixture pack's window as a terrain layer without a search:
/// three known heights, read at source-pixel centres of the managed copy,
/// are exact; the unit is metres, the horizontal CRS EPSG:4269 is detected
/// (not assumed), processing is NAD83 / UTM 12N, and the only assumptions
/// are the descriptor's vertical unit and vertical reference.
#[test]
fn usgs_tetons_benchmark_known_points_and_units() {
    let Some(bytes) = tetons_window() else { return };
    assert_eq!(bytes.len() as u64, WINDOW_BYTES);
    let server = FaultServer::start();
    server.set_resource(
        TETONS_ROUTE,
        Resource::new(bytes, "\"5756e4befa4d0505d999285aa309ef33\"", "image/tiff"),
    );
    // The bundled benchmark, rebased onto the server and onto the window's
    // size and digest (the window stands in for the 51 MB tile).
    let mut descriptors: Vec<DatasetDescriptor> = usgs_rebased(&server.base_url())
        .unwrap()
        .descriptors()
        .to_vec();
    for d in &mut descriptors {
        for a in &mut d.pinned_assets {
            a.bytes = Some(WINDOW_BYTES);
            a.sha256 = Some(WINDOW_SHA256.into());
        }
    }
    let mut s = Session::new("Tetons");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(-111.0, 43.45, -110.5, 43.95))
        .unwrap();
    s.replace_catalog_provider(Box::new(UsgsProvider::new(descriptors)))
        .unwrap();
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: "usgs.3dep-1as-tetons".into(),
            area: AreaKind::Place {
                name: "Tetons".into(),
                provider: "manual".into(),
                bounds: carto_catalog::GeographicBounds {
                    west: -111.0,
                    south: 43.45,
                    east: -110.5,
                    north: 43.95,
                },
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
    assert_eq!(plan.release.id, "20250122");
    assert_eq!(plan.estimates.download_bytes.value, Some(WINDOW_BYTES));
    let outcome = add(&mut s, plan);
    let snapshot = &outcome.snapshot;
    let asset = &snapshot.resolved_assets[0];
    assert_eq!(asset.sha256.as_deref(), Some(WINDOW_SHA256));
    assert_eq!(asset.item.as_ref().unwrap().id, "679aed9dd34ea8c18376f2da");
    assert_eq!(snapshot.release.date.as_deref(), Some("2025-01-23"));
    assert_eq!(
        snapshot.transformations,
        ["cropped each 1° tile to the area plus 2 source cells"]
    );

    let document = s.terrain_document(&outcome.layer.id).unwrap();
    assert_eq!(
        document.processing.as_ref().unwrap().grid.crs,
        carto_core::Crs::Epsg { code: 26912 }
    );
    let source = &document.sources[0];
    assert_eq!(
        source.band.vertical_unit,
        carto_core::terrain::VerticalUnit::Metres
    );
    let crs = source.horizontal_crs.as_ref().unwrap().to_auth_string();
    assert!(crs.contains("ID[\"EPSG\",4269]"), "{crs}");
    let mut assumed: Vec<(&str, &str)> = source
        .provenance
        .assumptions
        .iter()
        .map(|a| (a.field.as_str(), a.value.as_str()))
        .collect();
    assumed.sort();
    assert_eq!(
        assumed,
        [
            ("vertical_reference", "NAVD88"),
            ("vertical_unit", "Metres")
        ]
    );
    let reference = source
        .provenance
        .assumptions
        .iter()
        .find(|a| a.field == "vertical_reference")
        .unwrap();
    assert!(
        reference.reason.contains("usgs.3dep-1as-tetons"),
        "{:?}",
        source.provenance.assumptions
    );

    // Known points at source-pixel centres of the managed copy: window
    // pixels (900, 900), (100, 1700) and (1700, 100), measured with
    // gdallocationinfo on 2026-10-22.
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("tetons.bcarto");
    s.save_package(&package).unwrap();
    drop(server);
    let reopened = Session::open_package(&package).unwrap();
    let document = reopened.terrain_document(&outcome.layer.id).unwrap();
    // The content-addressed manifest and TIFF sort by hash. Either may
    // come first in managed_files; sample the declared elevation source.
    let carto_core::terrain::TerrainLocation::Managed { file } = &document.sources[0].location
    else {
        panic!("expected the Tetons elevation source to be package-managed");
    };
    assert!(document.managed_files.contains(file));
    let file = package.join(&file.path);
    for (lon, lat, height) in [
        (-110.749_861_111, 43.699_861_111, 2102.2410),
        (-110.972_083_333, 43.477_638_889, 2481.6414),
        (-110.527_638_889, 43.922_083_333, 2219.7263),
    ] {
        let got = height_at(&file, lon, lat);
        assert!(
            (got - height).abs() < 1e-3,
            "({lon}, {lat}): {got} m, expected {height} m"
        );
    }
}

/// Live smoke against The National Map and prd-tnm (opt-in:
/// `CARTO_LIVE_PROVIDERS=1 cargo test -p carto-session usgs_live_smoke_tetons
/// -- --ignored --nocapture`): searches 1 arc-second over the Tetons and
/// prints what it found, then adds the pinned benchmark over a small area
/// (reading the whole 51 MB tile) and checks its SHA-256. Never part of a
/// default run.
#[test]
#[ignore = "contacts the real provider; set CARTO_LIVE_PROVIDERS=1 and pass --ignored"]
fn usgs_live_smoke_tetons() {
    if std::env::var("CARTO_LIVE_PROVIDERS").as_deref() != Ok("1") {
        eprintln!("skipped: set CARTO_LIVE_PROVIDERS=1 to contact The National Map");
        return;
    }
    let mut s = Session::new("Tetons live");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(-111.0, 43.45, -110.5, 43.95))
        .unwrap();
    let found = s
        .catalog_query_elevation_products(ElevationProductQuery {
            project_id: None,
            utm_zone: None,
            dataset_id: DATASET.into(),
            area: AreaKind::MapExtent,
            accept: Vec::new(),
        })
        .unwrap();
    eprintln!("live: {} total {}", found.request_url, found.total);
    for c in &found.candidates {
        eprintln!(
            "live: {} {:?} {:?} {:?} {:?} selected {} superseded_by {:?}",
            c.source_id,
            c.title,
            c.publication_date,
            c.last_updated,
            c.size_bytes,
            c.selected,
            c.superseded_by
        );
    }
    let n44w111 = found
        .candidates
        .iter()
        .find(|c| c.selected && c.cell.as_deref() == Some("n44w111"))
        .expect("n44w111 selected");
    assert!(n44w111.publication_date.as_deref() >= Some("2025-01-23"));
    // The pinned benchmark over a small area.
    s.set_view_extent(Bbox::new(-110.80, 43.70, -110.75, 43.75))
        .unwrap();
    let p = plan_named(&s, "usgs.3dep-1as-tetons", None);
    let outcome = add(&mut s, p);
    let asset = &outcome.snapshot.resolved_assets[0];
    eprintln!(
        "live: {} {:?} etag {:?} last-modified {:?} sha256 {:?}",
        asset.location, asset.bytes, asset.etag, asset.last_modified, asset.sha256
    );
    assert_eq!(asset.bytes, Some(51_403_376));
    assert_eq!(
        asset.sha256.as_deref(),
        Some("ec3e6b490cdd5035af94952a0d6b4415c42b15da6a85ebeae75edaeb51c9afe5")
    );
}

mod project {
    use super::*;
    use carto_testkit::catalog::usgs_project as fx;

    fn query(s: &mut Session, project: Option<&str>) -> carto_catalog::ElevationProductSearch {
        s.catalog_query_elevation_products(ElevationProductQuery {
            dataset_id: fx::DATASET.into(),
            area: AreaKind::MapExtent,
            accept: Vec::new(),
            project_id: project.map(str::to_owned),
            utm_zone: project.map(|_| 13),
        })
        .unwrap()
    }

    fn prepared(
        server: &FaultServer,
        area: [f64; 4],
        reversed: bool,
    ) -> (Session, AcquisitionPlan) {
        fx::serve(
            server,
            &route(server, "3dep-1m", area, 0),
            reversed,
            area == fx::SEAM,
        );
        let mut s = session_at(server, area);
        let found = query(&mut s, Some(fx::PROJECT));
        assert!(found.stored, "{:?} {:?}", found.conflicts, found.surveys);
        let n = server.requests().len();
        let plan = plan_named(&s, fx::DATASET, None);
        assert_eq!(n, server.requests().len());
        assert!(plan.acquirable, "{:?}", plan.blockers);
        assert_eq!(
            plan.transfer.as_ref().unwrap().unit,
            carto_catalog::TransferUnit::CogWindow
        );
        (s, plan)
    }

    #[test]
    fn boulder_requires_an_explicit_project_and_keeps_the_exact_choice() {
        let server = FaultServer::start();
        let api = route(&server, "3dep-1m", fx::NEAR, 0);
        fx::serve(&server, &api, false, false);
        let mut s = session_at(&server, fx::NEAR);
        let options = query(&mut s, None);
        assert!(!options.stored);
        assert_eq!(
            options.coarser_alternative.as_deref(),
            Some("usgs.3dep-13as")
        );
        assert_eq!(options.surveys.len(), 2);
        assert_eq!(options.candidates[0].size_bytes, Some(10_425_274));
        assert_eq!(options.candidates[1].size_bytes, Some(284_525_886));
        assert!(
            options
                .surveys
                .iter()
                .all(|c| c.vertical_reference == "NAVD88"
                    && c.uncovered.is_empty()
                    && c.blocker.is_none()),
            "{:?}",
            options.surveys
        );
        assert!(query(&mut s, Some(fx::OTHER)).stored);
        // The whole-file size is not the reviewed transfer.
        assert!(plan_named(&s, fx::DATASET, None).acquirable);
        assert!(!query(&mut s, Some("nonexistent")).stored);
        assert!(!plan_named(&s, fx::DATASET, None).acquirable);
        let first = query(&mut s, Some(fx::PROJECT)).selection.unwrap();
        fx::serve(&server, &api, true, false);
        let selected = query(&mut s, Some(fx::PROJECT)).selection.unwrap();
        assert_eq!(first, selected);
        assert_eq!(selected.assets.len(), 1);
        assert_eq!(
            selected.assets[0].item.as_ref().unwrap().id,
            "69c20ed7b66b01d6ebf33c9a"
        );
        assert!(server.requests().iter().all(|r| !r.route.ends_with(".tif")));
        let plan = plan_named(&s, fx::DATASET, None);
        let path = fx::route(443, fx::PROJECT, false);
        server.set_resource(&path, fx::tile(443));
        let dir = tempfile::tempdir().unwrap();
        s.set_job_journal_directory(Some(dir.path().join("jobs")));
        let delivered = s
            .run_acquisition(plan, Default::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap();
        assert!(
            server
                .requests_for(&fx::route(443, fx::OTHER, false))
                .is_empty()
        );
        let requests = server.requests_for(&path);
        assert!(requests.len() >= 2);
        assert!(
            requests
                .iter()
                .skip(1)
                .all(|r| r.headers.contains_key("range")
                    && r.headers["if-match"] == "\"survey-443\"")
        );
        let status = s
            .catalog_transfer_status(&delivered.snapshot.plan_id)
            .unwrap();
        let receipt = status
            .delivery
            .expect("the near window has no missing cells");
        assert_eq!(receipt.layer_id, delivered.layer.id);
        assert_eq!(receipt.job_id, delivered.job_id.to_string());
        let package = dir.path().join("Boulder.bcarto");
        s.save_package(&package).unwrap();
        drop(server);
        let reopened = Session::open_package(&package).unwrap();
        let id = &delivered.layer.id;
        let snapshot = reopened.layer_source(id).unwrap().unwrap().snapshot;
        assert_eq!(snapshot, delivered.snapshot);
        let tile = snapshot.resolved_assets[0]
            .item
            .as_ref()
            .unwrap()
            .survey
            .as_ref()
            .unwrap();
        assert_eq!(tile.footprint.project_id, fx::PROJECT);
        assert_eq!(tile.acquired_from, "2023-07-26");
        assert_eq!(tile.acquired_through, "2023-10-30");
        let grid = reopened
            .terrain_document(id)
            .unwrap()
            .processing
            .unwrap()
            .grid;
        assert_eq!(grid.crs, carto_core::Crs::Epsg { code: 26913 });
        assert_eq!(grid.resolution_m, 1.);
        assert_eq!(grid.origin, [470752., 4427268.]);
        assert_eq!((grid.width, grid.height), (140, 140));
        let cells = native_cells(&reopened, id, &[443]);
        assert_eq!(cells.len(), 140 * 140);
        reopened
            .validate_local_terrain_input(id, &TerrainReadControl::new(16 << 20).unwrap())
            .unwrap();
    }

    fn native_cells(s: &Session, id: &str, tiles: &[i32]) -> Vec<f32> {
        let doc = s.terrain_document(id).unwrap();
        let control = TerrainReadControl::new(64 << 20).unwrap();
        let store = s
            .terrain_assets
            .materialize(&doc.managed_files, &control)
            .unwrap();
        let file = doc
            .managed_files
            .iter()
            .find(|f| f.path.ends_with(".tif"))
            .unwrap();
        let raster = gdal::Dataset::open(store.root().unwrap().path().join(&file.path)).unwrap();
        let gt = raster.geo_transform().unwrap();
        let size = raster.raster_size();
        let band = raster.rasterband(1).unwrap();
        assert_eq!(band.no_data_value(), Some(-999999.0));
        assert_eq!(band.unit(), "metre");
        let (_, v) = band
            .read_as::<f32>((0, 0), size, size, None)
            .unwrap()
            .into_shape_and_vec();
        // Compare every output cell (including the halo) with the native
        // owner's direct GDAL read, independent of the VSI and mosaic code.
        let mut rows = 0;
        for &y in tiles {
            let full = gdal::Dataset::open(fx::fixture(&format!("x47y{y}.tif"))).unwrap();
            let band = full.rasterband(1).unwrap();
            let mut compared = 0;
            for row in 0..size.1 {
                let n = gt[3] as i32 - row as i32;
                if n <= (y - 1) * 10_000 || n > y * 10_000 {
                    continue;
                }
                let offset = (gt[0] as isize - 469994, (y * 10_000 + 6 - n) as isize);
                let expected = band
                    .read_as::<f32>(offset, (size.0, 1), (size.0, 1), None)
                    .unwrap();
                assert_eq!(&v[row * size.0..(row + 1) * size.0], expected.data());
                compared += 1;
            }
            assert!(compared > 6);
            rows += compared;
        }
        assert_eq!(rows, size.1);
        v
    }

    fn mosaic(s: &Session, id: &str) -> Vec<f32> {
        let v = native_cells(s, id, &[443, 444]);
        assert!(v.windows(2).any(|a| a == [0., -999999.]));
        v
    }

    #[test]
    fn boulder_interrupt_resumes_verified_blocks_with_identical_seam_and_halo() {
        let server = FaultServer::start();
        let (mut s, p) = prepared(&server, fx::SEAM, true);
        let dir = tempfile::tempdir().unwrap();
        s.set_job_journal_directory(Some(dir.path().join("jobs")));
        let a = fx::route(443, fx::PROJECT, false);
        let b = fx::route(444, fx::PROJECT, false);
        server.set_resource(&a, fx::tile(443));
        // HEAD peeks at a script without advancing it. Interrupt the next
        // tile after all ranges of the first tile have been checkpointed.
        server.script(&b, vec![Fault::Reset]);
        assert!(
            s.run_acquisition(p.clone(), Default::default(), Default::default())
                .is_err()
        );
        let paused = s.catalog_transfer_status(&p.plan_id).unwrap();
        assert!(paused.can_resume && paused.delivery.is_none());
        assert!(s.list_layers().is_empty());
        let prior = paused.attempt.unwrap();
        assert!(prior.usage.checkpoint_bytes > 0);
        server.set_resource(&b, fx::tile(444));
        let before = server.requests_for(&a).len();
        let outcome = s
            .resume_acquisition(p.clone(), &prior.job_id, Default::default())
            .unwrap();
        let done = s.catalog_transfer_status(&p.plan_id).unwrap();
        let attempt = done.attempt.unwrap();
        assert_eq!(attempt.usage.reused_bytes, prior.usage.checkpoint_bytes);
        assert_eq!(attempt.state, carto_catalog::TransferState::Committed);
        assert_eq!(attempt.job_id, outcome.job_id.to_string());
        // The seam fixture intentionally puts one NoData pixel beside a
        // valid zero. A committed partial layer can be inspected, but cannot
        // satisfy a complete-delivery role (#1143).
        assert_eq!(
            outcome.snapshot.completeness,
            Completeness::Partial {
                missing: format!("1 NoData cell in {}", fx::PROJECT),
            }
        );
        assert!(done.delivery.is_none() && !done.can_resume);
        let source = s.layer_source(&outcome.layer.id).unwrap().unwrap();
        assert_eq!(source.snapshot, outcome.snapshot);
        assert!(
            server.requests_for(&a)[before..]
                .iter()
                .all(|r| r.method == "HEAD")
        );
        let resumed = mosaic(&s, &outcome.layer.id);
        let (mut clean, plan) = prepared(&server, fx::SEAM, false);
        let layer = clean
            .run_acquisition(plan, Default::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap()
            .layer;
        assert_eq!(resumed, mosaic(&clean, &layer.id));
    }

    #[test]
    fn boulder_refuses_vertical_conflicts_gaps_and_ignored_ranges() {
        let server = FaultServer::start();
        let (mut s, p) = prepared(&server, fx::SEAM, false);
        let conflict = query(&mut s, Some(fx::OTHER));
        assert!(!conflict.stored);
        assert!(conflict.conflicts[0].reason.contains("x47y444"));
        let xml = fx::route(444, fx::PROJECT, true);
        let bad = fx::metadata(444, fx::PROJECT).replace("NAVD88", "NGVD29");
        server.set_resource(
            &xml,
            Resource::new(bad.into_bytes(), ETAG, "application/xml"),
        );
        assert!(!query(&mut s, Some(fx::PROJECT)).stored);
        assert!(
            s.run_acquisition(p, Default::default(), Default::default())
                .is_err()
        );
        let (mut s, p) = prepared(&server, fx::NEAR, false);
        let a = fx::route(443, fx::PROJECT, false);
        server.script(
            &a,
            // The HEAD exposes the normal size and validator. The very
            // first GET must ignore Range, even for a single-block COG.
            vec![Fault::Truncate {
                resource: fx::tile(443),
                after_bytes: 4096,
            }],
        );
        let mut options = AcquisitionOptions::default();
        options.limits.max_download_bytes = 1024 * 1024;
        let err = s
            .run_acquisition(p, Default::default(), options)
            .err()
            .expect("a server ignoring a range must stop before reading the body");
        assert!(err.to_string().contains("ignored"), "{err}");
        assert_eq!(server.requests_for(&a).len(), 2);
        assert!(s.list_layers().is_empty());
    }

    #[test]
    fn boulder_no_usable_pixels_never_substitutes_a_neighbouring_project() {
        let server = FaultServer::start();
        let area = [-105.302, 40.003, -105.301, 40.004];
        let (mut s, p) = prepared(&server, area, false);
        server.set_resource(&fx::route(443, fx::PROJECT, false), fx::tile(443));
        let err = s
            .run_acquisition(p, Default::default(), Default::default())
            .err()
            .expect("synthetic tile is empty at this site");
        assert!(err.to_string().contains("no usable cells"), "{err}");
        assert!(
            server
                .requests_for(&fx::route(443, fx::OTHER, false))
                .is_empty()
        );
        assert!(s.list_layers().is_empty());
    }
}

mod seamless {
    use super::*;
    use carto_catalog::{S1mKind, S1mTile};
    use carto_testkit::catalog::usgs_seamless as fx;

    fn query(s: &mut Session) -> carto_catalog::ElevationProductSearch {
        s.catalog_query_elevation_products(ElevationProductQuery {
            dataset_id: fx::DATASET.into(),
            area: AreaKind::MapExtent,
            accept: vec![],
            project_id: None,
            utm_zone: None,
        })
        .unwrap()
    }

    fn serve(server: &FaultServer, evidence: bool) -> (Session, String) {
        let path = route(server, "3dep-s1m", fx::AREA, 0);
        fx::serve(server, &path, evidence);
        (session_at(server, fx::AREA), path)
    }

    #[test]
    fn s1m_listed_length_is_only_an_estimate_and_coverage_does_not_substitute_a_survey() {
        let server = FaultServer::start();
        let (mut s, path) = serve(&server, true);
        let p = plan_named(&s, fx::DATASET, None);
        assert!(!p.acquirable && server.requests().is_empty());
        let body = fx::json(&server, "products.json").replace("1048564", "447032905");
        server.set_resource(
            &path,
            Resource::new(body.into_bytes(), "\"listing\"", "application/json"),
        );
        let first = fx::route(fx::TILES[0], "tif");
        server.script(
            &first,
            vec![Fault::Status {
                code: 206,
                body: vec![73],
                headers: vec![
                    ("Content-Range".into(), "bytes 0-0/447032917".into()),
                    ("ETag".into(), "\"verified-86\"".into()),
                ],
            }],
        );
        let search = query(&mut s);
        assert!(search.stored, "{:?}", search.conflicts);
        let selected = search.selection.unwrap();
        let file = &selected.assets[0];
        assert_eq!(file.bytes, Some(447032917));
        assert_eq!(file.etag.as_deref(), Some("\"verified-86\""));
        let record = file.item.as_ref().unwrap().seamless.as_ref().unwrap();
        assert_eq!(record.listed_bytes, 447032905);
        let count = server.requests().len();
        let plan = plan_named(&s, fx::DATASET, None);
        assert!(plan.acquirable && plan.estimates.download_bytes.value.is_none());
        assert_eq!(count, server.requests().len());
        server.set_resource(
            &path,
            Resource::new(
                br#"{"total":0,"errors":[],"items":[]}"#.to_vec(),
                "\"empty\"",
                "application/json",
            ),
        );
        let absent = query(&mut s);
        assert!(!absent.stored && absent.selection.is_none());
        assert!(absent.conflicts[0].reason.contains("usgs.3dep-1m"));
        assert!(!plan_named(&s, fx::DATASET, None).acquirable);
        assert!(s.list_layers().is_empty());
    }

    #[test]
    fn s1m_footprints_and_native_seam_survive_offline_reopen() {
        let server = FaultServer::start();
        let (mut s, _) = serve(&server, true);
        let search = query(&mut s);
        assert!(search.stored, "{:?}", search.conflicts);
        let plan = plan_named(&s, fx::DATASET, None);
        let result = add(&mut s, plan);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Florida.bcarto");
        s.save_package(&path).unwrap();
        drop(server);
        let mut opened = Session::open_package(&path).unwrap();
        let id = &result.layer.id;
        let snapshot = opened.layer_source(id).unwrap().unwrap().snapshot;
        assert_eq!(snapshot, result.snapshot);
        let tiles: Vec<&S1mTile> = snapshot
            .resolved_assets
            .iter()
            .filter_map(|a| a.item.as_ref()?.seamless.as_ref())
            .collect();
        assert_eq!(tiles.len(), 2);
        // The assistant needs this saved generation, not a fresh lookup
        // at the current view. No selection must never default to a layer.
        let _offline = carto_data::http::NetworkDenied::enter();
        let revision = opened.revision();
        let inspect = || {
            crate::InvokeRequest::new(
                "catalog.source.describe",
                serde_json::json!({"layer_id": id, "selected_s1m_only": true}),
            )
        };
        assert!(matches!(
            opened.invoke(inspect()),
            crate::Outcome::ValidationError { .. }
        ));
        opened
            .set_host_context(crate::HostContext {
                document_id: opened.document_id().to_string(),
                revision,
                selected_layer_ids: vec![id.clone()],
                selected_feature_ids: vec![],
                selected_label_ids: vec![],
                selected_art_ids: vec![],
                active_page_id: None,
                selected_text_range: None,
                view_extent: Bbox::new(-1., -1., 2., 2.),
                canvas_size: (800, 600),
            })
            .unwrap();
        let crate::Outcome::Success { result: saved, .. } = opened.invoke(inspect()) else {
            panic!("Expected an offline inspection of the reopened grid");
        };
        assert_eq!(saved["release_id"], snapshot.release.id);
        let lines = saved["seamless_evidence"].to_string();
        for label in [
            "EPSG:6350",
            "survey (lidar)",
            "backfill blend",
            "coarser backfill",
            "interpolated fill",
            "unknown",
            "example region",
        ] {
            assert!(lines.contains(label), "{lines}");
        }
        assert!(saved.to_string().len() <= 8192 && !saved.to_string().contains("http"));
        assert_eq!(opened.revision(), revision);
        let doc = opened.terrain_document(id).unwrap();
        let control = TerrainReadControl::new(64 << 20).unwrap();
        let store = opened
            .terrain_assets
            .materialize(&doc.managed_files, &control)
            .unwrap();
        let file = doc
            .managed_files
            .iter()
            .find(|f| f.path.ends_with(".tif"))
            .unwrap();
        let raster = gdal::Dataset::open(store.root().unwrap().path().join(&file.path)).unwrap();
        let gt = raster.geo_transform().unwrap();
        assert_eq!(raster.spatial_ref().unwrap().auth_code().unwrap(), 6350);
        assert_eq!([gt[1], gt[5]], [1., -1.]);
        for (x, expected) in [
            (1519995, S1mKind::Survey),
            (1519997, S1mKind::BackfillBlend),
            (1519999, S1mKind::Blend),
            (1520000, S1mKind::Backfill),
            (1520004, S1mKind::Interpolated),
            (1520007, S1mKind::Survey),
            (1520009, S1mKind::Unknown), // unsupported “non-lidar” record
            (1520011, S1mKind::Unknown), // no polygon
        ] {
            let y = 445000;
            let cell = tiles.iter().find_map(|t| t.cell(x, y)).unwrap();
            assert_eq!(cell.centre, [x as f64 + 0.5, y as f64 + 0.5]);
            assert_eq!(cell.kind, expected);
            if expected == S1mKind::BackfillBlend {
                assert_eq!(cell.secondary.as_deref(), Some("Example_coarse"));
            }
            if x == 1520009 {
                assert_eq!(cell.workunit.as_deref(), Some("Unsupported"));
            }
            let read = |ds: &gdal::Dataset| {
                let gt = ds.geo_transform().unwrap();
                let offset = (x as isize - gt[0] as isize, gt[3] as isize - y as isize - 1);
                assert_eq!(
                    gdal::GeoTransformEx::apply(&gt, offset.0 as f64 + 0.5, offset.1 as f64 + 0.5),
                    (cell.centre[0], cell.centre[1])
                );
                ds.rasterband(1)
                    .unwrap()
                    .read_as::<f32>(offset, (1, 1), (1, 1), None)
                    .unwrap()
                    .data()[0]
            };
            let original = gdal::Dataset::open(fx::path(&format!("{}.tif", cell.tile))).unwrap();
            assert_eq!(read(&raster), read(&original));
        }
    }

    #[test]
    fn s1m_missing_footprint_is_unknown_and_changed_validator_refuses_checkpoint() {
        let server = FaultServer::start();
        let (mut s, _) = serve(&server, false);
        let selection = query(&mut s).selection.unwrap();
        let tile = selection.assets[0]
            .item
            .as_ref()
            .unwrap()
            .seamless
            .as_ref()
            .unwrap();
        assert_eq!(tile.cell(1519995, 445000).unwrap().kind, S1mKind::Unknown);
        let p = plan_named(&s, fx::DATASET, None);
        let dir = tempfile::tempdir().unwrap();
        s.set_job_journal_directory(Some(dir.path().join("jobs")));
        let first = fx::route(fx::TILES[0], "tif");
        let last = fx::route(fx::TILES[1], "tif");
        server.script(&last, vec![Fault::Reset]);
        assert!(
            s.run_acquisition(p.clone(), Default::default(), Default::default())
                .is_err()
        );
        let prior = s.catalog_transfer_status(&p.plan_id).unwrap();
        assert!(prior.can_resume && prior.delivery.is_none());
        let mut changed = fx::file(fx::TILES[0]);
        changed.etag = Some("\"replacement\"".into());
        server.set_resource(&first, changed);
        let before = server.requests_for(&first).len();
        assert!(
            s.resume_acquisition(p, &prior.attempt.unwrap().job_id, Default::default())
                .is_err()
        );
        assert!(
            server.requests_for(&first)[before..]
                .iter()
                .all(|r| r.method == "HEAD")
        );
        assert!(s.list_layers().is_empty());
    }
}
