//! What Core Audio knows about a device and cpal does not tell: how it is
//! connected, its volume and mute, and whether it is the default one. A
//! device is found by its UID, which is also cpal's ID for it.
//!
//! Core Audio reads and writes such values as "properties" of an object, by
//! its number and an address. The numbers of a device's properties are plain
//! `u32` and `f32`, so the calls below are safe for every address: Core Audio
//! checks the size and refuses what the object does not have.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectHasProperty, AudioObjectID, AudioObjectIsPropertySettable,
    AudioObjectPropertyAddress, AudioObjectPropertyScope, AudioObjectPropertySelector, AudioObjectSetPropertyData,
    kAudioDevicePropertyDeviceCanBeDefaultDevice, kAudioDevicePropertyDeviceIsRunningSomewhere,
    kAudioDevicePropertyMute, kAudioDevicePropertyTransportType, kAudioDevicePropertyVolumeScalar,
    kAudioDeviceTransportTypeAggregate, kAudioDeviceTransportTypeDisplayPort, kAudioDeviceTransportTypeHDMI,
    kAudioDeviceTransportTypeVirtual, kAudioHardwarePropertyDefaultInputDevice,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyTranslateUIDToDevice,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
    kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject, kAudioObjectUnknown,
};
use objc2_core_foundation::CFString;

use crate::Error;

/// kAudioHardwareServiceDeviceProperty_VirtualMainVolume: the volume the
/// system's own slider sets. For a device with one volume per channel only,
/// Core Audio works all of them together.
const VIRTUAL_MAIN_VOLUME: AudioObjectPropertySelector = u32::from_be_bytes(*b"vmvc");
/// kAudioDeviceTransportTypeAutoAggregate: an aggregate device macOS made
const TRANSPORT_AUTO_AGGREGATE: u32 = u32::from_be_bytes(*b"fgrp");

/// The object the system's own properties belong to
pub(crate) const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

/// The side of a device
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Output,
    Input,
}

/// How a device is connected, as far as BlueCaster tells it apart
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// A driver without hardware
    Virtual,
    /// Several devices used as one
    Aggregate,
    Hdmi,
    DisplayPort,
    /// Built in, USB, Bluetooth, unknown, ...
    Other,
}

impl From<u32> for Transport {
    #[expect(non_upper_case_globals, reason = "Core Audio's names")]
    fn from(code: u32) -> Transport {
        match code {
            kAudioDeviceTransportTypeVirtual => Transport::Virtual,
            kAudioDeviceTransportTypeAggregate | TRANSPORT_AUTO_AGGREGATE => Transport::Aggregate,
            kAudioDeviceTransportTypeHDMI => Transport::Hdmi,
            kAudioDeviceTransportTypeDisplayPort => Transport::DisplayPort,
            _ => Transport::Other,
        }
    }
}

/// An audio device. Its number is good until the device goes away; every
/// call then fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Device(pub(crate) AudioObjectID);

impl Device {
    /// The device with this UID; None if there is none now
    pub fn from_uid(uid: &str) -> Result<Option<Device>, Error> {
        if uid.is_empty() {
            return Ok(None);
        }
        let address = global(kAudioHardwarePropertyTranslateUIDToDevice);
        let uid = CFString::from_str(uid);
        // The qualifier is the CFStringRef itself, so its address is passed
        let uid_ref: *const CFString = &raw const *uid;
        let mut id: AudioObjectID = kAudioObjectUnknown;
        let mut size = size_of::<AudioObjectID>() as u32;
        // SAFETY: the qualifier is one CFStringRef, whose string `uid` keeps
        // alive; `size` is the size of `id`, which is what this property
        // writes. All pointers are valid for the call.
        let status = unsafe {
            AudioObjectGetPropertyData(
                SYSTEM,
                NonNull::from(&address),
                size_of::<*const CFString>() as u32,
                (&raw const uid_ref).cast(),
                NonNull::from(&mut size),
                NonNull::from(&mut id).cast(),
            )
        };
        check("AudioObjectGetPropertyData", status)?;
        Ok((id != kAudioObjectUnknown).then_some(Device(id)))
    }

    pub fn transport(self) -> Result<Transport, Error> {
        read::<u32>(self.0, &global(kAudioDevicePropertyTransportType)).map(Transport::from)
    }

    /// Whether any process plays to it or records from it now
    pub fn in_use(self) -> Result<bool, Error> {
        read::<u32>(self.0, &global(kAudioDevicePropertyDeviceIsRunningSomewhere)).map(|runs| runs != 0)
    }

    /// Whether macOS lets it be the default device of `side`. False for a
    /// device without that side.
    pub fn can_be_default(self, side: Side) -> bool {
        read::<u32>(self.0, &on(side, kAudioDevicePropertyDeviceCanBeDefaultDevice)).is_ok_and(|can| can != 0)
    }

    /// Makes it the default output or input device. Changes the user's
    /// setting.
    pub fn make_default(self, side: Side) -> Result<(), Error> {
        let selector = match side {
            Side::Output => kAudioHardwarePropertyDefaultOutputDevice,
            Side::Input => kAudioHardwarePropertyDefaultInputDevice,
        };
        write(SYSTEM, &global(selector), self.0)
    }

    /// The volume of its output side; None if it has none that can be set
    /// (many HDMI and some USB devices)
    pub fn output_volume(self) -> Option<OutputVolume> {
        [VIRTUAL_MAIN_VOLUME, kAudioDevicePropertyVolumeScalar]
            .map(|selector| on(Side::Output, selector))
            .into_iter()
            .find(|address| settable(self.0, address))
            .map(|address| OutputVolume { device: self.0, address })
    }
}

