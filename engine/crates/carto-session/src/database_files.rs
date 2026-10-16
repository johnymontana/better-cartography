//! Standalone DuckDB database files: `carto import` / `carto sql` and the
//! `data.database.import` / `data.database.query` rows (#505) share these,
//! so the CLI and the agent derive table names and refuse missing files the
//! same way. Neither touches a session's document.
use std::path::Path;

use carto_data::{Database, ImportSummary, QueryJsonError, sanitize_table_name};

use crate::SessionError;

/// The table a file imports into when no name is given: its file stem,
/// sanitized as every import's table name is.
pub fn default_table_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    sanitize_table_name(&stem)
}

/// Import the vector file `path` into the database file `database` (made
/// when it does not exist) as `table`, or as [`default_table_name`].
pub fn import_into_database(
    path: &Path,
    database: &Path,
    table: Option<&str>,
) -> Result<ImportSummary, SessionError> {
    let (mut stage, imported) = prepare_database_import(path, database, table)?;
    stage.mark_issued();
    stage.publish().map_err(|failure|if failure.published { SessionError::Other(format!("Database publication completed but durability is uncertain: {}; retained recovery at {:?}. Inspect it before retrying",failure.error,failure.recovery_directory)) } else {failure.error})?;
    Ok(imported)
}

/// The original file is never opened writable during preparation. A live
/// DuckDB WAL is refused: importing a closed standalone database must not drop
/// uncheckpointed writes belonging to another connection/process.
fn prepare_database_import(
    path: &Path,
    destination: &Path,
    table: Option<&str>,
) -> Result<(crate::publication::PublicationStage, ImportSummary), SessionError> {
    let stage = crate::publication::PublicationStage::new(destination)?;
    let wal = std::path::PathBuf::from(format!("{}.wal", stage.destination().to_string_lossy()));
    if wal.exists() {
        return Err(SessionError::Other(
            "Close/checkpoint the standalone database before importing into it".into(),
        ));
    }
    if stage.destination().exists() {
        std::fs::copy(stage.destination(), stage.candidate()).map_err(|error| {
            SessionError::Write {
                path: stage.candidate().to_path_buf(),
                error,
            }
        })?;
    }
    let table = table
        .map(str::to_owned)
        .unwrap_or_else(|| default_table_name(path));
    let imported = {
        let database = Database::open(stage.candidate())?;
        database.import_vector(path, &table)?
    }; // Close/checkpoint every candidate connection before atomic rename.
    stage.verify_basis()?;
    if wal.exists() {
        return Err(SessionError::Other(
            "Standalone database became active while preparing import".into(),
        ));
    }
    Ok((stage, imported))
}
impl crate::Session {
    /// Keyed standalone file checkpoint. Retries inspect the original job
    /// before touching the input; document Undo never undoes this output file.
    pub fn import_into_database_job(
        &mut self,
        path: &Path,
        database: &Path,
        table: Option<&str>,
        request: crate::JobRequest,
    ) -> Result<crate::Started<ImportSummary>, SessionError> {
        self.run_inline_staged(crate::JobSpec::import("data.database.import",request),
            |_|prepare_database_import(path,database,table),
            |imported|serde_json::json!({"table":imported.table,"rows":imported.rows,"geometry_column":imported.geometry_column,"import_diagnostics":imported.diagnostics,"rollback_scope":"document-only"}),
            |_,_|{})
    }
}

/// One guarded, bounded `SELECT` ([`Database::query_json_bounded_classified`])
/// against the database file `database`, opened read-only. A database file
/// that does not exist is refused, never made: a query creates no file.
/// Opening/initialization errors retain their path and cause; only SQL input
/// refusals become validation errors at `/query`.
pub fn query_database(
    database: &Path,
    query: &str,
) -> Result<carto_data::BoundedQueryResult, SessionError> {
    query_database_with(database, query, None, |_| Ok(()))
}

