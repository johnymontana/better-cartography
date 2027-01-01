//! WMS and WMTS imagery end to end (#348) against the #335 loopback fault
//! server and the committed `ogc-imagery/` fixtures. No public network.

use std::sync::{Arc, OnceLock};

use carto_catalog::{
    ImageryAxisOrder, OgcImageryPlan, OgcImageryRequest, OgcImageryStorageMode, ServiceKind, Stage,
};
use carto_core::Bbox;
use carto_testkit::catalog::fixtures::{read, service_document};
use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};

use super::ogc_imagery::{get_map_url, get_tile_url, wms_bbox};
use super::*;
use crate::catalog_imagery::imagery_capabilities_url;
use crate::catalog_imagery::tests::{SWISS, planned_session, request};
use crate::catalog_service::tests::route;
use crate::catalog_service::{ServiceFault, describe_imagery_with};
use crate::{JobState, ServiceDescription};

fn png(bytes: Vec<u8>) -> Resource {
    Resource::new(bytes, "\"img\"", "image/png")
}

fn xml(bytes: Vec<u8>) -> Resource {
    Resource::new(bytes, "\"caps\"", "application/xml")
}

/// A WMS on `server` at `/wms`, in `version`, described through it.
fn serve_wms(server: &FaultServer, version: &str) -> (String, ServiceDescription) {
    let base = server.url("/wms");
    let doc = service_document(
        &format!("ogc-imagery/wms-{version}-capabilities.xml"),
        &base,
    );
    let caps = imagery_capabilities_url(&base, ServiceKind::Wms, Some(version));
    server.set_resource(&route(&caps), xml(doc));
    let d = crate::describe_service(
        &caps,
        &AcquisitionLimits::default(),
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap();
    (base, d)
}

fn serve_wmts(server: &FaultServer) -> (String, ServiceDescription) {
    let base = server.url("/wmts");
    let doc = service_document("ogc-imagery/wmts-capabilities.xml", &base);
    let caps = imagery_capabilities_url(&base, ServiceKind::Wmts, None);
    server.set_resource(&route(&caps), xml(doc));
    let mut fetch = |url: &str, limit: usize| {
        carto_data::http::fetch_same_origin(
            &carto_data::http::HttpRequest {
                url,
                range: None,
                if_match: None,
                bearer: None,
                limit,
                timeout: std::time::Duration::from_secs(10),
            },
            &std::sync::atomic::AtomicBool::new(false),
        )
        .map_err(|e| SessionError::Other(e.to_string()))
    };
    let d =
        describe_imagery_with(&base, ServiceKind::Wmts, None, &utc_today(), &mut fetch).unwrap();
    (base, d)
}

/// Every GetMap chunk of `plan`, answered with `body`.
fn serve_chunks(server: &FaultServer, base: &str, plan: &OgcImageryPlan, body: &dyn Fn() -> Fault) {
    let max = plan_max(plan);
    let p = plan.pixel_size;
    for (x, y, w, h) in carto_catalog::wms_chunks(plan.width, plan.height, max.0, max.1) {
        let e = [
            plan.extent[0] + f64::from(x) * p,
            plan.extent[3] - f64::from(y + h) * p,
            plan.extent[0] + f64::from(x + w) * p,
            plan.extent[3] - f64::from(y) * p,
        ];
        server.script(&route(&get_map_url(base, plan, e, w, h)), vec![body()]);
    }
}

fn plan_max(plan: &OgcImageryPlan) -> (u32, u32) {
    if plan.version == "1.3.0" {
        (256, 256)
    } else {
        (2048, 2048)
    }
}

/// A map in `crs` viewing `extent`, with one local polygon layer.
fn lv95() -> Bbox {
    Bbox::new(2_600_000.0, 1_199_000.0, 2_602_000.0, 1_200_000.0)
}

fn run(s: &mut Session, plan: AcquisitionPlan) -> Result<AcquisitionOutcome, SessionError> {
    s.run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .map(|started| started.into_new().unwrap())
}

fn last_job(s: &Session) -> crate::JobRecord {
    s.job_list()
        .into_iter()
        .rev()
        .find(|j| j.operation_id.as_deref() == Some(ACQUISITION_OPERATION))
        .expect("an acquisition job")
}

fn fails(s: &mut Session, plan: AcquisitionPlan, needle: &str) -> AcquisitionFailure {
    let before = s.project_json().unwrap();
    let error = run(s, plan).expect_err("the acquisition fails");
    let record = last_job(s);
    assert_eq!(record.state, JobState::Failed, "{error}");
    let diagnostic = record.diagnostic.unwrap_or_default();
    assert!(
        diagnostic.contains(needle),
        "{needle:?} not in {diagnostic:?}"
    );
    assert_eq!(s.project_json().unwrap(), before);
    match error {
        SessionError::Acquisition(f) => f,
        other => panic!("{other}"),
    }
}

fn plan_with(s: &Session, id: &str, imagery: OgcImageryRequest) -> AcquisitionPlan {
    let plan = s.catalog_plan(request(id, Some(imagery))).unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    plan
}

// ---------------------------------------------------------------------------
// Axis order: one literal URL per rule.

fn wms_plan(version: &str, crs: &str, axis: ImageryAxisOrder) -> OgcImageryPlan {
    OgcImageryPlan {
        kind: ServiceKind::Wms,
        endpoint: "https://maps.example.org/wms".into(),
        version: version.into(),
        layer: "fx:relief".into(),
        style: String::new(),
        crs: carto_catalog::ImageryCrs {
            identifier: crs.into(),
            code: if crs == "CRS:84" {
                "OGC:CRS84".into()
            } else {
                crs.into()
            },
            axis_order: axis,
            unit: "metre".into(),
            metres_per_unit: 1.0,
            bbox: None,
        },
        format: "image/png".into(),
        transparent: true,
        time: None,
        elevation: None,
        requested_resolution: 1.0,
        tile_matrix_set: None,
        tile_matrix: None,
        pixel_size: 1.0,
        extent: [0.0; 4],
        width: 0,
        height: 0,
        requests: 0,
        storage: carto_catalog::OgcImageryStorage {
            mode: OgcImageryStorageMode::Materialize,
            basis: String::new(),
        },
        keep_partial: false,
        cache_key: String::new(),
    }
}

#[test]
fn wms_1_1_1_bbox_is_always_x_y() {
    // 1.1.1 sends SRS= and minx,miny,maxx,maxy, longitude first for
    // EPSG:4326 too.
    let p = wms_plan("1.1.1", "EPSG:4326", ImageryAxisOrder::NorthEast);
    assert_eq!(
        wms_bbox(
            "1.1.1",
            ImageryAxisOrder::NorthEast,
            [7.4, 46.9, 7.5, 46.95]
        ),
        "7.4,46.9,7.5,46.95"
    );
    assert_eq!(
        get_map_url(
            "https://maps.example.org/wms",
            &p,
            [7.4, 46.9, 7.5, 46.95],
            256,
            128
        ),
        "https://maps.example.org/wms?SERVICE=WMS&VERSION=1.1.1&REQUEST=GetMap&LAYERS=fx%3Arelief\
         &STYLES=&SRS=EPSG%3A4326&BBOX=7.4,46.9,7.5,46.95&WIDTH=256&HEIGHT=128&FORMAT=image%2Fpng\
         &TRANSPARENT=TRUE&EXCEPTIONS=application%2Fvnd.ogc.se_xml"
    );
}

#[test]
fn wms_1_3_0_epsg_4326_bbox_is_lat_lon() {
    // 1.3.0 sends CRS= and EPSG:4326 as minlat,minlon,maxlat,maxlon.
    let p = wms_plan("1.3.0", "EPSG:4326", ImageryAxisOrder::NorthEast);
    assert_eq!(
        get_map_url(
            "https://maps.example.org/wms",
            &p,
            [7.4, 46.9, 7.5, 46.95],
            256,
            128
        ),
        "https://maps.example.org/wms?SERVICE=WMS&VERSION=1.3.0&REQUEST=GetMap&LAYERS=fx%3Arelief\
         &STYLES=&CRS=EPSG%3A4326&BBOX=46.9,7.4,46.95,7.5&WIDTH=256&HEIGHT=128&FORMAT=image%2Fpng\
         &TRANSPARENT=TRUE&EXCEPTIONS=XML"
    );
}

#[test]
fn wms_1_3_0_crs84_bbox_is_lon_lat() {
    // CRS:84 is longitude first in 1.3.0.
    let mut p = wms_plan("1.3.0", "CRS:84", ImageryAxisOrder::EastNorth);
    p.time = Some("2026-01-01".into());
    p.elevation = Some("100".into());
    assert_eq!(
        get_map_url(
            "https://maps.example.org/wms",
            &p,
            [7.4, 46.9, 7.5, 46.95],
            256,
            128
        ),
        "https://maps.example.org/wms?SERVICE=WMS&VERSION=1.3.0&REQUEST=GetMap&LAYERS=fx%3Arelief\
         &STYLES=&CRS=CRS%3A84&BBOX=7.4,46.9,7.5,46.95&WIDTH=256&HEIGHT=128&FORMAT=image%2Fpng\
         &TRANSPARENT=TRUE&EXCEPTIONS=XML&TIME=2026-01-01&ELEVATION=100"
    );
}

#[test]
fn wms_1_3_0_projected_bbox_follows_crs_axes() {
    // EPSG:2056 is E,N; EPSG:31467 is N,E.
    let lv95 = wms_plan("1.3.0", "EPSG:2056", ImageryAxisOrder::EastNorth);
    assert!(
        get_map_url(
            "https://m.example/wms",
            &lv95,
            [2_600_000.0, 1_199_000.0, 2_601_000.0, 1_200_000.0],
            10,
            10
        )
        .contains("&CRS=EPSG%3A2056&BBOX=2600000,1199000,2601000,1200000&")
    );
    let gk = wms_plan("1.3.0", "EPSG:31467", ImageryAxisOrder::NorthEast);
    assert!(
        get_map_url(
            "https://m.example/wms",
            &gk,
            [3_400_000.0, 5_500_000.0, 3_401_000.0, 5_501_000.0],
            10,
            10
        )
        .contains("&CRS=EPSG%3A31467&BBOX=5500000,3400000,5501000,3401000&")
    );
    // The same CRS in 1.1.1 is x,y.
    assert_eq!(
        wms_bbox(
            "1.1.1",
            ImageryAxisOrder::NorthEast,
            [3_400_000.0, 5_500_000.0, 3_401_000.0, 5_501_000.0]
        ),
        "3400000,5500000,3401000,5501000"
    );
}

#[test]
fn wmts_tile_urls_fill_the_template_and_the_kvp() {
    let mut p = wms_plan("1.0.0", "EPSG:2056", ImageryAxisOrder::EastNorth);
    p.kind = ServiceKind::Wmts;
    p.style = "default".into();
    p.time = Some("2026-01-01".into());
    p.tile_matrix_set = Some("lv95".into());
    assert_eq!(
        get_tile_url(
            &p,
            Some("https://t.example/tile/{Style}/{Time}/{TileMatrixSet}/{TileMatrix}/{TileRow}/{TileCol}.png"),
            None,
            "24",
            5,
            7
        )
        .unwrap(),
        "https://t.example/tile/default/2026-01-01/lv95/24/5/7.png"
    );
    assert_eq!(
        get_tile_url(&p, None, Some("https://t.example/kvp"), "24", 5, 7).unwrap(),
        "https://t.example/kvp?SERVICE=WMTS&REQUEST=GetTile&VERSION=1.0.0&LAYER=fx%3Arelief&STYLE=default\
         &FORMAT=image%2Fpng&TILEMATRIXSET=lv95&TILEMATRIX=24&TILEROW=5&TILECOL=7&TIME=2026-01-01"
    );
    // A placeholder this build cannot fill is refused, not sent.
    assert!(
        get_tile_url(
            &p,
            Some("https://t.example/{Band}/{TileMatrix}.png"),
            None,
            "24",
            0,
            0
        )
        .is_none()
    );
}

// ---------------------------------------------------------------------------
// Jobs

#[test]
fn wms_getmap_is_tiled_to_max_size() {
    let server = FaultServer::start();
    let (base, d) = serve_wms(&server, "1.3.0");
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", false);
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(4.0),
            ..Default::default()
        },
    );
    let i = plan.ogc_imagery.clone().unwrap();
    assert_eq!((i.width, i.height), (500, 250));
    // 256 × 256 chunks: two across, one down.
    serve_chunks(&server, &base, &i, &|| {
        Fault::Ok(png(read("ogc-imagery/tile-256.png")))
    });
    // Chunks are 256 wide except the last (244) and 250 high: the tile
    // fixture is 256×256, so a size check would refuse it. Serve exact
    // sizes from a generated image instead.
    for (x, y, w, h) in carto_catalog::wms_chunks(500, 250, 256, 256) {
        let e = [
            i.extent[0] + f64::from(x) * 4.0,
            i.extent[3] - f64::from(y + h) * 4.0,
            i.extent[0] + f64::from(x + w) * 4.0,
            i.extent[3] - f64::from(y) * 4.0,
        ];
        server.set_resource(
            &route(&get_map_url(&base, &i, e, w, h)),
            png(solid_png(w, h, [0, 160, 0, 255])),
        );
    }
    let outcome = run(&mut s, plan).unwrap();
    let getmaps: Vec<String> = server
        .requests()
        .into_iter()
        .filter(|r| r.route.contains("REQUEST=GetMap"))
        .map(|r| r.route)
        .collect();
    assert_eq!(getmaps.len(), 2);
    assert!(
        getmaps
            .iter()
            .all(|r| r.contains("&WIDTH=") && r.contains("&EXCEPTIONS=XML"))
    );
    assert!(getmaps[0].contains("&WIDTH=256&HEIGHT=250"), "{getmaps:?}");
    assert!(getmaps[1].contains("&WIDTH=244&HEIGHT=250"), "{getmaps:?}");
    let delivery = outcome.snapshot.ogc_imagery.as_ref().unwrap();
    assert_eq!(delivery.request_count, 3);
    assert_eq!((delivery.width, delivery.height), (500, 250));
    assert!(
        outcome
            .snapshot
            .transformations
            .iter()
            .any(|t| t.contains("2 GetMap chunks"))
    );
}

