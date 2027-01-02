use super::*;
use codec::sbc::{Allocation, ChannelMode, SbcConfig, SbcFrameEncoder};

/// A stereo tone: `left` Hz on the left, `right` Hz on the right
fn tone(frames: usize, rate: u32, left: f64, right: f64) -> Vec<i16> {
    (0..frames)
        .flat_map(|i| {
            let t = i as f64 / f64::from(rate);
            [left, right].map(|f| ((t * f * std::f64::consts::TAU).sin() * 12_000.0) as i16)
        })
        .collect()
}

/// The strongest of `candidates` (Hz) in one channel of interleaved stereo
fn strongest(pcm: &[i16], channel: usize, rate: u32, candidates: &[f64]) -> f64 {
    let x: Vec<f64> = pcm.as_chunks::<2>().0.iter().map(|f| f64::from(f[channel])).collect();
    let power = |freq: f64| {
        let w = std::f64::consts::TAU * freq / f64::from(rate);
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &v) in x.iter().enumerate() {
            re += v * (w * n as f64).cos();
            im -= v * (w * n as f64).sin();
        }
        re * re + im * im
    };
    candidates.iter().copied().max_by(|a, b| power(*a).total_cmp(&power(*b))).unwrap()
}

fn rtp(seq: u16, payload: &[u8]) -> Vec<u8> {
    let mut p = vec![0x80, 0x60];
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    p.extend_from_slice(payload);
    p
}

#[test]
fn rtp_header_with_csrc_extension_and_padding() {
    assert_eq!(rtp_payload(&rtp(7, &[1, 2, 3])), Some((7, &[1u8, 2, 3][..])));
    // One CSRC, an extension of one word, two bytes of padding
    let p = [0xB1, 0x60, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 0xBE, 0xDE, 0, 1, 2, 2, 2, 2, 5, 6, 0, 2];
    assert_eq!(rtp_payload(&p), Some((9, &[5u8, 6][..])));
    assert_eq!(rtp_payload(&[0x40; 12]), None);
    assert_eq!(rtp_payload(&[0x80; 5]), None);
}

#[test]
fn vendor_formats() {
    let aptx = stream_format(CodecKind::Aptx, &[0x4F, 0, 0, 0, 1, 0, 0x12]).unwrap();
    assert_eq!((aptx.rate, aptx.channels, aptx.has_rtp()), (48_000, 2, false));
    let hd = stream_format(CodecKind::AptxHd, &[0xD7, 0, 0, 0, 0x24, 0, 0x22, 0, 0, 0, 0]).unwrap();
    assert_eq!((hd.rate, hd.has_rtp()), (44_100, true));
    let opus = stream_format(CodecKind::Opus, &[0xE0, 0, 0, 0, 1, 0, 0x92]).unwrap();
    assert_eq!((opus.rate, opus.channels), (48_000, 2));
    let fs = stream_format(CodecKind::FastStream, &[0x0A, 0, 0, 0, 1, 0, 1, 0x02]).unwrap();
    assert_eq!((fs.rate, fs.has_rtp()), (44_100, false));
    let ssc = stream_format(CodecKind::Ssc, &[0x75, 0, 0, 0, 3, 1, 0x02]).unwrap();
    assert_eq!(ssc.rate, 96_000);
    let ldac = stream_format(CodecKind::Ldac, &[0x2D, 1, 0, 0, 0xAA, 0, 0x10, 1]).unwrap();
    assert_eq!((ldac.rate, ldac.channels, ldac.has_rtp()), (48_000, 2, true));
    let lhdc = stream_format(CodecKind::LhdcV5, &[0x3A, 0x05, 0, 0, 0x35, 0x4C, 0x10, 0x02, 0x11, 0, 0]).unwrap();
    assert_eq!((lhdc.rate, lhdc.channels, lhdc.bits, lhdc.has_rtp()), (48_000, 2, 24, true));
    // LHDC V5 16-bit, 96 kHz, and configurations it cannot decode
    let lhdc = stream_format(CodecKind::LhdcV5, &[0x3A, 0x05, 0, 0, 0x35, 0x4C, 0x04, 0x04, 0x11, 0, 0]).unwrap();
    assert_eq!((lhdc.rate, lhdc.bits, lhdc.description.as_str()), (96_000, 16, "LHDC V5, 96 kHz, 16-bit"));
    assert!(stream_format(CodecKind::LhdcV5, &[0x3A, 0x05, 0, 0, 0x35, 0x4C, 0x00, 0x02, 0x11, 0, 0]).is_err());
    assert!(stream_format(CodecKind::LhdcV5, &[0x3A, 0x05, 0, 0, 0x35, 0x4C, 0x10, 0x01, 0x11, 0, 0]).is_err());
    assert!(stream_format(CodecKind::LhdcV5, &[0x3A, 0x05, 0, 0, 0x35, 0x4C, 0x10, 0x02, 0x12, 0, 0]).is_err());
    // Dual channel is not decoded
    assert!(stream_format(CodecKind::Ldac, &[0x2D, 1, 0, 0, 0xAA, 0, 0x10, 0x02]).is_err());
    // Another codec's information, no rate
    assert!(stream_format(CodecKind::Aptx, &[0xD7, 0, 0, 0, 0x24, 0, 0x22]).is_err());
    assert!(stream_format(CodecKind::Aptx, &[0x4F, 0, 0, 0, 1, 0, 0x02]).is_err());
}

