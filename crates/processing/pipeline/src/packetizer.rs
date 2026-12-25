//! Packs codec frames into A2DP media payloads, as the codec's
//! [`PacketRules`] say (each codec family's crate has its own; the encoder
//! hands them out with [`codec::Encoder::packet_rules`]).
//!
//! Frames are collected until the next would not fit the payload size or
//! the rules' frame limit; each round of the encode thread ends with a
//! flush, so a packet never waits for the next round (as v1). Rules may ask
//! for each encoder output to go out as a packet of its own, for packets
//! that go out only when full ([`Packetizer::end_round`]), or allow packets
//! held back until full ([`Packetizer::set_fill`]). The rules write each
//! packet's media payload header and give its RTP timestamp.

use codec::{PacketLayout, PacketRules, PacketState, PayloadLimits};
use media_queue::media::{MAX_MEDIA_PACKET_SIZE, MediaPacket, RTP_HEADER_SIZE};

/// Where a stream's packets are when one packetizer hands over to the next
/// (a new encoder on the same stream): the next RTP timestamp and the
/// codec's packet state (a sequence number, a packet count) go on from
/// there
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Continuation {
    pub timestamp: u32,
    pub state: PacketState,
}

pub struct Packetizer {
    rules: Box<dyn PacketRules>,
    /// The rules' facts, read once
    layout: PacketLayout,
    header: usize,
    /// Largest codec data per packet (header excluded)
    max_raw: usize,
    packet: MediaPacket,
    frames: u32,
    first_ts: u32,
    /// Packets go out full, not at each round's end
    fill: bool,
    /// The last encoder output's size and frames (what the next one takes)
    last_output: (usize, u32),
}

/// Codec data that fits one media payload of `mtu` bytes (RTP header
/// excluded) by `rules`
pub fn max_raw(rules: &dyn PacketRules, mtu: u16, sample_rate: u32) -> usize {
    rules.max_payload(PayloadLimits {
        mtu,
        sample_rate,
        rtp_header: RTP_HEADER_SIZE,
        max_packet: MAX_MEDIA_PACKET_SIZE,
    })
}

impl Packetizer {
    pub fn new(rules: Box<dyn PacketRules>, mtu: u16, sample_rate: u32) -> Packetizer {
        let layout = rules.layout();
        let header = layout.header_len;
        let max_raw = max_raw(&*rules, mtu, sample_rate).min(MAX_MEDIA_PACKET_SIZE - header);
        tracing::debug!(
            "packetizer: mtu {mtu}, {sample_rate} Hz, media header {header} bytes, up to {max_raw} codec bytes per \
             packet, rtp {}, {}",
            layout.rtp,
            if layout.one_output_per_packet {
                "one encoder output per packet"
            } else {
                "frames merged up to the limit"
            }
        );
        Packetizer {
            rules,
            layout,
            header,
            max_raw,
            packet: MediaPacket { len: header as u16, rtp: layout.rtp, ..Default::default() },
            frames: 0,
            first_ts: 0,
            fill: false,
            last_output: (0, 0),
        }
    }

    /// Adaptive bit rate steps once per packet sent, not every 100 ms
    pub fn abr_per_packet(&self) -> bool {
        self.layout.abr_per_packet
    }

    /// Packets as full as the payload takes rather than sent at each
    /// round's end, when the rules allow it (SBC). Fewer, larger packets: a
    /// link whose largest packet is a 2-DH5 (no 3 Mbps EDR) carries two
    /// streams at once only so; a round's small packet of ~370 bytes takes a
    /// 2-DH5's air time anyway.
    pub fn set_fill(&mut self, fill: bool) {
        let fill = fill && self.layout.may_fill;
        if fill != self.fill {
            tracing::debug!("packetizer: {} packets", if fill { "full" } else { "per round" });
        }
        self.fill = fill;
    }

    /// Where this packetizer's packets are, with `timestamp` the next
    /// encoder output's; for the next packetizer of the stream
    /// ([`Packetizer::resume`]). Frames collected and not sent go: the next
    /// packet takes their timestamp.
    pub fn continuation(&self, timestamp: u32) -> Continuation {
        let timestamp = if self.frames > 0 { self.first_ts } else { timestamp };
        Continuation { timestamp, state: self.rules.state() }
    }

