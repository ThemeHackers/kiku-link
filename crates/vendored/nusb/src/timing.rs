//! BlueCaster addition (see SOURCE.txt): how long a completed transfer
//! waits between the Windows thread-pool callback that receives it and the
//! thread that takes the completion (an endpoint's `wait_next_complete`,
//! `poll_next_complete`, or a control transfer's `wait`). Off unless a
//! measurement turns it on; while off it costs one relaxed atomic load per
//! completion. Records durations only, per endpoint address.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static ENABLED: AtomicBool = AtomicBool::new(false);
static EPOCH: OnceLock<Instant> = OnceLock::new();
/// (endpoint address, µs from the callback to the taker)
static SAMPLES: Mutex<Vec<(u8, u32)>> = Mutex::new(Vec::new());

/// Starts recording (and drops what was recorded)
pub fn start() {
    EPOCH.get_or_init(Instant::now);
    SAMPLES.lock().unwrap_or_else(|e| e.into_inner()).clear();
    ENABLED.store(true, Ordering::Release);
}

/// Stops recording; what was recorded since [`start`]: (endpoint address,
/// µs from the thread-pool callback to the taker), in the order taken
pub fn stop() -> Vec<(u8, u32)> {
    ENABLED.store(false, Ordering::Release);
    std::mem::take(&mut *SAMPLES.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The thread-pool callback's time stamp (ns since [`start`]'s epoch), 0
/// while not recording
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn callback_now() -> u64 {
    if !ENABLED.load(Ordering::Relaxed) {
        return 0;
    }
    EPOCH
        .get()
        .map_or(0, |e| e.elapsed().as_nanos() as u64)
        .max(1)
}

/// A completion of `endpoint` whose callback ran at `at` was taken now
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn taken(endpoint: u8, at: u64) {
    if at == 0 || !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let Some(epoch) = EPOCH.get() else { return };
    let now = epoch.elapsed().as_nanos() as u64;
    let us = (now.saturating_sub(at) / 1000).min(u32::MAX as u64) as u32;
    SAMPLES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((endpoint, us));
}
