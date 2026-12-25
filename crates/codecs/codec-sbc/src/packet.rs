//! The media packets of SBC, SBC XQ and FastStream

use codec_api::{PacketLayout, PacketRules, PayloadLimits};

use crate::FASTSTREAM_MAX_PAYLOAD;

/// SBC and SBC XQ: frames merged up to the payload size behind a 1-byte
/// media payload header that counts them in its low 4 bits (no
/// fragmentation), with BTstack's RTP header. The packets may be held back
/// until full (two streams on a link without 3 Mbps EDR).
#[derive(Debug, Clone, Copy, Default)]
pub struct SbcPacketRules;

impl PacketRules for SbcPacketRules {
    fn layout(&self) -> PacketLayout {
        PacketLayout {
            rtp: true,
            header_len: 1,
            one_output_per_packet: false,
            max_frames: 15,
            may_fill: true,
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

/// FastStream: always three padded SBC frames per packet (PipeWire), with
/// neither a media payload header nor an RTP header; a round's end does not
/// send a packet that has room left
#[derive(Debug, Clone, Copy, Default)]
pub struct FastStreamPacketRules;

impl PacketRules for FastStreamPacketRules {
    fn layout(&self) -> PacketLayout {
        PacketLayout {
            rtp: false,
            header_len: 0,
            one_output_per_packet: false,
            max_frames: u32::MAX,
            may_fill: false,
            whole_packets: true,
            abr_per_packet: false,
        }
    }

    /// No RTP header, no media payload header: three 72-byte frames
    fn max_payload(&self, limits: PayloadLimits) -> usize {
        (limits.mtu as usize + limits.rtp_header).min(FASTSTREAM_MAX_PAYLOAD)
    }

    fn finish_packet(&mut self, _header: &mut [u8], _frames: u32, timestamp: u32) -> u32 {
        timestamp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(mtu: u16) -> PayloadLimits {
        PayloadLimits { mtu, sample_rate: 48000, rtp_header: 12, max_packet: 1691 }
    }

    #[test]
    fn rules_keep_the_media_header_and_rtp() {
        // The media payload header and RTP use these packets have always had
        let sbc = SbcPacketRules.layout();
        assert_eq!((sbc.header_len, sbc.rtp, sbc.max_frames), (1, true, 15));
        let fs = FastStreamPacketRules.layout();
        assert_eq!((fs.header_len, fs.rtp, fs.whole_packets), (0, false, true));
        assert!(sbc.may_fill && !fs.may_fill);
    }

    #[test]
    fn payload_sizes() {
        assert_eq!(SbcPacketRules.max_payload(limits(679)), 678);
        assert_eq!(FastStreamPacketRules.max_payload(limits(1023)), 216);
        assert_eq!(FastStreamPacketRules.max_payload(limits(200)), 212);
    }

    #[test]
    fn header_counts_frames_in_four_bits() {
        let mut h = [0xFFu8];
        assert_eq!(SbcPacketRules.finish_packet(&mut h, 5, 640), 640);
        assert_eq!(h, [5]);
        SbcPacketRules.finish_packet(&mut h, 15, 0);
        assert_eq!(h, [15]);
    }
}
