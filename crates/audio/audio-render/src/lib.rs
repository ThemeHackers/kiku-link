//! Audio into the system (docs/headset-mic-dev.md, "Voice audio plumbing").
//!
//! - [`Renderer`] / [`PcmProducer`]: the microphone audio from the headphones
//!   goes to an output device (a virtual cable), mono 16-bit at the voice
//!   rate: WASAPI shared mode with Windows converting, or Core Audio.
//! - [`WavSink`]: the microphone into a WAV file instead (developer CLI,
//!   emulator tests).
//! - [`StereoRenderer`]: the same render for stereo music (the A2DP sink
//!   tool, developer mode).
//! - [`SignalPlayer`]: a measurement signal on a second output.
//! - [`MicTap`]: the microphone test's level, recording and playback.
//! - [`Processing`]: what a producer has done to its audio where the queue
//!   is read (the render thread, the WAV writer;
//!   [`PcmProducer::set_processing`]), before the tap: the microphone's
//!   chain, which the caller brings.
//! - [`drift`]: the queue between two clocks that the renderers and
//!   voice-link's uplink read through.
//! - `clock`: the same for stereo music, without dropping or repeating a
//!   sample (the A2DP sink tool's playback).
//! - `pull`: fills the buffers of a device that asks for audio (Core Audio).
//!
//! The crate moved out of voice-link, which re-exports it at the old paths;
//! the log lines keep voice-link's targets. A renderer or source can be
//! added here without touching the profiles, so nothing from a profile or
//! the Bluetooth stack may be added: no Bluetooth types, no voice codecs, no
//! sound processing (it comes in as a [`Processing`]), no dependency on a
//! crate of another layer than audio and platform, and no unsafe code
//! (Win32 goes through win-sys).

#![forbid(unsafe_code)]
// The code around the devices is shared; only a device backend calls some of
// it, and Windows and macOS have one. A system that gets one leaves this.
#![cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]

mod clock;
#[cfg(target_os = "macos")]
#[path = "macos/device.rs"]
mod device;
pub mod drift;
#[cfg(any(target_os = "macos", test))]
mod pull;
mod render;
mod signal_out;
mod tap;
mod wav;

pub use render::{
    PcmConsumer, PcmCopy, PcmProducer, Processing, RenderError, RenderStats, Renderer, StereoFrame, StereoProducer,
    StereoRenderer, pcm_channel,
};
pub use signal_out::SignalPlayer;
pub use tap::MicTap;
pub use wav::WavSink;

/// How often the parts log their debug summary
pub(crate) const SUMMARY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);
