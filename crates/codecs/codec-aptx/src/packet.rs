//! The media packets of aptX, aptX HD and aptX LL

use codec_api::{CodecKind, PacketLayout, PacketRules, PayloadLimits};

use crate::aptx_ll_max_packet_bytes;

/// aptX and aptX LL go out without an RTP header (Android
/// A2DP_APTX_OFFSET, PipeWire): the whole L2CAP MTU is payload, of whole
/// 4-byte aptX frames; aptX LL's packets carry at most ~7.5 ms. aptX HD has
/// BTstack's RTP header. None has a media payload header.
#[derive(Debug, Clone, Copy)]
pub struct AptxPacketRules {
    kind: CodecKind,
}

impl AptxPacketRules {
    /// The rules of `kind` (aptX, aptX HD or aptX LL)
    pub fn new(kind: CodecKind) -> AptxPacketRules {
        AptxPacketRules { kind }
    }
}

impl PacketRules for AptxPacketRules {
    fn layout(&self) -> PacketLayout {
        PacketLayout {
            rtp: self.kind == CodecKind::AptxHd,
            header_len: 0,
            one_output_per_packet: false,
            max_frames: u32::MAX,
            may_fill: false,
            whole_packets: false,
            abr_per_packet: false,
        }
    }

    fn max_payload(&self, limits: PayloadLimits) -> usize {
        let mtu = limits.mtu as usize;
        if self.kind == CodecKind::AptxHd {
            return mtu;
        }
        let mut max = (mtu + limits.rtp_header).min(limits.max_packet);
        if self.kind == CodecKind::AptxLl {
            // Low latency: packets of at most ~7.5 ms like PipeWire
            let ll = aptx_ll_max_packet_bytes(limits.sample_rate);
            if ll >= 4 {
                max = max.min(ll);
            }
        }
        max & !3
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
        let rtp = |kind| AptxPacketRules::new(kind).layout().rtp;
        assert_eq!((rtp(CodecKind::Aptx), rtp(CodecKind::AptxHd), rtp(CodecKind::AptxLl)), (false, true, false));
        for kind in [CodecKind::Aptx, CodecKind::AptxHd, CodecKind::AptxLl] {
            let l = AptxPacketRules::new(kind).layout();
            assert_eq!((l.header_len, l.one_output_per_packet), (0, false), "{kind}");
        }
    }

    #[test]
    fn payload_sizes() {
        let max = |kind, mtu| AptxPacketRules::new(kind).max_payload(limits(mtu, 48000));
        assert_eq!(max(CodecKind::AptxLl, 1023), 360);
        assert_eq!(max(CodecKind::Aptx, 1023), 1032);
        assert_eq!(max(CodecKind::Aptx, 1679), 1688);
        assert_eq!(max(CodecKind::Aptx, 1679 + 20), 1688);
        assert_eq!(max(CodecKind::AptxHd, 1011), 1011);
    }
}
