//! #605: actual source/geometry facts through import, replay and query invoke.
use super::tests::*;
use crate::capabilities::conformance::invoke_approved;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{JobRequest, Session};
use serde_json::{Value, json};

fn missing_crs_shapefile(directory: &std::path::Path) -> std::path::PathBuf {
    use gdal::vector::{Feature, Geometry, LayerAccess, LayerOptions};
    let path = directory.join("unreferenced.shp");
    let driver = gdal::DriverManager::get_driver_by_name("ESRI Shapefile").unwrap();
    let mut dataset = driver.create_vector_only(&path).unwrap();
    let layer = dataset
        .create_layer(LayerOptions {
            name: "unreferenced",
            srs: None,
            ty: gdal::vector::OGRwkbGeometryType::wkbPoint,
            ..Default::default()
        })
        .unwrap();
    let mut feature = Feature::new(layer.defn()).unwrap();
    feature
        .set_geometry(Geometry::from_wkt("POINT (1 2)").unwrap())
        .unwrap();
    feature.create(&layer).unwrap();
    drop(feature);
    dataset.close().unwrap();
    assert!(!path.with_extension("prj").exists());
    assert!(carto_data::vector_crs(&path).is_none());
    path
}

fn result(session: &mut Session, operation: &str, arguments: Value, key: Option<&str>) -> Value {
    let outcome = invoke_approved(
        session,
        InvokeRequest::new(operation, arguments).with_idempotency_key(key.map(str::to_owned)),
    );
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

#[test]
fn missing_crs_warning_names_the_actually_applied_fallback_and_survives_keyed_replay() {
    for operation in ["data.file.import", "data.vector.import"] {
        let directory = tempfile::tempdir().unwrap();
        let source = missing_crs_shapefile(directory.path());
        let mut session = Session::new("Diagnosed import");
        let arguments = json!({"path":source});
        let imported = result(&mut session, operation, arguments.clone(), Some("once"));
        assert_eq!(imported["kind"], "vector");
        assert_eq!(imported["import_diagnostics"]["source_crs"], Value::Null);
        assert_eq!(imported["import_diagnostics"]["applied_crs"], "EPSG:4326");
        assert_eq!(
            imported["import_diagnostics"]["warnings"],
            json!([{"code":"assumed_crs", "crs":"EPSG:4326"}])
        );
        assert_eq!(
            imported["import_diagnostics"]["geometry"]["retained_rows"],
            1
        );
        assert_eq!(
            imported["import_diagnostics"]["geometry"]["dropped_source_features"],
            Value::Null
        );
        let before = session.project_json().unwrap();
        // Deleting the actual source proves retry returns original recorded
        // facts, rather than opening it again or manufacturing a clean result.
        std::fs::remove_file(&source).unwrap();
        let replay = result(&mut session, operation, arguments, Some("once"));
        assert_eq!(replay["import_diagnostics"], imported["import_diagnostics"]);
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.list_layers().len(), 1);
        session.undo().unwrap();
        assert!(session.list_layers().is_empty());
        session.redo().unwrap();
        assert_eq!(session.list_layers().len(), 1);
    }
}

#[test]
fn standalone_missing_crs_is_unknown_and_geojson_format_default_is_not_a_fallback() {
    let directory = tempfile::tempdir().unwrap();
    let source = missing_crs_shapefile(directory.path());
    let database = directory.path().join("standalone.duckdb");
    let mut session = Session::new("Standalone diagnosis");
    let imported = result(
        &mut session,
        "data.database.import",
        json!({"path":source,"database":database}),
        Some("standalone"),
    );
    assert_eq!(
        imported["import_diagnostics"]["warnings"],
        json!([{"code":"missing_source_crs"}])
    );
    assert_eq!(imported["import_diagnostics"]["applied_crs"], Value::Null);
    assert_eq!(session.revision(), 0);
    let geojson = places(directory.path());
    let document = session
        .import_vector_diagnosed_job(&geojson, None, JobRequest::default())
        .unwrap()
        .into_new()
        .unwrap();
    let diagnostics = document.import_diagnostics.unwrap();
    assert_eq!(diagnostics.source_crs.as_deref(), Some("EPSG:4326"));
    assert!(
        !diagnostics
            .warnings
            .iter()
            .any(|warning| matches!(warning, carto_data::ImportWarning::AssumedCrs { .. }))
    );
}

