//! Exercise consent, sparse native-grid COG windows and an offline reopen
//! using generated pixels. No provider key, live request or paid transfer.
use super::*;
use crate::{ConnectionProfile, MemoryCredentialStore, Secret};
use carto_catalog::naip::{self, NaipProduct, NaipTile};
use carto_testkit::catalog::server::Resource;

const NORTH: [u8; 4] = [10, 40, 55, 179];
const SOUTH: [u8; 4] = [71, 85, 93, 211];

#[test]
fn naip_partial_coverage_blocks_each_survey_without_switching_years() {
    let _offline = carto_data::http::NetworkDenied::enter();
    let mut s = Session::new("Boulder");
    s.set_crs("EPSG:4326").unwrap();
    // Both surveyed pairs cover part of this rectangle at the western edge.
    let bounds = GeographicBounds {
        west: -105.3175,
        south: 39.999,
        east: -105.3125,
        north: 40.001,
    };
    for id in naip::IDS {
        let plan = s
            .catalog_plan(PlanRequest {
                dataset_id: id.into(),
                area: AreaKind::TypedBounds { bounds },
                layer_name: None,
                area_rule: Default::default(),
                clip: true,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        assert_eq!(plan.dataset_id, id);
        assert!(!plan.acquirable);
        assert!(plan.blockers.iter().any(|b| {
            matches!(b, Blocker::AreaUnsupported { reason } if reason.contains("leaves gaps"))
        }));
        let detail = plan.requested_detail.unwrap();
        assert!(detail.contains("outside footprints") && !detail.contains(", 0 outside"));
    }
}

fn seam_chip(tile: &NaipTile, north: bool) -> Resource {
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
    let [rows, cols] = tile.shape;
    let [x, y] = tile.origin_cm.map(|v| v as f64 / 100.);
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type_with_options::<u8, _>(&file, cols, rows, 4, &opts)
        .unwrap();
    ds.set_geo_transform(&[x, 0.3, 0., y, 0., -0.3]).unwrap();
    let srs = SpatialRef::from_epsg(26913).unwrap();
    ds.set_spatial_ref(&srs).unwrap();
    // Only the strips containing the Boulder request have data. Keep the
    // complete native dimensions and different origins of the two tiles.
    let (first_row, sample, etag) = if north {
        (rows - 2560, NORTH, "\"naip-2023-north\"")
    } else {
        (0, SOUTH, "\"naip-2023-south\"")
    };
    for (i, value) in sample.into_iter().enumerate() {
        ds.rasterband(i + 1)
            .unwrap()
            .write(
                (7168, first_row as isize),
                (512, 2560),
                &mut Buffer::new((512, 2560), vec![value; 512 * 2560]),
            )
            .unwrap();
    }
    ds.close().unwrap();
    Resource::new(std::fs::read(file).unwrap(), etag, "image/tiff")
}

#[test]
fn naip_payer_precedes_range_reads_and_reopen_retains_nir_and_survey() {
    let id = naip::IDS[0];
    let survey = naip::review(id, NaipProduct::Analytic, true).unwrap();
    let server = FaultServer::start();
    for (index, tile) in survey.priority.iter().enumerate() {
        server.set_resource(&format!("/{}", tile.key), seam_chip(tile, index == 0));
    }
    requester_pays::FIXTURE.set(Some(server.base_url()));
    let mut s = Session::new("NAIP");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(-105.29, 39.9965, -105.2895, 40.0035))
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
    let mut stale = plan.clone();
    stale.requested_detail = None;
    let err = s
        .run_acquisition(stale, JobRequest::default(), options("aerial"))
        .err()
        .unwrap();
    assert!(err.to_string().contains("survey coverage"), "{err}");
    assert!(s.job_list().is_empty());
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
    assert!(server.requests().len() >= 4);
    assert_eq!(outcome.snapshot.dataset_id, id);
    assert_eq!(outcome.snapshot.resolved_assets.len(), 2);
    for (asset, tile) in outcome
        .snapshot
        .resolved_assets
        .iter()
        .zip(&survey.priority)
    {
        assert_eq!(asset.item.as_ref().unwrap().id, tile.earth_id);
        assert_eq!(asset.location, tile.url());
        assert_eq!(asset.bbox, Some(tile.bounds()));
    }
    let snapshot = serde_json::to_string(&outcome.snapshot).unwrap();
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
    let path = composite_path(&reopened, layer);
    let ds = gdal::Dataset::open(&path).unwrap();
    let transform = ds.geo_transform().unwrap();
    let (_, height) = ds.raster_size();
    assert_eq!([transform[1], transform[5]], [0.3, -0.3]);
    assert_eq!(
        ds.rasterband(4).unwrap().color_interpretation(),
        gdal::raster::ColorInterpretation::Undefined
    );
    // Published southern edge of the northern 2023 tile, EPSG:26913.
    let first_south = ((transform[3] - 4_427_487.3) / 0.3).round() as usize;
    assert!((1..height).contains(&first_south));
    assert_eq!(pixel(&path, 5, 0), NORTH);
    assert_eq!(
        pixel(&path, 5, height / 2),
        NORTH,
        "northern tile wins overlap"
    );
    assert_eq!(pixel(&path, 5, first_south - 1), NORTH);
    assert_eq!(pixel(&path, 5, first_south), SOUTH);
    assert_eq!(pixel(&path, 5, height - 1), SOUTH);
}
