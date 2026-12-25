//! The device functions on Linux, through PipeWire ([`crate::watch`]).
//!
//! The output list also has BlueCaster's own device ([`OWN_DEVICE`]). It only
//! exists while a capture of it runs (audio-capture creates it), but it can be
//! chosen, and made the default device, at any time.
//!
//! The device volume and telling who records are not there yet.

use std::sync::{Mutex, PoisonError};

pub use crate::volume::EndpointVolume;
use crate::watch::{self, Devices, Entry, Side};
use crate::{CaptureError, DeviceInfo, EndpointRole, MixFormat};

/// The ID of BlueCaster's own output device: what plays to it is captured
/// and not heard
pub const OWN_DEVICE: &str = "bluecaster";
/// The name the system shows for it
pub const OWN_DEVICE_NAME: &str = "BlueCaster";

/// What BlueCaster replaced when it made [`OWN_DEVICE`] the default device
struct Replaced {
    /// The default device before
    was: Option<String>,
    /// The user's choice before; None: the system chose
    configured: Option<String>,
}

static REPLACED: Mutex<Option<Replaced>> = Mutex::new(None);

/// What a capture needs to know of the device it records
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureNode {
    /// 0 = not known
    pub channels: u16,
    /// The speakers (dwChannelMask); 0 = not known
    pub mask: u32,
    /// The least frames PipeWire works on at a time
    pub least_quantum: u32,
}

/// The output device `id` (None = the default one), for its capture
#[doc(hidden)]
pub fn capture_node(id: Option<&str>) -> Result<CaptureNode, CaptureError> {
    let devices = watch::devices()?;
    if id == Some(OWN_DEVICE) {
        return Ok(CaptureNode { channels: 2, mask: 0x3, least_quantum: devices.least_quantum() });
    }
    let name = id.or_else(|| devices.default_of(Side::Output)).ok_or(CaptureError::NoDevice)?;
    match devices.find(Side::Output, name) {
        Some(e) => Ok(node(e, &devices)),
        None if id.is_some() => Err(CaptureError::DeviceNotFound(name.to_owned())),
        // The default device is just changing: the capture follows it
        None => Ok(CaptureNode { channels: 0, mask: 0, least_quantum: devices.least_quantum() }),
    }
}

/// The input device `id`, for its capture
#[doc(hidden)]
pub fn input_node(id: &str) -> Result<CaptureNode, CaptureError> {
    let devices = watch::devices()?;
    let entry = devices.find(Side::Input, id).ok_or_else(|| CaptureError::DeviceNotFound(id.to_owned()))?;
    Ok(node(entry, &devices))
}

fn node(e: &Entry, devices: &Devices) -> CaptureNode {
    CaptureNode { channels: e.channels, mask: e.mask, least_quantum: devices.least_quantum() }
}

/// Output devices, BlueCaster's own last
pub fn render_devices() -> Result<Vec<DeviceInfo>, CaptureError> {
    let devices = watch::devices()?;
    let mut out = listed(&devices, Side::Output);
    let mut own = info(OWN_DEVICE.into(), OWN_DEVICE_NAME.into(), &devices, Side::Output);
    own.is_virtual = true;
    out.push(own);
    Ok(out)
}

/// Input devices
pub fn capture_devices() -> Result<Vec<DeviceInfo>, CaptureError> {
    Ok(listed(&watch::devices()?, Side::Input))
}

/// ID of the default output device, if there is one
pub fn default_render_device() -> Option<String> {
    watch::devices().ok()?.default_of(Side::Output).map(str::to_owned)
}

/// Make `id` the default output device. BlueCaster's own takes over once it
/// exists.
pub fn set_default_render_device(id: &str) -> Result<(), CaptureError> {
    let devices = watch::devices()?;
    let mut replaced = REPLACED.lock().unwrap_or_else(PoisonError::into_inner);
    if id == OWN_DEVICE {
        watch::set_configured(Side::Output, Some(id))?;
        let other = |name: Option<&str>| name.filter(|&n| n != OWN_DEVICE).map(str::to_owned);
        // Made the default a second time: what it replaced stays
        if replaced.is_none() {
            *replaced = Some(Replaced {
                was: other(devices.default_of(Side::Output)),
                configured: other(devices.configured(Side::Output)),
            });
        }
        return Ok(());
    }
    if devices.find(Side::Output, id).is_none() {
        return Err(CaptureError::DeviceNotFound(id.to_owned()));
    }
    // Back to the device before: a system that chose it by itself goes on
    // choosing
    let configured = match replaced.take() {
        Some(r) if r.was.as_deref() == Some(id) => r.configured,
        _ => Some(id.to_owned()),
    };
    watch::set_configured(Side::Output, configured.as_deref())
}

