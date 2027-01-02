//! Audio COM pieces that the `wasapi` crate does not cover:
//!
//! - [`set_default_endpoint`]: switch the Windows default output device
//!   through the undocumented IPolicyConfig interface (virtual device mode
//!   with "switch the default device automatically", as v1's
//!   audio_device_enum.cpp does).
//! - [`set_default_capture_endpoint`]: the same for the default input
//!   device, one [`EndpointRole`] at a time (the headset microphone's cable
//!   while connected).
//! - [`EndpointVolume`]: master volume and mute of a render endpoint
//!   (IAudioEndpointVolume), the primitives of volume sync.
//! - [`session_process_ids`]: the processes that have an audio session, for
//!   the Application capture app picker (IAudioSessionControl2).
//! - [`output_sessions`], [`set_output_sessions`]: the sessions on the default
//!   output device, with their volume and mute (the app volume mixer).
//! - [`endpoint_stable_id`]: the ID of an endpoint that a driver update does
//!   not change.
//! - [`capture_sessions_active`]: whether an app records from the capture
//!   side of a render endpoint (headset mode's Auto: a virtual cable's
//!   "CABLE Output" for its "CABLE Input").
//! - [`ComApartment`]: per-thread COM initialisation (MTA).

use core::ffi::c_void;
use core::marker::PhantomData;

use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_Device_ContainerId, PKEY_Device_FriendlyName, PKEY_DeviceInterface_FriendlyName,
};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IAudioSessionControl2,
    IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, WAVEFORMATEX,
    eCapture, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::Media::Audio::{PKEY_AudioEndpoint_FormFactor, PKEY_AudioEngine_DeviceFormat};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToGUID, PropVariantToStringAlloc, PropVariantToUInt32,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::Win32::System::Variant::VT_BLOB;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR};

// ---------------------------------------------------------------------------
// COM apartment
// ---------------------------------------------------------------------------

/// COM initialised on the calling thread for as long as this lives.
///
/// Joins the multithreaded apartment. A thread that already chose a
/// single-threaded apartment (a UI thread) keeps it: COM is usable there
/// too, and changing it is not ours to do, so nothing is undone on drop.
/// `!Send`: CoUninitialize must run on the thread that initialised.
#[derive(Debug)]
pub struct ComApartment {
    uninit: bool,
    _not_send: PhantomData<*const ()>,
}

impl ComApartment {
    pub fn init_mta() -> windows::core::Result<ComApartment> {
        // SAFETY: plain call with no reserved pointer; balanced by
        // CoUninitialize in Drop on the same thread when it succeeded.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            return Ok(ComApartment { uninit: false, _not_send: PhantomData });
        }
        // S_OK and S_FALSE (already initialised) both need a CoUninitialize
        hr.ok()?;
        Ok(ComApartment { uninit: true, _not_send: PhantomData })
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: balances the successful CoInitializeEx of init_mta on
            // this same thread (the type is !Send).
            unsafe { CoUninitialize() };
        }
    }
}

// ---------------------------------------------------------------------------
// IPolicyConfig
// ---------------------------------------------------------------------------

/// CPolicyConfigClient (Windows 7 and later)
const CLSID_CPOLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
/// IPolicyConfig. The Vista variant (IPolicyConfigVista) has no
/// ResetDeviceFormat, so its vtable does not match this one; never use it.
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

/// IPolicyConfig's vtable, in declaration order (v1's MIDL_INTERFACE). Only
/// SetDefaultEndpoint is called, but every slot before it must be in place
/// for its offset to be right. Parameter types follow v1; the opaque ones
/// (DeviceShareMode, PROPERTYKEY references) are pointers either way.
#[repr(C)]
#[allow(non_snake_case, dead_code)]
struct IPolicyConfigVtbl {
    base: IUnknown_Vtbl,
    GetMixFormat: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut *mut WAVEFORMATEX) -> HRESULT,
    GetDeviceFormat: unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *mut *mut WAVEFORMATEX) -> HRESULT,
    ResetDeviceFormat: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    SetDeviceFormat: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut WAVEFORMATEX, *mut WAVEFORMATEX) -> HRESULT,
    GetProcessingPeriod: unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *mut i64, *mut i64) -> HRESULT,
    SetProcessingPeriod: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut i64) -> HRESULT,
    GetShareMode: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT,
    SetShareMode: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT,
    GetPropertyValue: unsafe extern "system" fn(
        *mut c_void,
        PCWSTR,
        BOOL,
        *const c_void, // const PROPERTYKEY &
        *mut PROPVARIANT,
    ) -> HRESULT,
    SetPropertyValue: unsafe extern "system" fn(
        *mut c_void,
        PCWSTR,
        BOOL,
        *const c_void, // const PROPERTYKEY &
        *const PROPVARIANT,
    ) -> HRESULT,
    SetDefaultEndpoint: unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT,
    SetEndpointVisibility: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
}

/// A CPolicyConfigClient object, queried for IPolicyConfig
struct PolicyConfig {
    /// The IPolicyConfig pointer, held (and released) as an IUnknown
    policy: IUnknown,
}

impl PolicyConfig {
    /// COM must be initialised on the calling thread
    fn new() -> windows::core::Result<PolicyConfig> {
        // SAFETY: creating an in-process COM object; COM is initialised (the
        // caller's contract), and the IUnknown is released on drop.
        let unknown: IUnknown = unsafe { CoCreateInstance(&CLSID_CPOLICY_CONFIG_CLIENT, None, CLSCTX_ALL)? };
        let mut raw: *mut c_void = core::ptr::null_mut();
        // SAFETY: valid IID and out pointer; on success `raw` holds one
        // reference to an IPolicyConfig, which `policy` takes over.
        unsafe { unknown.query(&IID_IPOLICY_CONFIG, &mut raw) }.ok()?;
        // SAFETY: `raw` is a non-null interface pointer we own (the
        // QueryInterface succeeded); an IPolicyConfig is an IUnknown.
        let policy = unsafe { IUnknown::from_raw(raw) };
        Ok(PolicyConfig { policy })
    }

