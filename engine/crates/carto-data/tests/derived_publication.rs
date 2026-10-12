//! The native publication seam must work before generation relies on it.
use carto_data::Database;

fn keys(db: &Database, table: &str) -> Vec<(i64, String)> {
    db.conn()
        .prepare(&format!(
            "SELECT rowid, feature_key FROM {table} ORDER BY rowid"
        ))
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

#[test]
fn prepared_indexed_table_is_invisible_until_commit_and_keeps_explicit_ids_through_save() {
    let db = Database::open_in_memory().unwrap();
    let staged = db.try_clone().unwrap();
    staged.conn().execute_batch("BEGIN; CREATE TABLE __carto_candidate(rowid BIGINT PRIMARY KEY, feature_key VARCHAR, geom GEOMETRY('EPSG:2056')); INSERT INTO __carto_candidate VALUES (42,'a',ST_GeomFromText('LINESTRING (0 0,1 1)')),(7,'b',ST_GeomFromText('LINESTRING (1 0,2 1)')); CREATE INDEX candidate_rtree ON __carto_candidate USING RTREE(geom);").unwrap();
    assert!(
        !db.list_tables()
            .unwrap()
            .iter()
            .any(|table| table.name == "__carto_candidate")
    );
    let directory = tempfile::tempdir().unwrap();
    let before = directory.path().join("before.duckdb");
    db.copy_to_file(&before).unwrap();
    assert!(
        Database::open(&before)
            .unwrap()
            .list_tables()
            .unwrap()
            .is_empty()
    );
    let expected = keys(&staged, "__carto_candidate");
    assert_eq!(expected, vec![(7, "b".into()), (42, "a".into())]);
    staged.conn().execute_batch("COMMIT;").unwrap();
    assert_eq!(keys(&db, "__carto_candidate"), expected);
    // Existing table selection and rendered feature IDs must resolve the real
    // column, not DuckDB's hidden insertion-order pseudo-rowid (0,1).
    let page = db
        .query_table(
            "__carto_candidate",
            "geom",
            &carto_data::TableQuery::default(),
        )
        .unwrap();
    assert_eq!(
        page.rows.iter().map(|r| r.feature_id).collect::<Vec<_>>(),
        vec![7, 42]
    );
    let extent = db
        .features_extent("__carto_candidate", "geom", &[42], "EPSG:2056", "EPSG:2056")
        .unwrap()
        .unwrap();
    assert_eq!(extent, carto_core::Bbox::new(0., 0., 1., 1.));
    let style = carto_core::VectorStyle::from_json(
        r##"{"rules":[{"name":"Test","symbol":{"layers":[{"type":"stroke","color":"#000000","width":1.0}]}}]}"##,
    )
    .unwrap();
    let source = carto_data::style_query::TableSource {
        table: "__carto_candidate",
        geometry_column: "geom",
        crs: "EPSG:2056",
        generalized: None,
        extra_where: None,
        feature_id_column: None,
        tile_geometry: false,
    };
    let params = carto_data::style_query::RenderParams {
        target_crs: "EPSG:2056",
        scale_denominator: 1000.,
        view_bbox: carto_core::Bbox::new(-10., -10., 10., 10.),
        window: None,
    };
    let query = carto_data::style_query::compile(&style.rules[0], &source, &params);
    let mut rendered: Vec<_> = db
        .query_styled(&query)
        .unwrap()
        .iter()
        .map(|r| r.feature_id)
        .collect();
    rendered.sort();
    assert_eq!(rendered, vec![7, 42]);
    // Indexed generations keep immutable table names; Undo/Redo changes the
    // model source pointer, without renaming the indexed table.
    let after = directory.path().join("after.duckdb");
    db.copy_to_file(&after).unwrap();
    assert_eq!(
        keys(&Database::open(&after).unwrap(), "__carto_candidate"),
        expected
    );
    db.execute_batch("DROP TABLE __carto_candidate;").unwrap();
}

#[test]
fn rolled_back_candidate_leaves_no_table_or_index_and_parallel_reads_remain_available() {
    let db = Database::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE existing(value INT); INSERT INTO existing VALUES (7);")
        .unwrap();
    let staged = db.try_clone().unwrap();
    staged.conn().execute_batch("BEGIN; CREATE TABLE __carto_candidate(geom GEOMETRY('EPSG:2056')); CREATE INDEX candidate_rtree ON __carto_candidate USING RTREE(geom);").unwrap();
    assert_eq!(
        db.conn()
            .query_row("SELECT value FROM existing", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        7
    );
    drop(staged);
    assert_eq!(db.list_tables().unwrap().len(), 1);
    assert_eq!(
        db.conn()
            .query_row("SELECT count(*) FROM duckdb_indexes()", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
