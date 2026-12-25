//! The device volume on macOS: the one the system's slider and the volume
//! keys set.
//!
//! Core Audio changes both after the call that sets them has returned. What
//! this process set reads as set from the start ([`OwnChanges`]), for every
//! [`EndpointVolume`] of the device: the session that mutes it and the thread
//! that watches for the mute key each have their own.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use mac_sys::audio::OutputVolume;

use crate::CaptureError;
use crate::devices::{core_audio, default_render_device, find};
use crate::own_change::OwnChanges;

/// By device ID
static OWN_CHANGES: Mutex<BTreeMap<String, OwnChanges>> = Mutex::new(BTreeMap::new());

/// Master volume and mute of an output device
#[derive(Debug)]
pub struct EndpointVolume {
    id: String,
    volume: OutputVolume,
}

impl EndpointVolume {
    /// The volume of the device `device_id` (None = the default one).
    /// [`CaptureError::Unsupported`] for a device whose volume cannot be set,
    /// as with many HDMI devices.
    pub fn open(device_id: Option<&str>) -> Result<EndpointVolume, CaptureError> {
        let id = match device_id {
            Some(id) => id.to_owned(),
            None => default_render_device().ok_or(CaptureError::NoDevice)?,
        };
        let volume = find(&id)?.output_volume().ok_or(CaptureError::Unsupported("the device volume"))?;
        Ok(EndpointVolume { id, volume })
    }

    /// The device this volume belongs to
    pub fn device_id(&self) -> &str {
        &self.id
    }

    /// Master volume scalar, 0.0..=1.0
    pub fn volume(&self) -> Result<f32, CaptureError> {
        self.with_own_changes(|own| {
            let read = self.volume.volume().map_err(|e| core_audio("reading the device volume", &e))?;
            Ok(own.volume(read, Instant::now()))
        })
    }

    /// Set the master volume scalar (clamped to 0.0..=1.0)
    pub fn set_volume(&self, level: f32) -> Result<(), CaptureError> {
        let level = level.clamp(0.0, 1.0);
        self.with_own_changes(|own| {
            let before = self.volume.volume().ok();
            self.volume.set_volume(level).map_err(|e| core_audio("setting the device volume", &e))?;
            own.volume_set(before, level, Instant::now());
            Ok(())
        })
    }

    /// [`CaptureError::Unsupported`] for a device without a mute
    pub fn muted(&self) -> Result<bool, CaptureError> {
        let volume = self.with_mute()?;
        self.with_own_changes(|own| {
            let read = volume.muted().map_err(|e| core_audio("reading the device mute", &e))?;
            Ok(own.muted(read, Instant::now()))
        })
    }

    /// As [`Self::muted`]
    pub fn set_muted(&self, muted: bool) -> Result<(), CaptureError> {
        let volume = self.with_mute()?;
        self.with_own_changes(|own| {
            volume.set_muted(muted).map_err(|e| core_audio("setting the device mute", &e))?;
            own.mute_set(muted, Instant::now());
            Ok(())
        })
    }

    /// Runs `f` with the device's own changes. They stay locked meanwhile, so
    /// that no other thread reads the device between a write and its record.
    fn with_own_changes<T>(&self, f: impl FnOnce(&mut OwnChanges) -> T) -> T {
        let mut all = OWN_CHANGES.lock().unwrap_or_else(PoisonError::into_inner);
        f(all.entry(self.id.clone()).or_default())
    }

    fn with_mute(&self) -> Result<&OutputVolume, CaptureError> {
        if self.volume.has_mute() { Ok(&self.volume) } else { Err(CaptureError::Unsupported("the device mute")) }
    }
}

// Read only: the volume and the mute of the machine stay as they are
#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_devices;

    #[test]
    fn an_unknown_device_has_no_volume() {
        for id in ["", "no such device"] {
            assert!(matches!(EndpointVolume::open(Some(id)), Err(CaptureError::DeviceNotFound(_))));
        }
    }

    #[test]
    fn a_device_has_a_volume_or_says_that_it_has_none() {
        for d in render_devices().unwrap() {
            match EndpointVolume::open(Some(&d.id)) {
                Ok(v) => {
                    assert_eq!(v.device_id(), d.id);
                    assert!((0.0..=1.0).contains(&v.volume().unwrap()));
                    assert!(matches!(v.muted(), Ok(_) | Err(CaptureError::Unsupported(_))));
                }
                Err(e) => assert!(matches!(e, CaptureError::Unsupported(_)), "{e}"),
            }
        }
    }

    #[test]
    fn the_default_volume_is_the_default_devices() {
        match EndpointVolume::open(None) {
            Ok(v) => assert_eq!(Some(v.device_id()), default_render_device().as_deref()),
            Err(CaptureError::NoDevice) => assert_eq!(default_render_device(), None),
            Err(e) => assert!(matches!(e, CaptureError::Unsupported(_)), "{e}"),
        }
    }
}