/// What the tool shows for each codec's configuration
#[test]
fn descriptions() {
    let text = |kind: CodecKind, tail: &[u8]| {
        let mut info = kind.vendor_ids().first().map_or(Vec::new(), |&(v, c)| codec::caps::vendor_header(v, c));
        info.extend_from_slice(tail);
        stream_format(kind, &info).map(|f| f.description).unwrap_or_else(|e| e)
    };
    assert_eq!(text(CodecKind::Sbc, &[0x21, 0x15, 2, 53]), "SBC, 44.1 kHz, stereo");
    assert_eq!(text(CodecKind::Sbc, &[0x88, 0x15, 2, 53]), "SBC, 16 kHz, mono");
    assert_eq!(text(CodecKind::Aac, &[0x80, 0x01, 0x04, 0x84, 0xE2, 0x00]), "AAC, 44.1 kHz, stereo");
    assert_eq!(text(CodecKind::AptxLl, &[0x12, 0]), "aptX Low Latency, 48 kHz, stereo");
    assert_eq!(text(CodecKind::FastStream, &[0x01, 0x01]), "FastStream, 48 kHz");
    assert_eq!(text(CodecKind::Opus, &[0x91]), "Opus, 48 kHz, mono, 20 ms");
    assert_eq!(text(CodecKind::Opus05, &[2, 1]), "Opus 05, 48 kHz, stereo");
    assert_eq!(text(CodecKind::Opus05, &[3, 1]), "Opus 05: 3 channels");
    assert_eq!(text(CodecKind::Ssc, &[0x0C]), "SSC, 48 kHz, 24-bit");
    assert_eq!(text(CodecKind::Ldac, &[0x10, 1]), "LDAC, 48 kHz, stereo");
    assert_eq!(text(CodecKind::LhdcV5, &[0x10, 0x02, 0x11, 0, 0]), "LHDC V5, 48 kHz, 24-bit");
    assert_eq!(text(CodecKind::LhdcV5, &[0x10, 0x04, 0x11, 0, 0]), "LHDC V5, 48 kHz, 16-bit");
    assert_eq!(text(CodecKind::Aac, &[]), "AAC: no rate or channels in the configuration []");
}

