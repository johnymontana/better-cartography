//! Pin only public metadata. Every ordinary test uses generated UInt16
//! channels and an isolated loopback service with no AWS credentials.
use super::*;
use crate::{ConnectionProfile, MemoryCredentialStore, Secret};
use carto_catalog::{LANDSAT_DATASET, LANDSAT_HOST, LANDSAT_PROFILE};
use carto_testkit::catalog::server::Resource;

const SCENE: &str = "LC09_L2SP_033032_20261227_02_T1";
const ITEM: &str = include_str!("../../../../../testdata/landsat/boulder.json");

fn boulder() -> Session {
    let mut s = Session::new("Landsat");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(-105.3, 40., -105.28, 40.02))
        .unwrap();
    s.take_change_events();
    s
}

fn request() -> PlanRequest {
    let mut r = scenes(&[SCENE]);
    r.stretch = DisplayStretch::Fixed { min: 0., max: 1. };
    PlanRequest {
        dataset_id: LANDSAT_DATASET.into(),
        area: AreaKind::MapExtent,
        layer_name: None,
        area_rule: Default::default(),
        clip: true,
        credential: CredentialRef::None,
        zoom: None,
        service_options: imagery(r),
        ogc_imagery: None,
    }
}

fn connect(s: &mut Session) {
    let store = MemoryCredentialStore::default();
    let profile = ConnectionProfile {
        profile_id: "survey".into(),
        provider_profile: LANDSAT_PROFILE.into(),
    };
    let invalid = Secret::new("private-example".into()).unwrap();
    let error = store.set(profile.clone(), invalid).unwrap_err();
    assert!(!error.to_string().contains("private-example"));
    let fake = || Secret::new(format!("AKIA{}:{}", "A".repeat(16), "z".repeat(40))).unwrap();
    assert!(store.set(profile.clone(), fake()).is_err());
    store
        .set_scoped(profile, fake(), Some(LANDSAT_HOST.into()))
        .unwrap();
    s.set_credential_store(Some(Arc::new(store)));
}

fn paid(profile: &str) -> AcquisitionOptions {
    AcquisitionOptions {
        aws_payer: Some(profile.into()),
        ..Default::default()
    }
}

