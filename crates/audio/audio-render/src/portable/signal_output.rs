//! The device side of the signal player where BlueCaster has none
//! yet: the thread reports that and ends.

use std::sync::{Arc, mpsc};

use test_signal::Signal;

use super::Shared;
use crate::render::RenderError;

/// Opens the output, answers `ready` with its rate, then plays `signal`
/// until `shared.stop`
pub(super) fn signal_thread(
    _device_id: &str,
    _signal: Signal,
    ready: mpsc::SyncSender<Result<u32, RenderError>>,
    _shared: Arc<Shared>,
) {
    let _ = ready.send(Err(RenderError::Unsupported("playing to an output device")));
}
