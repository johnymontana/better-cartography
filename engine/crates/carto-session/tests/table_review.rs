//! Counts are over the input layer even when the host filters the table.
use carto_session::{Session, TableQuery};

#[test]
fn calculation_counts_the_full_layer_and_refuses_conversion_or_stale_review() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("reaches.geojson");
    let features = ["001", "002", "invalid", ""]
        .iter()
        .enumerate()
        .map(|(i, value)| {
            serde_json::json!({"type":"Feature","geometry":{"type":"Point","coordinates":[i,1]},
            "properties":{"key":value,"name":if i<2 {"Snake River"} else {"Other"}}})
        })
        .collect::<Vec<_>>();
    std::fs::write(
        &file,
        serde_json::json!({"type":"FeatureCollection","features":features}).to_string(),
    )
    .unwrap();
    let mut s = Session::new("Rivers");
    let id = s.import_vector(&file, None).unwrap().id;
    let rev = s.revision();
    let filtered = s
        .query_table(
            &id,
            &TableQuery {
                filter: Some("name = 'Snake River'".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(filtered.total, 2);
    assert!(
        s.review_calculation(&id, rev, " key", true, None, "'wrong'")
            .is_err()
    );
    let bad = s
        .review_calculation(&id, rev, "code", false, Some("BIGINT"), "nullif(key,'')")
        .unwrap();
    assert_eq!((bad.rows, bad.nulls, bad.failed), (4, 1, 1));
    assert!(s.apply_calculation(&bad).is_err());
    assert_eq!(s.revision(), rev);
    assert!(
        s.review_calculation(&id, rev, "code", false, None, "no_such_column")
            .is_err()
    );
    let valid = s
        .review_calculation(&id, rev, "code", false, None, "nullif(key,'')")
        .unwrap();
    assert_eq!((valid.rows, valid.nulls, valid.failed), (4, 1, 0));
    assert_eq!(valid.data_type, "VARCHAR");
    assert_eq!(s.revision(), rev);
    s.apply_calculation(&valid).unwrap();
    assert!(s.apply_calculation(&valid).is_err());
    let q = TableQuery {
        filter: Some("code = '001'".into()),
        ..Default::default()
    };
    assert_eq!(s.query_table(&id, &q).unwrap().total, 1);
    let reset = s
        .review_calculation(&id, s.revision(), "code", true, None, "'new'")
        .unwrap();
    s.apply_calculation(&reset).unwrap();
    assert_eq!(s.query_table(&id, &q).unwrap().total, 0);
    s.undo().unwrap();
    assert_eq!(s.query_table(&id, &q).unwrap().total, 1);
    s.undo().unwrap();
    assert!(s.query_table(&id, &q).is_err());
    // ALTER changes what the expression would return on a second
    // evaluation. Even after Redo the original values must be used.
    let sql = "CASE WHEN EXISTS (SELECT 1 FROM duckdb_columns() WHERE column_name = 'fresh_rate') THEN NULL ELSE 1 END";
    let stable = s
        .review_calculation(&id, s.revision(), "fresh_rate", false, None, sql)
        .unwrap();
    assert_eq!(stable.nulls, 0);
    s.apply_calculation(&stable).unwrap();
    let q = TableQuery {
        filter: Some("fresh_rate = 1".into()),
        ..Default::default()
    };
    assert_eq!(s.query_table(&id, &q).unwrap().total, 4);
    s.undo().unwrap();
    s.redo().unwrap();
    assert_eq!(s.query_table(&id, &q).unwrap().total, 4);
}

#[test]
fn review_duplicate_keys_refuses_then_publishes_the_checked_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("rivers.geojson");
    let feature = serde_json::json!({"type":"Feature","geometry":{"type":"Point","coordinates":[1,1]},"properties":{"code":"001"}});
    std::fs::write(&file, feature.to_string()).unwrap();
    let mut s = Session::new("Rivers");
    let id = s.import_vector(&file, None).unwrap().id;
    let path = tmp.path().join("observations.csv");
    std::fs::write(&path, "code,county\n001,One\n001,Two\n,Null\nA,Other\n").unwrap();
    let rev = s.revision();
    let bad = s
        .capture_sheet_join(&id)
        .unwrap()
        .review_copy(&path, "code", "code", &["county".into()], None)
        .unwrap();
    assert_eq!(bad.diagnostics.duplicate_sheet, 1);
    assert_eq!(bad.diagnostics.null_sheet, 1);
    assert!(s.publish_table_copy(bad).is_err());
    assert_eq!(s.revision(), rev);
    std::fs::write(&path, "code,county\n001,One\n,Null\nA,Other\n").unwrap();
    let checked = s
        .capture_sheet_join(&id)
        .unwrap()
        .review_copy(&path, "code", "code", &["county".into()], None)
        .unwrap();
    assert_eq!(checked.diagnostics.matched, 1);
    assert_eq!(checked.diagnostics.unmatched_sheet, 2);
    assert_eq!(s.revision(), rev);
    std::fs::write(&path, "code,county\n001,Changed\n").unwrap();
    s.publish_table_copy(checked).unwrap();
    let q = TableQuery {
        filter: Some("county = 'One'".into()),
        ..Default::default()
    };
    assert_eq!(s.query_table(&id, &q).unwrap().total, 1);
    s.undo().unwrap();
    assert!(s.query_table(&id, &q).is_err());
    s.redo().unwrap();
    assert_eq!(s.query_table(&id, &q).unwrap().total, 1);
}
