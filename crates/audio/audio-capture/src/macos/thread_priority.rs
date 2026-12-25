//! The priority of the threads that carry audio. The callback of a device's
//! capture is not among them: it runs on Core Audio's own real-time thread.

use std::sync::Once;

use mac_sys::Error;
use mac_sys::thread_priority::{RealTimeGuard, UserInteractiveGuard};

/// The log target of this function on Windows, which log filters match on
const LOG_TARGET: &str = "audio_capture";

/// Real-time scheduling for the calling thread while the guard is held. For
/// the threads that stand in for a device's capture (the test tone, received
/// audio) and the one that passes on the capture agent's blocks: each hands
/// on a block about every 10 ms, with little work, and a late one is heard.
pub fn register_mmcss() -> Option<RealTimeGuard> {
    static REFUSED: Once = Once::new();
    said(RealTimeGuard::for_audio(), "real-time priority", &REFUSED)
}

/// The highest priority of a normal thread while the guard is held. For the
/// threads of the PC audio link: they wait for the network, have a buffer
/// behind them, and also do pairing and key exchange, which takes longer
/// than a real-time thread should.
pub fn register_link_thread() -> Option<UserInteractiveGuard> {
    static REFUSED: Once = Once::new();
    said(UserInteractiveGuard::raise(), "user interactive priority", &REFUSED)
}

/// Without the priority the thread runs on with its own. A refusal is logged
/// once, as the next thread would get the same answer.
fn said<G>(raised: Result<G, Error>, what: &str, refused: &Once) -> Option<G> {
    match raised {
        Ok(guard) => {
            tracing::info!(target: LOG_TARGET, "audio capture: {what}");
            Some(guard)
        }
        Err(e) => {
            refused.call_once(|| tracing::warn!(target: LOG_TARGET, "audio capture: no {what}: {e}"));
            None
        }
    }
}
