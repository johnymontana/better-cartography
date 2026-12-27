//! Shared process-wide interrupt handling for long-running CLI commands.
use anyhow::{Result, bail};
use std::sync::atomic::{AtomicBool, Ordering};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn interrupt_runner(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

/// CLI-owned OS cancellation. The handler performs only a lock-free flag store;
/// each operation retains responsibility for its own cancellation and cleanup.
pub(crate) struct SignalGuard([(libc::c_int, libc::sighandler_t); 2]);
impl SignalGuard {
    pub(crate) fn install() -> Result<Self> {
        INTERRUPTED.store(false, Ordering::Relaxed);
        let previous = unsafe {
            libc::signal(
                libc::SIGINT,
                interrupt_runner as *const () as libc::sighandler_t,
            )
        };
        if previous == libc::SIG_ERR {
            bail!("could not install interrupt handling");
        }
        let terminate = unsafe {
            libc::signal(
                libc::SIGTERM,
                interrupt_runner as *const () as libc::sighandler_t,
            )
        };
        if terminate == libc::SIG_ERR {
            unsafe {
                libc::signal(libc::SIGINT, previous);
            }
            bail!("could not install termination handling");
        }
        Ok(Self([(libc::SIGINT, previous), (libc::SIGTERM, terminate)]))
    }
}
impl Drop for SignalGuard {
    fn drop(&mut self) {
        for (signal, previous) in self.0 {
            unsafe {
                libc::signal(signal, previous);
            }
        }
    }
}

pub(crate) fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}
