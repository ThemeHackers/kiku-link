//! The PipeWire side of the signal player: the thread that opens the output
//! and keeps it. A child module of `signal_out`; the signal is generated in
//! the stream's callback, on PipeWire's real-time thread.

use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};

use test_signal::Signal;

use super::Shared;
use crate::device::Output;
use crate::pull::place;
use crate::render::RenderError;

/// The log target this module has on every system, which log filters match on
const LOG_TARGET: &str = "voice_link::signal_out";

/// Opens the output at the rate PipeWire mixes at, answers `ready` with that,
/// then plays `signal` until `shared.stop`
pub(super) fn signal_thread(
    device_id: &str,
    signal: Signal,
    ready: mpsc::SyncSender<Result<u32, RenderError>>,
    shared: Arc<Shared>,
) {
    let result = Output::find(device_id).and_then(|output| {
        let (rate, channels) = (output.mix_rate(), output.channels());
        let mut generator = signal.generator(rate);
        let fill = move |data: &mut [f32]| {
            for frame in data.chunks_exact_mut(channels) {
                place(generator.next_frame(), frame);
            }
        };
        let (ready, started_shared, tick_shared) = (ready.clone(), shared.clone(), shared.clone());
        let started = move || {
            if ready.try_send(Ok(rate)).is_err() {
                // `open` gave up waiting
                started_shared.stop.store(true, Ordering::Release);
            }
            tracing::info!(target: LOG_TARGET, "measurements: second output plays {signal} at {rate} Hz");
        };
        output.play(rate, fill, started, move || !tick_shared.stop.load(Ordering::Acquire))
    });
    match result {
        Ok(None) => tracing::info!(target: LOG_TARGET, "measurements: second output stopped"),
        Ok(Some(end)) => {
            tracing::info!(target: LOG_TARGET, "measurements: second output ended: {end}");
            let _ = shared.end_error.set(end.error().to_string());
            shared.ended.store(true, Ordering::Release);
            // Ended before it started
            let _ = ready.try_send(Err(end.error()));
        }
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "measurements: second output: {}", e.for_log());
            let _ = ready.try_send(Err(e));
        }
    }
}

// With and without PipeWire: tests/pipewire.rs has the one that needs it
#[cfg(test)]
mod tests {
    use crate::{RenderError, SignalPlayer};

    #[test]
    fn an_unknown_device_is_not_found() {
        let id = "no such device";
        match SignalPlayer::open(id, test_signal::Signal::default()) {
            Err(RenderError::DeviceNotFound(d)) => assert_eq!(d, id),
            Err(RenderError::NoAudioServer) => {}
            other => panic!("{other:?}"),
        }
    }
}
