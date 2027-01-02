//! What applications play, or what is played to one device, as an input
//! device that only this process sees.
//!
//! A tap collects the sound of the processes in its description. An aggregate
//! device made around the tap has that sound as its input, so whatever records
//! a device records it. The sound still goes where the applications play it.
//!
//! It takes macOS 14.2, and the user's permission to record system audio,
//! which Core Audio asks for when the recording starts.
//!
//! Not run on a Mac yet: what the calls do is from Apple's AudioHardware.h
//! and its sample "Capturing system audio with Core Audio taps".

use std::ffi::{CStr, c_void};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU32, Ordering};

use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_core_audio::{
    AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap, AudioHardwareDestroyAggregateDevice,
    AudioHardwareDestroyProcessTap, AudioObjectID, AudioObjectSetPropertyData, CATapDescription, CATapMuteBehavior,
    kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceNameKey, kAudioAggregateDeviceTapAutoStartKey,
    kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey, kAudioObjectUnknown,
    kAudioSubTapDriftCompensationKey, kAudioSubTapUIDKey, kAudioTapPropertyDescription,
};
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_foundation::{NSArray, NSNumber, NSString};

use crate::Error;
use crate::audio::{check, global};
use crate::audio_process::AudioProcess;

/// Start of the UID of every device made here. This process sees them in the
/// list of devices, but they are nothing to choose.
pub const DEVICE_UID: &str = "io.github.seiyafunaokajp.bluecaster.tap.";

/// A tap and its device, until it is dropped. End what records the device
/// first. Bound to the thread that made it (not `Send`).
#[derive(Debug)]
pub struct Tap {
    description: Retained<CATapDescription>,
    tap: AudioObjectID,
    device: AudioObjectID,
    uid: String,
}

impl Tap {
    /// What `processes` play on any device, mixed to stereo
    pub fn of_processes(processes: &[AudioProcess]) -> Result<Tap, Error> {
        autoreleasepool(|_| {
            // SAFETY: the array holds the numbers of process objects, as the
            // initializer wants them
            let description = unsafe {
                CATapDescription::initStereoMixdownOfProcesses(CATapDescription::alloc(), &numbers(processes))
            };
            Tap::new(description)
        })
    }

    /// What every process plays to the first output stream of the device
    /// with this UID, with the stream's channels
    pub fn of_device(uid: &str) -> Result<Tap, Error> {
        autoreleasepool(|_| {
            // SAFETY: the array of processes to leave out may be empty
            let description = unsafe {
                CATapDescription::initExcludingProcesses_andDeviceUID_withStream(
                    CATapDescription::alloc(),
                    &NSArray::new(),
                    &NSString::from_str(uid),
                    0,
                )
            };
            Tap::new(description)
        })
    }

