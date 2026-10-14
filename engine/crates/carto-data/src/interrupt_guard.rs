//! Re-arming DuckDB interrupts for worker queries driven by a cancellation token.
//!
//! DuckDB's `Interrupt()` only sets a flag on the connection's client context,
//! and every `Prepare`/`PendingQuery` clears that flag before it starts
//! (`ClientContext::InitialCleanup`). A single interrupt issued between the
//! caller's last cancellation check and the moment its statement exists is
//! therefore wiped, and the statement runs to completion (#529). The guard
//! re-issues the interrupt every [`TICK`] for as long as the token is set, so
//! a cancel that lands before, during or after query registration interrupts
//! the statement at most one tick after it actually starts.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

/// How often the guard re-checks the token and re-issues the interrupt.
pub(crate) const TICK: Duration = Duration::from_millis(5);

/// Interrupts `conn` whenever `cancelled` is set, until dropped.
///
/// The watcher thread always joins in `Drop`, before the connection or its
/// snapshot transaction can be reused, so cancellation never leaks jobs onto
/// later statements. Drop the guard before the owner runs its `ROLLBACK` or
/// `snapshot.validate()`: while the token is set, any statement issued under a
/// live guard is interrupted too.
pub(crate) struct InterruptGuard {
    done: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl InterruptGuard {
    pub(crate) fn new(
        conn: &duckdb::Connection,
        cancelled: Arc<AtomicBool>,
        name: &str,
    ) -> std::io::Result<Self> {
        let done = Arc::new(AtomicBool::new(false));
        let finish = Arc::clone(&done);
        let interrupt = conn.interrupt_handle();
        let worker = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                loop {
                    if finish.load(Ordering::Acquire) {
                        break;
                    }
                    // No break after interrupting: `duckdb_interrupt` only
                    // stores an atomic (and the handle is a no-op once the
                    // connection is gone), so re-issuing it each tick is cheap
                    // and outlives the reset at the start of the next statement.
                    if cancelled.load(Ordering::Acquire) {
                        interrupt.interrupt();
                    }
                    std::thread::park_timeout(TICK);
                }
            })?;
        Ok(Self {
            done,
            worker: Some(worker),
        })
    }
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;
    use std::sync::mpsc;
    use std::time::Instant;

    const BOUND: Duration = Duration::from_secs(5);
    /// 10^16 rows: never finishes unless interrupted.
    const ENDLESS: &str = "SELECT count(*) FROM range(100000000) a, range(100000000) b";

    /// Runs `ENDLESS` under a guard on a worker thread that owns its database;
    /// `ready` fires once the guard exists and the statement is about to run.
    /// A worker that never returns is leaked: the test fails, it does not hang.
    fn run_guarded(
        cancelled: Arc<AtomicBool>,
        ready: mpsc::Sender<()>,
    ) -> mpsc::Receiver<(bool, bool)> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let db = Database::open_in_memory().unwrap();
            let guard = InterruptGuard::new(db.conn(), cancelled, "test-guard").unwrap();
            // Let the guard fire at least once before the statement exists.
            std::thread::sleep(TICK * 4);
            let _ = ready.send(());
            let interrupted = db
                .conn()
                .query_row(ENDLESS, [], |row| row.get::<_, i64>(0))
                .is_err();
            drop(guard);
            db.recover();
            let usable = db
                .conn()
                .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
                .is_ok_and(|one| one == 1);
            let _ = tx.send((interrupted, usable));
        });
        rx
    }

    #[test]
    fn cancel_set_before_the_guard_and_query_exist_still_interrupts() {
        // The token is set before the guard exists, so the guard's first
        // interrupt lands before the statement's setup clears it: a one-shot
        // interrupt (the #529 bug) never stops this query.
        let (ready, _) = mpsc::channel();
        let started = Instant::now();
        let rx = run_guarded(Arc::new(AtomicBool::new(true)), ready);
        let (interrupted, usable) = rx
            .recv_timeout(BOUND)
            .expect("a cancel set before the query started did not interrupt it within 5 s");
        assert!(interrupted, "the query returned a result");
        assert!(usable, "the connection was unusable after recover()");
        assert!(started.elapsed() < BOUND, "took {:?}", started.elapsed());
    }

    #[test]
    fn cancel_set_while_the_query_runs_interrupts_it() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let (ready, started) = mpsc::channel();
        let rx = run_guarded(Arc::clone(&cancelled), ready);
        started
            .recv_timeout(BOUND)
            .expect("the worker did not start within 5 s");
        std::thread::sleep(Duration::from_millis(50));
        let cancelled_at = Instant::now();
        cancelled.store(true, Ordering::Release);
        let (interrupted, usable) = rx
            .recv_timeout(BOUND)
            .expect("the guarded query was not interrupted within 5 s");
        assert!(interrupted, "the query returned a result");
        assert!(usable, "the connection was unusable after recover()");
        assert!(cancelled_at.elapsed() < BOUND);
    }

    #[test]
    fn uncancelled_guard_leaves_queries_alone() {
        let db = Database::open_in_memory().unwrap();
        let guard =
            InterruptGuard::new(db.conn(), Arc::new(AtomicBool::new(false)), "test-guard").unwrap();
        std::thread::sleep(TICK * 2);
        let value: i64 = db
            .conn()
            .query_row("SELECT 42", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, 42);
        drop(guard);
    }
}
