//! The device volume on Linux: the one the desktop's slider and the volume
//! keys set ([`crate::volumes`]).
//!
//! The watch's thread follows it, so a reading asks nothing of PipeWire: a
//! thread may look every few milliseconds. PipeWire changes a volume after
//! the call that sets it has returned. What this process set reads as set
//! from the start ([`OwnChanges`]), for every [`EndpointVolume`] of the
//! device: the session that mutes it and the thread that watches for the mute
//! key each have their own.
//!
//! It has run with a PipeWire session without sound cards, not yet on a Linux
//! desktop.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use crate::own_change::OwnChanges;
use crate::{CaptureError, OWN_DEVICE, default_render_device, watch};

/// By device ID
static OWN_CHANGES: Mutex<BTreeMap<String, OwnChanges>> = Mutex::new(BTreeMap::new());

/// Master volume and mute of an output device
#[derive(Debug)]
pub struct EndpointVolume {
    id: String,
}

impl EndpointVolume {
    /// The volume of the device `device_id` (None = the default one).
    /// [`CaptureError::Unsupported`] where the volume is also in the captured
    /// audio, as with BlueCaster's own device ([`OWN_DEVICE`]): synced with
    /// the headphones it would count twice, and its mute would silence them.
    /// Also for a sound card whose session manager is not there.
    pub fn open(device_id: Option<&str>) -> Result<EndpointVolume, CaptureError> {
        let id = match device_id {
            Some(id) => id.to_owned(),
            None => default_render_device().ok_or(CaptureError::NoDevice)?,
        };
        if id == OWN_DEVICE {
            return Err(CaptureError::Unsupported("the volume of BlueCaster's own output device"));
        }
        watch::volumes(|v| v.volume(&id))?;
        Ok(EndpointVolume { id })
    }

    /// The device this volume belongs to
    pub fn device_id(&self) -> &str {
        &self.id
    }

    /// Master volume scalar, 0.0..=1.0: the position of the desktop's slider.
    /// Above 100% it reads as 1.0.
    pub fn volume(&self) -> Result<f32, CaptureError> {
        self.with_own_changes(|own| Ok(own.volume(watch::volumes(|v| v.volume(&self.id))?, Instant::now())))
    }

    /// Set the master volume scalar (clamped to 0.0..=1.0); the balance of
    /// the channels stays
    pub fn set_volume(&self, level: f32) -> Result<(), CaptureError> {
        let level = level.clamp(0.0, 1.0);
        self.with_own_changes(|own| {
            let before = watch::volumes(|v| v.volume(&self.id)).ok();
            watch::set_volume(&self.id, Some(level), None)?;
            own.volume_set(before, level, Instant::now());
            Ok(())
        })
    }

    pub fn muted(&self) -> Result<bool, CaptureError> {
        self.with_own_changes(|own| Ok(own.muted(watch::volumes(|v| v.muted(&self.id))?, Instant::now())))
    }

    pub fn set_muted(&self, muted: bool) -> Result<(), CaptureError> {
        self.with_own_changes(|own| {
            watch::set_volume(&self.id, None, Some(muted))?;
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
}

// With PipeWire: tests/pipewire.rs. Read only: these also run in a user's
// session
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_device_has_no_volume() {
        for id in ["", "no such device"] {
            let e = EndpointVolume::open(Some(id)).unwrap_err();
            assert!(matches!(e, CaptureError::DeviceNotFound(_) | CaptureError::NoAudioServer), "{e}");
        }
    }

    #[test]
    fn the_own_device_has_no_volume_to_sync() {
        assert!(matches!(EndpointVolume::open(Some(OWN_DEVICE)), Err(CaptureError::Unsupported(_))));
    }
}
