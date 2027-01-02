//! The PipeWire side of the renders: the threads that open a stream and keep
//! it until it stops. A child module of `render`; the stream's callback reads
//! the queue, on PipeWire's real-time thread.

use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::Instant;

use super::{LOG_TARGET, PcmConsumer, RenderError, Shared, StereoFrame, StereoPlayout, Summary, VoiceFeed};
use crate::device::Output;
use crate::link::End;
use crate::pull::{Puller, fill_voice};

/// Notes the end of a stream that nobody stopped, for `Renderer::ended`
fn ended(shared: &Shared, end: &End) {
    let _ = shared.end_error.set(end.error().to_string());
    shared.ended.store(true, Ordering::Release);
}

type Ready = mpsc::SyncSender<Result<(), RenderError>>;

/// Tells `open` that the stream is there; stops the thread if `open` gave up
/// waiting
fn tell_started(ready: &Ready, shared: &Shared) {
    if ready.try_send(Ok(())).is_err() {
        shared.stop.store(true, Ordering::Release);
    }
}

/// The microphone's render thread: mono i16 at `rate`, `prefill` frames
/// queued before it plays
pub(super) fn voice_thread(
    device_id: &str,
    rate: u32,
    prefill: usize,
    queue: PcmConsumer,
    ready: Ready,
    shared: Arc<Shared>,
) {
    let result = Output::find(device_id).and_then(|output| {
        let channels = output.channels();
        // PipeWire converts the rate
        let mut feed = VoiceFeed::for_device(queue, rate, prefill, rate);
        let fill = move |data: &mut [f32]| fill_voice(&mut feed, data, channels);
        let (ready, started_shared, tick_shared) = (ready.clone(), shared.clone(), shared.clone());
        let started = move || {
            tell_started(&ready, &started_shared);
            tracing::info!(target: LOG_TARGET,
                "voice link: rendering the microphone, {rate} Hz, prefill {} ms",
                prefill * 1000 / rate as usize
            );
        };
        let mut summary = Summary::default();
        let mut last = Instant::now();
        let go_on = move || {
            if last.elapsed() >= crate::SUMMARY_INTERVAL {
                last = Instant::now();
                summary.log(&tick_shared);
            }
            !tick_shared.stop.load(Ordering::Acquire)
        };
        output.play(rate, fill, started, go_on)
    });
    let end = match result {
        Ok(end) => end,
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "voice link: microphone output: {}", e.for_log());
            let _ = ready.try_send(Err(e));
            return;
        }
    };
    Summary::log_totals(&shared);
    match end {
        None => tracing::info!(target: LOG_TARGET, "voice link: microphone render stopped"),
        Some(end) => {
            if end == End::DeviceGone {
                tracing::info!(target: LOG_TARGET, "voice link: microphone output went away");
            } else {
                tracing::warn!(target: LOG_TARGET, "voice link: microphone render ended: {end}");
            }
            ended(&shared, &end);
            // Ended before it started
            let _ = ready.try_send(Err(end.error()));
        }
    }
}

/// The stereo render thread: the same for stereo frames
pub(super) fn stereo_thread(
    device_id: &str,
    rate: u32,
    prefill: usize,
    mut queue: rtrb::Consumer<StereoFrame>,
    ready: Ready,
    shared: Arc<Shared>,
) {
    let result = Output::find(device_id).and_then(|output| {
        let channels = output.channels();
        let mut playout = StereoPlayout::new(rate, prefill);
        let mut puller = Puller::<2>::new(rate, rate);
        let counters = shared.clone();
        let fill = move |data: &mut [f32]| {
            puller.fill(data, channels, |block| playout.feed(&mut queue, &counters, block));
        };
        let (ready, started_shared, tick_shared) = (ready.clone(), shared.clone(), shared.clone());
        let started = move || {
            tell_started(&ready, &started_shared);
            tracing::info!(target: LOG_TARGET,
                "sink render: playing {rate} Hz stereo, prefill {} ms",
                prefill * 1000 / rate as usize
            );
        };
        output.play(rate, fill, started, move || !tick_shared.stop.load(Ordering::Acquire))
    });
    match result {
        Ok(None) => tracing::info!(target: LOG_TARGET, "sink render: stopped"),
        Ok(Some(end)) => {
            tracing::warn!(target: LOG_TARGET, "sink render: ended: {end}");
            ended(&shared, &end);
            let _ = ready.try_send(Err(end.error()));
        }
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "sink render: {}", e.for_log());
            let _ = ready.try_send(Err(e));
        }
    }
}

// With and without PipeWire: tests/pipewire.rs has the ones that need it
#[cfg(test)]
mod tests {
    use crate::{RenderError, Renderer, StereoRenderer};

    #[test]
    fn an_unknown_device_is_not_found() {
        let id = "no such device";
        let refused = |e: RenderError| match e {
            RenderError::DeviceNotFound(d) => d == id,
            RenderError::NoAudioServer => true,
            _ => false,
        };
        assert!(refused(Renderer::open(id, 16_000, 40).unwrap_err()));
        assert!(refused(StereoRenderer::open(id, 48_000, 150).unwrap_err()));
    }
}