    fn set_default_endpoint(&self, device_id: &[u16], role: ERole) -> HRESULT {
        debug_assert_eq!(device_id.last(), Some(&0));
        let this = self.policy.as_raw();
        // SAFETY: a COM object's first field is its vtable pointer, and this
        // pointer came from QueryInterface(IID_IPolicyConfig), so the vtable
        // has IPolicyConfigVtbl's layout.
        let vtbl = unsafe { &**(this as *const *const IPolicyConfigVtbl) };
        // SAFETY: `this` is live while `self` is, and `device_id` is a
        // NUL-terminated device ID that outlives the call.
        unsafe { (vtbl.SetDefaultEndpoint)(this, PCWSTR(device_id.as_ptr()), role) }
    }
}

/// Make `device_id` the default output device for the Console and
/// Multimedia roles, as v1 does (Communications is left alone, so calls keep
/// their own device: [`set_default_communications_endpoint`]). COM must be
/// initialised on the calling thread.
///
/// This changes a system-wide user setting.
pub fn set_default_endpoint(device_id: &str) -> windows::core::Result<()> {
    if device_id.is_empty() {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    let policy =
        PolicyConfig::new().inspect_err(|e| tracing::debug!("audio_policy: IPolicyConfig unavailable: {e}"))?;
    if tracing::enabled!(tracing::Level::DEBUG) {
        match enumerator().and_then(|en| render_device(&en, None)).and_then(|d| endpoint_id(&d)) {
            Ok(previous) => {
                tracing::debug!("audio_policy: setting the default output, already so: {}", previous == device_id)
            }
            Err(e) => tracing::debug!("audio_policy: setting the default output (none before: {e})"),
        }
    }
    let wid: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
    let hr_console = policy.set_default_endpoint(&wid, eConsole);
    let hr_multimedia = policy.set_default_endpoint(&wid, eMultimedia);
    tracing::debug!(
        "audio_policy: SetDefaultEndpoint eConsole 0x{:08x}, eMultimedia 0x{:08x}",
        hr_console.0 as u32,
        hr_multimedia.0 as u32
    );
    if hr_console.is_err() || hr_multimedia.is_err() {
        tracing::warn!(
            "SetDefaultEndpoint failed: eConsole=0x{:08x}, eMultimedia=0x{:08x}",
            hr_console.0 as u32,
            hr_multimedia.0 as u32
        );
    }
    hr_console.ok()?;
    hr_multimedia.ok()
}

/// A role Windows keeps a default device for
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndpointRole {
    Console,
    Multimedia,
    /// What call apps (Teams, Discord, ...) use by default
    Communications,
}

impl EndpointRole {
    pub const ALL: [EndpointRole; 3] = [EndpointRole::Console, EndpointRole::Multimedia, EndpointRole::Communications];

    fn erole(self) -> ERole {
        match self {
            EndpointRole::Console => eConsole,
            EndpointRole::Multimedia => eMultimedia,
            EndpointRole::Communications => eCommunications,
        }
    }
}

/// Make the render endpoint `device_id` the output device calls use by
/// default (the Communications role). COM must be initialised on the calling
/// thread.
///
/// This changes a system-wide user setting.
pub fn set_default_communications_endpoint(device_id: &str) -> windows::core::Result<()> {
    set_default_for_role(device_id, eCommunications)
        .inspect(|()| tracing::debug!("audio_policy: default output for calls set"))
}

/// The render endpoint calls use by default (the Communications role); None
/// when Windows has none. COM must be initialised on the calling thread.
pub fn default_communications_endpoint() -> windows::core::Result<Option<String>> {
    default_endpoint(eRender, eCommunications)
}

/// Make the capture endpoint `device_id` the default input device for
/// `role`. COM must be initialised on the calling thread.
///
/// This changes a system-wide user setting.
pub fn set_default_capture_endpoint(device_id: &str, role: EndpointRole) -> windows::core::Result<()> {
    set_default_for_role(device_id, role.erole())
        .inspect(|()| tracing::debug!("audio_policy: default input ({role:?}) set"))
}

/// Whether the endpoint renders or captures is the device's own: Windows has
/// one default for each role and direction
fn set_default_for_role(device_id: &str, role: ERole) -> windows::core::Result<()> {
    if device_id.is_empty() {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    let policy =
        PolicyConfig::new().inspect_err(|e| tracing::debug!("audio_policy: IPolicyConfig unavailable: {e}"))?;
    let wid: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
    policy.set_default_endpoint(&wid, role).ok()
}

/// The default capture endpoint for `role`; None when Windows has none.
/// COM must be initialised on the calling thread.
pub fn default_capture_endpoint(role: EndpointRole) -> windows::core::Result<Option<String>> {
    default_endpoint(eCapture, role.erole())
}

fn default_endpoint(flow: EDataFlow, role: ERole) -> windows::core::Result<Option<String>> {
    let enumerator = enumerator()?;
    // SAFETY: plain call on a live enumerator.
    match unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) } {
        Ok(device) => endpoint_id(&device).map(Some),
        // E_NOTFOUND: no endpoint of this direction at all
        Err(e) if e.code().0 as u32 == 0x8007_0490 => Ok(None),
        Err(e) => Err(e),
    }
}