#[test]
fn sbc_packets_decode_to_the_tone_and_count_losses() {
    let config = SbcConfig {
        sample_rate: 48_000,
        channel_mode: ChannelMode::JointStereo,
        blocks: 16,
        subbands: 8,
        allocation: Allocation::Loudness,
        bitpool: 53,
    };
    let mut enc = SbcFrameEncoder::new(config).unwrap();
    let pcm = tone(48_000 / 2, 48_000, 1000.0, 1500.0);
    let format = stream_format(CodecKind::Sbc, &[0x11, 0x15, 2, 53]).unwrap();
    let mut dec = Decoder::new(&format).unwrap();
    let mut out = Vec::new();
    let mut frame = vec![0u8; enc.max_frame_len()];
    for (i, chunk) in pcm.chunks_exact(enc.pcm_samples() * 5).enumerate() {
        // Five frames per packet, packet 3 lost
        let mut payload = vec![5u8];
        for f in chunk.chunks_exact(enc.pcm_samples()) {
            let n = enc.encode(f, &mut frame).unwrap();
            payload.extend_from_slice(&frame[..n]);
        }
        if i != 3 {
            dec.decode(&rtp(100 + i as u16, &payload), &mut out);
        }
    }
    let s = dec.stats();
    assert_eq!((s.lost, s.errors), (1, 0), "{s:?}");
    assert!(s.frames > 50);
    assert_eq!(out.len() as u64, s.samples * 2);
    assert_eq!(strongest(&out[4096..], 0, 48_000, &[1000.0, 1500.0]), 1000.0);
    assert_eq!(strongest(&out[4096..], 1, 48_000, &[1000.0, 1500.0]), 1500.0);
}

/// The frames say how many channels they have: mono and stereo ones play
/// at the right speed, whichever the stream was configured as
#[test]
fn sbc_mono_and_stereo_frames_decode_in_either_configuration() {
    let pcm = tone(48_000 / 2, 48_000, 1000.0, 1500.0);
    for mode in [ChannelMode::Mono, ChannelMode::Stereo] {
        let config = SbcConfig {
            sample_rate: 48_000,
            channel_mode: mode,
            blocks: 16,
            subbands: 8,
            allocation: Allocation::Loudness,
            bitpool: 31,
        };
        let mut enc = SbcFrameEncoder::new(config).unwrap();
        // One channel in: the left tone
        let input: Vec<i16> = match mode {
            ChannelMode::Mono => pcm.iter().copied().step_by(2).collect(),
            _ => pcm.clone(),
        };
        let mut frame = vec![0u8; enc.max_frame_len()];
        let packets: Vec<Vec<u8>> = input
            .chunks_exact(enc.pcm_samples())
            .enumerate()
            .map(|(i, f)| {
                let n = enc.encode(f, &mut frame).unwrap();
                rtp(i as u16, &[&[1], &frame[..n]].concat())
            })
            .collect();
        let right = if mode == ChannelMode::Mono { 1000.0 } else { 1500.0 };
        let mut outputs = Vec::new();
        // 48 kHz mono, then 48 kHz joint stereo
        for first in [0x18, 0x11] {
            let format = stream_format(CodecKind::Sbc, &[first, 0x15, 2, 53]).unwrap();
            let (out, stats) = decode_all(&format, &packets);
            assert_eq!((stats.errors, stats.samples), (0, packets.len() as u64 * 128), "{mode:?} {first:#x}");
            assert_eq!(out.len(), packets.len() * 256);
            assert_eq!(strongest(&out[4096..], 0, 48_000, &[500.0, 1000.0, 1500.0]), 1000.0);
            assert_eq!(strongest(&out[4096..], 1, 48_000, &[500.0, 1000.0, 1500.0]), right);
            outputs.push(out);
        }
        assert_eq!(outputs[0], outputs[1]);
    }
}

#[test]
fn opus_packets_decode_to_the_tone() {
    let mut enc = opus_sys::OpusEnc::new(48_000, 2, opus_sys::ffi::OPUS_APPLICATION_AUDIO).unwrap();
    let pcm = tone(48_000 / 2, 48_000, 1000.0, 1500.0);
    let format = stream_format(CodecKind::Opus, &[0xE0, 0, 0, 0, 1, 0, 0x92]).unwrap();
    let mut dec = Decoder::new(&format).unwrap();
    let mut out = Vec::new();
    let mut buf = vec![0u8; 1500];
    for (i, f) in pcm.as_chunks::<{ 960 * 2 }>().0.iter().enumerate() {
        let n = enc.encode(f, &mut buf).unwrap();
        let mut payload = vec![1u8];
        payload.extend_from_slice(&buf[..n]);
        dec.decode(&rtp(i as u16, &payload), &mut out);
    }
    assert_eq!(dec.stats().errors, 0);
    assert_eq!(out.len(), pcm.len());
    assert_eq!(strongest(&out[9600..], 0, 48_000, &[1000.0, 1500.0]), 1000.0);
    assert_eq!(strongest(&out[9600..], 1, 48_000, &[1000.0, 1500.0]), 1500.0);
}

