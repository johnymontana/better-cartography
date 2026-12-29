//! Prepare Offline (#359) against the #335 loopback fault server: the
//! fixture pack, Natural Earth, Copernicus and AWS Terrain Tiles acquired
//! first, then their source files pinned, saved, and the package reopened
//! with the server gone and its cache removed. No public network. The
//! Natural Earth cases are skipped (and pass) when `testdata/fetch.sh` has
//! not fetched the countries file; the Overture case when DuckDB's httpfs
//! is not installed.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use carto_catalog::{FIXTURE_ASSET_PATH, FIXTURE_KEYED_ASSET_PATH, Stage};
use carto_core::terrain::TerrainLocation;
use carto_core::{Layer, LayerKind, LayerSource, RasterSource, TileUrl, VectorSource};
use carto_testkit::catalog::fixtures;
use carto_testkit::catalog::server::{Fault, FaultServer, Resource};
use sha2::{Digest, Sha256};

use super::*;
use crate::offline::{OfflineGapCode, OfflineState, SourcePinning};
use crate::{AreaKind, Bbox, JobState, PlanRequest};

const FIXTURE_VIEW: [f64; 4] = [10.0, 50.0, 10.1, 50.08];

fn staging_options(dir: &Path) -> AcquisitionOptions {
    AcquisitionOptions {
        staging_dir: Some(dir.to_path_buf()),
        ..AcquisitionOptions::default()
    }
}