/// The capture endpoint paired with the render endpoint `render_device_id`
/// ("CABLE Output" for "CABLE Input"; same container, else same adapter
/// name): the first one, None when none is. COM must be initialised on the
/// calling thread.
pub fn paired_capture_endpoint(render_device_id: &str) -> windows::core::Result<Option<String>> {
    let Some(captures) = paired_captures(render_device_id)? else { return Ok(None) };
    Ok(captures.iter().find_map(|d| endpoint_id(d).ok()))
}

// ---------------------------------------------------------------------------
// Device helpers
// ---------------------------------------------------------------------------

fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    // SAFETY: creating an in-process COM object; COM is initialised (the
    // callers' contract).
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// A render endpoint by ID, or the default one (Console role) for None
fn render_device(enumerator: &IMMDeviceEnumerator, device_id: Option<&str>) -> windows::core::Result<IMMDevice> {
    match device_id {
        Some(id) => {
            let wid: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
            // SAFETY: `wid` is NUL-terminated and outlives the call.
            unsafe { enumerator.GetDevice(PCWSTR(wid.as_ptr())) }
        }
        // SAFETY: plain call on a live enumerator.
        None => unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) },
    }
}

fn endpoint_id(device: &IMMDevice) -> windows::core::Result<String> {
    // SAFETY: plain call on a live device; the returned string is ours.
    let pwstr = unsafe { device.GetId()? };
    // SAFETY: GetId returned a valid NUL-terminated string.
    let id = unsafe { pwstr.to_string() };
    // SAFETY: the string was allocated by COM for us and is freed once.
    unsafe { CoTaskMemFree(Some(pwstr.0 as *const c_void)) };
    id.map_err(|_| windows::Win32::Foundation::E_UNEXPECTED.into())
}

// ---------------------------------------------------------------------------
// Endpoint volume
// ---------------------------------------------------------------------------

/// Master volume and mute of one render endpoint (IAudioEndpointVolume).
///
/// Bound to the device it was opened on: with `None`, the device that was
/// the default when it was opened. To follow the default device, compare
/// [`EndpointVolume::device_id`] with the current default and reopen.
/// `!Send`: use it on the thread that opened it, with COM initialised
/// there for its lifetime.
#[derive(Debug)]
pub struct EndpointVolume {
    volume: IAudioEndpointVolume,
    id: String,
}

impl EndpointVolume {
    pub fn open(device_id: Option<&str>) -> windows::core::Result<EndpointVolume> {
        let enumerator = enumerator()?;
        let device = render_device(&enumerator, device_id)?;
        let id = endpoint_id(&device)?;
        // SAFETY: activating a documented endpoint service on a live device.
        let volume: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None)? };
        tracing::trace!(
            "audio_policy: endpoint volume opened ({} output)",
            if device_id.is_some() { "chosen" } else { "default" }
        );
        Ok(EndpointVolume { volume, id })
    }

    /// The endpoint ID this volume belongs to
    pub fn device_id(&self) -> &str {
        &self.id
    }

    /// Master volume as the scalar the Windows slider shows, 0.0..=1.0
    pub fn volume(&self) -> windows::core::Result<f32> {
        // SAFETY: plain call on a live interface.
        unsafe { self.volume.GetMasterVolumeLevelScalar() }
    }

    /// Set the master volume scalar (clamped to 0.0..=1.0). No event
    /// context, as in v1: listeners see an ordinary volume change.
    pub fn set_volume(&self, level: f32) -> windows::core::Result<()> {
        let level = if level.is_nan() { 0.0 } else { level.clamp(0.0, 1.0) };
        tracing::trace!("audio_policy: volume set to {level:.3}");
        // SAFETY: plain call; a null event context GUID is allowed.
        unsafe { self.volume.SetMasterVolumeLevelScalar(level, core::ptr::null()) }
    }

    pub fn muted(&self) -> windows::core::Result<bool> {
        // SAFETY: plain call on a live interface.
        Ok(unsafe { self.volume.GetMute()? }.as_bool())
    }

    pub fn set_muted(&self, muted: bool) -> windows::core::Result<()> {
        tracing::trace!("audio_policy: mute set to {muted}");
        // SAFETY: plain call; a null event context GUID is allowed.
        unsafe { self.volume.SetMute(muted, core::ptr::null()) }
    }
}

// ---------------------------------------------------------------------------
// Endpoint properties
// ---------------------------------------------------------------------------

/// Endpoint properties that hint at a virtual device (v1's
/// is_virtual_device heuristic reads these after the name patterns)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EndpointHints {
    /// PKEY_AudioEndpoint_FormFactor (EndpointFormFactor; 8 = Unknown)
    pub form_factor: Option<u32>,
    /// PKEY_Device_ContainerId as a u128 (GUID::to_u128)
    pub container_id: Option<u128>,
}

/// Read the [`EndpointHints`] of a render or capture endpoint. COM must be
/// initialised on the calling thread.
pub fn endpoint_hints(device_id: &str) -> windows::core::Result<EndpointHints> {
    let enumerator = enumerator()?;
    let device = render_device(&enumerator, Some(device_id))?;
    // SAFETY: plain call on a live device.
    let store = unsafe { device.OpenPropertyStore(STGM_READ)? };
    let read = |key: &PROPERTYKEY| -> Option<PROPVARIANT> {
        // SAFETY: `key` is a valid PROPERTYKEY; the value is ours to clear.
        unsafe { store.GetValue(key) }.ok()
    };
    let mut hints = EndpointHints::default();
    if let Some(mut v) = read(&PKEY_AudioEndpoint_FormFactor) {
        // SAFETY: `v` is an initialised PROPVARIANT; VT_EMPTY (property not
        // set) makes the conversion fail, which reads as "unknown".
        hints.form_factor = unsafe { PropVariantToUInt32(&v) }.ok();
        // SAFETY: clears the value GetValue gave us, once.
        let _ = unsafe { PropVariantClear(&mut v) };
    }
    if let Some(mut v) = read(&PKEY_Device_ContainerId) {
        // SAFETY: as above, for a VT_CLSID value.
        hints.container_id = unsafe { PropVariantToGUID(&v) }.ok().map(|g| g.to_u128());
        // SAFETY: clears the value GetValue gave us, once.
        let _ = unsafe { PropVariantClear(&mut v) };
    }
    tracing::trace!(
        "audio_policy: hints: form factor {:?}, container known {}",
        hints.form_factor,
        hints.container_id.is_some()
    );
    Ok(hints)
}