/// libldac (the encoder) -> libldacdec (the decoder) at both frame sizes:
/// 128 samples per channel at 48 kHz, 256 at 96 kHz
#[test]
fn ldac_packets_decode_to_the_tone() {
    use ldac_sys::{LdacBt, SampleFormat, ffi};
    for (rate, rate_byte) in [(48_000u32, 0x10u8), (96_000, 0x04)] {
        let mut enc = LdacBt::new().unwrap();
        enc.init_encode(679, ffi::LDACBT_EQMID_HQ, ffi::LDACBT_CHANNEL_MODE_STEREO, SampleFormat::S16, rate as i32)
            .unwrap();
        let info = [0x2D, 1, 0, 0, 0xAA, 0, rate_byte, 0x01];
        let format = stream_format(CodecKind::Ldac, &info).unwrap();
        let mut dec = Decoder::new(&format).unwrap();
        let pcm = tone(rate as usize / 2, rate, 1000.0, 1500.0);
        let mut out = Vec::new();
        let mut buf = vec![0u8; ffi::LDACBT_ENC_STREAM_BUF_SZ];
        let mut seq = 0u16;
        for chunk in pcm.as_chunks::<{ ffi::LDACBT_ENC_LSU * 2 }>().0 {
            let o = enc.encode_i16(chunk, &mut buf).unwrap();
            if o.bytes > 0 {
                let mut payload = vec![(o.frames & 0x0F) as u8];
                payload.extend_from_slice(&buf[..o.bytes]);
                dec.decode(&rtp(seq, &payload), &mut out);
                seq += 1;
            }
        }
        let s = dec.stats();
        assert_eq!(s.errors, 0, "{rate}: {s:?}");
        assert!(s.frames > 50, "{rate}: {s:?}");
        assert_eq!(out.len() as u64, s.samples * 2);
        assert!(out.len() > rate as usize / 4, "{rate}: only {} samples", out.len());
        let tail = &out[4096..];
        assert_eq!(strongest(tail, 0, rate, &[1000.0, 1500.0]), 1000.0, "{rate}");
        assert_eq!(strongest(tail, 1, rate, &[1000.0, 1500.0]), 1500.0, "{rate}");
    }
}