    fn new(description: Retained<CATapDescription>) -> Result<Tap, Error> {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let uid = format!("{DEVICE_UID}{}.{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed));
        // SAFETY: plain setters of a description that nothing else has yet
        unsafe {
            description.setName(&NSString::from_str("BlueCaster"));
            description.setPrivate(true);
            description.setMuteBehavior(CATapMuteBehavior::Unmuted);
        }
        let mut id: AudioObjectID = kAudioObjectUnknown;
        // SAFETY: the description lives through the call, which writes the
        // tap's number
        check("AudioHardwareCreateProcessTap", unsafe {
            AudioHardwareCreateProcessTap(Some(&description), &raw mut id)
        })?;
        // From here on the drop takes away what was made
        let mut tap = Tap { description, tap: id, device: kAudioObjectUnknown, uid };
        // SAFETY: a plain getter
        let tap_uid = unsafe { tap.description.UUID() }.UUIDString().to_string();
        let device = device_description(&tap.uid, &tap_uid);
        // SAFETY: the dictionary has the keys and the types of values that
        // AudioHardware.h names. The call writes the device's number.
        check("AudioHardwareCreateAggregateDevice", unsafe {
            AudioHardwareCreateAggregateDevice(device.as_opaque(), NonNull::from(&mut tap.device))
        })?;
        Ok(tap)
    }

    /// The UID of the device to record
    pub fn device_uid(&self) -> &str {
        &self.uid
    }

    /// Collects the sound of `processes` instead, for a tap made by
    /// [`Tap::of_processes`]. The recording goes on.
    pub fn set_processes(&mut self, processes: &[AudioProcess]) -> Result<(), Error> {
        autoreleasepool(|_| {
            // SAFETY: the array holds the numbers of process objects
            unsafe { self.description.setProcesses(&numbers(processes)) };
            let value: *const CATapDescription = &raw const *self.description;
            // SAFETY: the property's value is the description itself, so its
            // address is passed, with the size of a pointer. The description
            // lives through the call. All pointers are valid for it.
            let status = unsafe {
                AudioObjectSetPropertyData(
                    self.tap,
                    NonNull::from(&global(kAudioTapPropertyDescription)),
                    0,
                    ptr::null(),
                    size_of::<*const CATapDescription>() as u32,
                    NonNull::from(&value).cast::<c_void>(),
                )
            };
            check("AudioObjectSetPropertyData", status)
        })
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        // The statuses are of no use: there is nothing left to do about them
        if self.device != kAudioObjectUnknown {
            // SAFETY: the number of a device made here, destroyed once
            let _ = unsafe { AudioHardwareDestroyAggregateDevice(self.device) };
        }
        // SAFETY: the number of a tap made here, destroyed once
        let _ = unsafe { AudioHardwareDestroyProcessTap(self.tap) };
    }
}

fn numbers(processes: &[AudioProcess]) -> Retained<NSArray<NSNumber>> {
    let numbers: Vec<_> = processes.iter().map(|p| NSNumber::new_u32(p.0)).collect();
    NSArray::from_retained_slice(&numbers)
}

/// The aggregate device `uid`, private to this process, whose one part is the
/// tap `tap_uid`
fn device_description(uid: &str, tap_uid: &str) -> CFRetained<CFDictionary<CFString, CFType>> {
    let yes = CFBoolean::new(true);
    let tap =
        dictionary(&[(kAudioSubTapUIDKey, &CFString::from_str(tap_uid)), (kAudioSubTapDriftCompensationKey, yes)]);
    let taps = CFArray::from_objects(&[&*tap]);
    dictionary(&[
        (kAudioAggregateDeviceNameKey, &CFString::from_static_str("BlueCaster")),
        (kAudioAggregateDeviceUIDKey, &CFString::from_str(uid)),
        (kAudioAggregateDeviceIsPrivateKey, yes),
        (kAudioAggregateDeviceTapAutoStartKey, yes),
        (kAudioAggregateDeviceTapListKey, taps.as_ref()),
    ])
}

fn dictionary(entries: &[(&CStr, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let keys: Vec<_> = entries.iter().map(|(key, _)| CFString::from_str(&key.to_string_lossy())).collect();
    let keys: Vec<&CFString> = keys.iter().map(|key| &**key).collect();
    let values: Vec<&CFType> = entries.iter().map(|(_, value)| *value).collect();
    CFDictionary::from_slices(&keys, &values)
}

// None of these makes a tap: that may ask the user for the permission
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_described_by_its_tap() {
        let device = device_description("the device", "the tap");
        assert_eq!(device.len(), 5);
        let get = |key: &CStr| device.get(&CFString::from_str(key.to_str().unwrap())).unwrap();
        let uid = get(kAudioAggregateDeviceUIDKey).downcast::<CFString>().unwrap();
        assert_eq!(uid.to_string(), "the device");
        assert!(get(kAudioAggregateDeviceIsPrivateKey).downcast::<CFBoolean>().unwrap().as_bool());
        assert!(get(kAudioAggregateDeviceTapListKey).downcast::<CFArray>().is_ok_and(|taps| taps.len() == 1));
    }
}