fn staged(dir: &Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn places() -> Vec<u8> {
    fixtures::read("vector/places-v1.geojson")
}

fn square(dir: &Path) -> std::path::PathBuf {
    let local = dir.join("square.geojson");
    std::fs::write(
        &local,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
        "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
    )
    .unwrap();
    local
}

/// Run `plan` and return the new layer's id.
fn acquire(s: &mut Session, plan: AcquisitionPlan, staging: &Path) -> String {
    s.run_acquisition(plan, JobRequest::default(), staging_options(staging))
        .unwrap()
        .into_new()
        .unwrap()
        .layer
        .id
}

fn plan(s: &Session, dataset: &str, view: [f64; 4], zoom: Option<u8>) -> AcquisitionPlan {
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: dataset.into(),
            area: AreaKind::CurrentView {
                extent: Bbox::new(view[0], view[1], view[2], view[3]),
            },
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    plan
}

/// A lon/lat map with a local square and the fixture pack's places added
/// from `server`; (session, dir, local layer, catalog layer).
fn fixture_session(server: &FaultServer) -> (Session, tempfile::TempDir, String, String) {
    server.set_resource(
        FIXTURE_ASSET_PATH,
        Resource::new(places(), "\"v1\"", "application/geo+json"),
    );
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("Offline");
    s.set_crs("EPSG:4326").unwrap();
    let local = s.import_vector(&square(dir.path()), None).unwrap().id;
    s.set_view_extent(Bbox::new(9.0, 49.0, 11.0, 51.0)).unwrap();
    s.set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    let staging = tempfile::tempdir().unwrap();
    let plan = plan(&s, "fixture.places", FIXTURE_VIEW, None);
    let added = acquire(&mut s, plan, staging.path());
    s.take_change_events();
    (s, dir, local, added)
}

fn prepare_layer(s: &mut Session, id: &str, staging: &Path) -> OfflineOutcome {
    s.run_offline_preparation(id, JobRequest::default(), staging_options(staging))
        .unwrap()
        .into_new()
        .unwrap()
}

fn last_job(s: &Session) -> crate::JobRecord {
    s.job_list()
        .into_iter()
        .rev()
        .find(|j| j.operation_id.as_deref() == Some(OFFLINE_OPERATION))
        .expect("an offline job")
}

fn readiness(s: &Session, id: &str) -> crate::offline::LayerOfflineReadiness {
    let report = s.offline_readiness(Some(id)).unwrap();
    assert_eq!(report.layers.len(), 1);
    report.layers.into_iter().next().unwrap()
}

/// The layer's snapshot, typed.
fn snapshot(s: &Session, id: &str) -> carto_catalog::SourceSnapshot {
    s.layer_source(id).unwrap().unwrap().snapshot
}

/// Replace layer `id`'s source record (test setup only, not an edit).
fn set_snapshot(s: &mut Session, id: &str, snapshot: &carto_catalog::SourceSnapshot) {
    let layer = s.existing_layer(id).unwrap();
    s.project.layer_mut(layer).unwrap().source = Some(LayerSource::Catalog {
        snapshot: serde_json::to_value(snapshot).unwrap(),
    });
}

/// Render the whole map: the PNG export for vectors, the map export path
/// for terrain (`render_png` refuses visible terrain).
fn renders(s: &Session, extent: Option<Bbox>) {
    if !s.has_terrain_layers() {
        assert!(!s.render_png(128, 64).unwrap().is_empty());
        return;
    }
    use crate::map_export::{
        ExportCommitState, MapExportControl, MapExportFormat, MapExportOptions,
    };
    let control = MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap());
    let options = MapExportOptions {
        size: crate::ExportSize::Pixels {
            width: 128,
            height: 64,
            dpi: 72.0,
        },
        extent,
        terrain_layer: None,
        format: MapExportFormat::Raster {
            format: crate::RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: false,
        },
    };
    let job = s
        .finish_map_export(
            s.capture_map_export(options, &control)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("offline.png");
    let result = job.run(&path, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    assert!(std::fs::metadata(&path).unwrap().len() > 0);
}

/// The acceptance, for one prepared layer: save, the server dropped, the
/// cache removed, reopen with no diagnostics, render, readiness offline
/// and pinned with the covered area, and every pinned file's hash.
fn reopen_offline(mut s: Session, server: FaultServer, id: &str, files: usize) {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("offline.bcarto");
    s.save_package(&package).unwrap();
    let covered = snapshot(&s, id).delivered_area;
    drop(s);
    drop(server);
    let cache = package.join(carto_core::package::CACHE_DIR);
    if cache.exists() {
        std::fs::remove_dir_all(&cache).unwrap();
    }
    let read = crate::PreparedPackageRead::open(&package).unwrap();
    assert!(read.diagnostics().is_empty(), "{:?}", read.diagnostics());
    let reopened = read.into_session().unwrap();
    // The delivered area, in the map CRS (lon/lat here).
    let extent = covered.map(|b| Bbox::new(b.west, b.south, b.east, b.north));
    renders(&reopened, extent);
    let layer = readiness(&reopened, id);
    assert_eq!(layer.state, OfflineState::Offline);
    assert_eq!(layer.covered_area, covered);
    assert!(covered.is_some());
    let SourcePinning::Pinned { files: n, bytes } = layer.source_pinning else {
        panic!("{:?}", layer.source_pinning)
    };
    assert_eq!(n as usize, files);
    let snapshot = snapshot(&reopened, id);
    let mut total = 0;
    for asset in &snapshot.resolved_assets {
        let copy = asset.pinned.as_ref().expect("pinned");
        let bytes = std::fs::read(package.join(&copy.path)).unwrap();
        assert_eq!(sha256(&bytes), copy.sha256, "{}", copy.path);
        assert_eq!(Some(&copy.sha256), asset.sha256.as_ref());
        assert_eq!(bytes.len() as u64, copy.bytes);
        assert!(copy.path.starts_with("assets/sources/"), "{}", copy.path);
        total += copy.bytes;
    }
    assert_eq!(bytes, total);
}

/// Every layer kind: a table, a catalog layer, XYZ raster, remote and local
/// PMTiles, managed, HTTPS and tiled terrain (#318's), inside a group.
#[test]
fn offline_readiness_classifies_every_layer_kind() {
    let server = FaultServer::start();
    let (mut s, dir, local, added) = fixture_session(&server);
    // A managed terrain document, from the committed Copernicus fixture.
    let terrain = {
        let route = "/Copernicus_DSM_COG_10_N50_00_E010_00_DEM/\
                     Copernicus_DSM_COG_10_N50_00_E010_00_DEM.tif";
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../testdata/catalog-fixtures/raster/dem-nodata.tif"),
        )
        .unwrap();
        server.set_resource(route, Resource::new(bytes, "\"dem\"", "image/tiff"));
        let mut t = Session::new("Terrain");
        t.set_crs("EPSG:4326").unwrap();
        t.set_view_extent(Bbox::new(10.02, 50.02, 10.06, 50.06))
            .unwrap();
        t.set_catalog_copernicus_base_url(Some(&server.base_url()))
            .unwrap();
        let plan = plan(&t, "copernicus.glo-30", [10.02, 50.02, 10.06, 50.06], None);
        let id = acquire(&mut t, plan, dir.path());
        t.terrain_document(&id).unwrap()
    };
    let requests = server.requests().len();
    let mut https = terrain.clone();
    https.sources[0].location = TerrainLocation::Https {
        url: "https://example.org/dem.tif".into(),
    };
    let mut tiles = terrain.clone();
    tiles.sources[0].location = TerrainLocation::TerrainTiles {
        template: "https://example.org/{z}/{x}/{y}.png".into(),
        encoding: carto_core::terrain::TerrainEncoding::Terrarium,
        min_zoom: 0,
        max_zoom: 12,
        tile_size: 256,
    };
    let xyz = Layer::raster(
        "Basemap",
        RasterSource::Xyz {
            url: "https://tiles.example.org/{z}/{x}/{y}.png".into(),
            min_zoom: 0,
            max_zoom: 19,
            tile_size: 256,
            subdomains: Vec::new(),
            attribution: None,
        },
        Default::default(),
    );
    let remote_pmtiles = Layer::vector(
        "Remote PMTiles",
        VectorSource::Tiles {
            url: TileUrl::Pmtiles("https://example.org/a.pmtiles".into()),
            source_layer: "roads".into(),
            min_zoom: 0,
            max_zoom: 14,
            attribution: None,
            table: "__tiles_remote".into(),
        },
        Default::default(),
    );
    let local_pmtiles = Layer::raster(
        "Local PMTiles",
        RasterSource::Pmtiles {
            path_or_url: "/tmp/local.pmtiles".into(),
            attribution: None,
        },
        Default::default(),
    );
    let managed = Layer::new(
        "Managed terrain",
        LayerKind::Terrain {
            document: terrain.clone(),
        },
    );
    let group = Layer::group(
        "Group",
        vec![
            xyz,
            remote_pmtiles,
            local_pmtiles,
            managed,
            Layer::new("HTTPS terrain", LayerKind::Terrain { document: https }),
            Layer::new("Tiled terrain", LayerKind::Terrain { document: tiles }),
        ],
    );
    let group_id = group.id.to_string();
    s.project.layers.push(group);

    let report = s.offline_readiness(None).unwrap();
    assert!(!report.ready);
    let by_name = |name: &str| {
        report
            .layers
            .iter()
            .find(|l| l.layer_name == name)
            .unwrap_or_else(|| panic!("{name}"))
    };
    assert_eq!(report.layers.len(), 8, "the group is listed by its layers");
    // A table and a catalog layer: offline.
    let square = by_name("square");
    assert_eq!(square.layer_id, local);
    assert_eq!(square.state, OfflineState::Offline);
    assert_eq!(square.source_pinning, SourcePinning::NotApplicable);
    assert_eq!(square.covered_area, None);
    let catalog = by_name("Fixture Places");
    assert_eq!(catalog.layer_id, added);
    assert_eq!(catalog.state, OfflineState::Offline);
    let snap = snapshot(&s, &added);
    assert_eq!(catalog.covered_area, snap.delivered_area);
    assert_eq!(catalog.requested_area.as_ref(), Some(&snap.requested_area));
    let SourcePinning::NotPinned {
        pinnable,
        bytes_estimate,
        gaps,
    } = &catalog.source_pinning
    else {
        panic!("{:?}", catalog.source_pinning)
    };
    assert_eq!(*pinnable, 1);
    assert_eq!(bytes_estimate.value, snap.resolved_assets[0].bytes);
    assert!(gaps.is_empty());
    // Tiles: need the network, owned by #272/#273, size unknown with why.
    for name in ["Basemap", "Remote PMTiles"] {
        let layer = by_name(name);
        let OfflineState::NeedsNetwork {
            reason,
            owner,
            bytes_estimate,
        } = &layer.state
        else {
            panic!("{name}: {:?}", layer.state)
        };
        assert!(reason.contains("visited tiles"), "{reason}");
        assert_eq!(owner.as_deref(), Some("#272/#273"));
        assert_eq!(bytes_estimate.value, None);
        assert!(bytes_estimate.reason.is_some());
        assert_eq!(layer.covered_area, None);
    }
    let local_pm = by_name("Local PMTiles");
    assert!(matches!(local_pm.state, OfflineState::Unknown { .. }));
    assert_eq!(local_pm.covered_area, None);
    assert_eq!(local_pm.tile_source.as_deref(), Some("PMTiles"));
    assert_eq!(by_name("Basemap").tile_source.as_deref(), Some("XYZ"));
    assert_eq!(
        by_name("Remote PMTiles").tile_source.as_deref(),
        Some("PMTiles")
    );
    assert_eq!(local_pm.linked_files, ["/tmp/local.pmtiles"]);
    // Terrain: managed is offline with its grid's lon/lat envelope; remote
    // is #318's.
    let managed = by_name("Managed terrain");
    assert_eq!(managed.kind, "terrain");
    assert_eq!(managed.state, OfflineState::Offline);
    let covered = managed.covered_area.expect("the grid's envelope");
    assert!(
        covered.west < 10.03 && covered.east > 10.05 && covered.south < 50.03,
        "{covered:?}"
    );
    for name in ["HTTPS terrain", "Tiled terrain"] {
        let layer = by_name(name);
        let OfflineState::NeedsNetwork { owner, .. } = &layer.state else {
            panic!("{name}: {:?}", layer.state)
        };
        assert_eq!(owner.as_deref(), Some("#318"));
    }
    // One group: its layers.
    assert_eq!(
        s.offline_readiness(Some(&group_id)).unwrap().layers.len(),
        6
    );
    // The report is JSON with the contract's tags.
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(
        json["layers"][1]["state"],
        serde_json::json!({"state": "offline"})
    );
    assert_eq!(json["layers"][1]["source_pinning"]["state"], "not_pinned");
    assert_eq!(json["layers"][2]["state"]["state"], "needs_network");
    assert!(
        server.requests().len() == requests,
        "an inspection sent a request"
    );
}

/// The acceptance on loopback: Natural Earth's pinned file is pinned in one
/// Undo step; Undo removes it from the record and Redo restores it.
#[test]
fn prepare_offline_pins_natural_earth_as_one_undo_step() {
    let Some((s, server, id)) = natural_earth() else {
        return;
    };
    let mut s = s;
    let staging = tempfile::tempdir().unwrap();
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let requests = server.requests().len();
    let outcome = prepare_layer(&mut s, &id, staging.path());
    assert_eq!(outcome.pinned.len(), 1);
    let pinned = &outcome.pinned[0];
    assert_eq!(pinned.sha256, NE_SHA256);
    assert_eq!(pinned.bytes, NE_BYTES);
    assert_eq!(pinned.path, format!("assets/sources/{NE_SHA256}.geojson"));
    assert_eq!(pinned.location, server.url(NE_ROUTE));
    assert_eq!(outcome.already_pinned, 0);
    assert!(outcome.gaps.is_empty());
    assert_eq!(outcome.covered_area, snapshot(&s, &id).delivered_area);
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(
        s.undo_label(),
        Some("Prepare “Admin 0 Countries (1:110m)” Offline")
    );
    assert_eq!(staged(staging.path()), 0);
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(
        record.label,
        "Preparing “Admin 0 Countries (1:110m)” offline"
    );
    assert_eq!(
        record.result.unwrap(),
        serde_json::to_value(&outcome).unwrap()
    );
    // One HEAD, then the file in ranges.
    let log: Vec<_> = server.requests_for(NE_ROUTE)[requests..].to_vec();
    assert_eq!(log[0].method, "HEAD");
    assert!(log[1..].iter().all(|r| r.method == "GET"));
    assert_eq!(
        snapshot(&s, &id).resolved_assets[0].pinned,
        Some(carto_catalog::PinnedCopy {
            path: pinned.path.clone(),
            sha256: NE_SHA256.into(),
            bytes: NE_BYTES,
        })
    );
    assert!(matches!(
        readiness(&s, &id).source_pinning,
        SourcePinning::Pinned { files: 1, .. }
    ));
    s.undo().unwrap();
    assert_eq!(
        crate::revision::content(&serde_json::from_str(&before).unwrap()),
        crate::revision::content(s.project())
    );
    assert_eq!(snapshot(&s, &id).resolved_assets[0].pinned, None);
    assert!(matches!(
        readiness(&s, &id).source_pinning,
        SourcePinning::NotPinned { pinnable: 1, .. }
    ));
    s.redo().unwrap();
    assert!(matches!(
        readiness(&s, &id).source_pinning,
        SourcePinning::Pinned { files: 1, .. }
    ));
}

const NE_ROUTE: &str = "/ne_110m_admin_0_countries.geojson";
const NE_BYTES: u64 = 838_726;
const NE_SHA256: &str = "6866c877d39cba9c357620878839b336d569f8c662d3cfab4cb1dbe2d39c977f";

/// A world map with Natural Earth's 1:110m countries added from loopback,
/// or `None` when the file is not fetched.
fn natural_earth() -> Option<(Session, FaultServer, String)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!(
            "skipped: {} is absent (run testdata/fetch.sh)",
            path.display()
        );
        return None;
    };
    let server = FaultServer::start();
    server.set_resource(
        NE_ROUTE,
        Resource::new(bytes, "\"ne\"", "application/geo+json"),
    );
    let mut s = Session::new("Natural Earth");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(-180.0, -90.0, 180.0, 90.0))
        .unwrap();
    s.set_catalog_natural_earth_base_url(Some(&server.base_url()))
        .unwrap();
    let staging = tempfile::tempdir().unwrap();
    let plan = plan(
        &s,
        "natural-earth.ne_110m_admin_0_countries",
        [-10.0, 40.0, 20.0, 55.0],
        None,
    );
    let id = acquire(&mut s, plan, staging.path());
    Some((s, server, id))
}

