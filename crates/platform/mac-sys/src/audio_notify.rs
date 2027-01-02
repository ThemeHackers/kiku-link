//! Core Audio's devices changing: one came or went, the default output or
//! input is another one, or a device's volume or mute changed. Also the
//! processes that use Core Audio.
//!
//! Core Audio reports a change to a listener block, on a dispatch queue that
//! belongs to the watch. No thread's run loop has to run for that.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2_core_audio::{
    AudioObjectAddPropertyListenerBlock, AudioObjectID, AudioObjectPropertyAddress,
    AudioObjectRemovePropertyListenerBlock, kAudioHardwarePropertyDefaultInputDevice,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices, kAudioHardwarePropertyProcessObjectList,
};

use crate::Error;
use crate::audio::{OutputVolume, SYSTEM, check, global};

/// Calls back when an audio device came or went, or the default output or
/// input device changed, until it is dropped
pub struct DeviceWatch {
    _listener: Listener,
}

impl DeviceWatch {
    /// `changed` runs on the watch's queue, at least once for each change.
    /// It must return at once (send on a channel) and must not drop the
    /// watch, which waits for that queue.
    pub fn new(changed: impl Fn() + Send + Sync + 'static) -> Result<DeviceWatch, Error> {
        let properties = [
            kAudioHardwarePropertyDevices,
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioHardwarePropertyDefaultInputDevice,
        ];
        Listener::new(SYSTEM, properties.map(global), changed).map(|l| DeviceWatch { _listener: l })
    }
}

/// Calls back when the volume or the mute of a device's output side changed,
/// whoever changed it, until it is dropped
pub struct VolumeWatch {
    _listener: Listener,
}

impl VolumeWatch {
    /// `changed` as for [`DeviceWatch::new`]. A device without a mute is
    /// watched for its volume only.
    pub fn new(volume: &OutputVolume, changed: impl Fn() + Send + Sync + 'static) -> Result<VolumeWatch, Error> {
        Listener::new(volume.device(), volume.addresses(), changed).map(|l| VolumeWatch { _listener: l })
    }
}

/// Calls back when a process began or ended to use Core Audio
/// ([`crate::audio_process::processes`]), until it is dropped
pub struct ProcessWatch {
    _listener: Listener,
}

impl ProcessWatch {
    /// `changed` as for [`DeviceWatch::new`]
    pub fn new(changed: impl Fn() + Send + Sync + 'static) -> Result<ProcessWatch, Error> {
        let processes = global(kAudioHardwarePropertyProcessObjectList);
        Listener::new(SYSTEM, [processes], changed).map(|l| ProcessWatch { _listener: l })
    }
}

/// One block registered for some properties of one object. Bound to the
/// thread that made it (the block is not `Send`).
struct Listener {
    object: AudioObjectID,
    /// The properties it is registered for
    addresses: Vec<AudioObjectPropertyAddress>,
    /// A serial queue that only this listener uses
    queue: DispatchRetained<DispatchQueue>,
    block: RcBlock<dyn Fn(u32, NonNull<AudioObjectPropertyAddress>)>,
}

impl Listener {
    fn new(
        object: AudioObjectID,
        addresses: impl IntoIterator<Item = AudioObjectPropertyAddress>,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Result<Listener, Error> {
        let block = RcBlock::new(move |_count: u32, _addresses: NonNull<AudioObjectPropertyAddress>| {
            // A panic must not unwind into the queue. Its hook has reported it.
            let _ = catch_unwind(AssertUnwindSafe(&changed));
        });
        let queue = DispatchQueue::new("bluecaster.audio-notify", DispatchQueueAttr::SERIAL);
        let mut listener = Listener { object, addresses: Vec::new(), queue, block };
        for address in addresses {
            // SAFETY: the address is valid for the call. The block owns all
            // it uses, which is Send and Sync, so any thread may run it at
            // any time. Core Audio keeps references of its own to the block
            // and the queue until the listener is removed, and a queue keeps
            // one to each block it has yet to run: the block's context lives
            // as long as anything can call it, whenever `listener` goes.
            let status = unsafe {
                AudioObjectAddPropertyListenerBlock(
                    object,
                    NonNull::from(&address),
                    Some(&listener.queue),
                    RcBlock::as_ptr(&listener.block),
                )
            };
            // On an error the drop removes those already registered
            check("AudioObjectAddPropertyListenerBlock", status)?;
            listener.addresses.push(address);
        }
        Ok(listener)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        for address in &self.addresses {
            // SAFETY: the object, address, queue and block of a registration
            // that worked, each removed once; `self` keeps the block and the
            // queue alive during the call.
            //
            // The status is of no use: a device that has gone took its
            // listeners with it.
            let _ = unsafe {
                AudioObjectRemovePropertyListenerBlock(
                    self.object,
                    NonNull::from(address),
                    Some(&self.queue),
                    RcBlock::as_ptr(&self.block),
                )
            };
        }
        // Waits for the calls that are queued or running
        self.queue.exec_sync(|| {});
    }
}

// None of these waits for a change: a test machine may have no device, and no
// test changes one
#[cfg(test)]
mod tests {
    use objc2_core_audio::kAudioObjectUnknown;

    use super::*;
    use crate::audio::default_output;

    #[test]
    fn a_device_watch_starts_and_stops() {
        for _ in 0..2 {
            drop(DeviceWatch::new(|| {}).unwrap());
            drop(ProcessWatch::new(|| {}).unwrap());
        }
        // Two at once, the first one dropped first
        let first = DeviceWatch::new(|| {}).unwrap();
        let second = DeviceWatch::new(|| {}).unwrap();
        drop(first);
        drop(second);
    }

    /// A machine without a default output, or with one without a volume,
    /// passes
    #[test]
    fn a_volume_watch_starts_and_stops() {
        let Some(volume) = default_output().and_then(|d| d.output_volume()) else { return };
        for _ in 0..2 {
            drop(VolumeWatch::new(&volume, || {}).unwrap());
        }
    }

    /// As when the device goes away while it is watched
    #[test]
    fn removing_from_an_object_that_is_gone_ends() {
        let mut listener = Listener::new(SYSTEM, [], || {}).unwrap();
        listener.object = kAudioObjectUnknown;
        listener.addresses.push(global(kAudioHardwarePropertyDevices));
        drop(listener);
    }
}
