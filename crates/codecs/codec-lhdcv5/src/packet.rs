//! The media packets of LHDC V5

use codec_api::{PacketLayout, PacketRules, PacketState, PayloadLimits};

/// LHDC V5: a 2-byte media payload header, the frame count shifted left by
/// 2 and a packet sequence number that wraps, with BTstack's RTP header.
/// Adaptive bit rate steps once per packet sent (Android).
#[derive(Debug, Clone, Copy, Default)]
pub struct LhdcV5PacketRules {
    seq: u8,
}

impl PacketRules for LhdcV5PacketRules {
    fn layout(&self) -> PacketLayout {
        PacketLayout {
            rtp: true,
            header_len: 2,
            one_output_per_packet: false,
            max_frames: u32::MAX,
            may_fill: false,
            whole_packets: false,
            abr_per_packet: true,
        }
    }

    fn max_payload(&self, limits: PayloadLimits) -> usize {
        limits.mtu as usize - 2
    }

    /// Android A2DP_VendorBuildCodecHeaderLhdcV5: frames << 2, latency bits
    /// 1..0 = 0; then the packet sequence number
    fn finish_packet(&mut self, header: &mut [u8], frames: u32, timestamp: u32) -> u32 {
        header[0] = ((frames & 0x3F) << 2) as u8;
        header[1] = self.seq;
        self.seq = self.seq.wrapping_add(1);
        timestamp
    }

    fn state(&self) -> PacketState {
        PacketState::new(u32::from(self.seq))
    }

    fn set_state(&mut self, state: PacketState) {
        self.seq = state.get() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(mtu: u16, sample_rate: u32) -> PayloadLimits {
        PayloadLimits { mtu, sample_rate, rtp_header: 12, max_packet: 1691 }
    }
    #[test]
    fn rules_keep_the_media_header_and_rtp() {
        // The media payload header and RTP use these packets have always had
        let l = LhdcV5PacketRules::default().layout();
        assert_eq!((l.header_len, l.rtp, l.one_output_per_packet, l.abr_per_packet), (2, true, false, true));
        assert_eq!(LhdcV5PacketRules::default().max_payload(limits(1023, 48000)), 1021);
    }

    #[test]
    fn header_and_sequence_go_on_and_wrap() {
        let mut r = LhdcV5PacketRules::default();
        let mut h = [0u8; 2];
        assert_eq!(r.finish_packet(&mut h, 3, 0), 0);
        assert_eq!(h, [3 << 2, 0]);
        r.finish_packet(&mut h, 1, 720);
        assert_eq!(h, [1 << 2, 1]);
        // A new rules object goes on from this one's state
        let mut next = LhdcV5PacketRules::default();
        next.set_state(r.state());
        next.finish_packet(&mut h, 1, 0);
        assert_eq!(h, [1 << 2, 2]);
        next.set_state(PacketState::new(255));
        next.finish_packet(&mut h, 1, 0);
        next.finish_packet(&mut h, 1, 0);
        assert_eq!(h[1], 0);
        next.set_state(PacketState::default());
        next.finish_packet(&mut h, 1, 0);
        assert_eq!(h[1], 0);
    }
}