pub(crate) fn query_database_with(
    database: &Path,
    query: &str,
    control: Option<&carto_terrain::TerrainReadControl>,
    configure: impl FnOnce(&Database) -> Result<(), SessionError>,
) -> Result<carto_data::BoundedQueryResult, SessionError> {
    let check = || -> Result<(), SessionError> {
        if let Some(control) = control {
            control
                .check_cancelled()
                .map_err(|_| SessionError::Cancelled)?;
        }
        Ok(())
    };
    check()?;
    if !database.is_file() {
        return Err(SessionError::Other(format!(
            "no database file at {}",
            database.display()
        )));
    }
    let opening = |error| SessionError::DatabaseOpen {
        path: database.to_path_buf(),
        error,
    };
    let result = match control {
        Some(control) => {
            let read =
                carto_data::CancellableDatabaseRead::open(database, control).map_err(opening)?;
            check()?;
            configure(read.database())?;
            check()?;
            read.query(query)
        }
        None => {
            let db = Database::open_read_only(database).map_err(opening)?;
            configure(&db)?;
            db.query_json_bounded_classified(query)
        }
    };
    result.map_err(|error| match error {
        QueryJsonError::Input(error) => {
            SessionError::Validation(vec![crate::invoke::ValidationProblem {
                path: "/query".into(),
                code: "format".into(),
                message: error
                    .to_string()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim_end()
                    .to_string(),
            }])
        }
        QueryJsonError::Failed(error) => SessionError::Data(error),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::invoke::{InvokeRequest, Outcome};
    use serde_json::json;

    fn sample_database(path: &Path) {
        let db = Database::open(path).unwrap();
        db.execute_batch(
            "CREATE TABLE sample(value INTEGER, message VARCHAR); \
             INSERT INTO sample VALUES (7, 'Parser Error: user data is not a SQL diagnosis')",
        )
        .unwrap();
    }

    fn invoke_query(path: &Path, query: &str) -> Outcome {
        let mut session = crate::Session::new("Standalone inspection");
        let result = crate::capabilities::conformance::invoke_approved(
            &mut session,
            InvokeRequest::new(
                "data.database.query",
                json!({"database":path,"query":query}),
            ),
        );
        assert_eq!(session.revision(), 0);
        assert!(session.take_change_events().is_empty());
        result
    }

    fn process_probe(path: &Path, mode: &str) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "database_files::tests::query_database_process_probe",
                "--nocapture",
            ])
            .env("CARTO_QUERY_DATABASE_PROBE_PATH", path)
            .env("CARTO_QUERY_DATABASE_PROBE_MODE", mode)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn query_database_process_probe() {
        let Some(path) = std::env::var_os("CARTO_QUERY_DATABASE_PROBE_PATH") else {
            return;
        };
        let path = Path::new(&path);
        let query = "SELECT value FROM sample";
        match std::env::var("CARTO_QUERY_DATABASE_PROBE_MODE")
            .unwrap()
            .as_str()
        {
            "read" => {
                let rows = query_database(path, query).unwrap();
                assert_eq!(rows.rows[0], json!({"value":7}));
                let Outcome::Success { result, .. } = invoke_query(path, query) else {
                    panic!("a second process could not inspect a shared read-only database");
                };
                assert_eq!(result["rows"], json!([{"value":7}]));
                assert_eq!(result["truncated"], false);
            }
            "writer-locked" => {
                let error = query_database(path, query).unwrap_err();
                assert!(
                    matches!(&error, SessionError::DatabaseOpen { path: failed, .. } if failed == path),
                    "{error}"
                );
                let Outcome::Failed { message } = invoke_query(path, query) else {
                    panic!("a writer lock was attributed to the query");
                };
                assert!(message.contains("opening database"), "{message}");
                assert!(message.contains(&path.display().to_string()), "{message}");
            }
            "cannot-write" => {
                assert!(
                    Database::open(path).is_err(),
                    "a writer bypassed the other process's shared read lock"
                );
            }
            other => panic!("unknown database probe mode {other}"),
        }
    }

    #[test]
    fn read_only_queries_share_reader_locks_and_preserve_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("query.duckdb");
        sample_database(&path);
        let before = std::fs::read(&path).unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        let modified = metadata.modified().unwrap();
        let reader = Database::open_read_only(&path).unwrap();
        let mode: String = reader
            .conn()
            .query_row("SELECT current_setting('access_mode')", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "read_only");
        let clone = reader.try_clone().unwrap();
        drop(reader);
        // A clone retains the same read-only connection contract and file lock.
        assert!(
            clone
                .execute_batch("CREATE TABLE forbidden(value INTEGER)")
                .is_err()
        );
        process_probe(&path, "read");
        process_probe(&path, "cannot-write");
        assert_eq!(
            clone.query_json("SELECT value FROM sample").unwrap().len(),
            1
        );
        drop(clone);
        assert_eq!(
            query_database(&path, "SELECT value FROM sample")
                .unwrap()
                .rows
                .len(),
            1
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(after.modified().unwrap(), modified);
        assert_eq!(after.len(), metadata.len());
        assert_eq!(
            after.permissions().readonly(),
            metadata.permissions().readonly()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(after.permissions().mode(), metadata.permissions().mode());
        }
        assert!(!directory.path().join("query.duckdb.wal").exists());

        // The reciprocal check uses an actual second process, not a same-process
        // configuration mismatch: a held writer lock is an opening failure.
        let writer = Database::open(&path).unwrap();
        process_probe(&path, "writer-locked");
        drop(writer);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn non_database_open_errors_keep_the_database_path_and_do_not_change_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("not-a-database.duckdb");
        let bytes = b"This file is not a DuckDB database.\n";
        std::fs::write(&path, bytes).unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        let error = query_database(&path, "SELECT 1").unwrap_err();
        assert!(
            matches!(&error, SessionError::DatabaseOpen { path: failed, .. } if failed == &path),
            "{error}"
        );
        assert!(
            std::error::Error::source(&error).is_some(),
            "the opening cause is retained"
        );
        let Outcome::Failed { message } = invoke_query(&path, "SELECT 1") else {
            panic!("a non-database file was attributed to the query");
        };
        assert!(message.contains("opening database"), "{message}");
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(after.modified().unwrap(), metadata.modified().unwrap());
        assert_eq!(after.len(), metadata.len());
        assert_eq!(
            after.permissions().readonly(),
            metadata.permissions().readonly()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(after.permissions().mode(), metadata.permissions().mode());
        }
    }

    #[test]
    fn standalone_queries_distinguish_input_refusals_from_runtime_failures() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("query-errors.duckdb");
        sample_database(&path);
        let before = std::fs::read(&path).unwrap();
        for sql in [
            "SELECT FROM",                                 // parser
            "SELECT missing_column FROM sample",           // binder
            "SELECT no_such_function(value) FROM sample",  // catalog
            "DROP TABLE sample",                           // guard
            "SELECT value FROM sample; DROP TABLE sample", // guard
            "SELECT * FROM read_csv('/etc/passwd')",       // guard
        ] {
            let error = query_database(&path, sql).unwrap_err();
            assert!(
                matches!(&error, SessionError::Validation(problems)
                if problems.len() == 1 && problems[0].path == "/query" && problems[0].code == "format"),
                "{sql}: {error}"
            );
            let Outcome::ValidationError { errors } = invoke_query(&path, sql) else {
                panic!("SQL input was not attributed to /query: {sql}");
            };
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].path, "/query");
            assert_eq!(errors[0].code, "format");
        }
        // error() consumes a real stored value during execution. Even its
        // parser-looking user text must not be reclassified as malformed SQL.
        let sql = "SELECT error(message) FROM sample";
        let error = query_database(&path, sql).unwrap_err();
        assert!(matches!(&error, SessionError::Data(_)), "{error}");
        let Outcome::Failed { message } = invoke_query(&path, sql) else {
            panic!("runtime user text became an input refusal");
        };
        assert!(message.contains("Parser Error: user data"), "{message}");
        assert_eq!(
            query_database(&path, "SELECT value FROM sample")
                .unwrap()
                .rows
                .len(),
            1
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_query_makes_no_file_and_the_table_is_the_stem() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none.duckdb");
        let e = query_database(&missing, "SELECT 1").unwrap_err();
        assert!(e.to_string().contains("no database file"), "{e}");
        assert!(!missing.exists());
        assert_eq!(
            default_table_name(Path::new("/x/Admin 0 (110m).geojson")),
            sanitize_table_name("Admin 0 (110m)")
        );
    }
}

