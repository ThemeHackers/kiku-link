//! The IDs of the audio devices: what Windows keeps over a driver update.
//! IDs are shown as short hashes, which are enough to compare two runs.

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, PKEY_AudioEndpoint_FormFactor, eCapture, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Variant::{VT_EMPTY, VT_LPWSTR};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::{HSTRING, Result};

use crate::{Outcome, at, wasapi};

/// PKEY_AudioEndpoint_StableId, which the windows crate does not have yet
const STABLE_ID: PROPERTYKEY = PROPERTYKEY { fmtid: PKEY_AudioEndpoint_FormFactor.fmtid, pid: 12 };

/// FNV-1a: the same on every run, unlike the standard library's hasher
fn short(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

fn id(device: &IMMDevice) -> Result<String> {
    // SAFETY: plain COM call on a live interface; the text is freed after its use.
    unsafe {
        let text = device.GetId()?;
        let id = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        Ok(id?)
    }
}

fn store(device: &IMMDevice) -> Result<IPropertyStore> {
    // SAFETY: plain COM call on a live interface.
    unsafe { device.OpenPropertyStore(STGM_READ) }
}

fn all() -> std::result::Result<Vec<(&'static str, String, IMMDevice)>, String> {
    let mut all = Vec::new();
    for (kind, flow) in [("speaker", eRender), ("microphone", eCapture)] {
        let of = |flow: EDataFlow| at("enumerating endpoints", wasapi::endpoints(flow));
        all.extend(of(flow)?.into_iter().map(|(name, device)| (kind, name, device)));
    }
    Ok(all)
}

/// Every active endpoint with its ID and its stable ID, and whether the
/// stable ID opens it
pub fn list() -> Outcome {
    // SAFETY: plain COM call.
    let devices: IMMDeviceEnumerator =
        at("enumerator", unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })?;
    for (kind, name, device) in all()? {
        let own = at("endpoint ID", id(&device))?;
        // SAFETY: plain COM call on a live interface.
        let value = store(&device).and_then(|s| unsafe { s.GetValue(&STABLE_ID) });
        let stable = match value {
            Ok(v) if v.vt() == VT_LPWSTR => {
                let text = v.to_string();
                // SAFETY: plain COM call on a live interface.
                let opened = unsafe { devices.GetDevice(&HSTRING::from(&text)) };
                let opens = match opened {
                    Ok(d) if id(&d).is_ok_and(|i| i == own) => "opens this device".into(),
                    Ok(_) => "opens ANOTHER device".into(),
                    Err(e) => format!("does not open: 0x{:08X}", e.code().0),
                };
                format!("{} ({} characters, {opens})", short(&text), text.chars().count())
            }
            Ok(v) if v.vt() == VT_EMPTY => "none".into(),
            Ok(v) => format!("unexpected type {}", v.vt().0),
            Err(e) => format!("not read: 0x{:08X}", e.code().0),
        };
        let cable = wasapi::cable_of(&device).map_or("-".into(), |n| n.to_string());
        println!("cable {cable} {kind} {name}: ID {}, stable ID {stable}", short(&own));
    }
    Ok(())
}

/// The keys and types of every endpoint's properties, without their values,
/// and those of the stable ID's set that the store returns but does not list
pub fn properties() -> Outcome {
    for (kind, name, device) in all()? {
        let store = at("property store", store(&device))?;
        // SAFETY: plain COM calls on a live interface.
        let count = at("property count", unsafe { store.GetCount() })?;
        println!("{kind} {name}: {count} properties");
        let mut listed = Vec::new();
        for i in 0..count {
            let mut key = PROPERTYKEY::default();
            // SAFETY: the key is valid for the call.
            at("property key", unsafe { store.GetAt(i, &mut key) })?;
            listed.push(key);
        }
        let hidden = (0..200)
            .map(|pid| PROPERTYKEY { fmtid: STABLE_ID.fmtid, pid })
            .filter(|key| !listed.contains(key))
            .collect::<Vec<_>>();
        for (key, is_listed) in listed.iter().map(|k| (k, true)).chain(hidden.iter().map(|k| (k, false))) {
            // SAFETY: plain COM call on a live interface.
            let Ok(value) = (unsafe { store.GetValue(key) }) else { continue };
            if is_listed || value.vt() != VT_EMPTY {
                let note = if is_listed { "" } else { ", not listed" };
                println!("  {{{:?}}},{}: type {}{note}", key.fmtid, key.pid, value.vt().0);
            }
        }
    }
    Ok(())
}