/// The LHDC V5 encoder -> the LHDC V5 decoder at every rate, with the 2-byte
/// media payload header in front of the frames
#[test]
fn lhdcv5_packets_decode_to_the_tone() {
    use lhdcv5_sys::{LhdcV5Enc, ffi};
    for (rate, bits, sample_format, rate_byte, bits_byte) in [
        (44_100u32, 16u8, ffi::LHDCBT_SMPL_FMT_S16, 0x20u8, 0x04u8),
        (48_000u32, 16u8, ffi::LHDCBT_SMPL_FMT_S16, 0x10u8, 0x04u8),
        (96_000, 24, ffi::LHDCBT_SMPL_FMT_S24, 0x04, 0x02),
        (192_000, 24, ffi::LHDCBT_SMPL_FMT_S24, 0x01, 0x02),
    ] {
        let mut enc = LhdcV5Enc::new().unwrap();
        enc.init_encoder(rate, sample_format, ffi::LHDC_QUALITY_HIGH, 1003, ffi::LHDC_ENC_INTERVAL_20MS).unwrap();
        let block = enc.block_size().unwrap() as usize;
        let pcm = tone(rate as usize / 4, rate, 1000.0, 1500.0);
        // 16-bit: interleaved s16le; 24-bit: packed s24le (the top 24 bits of an i32)
        let bytes: Vec<u8> = if bits == 16 {
            pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
        } else {
            pcm.iter()
                .flat_map(|&s| {
                    let b = (i32::from(s) << 16).to_le_bytes();
                    [b[1], b[2], b[3]]
                })
                .collect()
        };
        let info = [0x3A, 0x05, 0, 0, 0x35, 0x4C, rate_byte, bits_byte, 0x11, 0, 0];
        let format = stream_format(CodecKind::LhdcV5, &info).unwrap();
        assert_eq!((format.rate, format.bits), (rate, bits));
        let mut dec = Decoder::new(&format).unwrap();
        let mut out = Vec::new();
        let mut buf = vec![0u8; 4096];
        let mut seq = 0u16;
        for chunk in bytes.chunks_exact(block * 2 * usize::from(bits) / 8) {
            let r = enc.encode(chunk, &mut buf).unwrap();
            if r.bytes > 0 {
                let mut payload = vec![((r.frames & 0x3F) << 2) as u8, seq as u8];
                payload.extend_from_slice(&buf[..r.bytes]);
                dec.decode(&rtp(seq, &payload), &mut out);
                seq += 1;
            }
        }
        let s = dec.stats();
        assert_eq!(s.errors, 0, "{rate}: {s:?}");
        assert!(s.frames > 20, "{rate}: {s:?}");
        assert_eq!(out.len() as u64, s.samples * 2);
        let tail = &out[4096..];
        assert_eq!(strongest(tail, 0, rate, &[1000.0, 1500.0]), 1000.0, "{rate}");
        assert_eq!(strongest(tail, 1, rate, &[1000.0, 1500.0]), 1500.0, "{rate}");
    }
}

#[test]
fn mono_becomes_both_sides() {
    let mut out = Vec::new();
    stereo_into(&[1, 2, 3], 1, &mut out);
    assert_eq!(out, [1, 1, 2, 2, 3, 3]);
    out.clear();
    stereo_into(&[1, 2, 3, 4, 5, 6], 3, &mut out);
    assert_eq!(out, [1, 2, 4, 5]);
}

#[test]
fn a_codec_without_a_decoder_has_none() {
    let format =
        StreamFormat { kind: CodecKind::AptxAdaptive, rate: 48_000, channels: 2, bits: 16, description: String::new() };
    assert!(Decoder::new(&format).is_err());
}

/// aptX HD packets of 96 groups (576 bytes) of the test tone, as RTP
/// packets, each with `lead` in front of its frames
fn aptx_hd_packets(lead: &[u8]) -> Vec<Vec<u8>> {
    let payloads = aptx_payloads(true).into_iter().enumerate();
    payloads.map(|(i, p)| rtp(i as u16, &[lead, &p].concat())).collect()
}

/// The test tone in aptX or aptX HD, 96 groups in each
fn aptx_payloads(hd: bool) -> Vec<Vec<u8>> {
    let mut enc = openaptx_sys::AptxContext::new(hd).unwrap();
    let bytes = 96 * openaptx_sys::encoded_group_bytes(hd);
    let pcm = tone(48_000 / 2, 48_000, 1000.0, 1500.0);
    // Packed 24-bit little-endian, left then right
    let packed: Vec<u8> = pcm.iter().flat_map(|&s| [0, (s & 0xFF) as u8, (s >> 8) as u8]).collect();
    let chunks = packed.as_chunks::<{ 96 * openaptx_sys::PCM_GROUP_BYTES }>().0.iter();
    chunks
        .map(|chunk| {
            let mut out = vec![0u8; bytes];
            let (_, n) = enc.encode(chunk, &mut out);
            assert_eq!(n, bytes);
            out
        })
        .collect()
}

fn decode_all(format: &StreamFormat, packets: &[Vec<u8>]) -> (Vec<i16>, DecodeStats) {
    let mut dec = Decoder::new(format).unwrap();
    let mut out = Vec::new();
    for p in packets {
        dec.decode(p, &mut out);
    }
    (out, dec.stats())
}

