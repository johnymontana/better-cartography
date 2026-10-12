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
