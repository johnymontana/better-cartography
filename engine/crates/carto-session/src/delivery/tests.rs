use super::*;
use crate::FeatureOverridePatch;
use carto_data::delivery::{CsvGeometry, DataFormat};
use serde_json::{Value, json};

fn fixture() -> (Session, tempfile::TempDir, DataExportRequest) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.geojson");
    std::fs::write(&path,r#"{"type":"FeatureCollection","features":[
    {"type":"Feature","properties":{"code":"001","label":"North","n":1},"geometry":{"type":"Point","coordinates":[-110,43]}},
    {"type":"Feature","properties":{"code":"002","label":"南","n":null},"geometry":{"type":"Point","coordinates":[-111,44]}}]}"#).unwrap();
    let mut s = Session::new("Data export");
    let id = s.import_vector(&path, None).unwrap().id;
    let request=serde_json::from_value(json!({"format":"geojson","discard_zm":false,"layers":[{
        "layer_id":id,"name":"places","fields":[{"source":"code","name":"identifier"},{"source":"label","name":"name"},{"source":"n","name":"n"}]
    }]})).unwrap();
    (s, dir, request)
}

#[test]
fn source_coordinates_survive_display_edits() {
    let (mut s, dir, mut request) = fixture();
    request.layers[0].row_ids = Some(vec![1]);
    s.feature_override_set(
        &request.layers[0].layer_id,
        "1",
        None,
        FeatureOverridePatch {
            offset_pt: Some([15., -10.]),
            ..Default::default()
        },
    )
    .unwrap();
    let revision = s.revision();
    let prepared = s.prepare_data_export(request.clone()).unwrap();
    let report = prepared.report();
    assert_eq!(report.layers[0].rows, 1);
    assert_eq!(report.layers[0].fields[2].nulls, 1);
    let path = dir.path().join("features.geojson");
    let token = report.review.clone();
    let written = s
        .publish_data_export(prepared.stage(&token, &path, false).unwrap())
        .unwrap();
    assert_eq!(written.review, token);
    let data: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let feature = &data["features"][0];
    assert_eq!(
        feature["properties"],
        json!({"identifier":"002","name":"南","n":null})
    );
    assert_eq!(feature["geometry"]["coordinates"], json!([-111., 44.]));
    request.format = DataFormat::Csv;
    request.csv = Some(CsvGeometry::Xy);
    request.target_crs = Some("EPSG:3857".into());
    let prepared = s.prepare_data_export(request).unwrap();
    assert!(prepared.report().layers[0].operation.is_some());
    let token = prepared.report().review.clone();
    let path = dir.path().join("xy.csv");
    s.publish_data_export(prepared.stage(&token, &path, false).unwrap())
        .unwrap();
    let text = std::fs::read_to_string(path).unwrap();
    let fields: Vec<_> = text.lines().nth(1).unwrap().split(',').collect();
    assert_eq!(fields[2], r"\N");
    assert!((fields[3].parse::<f64>().unwrap() + 12_356_463.478).abs() < 0.001);
    assert!((fields[4].parse::<f64>().unwrap() - 5_465_442.183).abs() < 0.001);
    assert_eq!(s.revision(), revision);
}

#[test]
fn geographic_export_refuses_stale_and_cancelled_writes() {
    let (mut s, dir, request) = fixture();
    let path = dir.path().join("output.geojson");
    std::fs::write(&path, b"old").unwrap();
    let review = s.describe_data_export(request.clone()).unwrap().review;
    let prepare = |s: &Session| s.prepare_data_export(request.clone()).unwrap();
    assert!(prepare(&s).stage(&review, &path, false).is_err());
    assert!(prepare(&s).stage("wrong", &path, true).is_err());
    let token = Arc::new(AtomicBool::new(false));
    let candidate = s
        .capture_data_export(request.clone())
        .unwrap()
        .prepare(token.clone())
        .unwrap()
        .stage(&review, &path, true)
        .unwrap();
    token.store(true, Ordering::Release);
    assert!(s.publish_data_export(candidate).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    let candidate = prepare(&s).stage(&review, &path, true).unwrap();
    std::fs::write(&path, b"new").unwrap();
    assert!(s.publish_data_export(candidate).is_err());
    let candidate = prepare(&s).stage(&review, &path, true).unwrap();
    s.set_layer_locked(&request.layers[0].layer_id, true)
        .unwrap();
    assert!(s.publish_data_export(candidate).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    let current = prepare(&s);
    let token = current.report().review.clone();
    s.publish_data_export(current.stage(&token, &path, true).unwrap())
        .unwrap();
    assert!(
        std::fs::read_to_string(path)
            .unwrap()
            .contains("FeatureCollection")
    );
}

#[test]
fn export_row_filters_and_fields_are_explicit() {
    let (s, _dir, request) = fixture();
    let mut other = request.clone();
    other.layers[0].row_ids = Some(vec![1, 1]);
    assert!(s.describe_data_export(other.clone()).is_err());
    other.layers[0].row_ids = Some(vec![90]);
    assert!(s.describe_data_export(other).is_err());
    let mut other = request.clone();
    other.layers[0].fields[0].name = "NAME".into();
    assert!(s.describe_data_export(other).is_err());
    let mut other = request;
    other.target_crs = Some("EPSG:3857".into());
    assert!(s.describe_data_export(other).is_err());
}

#[test]
fn selected_derived_export_uses_its_stored_generation() {
    let (mut s, dir, mut request) = fixture();
    let extract=s.derived_prepare(serde_json::from_value(json!({
        "source":request.layers[0].layer_id,"name":"One site","key_column":"code","keys":["002"]
    })).unwrap()).unwrap();
    let result = s.derived_apply(&extract).unwrap();
    request.layers[0].layer_id = result.layer.to_string();
    let saved = s.prepare_data_export(request).unwrap();
    assert!(saved.report().layers[0].derived);
    assert_eq!(saved.report().layers[0].rows, 1);
    let review = saved.report().review.clone();
    let path = dir.path().join("derived.geojson");
    s.publish_data_export(saved.stage(&review, &path, false).unwrap())
        .unwrap();
    let data: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(data["features"][0]["properties"]["identifier"], "002");
}