#[cfg(test)]
mod staging_tests {
    use super::*;
    const POINT: &str = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"original"},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#;
    #[test]
    fn private_preparation_never_changes_the_public_database() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("point.geojson");
        let target = directory.path().join("data.duckdb");
        std::fs::write(&source, POINT).unwrap();
        import_into_database(&source, &target, None).unwrap();
        let before = std::fs::read(&target).unwrap();
        std::fs::write(&source, POINT.replace("original", "replacement")).unwrap();
        let (stage, imported) = prepare_database_import(&source, &target, None).unwrap();
        assert_eq!(imported.rows, 1);
        let candidate = stage.candidate().to_path_buf();
        assert!(candidate.exists());
        assert_eq!(std::fs::read(&target).unwrap(), before);
        drop(stage);
        assert!(!candidate.exists());
        assert_eq!(std::fs::read(&target).unwrap(), before);
    }
    #[test]
    fn completed_database_key_replays_before_input_io() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("point.geojson");
        let target = directory.path().join("data.duckdb");
        std::fs::write(&source, POINT).unwrap();
        let mut session = crate::Session::new("Standalone once");
        let request = crate::JobRequest {
            idempotency_key: Some("db-once".into()),
            label: None,
        };
        assert!(matches!(
            session
                .import_into_database_job(&source, &target, None, request.clone())
                .unwrap(),
            crate::Started::New(_)
        ));
        let before = std::fs::read(&target).unwrap();
        std::fs::remove_file(&source).unwrap();
        assert!(
            matches!(session.import_into_database_job(&source,&target,None,request).unwrap(),crate::Started::Existing(record) if record.state==crate::JobState::Completed)
        );
        assert_eq!(std::fs::read(&target).unwrap(), before);
    }
}