/// A `w × h` PNG of one colour, through the png crate.
pub(crate) fn solid_png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let data: Vec<u8> = (0..w * h).flat_map(|_| rgba).collect();
        writer.write_image_data(&data).unwrap();
    }
    out
}

#[test]
fn fee_bearing_imagery_is_metadata_only_even_after_a_licence_review() {
    for (kind, storage) in [
        (ServiceKind::Wms, true),
        (ServiceKind::Wmts, true),
        (ServiceKind::Wmts, false),
    ] {
        let server = FaultServer::start();
        let (base, d) = match kind {
            ServiceKind::Wms => serve_wms(&server, "1.3.0"),
            _ => serve_wmts(&server),
        };
        let url = imagery_capabilities_url(&base, kind, Some(&d.version));
        let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", storage);
        let plan = match kind {
            ServiceKind::Wms => plan_with(
                &s,
                &id,
                OgcImageryRequest {
                    resolution: Some(8.0),
                    ..Default::default()
                },
            ),
            _ => wmts_lv95_plan(&s, &id, false),
        };
        let fixture = if kind == ServiceKind::Wms {
            "ogc-imagery/wms-1.3.0-capabilities.xml"
        } else {
            "ogc-imagery/wmts-capabilities.xml"
        };
        let document = String::from_utf8(service_document(fixture, &base))
            .unwrap()
            .replace("Fees>none", "Fees>Free for the first tile");
        server.set_resource(&route(&url), xml(document.into_bytes()));
        let before = server.requests().len();
        fails(&mut s, plan, "cannot authorize charges");
        let metadata = s.catalog_describe_service(&url).unwrap();
        assert!(metadata.datasets.is_empty());
        assert!(
            metadata
                .unsupported
                .iter()
                .any(|u| u.name == "fx:relief" && u.reason.contains("cannot authorize charges"))
        );
        assert!(s.catalog().describe(&id).is_none());
        let sent = &server.requests()[before..];
        assert_eq!(sent.len(), 2);
        assert!(
            sent.iter().all(|r| r.route == route(&url)),
            "no image, tile or live probe"
        );
    }
}