/// PKEY_AudioEndpoint_StableId, which the windows crate does not have yet:
/// one more property of PKEY_AudioEndpoint_FormFactor's set
const PKEY_AUDIO_ENDPOINT_STABLE_ID: PROPERTYKEY = PROPERTYKEY { fmtid: PKEY_AudioEndpoint_FormFactor.fmtid, pid: 12 };

/// The stable ID of the endpoint `device_id` (render or capture): Windows gives an
/// endpoint a new ID at every driver update, but keeps this one. None before
/// Windows 11 24H2, and for an endpoint without one. Windows makes it when
/// asked: the registry copy of the properties does not have it. COM must be
/// initialised on the calling thread.
pub fn endpoint_stable_id(device_id: &str) -> windows::core::Result<Option<String>> {
    let device = render_device(&enumerator()?, Some(device_id))?;
    // SAFETY: plain call on a live device.
    let store = unsafe { device.OpenPropertyStore(STGM_READ)? };
    Ok(string_property(&store, &PKEY_AUDIO_ENDPOINT_STABLE_ID))
}

// ---------------------------------------------------------------------------
// Audio sessions
// ---------------------------------------------------------------------------

/// A session on the default output device
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputSession {
    pub process_id: u32,
    pub system_sounds: bool,
    /// 0.0-1.0
    pub volume: f32,
    pub muted: bool,
}

/// The sessions on the default output device, without expired ones. COM must
/// be initialised on the calling thread.
fn default_output_sessions() -> windows::core::Result<Vec<(OutputSession, ISimpleAudioVolume)>> {
    let enumerator = enumerator()?;
    // SAFETY: plain call on a live enumerator.
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole)? };
    // SAFETY: activating a documented endpoint service on a live device.
    let manager = unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)? };
    // SAFETY: plain call on a live session manager.
    let sessions = unsafe { manager.GetSessionEnumerator()? };
    // SAFETY: plain call on a live session enumerator.
    let n = unsafe { sessions.GetCount()? };
    let mut out = Vec::new();
    for s in 0..n {
        // SAFETY: `s` is within the enumerator's count.
        let Ok(control) = (unsafe { sessions.GetSession(s) }) else {
            continue;
        };
        // SAFETY: plain call on a live session control.
        if unsafe { control.GetState() }.is_ok_and(|state| state == AudioSessionStateExpired) {
            continue;
        }
        let (Ok(control2), Ok(simple)) =
            (control.cast::<IAudioSessionControl2>(), control.cast::<ISimpleAudioVolume>())
        else {
            continue;
        };
        // SAFETY: plain calls on live session interfaces.
        let session = unsafe {
            OutputSession {
                process_id: control2.GetProcessId().unwrap_or(0),
                system_sounds: control2.IsSystemSoundsSession() == S_OK,
                volume: simple.GetMasterVolume().unwrap_or(1.0),
                muted: simple.GetMute().is_ok_and(|m| m.as_bool()),
            }
        };
        out.push((session, simple));
    }
    Ok(out)
}

/// The sessions on the default output device. COM must be initialised on the
/// calling thread.
pub fn output_sessions() -> windows::core::Result<Vec<OutputSession>> {
    Ok(default_output_sessions()?.into_iter().map(|(s, _)| s).collect())
}

/// Sets the volume (0.0-1.0) and / or the mute of the sessions `which` picks;
/// returns how many. COM must be initialised on the calling thread.
pub fn set_output_sessions(
    which: impl Fn(&OutputSession) -> bool,
    volume: Option<f32>,
    muted: Option<bool>,
) -> windows::core::Result<usize> {
    let mut count = 0;
    for (session, simple) in default_output_sessions()? {
        if !which(&session) {
            continue;
        }
        if let Some(v) = volume {
            // SAFETY: plain call on a live interface; no event context.
            unsafe { simple.SetMasterVolume(v, core::ptr::null())? };
        }
        if let Some(m) = muted {
            // SAFETY: plain call on a live interface; no event context.
            unsafe { simple.SetMute(m, core::ptr::null())? };
        }
        count += 1;
    }
    Ok(count)
}

/// Process IDs of the app audio sessions on all active output devices, in
/// enumeration order, with duplicates (one per session). Leaves out the
/// system sounds session. COM must be initialised on the calling thread.
pub fn session_process_ids() -> windows::core::Result<Vec<u32>> {
    let enumerator = enumerator()?;
    // SAFETY: plain call on a live enumerator.
    let devices = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)? };
    // SAFETY: plain call on a live collection.
    let count = unsafe { devices.GetCount()? };
    let mut pids = Vec::new();
    for i in 0..count {
        // SAFETY: `i` is within the collection's count.
        let Ok(device) = (unsafe { devices.Item(i) }) else {
            continue;
        };
        // SAFETY: activating a documented endpoint service on a live device.
        let Ok(manager) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else {
            continue;
        };
        // SAFETY: plain call on a live session manager.
        let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else {
            continue;
        };
        // SAFETY: plain call on a live session enumerator.
        let n = unsafe { sessions.GetCount() }.unwrap_or(0);
        for s in 0..n {
            // SAFETY: `s` is within the enumerator's count.
            let Ok(control) = (unsafe { sessions.GetSession(s) }) else {
                continue;
            };
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            // S_OK = the system sounds session, not an app
            // SAFETY: plain call on a live session control.
            if unsafe { control2.IsSystemSoundsSession() } == S_OK {
                continue;
            }
            // A session shared by several processes returns
            // AUDCLNT_S_NO_SINGLE_PROCESS, a success code, with one of them
            // SAFETY: plain call on a live session control.
            if let Ok(pid) = unsafe { control2.GetProcessId() }
                && pid != 0
            {
                pids.push(pid);
            }
        }
    }
    tracing::trace!("audio_policy: {count} output device(s), app sessions of {pids:?}");
    Ok(pids)
}