#[test]
fn aptx_hd_with_a_byte_before_its_frames_decodes_as_without_it() {
    let format = stream_format(CodecKind::AptxHd, &[0xD7, 0, 0, 0, 0x24, 0, 0x12, 0, 0, 0, 0]).unwrap();
    let (plain, plain_stats) = decode_all(&format, &aptx_hd_packets(&[]));
    // Whole groups: decoded as they are, the tone on both sides
    assert_eq!(plain_stats.errors, 0, "{plain_stats:?}");
    assert!(plain.len() > 48_000 / 2);
    assert_eq!(strongest(&plain[4096..], 0, 48_000, &[1000.0, 1500.0]), 1000.0);
    assert_eq!(strongest(&plain[4096..], 1, 48_000, &[1000.0, 1500.0]), 1500.0);
    // One 0x00 in front (a USB dongle, 589-byte packets): the same PCM
    let (led, led_stats) = decode_all(&format, &aptx_hd_packets(&[0]));
    assert_eq!(led_stats.errors, 0, "{led_stats:?}");
    assert_eq!(led, plain);
}

/// Numbers that look random and are the same on every run (xorshift)
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 16) as usize % n.max(1)
    }
}

/// A stream format of each kind the tool decodes, and good packets of it
fn good_streams() -> Vec<(StreamFormat, Vec<Vec<u8>>)> {
    let format = |kind: CodecKind, tail: &[u8]| {
        let mut info = kind.vendor_ids().first().map_or(Vec::new(), |&(v, c)| codec::caps::vendor_header(v, c));
        info.extend_from_slice(tail);
        stream_format(kind, &info).unwrap()
    };
    let pcm = tone(48_000 / 10, 48_000, 1000.0, 1500.0);
    let mut streams = Vec::new();

    for (channel_mode, subbands, bitpool) in [
        (ChannelMode::Mono, 8, 31),
        (ChannelMode::DualChannel, 8, 47),
        (ChannelMode::Stereo, 4, 35),
        (ChannelMode::JointStereo, 4, 35),
        (ChannelMode::JointStereo, 8, 53),
    ] {
        let config = SbcConfig {
            sample_rate: 48_000,
            channel_mode,
            blocks: 16,
            subbands,
            allocation: Allocation::Loudness,
            bitpool,
        };
        let mut enc = SbcFrameEncoder::new(config).unwrap();
        let mut frame = vec![0u8; enc.max_frame_len()];
        let frames: Vec<Vec<u8>> = pcm
            .chunks_exact(enc.pcm_samples())
            .map(|f| {
                let n = enc.encode(f, &mut frame).unwrap();
                frame[..n].to_vec()
            })
            .collect();
        let packets = frames.chunks(3);
        let sbc =
            packets.clone().enumerate().map(|(i, f)| rtp(i as u16, &[&[f.len() as u8], &f.concat()[..]].concat()));
        streams.push((format(CodecKind::Sbc, &[0x11, 0x15, 2, 53]), sbc.collect()));
        streams.push((format(CodecKind::FastStream, &[1, 1]), packets.map(|f| f.concat()).collect()));
    }

    let mut enc = opus_sys::OpusEnc::new(48_000, 2, opus_sys::ffi::OPUS_APPLICATION_AUDIO).unwrap();
    let mut buf = vec![0u8; 1500];
    let opus: Vec<Vec<u8>> = pcm
        .as_chunks::<{ 960 * 2 }>()
        .0
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let n = enc.encode(f, &mut buf).unwrap();
            rtp(i as u16, &[&[1], &buf[..n]].concat())
        })
        .collect();
    streams.push((format(CodecKind::Opus, &[0x92]), opus.clone()));
    streams.push((format(CodecKind::Opus, &[0x91]), opus));

    streams.push((format(CodecKind::Aptx, &[0x12]), aptx_payloads(false)));
    streams.push((format(CodecKind::AptxHd, &[0x12, 0, 0, 0, 0]), aptx_hd_packets(&[])));

    for (rate, bitrate, tail) in [(48_000, 192_000, 0x10), (48_000, 256_000, 0x04), (96_000, 584_000, 0x02)] {
        let mut enc = ssc_sys::SscEnc::new(rate).unwrap();
        let mut frame = [0u8; ssc_sys::MAX_FRAME_BYTES];
        let packets = pcm.as_chunks::<{ ssc_sys::FRAME_SAMPLES * 2 }>().0.iter().enumerate().map(|(i, f)| {
            let n = enc.encode(f, bitrate, &mut frame).unwrap();
            rtp(i as u16, &frame[..n])
        });
        let packets = packets.collect();
        streams.push((format(CodecKind::Ssc, &[tail]), packets));
    }

    // LATM: codec's own AAC encoder
    let aac = format(CodecKind::Aac, &[0x80, 0x00, 0x84, 0x84, 0xE2, 0x00]);
    let packets = aac_packets(&pcm);
    streams.push((aac, packets));

    // LHDC V5: the encoder's frames behind the 2-byte media payload header
    let mut enc = lhdcv5_sys::LhdcV5Enc::new().unwrap();
    enc.init_encoder(
        48_000,
        lhdcv5_sys::ffi::LHDCBT_SMPL_FMT_S16,
        lhdcv5_sys::ffi::LHDC_QUALITY_HIGH,
        1003,
        lhdcv5_sys::ffi::LHDC_ENC_INTERVAL_20MS,
    )
    .unwrap();
    let block = enc.block_size().unwrap() as usize;
    let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut buf = vec![0u8; 4096];
    let mut packets = Vec::new();
    for chunk in bytes.chunks_exact(block * 2 * 2) {
        let r = enc.encode(chunk, &mut buf).unwrap();
        if r.bytes > 0 {
            let mut payload = vec![((r.frames & 0x3F) << 2) as u8, packets.len() as u8];
            payload.extend_from_slice(&buf[..r.bytes]);
            packets.push(rtp(packets.len() as u16, &payload));
        }
    }
    streams.push((format(CodecKind::LhdcV5, &[0x10, 0x04, 0x11, 0, 0]), packets));

    // LHDC V5 24-bit: the decoder's 32-bit container path
    let mut enc = lhdcv5_sys::LhdcV5Enc::new().unwrap();
    enc.init_encoder(
        48_000,
        lhdcv5_sys::ffi::LHDCBT_SMPL_FMT_S24,
        lhdcv5_sys::ffi::LHDC_QUALITY_HIGH,
        1003,
        lhdcv5_sys::ffi::LHDC_ENC_INTERVAL_20MS,
    )
    .unwrap();
    let block = enc.block_size().unwrap() as usize;
    let bytes: Vec<u8> = pcm
        .iter()
        .flat_map(|&s| {
            let b = (i32::from(s) << 16).to_le_bytes();
            [b[1], b[2], b[3]]
        })
        .collect();
    let mut packets = Vec::new();
    for chunk in bytes.chunks_exact(block * 2 * 3) {
        let r = enc.encode(chunk, &mut buf).unwrap();
        if r.bytes > 0 {
            let mut payload = vec![((r.frames & 0x3F) << 2) as u8, packets.len() as u8];
            payload.extend_from_slice(&buf[..r.bytes]);
            packets.push(rtp(packets.len() as u16, &payload));
        }
    }
    streams.push((format(CodecKind::LhdcV5, &[0x10, 0x02, 0x11, 0, 0]), packets));

    // LDAC: libldac frames behind the 1-byte media payload header
    let mut enc = ldac_sys::LdacBt::new().unwrap();
    enc.init_encode(
        679,
        ldac_sys::ffi::LDACBT_EQMID_HQ,
        ldac_sys::ffi::LDACBT_CHANNEL_MODE_STEREO,
        ldac_sys::SampleFormat::S16,
        48_000,
    )
    .unwrap();
    let mut buf = vec![0u8; ldac_sys::ffi::LDACBT_ENC_STREAM_BUF_SZ];
    let mut packets = Vec::new();
    for chunk in pcm.as_chunks::<{ ldac_sys::ffi::LDACBT_ENC_LSU * 2 }>().0 {
        let o = enc.encode_i16(chunk, &mut buf).unwrap();
        if o.bytes > 0 {
            let mut payload = vec![(o.frames & 0x0F) as u8];
            payload.extend_from_slice(&buf[..o.bytes]);
            packets.push(rtp(packets.len() as u16, &payload));
        }
    }
    streams.push((format(CodecKind::Ldac, &[0x10, 0x01]), packets));
    streams
}

