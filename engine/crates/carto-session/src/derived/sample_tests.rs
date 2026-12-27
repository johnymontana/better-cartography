use super::*;
use crate::{
    InvokeRequest, Outcome,
    capabilities::conformance::{assert_inspect_matches, invoke_approved},
};
use carto_core::raster_preparation::{RasterSampling, RasterScaling};
use carto_core::raster_sampling::{FieldCollision, MissingSample};
use serde_json::json;

fn write_source(path: &std::path::Path, first: f32) {
    carto_data::raster::write_float32_geotiff(
        path,
        2,
        2,
        [0., 1., 0., 2., 0., -1.],
        &carto_data::raster::crs_wkt("EPSG:4326").unwrap(),
        &[first, 5., -2., -9999.],
        -9999.,
    )
    .unwrap();
}
fn fixture() -> (Session, DerivedRequest, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let vector = dir.path().join("points.geojson");
    std::fs::write(&vector,r#"{"type":"FeatureCollection","features":[
    {"type":"Feature","properties":{"code":"a","dem_value":77},"geometry":{"type":"Point","coordinates":[0.5,1.5]}},
    {"type":"Feature","properties":{"code":"b","dem_value":78},"geometry":{"type":"Point","coordinates":[0.5,0.5]}},
    {"type":"Feature","properties":{"code":"c","dem_value":79},"geometry":{"type":"Point","coordinates":[1.5,0.5]}},
    {"type":"Feature","properties":{"code":"d","dem_value":80},"geometry":{"type":"Point","coordinates":[5,8]}}
    ]}"#).unwrap();
    let raster = dir.path().join("height.tif");
    write_source(&raster, 0.);
    let mut s = Session::new("Raster points");
    let source = s.import_vector(&vector, None).unwrap().id.parse().unwrap();
    let raster = s.import_raster(&raster, None).unwrap().id.parse().unwrap();
    let options = SampleOptions {
        raster,
        band: 1,
        sampling: RasterSampling::Nearest,
        scaling: RasterScaling::Apply,
        prefix: "dem".into(),
        collision: FieldCollision::Suffix,
    };
    (
        s,
        DerivedRequest {
            source,
            key_column: "code".into(),
            keys: None,
            name: "Elevation points".into(),
            replace: None,
            repair: false,
            process: None,
            sample: Some(options),
        },
        dir,
    )
}

#[test]
fn sampled_attributes_preserve_keys_and_detect_stale_inputs() {
    let (mut s, r, dir) = fixture();
    let mut rejected = r.clone();
    rejected.sample.as_mut().unwrap().collision = FieldCollision::Reject;
    assert!(s.derived_estimate(rejected.clone()).is_err());
    assert!(s.derived_prepare(rejected).is_err());
    let report = s.derived_prepare(r.clone()).unwrap();
    let samples = report.sample.as_ref().unwrap();
    assert_eq!(
        samples.recipe.fields,
        ["dem_2_value", "dem_2_valid", "dem_2_reason"]
    );
    assert_eq!(samples.valid, 2);
    assert_eq!(samples.rows[0].value, Some(0.));
    assert_eq!(samples.rows[1].value, Some(-2.));
    assert_eq!(samples.rows[2].reason, Some(MissingSample::Nodata));
    assert_eq!(samples.rows[3].reason, Some(MissingSample::OutsideCoverage));
    assert_eq!(s.list_layers().len(), 2);
    let result = s.derived_apply(&report).unwrap();
    assert_eq!(s.project().schema_version, 28);
    let schema = serde_json::to_value(carto_core::schema::project()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let mut encoded = serde_json::to_value(s.project()).unwrap();
    assert!(validator.is_valid(&encoded));
    encoded["schema_version"] = 26.into();
    assert!(!validator.is_valid(&encoded));
    assert!(Project::from_json(&encoded.to_string()).is_err());
    s.undo().unwrap();
    assert_eq!(s.list_layers().len(), 2);
    s.redo().unwrap();
    let path = dir.path().join("points.bcarto");
    s.save_package(&path).unwrap();
    drop(s);
    let mut s = Session::open_package(&path).unwrap();
    let saved = s.derived_list().unwrap().pop().unwrap();
    assert_eq!(saved.request.sample, r.sample);
    assert_eq!(saved.sample.as_ref(), Some(&samples.recipe));
    assert!(!saved.stale);
    let table = carto_data::quote_ident(
        &extract_input(s.project().layer(result.layer).unwrap(), "code")
            .unwrap()
            .table,
    );
    let count:u64=s.database().unwrap().conn().query_row(&format!("SELECT count(*) FROM {table} WHERE (code='a' AND dem_value=77 AND dem_2_value=0 AND dem_2_valid AND dem_2_reason IS NULL) OR (code='d' AND dem_2_value IS NULL AND NOT dem_2_valid AND dem_2_reason='outside_coverage')"),[],|r|r.get(0)).unwrap();
    assert_eq!(count, 2);
    let pending = s
        .capture_derived(saved.request.clone())
        .unwrap()
        .prepare(Arc::default())
        .unwrap();
    write_source(&dir.path().join("height.tif"), 15.);
    assert!(s.insert_derived(pending).is_err());
    assert!(s.derived_list().unwrap()[0].stale);
    let updated = s.derived_prepare(saved.request).unwrap();
    assert_eq!(updated.changed, 1);
    assert_eq!(s.derived_apply(&updated).unwrap().layer, result.layer);
    assert!(!s.derived_list().unwrap()[0].stale);
    s.undo().unwrap();
    assert!(s.derived_list().unwrap()[0].stale);
}

#[test]
fn raster_samples_through_the_registry() {
    let (mut s, mut request, _dir) = fixture();
    assert_eq!(
        s.take_change_events().len(),
        2,
        "vector and raster fixture imports"
    );
    request.keys = Some(vec!["a".into(), "b".into()]);
    let estimate = s.derived_estimate(request.clone()).unwrap();
    let report = s.derived_prepare(request.clone()).unwrap();
    let args = json!({"request":request});
    assert_inspect_matches(
        &mut s,
        "data.derived.describe",
        args.clone(),
        json!(estimate),
    );
    assert_inspect_matches(&mut s, "data.derived.preview", args, json!(report));
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new("data.derived.apply", json!({"report":report})),
    );
    assert!(
        matches!(outcome, Outcome::Success { .. }),
        "{}",
        outcome.to_json()
    );
    let raster = request.sample.as_ref().unwrap().raster;
    s.set_layer_locked(&raster.to_string(), true).unwrap();
    assert!(s.capture_derived(request.clone()).is_err());
    s.set_layer_locked(&raster.to_string(), false).unwrap();
    let capture = s.capture_derived(request).unwrap();
    assert!(matches!(
        capture.prepare(Arc::new(AtomicBool::new(true))),
        Err(SessionError::Cancelled)
    ));
    assert_eq!(s.list_layers().len(), 3);
}