#[test]
fn service_image_is_one_raster_layer_one_undo_step_with_request_identity() {
    let server = FaultServer::start();
    let (base, d) = serve_wms(&server, "1.1.1");
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", false);
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(8.0),
            style: Some("grey".into()),
            time: Some("2025-01-01".into()),
            ..Default::default()
        },
    );
    let i = plan.ogc_imagery.clone().unwrap();
    assert_eq!((i.width, i.height), (250, 125));
    server.set_resource(
        &route(&get_map_url(&base, &i, i.extent, 250, 125)),
        png(solid_png(250, 125, [0, 0, 255, 255])),
    );
    let layers_before = s.list_layers().len();
    let outcome = run(&mut s, plan.clone()).unwrap();
    // One raster layer, one Undo step.
    assert_eq!(outcome.layer.kind, "raster");
    assert_eq!(s.list_layers().len(), layers_before + 1);
    assert_eq!(s.undo_label(), Some("Add “Fixture relief”"));
    assert_eq!(outcome.layer.attribution.as_deref(), Some("Fixture Survey"));
    let snapshot = &outcome.snapshot;
    assert_eq!(snapshot.provider_id, "wms");
    assert_eq!(snapshot.completeness, Completeness::Complete);
    assert_eq!(snapshot.delivered_count, None);
    assert_eq!(
        snapshot.delivered_detail.as_deref(),
        Some(
            "8×8 metre/px in EPSG:2056, the service's pixel size, not an authoritative ground resolution"
        )
    );
    assert_eq!(
        snapshot.requested_detail.as_deref(),
        Some("requested 8 metre/px in EPSG:2056")
    );
    // The request identity is on the snapshot.
    let delivery = snapshot.ogc_imagery.as_ref().unwrap();
    assert_eq!(delivery.plan.endpoint, base);
    assert_eq!(delivery.plan.version, "1.1.1");
    assert_eq!(delivery.plan.layer, "fx:relief");
    assert_eq!(delivery.plan.style, "grey");
    assert_eq!(delivery.plan.crs.code, "EPSG:2056");
    assert_eq!(delivery.plan.format, "image/png");
    assert_eq!(delivery.plan.time.as_deref(), Some("2025-01-01"));
    assert_eq!(delivery.plan.elevation.as_deref(), Some("0"));
    assert_eq!(delivery.plan.requested_resolution, 8.0);
    assert_eq!(delivery.delivered_pixel_size, [8.0, 8.0]);
    assert_eq!(delivery.request_count, 2);
    assert!(delivery.bytes > 0);
    assert_eq!(
        delivery.attribution.as_ref().unwrap().logo_url.as_deref(),
        Some("https://example.invalid/logo.png")
    );
    assert_eq!(delivery.access_constraints.as_deref(), Some("none"));
    // Assets: the capabilities, then the image, without queries.
    assert_eq!(snapshot.resolved_assets.len(), 2);
    assert!(
        snapshot
            .resolved_assets
            .iter()
            .all(|a| !a.location.contains('?'))
    );
    // The managed copy is a 4-band GeoTIFF in the service CRS.
    let layer_id: carto_core::LayerId = outcome.layer.id.parse().unwrap();
    let carto_core::LayerKind::Raster { source, .. } = &s.project().layer(layer_id).unwrap().kind
    else {
        panic!("a raster layer")
    };
    let carto_core::RasterSource::File {
        path,
        managed: Some(managed),
    } = source
    else {
        panic!("a managed file: {source:?}")
    };
    assert!(managed.path.starts_with("assets/rasters/") && managed.path.ends_with(".tif"));
    // #347's rule: the layer names the package path; the store's copy is
    // found through the managed-raster registry.
    assert_eq!(path, &std::path::PathBuf::from(&managed.path));
    let path = carto_data::xyz::raster_file_path(source, None).unwrap();
    let info = carto_data::raster_info(&path).unwrap();
    assert_eq!((info.width, info.height, info.bands), (250, 125, 4));
    assert_eq!(
        info.geo_transform.unwrap(),
        [i.extent[0], 8.0, 0.0, i.extent[3], 0.0, -8.0]
    );
    // Undo removes it.
    s.undo().unwrap();
    assert_eq!(s.list_layers().len(), layers_before);
}

#[test]
fn service_image_survives_save_and_reopen() {
    let server = FaultServer::start();
    let (base, d) = serve_wms(&server, "1.1.1");
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", false);
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(8.0),
            ..Default::default()
        },
    );
    let i = plan.ogc_imagery.clone().unwrap();
    server.set_resource(
        &route(&get_map_url(&base, &i, i.extent, 250, 125)),
        png(solid_png(250, 125, [0, 0, 255, 255])),
    );
    run(&mut s, plan).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("imagery.bcarto");
    s.save_package(&package).unwrap();
    let json = std::fs::read_to_string(package.join("project.json")).unwrap();
    let managed = s
        .project()
        .layers
        .iter()
        .find_map(|l| match &l.kind {
            carto_core::LayerKind::Raster {
                source:
                    carto_core::RasterSource::File {
                        managed: Some(m), ..
                    },
                ..
            } => Some(m.clone()),
            _ => None,
        })
        .unwrap();
    // The package names its own copy, not this Mac's private one.
    assert!(
        json.contains(&format!("\"path\": \"{}\"", managed.path)),
        "{json}"
    );
    assert!(package.join(&managed.path).is_file());
    drop(s);
    let opened = Session::open_package(&package).unwrap();
    let layer = opened
        .list_layers()
        .into_iter()
        .find(|l| l.kind == "raster")
        .unwrap();
    let snap = opened.raster_source_snapshot(&layer.id).unwrap();
    let info = snap.read_info().unwrap();
    assert_eq!((info.width, info.height), (250, 125));
}

#[test]
fn service_exception_in_200_fails_with_its_code() {
    let server = FaultServer::start();
    let (base, d) = serve_wms(&server, "1.1.1");
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", false);
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(8.0),
            ..Default::default()
        },
    );
    let i = plan.ogc_imagery.clone().unwrap();
    server.set_resource(
        &route(&get_map_url(&base, &i, i.extent, 250, 125)),
        Resource::new(
            read("ogc-imagery/wms-exception-1.1.1.xml"),
            "\"x\"",
            "application/vnd.ogc.se_xml",
        ),
    );
    let failure = fails(
        &mut s,
        plan,
        "service exception InvalidDimensionValue: TIME 1999-01-01 is not available",
    );
    assert_eq!(failure.code(), "transport");
    // ows:ExceptionReport too.
    let ows =
        crate::catalog_service::service_exception(&read("ogc-imagery/ows-exception.xml")).unwrap();
    assert_eq!(
        ows,
        (
            "TileOutOfRange".to_string(),
            "TILEROW is out of range".to_string()
        )
    );
    let _ = ServiceFault::SignIn;
}