/// The volume and mute of a device's output side
#[derive(Debug, Clone)]
pub struct OutputVolume {
    device: AudioObjectID,
    /// Of the volume
    address: AudioObjectPropertyAddress,
}

impl OutputVolume {
    /// 0.0..=1.0, as the system's slider
    pub fn volume(&self) -> Result<f32, Error> {
        read(self.device, &self.address)
    }

    pub fn set_volume(&self, level: f32) -> Result<(), Error> {
        write(self.device, &self.address, level)
    }

    /// Whether the device has a mute that can be set
    pub fn has_mute(&self) -> bool {
        settable(self.device, &on(Side::Output, kAudioDevicePropertyMute))
    }

    pub fn muted(&self) -> Result<bool, Error> {
        read::<u32>(self.device, &on(Side::Output, kAudioDevicePropertyMute)).map(|m| m != 0)
    }

    pub fn set_muted(&self, muted: bool) -> Result<(), Error> {
        write(self.device, &on(Side::Output, kAudioDevicePropertyMute), u32::from(muted))
    }

    pub(crate) fn device(&self) -> AudioObjectID {
        self.device
    }

    /// The volume, and the mute if there is one
    pub(crate) fn addresses(&self) -> impl Iterator<Item = AudioObjectPropertyAddress> {
        let mute = self.has_mute().then(|| on(Side::Output, kAudioDevicePropertyMute));
        std::iter::once(self.address).chain(mute)
    }
}

fn address(selector: AudioObjectPropertySelector, scope: AudioObjectPropertyScope) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain }
}

pub(crate) fn global(selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    address(selector, kAudioObjectPropertyScopeGlobal)
}

pub(crate) fn on(side: Side, selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    let scope = match side {
        Side::Output => kAudioObjectPropertyScopeOutput,
        Side::Input => kAudioObjectPropertyScopeInput,
    };
    address(selector, scope)
}

pub(crate) fn check(call: &'static str, status: i32) -> Result<(), Error> {
    if status == 0 { Ok(()) } else { Err(Error { call, code: status }) }
}

/// A property's value that is a plain number: any bytes are a valid one
pub(crate) trait Number: Copy + Default {}
impl Number for u32 {}
impl Number for f32 {}

pub(crate) fn read<T: Number>(object: AudioObjectID, address: &AudioObjectPropertyAddress) -> Result<T, Error> {
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: Core Audio writes at most `size` bytes, the size of `value`,
    // and any bytes are a valid `T`. All pointers are valid for the call.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast::<c_void>(),
        )
    };
    check("AudioObjectGetPropertyData", status)?;
    Ok(value)
}

fn write<T: Number>(object: AudioObjectID, address: &AudioObjectPropertyAddress, value: T) -> Result<(), Error> {
    // SAFETY: Core Audio reads `size_of::<T>()` bytes from `value` and does
    // not keep the pointer. All pointers are valid for the call.
    let status = unsafe {
        AudioObjectSetPropertyData(
            object,
            NonNull::from(address),
            0,
            ptr::null(),
            size_of::<T>() as u32,
            NonNull::from(&value).cast::<c_void>(),
        )
    };
    check("AudioObjectSetPropertyData", status)
}

/// Whether the object has the property and lets it be set
fn settable(object: AudioObjectID, address: &AudioObjectPropertyAddress) -> bool {
    let mut settable = 0;
    // SAFETY: both pointers are valid for the calls
    unsafe {
        AudioObjectHasProperty(object, NonNull::from(address))
            && AudioObjectIsPropertySettable(object, NonNull::from(address), NonNull::from(&mut settable)) == 0
            && settable != 0
    }
}

/// The default output device, for the tests; None without one
#[cfg(test)]
pub(crate) fn default_output() -> Option<Device> {
    let id = read::<u32>(SYSTEM, &global(kAudioHardwarePropertyDefaultOutputDevice)).unwrap();
    (id != kAudioObjectUnknown).then_some(Device(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transport_is_known_by_its_code() {
        for (code, transport) in [
            (b"virt", Transport::Virtual),
            (b"grup", Transport::Aggregate),
            (b"fgrp", Transport::Aggregate),
            (b"hdmi", Transport::Hdmi),
            (b"dprt", Transport::DisplayPort),
            (b"bltn", Transport::Other),
            (b"usb ", Transport::Other),
        ] {
            assert_eq!(Transport::from(u32::from_be_bytes(*code)), transport);
        }
        assert_eq!(Transport::from(0), Transport::Other);
    }

    #[test]
    fn an_unknown_uid_is_no_device() {
        assert_eq!(Device::from_uid(""), Ok(None));
        assert_eq!(Device::from_uid("no such device"), Ok(None));
    }

    /// Read only. A machine without a default output passes.
    #[test]
    fn the_default_output_tells_about_itself() {
        let Some(device) = default_output() else { return };
        assert!(device.can_be_default(Side::Output));
        assert!(device.transport().is_ok() && device.in_use().is_ok());
        if let Some(volume) = device.output_volume() {
            assert!((0.0..=1.0).contains(&volume.volume().unwrap()));
            assert!(!volume.has_mute() || volume.muted().is_ok());
        }
    }

    /// The object that is never there: refused, not a made-up value
    #[test]
    fn a_device_that_is_gone_is_refused() {
        let gone = Device(kAudioObjectUnknown);
        assert!(gone.transport().is_err() && gone.in_use().is_err());
        assert!(!gone.can_be_default(Side::Output));
        assert!(gone.output_volume().is_none());
    }
}
