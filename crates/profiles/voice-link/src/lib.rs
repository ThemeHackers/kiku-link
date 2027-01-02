//! Headset microphone audio (docs/headset-mic-dev.md, "Voice audio plumbing").
//!
//! - [`Renderer`] / [`PcmProducer`]: the microphone audio from the headphones
//!   goes to a Windows render endpoint (a virtual cable), mono 16-bit at the
//!   voice rate, WASAPI shared mode with Windows converting. The renderers,
//!   the WAV writer and the tap live in `audio-render`; the re-exports here
//!   keep the old paths.
//! - [`UplinkSink`] / [`UplinkConsumer`]: a capture (an [`audio_capture::Sink`])
//!   reduced to mono 16-bit at the voice rate, for the headphones.
//! - [`VoiceEncoder`] / [`VoiceDecoder`]: the HFP voice codecs (CVSD, mSBC,
//!   LC3-SWB) between PCM and SCO payload bytes, with H2 framing ([`h2`]) and
//!   packet loss concealment.
//! - [`WavSink`]: the microphone into a WAV file instead (developer CLI,
//!   emulator tests).
//! - [`StereoRenderer`]: the same render for stereo music (the A2DP sink
//!   tool, developer mode).
//! - [`MicTap`]: the microphone test's level, recording and playback.
//! - [`MicDsp`]: the microphone's gain, noise suppression, noise gate
//!   and limiter, run where the queue is read (the render thread, the WAV
//!   writer; [`mic_processing`] for [`PcmProducer::set_processing`]),
//!   before the tap. The chain is `dsp`'s.
//!
//! The codec primitives are in `sbc-voice-sys` (mSBC, CVSD PLC) and `lc3-sys`;
//! this crate itself has no `unsafe`.

#![forbid(unsafe_code)]

pub use audio_render::{
    MicTap, PcmConsumer, PcmCopy, PcmProducer, Processing, RenderError, RenderStats, Renderer, SignalPlayer,
    StereoFrame, StereoProducer, StereoRenderer, WavSink, pcm_channel,
};

#[cfg(target_os = "linux")]
pub use audio_render::{OWN_MICROPHONE, OWN_MICROPHONE_NAME};

pub use dsp::mic_live::{MicDsp, MicSettings};

mod codec;
pub mod h2;
mod resample;
mod uplink;

pub use codec::{DecoderStats, EncoderStats, FirstSound, VoiceCodec, VoiceDecoder, VoiceEncoder, set_decoded_tap};
pub use uplink::{PREFILL_MS as UPLINK_PREFILL_MS, SourceClock, UplinkConsumer, UplinkSink, UplinkStats, Watch};

/// The processing `settings` ask for, for PCM at `rate` Hz
/// ([`PcmProducer::set_processing`]). The settings may change at any time;
/// with everything off the samples pass untouched.
pub fn mic_processing(settings: MicDsp, rate: u32) -> Processing {
    let mut chain = dsp::mic_live::Processor::new(settings, rate);
    Box::new(move |pcm| {
        chain.process(pcm);
    })
}

/// How often the parts log their debug summary
pub(crate) const SUMMARY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);
