//! The media packets of aptX Adaptive

use codec_api::{PacketLayout, PacketRules, PayloadLimits};

/// aptX Adaptive: each encoder output is a whole media packet with an RTP
/// header of its own, which the encoder writes (the timestamp and SSRC carry
/// codec information), so BTstack adds none. No media payload header.
#[derive(Debug, Clone, Copy, Default)]
pub struct AptxAdaptivePacketRules;

impl PacketRules for AptxAdaptivePacketRules {
    fn layout(&self) -> PacketLayout {
        PacketLayout {
            rtp: false,
            header_len: 0,
            one_output_per_packet: true,
            max_frames: u32::MAX,
            may_fill: false,
            whole_packets: false,
            abr_per_packet: false,
        }
    }

    /// The encoder's RTP header and one codec packet
    fn max_payload(&self, limits: PayloadLimits) -> usize {
        (limits.mtu as usize + limits.rtp_header).min(limits.max_packet)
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
        let l = AptxAdaptivePacketRules.layout();
        assert_eq!((l.header_len, l.rtp, l.one_output_per_packet), (0, false, true));
        assert_eq!(AptxAdaptivePacketRules.max_payload(limits(1011, 48000)), 1023);
        assert_eq!(AptxAdaptivePacketRules.max_payload(limits(1691, 48000)), 1691);
    }
}
