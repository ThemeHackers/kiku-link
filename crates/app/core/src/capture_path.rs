//! What the sessions add to [`audio_capture::path`]: the test signal and
//! the developer overrides ([`Overrides`]), and the encode threads as its
//! far end ([`encode`]).

use audio_capture::path::{Encode, PathHost};
use audio_capture::{CaptureOptions, Format, Sink, Source};
use pipeline::CaptureInput;

pub(crate) use audio_capture::path::CapturePath;

/// The chosen test signal and the developer overrides in force
pub(crate) struct Overrides;

impl PathHost for Overrides {
    fn tone(&self) -> Source {
        crate::measure::tone_source()
    }

    fn options(&self, rate: u32, fill_silence: bool) -> CaptureOptions {
        CaptureOptions {
            preferred_rate: Some(rate),
            fill_silence,
            raw: false,
            silence_behind: codec::dev::overrides().silence_behind,
            low_latency: codec::dev::overrides().low_latency_capture,
        }
    }
}

/// The capture's end of the encode thread's ring
struct InputSink(CaptureInput);

impl Sink for InputSink {
    fn audio(&mut self, data: &[u8], _frames: usize, _format: Format) {
        self.0.push(data);
    }

    fn silence(&mut self, frames: usize, _format: Format) {
        self.0.push_silence(frames);
    }

    fn discontinuity(&mut self, lost_frames: Option<u64>) {
        self.0.discontinuity(lost_frames);
    }
}

/// An encode thread, its input and how it ends, for [`CapturePath::start`]
pub(crate) fn encode<P>((thread, input): (P, CaptureInput), stop: fn(P)) -> Encode<P> {
    Encode { thread, input: Box::new(InputSink(input)), stop }
}

#[cfg(test)]
mod tests {
    use crate::stream::SourceRequest;

    /// The masker takes what stands in [`crate::diag::quoted`]'s quotes for
    /// a name; audio-capture writes them itself
    #[test]
    fn a_sources_device_name_is_quoted_as_the_masker_expects() {
        let device = SourceRequest::OutputDevice { id: "{x}".into(), name: "Desk".into(), auto_switch: false };
        assert_eq!(device.to_string(), format!("output device {}", crate::diag::quoted("Desk")));
    }
}
