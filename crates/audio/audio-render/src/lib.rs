//! Audio into the system (docs/headset-mic-dev.md, "Voice audio plumbing").
//!
//! - [`Renderer`] / [`PcmProducer`]: the microphone audio from the headphones
//!   goes to an output device (a virtual cable), mono 16-bit at the voice
//!   rate: WASAPI shared mode with Windows converting, Core Audio, or
//!   PipeWire.
//!   Or, on Windows, straight into the microphone of BlueCaster's own cable
//!   ([`Renderer::open_cable`]).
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
//! - [`VoiceFeed`]: the queue between the headphones' clock and the output
//!   device's, or the PC's and the headphones' (voice-link's uplink), read a
//!   little faster or slower: no sample is dropped or repeated for the clocks'
//!   sake.
//! - `clock`: the same for stereo music (the A2DP sink tool's playback).
//! - `drift`: moves samples in and out of the queues, and for the tests the
//!   way they were read before, with samples dropped and repeated.
//! - `pull`: fills the buffers of a device that asks for audio (Core Audio,
//!   PipeWire).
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
// it, and Windows, macOS and Linux have one. A system that gets one leaves this.
#![cfg_attr(not(any(windows, target_os = "macos", target_os = "linux")), allow(dead_code))]

mod clock;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[cfg_attr(target_os = "macos", path = "macos/device.rs")]
#[cfg_attr(target_os = "linux", path = "linux/device.rs")]
mod device;
mod drift;
// Plain logic, so its tests run everywhere
#[cfg(any(target_os = "linux", test))]
#[path = "linux/link.rs"]
mod link;
#[cfg(any(target_os = "macos", target_os = "linux", test))]
mod pull;
mod render;
mod signal_out;
mod tap;
mod wav;

#[cfg(target_os = "linux")]
pub use audio_devices::{OWN_MICROPHONE, OWN_MICROPHONE_NAME};
pub use render::{
    PcmConsumer, PcmCopy, PcmProducer, Processing, RenderCounters, RenderError, RenderStats, Renderer, StereoFrame,
    StereoProducer, StereoRenderer, VoiceFeed, pcm_channel,
};
pub use signal_out::SignalPlayer;
pub use tap::MicTap;
pub use wav::WavSink;

/// How often the parts log their debug summary
pub(crate) const SUMMARY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);
