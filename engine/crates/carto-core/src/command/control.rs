//! Revocable commit admission, independent of a document's serialization lock.
//!
//! Preparation, command application and compensation never hold this mutex.
//! Only publication of a completed mutation does. A Stop therefore wins against
//! any uncommitted application, or follows an already recorded real commit.

use std::sync::{Arc, Mutex, MutexGuard};

use super::CommandError;

#[derive(Debug, Clone, Default)]
pub struct CommitControl(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    stopped: bool,
    published: u64,
}

/// Owns only the short publication section. Drop it before callbacks or I/O.
pub struct CommitPermit<'a>(MutexGuard<'a, State>);

impl CommitPermit<'_> {
    pub fn published(&mut self) {
        self.0.published = self.0.published.saturating_add(1);
    }
}

impl CommitControl {
    /// Revoke all future commits. Returns true only for the first Stop.
    pub fn stop(&self) -> bool {
        let mut stopped = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let first = !stopped.stopped;
        stopped.stopped = true;
        first
    }

    pub fn is_stopped(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stopped
    }

    pub fn publication_count(&self) -> u64 {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .published
    }

    pub fn check(&self) -> Result<(), CommandError> {
        self.admit().map(drop)
    }

    /// Hold only across a bounded in-memory commit publication. No application,
    /// rollback, observer, schema, SQL or I/O belongs inside this section.
    pub fn admit(&self) -> Result<CommitPermit<'_>, CommandError> {
        let stopped = self.0.lock().map_err(|_| CommandError::Cancelled)?;
        if stopped.stopped {
            Err(CommandError::Cancelled)
        } else {
            Ok(CommitPermit(stopped))
        }
    }
}
