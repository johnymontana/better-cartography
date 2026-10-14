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
    let table = table
        .map(str::to_string)
        .unwrap_or_else(|| default_table_name(path));
    let db = Database::open(database)?;
    Ok(db.import_vector(path, &table)?)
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
