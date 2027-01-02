//! Audio devices around the capture and the render: the output and input
//! device lists, the default device and switching it, the mix rate and
//! format, the device volume primitives of volume sync, which apps record
//! from a microphone, and the per-app volume of Windows' volume mixer
//! ([`mixer_apps`]).
//!
//! The crate moved out of audio-capture, which re-exports it at the old
//! paths (`audio_capture::render_devices`, ...), together with the error
//! type both use ([`CaptureError`]); the log lines keep audio-capture's
//! targets. Only device control belongs here: no capture or render
//! streams (but for the device BlueCaster adds itself on Linux,
//! [`OwnMicrophone`]), nothing from the Bluetooth side or the app's settings, and no
//! unsafe code (Win32 goes through win-sys, Core Audio through cpal and
//! mac-sys).
//!
//! Each system has its own `devices` module with the same functions:
//! `src/windows/` (WASAPI), `src/macos/` (Core Audio), `src/linux/`
//! (PipeWire, which can also change the default device) and `src/portable/`
//! (every other system). The portable one reaches no device: empty lists, and
//! [`CaptureError::Unsupported`]. The device volume is part of the Windows
//! module and has a module `volume` of its own on macOS, on Linux and,
//! reaching nothing, in `src/portable/`. The per-app volume exists on Windows
//! and on Linux; every other system uses the portable `mixer`.

#![forbid(unsafe_code)]
#[cfg_attr(windows, path = "windows/devices.rs")]
#[cfg_attr(target_os = "macos", path = "macos/devices.rs")]
#[cfg_attr(target_os = "linux", path = "linux/devices.rs")]
#[cfg_attr(not(any(windows, target_os = "macos", target_os = "linux")), path = "portable/devices.rs")]
mod devices;
mod error;
mod info;
#[cfg(target_os = "linux")]
#[path = "linux/microphone.rs"]
mod microphone;
#[cfg_attr(windows, path = "windows/mixer.rs")]
#[cfg_attr(target_os = "linux", path = "linux/mixer.rs")]
#[cfg_attr(not(any(windows, target_os = "linux")), path = "portable/mixer.rs")]
mod mixer;
mod mixer_app;
#[cfg(target_os = "linux")]
#[path = "linux/notify.rs"]
mod notify;
#[cfg(not(windows))]
#[cfg_attr(target_os = "macos", path = "macos/volume.rs")]
#[cfg_attr(target_os = "linux", path = "linux/volume.rs")]
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), path = "portable/volume.rs")]
mod volume;
// Plain logic, so its tests run everywhere
#[cfg(any(target_os = "macos", target_os = "linux", test))]
mod own_change;
#[cfg(target_os = "linux")]
#[path = "linux/props.rs"]
mod props;
// Plain logic, so its tests run everywhere
#[cfg(any(target_os = "macos", test))]
#[path = "macos/recorders.rs"]
mod recorders;
#[cfg(any(target_os = "linux", test))]
#[path = "linux/streams.rs"]
mod streams;
#[cfg(any(target_os = "linux", test))]
#[path = "linux/volumes.rs"]
mod volumes;
#[cfg(windows)]
#[path = "windows/wasapi_error.rs"]
mod wasapi_error;
#[cfg(target_os = "linux")]
#[path = "linux/watch.rs"]
mod watch;

#[cfg(target_os = "macos")]
pub use devices::RecordingDevice;
#[cfg(target_os = "linux")]
pub use devices::{
    CaptureNode, OWN_DEVICE, OWN_DEVICE_NAME, OWN_MICROPHONE, OWN_MICROPHONE_NAME, capture_node, input_node,
};
pub use devices::{
    EndpointVolume, capture_devices, default_capture_device, default_render_device, mic_capture_active, mic_recorders,
    mix_format, mix_rate, paired_capture_device, render_devices, set_default_capture_device, set_default_render_device,
};
#[cfg(windows)]
pub use devices::{
    capture_stable_ids, default_communications_device, render_stable_ids, set_default_communications_device,
};
#[cfg(windows)]
pub use error::APP_CAPTURE_MIN_BUILD;
pub use error::CaptureError;
#[cfg(not(windows))]
pub use info::EndpointRole;
pub use info::{DeviceInfo, MixFormat, StableId};
#[cfg(target_os = "linux")]
pub use microphone::{OWN_MICROPHONE_RATE, OwnMicrophone, Played};
#[cfg(target_os = "linux")]
pub use mixer::{app_streams, playing_apps};
pub use mixer::{mixer_apps, set_mixer_app};
pub use mixer_app::{MixerApp, SYSTEM_SOUNDS};
#[cfg(target_os = "linux")]
pub use notify::{DeviceWatch, watch_devices};
#[cfg(target_os = "linux")]
pub use streams::PlayingApp;
#[cfg(windows)]
pub use win_sys::audio_policy::EndpointRole;

/// The active output devices that have a stable ID beside their ID: none on
/// this system, whose device IDs a driver update does not change
#[cfg(not(windows))]
pub fn render_stable_ids() -> Vec<StableId> {
    Vec::new()
}

/// [`render_stable_ids`] of the active recording devices
#[cfg(not(windows))]
pub fn capture_stable_ids() -> Vec<StableId> {
    Vec::new()
}

/// ID of the output device calls use by default: only Windows keeps one apart
/// from the default output
#[cfg(not(windows))]
pub fn default_communications_device() -> Option<String> {
    None
}

/// Make `id` the output device calls use by default: only on Windows
#[cfg(not(windows))]
pub fn set_default_communications_device(_id: &str) -> Result<(), CaptureError> {
    Err(CaptureError::Unsupported("switching the default output device for calls"))
}