#[test]
fn map_service_rejects_partial_capabilities_and_images_even_when_decodable() {
    let server = FaultServer::start();
    let (base, d) = serve_wms(&server, "1.3.0");
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", true);
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(8.0),
            keep_partial: true,
            ..Default::default()
        },
    );
    let i = plan.ogc_imagery.as_ref().unwrap();
    let tile = route(&get_map_url(&base, i, i.extent, i.width, i.height));
    let caps = route(&imagery_capabilities_url(
        &base,
        ServiceKind::Wms,
        Some("1.3.0"),
    ));
    let doc = service_document("ogc-imagery/wms-1.3.0-capabilities.xml", &base);
    server.script(
        &caps,
        vec![Fault::Status {
            code: 206,
            body: doc.clone(),
            headers: Vec::new(),
        }],
    );
    fails(&mut s, plan.clone(), "partial response");
    assert!(server.requests_for(&tile).is_empty());
    server.set_resource(&caps, xml(doc));
    let body = solid_png(i.width, i.height, [0, 0, 255, 255]);
    let range = format!("bytes 0-{}/{}", body.len() - 1, body.len() + 1);
    server.script(
        &tile,
        vec![Fault::Status {
            code: 200,
            body,
            headers: vec![
                ("Content-Type".into(), "image/png".into()),
                ("Content-Range".into(), range),
            ],
        }],
    );
    fails(&mut s, plan, "partial response");
    assert_eq!(server.requests_for(&tile).len(), 1);
}

#[test]
fn image_of_wrong_format_is_refused() {
    let server = FaultServer::start();
    let (base, d) = serve_wms(&server, "1.1.1");
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", false);
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(8.0),
            format: Some("image/jpeg".into()),
            ..Default::default()
        },
    );
    let i = plan.ogc_imagery.clone().unwrap();
    // 200 image/png answering FORMAT=image/jpeg.
    server.set_resource(
        &route(&get_map_url(&base, &i, i.extent, 250, 125)),
        png(solid_png(250, 125, [0, 0, 255, 255])),
    );
    let failure = fails(&mut s, plan.clone(), "not the image/jpeg asked for");
    assert_eq!(failure.code(), "verify");
    // A JPEG content type with PNG bytes: the signature is checked.
    server.set_resource(
        &route(&get_map_url(&base, &i, i.extent, 250, 125)),
        Resource::new(solid_png(250, 125, [0, 0, 255, 255]), "\"x\"", "image/jpeg"),
    );
    fails(&mut s, plan.clone(), "their signature does not match");
    // A PNG of another size than asked.
    let png_plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(8.0),
            ..Default::default()
        },
    );
    let p = png_plan.ogc_imagery.clone().unwrap();
    server.set_resource(
        &route(&get_map_url(&base, &p, p.extent, 250, 125)),
        png(solid_png(64, 64, [0, 0, 255, 255])),
    );
    fails(
        &mut s,
        png_plan,
        "the image is 64×64, not the 250×125 asked for",
    );
}

fn wmts_lv95_plan(s: &Session, id: &str, keep_partial: bool) -> AcquisitionPlan {
    plan_with(
        s,
        id,
        OgcImageryRequest {
            tile_matrix: Some("24".into()),
            tile_matrix_set: Some("lv95".into()),
            keep_partial,
            ..Default::default()
        },
    )
}

/// The tiles of a WMTS plan, as (row, col, URL).
fn tiles_of(base: &str, plan: &OgcImageryPlan) -> Vec<(u32, u32, String)> {
    let m = carto_catalog::TileMatrix {
        identifier: plan.tile_matrix.clone().unwrap(),
        scale_denominator: 0.0,
        cell_size: plan.pixel_size,
        top_left: [2_420_000.0, 1_350_000.0],
        tile_width: 256,
        tile_height: 256,
        matrix_width: 374,
        matrix_height: 125,
    };
    let (c0, r0, c1, r1) = carto_catalog::tile_range(&m, plan.extent, None).unwrap();
    let template = format!(
        "{base}/tile/{{Style}}/{{Time}}/{{TileMatrixSet}}/{{TileMatrix}}/{{TileRow}}/{{TileCol}}.png"
    );
    let mut out = Vec::new();
    for row in r0..=r1 {
        for col in c0..=c1 {
            out.push((
                row,
                col,
                get_tile_url(plan, Some(&template), None, &m.identifier, row, col).unwrap(),
            ));
        }
    }
    out
}

#[test]
fn missing_tile_fails_without_keep_partial_and_is_named() {
    let server = FaultServer::start();
    let (base, d) = serve_wmts(&server);
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", true);
    let plan = wmts_lv95_plan(&s, &id, false);
    let i = plan.ogc_imagery.clone().unwrap();
    let tiles = tiles_of(&base, &i);
    assert!(tiles.len() >= 2, "{tiles:?}");
    for (_, _, url) in &tiles {
        server.set_resource(&route(url), png(read("ogc-imagery/tile-256.png")));
    }
    let (row, col, gone) = &tiles[0];
    server.script(
        &route(gone),
        vec![Fault::Status {
            code: 404,
            body: Vec::new(),
            headers: Vec::new(),
        }],
    );
    let failure = fails(
        &mut s,
        plan,
        &format!(
            "incomplete: 1 of {} tiles: TileMatrix 24 row {row} col {col}",
            tiles.len()
        ),
    );
    assert_eq!(failure.code(), "verify");
}

/// #731: with `keep_partial`, a result where every tile is missing is
/// refused as empty, never published as a fully transparent `Partial`.
#[test]
fn keep_partial_refuses_an_all_missing_result_as_empty() {
    let server = FaultServer::start();
    let (base, d) = serve_wmts(&server);
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", true);
    let plan = wmts_lv95_plan(&s, &id, true);
    let i = plan.ogc_imagery.clone().unwrap();
    let tiles = tiles_of(&base, &i);
    for (_, _, url) in &tiles {
        server.script(
            &route(url),
            vec![Fault::Status {
                code: 404,
                body: Vec::new(),
                headers: Vec::new(),
            }],
        );
    }
    let failure = fails(
        &mut s,
        plan,
        &format!(
            "the service returned no image for the area ({} of {} tiles",
            tiles.len(),
            tiles.len()
        ),
    );
    assert_eq!(failure.code(), "verify");
}

