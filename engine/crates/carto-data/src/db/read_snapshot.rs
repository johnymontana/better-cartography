//! A captured connection becomes one verified read transaction on a worker.
//! Masks and overlay queries must share this object. Independent connections
//! would each be consistent but could observe different database generations.
use super::{DataError, Database, ProjectCatalog};
use crate::interrupt_guard::InterruptGuard;
use duckdb::Connection;
use std::sync::Arc;

pub struct DatabaseReadCapture {
    connection: Connection,
    id: u64,
    project_catalog: ProjectCatalog,
    file_owner: Option<Arc<tempfile::TempDir>>,
}

pub struct DatabaseReadSnapshot {
    database: Database,
    transaction: u64,
    /// Re-arming interrupt on a caller's cancel token (#532). `Drop` takes it
    /// before the `ROLLBACK`, so the rollback itself is never interrupted.
    cancel: Option<InterruptGuard>,
}

impl Database {
    /// Clone only the native connection handle under the Session lock; extension
    /// loading, helper setup, transaction start and queries occur on the worker.
    /// The private database directory remains alive across document closure.
    pub fn capture_read_snapshot(&self) -> Result<DatabaseReadCapture, DataError> {
        Ok(DatabaseReadCapture {
            connection: self.conn.try_clone()?,
            id: self.id,
            project_catalog: self.project_catalog.clone(),
            file_owner: self.file_owner.clone(),
        })
    }
}

impl DatabaseReadCapture {
    /// Copy on the captured connection into an independent database. COPY FROM
    /// DATABASE is one DuckDB statement/snapshot. Unlike read preparation this
    /// must not retain BEGIN across ATTACH/COPY/DETACH: DuckDB cannot detach an
    /// attachment with outstanding transaction work. The Session caller checks
    /// its captured logical data epoch before publishing this private copy.
    pub fn copy_to_file(
        self,
        path: &std::path::Path,
        control: &carto_terrain::TerrainReadControl,
    ) -> Result<Database, DataError> {
        let guard = InterruptGuard::new(
            &self.connection,
            Arc::clone(control.cancellation_token()),
            "proposal-database-copy",
        )
        .map_err(|error| {
            DataError::Other(format!("could not start proposal database copy: {error}"))
        })?;
        let mut database =
            Database::init_with_catalog(self.connection, self.id, self.project_catalog)?;
        database.file_owner = self.file_owner;
        drop(guard);
        database.copy_to_file_with_control(path, Some(control))?;
        Database::open(path)
    }
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The snapshot without cancellation: no statement on it is interrupted.
    pub fn prepare(self) -> Result<DatabaseReadSnapshot, DataError> {
        self.prepare_guarded(None)
    }

    /// The snapshot with a re-arming interrupt on `control`'s cancel token,
    /// armed before the first statement (`LOAD spatial`, the helper macros,
    /// `BEGIN TRANSACTION`, the transaction id and the catalog touch) and kept
    /// for the life of the snapshot (#532). DuckDB clears a one-shot interrupt
    /// at the start of every statement, so a cancel that lands before or
    /// between statements would otherwise be lost; the guard re-issues it
    /// every tick while the token is set. `name` names the watcher thread.
    ///
    /// An interrupted statement is returned as DuckDB's error
    /// ([`DataError::Db`]), not as a cancellation: the caller maps it with its
    /// own cancel token.
    pub fn prepare_cancellable(
        self,
        control: &carto_terrain::TerrainReadControl,
        name: &str,
    ) -> Result<DatabaseReadSnapshot, DataError> {
        self.prepare_cancellable_with(control, name, |_| Ok(()))
    }

    /// Prepare authorized derived source caches on this private connection,
    /// before the immutable read transaction starts. The callback must never
    /// edit project data. Snapshot validation and rollback remain unchanged.
    pub fn prepare_cancellable_with(
        self,
        control: &carto_terrain::TerrainReadControl,
        name: &str,
        prepare: impl FnOnce(&Database) -> Result<(), DataError>,
    ) -> Result<DatabaseReadSnapshot, DataError> {
        let guard = InterruptGuard::new(
            &self.connection,
            Arc::clone(control.cancellation_token()),
            name,
        )
        .map_err(|error| DataError::Other(format!("could not start {name}: {error}")))?;
        self.prepare_guarded_with(Some(guard), prepare)
    }

    fn prepare_guarded(
        self,
        cancel: Option<InterruptGuard>,
    ) -> Result<DatabaseReadSnapshot, DataError> {
        self.prepare_guarded_with(cancel, |_| Ok(()))
    }

