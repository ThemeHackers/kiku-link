//! The media packets of Opus and Opus 05

use codec_api::{PacketLayout, PacketRules, PayloadLimits};

/// Opus and Opus 05: one frame per packet (Android; PipeWire's decoder
/// takes no other) behind a 1-byte media payload header that counts the
/// frames in its low 4 bits, with BTstack's RTP header
#[derive(Debug, Clone, Copy, Default)]
pub struct OpusPacketRules;

impl PacketRules for OpusPacketRules {
    fn layout(&self) -> PacketLayout {
        PacketLayout {
            rtp: true,
            header_len: 1,
            one_output_per_packet: true,
            max_frames: 15,
            may_fill: false,
            whole_packets: false,
            abr_per_packet: false,
        }
    }

    fn max_payload(&self, limits: PayloadLimits) -> usize {
        limits.mtu as usize - 1
    }

    fn finish_packet(&mut self, header: &mut [u8], frames: u32, timestamp: u32) -> u32 {
        header[0] = (frames & 0x0F) as u8;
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
        // The media payload header and RTP use these packets have always had (Opus and
        // Opus 05)
        let l = OpusPacketRules.layout();
        assert_eq!((l.header_len, l.rtp, l.one_output_per_packet, l.max_frames), (1, true, true, 15));
        assert_eq!(OpusPacketRules.max_payload(limits(1011, 48000)), 1010);
    }
}
