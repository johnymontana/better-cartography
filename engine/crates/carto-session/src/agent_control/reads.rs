//! Bounded private cancellation ownership for read-only worker phases.
//! Stop sets exact native atomic tokens; no callbacks, IO or engine/actor reentry.
use super::AgentRunControl;
use crate::SessionError;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug)]
pub(super) struct ReadCancellationSlot {
    token: Weak<AtomicBool>,
}
pub(super) type ReadCancellationSlots = [Option<Weak<ReadCancellationSlot>>; 64];
pub(super) fn empty() -> ReadCancellationSlots {
    std::array::from_fn(|_| None)
}
pub(super) fn stop(slots: &Mutex<ReadCancellationSlots>) {
    let slots = slots
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for slot in slots.iter().flatten().filter_map(Weak::upgrade) {
        if let Some(token) = slot.token.upgrade() {
            token.store(true, Ordering::Release);
        }
    }
}
/// Each registration owns a separate slot even for the same token. Dropping one
/// reader's lease cannot detach another reader from the run's Stop boundary.
pub(crate) struct AgentReadCancellationLease {
    _slot: Arc<ReadCancellationSlot>,
}
impl AgentRunControl {
    pub(crate) fn track_read_cancellation(
        &self,
        token: &Arc<AtomicBool>,
    ) -> Result<AgentReadCancellationLease, SessionError> {
        let mut slots = self
            .state
            .read_cancellations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Stop releases its commit gate before acquiring this metadata mutex.
        // Thus registration either observes stopped or is included by Stop.
        if self.is_stopped() {
            token.store(true, Ordering::Release);
            return Err(SessionError::Cancelled);
        }
        let index = slots
            .iter()
            .position(|slot| slot.as_ref().is_none_or(|slot| slot.strong_count() == 0))
            .ok_or_else(|| {
                SessionError::Other(
                    "Too many active preview preparations; wait for one to finish and retry".into(),
                )
            })?;
        let slot = Arc::new(ReadCancellationSlot {
            token: Arc::downgrade(token),
        });
        slots[index] = Some(Arc::downgrade(&slot));
        Ok(AgentReadCancellationLease { _slot: slot })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn control() -> (crate::Session, AgentRunControl) {
        let session = crate::Session::new("read cancellation");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        (session, control)
    }
    #[test]
    fn registered_reader_stop_and_already_stopped_registration_cancel_exact_tokens() {
        let (_session, control) = control();
        let token = Arc::new(AtomicBool::new(false));
        let _lease = control.track_read_cancellation(&token).unwrap();
        assert!(control.stop());
        assert!(token.load(Ordering::Acquire));
        let later = Arc::new(AtomicBool::new(false));
        assert!(matches!(
            control.track_read_cancellation(&later),
            Err(SessionError::Cancelled)
        ));
        assert!(later.load(Ordering::Acquire));
    }
    #[test]
    fn duplicate_reader_lease_drop_cannot_untrack_remaining_reader() {
        let (_session, control) = control();
        let token = Arc::new(AtomicBool::new(false));
        let first = control.track_read_cancellation(&token).unwrap();
        let _second = control.track_read_cancellation(&token).unwrap();
        drop(first);
        control.stop();
        assert!(token.load(Ordering::Acquire));
    }
    #[test]
    fn stopping_one_run_never_cancels_another_runs_native_token() {
        let (_first_session, first) = control();
        let (_second_session, second) = control();
        let a = Arc::new(AtomicBool::new(false));
        let b = Arc::new(AtomicBool::new(false));
        let _a = first.track_read_cancellation(&a).unwrap();
        let _b = second.track_read_cancellation(&b).unwrap();
        first.stop();
        assert!(a.load(Ordering::Acquire));
        assert!(!b.load(Ordering::Acquire));
    }

    #[test]
    fn cancellation_slots_refuse_overflow_and_reuse_dropped_readers() {
        let (_session, control) = control();
        let token = Arc::new(AtomicBool::new(false));
        let mut leases: Vec<_> = (0..64)
            .map(|_| control.track_read_cancellation(&token).unwrap())
            .collect();
        assert!(control.track_read_cancellation(&token).is_err());
        leases.pop();
        let _replacement = control.track_read_cancellation(&token).unwrap();
        control.stop();
        assert!(token.load(Ordering::Acquire));
    }
}
