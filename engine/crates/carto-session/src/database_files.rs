//! Standalone DuckDB database files: `carto import` / `carto sql` and the
//! `data.database.import` / `data.database.query` rows (#505) share these,
//! so the CLI and the agent derive table names and refuse missing files the
//! same way. Neither touches a session's document.
use std::path::Path;

use carto_data::{Database, ImportSummary, sanitize_table_name};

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
            |imported|serde_json::json!({"table":imported.table,"rows":imported.rows,"geometry_column":imported.geometry_column,"rollback_scope":"document-only"}),
            |_,_|{})
    }
}

/// One guarded `SELECT` ([`Database::query_json`]) against the database
/// file `database`, one JSON object per row. A database file that does not
/// exist is refused, never made: a query creates no file.
pub fn query_database(database: &Path, query: &str) -> Result<Vec<String>, SessionError> {
    if !database.is_file() {
        return Err(SessionError::Other(format!(
            "no database file at {}",
            database.display()
        )));
    }
    let db = Database::open(database)?;
    Ok(db.query_json(query)?)
}

#[cfg(test)]
mod tests {
    use super::*;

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
