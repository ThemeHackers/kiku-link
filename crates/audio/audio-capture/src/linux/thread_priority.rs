//! The priority of the threads that carry audio. The one that delivers a
//! device's audio is not among them: PipeWire raises its thread itself
//! (`context` in loopback.rs).

use std::sync::Once;

use linux_sys::thread_priority::{Level, PriorityGuard};

/// The log target of this function on Windows, which log filters match on
const LOG_TARGET: &str = "audio_capture";

/// A real-time priority for the calling thread while the guard is held, or
/// what the system grants of it. For the threads that stand in for a device's
/// capture (the test tone, received audio) and the capture's own, which fills
/// silence.
pub fn register_mmcss() -> Option<PriorityGuard> {
    static SAID: Once = Once::new();
    raise(Level::Audio, "audio capture", &SAID)
}

/// A higher priority that is not real-time while the guard is held. For the
/// threads of the PC audio link, as on macOS: they have a buffer behind them,
/// and key exchange takes longer than a real-time thread should.
pub fn register_link_thread() -> Option<PriorityGuard> {
    static SAID: Once = Once::new();
    raise(Level::Link, "PC audio link", &SAID)
}

/// Without the priority the thread runs on with its own. Either is logged
/// once, as the next thread gets the same answer.
fn raise(level: Level, thread: &str, said: &Once) -> Option<PriorityGuard> {
    let raised = PriorityGuard::raise(level);
    said.call_once(|| match &raised {
        Ok(guard) => tracing::info!(target: LOG_TARGET, "{thread}: {}", guard.granted()),
        Err(e) => tracing::info!(target: LOG_TARGET, "{thread}: normal priority ({e})"),
    });
    raised.ok()
}
