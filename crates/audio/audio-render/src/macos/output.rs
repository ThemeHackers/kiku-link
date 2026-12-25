//! The Core Audio side of the renders: the threads that open a stream and
//! keep it until it stops. A child module of `render`; the stream's callback
//! reads the queue, on Core Audio's real-time thread.

use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::Instant;

use super::{LOG_TARGET, PcmConsumer, RenderError, Shared, StereoFrame, StereoPlayout, Summary, feed_voice};
use crate::device::Output;
use crate::drift::Primed;
use crate::pull::Puller;

/// Notes the end of a stream that nobody stopped, for `Renderer::ended`
fn ended(shared: &Shared, e: &cpal::Error) {
    let _ = shared.end_error.set(RenderError::from_cpal("playing to the audio output", e).to_string());
    shared.ended.store(true, Ordering::Release);
}

/// The microphone's render thread: mono i16 at `rate`, `prefill` frames
/// queued before it plays
pub(super) fn voice_thread(
    device_id: &str,
    rate: u32,
    prefill: usize,
    mut queue: PcmConsumer,
    ready: mpsc::SyncSender<Result<(), RenderError>>,
    shared: Arc<Shared>,
) {
    let opened = Output::find(device_id).and_then(|output| {
        let (device_rate, channels) = (output.rate(), output.channels());
        // The drift control tolerates one device buffer, 10 ms
        let mut primed = Primed::new(rate, prefill, (rate as usize / 100).max(1));
        let mut puller = Puller::<1>::new(rate, device_rate);
        let playing = output.play(move |data| {
            puller.fill(data, channels, |block| feed_voice(&mut primed, &mut queue, block.as_flattened_mut()));
        })?;
        Ok((playing, device_rate, channels))
    });
    let (playing, device_rate, channels) = match opened {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "voice link: microphone output: {}", e.for_log());
            let _ = ready.send(Err(e));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return; // `open` gave up waiting
    }
    tracing::info!(target: LOG_TARGET,
        "voice link: rendering the microphone, {rate} Hz to {device_rate} Hz {channels} ch, prefill {} ms",
        prefill * 1000 / rate as usize
    );
    let mut summary = Summary::default();
    let mut last = Instant::now();
    let result = playing.run(&shared.stop, || {
        if last.elapsed() >= crate::SUMMARY_INTERVAL {
            last = Instant::now();
            summary.log(&shared);
        }
    });
    let s = shared.stats();
    tracing::debug!(target: LOG_TARGET,
        "voice link: render totals: {} frames, {} silence, {} underruns, {} overflow, {} dropped / {} repeated",
        s.frames_written,
        s.silence_frames,
        s.underruns,
        s.overflow,
        s.dropped,
        s.duplicated
    );
    match result {
        Ok(()) => tracing::info!(target: LOG_TARGET, "voice link: microphone render stopped"),
        Err(e) => {
            if e.kind() == cpal::ErrorKind::DeviceNotAvailable {
                tracing::info!(target: LOG_TARGET, "voice link: microphone output went away");
            } else {
                tracing::warn!(target: LOG_TARGET, "voice link: microphone render ended: {e}");
            }
            ended(&shared, &e);
        }
    }
}

/// The stereo render thread: the same for stereo frames
pub(super) fn stereo_thread(
    device_id: &str,
    rate: u32,
    prefill: usize,
    mut queue: rtrb::Consumer<StereoFrame>,
    ready: mpsc::SyncSender<Result<(), RenderError>>,
    shared: Arc<Shared>,
) {
    let opened = Output::find(device_id).and_then(|output| {
        let (device_rate, channels) = (output.rate(), output.channels());
        let mut playout = StereoPlayout::new(rate, prefill);
        let mut puller = Puller::<2>::new(rate, device_rate);
        let counters = shared.clone();
        let playing = output.play(move |data| {
            puller.fill(data, channels, |block| playout.feed(&mut queue, &counters, block));
        })?;
        Ok((playing, device_rate, channels))
    });
    let (playing, device_rate, channels) = match opened {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "sink render: {}", e.for_log());
            let _ = ready.send(Err(e));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    tracing::info!(target: LOG_TARGET,
        "sink render: playing {rate} Hz stereo to {device_rate} Hz {channels} ch, prefill {} ms",
        prefill * 1000 / rate as usize
    );
    match playing.run(&shared.stop, || {}) {
        Ok(()) => tracing::info!(target: LOG_TARGET, "sink render: stopped"),
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "sink render: ended: {e}");
            ended(&shared, &e);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{RenderError, Renderer, StereoRenderer};

    #[test]
    fn an_unknown_device_is_not_found() {
        let id = "no such device";
        assert!(matches!(Renderer::open(id, 16_000, 40), Err(RenderError::DeviceNotFound(d)) if d == id));
        assert!(matches!(StereoRenderer::open(id, 48_000, 150), Err(RenderError::DeviceNotFound(d)) if d == id));
    }
}
