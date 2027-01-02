//! Render and capture devices: the lists (with v1's virtual device heuristic), the
//! default device, its mix rate and format, switching the default
//! (IPolicyConfig) and the endpoint volume primitives of volume sync.
//!
//! Every function initialises COM on the calling thread for its own
//! duration (MTA, or whatever apartment the thread already has).

use wasapi::{DeviceEnumerator, Direction};
use win_sys::audio_policy::{self, ComApartment, EndpointHints};

use crate::info::is_virtual_name;
use crate::{CaptureError, DeviceInfo, MixFormat, StableId};

/// The log target this module had in audio-capture, which log filters match on
const LOG_TARGET: &str = "audio_capture::devices";

/// E_NOTFOUND (HRESULT_FROM_WIN32(ERROR_NOT_FOUND)): no such endpoint, or
/// no default one
const E_NOTFOUND: u32 = 0x8007_0490;
/// E_INVALIDARG: what GetDevice returns for an ID that is not an endpoint
/// ID at all (a stale or mangled setting)
const E_INVALIDARG: u32 = 0x8007_0057;

fn not_found(code: i32) -> bool {
    matches!(code as u32, E_NOTFOUND | E_INVALIDARG)
}

fn com() -> Result<ComApartment, CaptureError> {
    ComApartment::init_mta().map_err(|e| CaptureError::windows("CoInitializeEx", e.code().0, e.message()))
}

/// Active render endpoints, in Windows' order
pub fn render_devices() -> Result<Vec<DeviceInfo>, CaptureError> {
    let _com = com()?;
    let enumerator = DeviceEnumerator::new().map_err(|e| CaptureError::from_wasapi("device enumerator", e))?;
    let default_id = enumerator.get_default_device(&Direction::Render).and_then(|d| d.get_id()).ok();
    let collection = enumerator
        .get_device_collection(&Direction::Render)
        .map_err(|e| CaptureError::from_wasapi("EnumAudioEndpoints", e))?;
    let mut out = Vec::new();
    for device in &collection {
        let Ok(device) = device else { continue };
        let Ok(id) = device.get_id() else { continue };
        let name = device.get_friendlyname().unwrap_or_default();
        let short_name = device.get_description().ok().filter(|s| !s.trim().is_empty());
        let adapter_name = device.get_interface_friendlyname().ok().filter(|s| !s.trim().is_empty());
        let hints = audio_policy::endpoint_hints(&id).unwrap_or_default();
        out.push(DeviceInfo {
            is_default: default_id.as_deref() == Some(id.as_str()),
            is_virtual: is_virtual_device(&name, &hints),
            is_display: hints.form_factor == Some(DISPLAY_FORM_FACTOR),
            id,
            name,
            short_name,
            adapter_name,
            capture_name: None,
            capture_rate: None,
            capture_is_default: false,
        });
    }
    let ids: Vec<String> = out.iter().map(|d| d.id.clone()).collect();
    match audio_policy::paired_capture_sides(&ids) {
        // Only a virtual device's recording side is what is rendered to it:
        // a headset's or a sound card's is its own microphone, line in or
        // stereo mix (issue #86: a headset listed as "Microphone (...)")
        Ok(sides) => out.iter_mut().zip(sides).filter(|(d, _)| d.is_virtual).for_each(|(d, side)| {
            let side = side.unwrap_or_default();
            d.capture_name = side.name;
            d.capture_rate = side.rate;
            d.capture_is_default = side.is_default;
        }),
        Err(e) => {
            tracing::debug!(target: LOG_TARGET, "audio devices: capture sides not read: HRESULT 0x{:08x}", e.code().0 as u32)
        }
    }
    if tracing::enabled!(target: LOG_TARGET, tracing::Level::DEBUG) {
        tracing::debug!(target: LOG_TARGET, "audio devices: {} active render endpoints, default {default_id:?}", out.len());
        for d in &out {
            tracing::debug!(target: LOG_TARGET,
                "audio devices: \"{}\" id {}{}{}{}",
                d.name,
                d.id,
                if d.is_default { " (default)" } else { "" },
                if d.is_virtual {
                    " (virtual)"
                } else if d.is_display {
                    " (display)"
                } else {
                    ""
                },
                d.capture_name.as_deref().map(|c| format!(" (records as \"{c}\")")).unwrap_or_default()
            );
        }
    }
    Ok(out)
}

