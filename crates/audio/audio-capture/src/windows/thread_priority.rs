//! The priority of the threads that carry audio, through MMCSS.

use win_sys::mmcss::{MmcssGuard, MmcssTask};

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
