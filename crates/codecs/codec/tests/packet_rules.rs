//! Every built-in encoder hands the packetizer its own codec's packet rules,
//! with the media payload header and RTP use the packets have always had

use codec::{CodecKind, EncoderConfig, PeerParams, Quality};

/// (codec, media payload header bytes, RTP header, one encoder output per
/// packet)
const EXPECTED: [(CodecKind, usize, bool, bool); 13] = [
    (CodecKind::Sbc, 1, true, false),
    (CodecKind::SbcXq, 1, true, false),
    (CodecKind::FastStream, 0, false, false),
    (CodecKind::Aac, 0, true, true),
    (CodecKind::Aptx, 0, false, false),
    (CodecKind::AptxHd, 0, true, false),
    (CodecKind::AptxLl, 0, false, false),
    (CodecKind::Ldac, 1, true, true),
    (CodecKind::LhdcV5, 2, true, false),
    (CodecKind::Opus, 1, true, true),
    (CodecKind::Opus05, 1, true, true),
    (CodecKind::AptxAdaptive, 0, false, true),
    (CodecKind::Ssc, 0, true, true),
];

fn config(kind: CodecKind) -> EncoderConfig {
    let bits = if matches!(kind, CodecKind::Ldac | CodecKind::AptxHd | CodecKind::LhdcV5 | CodecKind::AptxAdaptive) {
        24
    } else {
        16
    };
    EncoderConfig {
        sample_rate: 48000,
        channels: 2,
        quality: Quality::High,
        mtu: 1011,
        bits_per_sample: bits,
        abr: false,
        peer: PeerParams::default(),
    }
}

#[test]
fn each_encoder_has_its_codecs_packet_rules() {
    for (kind, header, rtp, one_output) in EXPECTED {
        if !kind.available() {
            continue;
        }
        let encoder = codec::create(kind, &config(kind)).unwrap_or_else(|e| panic!("{kind}: {e}"));
        let l = encoder.packet_rules().layout();
        assert_eq!((l.header_len, l.rtp, l.one_output_per_packet), (header, rtp, one_output), "{kind}");
        // A frame count in one header byte has 4 bits
        assert_eq!(l.max_frames == 15, header == 1, "{kind}");
        assert_eq!(l.may_fill, matches!(kind, CodecKind::Sbc | CodecKind::SbcXq), "{kind}");
        assert_eq!(l.whole_packets, kind == CodecKind::FastStream, "{kind}");
        assert_eq!(l.abr_per_packet, kind == CodecKind::LhdcV5, "{kind}");
    }
}