    /// Goes on from another packetizer's packets of the same stream
    pub fn resume(&mut self, c: Continuation) {
        self.rules.set_state(c.state);
    }

    pub fn reset(&mut self) {
        self.packet.len = self.header as u16;
        self.frames = 0;
        self.rules.set_state(PacketState::default());
    }

    fn raw_len(&self) -> usize {
        self.packet.len as usize - self.header
    }

    /// Adds one encoder output (`frames` codec frames whose first sample has
    /// RTP timestamp `timestamp`); returns the packets sent through `send`
    pub fn push(&mut self, data: &[u8], frames: u32, timestamp: u32, send: &mut dyn FnMut(&MediaPacket)) -> u32 {
        let mut sent = 0;
        // The rules' frame limit (a 4-bit frame count: 15)
        let count_full = self.frames.saturating_add(frames) > self.layout.max_frames;
        if (self.raw_len() + data.len() > self.max_raw || count_full) && self.frames > 0 {
            sent += self.flush(send);
        }
        if self.frames == 0 && self.raw_len() == 0 {
            self.first_ts = timestamp;
        }
        self.last_output = (data.len(), frames);
        let at = self.packet.len as usize;
        if at + data.len() <= MAX_MEDIA_PACKET_SIZE {
            self.packet.data[at..at + data.len()].copy_from_slice(data);
            self.packet.len += data.len() as u16;
            self.frames += frames;
        } else {
            tracing::debug!(
                "packetizer: {} byte encoder output dropped, larger than a packet ({} free)",
                data.len(),
                MAX_MEDIA_PACKET_SIZE - at
            );
        }
        if self.layout.one_output_per_packet {
            sent += self.flush(send);
        }
        sent
    }

    /// The end of an encode round: sends what is collected, except a packet
    /// with room for more frames when the rules send only full ones (or
    /// [`Packetizer::set_fill`] holds it); returns the packets sent (0 or 1)
    pub fn end_round(&mut self, send: &mut dyn FnMut(&MediaPacket)) -> u32 {
        if self.layout.whole_packets && self.raw_len() < self.max_raw {
            return 0;
        }
        // Room for another output like the last: it waits for it
        let (bytes, frames) = self.last_output;
        if self.fill
            && self.raw_len() + bytes <= self.max_raw
            && self.frames.saturating_add(frames) <= self.layout.max_frames
        {
            return 0;
        }
        self.flush(send)
    }

    /// Sends what is collected; returns the packets sent (0 or 1)
    pub fn flush(&mut self, send: &mut dyn FnMut(&MediaPacket)) -> u32 {
        if self.frames == 0 {
            return 0;
        }
        self.packet.timestamp =
            self.rules.finish_packet(&mut self.packet.data[..self.header], self.frames, self.first_ts);
        self.packet.marker = self.packet.rtp && codec::dev::overrides().rtp_marker;
        tracing::trace!(
            "packetizer: packet timestamp {}, {} frames, {} bytes, header {:02x?}",
            self.packet.timestamp,
            self.frames,
            self.packet.len,
            &self.packet.data[..self.header]
        );
        send(&self.packet);
        self.packet.len = self.header as u16;
        self.frames = 0;
        1
    }
}

/// Packet rules for tests that need no codec
#[cfg(test)]
pub(crate) mod test_rules {
    use codec::{PacketLayout, PacketRules, PacketState, PayloadLimits};

    /// `layout`'s packets of codec data up to the MTU less the header; the
    /// header's first byte counts the frames, its second the packets
    /// (state carried); the RTP timestamp is the first frame's
    pub struct TestRules {
        pub layout: PacketLayout,
        pub packets: u8,
    }

    impl TestRules {
        /// One encoder output per packet behind a 1-byte frame count, RTP
        pub fn one_output() -> TestRules {
            TestRules::with(PacketLayout {
                rtp: true,
                header_len: 1,
                one_output_per_packet: true,
                max_frames: 15,
                may_fill: false,
                whole_packets: false,
                abr_per_packet: false,
            })
        }

        pub fn with(layout: PacketLayout) -> TestRules {
            TestRules { layout, packets: 0 }
        }
    }

