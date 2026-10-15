//! #605: actual CLI output agrees with the shared bounded/diagnosed engine path.
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Output};

fn carto(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(arguments)
        .output()
        .unwrap()
}
fn ok(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
fn warnings(output: &Output) -> Vec<Value> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter_map(|line| line.strip_prefix("warning: "))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn sql_prints_only_retained_json_rows_and_an_explicit_truncation_warning() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("query.duckdb");
    drop(carto_data::Database::open(&database).unwrap());
    let output = carto(&[
        "sql",
        "--db",
        path(&database),
        "SELECT i FROM range(1002) q(i) ORDER BY i",
    ]);
    ok(&output);
    let rows: Vec<Value> = String::from_utf8(output.stdout.clone())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 1000);
    assert_eq!(rows[0], json!({"i":0}));
    assert_eq!(rows[999], json!({"i":999}));
    let notices = warnings(&output);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0]["code"], "query_truncated");
    assert_eq!(notices[0]["truncation_reason"], "rows");
    assert_eq!(notices[0]["returned_rows"], 1000);
    assert_eq!(
        notices[0]["result_bytes"],
        serde_json::to_vec(&rows).unwrap().len()
    );
    let failure = carto(&[
        "sql",
        "--db",
        path(&database),
        "SELECT error('Parser Error: user-controlled row')",
    ]);
    assert!(!failure.status.success());
    assert!(
        failure.stdout.is_empty(),
        "a query failure cannot publish a successful partial prefix"
    );
    assert!(warnings(&failure).is_empty());
}

#[test]
fn sql_numeric_precision_truncation_never_prints_rounded_decimal_or_overflow_data() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("precision.duckdb");
    drop(carto_data::Database::open(&database).unwrap());
    let prefix = carto(&[
        "sql",
        "--db",
        path(&database),
        "SELECT i, CASE WHEN i = 0 THEN CAST('1.50000000000000000000' AS DECIMAL(38,20)) ELSE CAST('1.00000000000000000001' AS DECIMAL(38,20)) END AS n FROM range(3) q(i) ORDER BY i",
    ]);
    ok(&prefix);
    let rows: Vec<Value> = String::from_utf8(prefix.stdout.clone())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows, [json!({"i":0,"n":1.5})]);
    let notices = warnings(&prefix);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0]["truncation_reason"], "numeric_precision");
    assert_eq!(notices[0]["returned_rows"], 1);
    assert_eq!(
        notices[0]["result_bytes"],
        serde_json::to_vec(&rows).unwrap().len()
    );
    for query in [
        "SELECT CAST('1.00000000000000000001' AS DECIMAL(38,20)) AS n",
        "SELECT CAST(repeat('9',400) AS BIGNUM) AS n",
        "SELECT CAST('1e400' AS JSON) AS n",
    ] {
        let output = carto(&["sql", "--db", path(&database), query]);
        ok(&output);
        assert!(output.stdout.is_empty(), "{query}");
        let notices = warnings(&output);
        assert_eq!(notices.len(), 1, "{query}");
        assert_eq!(
            notices[0]["truncation_reason"], "numeric_precision",
            "{query}"
        );
        assert_eq!(notices[0]["returned_rows"], 0);
        assert_eq!(notices[0]["result_bytes"], 2);
    }
    // This JSON underflow is normalized by DuckDB before query admission.
    // It must not claim that the unavailable original lexeme was rejected.
    let upstream_normalized = carto(&[
        "sql",
        "--db",
        path(&database),
        "SELECT CAST('1e-400' AS JSON) AS n",
    ]);
    ok(&upstream_normalized);
    assert_eq!(
        String::from_utf8(upstream_normalized.stdout.clone())
            .unwrap()
            .trim(),
        r#"{"n":0.0}"#
    );
    assert!(warnings(&upstream_normalized).is_empty());
}

#[test]
fn actual_unreferenced_shapefile_warns_through_add_and_standalone_import() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("missing_crs.shp");
    let fixture = carto_data::Database::open_in_memory().unwrap();
    fixture.execute_batch(&format!("COPY (SELECT ST_Point(1,2) AS geom) TO '{}' WITH (FORMAT GDAL, DRIVER 'ESRI Shapefile')", path(&source).replace('\'', "''"))).unwrap();
    drop(fixture);
    assert!(!source.with_extension("prj").exists());
    assert!(carto_data::vector_crs(&source).is_none());
    let package = directory.path().join("Document.bcarto");
    ok(&carto(&["new", path(&package)]));
    let added = carto(&["add", path(&package), path(&source)]);
    ok(&added);
    assert!(warnings(&added).contains(&json!({"code":"assumed_crs", "crs":"EPSG:4326"})));
    assert!(String::from_utf8_lossy(&added.stdout).contains("added layer"));
    let reopened = carto_session::Session::open_package(&package).unwrap();
    assert_eq!(reopened.list_layers().len(), 1);
    let database = directory.path().join("standalone.duckdb");
    let imported = carto(&["import", path(&source), "--db", path(&database)]);
    ok(&imported);
    assert!(warnings(&imported).contains(&json!({"code":"missing_source_crs"})));
    assert!(
        !warnings(&imported)
            .iter()
            .any(|warning| warning["code"] == "assumed_crs")
    );
}