/// The AAC encoder's packets of `pcm`, 48 kHz stereo
fn aac_packets(pcm: &[i16]) -> Vec<Vec<u8>> {
    let config = codec::EncoderConfig {
        sample_rate: 48_000,
        channels: 2,
        quality: codec::Quality::High,
        mtu: 1000,
        bits_per_sample: 16,
        abr: false,
        peer: codec::PeerParams::default(),
    };
    let mut enc = codec::create(CodecKind::Aac, &config).unwrap();
    let mut buf = vec![0u8; enc.max_output_bytes()];
    let mut packets = Vec::new();
    for f in pcm.chunks_exact(enc.pcm_frames_per_encode() * 2) {
        let n = enc.encode(codec::Pcm::I16(f), &mut buf).unwrap().bytes;
        if n > 0 {
            packets.push(rtp(packets.len() as u16, &buf[..n]));
        }
    }
    packets
}

/// Makes the checksum of the SBC frame at the start of a packet right
/// (behind the RTP header, `head`, with or without a frame count), so that
/// the damage gets past the decoder's check of it
fn repair_sbc_checksum(p: &mut [u8], head: usize) {
    for at in [head, head + 1] {
        let Some(f) = p.get_mut(at..).filter(|f| f.len() > 24 && f[0] == 0x9C) else { continue };
        let (mode, subbands) = (f[1] >> 2 & 3, if f[1] & 1 != 0 { 8 } else { 4 });
        let side = 4 * subbands * if mode == 0 { 1 } else { 2 } + if mode == 3 { subbands } else { 0 };
        let mut crc = 0x0Fu8;
        for i in (8..24).chain(32..32 + side) {
            let top = crc >> 7 ^ (f[i / 8] >> (7 - i % 8) & 1);
            crc = crc << 1 ^ if top != 0 { 0x1D } else { 0 };
        }
        f[3] = crc;
    }
}

