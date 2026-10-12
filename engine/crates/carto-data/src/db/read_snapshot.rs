//! A captured connection becomes one verified read transaction on a worker.
//! Masks and overlay queries must share this object. Independent connections
//! would each be consistent but could observe different database generations.
use super::{DataError, Database};
use duckdb::Connection;
use std::sync::Arc;

pub struct DatabaseReadCapture {
    connection: Connection,
    id: u64,
    file_owner: Option<Arc<tempfile::TempDir>>,
}

pub struct DatabaseReadSnapshot {
    database: Database,
    transaction: u64,
}

impl Database {
    /// Clone only the native connection handle under the Session lock; extension
    /// loading, helper setup, transaction start and queries occur on the worker.
    /// The private database directory remains alive across document closure.
    pub fn capture_read_snapshot(&self) -> Result<DatabaseReadCapture, DataError> {
        Ok(DatabaseReadCapture {
            connection: self.conn.try_clone()?,
            id: self.id,
            file_owner: self.file_owner.clone(),
        })
    }
}

impl DatabaseReadCapture {
    pub fn interrupt(&self) -> Arc<dyn Fn() + Send + Sync> {
        let handle = self.connection.interrupt_handle();
        Arc::new(move || handle.interrupt())
    }
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn prepare(self) -> Result<DatabaseReadSnapshot, DataError> {
        let mut database = Database::init(self.connection, self.id)?;
        database.file_owner = self.file_owner;
        database.conn.execute_batch("BEGIN TRANSACTION")?;
        let transaction = transaction(&database)?;
        // Touch the catalog in this transaction before querying either masks or
        // overlays. Publication also checks Session's captured logical epoch.
        database
            .conn
            .query_row("SELECT count(*) FROM duckdb_tables()", [], |row| {
                row.get::<_, u64>(0)
            })?;
        Ok(DatabaseReadSnapshot {
            database,
            transaction,
        })
    }
}

fn transaction(database: &Database) -> Result<u64, DataError> {
    // The pinned duckdb crate's is_autocommit() is a constant true stub. Check
    // DuckDB's real volatile transaction ID rather than trusting that facade.
    Ok(database
        .conn
        .query_row("SELECT current_transaction_id()", [], |row| row.get(0))?)
}

impl DatabaseReadSnapshot {
    pub fn set_export_row_limit(&mut self, control: carto_terrain::TerrainReadControl, limit: u64) {
        self.database.set_export_row_limit(control, limit);
    }
    pub fn database(&self) -> &Database {
        &self.database
    }

    /// A failed query/transaction may never silently fall back to newer data.
    /// This check also catches accidental COMMIT/ROLLBACK through a raw handle.
    pub fn validate(&self) -> Result<(), DataError> {
        if transaction(&self.database)? != self.transaction {
            return Err(DataError::Other(
                "export database snapshot transaction changed".into(),
            ));
        }
        Ok(())
    }
}

impl Drop for DatabaseReadSnapshot {
    fn drop(&mut self) {
        let _ = self.database.conn.execute_batch("ROLLBACK");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlays_and_masks_observe_one_generation_across_concurrent_commits() {
        let db = Database::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE mask(value INTEGER); CREATE TABLE overlay(value INTEGER); INSERT INTO mask VALUES(1); INSERT INTO overlay VALUES(1)").unwrap();
        let snapshot = db.capture_read_snapshot().unwrap().prepare().unwrap();
        let read = |table: &str| {
            snapshot
                .database()
                .conn
                .query_row(&format!("SELECT value FROM {table}"), [], |r| {
                    r.get::<_, i32>(0)
                })
                .unwrap()
        };
        assert_eq!(read("mask"), 1);
        db.execute_batch(
            "BEGIN TRANSACTION; UPDATE mask SET value=2; UPDATE overlay SET value=2; COMMIT",
        )
        .unwrap();
        assert_eq!(read("overlay"), 1);
        snapshot.validate().unwrap();
        drop(snapshot);
        let next = db.capture_read_snapshot().unwrap().prepare().unwrap();
        assert_eq!(
            next.database()
                .conn
                .query_row("SELECT value FROM overlay", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            2
        );
    }

    #[test]
    fn accidental_transaction_end_is_refused_instead_of_mixing_queries() {
        let db = Database::open_in_memory().unwrap();
        let snapshot = db.capture_read_snapshot().unwrap().prepare().unwrap();
        snapshot.database().execute_batch("ROLLBACK").unwrap();
        assert!(snapshot.validate().is_err());
    }
}
