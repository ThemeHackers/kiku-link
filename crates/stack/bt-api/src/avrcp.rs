//! The headphones' volume and buttons: the role [`Avrcp`].

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

/// The headphones' volume for the encode thread: many headphones still play
/// faintly at absolute volume 0, so the audio is silenced there too (issue
/// #86)
#[derive(Debug, Clone)]
pub struct VolumeWatch(Arc<AtomicI32>);

impl VolumeWatch {
    /// `volume`: the last one sent or reported (0..127), negative while
    /// unknown; the stack keeps it up to date
    pub fn new(volume: Arc<AtomicI32>) -> VolumeWatch {
        VolumeWatch(volume)
    }

    /// The volume is 0
    pub fn is_zero(&self) -> bool {
        self.0.load(Ordering::Acquire) == 0
    }
}

/// The headphones' volume and buttons over AVRCP
pub trait Avrcp: Send + Sync {
    /// Headphone volume over AVRCP absolute volume (0..127): the last value
    /// they reported, None while unknown
    fn remote_volume(&self) -> Option<u8>;

    /// For the encode thread: the volume as sent or reported, read without a
    /// call to the stack
    fn volume_watch(&self) -> VolumeWatch;

    /// Sets the headphones' volume; while one request is in flight, newer
    /// values replace the queued one
    fn request_volume(&self, volume: u8);

    /// Volume to set as soon as AVRCP connects, before any audio (None: keep
    /// the headphones' own). Follows the headphones' volume when the link
    /// drops, so a reconnect restores the last one.
    fn set_restore_volume(&self, volume: Option<u8>);

    /// Headphone buttons as media keys (the stack's event for one), default
    /// on
    fn set_media_keys(&self, enabled: bool);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host with no stack behind it: headphones that take every volume
    /// asked for
    struct Fake(Arc<AtomicI32>);

    impl Avrcp for Fake {
        fn remote_volume(&self) -> Option<u8> {
            u8::try_from(self.0.load(Ordering::Acquire)).ok()
        }

        fn volume_watch(&self) -> VolumeWatch {
            VolumeWatch::new(self.0.clone())
        }

        fn request_volume(&self, volume: u8) {
            self.0.store(volume.min(127).into(), Ordering::Release);
        }

        fn set_restore_volume(&self, _: Option<u8>) {}

        fn set_media_keys(&self, _: bool) {}
    }

    #[test]
    fn the_encode_thread_sees_volume_0_without_a_stack() {
        let host: &dyn Avrcp = &Fake(Arc::new(AtomicI32::new(-1)));
        let watch = host.volume_watch();
        // Unknown is not silent
        assert_eq!((host.remote_volume(), watch.is_zero()), (None, false));
        host.request_volume(0);
        assert!(watch.is_zero());
        host.request_volume(200);
        assert_eq!((host.remote_volume(), watch.is_zero()), (Some(127), false));
    }
}
