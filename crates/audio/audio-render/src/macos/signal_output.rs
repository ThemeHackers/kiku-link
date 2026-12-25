//! The Core Audio side of the signal player: the thread that opens the output
//! and keeps it. A child module of `signal_out`; the signal is generated in
//! the stream's callback, on Core Audio's real-time thread.

use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};

use test_signal::Signal;

use super::Shared;
use crate::device::Output;
use crate::pull::place;
use crate::render::RenderError;

/// The log target this module has on every system, which log filters match on
const LOG_TARGET: &str = "voice_link::signal_out";

/// Opens the output at its present rate, answers `ready` with that, then
/// plays `signal` until `shared.stop`
pub(super) fn signal_thread(
    device_id: &str,
    signal: Signal,
    ready: mpsc::SyncSender<Result<u32, RenderError>>,
    shared: Arc<Shared>,
) {
    let opened = Output::find(device_id).and_then(|output| {
        let (rate, channels) = (output.rate(), output.channels());
        let mut generator = signal.generator(rate);
        let playing = output.play(move |data| {
            for frame in data.chunks_exact_mut(channels) {
                place(generator.next_frame(), frame);
            }
        })?;
        Ok((playing, rate, channels))
    });
    let (playing, rate, channels) = match opened {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "measurements: second output: {}", e.for_log());
            let _ = ready.send(Err(e));
            return;
        }
    };
    if ready.send(Ok(rate)).is_err() {
        return;
    }
    tracing::info!(target: LOG_TARGET, "measurements: second output plays {signal} at {rate} Hz, {channels} ch");
    match playing.run(&shared.stop, || {}) {
        Ok(()) => tracing::info!(target: LOG_TARGET, "measurements: second output stopped"),
        Err(e) => {
            tracing::info!(target: LOG_TARGET, "measurements: second output ended: {e}");
            let _ = shared.end_error.set(RenderError::from_cpal("playing to the audio output", &e).to_string());
            shared.ended.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{RenderError, SignalPlayer};

    #[test]
    fn an_unknown_device_is_not_found() {
        let id = "no such device";
        let signal = test_signal::Signal::default();
        assert!(matches!(SignalPlayer::open(id, signal), Err(RenderError::DeviceNotFound(d)) if d == id));
    }
}
