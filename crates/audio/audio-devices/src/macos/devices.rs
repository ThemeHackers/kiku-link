//! The device functions on macOS, through Core Audio: the lists and formats
//! come from the `cpal` crate, the rest from mac-sys.
//!
//! A device's ID is its Core Audio UID: the string part of `cpal::DeviceId`,
//! without the host prefix its Display form adds. One device can play and
//! record; it is then in both lists, under the same ID.
//!
//! Nothing here opens a stream.

use std::fmt::Display;

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, Host};
use mac_sys::audio::{self, Side, Transport};
use mac_sys::audio_process::{self, AudioProcess};
use mac_sys::audio_tap::DEVICE_UID;

use crate::recorders::{self, Client};
pub use crate::volume::EndpointVolume;
use crate::{CaptureError, DeviceInfo, EndpointRole, MixFormat};

/// The target of audio-capture's device log lines, which log filters match on
const LOG_TARGET: &str = "audio_capture::devices";

/// Start of the UID cpal gives the private device it records an output
/// through. This process sees that device while such a recording runs, but
/// nobody can choose it.
const CPAL_LOOPBACK_UID: &str = "com.cpal.LoopbackRecordAggregateDevice.";

/// Output devices, in Core Audio's order
pub fn render_devices() -> Result<Vec<DeviceInfo>, CaptureError> {
    let host = cpal::default_host();
    let default_id = host.default_output_device().and_then(|d| device_id(&d));
    let default_input = host.default_input_device().and_then(|d| device_id(&d));
    let mut out = Vec::new();
    for device in host.output_devices().map_err(|e| core_audio("listing the output devices", &e))? {
        let Some((mut info, transport)) = listed(&device, default_id.as_deref()) else { continue };
        // Only a loopback driver records what is played to it. The inputs of
        // a headset or an aggregate device are microphones.
        if transport == Transport::Virtual && device.supports_input() {
            info.capture_name = Some(info.name.clone());
            info.capture_rate = device.default_input_config().ok().map(|c| c.sample_rate());
            info.capture_is_default = default_input.as_deref() == Some(info.id.as_str());
        }
        out.push(info);
    }
    tracing::debug!(target: LOG_TARGET, "audio devices: {} output devices", out.len());
    Ok(out)
}

/// Input devices, in Core Audio's order
pub fn capture_devices() -> Result<Vec<DeviceInfo>, CaptureError> {
    let host = cpal::default_host();
    let default_id = host.default_input_device().and_then(|d| device_id(&d));
    let out: Vec<DeviceInfo> = host
        .input_devices()
        .map_err(|e| core_audio("listing the input devices", &e))?
        .filter_map(|d| listed(&d, default_id.as_deref()).map(|(info, _)| info))
        .collect();
    tracing::debug!(target: LOG_TARGET, "audio devices: {} input devices", out.len());
    Ok(out)
}

/// ID of the default output device, if there is one
pub fn default_render_device() -> Option<String> {
    device_id(&cpal::default_host().default_output_device()?)
}

/// Make `id` the default output device, the one apps play to. macOS keeps a
/// second one for alert sounds, which stays as it is, like Windows' device
/// for calls does there.
///
/// This changes a system-wide user setting.
pub fn set_default_render_device(id: &str) -> Result<(), CaptureError> {
    make_default(id, Side::Output, "switching the default output device")
}

/// ID of the default input device, if there is one. macOS keeps one for
/// every role.
pub fn default_capture_device(_role: EndpointRole) -> Option<String> {
    device_id(&cpal::default_host().default_input_device()?)
}

/// The input side of the output device `id`: the same device, if it also
/// records
pub fn paired_capture_device(id: &str) -> Option<String> {
    find_cpal(&cpal::default_host(), id).ok()?.supports_input().then(|| id.to_owned())
}

/// Make `id` the default input device. macOS has one for every role, so each
/// role sets that one: a caller that goes through the roles sets it again to
/// the same device.
///
/// This changes a system-wide user setting.
pub fn set_default_capture_device(id: &str, _role: EndpointRole) -> Result<(), CaptureError> {
    make_default(id, Side::Input, "switching the default input device")
}

fn make_default(id: &str, side: Side, context: &'static str) -> Result<(), CaptureError> {
    let device = find(id)?;
    if !device.can_be_default(side) {
        return Err(core_audio(context, &"macOS does not allow this device as the default one"));
    }
    device.make_default(side).map_err(|e| core_audio(context, &e))
}