/// ID of the default input device, if there is one. PipeWire keeps one for
/// every role.
pub fn default_capture_device(_role: EndpointRole) -> Option<String> {
    watch::devices().ok()?.default_of(Side::Input).map(str::to_owned)
}

/// The input side of the output device `id`: none that is listed. A capture
/// records an output device without one.
pub fn paired_capture_device(_id: &str) -> Option<String> {
    None
}

/// Make `id` the default input device
pub fn set_default_capture_device(id: &str, _role: EndpointRole) -> Result<(), CaptureError> {
    if watch::devices()?.find(Side::Input, id).is_none() {
        return Err(CaptureError::DeviceNotFound(id.to_owned()));
    }
    watch::set_configured(Side::Input, Some(id))
}

/// Whether an application records from the input side of the output device
/// `id`. An error rather than "nobody does", which is not known
pub fn mic_capture_active(_id: &str) -> Result<Option<bool>, CaptureError> {
    Err(CaptureError::Unsupported("telling who records"))
}

/// Who records from the input side of `id`, for the log; empty when that
/// cannot be read
pub fn mic_recorders(_id: &str) -> Vec<String> {
    Vec::new()
}

/// Sample rate of an output device (None = the default one); None if it
/// cannot be read
pub fn mix_rate(device_id: Option<&str>) -> Option<u32> {
    mix_format(device_id).map(|f| f.rate)
}

/// [`MixFormat`] of an output device (None = the default one); None if it
/// cannot be read. PipeWire mixes every device at one rate, in 32-bit float.
/// BlueCaster's own device takes the rate of its capture, so it has none.
pub fn mix_format(device_id: Option<&str>) -> Option<MixFormat> {
    let devices = watch::devices().ok()?;
    let entry = devices.find(Side::Output, device_id.or_else(|| devices.default_of(Side::Output))?)?;
    (entry.name != OWN_DEVICE && entry.channels > 0).then_some(())?;
    Some(MixFormat { rate: devices.rate()?, channels: entry.channels, bits: 32 })
}

fn listed(devices: &Devices, side: Side) -> Vec<DeviceInfo> {
    let of_side = devices.list.iter().filter(|e| e.side == side && e.name != OWN_DEVICE);
    of_side
        .map(|e| DeviceInfo {
            is_virtual: e.is_virtual,
            // ALSA's profile names: "alsa_output.pci-0000_01_00.1.hdmi-stereo"
            is_display: side == Side::Output && e.name.contains("hdmi"),
            ..info(e.name.clone(), e.description.clone(), devices, side)
        })
        .collect()
}

fn info(id: String, name: String, devices: &Devices, side: Side) -> DeviceInfo {
    DeviceInfo {
        is_default: devices.default_of(side) == Some(id.as_str()),
        id,
        name,
        short_name: None,
        adapter_name: None,
        is_virtual: false,
        is_display: false,
        capture_name: None,
        capture_rate: None,
        capture_is_default: false,
    }
}

// With and without PipeWire: tests/pipewire.rs of audio-capture has the ones
// that need it
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_ids_are_refused() {
        for id in ["", "no such device"] {
            let refused = |e| matches!(e, CaptureError::DeviceNotFound(_) | CaptureError::NoAudioServer);
            assert!(refused(set_default_render_device(id).unwrap_err()));
            assert!(refused(set_default_capture_device(id, EndpointRole::Console).unwrap_err()));
            assert!(refused(capture_node(Some(id)).unwrap_err()));
            assert!(refused(input_node(id).unwrap_err()));
            assert_eq!(mix_format(Some(id)), None);
        }
    }

    #[test]
    fn the_own_device_is_always_offered() {
        match render_devices() {
            Ok(list) => {
                let own: Vec<_> = list.iter().filter(|d| d.id == OWN_DEVICE).collect();
                assert_eq!(own.len(), 1);
                assert!(own[0].is_virtual);
                assert_eq!(mix_format(Some(OWN_DEVICE)), None);
            }
            Err(e) => assert!(matches!(e, CaptureError::NoAudioServer), "{e}"),
        }
    }
}