#[test]
fn keep_partial_publishes_partial_named() {
    let server = FaultServer::start();
    let (base, d) = serve_wmts(&server);
    // Wider than lv95(): two tiles go missing and at least one arrives, so
    // the result is partial, not empty (#731: an empty one is refused).
    let area = Bbox::new(2_600_000.0, 1_199_000.0, 2_606_000.0, 1_200_000.0);
    let (mut s, id) = planned_session("EPSG:2056", area, d, "fx:relief", true);
    let plan = wmts_lv95_plan(&s, &id, true);
    let i = plan.ogc_imagery.clone().unwrap();
    let tiles = tiles_of(&base, &i);
    assert!(tiles.len() > 2, "{tiles:?}");
    for (_, _, url) in &tiles {
        server.set_resource(&route(url), png(read("ogc-imagery/tile-256.png")));
    }
    let (row, col, gone) = &tiles[0];
    server.script(
        &route(gone),
        vec![Fault::Status {
            code: 404,
            body: Vec::new(),
            headers: Vec::new(),
        }],
    );
    // A service exception for another tile is a missing tile too when kept.
    let (row2, col2, excepted) = &tiles[1];
    server.set_resource(&route(excepted), xml(read("ogc-imagery/ows-exception.xml")));
    let outcome = run(&mut s, plan).unwrap();
    let missing = match &outcome.snapshot.completeness {
        Completeness::Partial { missing } => missing.clone(),
        other => panic!("{other:?}"),
    };
    assert!(
        missing.starts_with(&format!(
            "2 of {} tiles: TileMatrix 24 row {row} col {col} (HTTP 404)",
            tiles.len()
        )),
        "{missing}"
    );
    assert!(
        missing.contains(&format!(
            "TileMatrix 24 row {row2} col {col2} (service exception TileOutOfRange"
        )),
        "{missing}"
    );
    let delivery = outcome.snapshot.ogc_imagery.as_ref().unwrap();
    assert_eq!(delivery.missing_tiles.len(), 2);
    let tmp = tempfile::tempdir().unwrap();
    let saved = tmp.path().join("partial.bcarto");
    s.save_package(&saved).unwrap();
    let reopened = Session::open_package(&saved).unwrap();
    let report = reopened.offline_readiness(Some(&outcome.layer.id)).unwrap();
    assert!(report.ready); // The partial image itself is local.
    assert!(
        report.layers[0]
            .map_delivery
            .as_deref()
            .unwrap()
            .contains("Partial display")
    );
    assert!(report.layers[0].covered_area.is_none());
    assert_eq!(outcome.layer.kind, "raster");
    let requests = server.requests().len();
    let mut reopened = reopened;
    let outcome = reopened
        .run_offline_preparation(
            &outcome.layer.id,
            JobRequest::default(),
            AcquisitionOptions::default(),
        )
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(outcome.verified_image_sha256.unwrap().len(), 64);
    assert!(outcome.covered_area.is_none());
    assert_eq!(server.requests().len(), requests);
}

#[test]
fn refused_getmap_is_auth_required_not_throttled() {
    let server = FaultServer::start();
    let (base, d) = serve_wms(&server, "1.1.1");
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", false);
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(8.0),
            ..Default::default()
        },
    );
    let i = plan.ogc_imagery.clone().unwrap();
    server.script(
        &route(&get_map_url(&base, &i, i.extent, 250, 125)),
        vec![Fault::RequireBearer {
            token: "never-sent".into(),
            then: Box::new(Fault::Ok(png(solid_png(250, 125, [0, 0, 255, 255])))),
        }],
    );
    let failure = fails(&mut s, plan, "sign-in required");
    assert_eq!(failure.code(), "auth_required");
    assert!(matches!(
        failure,
        AcquisitionFailure::AuthRequired {
            reason: AuthReason::Refused,
            ..
        }
    ));
}

#[test]
fn cancel_publishes_nothing() {
    let server = FaultServer::start();
    let (base, d) = serve_wms(&server, "1.1.1");
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", false);
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(8.0),
            ..Default::default()
        },
    );
    let i = plan.ogc_imagery.clone().unwrap();
    let getmap = route(&get_map_url(&base, &i, i.extent, 250, 125));
    server.set_resource(&getmap, png(solid_png(250, 125, [0, 0, 255, 255])));
    let staging = tempfile::tempdir().unwrap();
    // Cancel on entering each stage.
    for stage in plan.stages.clone() {
        let before = s.project_json().unwrap();
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = s.jobs();
        let hook_job = job.clone();
        let options = AcquisitionOptions {
            staging_dir: Some(staging.path().to_path_buf()),
            stage_hook: Some(Arc::new(move |entered: Stage| {
                if entered == stage
                    && let Some(id) = hook_job.get()
                {
                    assert!(registry.cancel(id).unwrap());
                }
            })),
            ..AcquisitionOptions::default()
        };
        let snapshot = s
            .begin_acquisition(plan.clone(), JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(snapshot.job_id().to_string()).unwrap();
        let error = snapshot
            .prepare()
            .and_then(|p| s.commit_acquisition(p))
            .unwrap_err();
        assert!(
            matches!(error, SessionError::Cancelled),
            "{stage:?}: {error}"
        );
        assert_eq!(last_job(&s).state, JobState::Cancelled);
        assert_eq!(s.project_json().unwrap(), before, "{stage:?}");
        assert_eq!(
            std::fs::read_dir(staging.path()).unwrap().count(),
            0,
            "{stage:?}"
        );
    }
    // Cancel while a GetMap is held.
    let gate = Gate::new();
    server.script(&getmap, vec![Fault::Hold(gate.clone())]);
    let before = s.project_json().unwrap();
    let snapshot = s
        .begin_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    let id = snapshot.job_id().to_string();
    let registry = s.jobs();
    let waiter = std::thread::spawn(move || snapshot.prepare().map(|_| ()));
    assert!(server.wait_for_requests(
        server.requests().len() + 2,
        std::time::Duration::from_secs(10)
    ));
    registry.cancel(&id).unwrap();
    let result = waiter.join().unwrap();
    gate.release();
    assert!(matches!(result, Err(SessionError::Cancelled)), "{result:?}");
    assert_eq!(s.project_json().unwrap(), before);
}