/// Packets come from the other device: whatever is in them, the decoders
/// take or refuse them. Each packet is its own allocation, so
/// AddressSanitizer sees a read past its end.
#[test]
fn damaged_packets_do_not_harm_the_decoders() {
    let rounds = std::env::var("BLUECASTER_DAMAGE_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(150);
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
    for (format, good) in good_streams() {
        let (clean, stats) = decode_all(&format, &good);
        assert!(!clean.is_empty(), "{}: {stats:?}", format.description);
        let mut dec = Decoder::new(&format).unwrap();
        let mut out = Vec::new();
        for round in 0..rounds {
            let mut p = good[noise.below(good.len())].clone();
            let head = if format.has_rtp() { 12 } else { 0 };
            match round % 5 {
                // Good, so that the decoder's state is a playing stream's
                0 => {}
                // Bits flipped anywhere behind the RTP header
                1 => {
                    for _ in 0..=noise.below(8) {
                        let at = head + noise.below(p.len() - head);
                        p[at] ^= 1 << noise.below(8);
                    }
                }
                // Cut short
                2 => p.truncate(noise.below(p.len() + 1)),
                // The frame's first bytes kept, the rest noise
                3 => {
                    let keep = head + noise.below(8);
                    p.iter_mut().skip(keep).for_each(|b| *b = noise.next() as u8);
                }
                // Noise only, the RTP header included
                _ => {
                    let len = noise.below(700);
                    p = (0..len).map(|_| noise.next() as u8).collect();
                }
            }
            repair_sbc_checksum(&mut p, head);
            out.clear();
            dec.decode(&p.into_boxed_slice(), &mut out);
            assert_eq!(out.len() % 2, 0);
        }
        // A good stream still plays
        let errors = dec.stats().errors;
        for p in &good {
            dec.decode(p, &mut out);
        }
        assert!(dec.stats().frames > 0, "{}: {errors} errors", format.description);
    }
}