/// The acceptance: after Prepare Offline, a network-denied reopen (the
/// server dropped, the package's cache removed) renders each layer and
/// states its covered area, for a vector source (Natural Earth) and both
/// terrain providers (Copernicus, AWS Terrain Tiles).
#[test]
fn network_denied_reopen_renders_prepared_layers() {
    let staging = tempfile::tempdir().unwrap();
    if let Some((mut s, server, id)) = natural_earth() {
        prepare_layer(&mut s, &id, staging.path());
        reopen_offline(s, server, &id, 1);
    }
    // Copernicus GLO-30 on the committed 8 × 8 fixture tile.
    {
        let server = FaultServer::start();
        let route = "/Copernicus_DSM_COG_10_N50_00_E010_00_DEM/\
                     Copernicus_DSM_COG_10_N50_00_E010_00_DEM.tif";
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../testdata/catalog-fixtures/raster/dem-nodata.tif"),
        )
        .unwrap();
        server.set_resource(route, Resource::new(bytes, "\"dem\"", "image/tiff"));
        let mut s = Session::new("Copernicus");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.02, 50.02, 10.06, 50.06))
            .unwrap();
        s.set_catalog_copernicus_base_url(Some(&server.base_url()))
            .unwrap();
        let plan = plan(&s, "copernicus.glo-30", [10.02, 50.02, 10.06, 50.06], None);
        let id = acquire(&mut s, plan, staging.path());
        let outcome = prepare_layer(&mut s, &id, staging.path());
        assert_eq!(outcome.pinned.len(), 1);
        assert!(outcome.pinned[0].path.ends_with(".tif"));
        reopen_offline(s, server, &id, 1);
    }
    // AWS Terrain Tiles: four 16-pixel z2 tiles.
    {
        let server = FaultServer::start();
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            server.set_resource(
                &format!("/2/{x}/{y}.png"),
                Resource::new(
                    fixtures::read(&format!("tiles/terrarium/2/{x}/{y}.png")),
                    &format!("\"t-2-{x}-{y}\""),
                    "image/png",
                ),
            );
        }
        let mut s = Session::new("Terrain Tiles");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-180.0, -85.0, 180.0, 85.0))
            .unwrap();
        s.set_catalog_terrain_tiles(Some(&server.base_url()), Some(16))
            .unwrap();
        let plan = plan(&s, "aws.terrain-tiles", [-170.0, 5.0, -10.0, 80.0], Some(2));
        let id = acquire(&mut s, plan, staging.path());
        let outcome = prepare_layer(&mut s, &id, staging.path());
        assert_eq!(outcome.pinned.len(), 4);
        assert!(outcome.pinned.iter().all(|p| p.path.ends_with(".png")));
        reopen_offline(s, server, &id, 4);
    }
    assert_eq!(staged(staging.path()), 0);
}

