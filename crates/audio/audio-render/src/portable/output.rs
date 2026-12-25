//! The device side of the renders where BlueCaster has none yet: both threads
//! report that and end. A real one opens the device, answers `ready`, then
//! feeds the device from the queue until `shared.stop`.

use std::sync::{Arc, mpsc};

use super::{PcmConsumer, RenderError, Shared, StereoFrame};

/// The microphone's render thread: mono i16 at `rate`, `prefill` frames
/// queued before it plays (a `Feeder` over an `Endpoint` does both)
pub(super) fn voice_thread(
    _device_id: &str,
    _rate: u32,
    _prefill: usize,
    _queue: PcmConsumer,
    ready: mpsc::SyncSender<Result<(), RenderError>>,
    _shared: Arc<Shared>,
) {
    let _ = ready.send(Err(RenderError::Unsupported("playing to an output device")));
}

/// The stereo render thread: the same for stereo frames (`StereoPlayout`)
pub(super) fn stereo_thread(
    _device_id: &str,
    _rate: u32,
    _prefill: usize,
    _queue: rtrb::Consumer<StereoFrame>,
    ready: mpsc::SyncSender<Result<(), RenderError>>,
    _shared: Arc<Shared>,
) {
    let _ = ready.send(Err(RenderError::Unsupported("playing to an output device")));
}

#[cfg(test)]
mod tests {
    use crate::{RenderError, Renderer, StereoRenderer};

    #[test]
    fn opening_a_device_is_not_supported_yet() {
        assert!(matches!(Renderer::open("", 16_000, 40), Err(RenderError::Unsupported(_))));
        assert!(matches!(StereoRenderer::open("", 48_000, 150), Err(RenderError::Unsupported(_))));
    }
}
