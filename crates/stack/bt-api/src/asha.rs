//! Hearing aids (ASHA, Audio Streaming for Hearing Aids): the role
//! [`Asha`], the audio channel of one ([`AshaLink`]), the UUIDs of their
//! GATT service and their volume scale.

use std::sync::Arc;
use std::time::Duration;

pub use media_queue::AshaOut;
pub use media_queue::asha::SDU_BYTES;

use crate::central::LeLinkParams;
use crate::le::{HearingAidAdvert, LeAddr, LeDeviceId, LeScanResult};

/// The ASHA service
pub const UUID_SERVICE_ASHA: u16 = 0xFDF0;
/// ReadOnlyProperties: version, capabilities, HiSyncId (8), feature map,
/// render delay (2, ms), reserved (2), supported codecs (2)
pub const UUID_READ_ONLY_PROPERTIES: [u8; 16] = uuid128(0x6333651e_c481_4a3e_9169_7c902aad37bb);
/// AudioControlPoint: start (1, codec, audio type, volume, other side
/// connected), stop (2), status (3, what changed)
pub const UUID_AUDIO_CONTROL_POINT: [u8; 16] = uuid128(0xf0d4de7e_4a88_476c_9d9f_1937b0996cc0);
/// AudioStatus: notified after start / stop, 0 = ok
pub const UUID_AUDIO_STATUS: [u8; 16] = uuid128(0x38663f1a_e711_4cac_b641_326b56404837);
/// Volume: one signed byte, -128 (muted) to 0
pub const UUID_VOLUME: [u8; 16] = uuid128(0x00e4ca9e_ab14_41e4_8823_f9e70c7e91df);
/// LE_PSM_OUT: the PSM of the audio channel (2)
pub const UUID_LE_PSM_OUT: [u8; 16] = uuid128(0x2d410339_82b6_42aa_b34e_e2e01df8cc1a);

/// The connection interval ASHA streams G.722 at 16 kHz with: 20 ms, in
/// 1.25 ms units
pub const INTERVAL_20_MS: u16 = 16;
/// The connection event length asked for, as both the minimum and the maximum
/// (0.625 ms units; the specification wants it non-zero): 7.5 ms. A Developer
/// > Debug knob may raise it, but the default stays conservative
pub const CE_LENGTH: u16 = 12;
/// The rest of the connection update as Android sends it: the connection
/// events a hearing aid may skip while nothing is sent, and a supervision
/// timeout of 1 s (10 ms units)
pub const LATENCY: u16 = 10;
pub const SUPERVISION_TIMEOUT: u16 = 100;

const fn uuid128(v: u128) -> [u8; 16] {
    v.to_be_bytes()
}

/// The hearing aids' volume (-128 muted, -127 to 0 in steps of 0.375 dB) for
/// a level of the AVRCP scale
pub fn volume_of_level(level: u8) -> i8 {
    match level.min(127) {
        0 => -128,
        l => (-127 + ((i32::from(l) - 1) * 127 + 63) / 126) as i8,
    }
}

/// The level of the AVRCP scale for a hearing aid volume
pub fn level_of_volume(volume: i8) -> u8 {
    match volume {
        -128 => 0,
        v => (1 + ((i32::from(v) + 127) * 126 + 63) / 127) as u8,
    }
}

/// The open audio channel of a hearing aid ([`Asha::asha_open`])
pub trait AshaLink: Send + Sync {
    /// The stack's number for the channel
    fn id(&self) -> u16;

    /// Where the encode thread puts the channel's SDUs ([`SDU_BYTES`]
    /// each); the oldest one waiting is dropped when the hearing aid does
    /// not keep up
    fn out(&self) -> Box<dyn AshaOut>;

    /// SDUs handed to the link
    fn sent(&self) -> u64;

    /// SDUs dropped because the hearing aid did not keep up
    fn dropped(&self) -> u64;

    /// The channel or its link is gone
    fn closed(&self) -> bool;

    /// Counts as closed from now on (for the stack: [`Asha::asha_close`])
    fn end(&self);
}

/// Hearing aids (ASHA): found by what they advertise, connected with the
/// link ASHA streams on, and their audio channels. Their GATT service is read
/// and written with [`crate::GattClient`]; the G.722 encoding is the
/// caller's.
pub trait Asha: Send + Sync {
    /// Hearing aids usable: configured, the LE core initialized and HCI
    /// working; with or without LE Audio
    fn asha_ready(&self) -> bool;

    /// [`crate::LeCentral::le_find`] for a hearing aid: also found by what it
    /// advertises (`advert`: its side and HiSyncId) when it advertises with
    /// another private address now and has no bond that resolves it
    fn le_find_hearing_aid(
        &self,
        addr: [u8; 6],
        advert: Option<HearingAidAdvert>,
        timeout: Duration,
    ) -> Option<LeScanResult>;

    /// [`crate::LeCentral::le_connect_bare`] for a hearing aid: the link
    /// starts with `link`, the parameters a hearing aid streams with (one may
    /// drop a link that does not), and a link that fails to be established is
    /// not connected again here: the hearing aid may advertise with a new
    /// address after it. For the same reason it gives up
    /// ([`crate::LE_NO_LINK`]) when the link is not up after `within`. Err:
    /// why, and the HCI status or reason that ended the attempt (0: none).
    fn le_connect_hearing_aid(
        &self,
        addr: LeAddr,
        name: &str,
        within: Duration,
        timeout: Duration,
        link: LeLinkParams,
    ) -> Result<LeDeviceId, (String, u8)>;

