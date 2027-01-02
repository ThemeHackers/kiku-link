//! The priority of the threads that carry audio, through MMCSS.

use std::sync::atomic::Ordering;
use std::time::Duration;

use win_sys::mmcss::{MmcssGuard, MmcssTask};

/// Changes registration on the capture thread without closing WASAPI.
pub(crate) struct CapturePriority {
    guard: Option<MmcssGuard>,
    requested: bool,
    next: Duration,
}

impl CapturePriority {
    pub(crate) fn new() -> Self {
        Self { guard: register_mmcss(), requested: false, next: Duration::ZERO }
    }

    pub(crate) fn update(&mut self, shared: &crate::Shared, now: Duration) {
        let wanted = shared.protect.load(Ordering::Relaxed);
        if wanted == self.requested && (!wanted || now < self.next) {
            return;
        }
        self.requested = wanted;
        self.next = now + Duration::from_secs(5);
        if wanted
            && shared.protected.load(Ordering::Relaxed)
            && self.guard.as_ref().is_some_and(|g| g.renew_critical().is_ok())
        {
            return;
        }
        shared.protected.store(false, Ordering::Release);
        // The previous registration must be reverted before switching tasks.
        drop(self.guard.take());
        if wanted {
            match MmcssGuard::critical_capture() {
                Ok(guard) => {
                    self.guard = Some(guard);
                    shared.protected.store(true, Ordering::Release);
                    return;
                }
                Err(e) => {
                    self.next = now + Duration::from_secs(30);
                    tracing::warn!(target: LOG_TARGET, "capture: Pro Audio unavailable, retrying in 30 s: {e}");
                }
            }
        }
        self.guard = register_mmcss();
    }
}

/// The log target this function had in lib.rs, which log filters match on
const LOG_TARGET: &str = "audio_capture";

/// MMCSS "Audio" for the calling thread (a capture, or another that carries
/// its audio on) while the guard is held; without the service the thread
/// keeps normal priority, as in v1
pub fn register_mmcss() -> Option<MmcssGuard> {
    match MmcssGuard::register(MmcssTask::Audio) {
        Ok(g) => {
            tracing::info!(target: LOG_TARGET, "audio capture: MMCSS Audio (task {})", g.task_index());
            Some(g)
        }
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "audio capture: MMCSS registration failed: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protection_is_live_and_disable_bypasses_the_retry_timer() {
        let shared = crate::Shared::default();
        let mut priority = CapturePriority::new();
        shared.protect.store(true, Ordering::Relaxed);
        priority.update(&shared, Duration::ZERO);
        assert!(priority.requested);
        let deadline = priority.next;
        assert!(deadline >= Duration::from_secs(5));
        priority.update(&shared, Duration::from_secs(1));
        assert_eq!(deadline, priority.next);
        shared.protect.store(false, Ordering::Relaxed);
        priority.update(&shared, Duration::from_secs(2));
        assert!(!priority.requested);
        assert!(!shared.protected.load(Ordering::Acquire));
    }
}