// ---------------------------------------------------------------------------
// Recording from a render endpoint's capture side
// ---------------------------------------------------------------------------

/// What pairs a render endpoint with capture endpoints
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Pairing {
    /// PKEY_Device_ContainerId; None for the null / all-zero container
    /// (internal and software devices share it, so it pairs nothing)
    container: Option<u128>,
    /// PKEY_DeviceInterface_FriendlyName: the adapter's name ("VB-Audio
    /// Virtual Cable" for both "CABLE Input" and "CABLE Output")
    adapter: Option<String>,
}

/// The null container {00000000-0000-0000-ffff-ffffffffffff}
const NULL_CONTAINER: u128 = 0x0000_0000_0000_0000_ffff_ffff_ffff_ffff;

/// The capture endpoints (indices into `captures`) paired with `render`:
/// those in the render endpoint's container; when none is, those of the
/// same adapter
fn paired(render: &Pairing, captures: &[Pairing]) -> Vec<usize> {
    let which = |f: &dyn Fn(&Pairing) -> bool| -> Vec<usize> {
        captures.iter().enumerate().filter(|(_, c)| f(c)).map(|(i, _)| i).collect()
    };
    let same_container = match render.container {
        Some(id) => which(&|c| c.container == Some(id)),
        None => Vec::new(),
    };
    if !same_container.is_empty() {
        return same_container;
    }
    match render.adapter.as_deref() {
        Some(name) => which(&|c| c.adapter.as_deref() == Some(name)),
        None => Vec::new(),
    }
}

fn pairing(device: &IMMDevice) -> Pairing {
    // SAFETY: plain call on a live device.
    let Ok(store) = (unsafe { device.OpenPropertyStore(STGM_READ) }) else {
        return Pairing::default();
    };
    let read = |key: &PROPERTYKEY| -> Option<PROPVARIANT> {
        // SAFETY: `key` is a valid PROPERTYKEY; the value is ours to clear.
        unsafe { store.GetValue(key) }.ok()
    };
    let mut out = Pairing::default();
    if let Some(mut v) = read(&PKEY_Device_ContainerId) {
        // SAFETY: an initialised PROPVARIANT (VT_CLSID; VT_EMPTY fails).
        out.container =
            unsafe { PropVariantToGUID(&v) }.ok().map(|g| g.to_u128()).filter(|&id| id != 0 && id != NULL_CONTAINER);
        // SAFETY: clears the value GetValue gave us, once.
        let _ = unsafe { PropVariantClear(&mut v) };
    }
    out.adapter = string_property(&store, &PKEY_DeviceInterface_FriendlyName);
    out
}

/// A string property of an endpoint's store (None when missing or blank)
fn string_property(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: `key` is a valid PROPERTYKEY; the value is ours to clear.
    let mut v = unsafe { store.GetValue(key) }.ok()?;
    let mut out = None;
    // SAFETY: an initialised PROPVARIANT (VT_LPWSTR; VT_EMPTY fails).
    if let Ok(pwstr) = unsafe { PropVariantToStringAlloc(&v) } {
        // SAFETY: a valid NUL-terminated string from COM.
        out = unsafe { pwstr.to_string() }.ok().filter(|s| !s.trim().is_empty());
        // SAFETY: allocated by COM for us, freed once.
        unsafe { CoTaskMemFree(Some(pwstr.0 as *const c_void)) };
    }
    // SAFETY: clears the value GetValue gave us, once.
    let _ = unsafe { PropVariantClear(&mut v) };
    out
}

/// The sample rate of the format Windows runs an endpoint in
/// (PKEY_AudioEngine_DeviceFormat, the Sound settings' "Default Format": a
/// VT_BLOB holding a WAVEFORMATEX or WAVEFORMATEXTENSIBLE)
fn format_rate(store: &IPropertyStore) -> Option<u32> {
    // SAFETY: a valid PROPERTYKEY; the value is ours to clear.
    let mut v = unsafe { store.GetValue(&PKEY_AudioEngine_DeviceFormat) }.ok()?;
    // SAFETY: the union is read as a blob only when its type says it is one;
    // the blob's bytes are read within its size, before the value is cleared.
    let rate = unsafe {
        let inner = &v.Anonymous.Anonymous;
        let blob = inner.Anonymous.blob;
        (inner.vt == VT_BLOB && !blob.pBlobData.is_null() && blob.cbSize as usize >= size_of::<WAVEFORMATEX>())
            .then(|| blob.pBlobData.cast::<WAVEFORMATEX>().read_unaligned().nSamplesPerSec)
    };
    // SAFETY: clears the value GetValue gave us, once.
    let _ = unsafe { PropVariantClear(&mut v) };
    rate.filter(|&r| r > 0)
}

/// A render endpoint's recording side: its friendly name, the sample rate
/// Windows runs it at and whether it is Windows' default input
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureSide {
    pub name: Option<String>,
    pub rate: Option<u32>,
    /// Windows' default input (Console role)
    pub is_default: bool,
}