    fn prepare_guarded_with(
        self,
        cancel: Option<InterruptGuard>,
        prepare: impl FnOnce(&Database) -> Result<(), DataError>,
    ) -> Result<DatabaseReadSnapshot, DataError> {
        let mut database =
            Database::init_with_catalog(self.connection, self.id, self.project_catalog)?;
        database.file_owner = self.file_owner;
        prepare(&database)?;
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
            cancel,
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

    /// Stops the cancellation guard, joining its watcher, so later statements
    /// on this snapshot are not interrupted. A no-op without a guard.
    pub fn disarm(&mut self) {
        drop(self.cancel.take());
    }

    /// A failed query/transaction may never silently fall back to newer data.
    /// This check also catches accidental COMMIT/ROLLBACK through a raw handle.
    /// On a snapshot from [`DatabaseReadCapture::prepare_cancellable`] whose
    /// token is set, call [`Self::disarm`] first or this check is interrupted.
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
        // A cancelled snapshot's rollback must not itself be interrupted.
        self.disarm();
        let _ = self.database.conn.execute_batch("ROLLBACK");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_cache_preparation_precedes_the_unchanged_read_transaction_barrier() {
        let db = Database::open_in_memory().unwrap();
        let control = carto_terrain::TerrainReadControl::new(8 << 20).unwrap();
        let snapshot=db.capture_read_snapshot().unwrap().prepare_cancellable_with(&control,"derived-cache-test",|db| {
            db.execute_batch("CREATE TABLE __carto_test_tile_cache(value INTEGER); INSERT INTO __carto_test_tile_cache VALUES(1)")
        }).unwrap();
        db.execute_batch("UPDATE __carto_test_tile_cache SET value=2")
            .unwrap();
        let value: i32 = snapshot
            .database()
            .conn
            .query_row("SELECT value FROM __carto_test_tile_cache", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(
            value, 1,
            "cache preparation committed before the stable read snapshot began"
        );
        snapshot.validate().unwrap();
        drop(snapshot);
        let value: i32 = db
            .conn
            .query_row("SELECT value FROM __carto_test_tile_cache", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(value, 2, "later live cache changes are retained");
    }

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

    const BOUND: std::time::Duration = std::time::Duration::from_secs(5);
    /// 10^16 rows: never finishes unless interrupted.
    const ENDLESS: &str = "SELECT count(*) FROM range(100000000) a, range(100000000) b";

    #[test]
    fn cancel_set_before_prepare_cancellable_interrupts_its_first_statement() {
        // The token is set before the snapshot exists. A one-shot interrupt
        // here would be cleared by `LOAD spatial`/`BEGIN`; the guard keeps
        // re-issuing it, so either a preparation statement or the first query
        // on the snapshot is interrupted. A preparation statement shorter than
        // one guard tick may finish first, which is why the endless query
        // follows: with no live guard it would never return.
        let db = Database::open_in_memory().unwrap();
        let capture = db.capture_read_snapshot().unwrap();
        let control = carto_terrain::TerrainReadControl::new(1 << 20).unwrap();
        control.cancel();
        let (tx, rx) = std::sync::mpsc::channel();
        let started = std::time::Instant::now();
        // A worker that never returns is leaked: the test fails, it does not hang.
        std::thread::spawn(move || {
            let result = capture
                .prepare_cancellable(&control, "test-snapshot-cancel")
                .and_then(|snapshot| {
                    Ok(snapshot
                        .database()
                        .conn()
                        .query_row(ENDLESS, [], |row| row.get::<_, i64>(0))?)
                });
            let _ = tx.send(result.is_err());
        });
        let interrupted = rx
            .recv_timeout(BOUND)
            .expect("a cancel set before prepare_cancellable was lost: no error within 5 s");
        assert!(interrupted, "the endless query returned a result");
        assert!(started.elapsed() < BOUND, "took {:?}", started.elapsed());
    }

    #[test]
    fn cancelled_snapshot_disarms_before_rollback_and_a_fresh_capture_works() {
        let db = Database::open_in_memory().unwrap();
        let control = carto_terrain::TerrainReadControl::new(1 << 20).unwrap();
        let snapshot = db
            .capture_read_snapshot()
            .unwrap()
            .prepare_cancellable(&control, "test-snapshot-cancel")
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let interrupted = snapshot
                .database()
                .conn()
                .query_row(ENDLESS, [], |row| row.get::<_, i64>(0))
                .is_err();
            let _ = tx.send((interrupted, snapshot));
        });
        let cancelled_at = std::time::Instant::now();
        control.cancel();
        let (interrupted, snapshot) = rx
            .recv_timeout(BOUND)
            .expect("the snapshot query was not interrupted within 5 s");
        assert!(interrupted, "the endless query returned a result");
        assert!(cancelled_at.elapsed() < BOUND);
        // Drop disarms (joining the watcher) and then rolls back, with the
        // token still set.
        drop(snapshot);
        let next = db.capture_read_snapshot().unwrap().prepare().unwrap();
        next.validate().unwrap();
        assert_eq!(
            next.database()
                .conn()
                .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn disarmed_snapshot_runs_statements_although_its_token_is_set() {
        let db = Database::open_in_memory().unwrap();
        let control = carto_terrain::TerrainReadControl::new(1 << 20).unwrap();
        let mut snapshot = db
            .capture_read_snapshot()
            .unwrap()
            .prepare_cancellable(&control, "test-snapshot-cancel")
            .unwrap();
        snapshot.disarm();
        control.cancel();
        // With the guard gone nothing re-issues the interrupt.
        std::thread::sleep(crate::interrupt_guard::TICK * 4);
        snapshot.validate().unwrap();
        assert_eq!(
            snapshot
                .database()
                .conn()
                .query_row("SELECT count(*) FROM range(1000)", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1000
        );
    }
}