/// A changed file, a 404 and a size over the cap each fail the job and
/// publish nothing; the cap refuses before any body is read.
#[test]
fn prepare_offline_changed_digest_404_and_size_cap_publish_nothing() {
    let server = FaultServer::start();
    let (mut s, _dir, _, added) = fixture_session(&server);
    let staging = tempfile::tempdir().unwrap();
    let check = |s: &mut Session, options: AcquisitionOptions, code: &str| {
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let error = s
            .run_offline_preparation(&added, JobRequest::default(), options)
            .err()
            .expect("refused");
        let SessionError::Acquisition(failure) = &error else {
            panic!("{code}: {error}")
        };
        assert_eq!(failure.code(), code, "{error}");
        let record = last_job(s);
        assert_eq!(record.state, JobState::Failed, "{code}");
        assert!(record.diagnostic.is_some());
        assert_eq!(s.project_json().unwrap(), before, "{code}");
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty());
        assert_eq!(staged(staging.path()), 0, "{code}");
        assert!(matches!(
            readiness(s, &added).source_pinning,
            SourcePinning::NotPinned { pinnable: 1, .. }
        ));
    };
    // The same size, one byte different: not the acquired file.
    let mut changed = places();
    let last = changed.len() - 2;
    changed[last] ^= 0x20;
    server.set_resource(
        FIXTURE_ASSET_PATH,
        Resource::new(changed, "\"v1-changed\"", "application/geo+json"),
    );
    check(&mut s, staging_options(staging.path()), "verify");
    // Gone.
    server.remove(FIXTURE_ASSET_PATH);
    check(&mut s, staging_options(staging.path()), "transport");
    // Over the cap: the HEAD's length refuses it; no GET is sent.
    server.set_resource(
        FIXTURE_ASSET_PATH,
        Resource::new(places(), "\"v1\"", "application/geo+json"),
    );
    let requests = server.requests_for(FIXTURE_ASSET_PATH).len();
    let mut options = staging_options(staging.path());
    options.limits.max_download_bytes = 100;
    check(&mut s, options, "size_cap");
    let sent = &server.requests_for(FIXTURE_ASSET_PATH)[requests..];
    assert!(sent.iter().all(|r| r.method == "HEAD"), "{sent:?}");
    // And then it works.
    let outcome = prepare_layer(&mut s, &added, staging.path());
    assert_eq!(outcome.pinned.len(), 1);
}