/// The active render endpoints that have a stable ID: none before Windows 11
/// 24H2, and Windows does not promise one for every endpoint since. An
/// endpoint gets a new ID at every driver update; the stable ID stays.
pub fn render_stable_ids() -> Vec<StableId> {
    stable_ids(&Direction::Render)
}

/// [`render_stable_ids`] of the active capture endpoints
pub fn capture_stable_ids() -> Vec<StableId> {
    stable_ids(&Direction::Capture)
}

fn stable_ids(direction: &Direction) -> Vec<StableId> {
    let Ok(_com) = com() else { return Vec::new() };
    let Ok(collection) = DeviceEnumerator::new().and_then(|e| e.get_device_collection(direction)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut endpoints = 0;
    for device in &collection {
        let Ok(id) = device.and_then(|d| d.get_id()) else { continue };
        endpoints += 1;
        if let Ok(Some(stable_id)) = audio_policy::endpoint_stable_id(&id) {
            out.push(StableId { id, stable_id });
        }
    }
    tracing::debug!(target: LOG_TARGET, "audio devices: {} of {endpoints} {direction} endpoints have a stable ID", out.len());
    out
}

/// Active capture endpoints (microphones, line in, the recording sides of
/// cables), in Windows' order. `is_default`: the default recording device
/// (Console role); `is_virtual` and `is_display` as for render devices;
/// no capture side of their own.
pub fn capture_devices() -> Result<Vec<DeviceInfo>, CaptureError> {
    let _com = com()?;
    let enumerator = DeviceEnumerator::new().map_err(|e| CaptureError::from_wasapi("device enumerator", e))?;
    let default_id = enumerator.get_default_device(&Direction::Capture).and_then(|d| d.get_id()).ok();
    let collection = enumerator
        .get_device_collection(&Direction::Capture)
        .map_err(|e| CaptureError::from_wasapi("EnumAudioEndpoints", e))?;
    let mut out = Vec::new();
    for device in &collection {
        let Ok(device) = device else { continue };
        let Ok(id) = device.get_id() else { continue };
        let name = device.get_friendlyname().unwrap_or_default();
        let hints = audio_policy::endpoint_hints(&id).unwrap_or_default();
        out.push(DeviceInfo {
            is_default: default_id.as_deref() == Some(id.as_str()),
            is_virtual: is_virtual_device(&name, &hints),
            is_display: hints.form_factor == Some(DISPLAY_FORM_FACTOR),
            short_name: device.get_description().ok().filter(|s| !s.trim().is_empty()),
            adapter_name: device.get_interface_friendlyname().ok().filter(|s| !s.trim().is_empty()),
            id,
            name,
            capture_name: None,
            capture_rate: None,
            capture_is_default: false,
        });
    }
    tracing::debug!(target: LOG_TARGET, "audio devices: {} active capture endpoints, default {default_id:?}", out.len());
    Ok(out)
}

/// ID of the default render device (Console role), if there is one
pub fn default_render_device() -> Option<String> {
    let _com = com().ok()?;
    DeviceEnumerator::new().and_then(|e| e.get_default_device(&Direction::Render)).and_then(|d| d.get_id()).ok()
}

/// Make `id` the default output device (Console and Multimedia roles, as v1
/// does), through the undocumented IPolicyConfig interface. Changes the
/// user's system setting: the caller restores the previous default.
pub fn set_default_render_device(id: &str) -> Result<(), CaptureError> {
    if id.is_empty() {
        return Err(CaptureError::DeviceNotFound(String::new()));
    }
    let _com = com()?;
    tracing::debug!(target: LOG_TARGET, "audio devices: setting default render endpoint to {id}");
    audio_policy::set_default_endpoint(id).map_err(|e| {
        tracing::debug!(target: LOG_TARGET, "audio devices: SetDefaultEndpoint({id}) failed: HRESULT 0x{:08x}", e.code().0 as u32);
        set_default_error(id, e.code().0, e.message())
    })
}

/// ID of the render device calls use by default (Communications role), if
/// there is one
pub fn default_communications_device() -> Option<String> {
    let _com = com().ok()?;
    audio_policy::default_communications_endpoint().ok().flatten()
}

/// Make `id` the output device calls use by default (Communications role).
/// Changes the user's system setting: the caller restores the previous
/// default.
pub fn set_default_communications_device(id: &str) -> Result<(), CaptureError> {
    if id.is_empty() {
        return Err(CaptureError::DeviceNotFound(String::new()));
    }
    let _com = com()?;
    audio_policy::set_default_communications_endpoint(id).map_err(|e| set_default_error(id, e.code().0, e.message()))
}

fn set_default_error(id: &str, hresult: i32, message: String) -> CaptureError {
    if not_found(hresult) {
        CaptureError::DeviceNotFound(id.to_owned())
    } else {
        CaptureError::windows("SetDefaultEndpoint", hresult, message)
    }
}

/// ID of the default capture device for `role`, if there is one
pub fn default_capture_device(role: audio_policy::EndpointRole) -> Option<String> {
    let _com = com().ok()?;
    audio_policy::default_capture_endpoint(role).ok().flatten()
}

/// The capture endpoint paired with the render endpoint `id` ("CABLE
/// Output" for "CABLE Input"), if there is one
pub fn paired_capture_device(id: &str) -> Option<String> {
    let _com = com().ok()?;
    audio_policy::paired_capture_endpoint(id)
        .inspect_err(|e| {
            tracing::debug!(target: LOG_TARGET, "audio devices: capture side of {id} not read: HRESULT 0x{:08x}", e.code().0 as u32)
        })
        .ok()
        .flatten()
}

/// Make the capture endpoint `id` the default input device for `role`.
/// Changes the user's system setting: the caller restores the previous
/// default.
pub fn set_default_capture_device(id: &str, role: audio_policy::EndpointRole) -> Result<(), CaptureError> {
    if id.is_empty() {
        return Err(CaptureError::DeviceNotFound(String::new()));
    }
    let _com = com()?;
    audio_policy::set_default_capture_endpoint(id, role).map_err(|e| set_default_error(id, e.code().0, e.message()))
}

/// Whether an application records from the capture side paired with the
/// render endpoint `id` (a virtual cable's "CABLE Output" for "CABLE
/// Input"; [`audio_policy::capture_sessions_active`]): an audio session on
/// it is active, except for the ignored applications (`ignore`: executable
/// file names, Auto's per-app ignore list). `Ok(None)`: no capture
/// endpoint pairs with it (same container, else same adapter name).
pub fn mic_capture_active(id: &str, ignore: &[String]) -> Result<Option<bool>, CaptureError> {
    let _com = com()?;
    audio_policy::capture_sessions_active(id, ignore).map_err(|e| {
        if not_found(e.code().0) {
            CaptureError::DeviceNotFound(id.to_owned())
        } else {
            CaptureError::windows("capture sessions", e.code().0, e.message())
        }
    })
}

/// Who records from the capture side paired with the render endpoint `id`
/// ([`mic_capture_active`]), for the log: "app.exe from “CABLE Output”"
/// (the executable's file name, not its path); empty when nobody does or
/// it cannot be read
pub fn mic_recorders(id: &str) -> Vec<String> {
    let Ok(_com) = com() else { return Vec::new() };
    let mut out: Vec<String> = audio_policy::capture_session_recorders(id)
        .unwrap_or_default()
        .into_iter()
        .map(|(pid, endpoint)| {
            let exe = win_sys::process::image_path(pid)
                .map(|p| p.rsplit(['\\', '/']).next().unwrap_or_default().to_owned())
                .unwrap_or_else(|| format!("process {pid}"));
            format!("{exe} from “{endpoint}”")
        })
        .collect();
    out.dedup();
    out
}

/// Shared-mode mix rate of a render device (None = the default one), for
/// the "auto" sample rate: what a loopback capture delivers without a
/// preferred rate. None if the device cannot be opened.
pub fn mix_rate(device_id: Option<&str>) -> Option<u32> {
    let _com = com().ok()?;
    let enumerator = DeviceEnumerator::new().ok()?;
    let device = match device_id {
        Some(id) => enumerator.get_device(id).ok()?,
        None => enumerator.get_default_device(&Direction::Render).ok()?,
    };
    let client = device.get_iaudioclient().ok()?;
    let mix = client.get_mixformat().ok()?;
    tracing::debug!(target: LOG_TARGET, "audio devices: mix rate of {device_id:?}: {} Hz", mix.get_samplespersec());
    Some(mix.get_samplespersec())
}

/// [`MixFormat`] of a render device (None = the default one). None if the
/// device cannot be opened.
pub fn mix_format(device_id: Option<&str>) -> Option<MixFormat> {
    let _com = com().ok()?;
    let enumerator = DeviceEnumerator::new().ok()?;
    let device = match device_id {
        Some(id) => enumerator.get_device(id).ok()?,
        None => enumerator.get_default_device(&Direction::Render).ok()?,
    };
    let client = device.get_iaudioclient().ok()?;
    let mix = client.get_mixformat().ok()?;
    let bits =
        device.get_device_format().ok().map_or(0, |f| valid_bits(f.get_validbitspersample(), f.get_bitspersample()));
    let format = MixFormat {
        rate: mix.get_samplespersec(),
        channels: mix.get_nchannels(),
        bits: if bits > 0 { bits } else { valid_bits(mix.get_validbitspersample(), mix.get_bitspersample()) },
    };
    tracing::debug!(target: LOG_TARGET,
        "audio devices: format of {device_id:?}: {format:?} (device format {} bit, mix {} bit)",
        bits,
        mix.get_bitspersample()
    );
    Some(format)
}

/// wValidBitsPerSample, which a plain WAVEFORMATEX leaves at 0 (its
/// container size counts then)
fn valid_bits(valid: u16, container: u16) -> u16 {
    if valid > 0 && valid <= container { valid } else { container }
}

/// EndpointFormFactor::DigitalAudioDisplayDevice
const DISPLAY_FORM_FACTOR: u32 = 9;

/// v1 AudioDeviceEnumerator::is_virtual_device: name patterns first, then
/// the endpoint's form factor and container ID
fn is_virtual_device(name: &str, hints: &EndpointHints) -> bool {
    if is_virtual_name(name) {
        return true;
    }
    // EndpointFormFactor::UnknownFormFactor
    const UNKNOWN_FORM_FACTOR: u32 = 8;
    if hints.form_factor == Some(UNKNOWN_FORM_FACTOR) {
        return true;
    }
    // Virtual devices typically have no container: the null container
    // {00000000-0000-0000-ffff-ffffffffffff} or an all-zero GUID
    const NULL_CONTAINER: u128 = 0x0000_0000_0000_0000_ffff_ffff_ffff_ffff;
    matches!(hints.container_id, Some(NULL_CONTAINER) | Some(0))
}

/// Master volume (the scalar the Windows slider shows, 0.0..=1.0) and mute
/// of a render endpoint: the primitives of volume sync. The 0..127 mapping
/// and the sync logic are core's.
///
/// Bound to the endpoint it was opened on: with `None`, the one that was the
/// default then. To follow the default device, compare
/// [`EndpointVolume::device_id`] with [`default_render_device`] and reopen.
/// Not `Send`: use it on the thread that opened it (it keeps COM
/// initialised there while it lives).
#[derive(Debug)]
pub struct EndpointVolume {
    // Dropped before the apartment
    inner: audio_policy::EndpointVolume,
    _com: ComApartment,
}

impl EndpointVolume {
    pub fn open(device_id: Option<&str>) -> Result<EndpointVolume, CaptureError> {
        let com = com()?;
        let inner =
            audio_policy::EndpointVolume::open(device_id).map_err(|e| match (not_found(e.code().0), device_id) {
                (true, Some(id)) => CaptureError::DeviceNotFound(id.to_owned()),
                (true, None) => CaptureError::NoDevice,
                _ => CaptureError::Activation { hresult: e.code().0 as u32, message: e.message() },
            })?;
        Ok(EndpointVolume { inner, _com: com })
    }

    /// The endpoint this volume belongs to
    pub fn device_id(&self) -> &str {
        self.inner.device_id()
    }

    /// Master volume scalar, 0.0..=1.0
    pub fn volume(&self) -> Result<f32, CaptureError> {
        self.inner.volume().map_err(|e| CaptureError::windows("GetMasterVolumeLevelScalar", e.code().0, e.message()))
    }

    /// Set the master volume scalar (clamped to 0.0..=1.0)
    pub fn set_volume(&self, level: f32) -> Result<(), CaptureError> {
        self.inner
            .set_volume(level)
            .map_err(|e| CaptureError::windows("SetMasterVolumeLevelScalar", e.code().0, e.message()))
    }

    pub fn muted(&self) -> Result<bool, CaptureError> {
        self.inner.muted().map_err(|e| CaptureError::windows("GetMute", e.code().0, e.message()))
    }

    pub fn set_muted(&self, muted: bool) -> Result<(), CaptureError> {
        self.inner.set_muted(muted).map_err(|e| CaptureError::windows("SetMute", e.code().0, e.message()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: EndpointHints = EndpointHints {
        form_factor: Some(1), // Speakers
        container_id: Some(0x1234_5678_9abc_def0_1234_5678_9abc_def0),
    };

    #[test]
    fn an_unknown_output_has_no_capture_side() {
        assert!(matches!(
            mic_capture_active("{0.0.0.00000000}.{not-a-device}", &[]),
            Err(CaptureError::DeviceNotFound(_))
        ));
    }

    #[test]
    fn virtual_by_name() {
        assert!(is_virtual_device("CABLE Input (VB-Audio Virtual Cable)", &REAL));
        assert!(is_virtual_device("VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)", &REAL));
        assert!(is_virtual_device("Stereo Mix (Realtek Audio)", &REAL));
        assert!(is_virtual_device("blackhole 2ch", &REAL));
        assert!(!is_virtual_device("Speakers (Realtek(R) Audio)", &REAL));
        assert!(!is_virtual_device("Headphones (WH-1000XM4)", &REAL));
    }

    #[test]
    fn virtual_by_properties() {
        let unknown_form = EndpointHints { form_factor: Some(8), ..REAL };
        assert!(is_virtual_device("Speakers", &unknown_form));
        let null_container = EndpointHints { container_id: Some(0xffff_ffff_ffff_ffff), ..REAL };
        assert!(is_virtual_device("Speakers", &null_container));
        let zero_container = EndpointHints { container_id: Some(0), ..REAL };
        assert!(is_virtual_device("Speakers", &zero_container));
        // Unreadable properties say nothing
        assert!(!is_virtual_device("Speakers", &EndpointHints::default()));
    }

    #[test]
    fn device_list_is_consistent() {
        let devices = render_devices().unwrap();
        let defaults = devices.iter().filter(|d| d.is_default).count();
        assert!(defaults <= 1);
        if let Some(def) = default_render_device() {
            assert!(devices.iter().any(|d| d.id == def && d.is_default));
            assert!(mix_rate(None).is_some_and(|r| r >= 8_000));
            assert_eq!(mix_rate(Some(&def)), mix_rate(None));
            let vol = EndpointVolume::open(None).unwrap();
            assert_eq!(vol.device_id(), def);
            assert!((0.0..=1.0).contains(&vol.volume().unwrap()));
            vol.muted().unwrap();
        }
        assert_eq!(mix_rate(Some("no such device")), None);
        assert_eq!(mix_format(Some("no such device")), None);
        let err = EndpointVolume::open(Some("no such device")).unwrap_err();
        assert!(matches!(err, CaptureError::DeviceNotFound(_)), "{err}");
    }

    #[test]
    fn stable_ids_tell_the_endpoints_apart() {
        let ids = render_stable_ids();
        let stable: std::collections::HashSet<_> = ids.iter().map(|i| &i.stable_id).collect();
        assert_eq!(stable.len(), ids.len());
        let devices = render_devices().unwrap();
        assert!(ids.iter().all(|i| devices.iter().any(|d| d.id == i.id)));
        // The recording devices, apart from the outputs
        let inputs = capture_stable_ids();
        let both: std::collections::HashSet<_> = ids.iter().chain(&inputs).map(|i| &i.stable_id).collect();
        assert_eq!(both.len(), ids.len() + inputs.len());
        let devices = capture_devices().unwrap();
        assert!(inputs.iter().all(|i| devices.iter().any(|d| d.id == i.id)));
    }

    #[test]
    fn mix_format_matches_mix_rate() {
        // No output device (a CI runner): nothing to compare
        let Some(f) = mix_format(None) else {
            assert_eq!(mix_rate(None), None);
            return;
        };
        assert_eq!(Some(f.rate), mix_rate(None));
        assert!(f.channels >= 1, "{f:?}");
        assert!(matches!(f.bits, 8 | 16 | 20 | 24 | 32 | 64), "{f:?}");
        if let Some(def) = default_render_device() {
            assert_eq!(mix_format(Some(&def)), Some(f));
        }
    }

    #[test]
    fn valid_bits_falls_back_to_the_container() {
        assert_eq!(valid_bits(24, 32), 24);
        assert_eq!(valid_bits(0, 16), 16);
        assert_eq!(valid_bits(32, 24), 24);
    }

    #[test]
    fn set_default_rejects_empty_id() {
        // Only the argument check runs: tests never change the default device
        assert!(matches!(set_default_render_device(""), Err(CaptureError::DeviceNotFound(_))));
        assert!(matches!(set_default_communications_device(""), Err(CaptureError::DeviceNotFound(_))));
    }
}