#[test]
fn live_link_needs_network_offline() {
    let server = FaultServer::start();
    let (base, d) = serve_wmts(&server);
    let (mut s, id) = planned_session(
        "EPSG:4326",
        Bbox::new(SWISS[0], SWISS[1], SWISS[2], SWISS[3]),
        d,
        "fx:relief",
        false,
    );
    let plan = s
        .catalog_plan(request(
            &id,
            Some(OgcImageryRequest {
                tile_matrix_set: Some("lv95".into()),
                ..Default::default()
            }),
        ))
        .unwrap();
    assert_eq!(plan.result, carto_catalog::RESULT_LIVE_SERVICE_LINK);
    let i = plan.ogc_imagery.clone().unwrap();
    // The probe tile at the area's centre.
    let template = format!(
        "{base}/tile/{{Style}}/{{Time}}/{{TileMatrixSet}}/{{TileMatrix}}/{{TileRow}}/{{TileCol}}.png"
    );
    let m = i.tile_matrix.clone().unwrap();
    let span = 256.0 * i.pixel_size;
    let (cx, cy) = (
        (i.extent[0] + i.extent[2]) / 2.0,
        (i.extent[1] + i.extent[3]) / 2.0,
    );
    let col = ((cx - 2_420_000.0) / span).floor() as u32;
    let row = ((1_350_000.0 - cy) / span).floor() as u32;
    server.set_resource(
        &route(&get_tile_url(&i, Some(&template), None, &m, row, col).unwrap()),
        png(read("ogc-imagery/tile-256.png")),
    );
    let outcome = run(&mut s, plan).unwrap();
    assert_eq!(outcome.layer.kind, "raster");
    let layer_id: carto_core::LayerId = outcome.layer.id.parse().unwrap();
    let carto_core::LayerKind::Raster { source, .. } = &s.project().layer(layer_id).unwrap().kind
    else {
        panic!()
    };
    let carto_core::RasterSource::OgcService { ogc_service, .. } = source else {
        panic!("{source:?}")
    };
    assert_eq!(ogc_service.kind, "wmts");
    assert_eq!(ogc_service.tile_matrix_set.as_deref(), Some("lv95"));
    assert_eq!(ogc_service.cache_key, i.cache_key);
    // Offline readiness: needs the network, naming the storage basis.
    let report = s.offline_readiness(Some(&outcome.layer.id)).unwrap();
    assert!(!report.ready);
    match &report.layers[0].state {
        crate::offline::OfflineState::NeedsNetwork {
            reason,
            owner,
            bytes_estimate,
        } => {
            assert!(reason.starts_with("a live WMTS link: "), "{reason}");
            assert!(
                reason.contains("Internal use only; no stored copies"),
                "{reason}"
            );
            assert!(
                reason.ends_with("the map reads the service as it is viewed"),
                "{reason}"
            );
            assert_eq!(*owner, None);
            assert!(bytes_estimate.value.is_none() && bytes_estimate.reason.is_some());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn service_raster_has_no_feature_editing() {
    let server = FaultServer::start();
    let (base, d) = serve_wms(&server, "1.1.1");
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", false);
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(8.0),
            ..Default::default()
        },
    );
    let i = plan.ogc_imagery.clone().unwrap();
    server.set_resource(
        &route(&get_map_url(&base, &i, i.extent, 250, 125)),
        png(solid_png(250, 125, [0, 0, 255, 255])),
    );
    let outcome = run(&mut s, plan).unwrap();
    assert_eq!(outcome.layer.kind, "raster");
    // Feature edits and changesets on it are refused as not vector.
    assert!(matches!(
        s.set_column(&outcome.layer.id, "x", "1"),
        Err(SessionError::NotVectorLayer(_))
    ));
    assert!(matches!(
        s.style(&outcome.layer.id),
        Err(SessionError::NotVectorLayer(_))
    ));
    // Refresh keeps its raster refusal.
    match s.run_refresh_preview(
        &outcome.layer.id,
        JobRequest::default(),
        AcquisitionOptions::default(),
    ) {
        Err(SessionError::Validation(p)) => assert_eq!(p[0].code, "unavailable"),
        other => panic!("{:?}", other.map(|_| ())),
    }
}

/// The alignment proof: the stored raster's geotransform puts the
/// fixture's colour edge (x = 128 of 256) where a vector square's edge
/// lies, and a render samples red west of it and blue east, in a projected
/// and a geographic map.
#[test]
fn service_imagery_aligns_with_vector_control() {
    for (crs, extent) in [
        ("EPSG:2056", lv95()),
        ("EPSG:4326", Bbox::new(7.40, 46.90, 7.42, 46.91)),
    ] {
        let server = FaultServer::start();
        let (base, d) = serve_wms(&server, "1.3.0");
        let (mut s, id) = planned_session(crs, extent, d, "fx:relief", false);
        let res = (extent.max_x - extent.min_x) / 256.0;
        let plan = plan_with(
            &s,
            &id,
            OgcImageryRequest {
                resolution: Some(res),
                ..Default::default()
            },
        );
        let i = plan.ogc_imagery.clone().unwrap();
        assert_eq!((i.width, i.height), (256, 128), "{crs}");
        // One 256×128 GetMap: the top half of the split fixture would not
        // be 256×128, so serve the split image at that size.
        server.set_resource(
            &route(&get_map_url(&base, &i, i.extent, 256, 128)),
            png(split_png(256, 128, 128)),
        );
        let outcome = run(&mut s, plan).unwrap();
        let snap = s.raster_source_snapshot(&outcome.layer.id).unwrap();
        let info = snap.read_info().unwrap();
        let gt = info.geo_transform.unwrap();
        // Pixel centres map to CRS coordinates within half a pixel.
        let edge_x = gt[0] + 128.0 * gt[1];
        let expected_edge = i.extent[0] + 128.0 * res;
        assert!(
            (edge_x - expected_edge).abs() <= res / 2.0,
            "{crs}: {edge_x} vs {expected_edge}"
        );
        let centre_00 = (gt[0] + 0.5 * gt[1], gt[3] + 0.5 * gt[5]);
        assert!((centre_00.0 - (i.extent[0] + res / 2.0)).abs() <= res / 2.0);
        assert!((centre_00.1 - (i.extent[3] - res / 2.0)).abs() <= res / 2.0);
        // A vector square whose west edge lies on the colour boundary.
        let dir = tempfile::tempdir().unwrap();
        let square = dir.path().join("square.geojson");
        let (x0, y0, x1, y1) = (edge_x, i.extent[1], i.extent[2], i.extent[3]);
        let to_lonlat = |x: f64, y: f64| -> [f64; 2] {
            if crs == "EPSG:4326" {
                [x, y]
            } else {
                carto_data::transform_points(&[[x, y]], crs, "EPSG:4326")[0].unwrap()
            }
        };
        let ring: Vec<[f64; 2]> = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]
            .iter()
            .map(|(x, y)| to_lonlat(*x, *y))
            .collect();
        std::fs::write(
            &square,
            serde_json::json!({"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
                "geometry":{"type":"Polygon","coordinates":[ring]}}]})
            .to_string(),
        )
        .unwrap();
        let v = s.import_vector(&square, Some("control")).unwrap();
        s.set_layer_visibility(&v.id, false).unwrap();
        s.set_view_extent(Bbox::new(
            i.extent[0],
            i.extent[1],
            i.extent[2],
            i.extent[3],
        ))
        .unwrap();
        let png_bytes = s.render_png(256, 128).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut buf).unwrap();
        let bpp = frame.line_size / frame.width as usize;
        let at = |x: usize, y: usize| &buf[y * frame.line_size + x * bpp..][..3];
        let row = frame.height as usize / 2;
        // The view is the image's extent: pixel x maps to image x.
        let w = frame.width as usize;
        let west = at(w * 120 / 256, row);
        let east = at(w * 136 / 256, row);
        assert!(west[0] > 200 && west[2] < 60, "{crs}: west {west:?}");
        assert!(east[2] > 200 && east[0] < 60, "{crs}: east {east:?}");
        // The control square's west edge is the colour boundary.
        let vx = carto_data::transform_points(&[ring[0]], "EPSG:4326", crs)[0].unwrap()[0];
        assert!(
            (vx - edge_x).abs() <= res / 2.0,
            "{crs}: control edge {vx} vs {edge_x}"
        );
    }
}

/// A `w × h` PNG, red left of `split`, blue from it.
fn split_png(w: u32, h: u32, split: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let data: Vec<u8> = (0..h)
            .flat_map(|_| {
                (0..w).flat_map(|x| {
                    if x < split {
                        [255, 0, 0, 255]
                    } else {
                        [0, 0, 255, 255]
                    }
                })
            })
            .collect();
        writer.write_image_data(&data).unwrap();
    }
    out
}

/// A `w × h` baseline JPEG of one colour, through GDAL's JPEG driver.
fn solid_jpeg(w: usize, h: usize, rgb: [u8; 3]) -> Vec<u8> {
    use gdal::raster::Buffer;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tile.jpg");
    let mem = gdal::DriverManager::get_driver_by_name("MEM")
        .unwrap()
        .create_with_band_type::<u8, _>("", w, h, 3)
        .unwrap();
    for (band, value) in rgb.into_iter().enumerate() {
        mem.rasterband(band + 1)
            .unwrap()
            .write((0, 0), (w, h), &mut Buffer::new((w, h), vec![value; w * h]))
            .unwrap();
    }
    mem.create_copy(
        &gdal::DriverManager::get_driver_by_name("JPEG").unwrap(),
        &path,
        &gdal::raster::RasterCreationOptions::default(),
    )
    .unwrap()
    .close()
    .unwrap();
    std::fs::read(&path).unwrap()
}