#[test]
fn geometry_diagnostics_report_retained_invalid_null_and_empty_observations() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("geometry.geojson");
    std::fs::write(&source, r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"n":1},"geometry":{"type":"Polygon","coordinates":[[[0,0],[2,2],[0,2],[2,0],[0,0]]]}},
        {"type":"Feature","properties":{"n":2},"geometry":null},
        {"type":"Feature","properties":{"n":3},"geometry":{"type":"Polygon","coordinates":[]}},
        {"type":"Feature","properties":{"n":4},"geometry":{"type":"Point","coordinates":[1,1]}}
    ]}"#).unwrap();
    let mut session = Session::new("Retained geometry facts");
    let imported = result(
        &mut session,
        "data.vector.import",
        json!({"path":source}),
        None,
    );
    // Inspect the retained rows, including a known valid point. The categories
    // are observations of the actual reader/GEOS path, not source JSON shapes:
    // this pinned reader normalizes the input empty polygon to a retained NULL.
    let (table, geometry, _) = session
        .layer_table(imported["id"].as_str().unwrap())
        .unwrap();
    let sql = format!(
        "SELECT n, {g} IS NULL, {g} IS NOT NULL AND ST_IsEmpty({g}), \
         {g} IS NOT NULL AND NOT ST_IsValid({g}) FROM {t} ORDER BY n",
        g = carto_data::quote_ident(geometry),
        t = carto_data::quote_ident(table),
    );
    let observed: Vec<(i64, bool, bool, bool)> = session
        .db
        .as_ref()
        .unwrap()
        .conn()
        .prepare(&sql)
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        observed,
        [
            (1, false, false, true),  // retained invalid bow-tie
            (2, true, false, false),  // null does not count as invalid/empty
            (3, true, false, false),  // input empty polygon retained as NULL
            (4, false, false, false), // valid nonempty control
        ]
    );
    let nulls = observed.iter().filter(|row| row.1).count();
    let empty = observed.iter().filter(|row| row.2).count();
    let invalid = observed.iter().filter(|row| row.3).count();
    let facts = &imported["import_diagnostics"]["geometry"];
    assert_eq!(facts["retained_rows"], observed.len());
    assert_eq!(facts["invalid_geometries"], invalid);
    assert_eq!(facts["null_geometries"], nulls);
    assert_eq!(facts["empty_geometries"], empty);
    assert_eq!(facts["dropped_source_features"], Value::Null);
    let table = session
        .describe_layer(imported["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        table.row_count, 4,
        "diagnosis must not drop invalid features"
    );
    let warnings = imported["import_diagnostics"]["warnings"]
        .as_array()
        .unwrap();
    assert!(warnings.contains(&json!({"code":"invalid_geometries_retained","count":invalid})));
    assert!(warnings.contains(&json!({"code":"null_geometries_retained","count":nulls})));
    assert_eq!((invalid, nulls, empty), (1, 2, 0));
    assert!(
        !warnings
            .iter()
            .any(|warning| warning["code"] == "empty_geometries_retained"),
        "zero observed empties must not create a warning"
    );
}

#[test]
fn external_query_invoke_returns_the_bounded_v2_envelope_without_a_project_edit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("query.duckdb");
    drop(carto_data::Database::open(&path).unwrap());
    let mut session = Session::new("Bounded inspection");
    let before = session.project_json().unwrap();
    let queried = result(
        &mut session,
        "data.database.query",
        json!({"database":path,"query":"SELECT i FROM range(1002) q(i) ORDER BY i"}),
        None,
    );
    assert_eq!(queried["returned_rows"], 1000);
    assert_eq!(queried["rows"].as_array().unwrap().len(), 1000);
    assert_eq!(queried["truncated"], true);
    assert_eq!(queried["truncation_reason"], "rows");
    assert_eq!(queried["rows"][999], json!({"i":999}));
    let precision = result(
        &mut session,
        "data.database.query",
        json!({"database":path,"query":"SELECT i, CASE WHEN i = 0 THEN CAST('1.50000000000000000000' AS DECIMAL(38,20)) ELSE CAST('1.00000000000000000001' AS DECIMAL(38,20)) END AS n FROM range(3) q(i) ORDER BY i"}),
        None,
    );
    assert_eq!(precision["rows"], json!([{"i":0,"n":1.5}]));
    assert_eq!(precision["returned_rows"], 1);
    assert_eq!(precision["truncated"], true);
    assert_eq!(precision["truncation_reason"], "numeric_precision");
    assert_eq!(
        precision["result_bytes"],
        serde_json::to_vec(&precision["rows"]).unwrap().len()
    );
    assert_eq!(session.project_json().unwrap(), before);
    assert!(session.take_change_events().is_empty());
    assert_eq!(
        crate::capabilities::find("data.database.query")
            .unwrap()
            .version,
        2
    );
}

#[test]
fn external_query_invoke_omits_numbers_the_swift_carrier_would_change() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("query.duckdb");
    drop(carto_data::Database::open(&path).unwrap());
    let mut session = Session::new("Faithful numeric inspection");
    let before = session.project_json().unwrap();
    for (expression, admitted) in [
        ("9223372036854775807::UBIGINT", true),
        ("9223372036854775808::UBIGINT", false),
        ("18446744073709551615::UBIGINT", false),
        ("CAST('-0.0' AS DOUBLE)", false),
        ("CAST('0.0' AS DOUBLE)", true),
    ] {
        let queried = result(
            &mut session,
            "data.database.query",
            json!({"database":path,"query":format!("SELECT {{'values':[{{'n':{expression}}}]}} AS nested")}),
            None,
        );
        assert_eq!(queried["truncated"], !admitted);
        assert_eq!(queried["returned_rows"], usize::from(admitted));
        assert_eq!(
            queried["rows"].as_array().unwrap().len(),
            usize::from(admitted)
        );
        if admitted {
            assert!(queried["truncation_reason"].is_null());
            let number = &queried["rows"][0]["nested"]["values"][0]["n"];
            if expression.ends_with("::UBIGINT") {
                assert_eq!(number.as_u64(), Some(i64::MAX as u64));
            } else {
                assert_eq!(number.as_f64().unwrap().to_bits(), 0.0_f64.to_bits());
            }
        } else {
            assert_eq!(queried["truncation_reason"], "numeric_precision");
            assert_eq!(queried["result_bytes"], 2);
        }
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.revision(), 0);
        assert!(session.jobs().list().is_empty());
        assert!(session.take_change_events().is_empty());
    }
}