fn channel(index: &str) -> Resource {
    use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("chip.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<u16, _>(&file, 128, 128, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(32613).unwrap())
        .unwrap();
    ds.set_geo_transform(&[473940., 30., 0., 4430400., 0., -30.])
        .unwrap();
    let values = (0..128 * 128)
        .map(|i| match index {
            "qa_pixel" => [64, 1, 2, 4, 8, 16, 32, 128, 64][i % 9],
            "red" if i % 9 == 8 => 0,
            "red" => 10000,
            "green" => 14000,
            "blue" => 18000,
            _ => unreachable!(),
        })
        .collect::<Vec<u16>>();
    ds.rasterband(1)
        .unwrap()
        .write((0, 0), (128, 128), &mut Buffer::new((128, 128), values))
        .unwrap();
    ds.close().unwrap();
    Resource::new(std::fs::read(file).unwrap(), "\"reviewed\"", "image/tiff")
}

fn fixture(expired: bool) -> FaultServer {
    let server = FaultServer::start();
    let item: serde_json::Value = serde_json::from_str(ITEM).unwrap();
    server.set_resource(
        &format!("/collections/landsat-c2-l2/items/{SCENE}"),
        Resource::new(ITEM.as_bytes().to_vec(), "\"item\"", "application/json"),
    );
    for key in ["red", "green", "blue", "qa_pixel"] {
        let route = item["assets"][key]["href"]
            .as_str()
            .unwrap()
            .strip_prefix("s3://usgs-landsat")
            .unwrap();
        if expired {
            server.script(
                route,
                vec![Fault::Status {
                    code: 403,
                    body: b"private-example".to_vec(),
                    headers: vec![],
                }],
            );
        } else {
            server.set_resource(route, channel(key));
        }
    }
    requester_pays::FIXTURE.set(Some(server.base_url()));
    server
}

#[test]
fn landsat_approval_precedes_any_read_and_expired_access_stops_at_head() {
    let server = fixture(true);
    let mut s = boulder();
    let before = s.project_json().unwrap();
    let missing = s.catalog_plan(request()).unwrap();
    assert!(missing.blockers.contains(&Blocker::CredentialMissing {
        provider_profile: LANDSAT_PROFILE.into()
    }));
    connect(&mut s);
    let p = s.catalog_plan(request()).unwrap();
    assert!(p.acquirable);
    assert!(s.prepare_connection_check("survey", LANDSAT_HOST).is_err());
    for options in [AcquisitionOptions::default(), paid("other")] {
        let err = s
            .run_acquisition(p.clone(), JobRequest::default(), options)
            .err()
            .unwrap();
        assert!(err.to_string().contains("Requester Pays"), "{err}");
    }
    assert!(server.requests().is_empty());
    let error = s
        .run_acquisition(p, JobRequest::default(), paid("survey"))
        .err()
        .unwrap();
    assert!(error.to_string().contains("expired"), "{error}");
    assert!(!error.to_string().contains("private-example"));
    assert_eq!(
        server.requests().len(),
        2,
        "one metadata read and one refused HEAD"
    );
    assert_eq!(s.project_json().unwrap(), before);
    requester_pays::FIXTURE.set(None);
}

#[test]
fn landsat_out_of_period_scene_stops_before_the_first_paid_head() {
    let server = fixture(false);
    let mut s = boulder();
    connect(&mut s);
    let before = s.project_json().unwrap();
    let mut req = request();
    let imagery = req
        .service_options
        .as_mut()
        .unwrap()
        .imagery
        .as_mut()
        .unwrap();
    imagery.datetime = Some("2026-07-01T00:00:00Z/2026-07-31T23:59:59Z".into());
    let p = s.catalog_plan(req).unwrap();
    assert!(p.acquirable);
    let error = s
        .run_acquisition(p, JobRequest::default(), paid("survey"))
        .err()
        .unwrap();
    assert!(error.to_string().contains("date filter"), "{error}");
    let reads = server.requests();
    assert_eq!(reads.len(), 1, "Earth Search metadata only");
    assert_eq!(
        reads[0].route,
        format!("/collections/landsat-c2-l2/items/{SCENE}")
    );
    assert_eq!(s.project_json().unwrap(), before);
    requester_pays::FIXTURE.set(None);
}

#[test]
fn landsat_empty_bbox_corner_stops_before_the_first_paid_head() {
    let server = fixture(false);
    let mut s = boulder();
    s.set_view_extent(Bbox::new(-105.60, 41.20, -105.58, 41.22))
        .unwrap();
    connect(&mut s);
    let before = s.project_json().unwrap();
    let p = s.catalog_plan(request()).unwrap();
    let error = s
        .run_acquisition(p, JobRequest::default(), paid("survey"))
        .err()
        .unwrap();
    assert!(error.to_string().contains("footprint misses"), "{error}");
    assert_eq!(server.requests().len(), 1, "Earth Search metadata only");
    assert_eq!(before, s.project_json().unwrap());
    requester_pays::FIXTURE.set(None);
}

#[test]
fn landsat_stopping_the_final_publication_keeps_the_project_unchanged() {
    let _server = fixture(false);
    let mut s = boulder();
    connect(&mut s);
    let before = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    let p = s.catalog_plan(request()).unwrap();
    let prepared = s
        .begin_acquisition(p, JobRequest::default(), paid("survey"))
        .unwrap()
        .into_new()
        .unwrap()
        .prepare()
        .unwrap();
    // Simulate the document lifecycle winning the gate after the last
    // network check. No job cancellation flag is set in this race.
    prepared.publication.as_ref().unwrap().stop();
    assert!(s.commit_acquisition(prepared).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label().map(str::to_owned), undo);
    assert!(s.list_layers().is_empty());
    requester_pays::FIXTURE.set(None);
}

#[test]
fn landsat_boulder_calibration_quality_and_lineage() {
    let server = fixture(false);
    let mut s = boulder();
    connect(&mut s);
    let p = s.catalog_plan(request()).unwrap();
    let outcome = s
        .run_acquisition(p, JobRequest::default(), paid("survey"))
        .unwrap()
        .into_new()
        .unwrap();
    assert!(server.requests().len() >= 9);
    let snapshot = &outcome.snapshot;
    let raw = serde_json::to_string(snapshot).unwrap();
    assert!(!raw.contains("AKIA") && !raw.contains("zzzzzz") && !raw.contains("authorization"));
    assert!(raw.contains("U.S. Geological Survey"));
    let im = snapshot.imagery.as_ref().unwrap();
    let record = &im.scenes[0];
    let l = record.landsat.as_ref().unwrap();
    assert_eq!(l.platform, "landsat-9");
    assert_eq!(l.product_id, "LC09_L2SP_033032_20261227_20261228_02_T1");
    assert_eq!(l.footprint.len(), 5);
    assert_eq!(
        record.datetime.as_deref(),
        Some("2026-12-27T17:37:29.618441Z")
    );
    assert_eq!(record.assets.len(), 4);
    assert!(
        record
            .assets
            .iter()
            .all(|a| a.href.starts_with(&format!("https://{LANDSAT_HOST}/")))
    );
    let path = composite_path(&s, &outcome.layer.id);
    let row = (0..18).map(|x| pixel(&path, x, 5)).collect::<Vec<_>>();
    assert_eq!(row.iter().filter(|p| p[3] > 0).count(), 4, "{row:?}");
    assert!(row.iter().all(|p| *p == [19, 47, 75, 255] || *p == [0; 4]));
    assert!(
        l.valid_pixels.unwrap() > 0 && l.valid_pixels.unwrap() < im.grid.width * im.grid.height
    );
    assert!(s.undo_label().unwrap().contains("Landsat"));
    requester_pays::FIXTURE.set(None);
}

#[test]
fn landsat_declared_distribution_and_item_scale_are_not_guessed() {
    let _offline = carto_data::http::NetworkDenied::enter();
    let s = boulder();
    let descriptor = s.catalog_describe(LANDSAT_DATASET).unwrap();
    let c = descriptor.service.unwrap().stac.unwrap();
    let mut item: serde_json::Value = serde_json::from_str(ITEM).unwrap();
    item["assets"]["green"]["raster:bands"][0]["scale"] = serde_json::json!(0.00003);
    let ok = crate::stac::scene_candidate(item.as_object().unwrap(), &c).unwrap();
    assert_eq!(ok.assets[1].radiometry.as_ref().unwrap().scale, 0.00003);
    assert_eq!(ok.assets[0].radiometry.as_ref().unwrap().scale, 0.0000275);
    assert!(ok.thumbnail.is_none());
    for (pointer, change) in [
        (
            "/assets/red/href",
            serde_json::json!("https://other.test/r.tif?key=private-example"),
        ),
        (
            "/assets/green/storage:requester_pays",
            serde_json::json!(false),
        ),
        (
            "/assets/qa_pixel/storage:region",
            serde_json::json!("us-east-2"),
        ),
        ("/assets/qa_pixel", serde_json::Value::Null),
        ("/properties/platform", serde_json::json!("landsat-8")),
        ("/id", serde_json::json!("private-example")),
    ] {
        let mut bad = item.clone();
        *bad.pointer_mut(pointer).unwrap() = change;
        let error = crate::stac::scene_candidate(bad.as_object().unwrap(), &c).unwrap_err();
        assert!(!error.to_string().contains("private-example"));
    }
}

pub(super) fn approved_live_pinned() {
    let Ok(payer) = std::env::var("CARTO_LANDSAT_PAY_WITH") else {
        eprintln!("Unmet: no explicit payer approval. No AWS requests sent.");
        return;
    };
    let mut s = boulder();
    let store =
        crate::FileCredentialStore::open(crate::FileCredentialStore::default_path()).unwrap();
    s.set_credential_store(Some(Arc::new(store)));
    let mut req = request();
    req.credential = CredentialRef::Profile {
        profile_id: payer.clone(),
    };
    let plan = s.catalog_plan(req).unwrap();
    let added = s
        .run_acquisition(plan, JobRequest::default(), paid(&payer))
        .unwrap()
        .into_new()
        .unwrap();
    let record = &added.snapshot.imagery.unwrap().scenes[0];
    assert_eq!(record.item_id, SCENE);
    assert!(record.landsat.as_ref().unwrap().valid_pixels.unwrap() > 0);
}