/// A layer with a PNG and a JPEG ResourceURL: a JPEG plan requests the
/// `.jpg` template, never the PNG one, and its tiles are checked as JPEG.
#[test]
fn wmts_jpeg_plan_uses_the_jpeg_resource_url() {
    let server = FaultServer::start();
    let (base, d) = serve_wmts(&server);
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", true);
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(10.0),
            tile_matrix_set: Some("lv95".into()),
            format: Some("image/jpeg".into()),
            ..Default::default()
        },
    );
    let i = plan.ogc_imagery.clone().unwrap();
    assert_eq!(i.format, "image/jpeg");
    assert_eq!(i.storage.mode, OgcImageryStorageMode::Materialize);
    // Only the .jpg URLs answer; a .png request would be a 404 and fail.
    let jpeg = solid_jpeg(256, 256, [0, 0, 255]);
    let tiles = tiles_of(&base, &i);
    assert!(tiles.len() >= 2, "{tiles:?}");
    for (_, _, png_url) in &tiles {
        let url = png_url.replace(".png", ".jpg");
        assert_ne!(&url, png_url);
        server.set_resource(
            &route(&url),
            Resource::new(jpeg.clone(), "\"jpg\"", "image/jpeg"),
        );
    }
    let outcome = run(&mut s, plan).unwrap();
    assert_eq!(outcome.snapshot.completeness, Completeness::Complete);
    let delivery = outcome.snapshot.ogc_imagery.as_ref().unwrap();
    assert_eq!(delivery.plan.format, "image/jpeg");
    assert!(delivery.missing_tiles.is_empty());
    let image_assets: Vec<&str> = outcome
        .snapshot
        .resolved_assets
        .iter()
        .map(|a| a.location.as_str())
        .filter(|l| l.contains("/tile/"))
        .collect();
    assert!(!image_assets.is_empty());
    assert!(
        image_assets.iter().all(|l| l.ends_with(".jpg")),
        "{image_assets:?}"
    );
    // The stored image is the JPEG's blue.
    let (info, rgba) = stored_rgba(&s, &outcome.layer.id, "EPSG:2056");
    assert_eq!(
        (info.width, info.height),
        (i.width as usize, i.height as usize)
    );
    assert!(rgba[0].iter().all(|v| *v < 16.0), "red {:?}", &rgba[0][..8]);
    assert!(
        rgba[2].iter().all(|v| *v > 240.0),
        "blue {:?}",
        &rgba[2][..8]
    );
}

/// The managed GeoTIFF of raster layer `id`, read back whole through
/// carto-data's raster reader in its own CRS: its info and R, G, B, A
/// bands, row-major.
fn stored_rgba(s: &Session, id: &str, crs: &str) -> (carto_data::RasterInfo, Vec<Vec<f32>>) {
    let layer_id: carto_core::LayerId = id.parse().unwrap();
    let carto_core::LayerKind::Raster { source, .. } = &s.project().layer(layer_id).unwrap().kind
    else {
        panic!("a raster layer")
    };
    let carto_core::RasterSource::File {
        managed: Some(_), ..
    } = source
    else {
        panic!("a managed file: {source:?}")
    };
    let path = carto_data::xyz::raster_file_path(source, None).unwrap();
    let reader = carto_data::RasterReader::open(&path).unwrap();
    let info = reader.info().clone();
    let gt = info.geo_transform.unwrap();
    let extent = Bbox::new(
        gt[0],
        gt[3] + gt[5] * info.height as f64,
        gt[0] + gt[1] * info.width as f64,
        gt[3],
    );
    let window = reader
        .read_window(
            crs,
            extent,
            info.width,
            info.height,
            &[1, 2, 3, 4],
            carto_core::Resampling::Nearest,
            false,
        )
        .unwrap();
    (info, window.bands)
}

/// The WMTS mosaic's georeferencing: every tile is `quadrant-256.png` (red
/// where x < 96 and y < 160 in the tile, blue elsewhere), so each output
/// pixel's colour says which tile pixel it came from. The GeoTIFF's
/// geotransform must be the plan's window, and every pixel must be the
/// tile pixel the matrix puts at its CRS position. In LV95 (EPSG:2056, the
/// corner written east first) and in EPSG:4326, whose corner is written
/// north first ("90 -180"): the runner's own corner swap is under test.
#[test]
fn wmts_mosaic_pixels_land_at_their_crs_position() {
    struct Case {
        crs: &'static str,
        area: Bbox,
        set: &'static str,
        matrix: &'static str,
        /// The matrix's top-left corner as x, y.
        top_left: [f64; 2],
        /// The window's first matrix pixel, column and row (literal).
        px0: i64,
        py0: i64,
        size: (u32, u32),
        row: u32,
        cols: [u32; 2],
    }
    let cases = [
        Case {
            crs: "EPSG:2056",
            area: lv95(),
            set: "lv95",
            matrix: "24",
            top_left: [2_420_000.0, 1_350_000.0],
            // (2600000 - 2420000) / 10 and (1350000 - 1200000) / 10.
            px0: 18_000,
            py0: 15_000,
            size: (200, 100),
            row: 58,
            cols: [70, 71],
        },
        Case {
            crs: "EPSG:4326",
            area: Bbox::new(7.45, 46.85, 7.80, 46.95),
            set: "EPSG4326",
            matrix: "9",
            top_left: [-180.0, 90.0],
            // floor((7.45 + 180) / cell) and floor((90 - 46.95) / cell),
            // cell = 545978.7734655447 × 0.00028 / METRES_PER_DEGREE.
            px0: 136_496,
            py0: 31_348,
            size: (256, 73),
            row: 122,
            cols: [533, 534],
        },
    ];
    let quadrant = read("ogc-imagery/quadrant-256.png");
    for c in cases {
        let server = FaultServer::start();
        let (base, d) = serve_wmts(&server);
        let (mut s, id) = planned_session(c.crs, c.area, d, "fx:relief", true);
        let plan = plan_with(
            &s,
            &id,
            OgcImageryRequest {
                tile_matrix_set: Some(c.set.into()),
                ..Default::default()
            },
        );
        let i = plan.ogc_imagery.clone().unwrap();
        assert_eq!(i.tile_matrix.as_deref(), Some(c.matrix), "{}", c.crs);
        assert_eq!((i.width, i.height), c.size, "{}", c.crs);
        let cell = i.pixel_size;
        let [tlx, tly] = c.top_left;
        let close = |a: f64, b: f64| (a - b).abs() <= cell * 1e-6;
        assert!(close(i.extent[0], tlx + c.px0 as f64 * cell), "{}", c.crs);
        assert!(close(i.extent[3], tly - c.py0 as f64 * cell), "{}", c.crs);
        // Only the tiles the window touches answer: a runner that asks
        // for others fails on a 404.
        let template = format!(
            "{base}/tile/{{Style}}/{{Time}}/{{TileMatrixSet}}/{{TileMatrix}}/{{TileRow}}/{{TileCol}}.png"
        );
        for col in c.cols[0]..=c.cols[1] {
            let url = get_tile_url(&i, Some(&template), None, c.matrix, c.row, col).unwrap();
            server.set_resource(&route(&url), png(quadrant.clone()));
        }
        let outcome = run(&mut s, plan).unwrap();
        assert_eq!(
            outcome.snapshot.completeness,
            Completeness::Complete,
            "{}",
            c.crs
        );
        let (info, rgba) = stored_rgba(&s, &outcome.layer.id, c.crs);
        assert_eq!(
            info.geo_transform.unwrap(),
            [i.extent[0], cell, 0.0, i.extent[3], 0.0, -cell],
            "{}",
            c.crs
        );
        assert_eq!(
            (info.width, info.height),
            (c.size.0 as usize, c.size.1 as usize)
        );
        // Every pixel is the tile pixel at its matrix position.
        let (w, h) = (info.width, info.height);
        for y in 0..h {
            for x in 0..w {
                let (mx, my) = (c.px0 + x as i64, c.py0 + y as i64);
                let red = mx.rem_euclid(256) < 96 && my.rem_euclid(256) < 160;
                let got = [rgba[0][y * w + x], rgba[2][y * w + x]];
                let want = if red { [255.0, 0.0] } else { [0.0, 255.0] };
                assert_eq!(got, want, "{}: pixel ({x}, {y})", c.crs);
            }
        }
        // The colour edges at their CRS coordinates: the first tile's red
        // ends at matrix column cols[0] × 256 + 96, the second tile's red
        // starts at cols[1] × 256, and red ends at row × 256 + 160.
        let gt = info.geo_transform.unwrap();
        let first_blue = (0..w).find(|&x| rgba[0][x] == 0.0).unwrap();
        let next_red = (first_blue..w).find(|&x| rgba[0][x] == 255.0).unwrap();
        let below = (0..h).find(|&y| rgba[0][y * w] == 0.0).unwrap();
        let edge = |k: u32, offset: f64| tlx + (f64::from(k) * 256.0 + offset) * cell;
        assert!(
            close(gt[0] + first_blue as f64 * gt[1], edge(c.cols[0], 96.0)),
            "{}: east edge of red at column {first_blue}",
            c.crs
        );
        assert!(
            close(gt[0] + next_red as f64 * gt[1], edge(c.cols[1], 0.0)),
            "{}: next tile at column {next_red}",
            c.crs
        );
        assert!(
            close(
                gt[3] + below as f64 * gt[5],
                tly - (f64::from(c.row) * 256.0 + 160.0) * cell
            ),
            "{}: south edge of red at row {below}",
            c.crs
        );
    }
}