    impl PacketRules for TestRules {
        fn layout(&self) -> PacketLayout {
            self.layout
        }

        fn max_payload(&self, limits: PayloadLimits) -> usize {
            limits.mtu as usize - self.layout.header_len
        }

        fn finish_packet(&mut self, header: &mut [u8], frames: u32, timestamp: u32) -> u32 {
            if let Some(h) = header.first_mut() {
                *h = frames as u8;
            }
            if let Some(h) = header.get_mut(1) {
                *h = self.packets;
            }
            self.packets = self.packets.wrapping_add(1);
            timestamp
        }

        fn state(&self) -> PacketState {
            PacketState::new(u32::from(self.packets))
        }

        fn set_state(&mut self, state: PacketState) {
            self.packets = state.get() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_rules::TestRules;
    use super::*;
    use codec::{CodecKind, EncoderConfig, EncoderError, PeerParams, Quality};

    /// The packet rules of `kind`'s encoder, as the encode thread gets them;
    /// None when this build has no `kind` (crate codec's features, as the
    /// workspace's crates turn them on)
    fn rules(kind: CodecKind) -> Option<Box<dyn PacketRules>> {
        let bits = if matches!(kind, CodecKind::Ldac | CodecKind::AptxHd | CodecKind::LhdcV5 | CodecKind::AptxAdaptive)
        {
            24
        } else {
            16
        };
        let config = EncoderConfig {
            sample_rate: 48000,
            channels: 2,
            quality: Quality::High,
            mtu: 1011,
            bits_per_sample: bits,
            abr: false,
            peer: PeerParams::default(),
        };
        match codec::create(kind, &config) {
            Ok(encoder) => Some(encoder.packet_rules()),
            Err(EncoderError::NotAvailable(_)) => {
                eprintln!("{kind} is not built in: not tested");
                None
            }
            Err(e) => panic!("{kind}: {e}"),
        }
    }

    fn packetizer(kind: CodecKind, mtu: u16, sample_rate: u32) -> Option<Packetizer> {
        rules(kind).map(|r| Packetizer::new(r, mtu, sample_rate))
    }

    /// SBC and its kin are always built in
    fn sbc(kind: CodecKind, mtu: u16, sample_rate: u32) -> Packetizer {
        packetizer(kind, mtu, sample_rate).unwrap()
    }

    fn raw(kind: CodecKind, mtu: u16, sample_rate: u32) -> Option<usize> {
        rules(kind).map(|r| max_raw(&*r, mtu, sample_rate))
    }

    #[test]
    fn sbc_frames_fill_the_mtu() {
        // 119-byte SBC frames (48k joint stereo bitpool 53), mtu 679: 5 fit
        let mut p = sbc(CodecKind::Sbc, 679, 48000);
        let mut out = Vec::new();
        let frame = [0x9Cu8; 119];
        let mut ts = 0;
        for _ in 0..12 {
            p.push(&frame, 1, ts, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
            ts += 128;
        }
        p.flush(&mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].0[0], 5);
        assert_eq!(out[0].0.len(), 1 + 5 * 119);
        assert_eq!(out[1].1, 5 * 128);
        assert_eq!(out[2].0[0], 2);
    }

    #[test]
    fn full_packets_wait_past_the_rounds_end() {
        // Rounds of three 119-byte frames, mtu 667: per round, a packet of
        // three; filled, packets of five
        let frame = [0x9Cu8; 119];
        let sizes = |fill: bool| {
            let mut p = sbc(CodecKind::Sbc, 667, 48000);
            p.set_fill(fill);
            let mut out = Vec::new();
            let mut ts = 0;
            for _ in 0..10 {
                for _ in 0..3 {
                    p.push(&frame, 1, ts, &mut |pk| out.push(pk.payload()[0]));
                    ts += 128;
                }
                p.end_round(&mut |pk| out.push(pk.payload()[0]));
            }
            out
        };
        assert_eq!(sizes(false), vec![3; 10]);
        assert_eq!(sizes(true), vec![5; 6]);
        // Other codecs are not held
        if let Some(mut p) = packetizer(CodecKind::Aac, 667, 48000) {
            p.set_fill(true);
            assert!(!p.fill);
        }
    }

    #[test]
    fn sbc_xq_frames_fill_the_mtu() {
        // 200-byte SBC XQ frames (44.1k dual channel bitpool 47): 5 in 1023,
        // with SBC's media payload header and RTP
        let mut p = sbc(CodecKind::SbcXq, 1023, 44100);
        let mut out = Vec::new();
        for i in 0..6 {
            p.push(&[0x9Cu8; 200], 1, i * 128, &mut |pk| out.push((pk.payload().to_vec(), pk.rtp)));
        }
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].0[0], out[0].0.len(), out[0].1), (5, 1 + 5 * 200, true));
    }

    #[test]
    fn sbc_frames_of_changing_length_share_a_packet() {
        // SBC ABR changes the bitpool between frames: 119-byte frames
        // (bitpool 53), then 115 (51) and 51 (19) bytes, mtu 679 (678 bytes
        // of frames)
        let mut p = sbc(CodecKind::Sbc, 679, 48000);
        let mut out = Vec::new();
        let mut ts = 0;
        let mut push = |p: &mut Packetizer, len: usize, bitpool: u8, out: &mut Vec<(Vec<u8>, u32)>| {
            let mut frame = vec![0u8; len];
            frame[0] = 0x9C;
            frame[2] = bitpool;
            p.push(&frame, 1, ts, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
            ts += 128;
        };
        for _ in 0..3 {
            push(&mut p, 119, 53, &mut out);
        }
        for _ in 0..2 {
            push(&mut p, 115, 51, &mut out);
        }
        // 3 * 119 + 2 * 115 = 587: one more 115 does not fit, a 51 does
        push(&mut p, 51, 19, &mut out);
        assert!(out.is_empty());
        push(&mut p, 115, 51, &mut out);
        p.flush(&mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
        assert_eq!(out.len(), 2);
        let (first, ts0) = &out[0];
        assert_eq!((first[0], first.len(), *ts0), (6, 1 + 3 * 119 + 2 * 115 + 51, 0));
        // Each frame keeps its own header and bitpool
        let starts = [0, 119, 238, 357, 472, 587].map(|o| 1 + o);
        let bitpools: Vec<u8> = starts.iter().map(|&o| first[o + 2]).collect();
        assert!(starts.iter().all(|&o| first[o] == 0x9C));
        assert_eq!(bitpools, [53, 53, 53, 51, 51, 19]);
        assert_eq!((out[1].0[0], out[1].0.len(), out[1].1), (1, 1 + 115, 6 * 128));
    }

    #[test]
    fn faststream_packets_are_three_frames() {
        assert_eq!(raw(CodecKind::FastStream, 1023, 48000), Some(216));
        let mut p = sbc(CodecKind::FastStream, 1023, 48000);
        let mut out = Vec::new();
        // Rounds of 3.75 frames (10 ms at 48 kHz): never a partial packet
        for round in 0..8u32 {
            let frames = if round % 4 == 3 { 3 } else { 4 };
            for _ in 0..frames {
                p.push(&[0x9Cu8; 72], 1, 0, &mut |pk| out.push((pk.payload().len(), pk.rtp)));
            }
            p.end_round(&mut |pk| out.push((pk.payload().len(), pk.rtp)));
        }
        // 30 frames: 10 packets of 216 bytes, no RTP, no header
        assert_eq!(out, vec![(216, false); 10]);
        // Other codecs flush at the end of every round
        let mut p = sbc(CodecKind::Sbc, 1023, 48000);
        p.push(&[0x9Cu8; 119], 1, 0, &mut |_| {});
        assert_eq!(p.end_round(&mut |_| {}), 1);
    }

    #[test]
    fn frame_count_fits_four_bits() {
        // Small mono SBC frames: 46 bytes, 22 would fit 1023 bytes
        let mut p = sbc(CodecKind::Sbc, 1023, 48000);
        let mut out = Vec::new();
        for i in 0..20 {
            p.push(&[0u8; 46], 1, i * 128, &mut |pk| out.push(pk.payload()[0]));
        }
        p.flush(&mut |pk| out.push(pk.payload()[0]));
        assert_eq!(out, vec![15, 5]);
    }

    #[test]
    fn lhdc_header_and_sequence() {
        let Some(mut p) = packetizer(CodecKind::LhdcV5, 1023, 48000) else { return };
        let mut out = Vec::new();
        p.push(&[1, 2, 3], 3, 0, &mut |pk| out.push(pk.payload().to_vec()));
        p.flush(&mut |pk| out.push(pk.payload().to_vec()));
        p.push(&[4], 1, 720, &mut |pk| out.push(pk.payload().to_vec()));
        p.flush(&mut |pk| out.push(pk.payload().to_vec()));
        assert_eq!(out[0], vec![3 << 2, 0, 1, 2, 3]);
        assert_eq!(out[1], vec![1 << 2, 1, 4]);
    }

    #[test]
    fn a_new_packetizer_goes_on_from_the_last_one() {
        // A new encoder on the same stream: LHDC V5's sequence number and
        // the RTP timestamp go on; frames collected and not sent give their
        // timestamp to the next packet
        let Some(mut p) = packetizer(CodecKind::LhdcV5, 1023, 48000) else { return };
        let mut out = Vec::new();
        p.push(&[1], 1, 0, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
        p.flush(&mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
        p.push(&[2], 1, 240, &mut |_| {});
        let c = p.continuation(480);
        assert_eq!(c.timestamp, 240);
        let mut next = packetizer(CodecKind::LhdcV5, 1023, 48000).unwrap();
        next.resume(c);
        next.push(&[3], 1, c.timestamp, &mut |_| {});
        next.flush(&mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
        assert_eq!(out[1], (vec![1 << 2, 1, 3], 240));
        // Nothing collected: the next encoder output's timestamp
        assert_eq!(next.continuation(720).timestamp, 720);
    }

    #[test]
    fn ssc_payloads_go_out_as_encoded() {
        // No media payload header; small frames are not merged
        let Some(mut p) = packetizer(CodecKind::Ssc, 660, 44100) else { return };
        let mut out = Vec::new();
        p.push(&[0xFF, 0xF0, 1], 1, 0, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp, pk.rtp)));
        p.push(&[0xFF, 0xE6, 2, 0xFF, 0xE6, 3], 2, 864, &mut |pk| {
            out.push((pk.payload().to_vec(), pk.timestamp, pk.rtp))
        });
        assert_eq!(p.flush(&mut |_| unreachable!()), 0);
        // The timestamp counts packets from 1, whatever their frames
        assert_eq!(out, vec![(vec![0xFF, 0xF0, 1], 1, true), (vec![0xFF, 0xE6, 2, 0xFF, 0xE6, 3], 2, true)]);
        // ... and starts over with the stream
        p.reset();
        out.clear();
        p.push(&[0xFF, 0xF0, 4], 1, 2592, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp, pk.rtp)));
        assert_eq!(out, vec![(vec![0xFF, 0xF0, 4], 1, true)]);
        assert_eq!(raw(CodecKind::Ssc, 660, 44100), Some(660));
    }

    #[test]
    fn opus_one_frame_per_packet() {
        // Small (low bit rate) Opus frames are not merged; Opus 05 the same
        for kind in [CodecKind::Opus, CodecKind::Opus05] {
            let Some(mut p) = packetizer(kind, 1011, 48000) else { continue };
            let mut out = Vec::new();
            p.push(&[0xFC, 1, 2], 1, 0, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
            p.push(&[0xFC, 3], 1, 960, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
            p.flush(&mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
            assert_eq!(out, vec![(vec![1, 0xFC, 1, 2], 0), (vec![1, 0xFC, 3], 960)], "{kind}");
            assert_eq!(raw(kind, 1011, 48000), Some(1010));
        }
    }

    #[test]
    fn aptx_adaptive_packets_go_out_as_encoded() {
        // The encoder's RTP header and codec packet, no media payload header,
        // no BTstack RTP header, one packet per output
        let Some(mut p) = packetizer(CodecKind::AptxAdaptive, 1011, 48000) else { return };
        let mut out = Vec::new();
        let rtp = [0x80, 0x60, 0, 7, 0, 0, 0x02, 0xA0, 0, 0, 0, 0xA3];
        let packet: Vec<u8> = rtp.iter().copied().chain([0x81, 0x00, 0xD0, 0xA1]).collect();
        p.push(&packet, 1, 0, &mut |pk| out.push((pk.payload().to_vec(), pk.rtp)));
        p.push(&packet, 1, 672, &mut |pk| out.push((pk.payload().to_vec(), pk.rtp)));
        assert_eq!(p.end_round(&mut |pk| out.push((pk.payload().to_vec(), pk.rtp))), 0);
        assert_eq!(out, vec![(packet.clone(), false), (packet, false)]);
        assert_eq!(raw(CodecKind::AptxAdaptive, 1011, 48000), Some(1023));
    }

    #[test]
    fn aac_one_frame_per_packet() {
        // Small AAC frames (silence) are not merged into one packet
        let Some(mut p) = packetizer(CodecKind::Aac, 660, 48000) else { return };
        let mut out = Vec::new();
        p.push(&[0x47, 1, 2], 1, 0, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
        p.push(&[0x47, 3], 1, 1024, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
        p.flush(&mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
        assert_eq!(out, vec![(vec![0x47, 1, 2], 0), (vec![0x47, 3], 1024)]);
    }

    #[test]
    fn aptx_ll_packets_are_short_and_whole_frames() {
        let Some(aptx) = rules(CodecKind::Aptx) else { return };
        assert_eq!(raw(CodecKind::AptxLl, 1023, 48000), Some(360));
        assert_eq!(max_raw(&*aptx, 1023, 48000), 1032);
        assert_eq!(max_raw(&*aptx, 1679, 48000), 1688);
        assert!(!aptx.layout().rtp);
    }

    #[test]
    fn rules_state_goes_on_and_starts_over() {
        // Without a codec: the rules' header and state, one output per packet
        let mut p = Packetizer::new(
            Box::new(TestRules::with(PacketLayout { header_len: 2, ..TestRules::one_output().layout })),
            100,
            48000,
        );
        let mut out = Vec::new();
        p.push(&[7, 7], 2, 0, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp, pk.rtp)));
        p.push(&[8], 1, 256, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp, pk.rtp)));
        assert_eq!(out, vec![(vec![2, 0, 7, 7], 0, true), (vec![1, 1, 8], 256, true)]);
        let c = p.continuation(384);
        assert_eq!(c, Continuation { timestamp: 384, state: PacketState::new(2) });
        let mut next = Packetizer::new(Box::new(TestRules::one_output()), 100, 48000);
        next.resume(c);
        assert_eq!(next.continuation(0).state, PacketState::new(2));
        next.reset();
        assert_eq!(next.continuation(0).state, PacketState::default());
        assert_eq!(max_raw(&TestRules::one_output(), 100, 48000), 99);
    }

    #[test]
    fn frames_merge_up_to_the_rules_limits() {
        // Frames merged: the payload size and the frame limit end a packet;
        // a fill the rules do not allow is ignored
        let layout = PacketLayout { one_output_per_packet: false, max_frames: 3, ..TestRules::one_output().layout };
        let mut p = Packetizer::new(Box::new(TestRules::with(layout)), 11, 48000);
        p.set_fill(true);
        assert!(!p.fill);
        let mut out = Vec::new();
        for i in 0..5 {
            p.push(&[i; 2], 1, u32::from(i) * 128, &mut |pk| out.push((pk.payload().to_vec(), pk.timestamp)));
        }
        assert_eq!(p.end_round(&mut |pk| out.push((pk.payload().to_vec(), pk.timestamp))), 1);
        assert_eq!(out, vec![(vec![3, 0, 0, 1, 1, 2, 2], 0), (vec![2, 3, 3, 4, 4], 384)]);
        // Whole packets only: a round's end keeps a packet with room left
        let layout = PacketLayout { whole_packets: true, ..layout };
        let mut p = Packetizer::new(Box::new(TestRules::with(layout)), 7, 48000);
        p.push(&[1; 2], 1, 0, &mut |_| {});
        assert_eq!(p.end_round(&mut |_| {}), 0);
        p.push(&[2; 4], 1, 128, &mut |_| {});
        assert_eq!(p.end_round(&mut |_| {}), 1);
    }
}
