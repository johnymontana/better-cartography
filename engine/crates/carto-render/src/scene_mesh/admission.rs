//! Process-wide nonblocking limits. Admission is separate from host memory
//! grants. Never wait on a native queue or retain a stack of queued surfaces.
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) static CPU: Budget = Budget::new(2);
pub(super) static GPU: Budget = Budget::new(1);
// Two worst-case 1080p frame grants must fit while the old pick map
// is still displayed. A smaller process terrain budget always takes priority.
const FRAME_LIMIT: u64 = 208 * 1024 * 1024;
pub(super) static FRAMES: Budget = Budget::new(FRAME_LIMIT);

#[derive(Debug)]
pub(super) struct Budget {
    limit: u64,
    used: AtomicU64,
}
#[derive(Debug)]
pub(super) struct Permit<'a>(&'a Budget, u64);

impl Budget {
    const fn new(limit: u64) -> Self {
        Self {
            limit,
            used: AtomicU64::new(0),
        }
    }

    pub(super) fn try_take(&self, amount: u64) -> Option<Permit<'_>> {
        self.used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(amount).filter(|&sum| sum <= self.limit)
            })
            .ok()?;
        Some(Permit(self, amount))
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.used.fetch_sub(self.1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_retained_1080p_preview_has_room_for_one_replacement() {
        let frame_bytes = 1920 * 1080 * 48 + 257 * 257 * 96;
        let slots = Budget::new(FRAME_LIMIT);
        let _displayed = slots.try_take(frame_bytes).unwrap();
        let _replacement = slots.try_take(frame_bytes).unwrap();
        assert!(slots.try_take(frame_bytes).is_none());
    }

    #[test]
    fn pressure_refuses_and_retained_cache_pins_the_grant_until_final_drop() {
        let memory = Budget::new(120);
        let image = std::sync::Arc::new(memory.try_take(90).unwrap());
        let retained = image.clone();
        drop(image);
        assert!(memory.try_take(31).is_none());
        assert!(memory.try_take(u64::MAX).is_none());
        assert!(memory.try_take(30).is_some());
        drop(retained);
        assert!(memory.try_take(120).is_some());
    }
}
