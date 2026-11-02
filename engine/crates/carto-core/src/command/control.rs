//! Revocable commit admission, independent of a document's serialization lock.
//!
//! Preparation, command application and compensation never hold this mutex.
//! Only publication of a completed mutation does. A Stop therefore wins against
//! any uncommitted application, or follows an already recorded real commit.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use super::CommandError;

#[derive(Debug, Clone, Default)]
pub struct CommitControl(Arc<Mutex<State>>, bool);

#[derive(Debug, Default)]
struct State {
    stopped: bool,
    cancellation: Option<Arc<AtomicBool>>,
    published: u64,
}

/// Authoritative final publication version. Generation also distinguishes short
/// commandless publications whose project revision intentionally stays the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RevisionVersion {
    pub revision: u64,
    pub generation: u64,
}

/// A native issuance proof reads this tiny clock without Engine.session. History
/// updates it at actual publication, before any observer delivery; no SQL, I/O,
/// command application, callback or destructor occurs while its mutex is held.
#[derive(Debug, Clone, Default)]
pub struct RevisionClock(Arc<Mutex<RevisionVersion>>);

impl RevisionClock {
    pub fn new(revision: u64) -> Self {
        Self(Arc::new(Mutex::new(RevisionVersion {
            revision,
            generation: 0,
        })))
    }
    pub fn version(&self) -> RevisionVersion {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn publish(&self, revision: u64) {
        let mut version = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        version.revision = revision;
        version.generation = version.generation.saturating_add(1);
    }
    /// The clock check and one-use claim share one bounded section. A manual
    /// publication either precedes this claim or follows its issuance point.
    pub fn claim_once(
        &self,
        expected: RevisionVersion,
        claimed: &AtomicBool,
    ) -> Result<bool, RevisionVersion> {
        let actual = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *actual != expected {
            return Err(*actual);
        }
        Ok(claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok())
    }
}

/// Owns only the short publication section. Drop it before callbacks or I/O.
pub struct CommitPermit<'a>(MutexGuard<'a, State>);

impl CommitPermit<'_> {
    pub fn published(&mut self) {
        self.0.published = self.0.published.saturating_add(1);
    }
}

impl CommitControl {
    /// Trusted native host constructor. This opaque control is never serialized
    /// or built from model arguments. Native ordering and actor attribution are
    /// independent: an explicitly accepted Assistant edit is still Agent history.
    pub fn native_edit() -> Self {
        Self::native_edit_with_cancellation(None)
    }
    /// Bind an independently stoppable worker to the exact History publication permit.
    /// A cancellation observed when acquiring that permit precedes publication.
    pub fn native_edit_with_cancellation(cancellation: Option<Arc<AtomicBool>>) -> Self {
        Self(
            Arc::new(Mutex::new(State {
                cancellation,
                ..State::default()
            })),
            true,
        )
    }
    pub(super) fn ordering_origin(&self, origin: super::HistoryOrigin) -> super::HistoryOrigin {
        if self.1 {
            super::HistoryOrigin::Manual
        } else {
            origin
        }
    }

    /// Native ownership check; this identity never enters model arguments.
    pub fn same_control(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Admit an optional run and job together, in a consistent order even
    /// when independent histories share controls. Never lock an alias twice.
    pub(super) fn admit_publication<'a>(
        run: Option<&'a Self>,
        job: Option<&'a Self>,
    ) -> Result<[Option<CommitPermit<'a>>; 2], CommandError> {
        let (first, second) = match (run, job) {
            (Some(a), Some(b)) if a.same_control(b) => (Some(a), None),
            (Some(a), Some(b)) if Arc::as_ptr(&a.0) > Arc::as_ptr(&b.0) => (Some(b), Some(a)),
            pair => pair,
        };
        Ok([
            first.map(Self::admit).transpose()?,
            second.map(Self::admit).transpose()?,
        ])
    }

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
        if stopped.stopped
            || stopped
                .cancellation
                .as_ref()
                .is_some_and(|token| token.load(Ordering::Acquire))
        {
            Err(CommandError::Cancelled)
        } else {
            Ok(CommitPermit(stopped))
        }
    }
}
