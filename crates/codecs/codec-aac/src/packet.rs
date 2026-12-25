//! The media packets of AAC

use codec_api::{PacketLayout, PacketRules, PayloadLimits};

/// AAC: one LATM AudioMuxElement per packet, with BTstack's RTP header and
/// no media payload header. Concatenated ones (small frames of quiet audio)
/// are not decodable, and sinks such as the JBL Tune 510BT stay silent
/// (issue #87).
#[derive(Debug, Clone, Copy, Default)]
pub struct AacPacketRules;

impl PacketRules for AacPacketRules {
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

    fn finish_packet(&mut self, _header: &mut [u8], _frames: u32, timestamp: u32) -> u32 {
        timestamp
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
        let l = AacPacketRules.layout();
        assert_eq!((l.header_len, l.rtp, l.one_output_per_packet, l.may_fill), (0, true, true, false));
        assert_eq!(AacPacketRules.max_payload(limits(660, 48000)), 660);
    }
}