/// The recording side of each render endpoint in `render_ids`: the capture
/// endpoint paired with it ("CABLE Output (VB-Audio Virtual Cable)" for
/// "CABLE Input"; same container, else same adapter name), None where none
/// is. What apps pick as the microphone when the headset microphone is
/// rendered to that endpoint.
pub fn paired_capture_sides(render_ids: &[String]) -> windows::core::Result<Vec<Option<CaptureSide>>> {
    let enumerator = enumerator()?;
    // SAFETY: plain call on a live enumerator.
    let devices = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)? };
    // SAFETY: plain call on a live collection.
    let count = unsafe { devices.GetCount()? };
    let default = default_capture_endpoint(EndpointRole::Console).ok().flatten();
    let mut captures = Vec::new();
    for i in 0..count {
        // SAFETY: `i` is within the collection's count.
        let Ok(device) = (unsafe { devices.Item(i) }) else { continue };
        // SAFETY: plain call on a live device.
        let store = unsafe { device.OpenPropertyStore(STGM_READ) }.ok();
        let side = CaptureSide {
            name: store.as_ref().and_then(|s| string_property(s, &PKEY_Device_FriendlyName)),
            rate: store.as_ref().and_then(format_rate),
            is_default: default.is_some() && endpoint_id(&device).ok() == default,
        };
        captures.push((pairing(&device), side));
    }
    let keys: Vec<Pairing> = captures.iter().map(|(p, _)| p.clone()).collect();
    Ok(render_ids
        .iter()
        .map(|id| {
            let render = pairing(&render_device(&enumerator, Some(id)).ok()?);
            // Several (one adapter with more cables): the first named one
            paired(&render, &keys).into_iter().map(|i| &captures[i].1).find(|c| c.name.is_some()).cloned()
        })
        .collect())
}

/// Whether a session on `device` records (AudioSessionStateActive), this
/// process's own and the ignored applications' left out
fn recording(device: &IMMDevice, ignore: &[String]) -> windows::core::Result<bool> {
    Ok(!recording_pids(device, true, ignore)?.is_empty())
}

/// The processes of the sessions on `device` that record by an application
/// (this process's, Windows' own and the ignored ones left out, see
/// [`session_counts`]); `first`: stop at the first one
fn recording_pids(device: &IMMDevice, first: bool, ignore: &[String]) -> windows::core::Result<Vec<u32>> {
    // SAFETY: activating a documented endpoint service on a live device.
    let manager = unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)? };
    session_pids(&manager, first, ignore)
}

/// [`recording_pids`] of a session manager: the recording applications'
/// processes, Windows' own and the ignored ones left out
fn session_pids(manager: &IAudioSessionManager2, first: bool, ignore: &[String]) -> windows::core::Result<Vec<u32>> {
    let own = std::process::id();
    let system_root = std::env::var("SystemRoot").unwrap_or_default();
    let mut out = Vec::new();
    // SAFETY: plain call on a live session manager.
    let sessions = unsafe { manager.GetSessionEnumerator()? };
    // SAFETY: plain call on a live session enumerator.
    let n = unsafe { sessions.GetCount()? };
    for s in 0..n {
        // SAFETY: `s` is within the enumerator's count.
        let Ok(control) = (unsafe { sessions.GetSession(s) }) else {
            continue;
        };
        // SAFETY: plain call on a live session control.
        if !unsafe { control.GetState() }.is_ok_and(|state| state == AudioSessionStateActive) {
            continue;
        }
        // A session of several processes answers with one of them
        let pid = control
            .cast::<IAudioSessionControl2>()
            .ok()
            // SAFETY: plain call on a live session control.
            .and_then(|c| unsafe { c.GetProcessId() }.ok());
        let pid = pid.unwrap_or(0);
        if pid == own || pid == 0 {
            continue;
        }
        let image = crate::process::image_path(pid);
        if !session_counts(pid, own, image.as_deref(), &system_root, ignore) {
            continue;
        }
        out.push(pid);
        if first {
            break;
        }
    }
    Ok(out)
}

/// Whether a recording session owned by `pid` counts as an application
/// recording (Auto's voice link): not this process's own, not Windows' —
/// a session with no process (`pid` 0), or one running from the Windows
/// directory `system_root` ("Listen to this device" through the audio
/// service, the Sound settings' input meter, the shell's own streams) —
/// and not one of the applications the user ignores in Auto (`ignore`,
/// executable file names). A process whose image cannot be read counts:
/// a user application may be out of reach, while the Windows processes
/// that record are readable.
fn session_counts(pid: u32, own: u32, image: Option<&str>, system_root: &str, ignore: &[String]) -> bool {
    if pid == 0 || pid == own {
        return false;
    }
    match image {
        Some(image) => !windows_owned_image(image, system_root) && !image_ignored(image, ignore),
        None => true,
    }
}

/// The executable file name of a path (the part after the last separator)
fn exe_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Whether the application at `image` (a full path) is one of the ignored
/// executable file names (compared without case; an entry may itself be
/// a path, only its file name counts)
fn image_ignored(image: &str, ignore: &[String]) -> bool {
    let exe = exe_name(image);
    ignore.iter().any(|i| exe_name(i.trim()).eq_ignore_ascii_case(exe))
}

/// Whether `image` is a file under the Windows directory `system_root`
/// (compared without case; an empty root matches nothing)
fn windows_owned_image(image: &str, system_root: &str) -> bool {
    let root = system_root.trim_end_matches(['\\', '/']);
    if root.is_empty() {
        return false;
    }
    let Some(prefix) = image.get(..root.len()) else { return false };
    prefix.eq_ignore_ascii_case(root) && image.as_bytes().get(root.len()).is_some_and(|&b| b == b'\\' || b == b'/')
}

