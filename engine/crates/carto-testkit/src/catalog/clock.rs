//! Clocks for retry and backoff logic under test. A provider adapter takes
//! an `Arc<dyn Clock>` (or bridges its own clock to this trait in its tests),
//! so a `Retry-After: 30` case finishes at once and the test can assert what
//! the subject waited without a real sleep or a wall-clock assertion.
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A monotonic clock a subject reads and sleeps on.
pub trait Clock: Send + Sync {
    /// Time since the clock's origin.
    fn now(&self) -> Duration;
    /// Wait for `d`. [`ManualClock`] advances instantly and records it.
    fn sleep(&self, d: Duration);
}

/// A clock that only moves when a subject sleeps or a test advances it.
#[derive(Default)]
pub struct ManualClock {
    state: Mutex<ManualState>,
}

#[derive(Default)]
struct ManualState {
    now: Duration,
    sleeps: Vec<Duration>,
}

impl ManualClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every sleep a subject asked for, in order.
    pub fn sleeps(&self) -> Vec<Duration> {
        self.state.lock().unwrap().sleeps.clone()
    }

    /// Move time forward without recording a sleep (an external delay).
    pub fn advance(&self, d: Duration) {
        self.state.lock().unwrap().now += d;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        self.state.lock().unwrap().now
    }

    fn sleep(&self, d: Duration) {
        let mut state = self.state.lock().unwrap();
        state.now += d;
        state.sleeps.push(d);
    }
}

/// The real monotonic clock, for live suites only.
pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_sleep_advances_instantly_and_records() {
        let clock = ManualClock::new();
        assert_eq!(clock.now(), Duration::ZERO);
        clock.sleep(Duration::from_secs(30));
        clock.advance(Duration::from_secs(1));
        clock.sleep(Duration::from_millis(500));
        assert_eq!(clock.now(), Duration::from_millis(31_500));
        assert_eq!(
            clock.sleeps(),
            vec![Duration::from_secs(30), Duration::from_millis(500)]
        );
    }

    #[test]
    fn system_clock_is_monotonic() {
        let clock = SystemClock::new();
        let a = clock.now();
        clock.sleep(Duration::from_millis(1));
        assert!(clock.now() > a);
    }
}
