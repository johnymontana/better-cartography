//! Exercise consent, sparse native-grid COG windows and an offline reopen
//! using generated pixels. No provider key, live request or paid transfer.
use super::*;
use crate::{ConnectionProfile, MemoryCredentialStore, Secret};
use carto_catalog::naip::{self, NaipProduct};
use carto_testkit::catalog::server::Resource;

fn north_chip() -> Resource {
    use gdal::{
        DriverManager,
        raster::{Buffer, RasterCreationOptions},
        spatial_ref::SpatialRef,
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("chip.tif");
    let opts = RasterCreationOptions::from_iter([
        "TILED=YES",
        "SPARSE_OK=YES",
        "PHOTOMETRIC=RGB",
        "ALPHA=NO",
        "COMPRESS=DEFLATE",
    ]);
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type_with_options::<u8, _>(&file, 19849, 25179, 4, &opts)
        .unwrap();
    ds.set_geo_transform(&[473025., 0.3, 0., 4435041., 0., -0.3])
        .unwrap();
    let srs = SpatialRef::from_epsg(26913).unwrap();
    ds.set_spatial_ref(&srs).unwrap();
    // The requested rectangle lies 100 to 200 pixels from the NW corner.
    for (i, value) in [10_u8, 40, 55, 179].into_iter().enumerate() {
        ds.rasterband(i + 1)
            .unwrap()
            .write(
                (0, 0),
                (256, 256),
                &mut Buffer::new((256, 256), vec![value; 256 * 256]),
            )
            .unwrap();
    }
    ds.close().unwrap();
    Resource::new(std::fs::read(file).unwrap(), "\"naip-2023\"", "image/tiff")
}

#[test]
fn naip_payer_precedes_range_reads_and_reopen_retains_nir_and_survey() {
    let id = naip::IDS[0];
    let survey = naip::review(id, NaipProduct::Analytic, true).unwrap();
    let server = FaultServer::start();
    server.set_resource(&format!("/{}", survey.priority[0].key), north_chip());
    requester_pays::FIXTURE.set(Some(server.base_url()));
    let mut s = Session::new("NAIP");
    s.set_crs("EPSG:26913").unwrap();
    s.set_view_extent(Bbox::new(473055., 4434981., 473085., 4435011.))
        .unwrap();
    let request = || PlanRequest {
        dataset_id: id.into(),
        area: AreaKind::MapExtent,
        layer_name: None,
        area_rule: Default::default(),
        clip: true,
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    };
    assert!(!s.catalog_plan(request()).unwrap().acquirable);
    let store = MemoryCredentialStore::default();
    let profile = ConnectionProfile {
        profile_id: "aerial".into(),
        provider_profile: naip::PROFILE.into(),
    };
    let fake = || Secret::new(format!("AKIA{}:{}", "A".repeat(16), "z".repeat(40))).unwrap();
    assert!(store.set(profile.clone(), fake()).is_err());
    assert!(
        store
            .set_scoped(
                profile.clone(),
                fake(),
                Some(carto_catalog::LANDSAT_HOST.into())
            )
            .is_err()
    );
    store
        .set_scoped(profile, fake(), Some(naip::HOST.into()))
        .unwrap();
    s.set_credential_store(Some(Arc::new(store)));
    let plan = s.catalog_plan(request()).unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let options = |profile: &str| AcquisitionOptions {
        aws_payer: Some(profile.into()),
        ..Default::default()
    };
    for denied in [AcquisitionOptions::default(), options("other")] {
        let err = s
            .run_acquisition(plan.clone(), JobRequest::default(), denied)
            .err()
            .unwrap();
        assert!(err.to_string().contains("Requester Pays"), "{err}");
    }
    assert!(server.requests().is_empty());
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), options("aerial"))
        .unwrap()
        .into_new()
        .unwrap();
    assert!(server.requests().len() >= 2);
    let snapshot = serde_json::to_string(&outcome.snapshot).unwrap();
    assert!(snapshot.contains(&survey.priority[0].earth_id));
    assert!(snapshot.contains(&survey.policy));
    assert!(!snapshot.contains("AKIA") && !snapshot.contains("zzzzzzz"));
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("survey.bcarto");
    s.save_package(&package).unwrap();
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
    drop(s);
    requester_pays::FIXTURE.set(None);
    drop(server);
    let _offline = carto_data::http::NetworkDenied::enter();
    let reopened = Session::open_package(&package).unwrap();
    let layer = &outcome.layer.id;
    assert_eq!(
        reopened.layer_source(layer).unwrap().unwrap().snapshot,
        outcome.snapshot
    );
    assert_eq!(
        pixel(&composite_path(&reopened, layer), 5, 5),
        [10, 40, 55, 179]
    );
}