/// Whether an application records from the input side of the output device
/// `id` ([`RecordingDevice`]). `Ok(None)`: the device has no input side
pub fn mic_capture_active(id: &str) -> Result<Option<bool>, CaptureError> {
    RecordingDevice::open(id)?.map(|d| d.active()).transpose()
}

/// The input side of an output device, for asking often whether an
/// application records from it: the device is looked up once.
///
/// An application that records through an aggregate device with this one in
/// it is not seen: Core Audio names the aggregate device then.
///
/// Not run on a Mac yet.
#[derive(Debug)]
pub struct RecordingDevice(audio::Device);

impl RecordingDevice {
    /// Of the output device `id`. `Ok(None)`: it has no input side. An error
    /// too if macOS does not tell who records, before 14.2.
    pub fn open(id: &str) -> Result<Option<RecordingDevice>, CaptureError> {
        if !find_cpal(&cpal::default_host(), id)?.supports_input() {
            return Ok(None);
        }
        processes()?;
        find(id).map(|d| Some(RecordingDevice(d)))
    }

    /// Whether an application other than BlueCaster records from it now
    pub fn active(&self) -> Result<bool, CaptureError> {
        // One question instead of some for each process, most of the time
        if !self.0.in_use().map_err(|e| core_audio("reading whether the device is in use", &e))? {
            return Ok(false);
        }
        Ok(recorders::records(processes()?, &self.0))
    }
}

fn processes() -> Result<Vec<AudioProcess>, CaptureError> {
    audio_process::processes().map_err(|e| core_audio("listing the processes that use audio", &e))
}

impl Client for AudioProcess {
    type Device = audio::Device;

    fn runs_input(&self) -> Option<bool> {
        (*self).runs_input().ok()
    }

    fn input_devices(&self) -> Option<Vec<audio::Device>> {
        (*self).input_devices().ok()
    }

    fn is_this_process(&self) -> bool {
        self.pid().is_ok_and(|pid| pid == std::process::id())
    }

    fn program(&self) -> Option<String> {
        mac_sys::process::program_of(self.pid().ok()?)
    }
}

/// Who records from the input side of `id`, for the log. Always empty: the
/// log names no programs here
pub fn mic_recorders(_id: &str) -> Vec<String> {
    Vec::new()
}

/// Sample rate of an output device (None = the default one); None if it
/// cannot be read
pub fn mix_rate(device_id: Option<&str>) -> Option<u32> {
    mix_format(device_id).map(|f| f.rate)
}

/// [`MixFormat`] of an output device (None = the default one); None if it
/// cannot be read
pub fn mix_format(device_id: Option<&str>) -> Option<MixFormat> {
    let host = cpal::default_host();
    let device = match device_id {
        Some(id) => find_cpal(&host, id).ok()?,
        None => host.default_output_device()?,
    };
    let config = device.default_output_config().ok()?;
    let format = MixFormat {
        rate: config.sample_rate(),
        channels: config.channels(),
        bits: u16::try_from(config.sample_format().bits_per_sample()).ok()?,
    };
    // A device without output streams has an empty format
    (format.rate > 0 && format.channels > 0).then_some(format)
}

/// The device's UID; None once it is gone
fn device_id(device: &Device) -> Option<String> {
    device.id().ok().map(|id| id.id().to_owned())
}

/// The device whose UID is `id`, for mac-sys' calls
pub(crate) fn find(id: &str) -> Result<audio::Device, CaptureError> {
    audio::Device::from_uid(id)
        .map_err(|e| core_audio("looking up the audio device", &e))?
        .ok_or_else(|| CaptureError::DeviceNotFound(id.to_owned()))
}

/// The device whose UID is `id`, for cpal's calls
fn find_cpal(host: &Host, id: &str) -> Result<Device, CaptureError> {
    host.devices()
        .map_err(|e| core_audio("listing the audio devices", &e))?
        .find(|d| d.id().is_ok_and(|known| known.id() == id))
        .ok_or_else(|| CaptureError::DeviceNotFound(id.to_owned()))
}

/// Whether the device `uid` exists only for a recording of this process
fn is_for_recording(uid: &str) -> bool {
    uid.starts_with(CPAL_LOOPBACK_UID) || uid.starts_with(DEVICE_UID)
}

