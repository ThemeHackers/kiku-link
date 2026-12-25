//! The interfaces under which Windows finds the two ends of a cable.
//!
//! Windows tells audio endpoints apart by the device's hardware ID and the
//! interface's reference string. The hardware ID is the same for all cables,
//! so the reference string contains the cable's number. When a driver update
//! gives the cables new endpoints, Windows can then copy the settings of each
//! one from the right old endpoint. An INF can only list a fixed set of
//! reference strings, so the driver writes what an INF would.

use core::fmt::Write;
use core::mem::{size_of, size_of_val};
use core::ptr::null_mut;

use audio_driver_proto::cable;
use wdk_sys::ntddk::{
    IoOpenDeviceInterfaceRegistryKey, IoRegisterDeviceInterface, RtlFreeUnicodeString, ZwClose, ZwCreateKey,
    ZwSetValueKey,
};
use wdk_sys::{
    GUID, HANDLE, KEY_WRITE, NTSTATUS, OBJ_CASE_INSENSITIVE, OBJ_KERNEL_HANDLE, OBJECT_ATTRIBUTES, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SZ, ULONG, UNICODE_STRING, WDFDEVICE, call_unsafe_wdf_function_binding,
};

use crate::format::{KSCATEGORY_AUDIO, KSCATEGORY_CAPTURE, KSCATEGORY_REALTIME, KSCATEGORY_RENDER};
use crate::wdf::{check, instance_id, utf16};

/// The user-mode proxy every audio interface names
static PROXY: [u16; 39] = utf16(b"{17CCA71B-ECD7-11D0-B908-00A0C9223196}\0");
static ANY_NODE: [u16; 39] = utf16(b"{00000000-0000-0000-0000-000000000000}\0");
/// PKEY_AudioEndpoint_Association
static ASSOCIATION: [u16; 40] = utf16(b"{1DA5D803-D492-4EDD-8C23-E0C0FFEE7F0E},2");
/// PKEY_AudioEndpoint_Supports_EventDriven_Mode
static EVENT_DRIVEN: [u16; 40] = utf16(b"{1DA5D803-D492-4EDD-8C23-E0C0FFEE7F0E},7");

/// A short ASCII text in UTF-16
pub struct Name {
    text: [u16; 40],
    length: usize,
}

impl Name {
    pub fn unicode(&self) -> UNICODE_STRING {
        unicode(&self.text[..self.length])
    }
}

impl Write for Name {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        for c in text.encode_utf16() {
            *self.text.get_mut(self.length).ok_or(core::fmt::Error)? = c;
            self.length += 1;
        }
        Ok(())
    }
}

/// `text` without a zero at its end; valid for as long as `text`
fn unicode(text: &[u16]) -> UNICODE_STRING {
    let bytes = size_of_val(text) as u16;
    UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: text.as_ptr().cast_mut() }
}

/// The names of a cable's circuits, which are also the reference strings:
/// speaker, microphone.
///
/// # Safety
/// `device` is live, at PASSIVE_LEVEL.
pub unsafe fn names(device: WDFDEVICE) -> [Name; 2] {
    let mut buffer = [0; 80];
    // SAFETY: guaranteed by the caller.
    let id = unsafe { instance_id(device, &mut buffer) };
    // A device our tools did not create has no number of ours
    let number = id.and_then(cable::number).unwrap_or(0);
    ["BlueCasterSpeaker", "BlueCasterMicrophone"].map(|end| {
        let mut name = Name { text: [0; 40], length: 0 };
        // 20 letters and 10 digits fit
        let _ = write!(name, "{end}{number:04}");
        name
    })
}

/// Describes both ends to Windows. Has to happen before their circuits are
/// published.
///
/// # Safety
/// `device` is live, at PASSIVE_LEVEL.
pub unsafe fn describe(device: WDFDEVICE, [speaker, microphone]: &[Name; 2]) -> Result<(), NTSTATUS> {
    let ends = [(speaker, &KSCATEGORY_RENDER), (microphone, &KSCATEGORY_CAPTURE)];
    for (name, direction) in ends {
        for category in [&KSCATEGORY_AUDIO, direction, &KSCATEGORY_REALTIME] {
            // SAFETY: guaranteed by the caller.
            unsafe { describe_one(device, category, name)? };
        }
    }
    Ok(())
}

/// # Safety
/// As [`describe`].
unsafe fn describe_one(device: WDFDEVICE, category: &GUID, name: &Name) -> Result<(), NTSTATUS> {
    let mut reference = name.unicode();
    let mut link = UNICODE_STRING::default();
    let mut key: HANDLE = null_mut();
    // SAFETY: the device is started, so it has a physical device object; all
    // pointers are valid for the calls, and the link is freed once.
    unsafe {
        let pdo = call_unsafe_wdf_function_binding!(WdfDeviceWdmGetPhysicalDevice, device);
        check(IoRegisterDeviceInterface(pdo, category, &mut reference, &mut link))?;
        let opened = IoOpenDeviceInterfaceRegistryKey(&mut link, KEY_WRITE, &mut key);
        RtlFreeUnicodeString(&mut link);
        check(opened)?;
    }
    let key = Key(key);
    key.set(&utf16(b"CLSID"), REG_SZ, &PROXY)?;
    // The text is shorter than its room, so a zero follows it
    key.set(&utf16(b"FriendlyName"), REG_SZ, &name.text[..=name.length])?;
    // Event-driven streams, for every kind of endpoint of this interface
    let endpoint = key.subkey(&utf16(b"EP"))?.subkey(&utf16(b"0"))?;
    endpoint.set(&ASSOCIATION, REG_SZ, &ANY_NODE)?;
    endpoint.set(&EVENT_DRIVEN, REG_DWORD, &[1, 0])
}

/// A registry key that closes itself
struct Key(HANDLE);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by this module, closed once.
        let _ = unsafe { ZwClose(self.0) };
    }
}

impl Key {
    fn set(&self, name: &[u16], ty: ULONG, value: &[u16]) -> Result<(), NTSTATUS> {
        let mut name = unicode(name);
        let bytes = size_of_val(value) as ULONG;
        // SAFETY: the key is open for writing, and the value has this many
        // bytes.
        check(unsafe { ZwSetValueKey(self.0, &mut name, 0, ty, value.as_ptr().cast_mut().cast(), bytes) })
    }

    /// Opens a key below this one, and creates it if it is not there
    fn subkey(&self, name: &[u16]) -> Result<Self, NTSTATUS> {
        let mut name = unicode(name);
        let mut attributes = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as ULONG,
            RootDirectory: self.0,
            ObjectName: &mut name,
            Attributes: OBJ_CASE_INSENSITIVE | OBJ_KERNEL_HANDLE,
            ..Default::default()
        };
        let mut key: HANDLE = null_mut();
        // SAFETY: all pointers are valid for the call.
        check(unsafe {
            ZwCreateKey(&mut key, KEY_WRITE, &mut attributes, 0, null_mut(), REG_OPTION_NON_VOLATILE, null_mut())
        })?;
        Ok(Self(key))
    }
}