/// Whether an application records from the capture endpoints paired with
/// the render endpoint `render_device_id` (a virtual cable's "CABLE Output"
/// for its "CABLE Input"): an audio session on one of them in the Active
/// state, this process's, Windows' own and the ignored applications'
/// (`ignore`, executable file names) sessions left out.
///
/// Paired: the active capture endpoints in the render endpoint's container
/// (PKEY_Device_ContainerId; the null container of internal and software
/// devices pairs nothing), else those of the same adapter
/// (PKEY_DeviceInterface_FriendlyName). `Ok(None)`: no capture endpoint is
/// paired with it. An error: the render endpoint or the capture endpoints
/// cannot be read. COM must be initialised on the calling thread.
pub fn capture_sessions_active(render_device_id: &str, ignore: &[String]) -> windows::core::Result<Option<bool>> {
    let Some(captures) = paired_captures(render_device_id)? else { return Ok(None) };
    for (i, device) in captures.iter().enumerate() {
        // A capture endpoint whose sessions cannot be read counts as idle
        match recording(device, ignore) {
            Ok(true) => return Ok(Some(true)),
            Ok(false) => {}
            Err(e) => tracing::trace!("audio_policy: sessions of paired capture endpoint {i}: {e}"),
        }
    }
    Ok(Some(false))
}

/// [`capture_sessions_active`] for polling often: the capture endpoints
/// paired with a render endpoint and their session managers are looked up
/// once, each [`CaptureSessions::active`] only lists their sessions (well
/// under a millisecond instead of an endpoint enumeration). COM must be
/// initialised on the thread that opens and uses it.
pub struct CaptureSessions {
    managers: Vec<IAudioSessionManager2>,
    /// Applications that never count as recording (Auto's ignore list:
    /// executable file names)
    ignore: Vec<String>,
}

impl CaptureSessions {
    /// None when `render_device_id` has no paired capture endpoint
    pub fn open(render_device_id: &str) -> windows::core::Result<Option<CaptureSessions>> {
        let Some(captures) = paired_captures(render_device_id)? else { return Ok(None) };
        let managers = captures
            .iter()
            // SAFETY: activating a documented endpoint service on a live device.
            .filter_map(|d| unsafe { d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }.ok())
            .collect();
        Ok(Some(CaptureSessions { managers, ignore: Vec::new() }))
    }

    /// Applications whose recording does not count (Auto's ignore list)
    pub fn set_ignore(&mut self, ignore: &[String]) {
        self.ignore = ignore.to_vec();
    }

    /// Whether an application records from them now (this process's,
    /// Windows' own and the ignored applications' sessions left out)
    pub fn active(&self) -> bool {
        self.managers.iter().any(|m| session_pids(m, true, &self.ignore).is_ok_and(|pids| !pids.is_empty()))
    }
}

/// Who records from the capture endpoints paired with `render_device_id`
/// ([`capture_sessions_active`]): each recording application's process
/// (Windows' own sessions left out, see [`session_counts`]) with the capture
/// endpoint's friendly name. COM must be initialised on the calling thread.
pub fn capture_session_recorders(render_device_id: &str) -> windows::core::Result<Vec<(u32, String)>> {
    let mut out = Vec::new();
    for device in paired_captures(render_device_id)?.unwrap_or_default() {
        // Not filtered by any ignore list: this names who records, for
        // the log; Auto deciding is told apart by capture_sessions_active
        let Ok(pids) = recording_pids(&device, false, &[]) else { continue };
        // SAFETY: plain call on a live device.
        let name = unsafe { device.OpenPropertyStore(STGM_READ) }
            .ok()
            .and_then(|store| string_property(&store, &PKEY_Device_FriendlyName))
            .unwrap_or_default();
        out.extend(pids.into_iter().map(|pid| (pid, name.clone())));
    }
    Ok(out)
}