/// The list entry of a device, without its recording side, and how the device
/// is connected. None for a device that is gone and for a recording's own
fn listed(device: &Device, default_id: Option<&str>) -> Option<(DeviceInfo, Transport)> {
    let id = device_id(device).filter(|id| !id.is_empty() && !is_for_recording(id))?;
    let transport = find(&id).ok().and_then(|d| d.transport().ok()).unwrap_or(Transport::Other);
    let info = DeviceInfo {
        is_default: default_id == Some(id.as_str()),
        id,
        name: device.description().map(|d| d.name().to_owned()).unwrap_or_default(),
        short_name: None,
        adapter_name: None,
        is_virtual: is_virtual(transport),
        is_display: is_display(transport),
        capture_name: None,
        capture_rate: None,
        capture_is_default: false,
    };
    Some((info, transport))
}

/// A device made by software: a loopback driver or an aggregate device
fn is_virtual(transport: Transport) -> bool {
    matches!(transport, Transport::Virtual | Transport::Aggregate)
}

/// A monitor's or TV's audio
fn is_display(transport: Transport) -> bool {
    matches!(transport, Transport::Hdmi | Transport::DisplayPort)
}

pub(crate) fn core_audio(context: &'static str, e: &impl Display) -> CaptureError {
    CaptureError::Wasapi { context, message: e.to_string() }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const UNKNOWN: &str = "no such device";

    fn check_list(devices: &[DeviceInfo], default_id: Option<String>) {
        assert!(devices.iter().all(|d| !d.id.is_empty()));
        let ids: HashSet<&str> = devices.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids.len(), devices.len(), "an ID is listed twice");
        let marked: Vec<&str> = devices.iter().filter(|d| d.is_default).map(|d| d.id.as_str()).collect();
        assert_eq!(marked, default_id.as_deref().into_iter().collect::<Vec<_>>());
    }

    // A machine without audio devices passes these tests with empty lists. No
    // test makes a real device the default one: that would change the machine

    #[test]
    fn output_list_is_consistent() {
        let devices = render_devices().unwrap();
        check_list(&devices, default_render_device());
        for d in &devices {
            assert_eq!(mix_rate(Some(&d.id)), mix_format(Some(&d.id)).map(|f| f.rate));
            // Only what records what is played to it has a recording side
            assert!(d.capture_name.is_none() || d.is_virtual);
            assert!(d.capture_rate.is_none() || d.capture_name.is_some());
            assert!(!d.capture_is_default || default_capture_device(EndpointRole::Console).as_ref() == Some(&d.id));
        }
    }

    #[test]
    fn input_list_is_consistent() {
        let devices = capture_devices().unwrap();
        check_list(&devices, default_capture_device(EndpointRole::Console));
        for role in EndpointRole::ALL {
            assert_eq!(default_capture_device(role), default_capture_device(EndpointRole::Console));
        }
        for d in &devices {
            assert_eq!(paired_capture_device(&d.id).as_ref(), Some(&d.id));
            // Who records is up to the machine
            assert!(matches!(mic_capture_active(&d.id), Ok(Some(_))));
        }
    }

    #[test]
    fn default_format_is_the_default_devices() {
        let by_id = default_render_device().and_then(|id| mix_format(Some(&id)));
        assert_eq!(mix_format(None), by_id);
        assert_eq!(mix_rate(None), by_id.map(|f| f.rate));
    }

    #[test]
    fn unknown_ids_are_not_found() {
        for id in ["", UNKNOWN] {
            assert_eq!(mix_rate(Some(id)), None);
            assert_eq!(mix_format(Some(id)), None);
            assert_eq!(paired_capture_device(id), None);
            assert!(matches!(set_default_render_device(id), Err(CaptureError::DeviceNotFound(_))));
            assert!(matches!(
                set_default_capture_device(id, EndpointRole::Console),
                Err(CaptureError::DeviceNotFound(_))
            ));
            assert!(matches!(mic_capture_active(id), Err(CaptureError::DeviceNotFound(_))));
        }
    }

    #[test]
    fn kind_comes_from_the_connection() {
        let kind = |t: Transport| (is_virtual(t), is_display(t));
        assert_eq!(kind(Transport::Virtual), (true, false));
        assert_eq!(kind(Transport::Aggregate), (true, false));
        assert_eq!(kind(Transport::Hdmi), (false, true));
        assert_eq!(kind(Transport::DisplayPort), (false, true));
        assert_eq!(kind(Transport::Other), (false, false));
    }
}