    /// Sets the link of a connected hearing aid up as Android does once it
    /// is connected: the 20 ms connection interval, the 2M PHY and link
    /// layer PDUs long enough for an audio SDU. The link changes in the
    /// background ([`Asha::asha_link_interval`] tells when the interval
    /// is there). False: not connected.
    fn asha_prepare_link(&self, device: LeDeviceId) -> bool;

    /// The connection interval of a connected hearing aid's link, in 1.25 ms
    /// units ([`INTERVAL_20_MS`] once the update of
    /// [`Asha::asha_prepare_link`] took place)
    fn asha_link_interval(&self, device: LeDeviceId) -> Option<u16>;

    /// The hearing aids of the stream that starts, each with the handle of
    /// its Volume characteristic, and the volume they start with: from now
    /// on [`crate::LeCentral::le_remote_volume`] / [`crate::LeCentral::le_request_volume`] are
    /// theirs. Empty: the stream ended.
    fn asha_volume_targets(&self, targets: Vec<(LeDeviceId, u16)>, volume: i8);

    /// Mutes the hearing aids of the stream (Windows' mute), or gives them
    /// their volume back. The volume level stays what it was.
    fn asha_mute(&self, muted: bool);

    /// Opens the audio channel of a connected hearing aid on `psm` (its
    /// LE_PSM_OUT). Err: why, for the log.
    fn asha_open(&self, device: LeDeviceId, psm: u16, timeout: Duration) -> Result<Arc<dyn AshaLink>, String>;

    /// Closes an audio channel; SDUs still waiting are dropped
    fn asha_close(&self, link: &dyn AshaLink);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use super::*;

    /// A host with no stack behind it: a hearing aid whose channel takes
    /// every SDU
    #[derive(Default)]
    struct Fake {
        prepared: AtomicBool,
        volume: Mutex<Option<i8>>,
    }

    #[derive(Clone, Default)]
    struct Channel(Arc<(AtomicU64, AtomicBool)>);

    impl AshaOut for Channel {
        fn push(&self, sdu: Vec<u8>) {
            assert_eq!(sdu.len(), SDU_BYTES);
            self.0.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    impl AshaLink for Channel {
        fn id(&self) -> u16 {
            0x40
        }

        fn out(&self) -> Box<dyn AshaOut> {
            Box::new(self.clone())
        }

        fn sent(&self) -> u64 {
            self.0.0.load(Ordering::Relaxed)
        }

        fn dropped(&self) -> u64 {
            0
        }

        fn closed(&self) -> bool {
            self.0.1.load(Ordering::Acquire)
        }

        fn end(&self) {
            self.0.1.store(true, Ordering::Release);
        }
    }

    impl Asha for Fake {
        fn asha_ready(&self) -> bool {
            true
        }

        fn le_find_hearing_aid(
            &self,
            addr: [u8; 6],
            advert: Option<HearingAidAdvert>,
            _: Duration,
        ) -> Option<LeScanResult> {
            Some(LeScanResult {
                addr: LeAddr { addr, addr_type: LeAddr::PUBLIC },
                hearing_aid: advert,
                ..Default::default()
            })
        }

        fn le_connect_hearing_aid(
            &self,
            _: LeAddr,
            _: &str,
            _: Duration,
            _: Duration,
            link: LeLinkParams,
        ) -> Result<LeDeviceId, (String, u8)> {
            if link.interval == INTERVAL_20_MS { Ok(LeDeviceId(3)) } else { Err(("dropped".into(), 0x3E)) }
        }

        fn asha_prepare_link(&self, _: LeDeviceId) -> bool {
            self.prepared.store(true, Ordering::Release);
            true
        }

        fn asha_link_interval(&self, _: LeDeviceId) -> Option<u16> {
            self.prepared.load(Ordering::Acquire).then_some(INTERVAL_20_MS)
        }

        fn asha_volume_targets(&self, targets: Vec<(LeDeviceId, u16)>, volume: i8) {
            *self.volume.lock().unwrap() = (!targets.is_empty()).then_some(volume);
        }

        fn asha_mute(&self, _: bool) {}

        fn asha_open(&self, _: LeDeviceId, _: u16, _: Duration) -> Result<Arc<dyn AshaLink>, String> {
            Ok(Arc::new(Channel::default()))
        }

        fn asha_close(&self, link: &dyn AshaLink) {
            link.end();
        }
    }

    #[test]
    fn a_hearing_aid_plays_over_a_host_without_a_stack() {
        let host: &dyn Asha = &Fake::default();
        let wait = Duration::from_secs(1);
        let found = host.le_find_hearing_aid([5; 6], None, wait).unwrap();
        let link =
            LeLinkParams { interval: INTERVAL_20_MS, latency: LATENCY, supervision_timeout: SUPERVISION_TIMEOUT };
        let device = host.le_connect_hearing_aid(found.addr, "", wait, wait, link).unwrap();
        assert_eq!(host.asha_link_interval(device), None);
        assert!(host.asha_prepare_link(device));
        assert_eq!(host.asha_link_interval(device), Some(INTERVAL_20_MS));
        let channel = host.asha_open(device, 0x80, wait).unwrap();
        let out = channel.out();
        out.push(vec![0; SDU_BYTES]);
        out.push(vec![0; SDU_BYTES]);
        assert_eq!((channel.sent(), channel.dropped(), channel.closed()), (2, 0, false));
        host.asha_close(&*channel);
        assert!(channel.closed());
    }

    #[test]
    fn the_volume_scales_meet_at_their_ends() {
        assert_eq!((volume_of_level(0), volume_of_level(1), volume_of_level(127)), (-128, -127, 0));
        assert!((0..=127).all(|l| level_of_volume(volume_of_level(l)) == l));
    }
}
