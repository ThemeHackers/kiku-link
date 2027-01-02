//! Developer mode's switches of the A2DP media path in the stack: the core
//! sets them, also before a stack runs, and the stack reads them while it
//! runs. They hold for the whole process, whichever stack runs, as those of
//! [`crate::tuning`] do. The encoders' own overrides stay with the codecs.
//!
//! Read for every media packet: each is an atomic of its own, no lock.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// The switches together; the default is all off
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MediaTuning {
    /// A link slow after a voice link keeps the full bit rate (the encoder
    /// is not lowered; issue #86)
    pub keep_bitrate_on_slow_link: bool,
    /// The most ACL packets of the media link the controller may hold
    /// before the next media packet is handed to it; 0: whatever its
    /// buffers take
    pub controller_media_max: u8,
    /// Log the first bytes of the first media packets
    pub packet_dump: bool,
    /// The controller keeps audio it could not deliver in time and sends it
    /// late (#897). Applies to the links opened afterwards
    pub media_flush_off: bool,
    /// BlueCaster's own stack takes busy streams off the channels that lose
    /// packets ([`crate::BusyStart::leave_bad_channels`]); BTstack always
    /// does. Read as a stream starts for the first time
    pub leave_bad_channels: bool,
}

static KEEP_BITRATE: AtomicBool = AtomicBool::new(false);
static CONTROLLER_MEDIA_MAX: AtomicU8 = AtomicU8::new(0);
static PACKET_DUMP: AtomicBool = AtomicBool::new(false);
static MEDIA_FLUSH_OFF: AtomicBool = AtomicBool::new(false);
static LEAVE_BAD_CHANNELS: AtomicBool = AtomicBool::new(false);

/// Sets all of them
pub fn set(t: MediaTuning) {
    let MediaTuning {
        keep_bitrate_on_slow_link,
        controller_media_max,
        packet_dump,
        media_flush_off,
        leave_bad_channels,
    } = t;
    KEEP_BITRATE.store(keep_bitrate_on_slow_link, Ordering::Release);
    CONTROLLER_MEDIA_MAX.store(controller_media_max, Ordering::Release);
    PACKET_DUMP.store(packet_dump, Ordering::Release);
    MEDIA_FLUSH_OFF.store(media_flush_off, Ordering::Release);
    LEAVE_BAD_CHANNELS.store(leave_bad_channels, Ordering::Release);
}

/// [`MediaTuning::keep_bitrate_on_slow_link`]
pub fn keep_bitrate_on_slow_link() -> bool {
    KEEP_BITRATE.load(Ordering::Acquire)
}

/// [`MediaTuning::controller_media_max`]
pub fn controller_media_max() -> u8 {
    CONTROLLER_MEDIA_MAX.load(Ordering::Acquire)
}

/// [`MediaTuning::packet_dump`]
pub fn packet_dump() -> bool {
    PACKET_DUMP.load(Ordering::Acquire)
}

/// [`MediaTuning::media_flush_off`]
pub fn media_flush_off() -> bool {
    MEDIA_FLUSH_OFF.load(Ordering::Acquire)
}

/// [`MediaTuning::leave_bad_channels`]
pub fn leave_bad_channels() -> bool {
    LEAVE_BAD_CHANNELS.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_switch_is_its_own() {
        let read = || MediaTuning {
            keep_bitrate_on_slow_link: keep_bitrate_on_slow_link(),
            controller_media_max: controller_media_max(),
            packet_dump: packet_dump(),
            media_flush_off: media_flush_off(),
            leave_bad_channels: leave_bad_channels(),
        };
        assert_eq!(read(), MediaTuning::default());
        for t in [
            MediaTuning { keep_bitrate_on_slow_link: true, ..Default::default() },
            MediaTuning { controller_media_max: 7, ..Default::default() },
            MediaTuning { packet_dump: true, ..Default::default() },
            MediaTuning { media_flush_off: true, ..Default::default() },
            MediaTuning { leave_bad_channels: true, ..Default::default() },
            MediaTuning::default(),
        ] {
            set(t);
            assert_eq!(read(), t);
        }
    }
}