/// The active capture endpoints paired with `render_device_id` (same
/// container, else same adapter); None when none is
fn paired_captures(render_device_id: &str) -> windows::core::Result<Option<Vec<IMMDevice>>> {
    let enumerator = enumerator()?;
    let render = pairing(&render_device(&enumerator, Some(render_device_id))?);
    // SAFETY: plain call on a live enumerator.
    let devices = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)? };
    // SAFETY: plain call on a live collection.
    let count = unsafe { devices.GetCount()? };
    let mut captures = Vec::new();
    for i in 0..count {
        // SAFETY: `i` is within the collection's count.
        if let Ok(device) = unsafe { devices.Item(i) } {
            captures.push((pairing(&device), device));
        }
    }
    let keys: Vec<Pairing> = captures.iter().map(|(p, _)| p.clone()).collect();
    let paired = paired(&render, &keys);
    if paired.is_empty() {
        tracing::trace!("audio_policy: no capture endpoint paired with the output");
        return Ok(None);
    }
    Ok(Some(paired.into_iter().map(|i| captures[i].1.clone()).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_applications_count_as_recording_sessions() {
        let root = r"C:\Windows";
        // A user application counts
        assert!(session_counts(1234, 99, Some(r"C:\Program Files\OBS\obs64.exe"), root, &[]));
        // This process's own and the sessions that name no process do not
        assert!(!session_counts(99, 99, Some(r"C:\Program Files\KikuLink\kikulink-core.exe"), root, &[]));
        assert!(!session_counts(0, 99, None, root, &[]));
        // Windows' own: the audio service behind "Listen to this device", the
        // Sound settings' input meter, whatever runs from the Windows folder
        assert!(!session_counts(800, 99, Some(r"C:\Windows\System32\svchost.exe"), root, &[]));
        assert!(!session_counts(801, 99, Some(r"c:\windows\ImmersiveControlPanel\SystemSettings.exe"), root, &[]));
        assert!(!session_counts(802, 99, Some(r"C:\WINDOWS\explorer.exe"), root, &[]));
        // Not under the Windows directory: a name that only starts alike counts
        assert!(session_counts(803, 99, Some(r"C:\WindowsApps\SoundRecorder.exe"), root, &[]));
        // An image that cannot be read counts (a user app out of reach)
        assert!(session_counts(804, 99, None, root, &[]));
        // Without a Windows directory nothing is filtered by path
        assert!(session_counts(805, 99, Some(r"C:\Windows\System32\svchost.exe"), "", &[]));
        // An ignored application does not count, by executable file name
        // (without case, an entry that is a path counts by its file name)
        let ignore = ["OBS64.EXE".to_string(), r"C:\Apps\silence.exe".to_string()];
        assert!(!session_counts(1234, 99, Some(r"C:\Program Files\OBS\obs64.exe"), root, &ignore));
        assert!(!session_counts(1235, 99, Some(r"D:\Tools\SILENCE.EXE"), root, &ignore));
        // A different application still counts, and one whose image
        // cannot be read counts even with an ignore list (it cannot be
        // told apart from a wanted application)
        assert!(session_counts(1236, 99, Some(r"C:\Program Files\Zoom\Zoom.exe"), root, &ignore));
        assert!(session_counts(1237, 99, None, root, &ignore));
        // A name that only starts alike is not the ignored executable
        assert!(session_counts(1238, 99, Some(r"C:\Apps\obs64.exe.bak"), root, &ignore));
    }

    #[test]
    fn com_apartment_nests() {
        let a = ComApartment::init_mta().unwrap();
        let b = ComApartment::init_mta().unwrap();
        drop(b);
        drop(a);
    }

    #[test]
    fn read_default_endpoint_volume() {
        let _com = ComApartment::init_mta().unwrap();
        // A PC without any output device has no default endpoint
        let Ok(v) = EndpointVolume::open(None) else {
            return;
        };
        assert!(!v.device_id().is_empty());
        let level = v.volume().unwrap();
        assert!((0.0..=1.0).contains(&level));
        let _ = v.muted().unwrap();
        // Same endpoint by ID
        let again = EndpointVolume::open(Some(v.device_id())).unwrap();
        assert_eq!(again.device_id(), v.device_id());
        // Every endpoint has a container ID (real or the null one)
        let hints = endpoint_hints(v.device_id()).unwrap();
        assert!(hints.container_id.is_some(), "{hints:?}");
        // Windows 11 24H2 and later; it opens the same endpoint
        if let Some(stable) = endpoint_stable_id(v.device_id()).unwrap() {
            assert_eq!(EndpointVolume::open(Some(&stable)).unwrap().device_id(), v.device_id());
        }
    }

    #[test]
    fn the_stable_id_is_the_documented_property() {
        assert_eq!(PKEY_AUDIO_ENDPOINT_STABLE_ID.fmtid, GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e));
        assert_eq!(PKEY_AUDIO_ENDPOINT_STABLE_ID.pid, 12);
    }

    #[test]
    fn capture_endpoints_pair_by_container_then_adapter() {
        let ep =
            |container: Option<u128>, adapter: Option<&str>| Pairing { container, adapter: adapter.map(Into::into) };
        let headset = ep(Some(7), Some("USB Audio"));
        let caps = [ep(None, Some("Realtek(R) Audio")), headset.clone(), ep(None, Some("VB-Audio Virtual Cable"))];
        // The same container: the headset's microphone
        assert_eq!(paired(&headset, &caps), vec![1]);
        // No container of its own: the cable's capture side by its adapter
        assert_eq!(paired(&ep(None, Some("VB-Audio Virtual Cable")), &caps), vec![2]);
        // A container no capture endpoint has: the adapter decides
        assert_eq!(paired(&ep(Some(9), Some("Realtek(R) Audio")), &caps), vec![0]);
        // Nothing in common
        assert!(paired(&ep(Some(9), Some("HDMI")), &caps).is_empty());
        assert!(paired(&ep(None, None), &caps).is_empty());
    }

    /// Prints, for every output device, what pairs it and whether an app
    /// records from its capture side (VB-CABLE: record "CABLE Output" to
    /// see Some(true) for "CABLE Input")
    #[test]
    #[ignore]
    fn print_capture_sessions() {
        let _com = ComApartment::init_mta().unwrap();
        let enumerator = enumerator().unwrap();
        // SAFETY: plain calls on a live enumerator and collection.
        let devices = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap() };
        // SAFETY: as above.
        for i in 0..unsafe { devices.GetCount().unwrap() } {
            // SAFETY: `i` is within the collection's count.
            let device = unsafe { devices.Item(i).unwrap() };
            let id = endpoint_id(&device).unwrap();
            println!(
                "{id} {:?}: {:?} {:?}",
                pairing(&device),
                capture_sessions_active(&id, &[]),
                capture_session_recorders(&id)
            );
        }
        // SAFETY: as above.
        let captures = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE).unwrap() };
        // SAFETY: as above.
        for i in 0..unsafe { captures.GetCount().unwrap() } {
            // SAFETY: `i` is within the collection's count.
            let device = unsafe { captures.Item(i).unwrap() };
            println!("capture {} {:?}: {:?}", endpoint_id(&device).unwrap(), pairing(&device), recording(&device, &[]));
        }
    }

    #[test]
    fn sessions_enumerate() {
        let _com = ComApartment::init_mta().unwrap();
        let pids = session_process_ids().unwrap();
        assert!(!pids.contains(&0));
    }

    #[test]
    fn policy_config_is_available() {
        // Creating the object and querying IPolicyConfig changes nothing;
        // SetDefaultEndpoint itself is never called by tests.
        let _com = ComApartment::init_mta().unwrap();
        PolicyConfig::new().expect("CPolicyConfigClient / IPolicyConfig");
        assert!(set_default_endpoint("").is_err());
        assert!(set_default_communications_endpoint("").is_err());
    }
}
