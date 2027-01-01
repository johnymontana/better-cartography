use super::*;
use crate::{
    InvokeRequest, Outcome,
    capabilities::conformance::{
        assert_inspect_matches, assert_reads_every_argument, invoke_approved,
    },
};
use serde_json::json;

fn fixture() -> (Session, tempfile::TempDir, RasterRequest) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("source.tif");
    carto_data::raster::test_rasters::write_gradient(&src);
    let mut s = Session::new("Prepared raster");
    let source = s.import_raster(&src, None).unwrap().id.parse().unwrap();
    let request = RasterRequest {
        source,
        name: "Cutout".into(),
        bands: vec![1],
        target_epsg: 4326,
        origin: [4., 28.],
        resolution: [0.125, 0.125],
        size: [32, 32],
        polygon: None,
        categorical: false,
        resampling: Some(RasterSampling::Nearest),
        datatype: RasterPrecision::Float32,
        scaling: RasterScaling::Preserve,
        nodata: -9999.,
        write_mask: true,
    };
    (s, dir, request)
}

#[test]
fn raster_round_trip_and_atomic_delivery() {
    let (mut s, dir, r) = fixture();
    let preview = s.raster_preview(r.clone(), Arc::default()).unwrap();
    assert_eq!(preview.recipe.valid_pixels, 1024);
    let id = s.raster_apply(preview.clone(), Arc::default()).unwrap();
    assert!(s.raster_apply(preview.clone(), Arc::default()).is_err());
    assert_eq!(s.list_layers().len(), 2);
    s.undo().unwrap();
    assert_eq!(s.list_layers().len(), 1);
    s.redo().unwrap();
    let package = dir.path().join("map.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    let mut reopened = Session::open_package(&package).unwrap();
    let inspect = || {
        reopened
            .raster_review()
            .inspect(&AtomicBool::default())
            .unwrap()
    };
    let saved = inspect();
    assert_eq!(saved[0].recipe, preview.recipe);
    assert!(!saved[0].stale);
    fs::remove_file(dir.path().join("source.tif")).unwrap();
    assert!(inspect()[0].stale);
    let dst = dir.path().join("delivered.tif");
    assert!(reopened.export_prepared_raster(id, &dst).unwrap());
    assert!(reopened.export_prepared_raster(id, &dst).is_err());
    assert!(
        reopened
            .export_prepared_raster(id, &package.join("unexpected.tif"))
            .is_err()
    );
    assert_eq!(
        digest(&dst, &AtomicBool::default()).unwrap().0,
        preview.recipe.output_sha256
    );
    let facts = worker::inspect(&dst).unwrap();
    assert_eq!(facts.affine, r.affine());
    assert_eq!(facts.size, r.size);
}

#[test]
fn raster_cancel_lock_and_stale_preserve_results() {
    let (mut s, dir, r) = fixture();
    let source = r.source.to_string();
    let stop = Arc::new(AtomicBool::default());
    let capture = s
        .capture_raster(r.clone(), stop.clone(), Arc::default())
        .unwrap();
    stop.store(true, Ordering::Release);
    assert!(matches!(capture.prepare(), Err(SessionError::Cancelled)));
    let preview = s.raster_preview(r.clone(), Arc::default()).unwrap();
    let mut forged = preview.clone();
    forged.ranges[0][0] = -1000.;
    assert!(s.raster_apply(forged, Arc::default()).is_err());
    let id = s.raster_apply(preview, Arc::default()).unwrap();
    let before = s.project().layers.clone();
    let capture = || {
        s.capture_raster(r.clone(), Arc::default(), Arc::default())
            .unwrap()
            .prepare()
            .unwrap()
    };
    let staged = capture();
    let stale = capture();
    fs::write(dir.path().join("source.tif"), b"replaced").unwrap();
    assert!(s.insert_prepared_raster(staged).is_err());
    assert!(s.raster_review().inspect(&AtomicBool::default()).unwrap()[0].stale);
    assert_eq!(before, s.project().layers);
    s.set_layer_locked(&source, true).unwrap();
    assert!(s.insert_prepared_raster(stale).is_err());
    assert!(s.capture_raster(r, Arc::default(), Arc::default()).is_err());
    s.export_prepared_raster(id, &dir.path().join("intact.tif"))
        .unwrap();
}

#[test]
fn raster_preparation_registry() {
    let (mut s, dir, r) = fixture();
    assert_eq!(s.take_change_events().len(), 1, "one fixture import");
    let args = json!({"request":r});
    let info = s.raster_input(r.source).unwrap();
    let estimate = s.raster_estimate(r.clone()).unwrap();
    let review = s.raster_preview(r.clone(), Arc::default()).unwrap();
    assert_inspect_matches(&mut s, "data.raster.list", json!({}), json!([]));
    for (id, args, value) in [
        ("data.raster.get", json!({"layer_id":r.source}), json!(info)),
        ("data.raster.describe", args.clone(), json!(estimate)),
        ("data.raster.preview", args, json!(review)),
    ] {
        assert_inspect_matches(&mut s, id, args.clone(), value);
        assert_reads_every_argument(&mut s, id, args);
    }
    let result = invoke_approved(
        &mut s,
        InvokeRequest::new("data.raster.apply", json!({"report":review})),
    );
    let Outcome::Success { result: layer, .. } = &result else {
        panic!("{}", result.to_json())
    };
    let path = dir.path().join("export.tif");
    let before = s.revision();
    let export = InvokeRequest::new("data.raster.export", json!({"layer_id":layer,"path":path}));
    assert!(matches!(
        s.invoke(export.clone()),
        Outcome::NeedsApproval { .. }
    ));
    assert!(!path.exists());
    let outcome = invoke_approved(&mut s, export);
    let Outcome::Success {
        result, revision, ..
    } = &outcome
    else {
        panic!("{}", outcome.to_json())
    };
    assert_eq!(*revision, before);
    assert_eq!(s.revision(), before);
    assert_eq!(result, &json!(true));
    assert!(path.metadata().unwrap().len() > 0);
    assert_reads_every_argument(
        &mut s,
        "data.raster.export",
        json!({"layer_id":layer,"path":dir.path().join("checked.tif")}),
    );
    let report = s.raster_preview(r, Arc::default()).unwrap();
    assert_reads_every_argument(&mut s, "data.raster.apply", json!({"report":report}));
}

#[test]
fn worldcover_reprojection_preserves_checkerboard_legend_and_raw_export() {
    let _offline = carto_data::http::NetworkDenied::enter();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("classes.tif");
    carto_data::raster_crop::write_worldcover(
        &src,
        [0., 2. / 12000.],
        [2, 2],
        vec![10, 80, 80, 10],
    )
    .unwrap();
    let mut s = Session::new("Class grid");
    let id = s.import_raster(&src, None).unwrap().id.parse().unwrap();
    let edition = carto_catalog::land_cover::legend("worldcover.map-2021-v200").unwrap();
    let legend = ClassLegend {
        dataset_id: edition.id.clone(),
        classes: edition.classes.clone(),
    };
    let mut snapshot = crate::art::attribution_tests::snapshot(&edition.id);
    snapshot.class_legend = Some(legend.clone());
    s.project.layer_mut(id).unwrap().source = Some(LayerSource::Catalog {
        snapshot: json!(snapshot),
    });
    // Input cell edges are 1/12000 degree apart. At the equator this
    // projects to 9.2766 m. Split each into four Web Mercator pixels.
    let half = 111_319.490_793_273_57 / 24_000.;
    let mut request = RasterRequest {
        source: id,
        name: "Projected classes".into(),
        bands: vec![1],
        target_epsg: 3857,
        origin: [0., 4. * half],
        resolution: [half, half],
        size: [4, 4],
        polygon: None,
        categorical: false,
        resampling: Some(RasterSampling::Bilinear),
        datatype: RasterPrecision::UInt8,
        scaling: RasterScaling::Preserve,
        nodata: 0.,
        write_mask: true,
    };
    assert!(s.raster_estimate(request.clone()).is_err());
    assert!(s.raster_preview(request.clone(), Arc::default()).is_err());
    request.categorical = true;
    assert!(s.raster_preview(request.clone(), Arc::default()).is_err());
    request.resampling = Some(RasterSampling::Nearest);
    request.nodata = 95.; // A valid legend code even though absent from this crop.
    assert!(s.raster_estimate(request.clone()).is_err());
    request.nodata = 0.;
    let preview = s.raster_preview(request.clone(), Arc::default()).unwrap();
    assert_eq!(preview.recipe.valid_pixels, 16);
    assert_eq!(preview.recipe.class_legend.as_ref(), Some(&legend));
    let mut forged = preview.clone();
    forged.recipe.class_legend = None;
    assert!(s.raster_apply(forged, Arc::default()).is_err());
    let projected = s.raster_apply(preview, Arc::default()).unwrap();
    let package = dir.path().join("cover.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    let mut reopened = Session::open_package(&package).unwrap();
    let layer = reopened.project().layer(projected).unwrap();
    assert_eq!(class_legend(layer), Some(legend.clone()));
    assert_eq!(
        reopened
            .layer_source(&projected.to_string())
            .unwrap()
            .unwrap()
            .snapshot,
        snapshot
    );
    let LayerKind::Raster { style, .. } = &layer.kind else {
        panic!("raster expected")
    };
    assert_eq!(Some(style), legend.style().as_ref());
    let exported = dir.path().join("exported.tif");
    reopened
        .export_prepared_raster(projected, &exported)
        .unwrap();
    let raw = carto_data::RasterReader::open_geotiff(&exported)
        .unwrap()
        .read_window(
            "EPSG:3857",
            request.extent(),
            4,
            4,
            &[1],
            carto_core::Resampling::Nearest,
            true,
        )
        .unwrap();
    assert_eq!(
        raw.bands[0],
        [
            10., 10., 80., 80., 10., 10., 80., 80., 80., 80., 10., 10., 80., 80., 10., 10.
        ]
    );
    request.source = projected;
    request.categorical = false;
    assert!(reopened.raster_estimate(request.clone()).is_err());
    request.categorical = true;
    let again = reopened.raster_preview(request, Arc::default()).unwrap();
    assert_eq!(again.recipe.class_legend, Some(legend));
}
