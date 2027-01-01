//! Each integration test executable gets its own one-shot process profile.
use std::path::Path;

use carto_ffi::{Engine, configure_process_resources, default_process_resources};

#[test]
fn host_limits_reach_work_connections_terrain_and_storage() {
    let root = tempfile::tempdir().unwrap();
    let directory = |name: &str| {
        let directory = root.path().join(name);
        std::fs::create_dir(&directory).unwrap();
        directory.to_str().unwrap().to_owned()
    };
    let working = directory("working");
    let scratch = directory("scratch with ' quote");
    let journal = directory("journal");
    let tiles = directory("tiles");
    let mut profile = default_process_resources();
    profile.working_copy_root = Some(working.clone());
    profile.journal_root = Some(journal.clone());
    profile.temp_root = Some(scratch.clone());
    profile.tile_cache_root = Some(tiles.clone());
    profile.process_memory_limit_bytes = Some(512 << 20);
    profile.duckdb_memory_bytes = Some(128 << 20);
    profile.duckdb_threads = Some(0);
    assert!(configure_process_resources(profile.clone()).is_err());
    profile.duckdb_threads = Some(2);
    configure_process_resources(profile).unwrap();
    let engine = Engine::new();
    assert!(configure_process_resources(default_process_resources()).is_err());

    let contents = engine.prepare_package_write().unwrap();
    assert!(std::fs::read_dir(&working).unwrap().next().is_some());
    drop(contents);
    assert_eq!(std::fs::read_dir(&working).unwrap().count(), 0);
    assert_eq!(tempfile::env::temp_dir(), Path::new(&scratch));
    assert_eq!(
        carto_session::default_job_journal_directory().as_deref(),
        Some(Path::new(&journal))
    );
    assert!(carto_data::xyz::tile_cache_path(root.path(), "abc").starts_with(&tiles));
    let budget =
        carto_session::terrain_execution::TerrainMemoryBudget::new(512 << 20, 8 << 30).unwrap();
    assert_eq!(budget.limit(), 128 << 20);

    let settings = || {
        let db = carto_data::Database::open_in_memory().unwrap();
        db.conn().query_row(
            "SELECT current_setting('threads'), current_setting('memory_limit'), current_setting('temp_directory')",
            [],
            |row| Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?)),
        ).unwrap()
    };
    let (threads, memory, spill) = settings();
    assert_eq!(threads, 2);
    assert_eq!(memory, "128.0 MiB");
    assert_eq!(Path::new(&spill).parent(), Some(Path::new(&scratch)));
    assert_ne!(spill, settings().2);

    // The staged database becomes the live document on commit. Its backing
    // file must outlive any purge of the host's temporary directory.
    let source = root.path().join("point.geojson");
    std::fs::write(
        &source,
        r#"{"type":"FeatureCollection","features":[
            {"type":"Feature","properties":{"name":"one"},"geometry":{"type":"Point","coordinates":[0,0]}}
        ]}"#,
    )
    .unwrap();
    let mut session = carto_session::Session::new("Working copy");
    let import = session.snapshot_vector_import(&source, None).unwrap();
    session
        .commit_vector_import(import.prepare().unwrap())
        .unwrap();
    let live: String = session
        .database()
        .unwrap()
        .conn()
        .query_row(
            "SELECT path FROM duckdb_databases() WHERE database_name = current_database()",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        Path::new(&live)
            .canonicalize()
            .unwrap()
            .starts_with(Path::new(&working).canonicalize().unwrap())
    );
}
