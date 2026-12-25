//! A Core Audio output stream through cpal: finding the device, choosing the
//! format, playing until told to stop or until the device is lost.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, StreamConfig, SupportedBufferSize, SupportedStreamConfig};

use crate::render::RenderError;

/// Longest wait between looks at the stop flag
const WAIT: Duration = Duration::from_millis(20);

impl RenderError {
    pub(crate) fn from_cpal(context: &'static str, e: &cpal::Error) -> RenderError {
        RenderError::CoreAudio { context, message: e.to_string() }
    }

    /// The error for a log line: without the device ID that
    /// [`RenderError::DeviceNotFound`] holds
    pub(crate) fn for_log(&self) -> String {
        match self {
            RenderError::DeviceNotFound(_) => "audio output device not found".into(),
            e => e.to_string(),
        }
    }
}

/// An output device and the format it will play
pub(crate) struct Output {
    device: cpal::Device,
    config: StreamConfig,
}

impl Output {
    /// The output device with the UID `device_id` (empty: the default one,
    /// and the stream then follows the default as the user changes it), at
    /// the rate it runs at.
    ///
    /// A stream at another rate would make cpal set the device itself to
    /// that rate, for every application, and leave it there: a recording
    /// from a virtual device would break. The caller converts the rate.
    pub fn find(device_id: &str) -> Result<Output, RenderError> {
        let host = cpal::default_host();
        let device = if device_id.is_empty() {
            host.default_output_device().filter(|d| d.supports_output()).ok_or(RenderError::NoDevice)?
        } else {
            host.output_devices()
                .map_err(|e| RenderError::from_cpal("listing the audio outputs", &e))?
                .find(|d| d.id().is_ok_and(|id| id.id() == device_id))
                .ok_or_else(|| RenderError::DeviceNotFound(device_id.to_owned()))?
        };
        let format = device
            .default_output_config()
            .map_err(|e| RenderError::from_cpal("reading the output's present format", &e))?;
        Ok(Output { device, config: with_period(&format) })
    }

    pub fn rate(&self) -> u32 {
        self.config.sample_rate
    }

    pub fn channels(&self) -> usize {
        usize::from(self.config.channels).max(1)
    }

    /// Starts the stream. `fill` fills each buffer (interleaved, in
    /// [`channels`](Self::channels)) on Core Audio's real-time thread, so it
    /// must not block or allocate.
    pub fn play(self, mut fill: impl FnMut(&mut [f32]) + Send + 'static) -> Result<Playing, RenderError> {
        let (failed_tx, failed) = sync_channel(4);
        let overloads = Arc::new(AtomicU64::new(0));
        let counted = overloads.clone();
        // Some of these come on the real-time thread: nothing here waits
        let on_error = move |e: cpal::Error| match e.kind() {
            ErrorKind::Xrun => {
                counted.fetch_add(1, Ordering::Relaxed);
            }
            // The stream goes on
            ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {}
            _ => {
                let _ = failed_tx.try_send(e);
            }
        };
        let stream = self
            .device
            .build_output_stream(self.config, move |data: &mut [f32], _: &_| fill(data), on_error, None)
            .map_err(|e| RenderError::from_cpal("initializing the audio output", &e))?;
        stream.play().map_err(|e| RenderError::from_cpal("starting the audio output", &e))?;
        Ok(Playing { stream, device: self.device, rate: self.config.sample_rate, failed, overloads })
    }
}

/// A running stream, which the thread that opened it keeps
pub(crate) struct Playing {
    stream: cpal::Stream,
    device: cpal::Device,
    rate: u32,
    failed: Receiver<cpal::Error>,
    overloads: Arc<AtomicU64>,
}

impl Playing {
    /// Waits until `stop` is set (Ok) or the stream fails, then ends the
    /// stream. `tick` is called every [`WAIT`] or so.
    pub fn run(self, stop: &AtomicBool, mut tick: impl FnMut()) -> Result<(), cpal::Error> {
        let result = loop {
            if stop.load(Ordering::Acquire) {
                break Ok(());
            }
            match self.failed.recv_timeout(WAIT) {
                Ok(e) if self.still_valid(&e) => match self.stream.play() {
                    Ok(()) => {}
                    Err(e) => break Err(e),
                },
                Ok(e) => break Err(e),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break Err(ErrorKind::StreamInvalidated.into()),
            }
            tick();
        };
        let _ = self.stream.pause();
        tracing::debug!(target: "voice_link::render",
            "audio output: stream ended, {} overloads reported", self.overloads.load(Ordering::Relaxed)
        );
        result
    }

    /// cpal pauses the stream when the device reports a new rate. The report
    /// of the change that opening the stream made can come late: the device
    /// then has the stream's rate, and the stream can go on.
    fn still_valid(&self, e: &cpal::Error) -> bool {
        e.kind() == ErrorKind::StreamInvalidated
            && self.device.default_output_config().is_ok_and(|c| c.sample_rate() == self.rate)
    }
}

/// A stream of `format` with a 10 ms device buffer, as far as the device
/// allows (the buffer size holds for this process only)
fn with_period(format: &SupportedStreamConfig) -> StreamConfig {
    let mut config = format.config();
    if let SupportedBufferSize::Range { min, max } = *format.buffer_size()
        && min <= max
        && max > 0
    {
        config.buffer_size = BufferSize::Fixed((config.sample_rate / 100).clamp(min, max).max(1));
    }
    config
}

#[cfg(test)]
mod tests {
    use cpal::{SampleFormat, SupportedStreamConfigRange};

    use super::*;

    fn range(channels: u16, min: u32, max: u32) -> SupportedStreamConfigRange {
        let buffer = SupportedBufferSize::Range { min: 15, max: 4096 };
        SupportedStreamConfigRange::new(channels, min, max, buffer, SampleFormat::F32)
    }

    #[test]
    fn the_buffer_is_ten_milliseconds_within_the_device_limits() {
        let size = |rate: u32| with_period(&range(2, rate, rate).with_max_sample_rate()).buffer_size;
        assert_eq!(size(48_000), BufferSize::Fixed(480));
        assert_eq!(size(768_000), BufferSize::Fixed(4096));
        let unknown = SupportedStreamConfig::new(2, 48_000, SupportedBufferSize::Unknown, SampleFormat::F32);
        assert_eq!(with_period(&unknown).buffer_size, BufferSize::Default);
    }
}
