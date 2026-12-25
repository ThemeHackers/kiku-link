//! The media packets of SSC

use codec_api::{PacketLayout, PacketRules, PacketState, PayloadLimits};

/// SSC: no media payload header, BTstack's RTP header. The encoder outputs
/// whole payloads of one or two frames, as a Galaxy phone sends them: each
/// goes out as a packet of its own. The RTP timestamp counts the stream's
/// packets from 1 as a Galaxy phone's does, not samples; the frames carry
/// their own sequence number.
#[derive(Debug, Clone, Copy, Default)]
pub struct SscPacketRules {
    /// Packets sent in this stream, the RTP timestamp of the last
    packets: u32,
}

impl PacketRules for SscPacketRules {
    fn layout(&self) -> PacketLayout {
        PacketLayout {
            rtp: true,
            header_len: 0,
            one_output_per_packet: true,
            max_frames: u32::MAX,
            may_fill: false,
            whole_packets: false,
            abr_per_packet: false,
        }
    }

    fn max_payload(&self, limits: PayloadLimits) -> usize {
        limits.mtu as usize
    }

    fn finish_packet(&mut self, _header: &mut [u8], _frames: u32, _timestamp: u32) -> u32 {
        self.packets = self.packets.wrapping_add(1);
        self.packets
    }

    fn state(&self) -> PacketState {
        PacketState::new(self.packets)
    }

    fn set_state(&mut self, state: PacketState) {
        self.packets = state.get();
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
        let l = SscPacketRules::default().layout();
        assert_eq!((l.header_len, l.rtp, l.one_output_per_packet), (0, true, true));
        assert_eq!(SscPacketRules::default().max_payload(limits(660, 44100)), 660);
    }

    #[test]
    fn timestamp_counts_packets() {
        let mut r = SscPacketRules::default();
        assert_eq!((r.finish_packet(&mut [], 1, 0), r.finish_packet(&mut [], 2, 864)), (1, 2));
        let mut next = SscPacketRules::default();
        next.set_state(r.state());
        assert_eq!(next.finish_packet(&mut [], 1, 2592), 3);
        // The stream starts over
        next.set_state(PacketState::default());
        assert_eq!(next.finish_packet(&mut [], 1, 2592), 1);
    }
}