/// Overture's assets have no recorded digest (the DuckDB re-encoded
/// subset): they are `no_digest` gaps, never requested, and the layer
/// stays offline. Shown on the fixture layer with its digest removed, and
/// on a real Overture acquisition when httpfs is installed.
#[test]
fn overture_assets_report_no_digest_and_the_layer_stays_offline() {
    let check = |s: &mut Session, id: &str, server: &FaultServer| {
        let layer = readiness(s, id);
        assert_eq!(layer.state, OfflineState::Offline);
        let SourcePinning::NotPinned { pinnable, gaps, .. } = &layer.source_pinning else {
            panic!("{:?}", layer.source_pinning)
        };
        assert_eq!(*pinnable, 0);
        assert!(!gaps.is_empty());
        assert!(gaps.iter().all(|g| g.code == OfflineGapCode::NoDigest));
        let undo = s.undo_label().map(str::to_owned);
        let revision = s.revision();
        let requests = server.requests().len();
        let staging = tempfile::tempdir().unwrap();
        let outcome = prepare_layer(s, id, staging.path());
        assert!(outcome.pinned.is_empty());
        assert_eq!(outcome.gaps.len(), gaps.len());
        assert_eq!(last_job(s).state, JobState::Completed);
        assert_eq!(s.revision(), revision, "no commit");
        assert_eq!(s.undo_label().map(str::to_owned), undo, "no Undo step");
        assert_eq!(server.requests().len(), requests, "nothing requested");
    };
    let server = FaultServer::start();
    let (mut s, _dir, _, added) = fixture_session(&server);
    let mut snap = snapshot(&s, &added);
    snap.resolved_assets[0].sha256 = None;
    set_snapshot(&mut s, &added, &snap);
    check(&mut s, &added, &server);

    let httpfs =
        carto_data::provider_connection::for_test("overture", Arc::new(AtomicBool::new(false)))
            .is_some();
    if !httpfs {
        eprintln!("skipped the Overture acquisition: DuckDB httpfs is not installed");
        return;
    }
    let server = FaultServer::start();
    for n in 0..2u32 {
        let part = if n == 0 {
            "vector/overture/part-0.parquet"
        } else {
            "vector/overture/part-1.parquet"
        };
        server.set_resource(
            &format!("/{}", carto_catalog::overture_fixture_key(n)),
            Resource::new(
                fixtures::read(part),
                carto_catalog::overture_fixture_parts()[n as usize]
                    .etag
                    .as_deref()
                    .unwrap(),
                "application/vnd.apache.parquet",
            ),
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("Overture");
    s.set_crs("EPSG:4326").unwrap();
    s.import_vector(&square(dir.path()), None).unwrap();
    s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
        .unwrap();
    s.set_catalog_overture_base_url(Some(&server.base_url()))
        .unwrap();
    let plan = plan(&s, "overture.places", FIXTURE_VIEW, None);
    let id = acquire(&mut s, plan, dir.path());
    check(&mut s, &id, &server);
}

/// A source record naming a file on another host (a tampered project) is a
/// `host_not_allowed` gap: that host is sent nothing.
#[test]
fn foreign_host_location_is_never_requested() {
    let server = FaultServer::start();
    let other = FaultServer::start();
    other.set_resource(
        FIXTURE_ASSET_PATH,
        Resource::new(places(), "\"v1\"", "application/geo+json"),
    );
    let (mut s, _dir, _, added) = fixture_session(&server);
    let mut snap = snapshot(&s, &added);
    snap.resolved_assets[0].location = other.url(FIXTURE_ASSET_PATH);
    set_snapshot(&mut s, &added, &snap);
    let layer = readiness(&s, &added);
    let SourcePinning::NotPinned { pinnable, gaps, .. } = &layer.source_pinning else {
        panic!("{:?}", layer.source_pinning)
    };
    assert_eq!(*pinnable, 0);
    assert_eq!(gaps[0].code, OfflineGapCode::HostNotAllowed);
    let revision = s.revision();
    let staging = tempfile::tempdir().unwrap();
    let outcome = prepare_layer(&mut s, &added, staging.path());
    assert!(outcome.pinned.is_empty());
    assert_eq!(outcome.gaps[0].code, OfflineGapCode::HostNotAllowed);
    assert_eq!(
        outcome.gaps[0].location.as_deref(),
        Some(other.url(FIXTURE_ASSET_PATH).as_str())
    );
    assert!(other.requests_for(FIXTURE_ASSET_PATH).is_empty());
    assert!(other.requests().is_empty());
    assert_eq!(s.revision(), revision);
}

/// Cancel on entering each stage (and at the commit) commits nothing and
/// leaves nothing staged.
#[test]
fn cancel_at_each_offline_stage_commits_nothing() {
    let server = FaultServer::start();
    let (mut s, _dir, _, added) = fixture_session(&server);
    let staging = tempfile::tempdir().unwrap();
    let recorder = Arc::new(StageRecorder(std::sync::Mutex::new(Vec::new())));
    s.set_job_observer(Some(recorder.clone()));
    for stage in [
        Stage::ResolveRelease,
        Stage::Download,
        Stage::Verify,
        Stage::ClipWrite,
        Stage::AddLayer,
    ] {
        recorder.0.lock().unwrap().clear();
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
            .begin_offline_preparation(&added, JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(snapshot.job_id().to_string()).unwrap();
        let error = snapshot
            .prepare()
            .and_then(|prepared| s.commit_offline_preparation(prepared))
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
            Stage::ResolveRelease => 0,
            Stage::Download => 1,
            _ => 2,
        };
        assert_eq!(sent, expected, "{stage:?}");
    }
    // The job's stages, in order, when it runs to the end.
    recorder.0.lock().unwrap().clear();
    prepare_layer(&mut s, &added, staging.path());
    let mut stages = recorder.0.lock().unwrap().clone();
    stages.dedup();
    assert_eq!(stages, ["resolve_assets", "download", "verify", "pin"]);
}

struct StageRecorder(std::sync::Mutex<Vec<String>>);

impl crate::JobObserver for StageRecorder {
    fn job_event(&self, event: &crate::JobEvent) {
        if event.job.operation_id.as_deref() == Some(OFFLINE_OPERATION)
            && let Some(p) = &event.job.progress
        {
            self.0.lock().unwrap().push(p.stage.clone());
        }
    }
}

/// Save keeps the pinned files; Save As carries them to the copy; after
/// Undo a save leaves them out instead of copying them from the original.
#[test]
fn undo_then_save_omits_pinned_sources_and_save_as_keeps_them() {
    let server = FaultServer::start();
    let (mut s, _dir, _, added) = fixture_session(&server);
    let staging = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.bcarto");
    let b = dir.path().join("b.bcarto");
    s.save_package(&a).unwrap();
    let outcome = prepare_layer(&mut s, &added, staging.path());
    let path = outcome.pinned[0].path.clone();
    assert!(!a.join(&path).exists(), "not saved yet");
    s.save_package(&a).unwrap();
    assert!(a.join(&path).exists());
    s.save_package(&b).unwrap();
    assert!(b.join(&path).exists(), "Save As carries the pinned file");
    let bytes = std::fs::read(b.join(&path)).unwrap();
    assert_eq!(sha256(&bytes), outcome.pinned[0].sha256);
    s.undo().unwrap();
    s.save_package(&a).unwrap();
    assert!(!a.join(&path).exists(), "Undo released the pinned file");
    assert!(
        !a.join("assets/sources").exists()
            || std::fs::read_dir(a.join("assets/sources")).unwrap().count() == 0
    );
    // The copy saved before Undo still opens with it, without diagnostics.
    let read = crate::PreparedPackageRead::open(&b).unwrap();
    assert!(read.diagnostics().is_empty(), "{:?}", read.diagnostics());
    // A pinned file missing from a package is reported, not fatal: the
    // layer opens, saves and is offered for preparation again.
    std::fs::remove_file(b.join(&path)).unwrap();
    let read = crate::PreparedPackageRead::open(&b).unwrap();
    assert_eq!(read.diagnostics().len(), 1, "{:?}", read.diagnostics());
    let mut reopened = read.into_session().unwrap();
    // The catalog is the app's, not the document's: without the fixture
    // provider its host is unknown and nothing would be requested.
    reopened
        .set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    let layer = readiness(&reopened, &added);
    assert_eq!(layer.state, OfflineState::Offline);
    let SourcePinning::NotPinned { pinnable, gaps, .. } = &layer.source_pinning else {
        panic!("{:?}", layer.source_pinning)
    };
    assert_eq!(*pinnable, 1);
    assert_eq!(gaps[0].code, OfflineGapCode::MissingInPackage);
    reopened.save_package(&b).unwrap();
}

/// An edit to another layer (or to the prepared layer's name) while the
/// files download is kept: the commit checks the layer's source record,
/// not the document revision. A changed source record is refused.
#[test]
fn an_unrelated_edit_during_preparation_survives_the_commit() {
    let server = FaultServer::start();
    let (mut s, _dir, local, added) = fixture_session(&server);
    let staging = tempfile::tempdir().unwrap();
    let begin = |s: &Session| {
        s.begin_offline_preparation(
            &added,
            JobRequest::default(),
            staging_options(staging.path()),
        )
        .unwrap()
        .into_new()
        .unwrap()
        .prepare()
        .unwrap()
    };
    let prepared = begin(&s);
    let stale = begin(&s);
    s.rename_layer(&local, "Edited meanwhile").unwrap();
    s.rename_layer(&added, "Places").unwrap();
    let outcome = s.commit_offline_preparation(prepared).unwrap();
    assert_eq!(outcome.pinned.len(), 1);
    assert_eq!(s.layer(&local).unwrap().name, "Edited meanwhile");
    assert_eq!(s.undo_label(), Some("Prepare “Fixture Places” Offline"));
    // The second preparation began before the first was published.
    let revision = s.revision();
    let error = s.commit_offline_preparation(stale).unwrap_err();
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(problems[0].code, "stale");
    assert_eq!(last_job(&s).state, JobState::Failed);
    assert_eq!(s.revision(), revision);
    s.undo().unwrap();
    assert_eq!(s.layer(&local).unwrap().name, "Edited meanwhile");
    assert_eq!(s.layer(&added).unwrap().name, "Places");
    assert_eq!(snapshot(&s, &added).resolved_assets[0].pinned, None);
}

/// A keyed dataset whose profile was disconnected is refused before any
/// request, as an acquisition is (#338).
#[test]
fn an_unconnected_profile_refuses_preparation_before_any_request() {
    const SECRET: &str = "fixture-key-359-5d1e8a0c27";
    let server = FaultServer::start();
    server.register_secret(SECRET);
    server.script(
        FIXTURE_KEYED_ASSET_PATH,
        vec![Fault::RequireBearer {
            token: SECRET.into(),
            then: Box::new(Fault::Ok(Resource::new(
                places(),
                "\"v1\"",
                "application/geo+json",
            ))),
        }],
    );
    let store = Arc::new(crate::MemoryCredentialStore::default());
    store
        .set(
            crate::ConnectionProfile {
                profile_id: "fixture".into(),
                provider_profile: "fixture".into(),
            },
            crate::Secret::new(SECRET.into()).unwrap(),
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("Keyed");
    s.set_crs("EPSG:4326").unwrap();
    s.import_vector(&square(dir.path()), None).unwrap();
    s.set_catalog_fixture_base_url(Some(&server.base_url()))
        .unwrap();
    s.set_credential_store(Some(store.clone()));
    let plan = plan(
        &s,
        carto_catalog::FIXTURE_KEYED_DATASET_ID,
        FIXTURE_VIEW,
        None,
    );
    let id = acquire(&mut s, plan, dir.path());
    assert!(store.remove("fixture"));
    let requests = server.requests().len();
    let jobs = s.job_list().len();
    let error = s
        .begin_offline_preparation(&id, JobRequest::default(), AcquisitionOptions::default())
        .err()
        .expect("refused");
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::AuthRequired {
                reason: AuthReason::NotConnected,
                ..
            })
        ),
        "{error}"
    );
    assert_eq!(server.requests().len(), requests);
    assert_eq!(s.job_list().len(), jobs, "no job registered");
    assert!(!s.project_json().unwrap().contains(SECRET));
}
