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
//! streams, nothing from the Bluetooth side or the app's settings, and no
//! unsafe code (Win32 goes through win-sys, Core Audio through cpal and
//! mac-sys).
//!
//! Each system has its own `devices` module with the same functions:
//! `src/windows/` (WASAPI), `src/macos/` (Core Audio), `src/linux/`
//! (PipeWire, which can also change the default device) and `src/portable/`
//! (every other system). The portable one reaches no device: empty lists, and
//! [`CaptureError::Unsupported`]. The device volume is part of the Windows
//! module and has a module `volume` of its own on macOS and, reaching nothing,
//! in `src/portable/`. The per-app volume exists on Windows only; every other
//! system uses the portable `mixer`.

#![forbid(unsafe_code)]
#[cfg_attr(windows, path = "windows/devices.rs")]
#[cfg_attr(target_os = "macos", path = "macos/devices.rs")]
#[cfg_attr(target_os = "linux", path = "linux/devices.rs")]
#[cfg_attr(not(any(windows, target_os = "macos", target_os = "linux")), path = "portable/devices.rs")]
mod devices;
mod error;
mod info;
#[cfg_attr(windows, path = "windows/mixer.rs")]
#[cfg_attr(not(windows), path = "portable/mixer.rs")]
mod mixer;
mod mixer_app;
#[cfg(target_os = "linux")]
#[path = "linux/notify.rs"]
mod notify;
#[cfg(not(windows))]
#[cfg_attr(target_os = "macos", path = "macos/volume.rs")]
#[cfg_attr(not(target_os = "macos"), path = "portable/volume.rs")]
mod volume;
// Plain logic, so its tests run everywhere
#[cfg(any(target_os = "macos", test))]
#[path = "macos/own_change.rs"]
mod own_change;
#[cfg(windows)]
#[path = "windows/wasapi_error.rs"]
mod wasapi_error;
#[cfg(target_os = "linux")]
#[path = "linux/watch.rs"]
mod watch;

#[cfg(target_os = "linux")]
pub use devices::{CaptureNode, OWN_DEVICE, OWN_DEVICE_NAME, capture_node, input_node};
pub use devices::{
    EndpointVolume, capture_devices, default_capture_device, default_render_device, mic_capture_active, mic_recorders,
    mix_format, mix_rate, paired_capture_device, render_devices, set_default_capture_device, set_default_render_device,
};
#[cfg(windows)]
pub use error::APP_CAPTURE_MIN_BUILD;
pub use error::CaptureError;
#[cfg(not(windows))]
pub use info::EndpointRole;
pub use info::{DeviceInfo, MixFormat};
pub use mixer::{mixer_apps, set_mixer_app};
pub use mixer_app::{MixerApp, SYSTEM_SOUNDS};
#[cfg(target_os = "linux")]
pub use notify::{DeviceWatch, watch_devices};
#[cfg(windows)]
pub use win_sys::audio_policy::EndpointRole;