#[test]
fn map_service_layer_200_is_display_only_and_preserves_the_reviewed_request() {
    let server = FaultServer::start();
    let base = server.url("/routes");
    let caps = imagery_capabilities_url(&base, ServiceKind::Wms, Some("1.3.0"));
    let bytes = include_bytes!("../../../../../testdata/map-service-layers.xml").to_vec();
    server.set_resource(&route(&caps), xml(bytes.clone()));
    let inspect = |name: Option<&str>| {
        crate::inspect_service(
            &caps,
            name,
            &AcquisitionLimits::default(),
            &std::sync::atomic::AtomicBool::new(false),
        )
    };
    let listing = inspect(None).unwrap();
    assert_eq!(listing.uninspected.len(), 205);
    assert_eq!(listing.uninspected[199].name, "route-200");
    assert!(listing.description.datasets.is_empty());
    assert!(inspect(Some("route-999")).is_err());
    let selected = inspect(Some("route-200")).unwrap();
    assert_eq!(selected.description.datasets.len(), 1);
    let (mut s, id) = planned_session(
        "EPSG:4326",
        Bbox::new(10., 50., 10.25, 50.125),
        selected.description,
        "route-200",
        true,
    );
    let before = server.requests().len();
    let options = OgcImageryRequest {
        style: Some("grey".into()),
        time: Some("2025-01-01".into()),
        crs: Some("EPSG:4326".into()),
        resolution: Some(1. / 1024.),
        ..Default::default()
    };
    let p = plan_with(&s, &id, options.clone());
    assert!(
        s.catalog_plan(request(
            &id,
            Some(OgcImageryRequest {
                tile_matrix: Some("24".into()),
                ..options
            })
        ))
        .is_err()
    );
    assert_eq!(server.requests().len(), before);
    let i = p.ogc_imagery.clone().unwrap();
    assert_eq!((i.width, i.height), (256, 128));
    let url = get_map_url(&base, &i, i.extent, i.width, i.height);
    server.set_resource(
        &route(&url),
        png(solid_png(i.width, i.height, [85, 85, 85, 255])),
    );
    let changed = String::from_utf8(bytes.clone()).unwrap().replace(
        "<Fees>none",
        "<Fees>See https://example.org/billing?token=private",
    );
    server.set_resource(&route(&caps), xml(changed.into_bytes()));
    fails(&mut s, p.clone(), "capabilities changed");
    let diagnostic = last_job(&s).diagnostic.unwrap();
    assert!(diagnostic.contains("cannot authorize charges"));
    assert!(!diagnostic.contains("private"));
    let paid = inspect(Some("route-200")).unwrap().description;
    assert!(paid.datasets.is_empty());
    assert!(
        paid.unsupported
            .iter()
            .any(|u| u.name == "route-200" && u.reason.contains("cannot authorize charges"))
    );
    assert!(!serde_json::to_string(&paid).unwrap().contains("private"));
    let sent = &server.requests()[before..];
    assert_eq!(sent.len(), 2);
    assert!(
        sent.iter().all(|r| r.route == route(&caps)),
        "capabilities only"
    );
    assert!(server.requests_for(&route(&url)).is_empty());
    server.set_resource(&route(&caps), xml(bytes));
    let outcome = run(&mut s, p).unwrap();
    let log = server.requests_for(&route(&url));
    assert_eq!(log.len(), 1);
    assert!(
        log[0]
            .route
            .contains("LAYERS=route-200&STYLES=grey&CRS=EPSG%3A4326&BBOX=50,10,50.125,10.25")
    );
    assert!(log[0].route.contains("TIME=2025-01-01"));
    let evidence = outcome.snapshot.ogc_imagery.as_ref().unwrap();
    assert_eq!(evidence.plan, i);
    assert!(outcome.snapshot.feature_key.is_none());
}

#[test]
fn map_service_exception_redacts_credential_echoes_from_partial_receipts() {
    for body in [
        r#"<ServiceExceptionReport><ServiceException code="denied">/api/token%3Dprivate/data</ServiceException></ServiceExceptionReport>"#,
        r#"{"code":"denied","description":"https://service.test/query?key=private"}"#,
        r#"{"code":"Bearer private","description":"refused"}"#,
    ] {
        let (code, text) = crate::catalog_service::service_exception(body.as_bytes()).unwrap();
        assert_eq!(code, "ServiceException");
        assert!(!text.contains("private"));
    }
}

#[test]
fn map_service_restart_keeps_empty_denied_and_stale_distinct_without_layers() {
    let server = FaultServer::start();
    let (base, d) = serve_wms(&server, "1.3.0");
    let (mut s, id) = planned_session("EPSG:2056", lv95(), d, "fx:relief", true);
    let tmp = tempfile::tempdir().unwrap();
    let saved = tmp.path().join("display.bcarto");
    let journal = tmp.path().join("jobs");
    s.save_package(&saved).unwrap();
    s.set_job_journal_directory(Some(journal.clone()));
    let plan = plan_with(
        &s,
        &id,
        OgcImageryRequest {
            resolution: Some(8.0),
            keep_partial: true,
            ..Default::default()
        },
    );
    let image = plan.ogc_imagery.as_ref().unwrap();
    let tile = route(&get_map_url(
        &base,
        image,
        image.extent,
        image.width,
        image.height,
    ));
    let mut cases = Vec::new();
    for (code, reason) in [
        (404, "the service returned no image"),
        (403, "sign-in required"),
    ] {
        server.script(
            &tile,
            vec![Fault::Status {
                code,
                body: Vec::new(),
                headers: Vec::new(),
            }],
        );
        fails(&mut s, plan.clone(), reason);
        cases.push((last_job(&s).id, reason));
    }
    let caps = imagery_capabilities_url(&base, ServiceKind::Wms, Some("1.3.0"));
    let mut changed = service_document("ogc-imagery/wms-1.3.0-capabilities.xml", &base);
    changed.push(b'\n');
    server.set_resource(&route(&caps), xml(changed));
    fails(&mut s, plan, "capabilities changed");
    cases.push((last_job(&s).id, "capabilities changed"));
    let requests = server.requests().len();
    drop(s);
    let mut reopened = Session::open_package(&saved).unwrap();
    reopened.set_job_journal_directory(Some(journal));
    assert!(reopened.project.layers.is_empty());
    for (id, reason) in cases {
        let record = reopened.job_record(&id.to_string()).unwrap();
        assert_eq!(record.state, JobState::Failed);
        assert!(record.diagnostic.unwrap_or_default().contains(reason));
    }
    assert_eq!(server.requests().len(), requests);
}
