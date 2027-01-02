//! Everything measured for one stream. Packets and times go in, a
//! [`Snapshot`] comes out: no Bluetooth and no clock here. Times are seconds
//! of any clock that never goes back.
//!
//! Counters grow over every start and suspend of the stream. The sequence
//! numbers and the model of the playout buffer begin anew with each start.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use serde::Serialize;

use crate::codecs::{Codec, Configuration, OPUS_RATE};
use crate::decode::{AacError, Decoder};
use crate::wav::{Format, WavFile};

/// The clock of the modelled sink follows the sender's this far. Enough for
/// any crystal, too little to hide lost audio: aptX, aptX LL and FastStream
/// have no sequence numbers, so a lost packet shows only as missing audio
const RATE_DEVIATION: f64 = 0.0005;
/// The modelled sink skips what is beyond this many times its buffer
const BUFFER_FACTOR: f64 = 2.0;
/// After this long without media the source has paused, as BlueCaster does
/// while the PC is silent. That is no fault of the radio
const PAUSE_S: f64 = 3.0;
/// A longer time between two packets is a long gap: the measure for trouble
/// on the radio
const LONG_GAP_S: f64 = 0.040;

/// How long an SBC frame is and what is in it, from its first three bytes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SbcFrame {
    pub length: usize,
    /// Of each channel
    pub samples: u64,
    pub rate: u32,
    pub channels: u16,
    pub dual_channel: bool,
}

/// None: no frame starts here
pub fn sbc_frame(bytes: &[u8]) -> Option<SbcFrame> {
    let [0x9C, settings, bitpool, ..] = *bytes else { return None };
    let bits = |shift: u8| usize::from(settings >> shift & 3);
    let (rate, blocks, mode) = ([16000, 32000, 44100, 48000][bits(6)], 4 * (bits(4) + 1), bits(2));
    let subbands = if settings & 1 != 0 { 8 } else { 4 };
    let channels = if mode == 0 { 1 } else { 2 };
    let sound = blocks * usize::from(bitpool);
    // Mono and dual channel have a bitpool for each channel; joint stereo
    // has a bit more for each subband
    let sound = match mode {
        0 | 1 => channels * sound,
        2 => sound,
        _ => subbands + sound,
    };
    Some(SbcFrame {
        length: 4 + subbands * channels / 2 + sound.div_ceil(8),
        samples: (blocks * subbands) as u64,
        rate,
        channels: channels as u16,
        dual_channel: mode == 1,
    })
}

/// The samples of each channel in an Opus packet (RFC 6716, 3.1). None: it is
/// malformed
pub fn opus_samples(packet: &[u8]) -> Option<u64> {
    let first = *packet.first()?;
    let config = usize::from(first >> 3);
    // In samples at 48 kHz
    let frame = match config {
        0..12 => [480, 960, 1920, 2880][config & 3],
        12..16 => [480, 960][config & 1],
        _ => [120, 240, 480, 960][config & 3],
    };
    let frames = match first & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u64::from(packet.get(1)? & 0x3F),
    };
    let longest = u64::from(OPUS_RATE) * 120 / 1000;
    (frames > 0 && frames * frame <= longest).then_some(frames * frame)
}

/// A number with this many decimals
pub fn rounded(value: f64, decimals: usize) -> f64 {
    format!("{value:.decimals$}").parse().expect("it was a number")
}

fn ms(seconds: f64) -> f64 {
    rounded(seconds * 1000.0, 1)
}

/// The statistics at one time, as BlueCaster reads them
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snapshot {
    pub id: u32,
    pub codec: &'static str,
    pub config: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub rtp: bool,
    pub decoding: bool,
    pub mtu: u16,
    pub starts: u32,
    pub packets: u64,
    pub bytes: u64,
    pub frames: u64,
    pub audio_ms: f64,
    pub lost: u64,
    pub late: u64,
    pub ts_errors: u64,
    pub frame_errors: u64,
    pub decode_errors: u64,
    pub underruns: u64,
    pub underrun_ms: f64,
    pub overflows: u64,
    pub overflow_ms: f64,
    pub pauses: u64,
    pub pause_ms: f64,
    pub idle: bool,
    pub max_gap_ms: f64,
    pub long_gaps: u64,
    pub jitter_ms: f64,
    pub buffer_ms: Option<f64>,
    /// Since the snapshot before
    pub interval: Interval,
    /// What was wrong, and how often
    pub issues: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Interval {
    pub packets: u64,
    pub bytes: u64,
    pub max_gap_ms: f64,
}

/// The last packet in sequence
#[derive(Debug, Clone, Copy)]
struct Sequence {
    number: u16,
    time: u32,
    /// Those received before it
    samples: u64,
}

/// The model of a sink that plays what arrives
#[derive(Debug, Clone, Default)]
struct Playout {
    /// Samples received before it began
    start: u64,
    /// The last packet's time against the audio before its end
    transit: Option<f64>,
    /// When the audio in the buffer has been played
    end: Option<f64>,
    /// The sender's audio clock against this one, once it is measured
    rate: Option<f64>,
    /// The time and the audio from which the rate is measured
    reference: Option<(f64, f64)>,
    overflowing: bool,
    /// Audio received, in seconds
    received: f64,
}

pub struct StreamStats {
    id: u32,
    configuration: Configuration,
    buffer_s: f64,
    issues: BTreeMap<String, u64>,
    packets: u64,
    bytes: u64,
    frames: u64,
    samples: u64,
    lost: u64,
    late: u64,
    ts_errors: u64,
    frame_errors: u64,
    decode_errors: u64,
    underruns: u64,
    underrun_s: f64,
    overflows: u64,
    overflow_s: f64,
    pauses: u64,
    pause_s: f64,
    max_gap_s: f64,
    long_gaps: u64,
    jitter_s: f64,
    starts: u32,
    mtu: u16,
    decoder: Option<Decoder>,
    /// The AAC decoder found its first frame. It may miss it at first
    aac_found: bool,
    wav: Option<WavFile>,
    /// Since the last snapshot
    recent: (u64, u64, f64),
    sequence: Option<Sequence>,
    /// Of the first packet since the start or a pause, and of the last
    first_at: Option<f64>,
    last_at: Option<f64>,
    playout: Playout,
}

impl StreamStats {
    /// `wav`: where the decoded audio goes
    pub fn new(id: u32, configuration: Configuration, buffer_ms: u32, wav: Option<PathBuf>) -> StreamStats {
        let decoder = Decoder::new(&configuration);
        let mut stats = StreamStats::without_decoder(id, configuration, buffer_ms, wav);
        match decoder {
            Ok(decoder) => stats.decoder = decoder,
            Err(e) => stats.issue(format!("decoder: {e}")),
        }
        stats
    }

    fn without_decoder(id: u32, configuration: Configuration, buffer_ms: u32, wav: Option<PathBuf>) -> StreamStats {
        StreamStats {
            id,
            configuration,
            buffer_s: f64::from(buffer_ms) / 1000.0,
            issues: BTreeMap::new(),
            packets: 0,
            bytes: 0,
            frames: 0,
            samples: 0,
            lost: 0,
            late: 0,
            ts_errors: 0,
            frame_errors: 0,
            decode_errors: 0,
            underruns: 0,
            underrun_s: 0.0,
            overflows: 0,
            overflow_s: 0.0,
            pauses: 0,
            pause_s: 0.0,
            max_gap_s: 0.0,
            long_gaps: 0,
            jitter_s: 0.0,
            starts: 0,
            mtu: 0,
            decoder: None,
            aac_found: false,
            wav: wav.map(WavFile::new),
            recent: (0, 0, 0.0),
            sequence: None,
            first_at: None,
            last_at: None,
            playout: Playout::default(),
        }
    }

    pub fn configuration(&self) -> &Configuration {
        &self.configuration
    }

    pub fn is_decoding(&self) -> bool {
        self.decoder.is_some()
    }

    pub fn last_packet_at(&self) -> Option<f64> {
        self.last_at
    }

    /// The stream was started, or started again
    pub fn on_start(&mut self, mtu: u16) {
        self.starts += 1;
        self.mtu = mtu;
        self.sequence = None;
        (self.first_at, self.last_at) = (None, None);
        self.restart_playout();
    }

    fn restart_playout(&mut self) {
        self.playout = Playout { start: self.samples, ..Playout::default() };
    }

    fn issue(&mut self, what: impl Into<String>) {
        *self.issues.entry(what.into()).or_default() += 1;
    }

    fn frame_error(&mut self, what: impl Into<String>) {
        self.frame_errors += 1;
        self.issue(what);
    }

    /// A media packet that arrived at the time `at`
    pub fn on_packet(&mut self, at: f64, data: &[u8]) {
        let length = data.len() as u64;
        self.packets += 1;
        self.bytes += length;
        self.recent.0 += 1;
        self.recent.1 += length;
        self.gap(at);
        let mut payload = data;
        if self.configuration.has_rtp() {
            match self.rtp_payload(data) {
                Ok(range) => payload = &data[range],
                Err(why) => return self.issue(why),
            }
        }
        let before = self.samples;
        match self.configuration.codec {
            Codec::Sbc | Codec::SbcXq => self.sbc(payload),
            Codec::FastStream => self.faststream(payload),
            Codec::Opus => self.opus(payload),
            Codec::Aac => self.aac(payload),
            Codec::Aptx | Codec::AptxHd | Codec::AptxLl => self.aptx(payload),
            Codec::Ldac => self.ldac(payload),
        }
        if self.configuration.sample_rate != 0 {
            self.timing(at, self.seconds(self.samples - before));
        }
    }

    fn seconds(&self, samples: u64) -> f64 {
        samples as f64 / f64::from(self.configuration.sample_rate)
    }

    fn gap(&mut self, at: f64) {
        let Some(last) = self.last_at.replace(at) else {
            self.first_at = Some(at);
            return;
        };
        let gap = at - last;
        if gap > PAUSE_S {
            self.pauses += 1;
            self.pause_s += gap;
            self.issue(format!("source paused (no media for more than {PAUSE_S:.0} s)"));
            self.restart_playout();
            self.first_at = Some(at);
            return;
        }
        self.max_gap_s = self.max_gap_s.max(gap);
        self.recent.2 = self.recent.2.max(gap);
        self.long_gaps += u64::from(gap > LONG_GAP_S);
    }

    /// Where the payload of an RTP packet is (RFC 3550, 5.1)
    fn rtp_payload(&mut self, packet: &[u8]) -> Result<Range<usize>, &'static str> {
        let word = |at: usize| u16::from_be_bytes([packet[at], packet[at + 1]]);
        if packet.len() < 12 || packet[0] >> 6 != 2 {
            return Err("RTP: missing or invalid header");
        }
        let mut start = 12 + 4 * usize::from(packet[0] & 0x0F);
        if packet[0] & 0x10 != 0 {
            if packet.len() < start + 4 {
                return Err("RTP: truncated header extension");
            }
            start += 4 + 4 * usize::from(word(start + 2));
        }
        let padding = if packet[0] & 0x20 != 0 { packet[packet.len() - 1].into() } else { 0 };
        if packet.len() < start + padding {
            return Err("RTP: truncated packet");
        }
        let payload = start..packet.len() - padding;
        let number = word(2);
        let time = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
        if let Some(last) = self.sequence {
            match number.wrapping_sub(last.number).wrapping_sub(1) {
                0 => {
                    let sent = self.samples - last.samples;
                    if sent > 0 && u64::from(time.wrapping_sub(last.time)) != sent {
                        self.ts_errors += 1;
                        self.issue("RTP: timestamp step differs from the audio in the previous packet");
                    }
                }
                missing @ 1..0x8000 => {
                    self.lost += u64::from(missing);
                    self.issue("RTP: sequence gap (packets lost)");
                }
                _ => {
                    self.late += 1;
                    self.issue("RTP: late or duplicated packet");
                    // It counts, but the sequence goes on from the last one
                    return Ok(payload);
                }
            }
        }
        self.sequence = Some(Sequence { number, time, samples: self.samples });
        Ok(payload)
    }

    // --- The codecs' payloads

    fn write_wav(&mut self, pcm: &[u8], rate: u32, channels: u16, width: u16) {
        // Without a rate the configuration was not understood
        if let Some(wav) = self.wav.as_mut().filter(|_| rate != 0) {
            wav.write(pcm, Format { rate, channels, width });
        }
    }

    fn sbc(&mut self, payload: &[u8]) {
        let Some((&header, frames)) = payload.split_first() else {
            return self.issue("SBC: empty media payload");
        };
        if header & 0x80 != 0 {
            return self.issue("SBC: fragmented media payload (not analysed)");
        }
        if self.sbc_frames(frames, false) != usize::from(header & 0x0F) {
            self.issue("SBC: media payload header frame count differs from frames in packet");
        }
    }

    /// Without any header: up to three SBC frames, each filled up to an even
    /// length
    fn faststream(&mut self, payload: &[u8]) {
        const FRAMES: usize = 3;
        if payload.is_empty() {
            return self.issue("FastStream: empty media payload");
        }
        if self.sbc_frames(payload, true) > FRAMES {
            self.issue(format!("FastStream: more than {FRAMES} frames in a packet"));
        }
    }

    /// Checks and decodes a row of SBC frames; returns how many there were
    fn sbc_frames(&mut self, mut frames: &[u8], even: bool) -> usize {
        let what = self.configuration.codec.name();
        let mut count = 0;
        while !frames.is_empty() {
            let Some(header) = sbc_frame(frames) else {
                self.frame_error(format!("{what}: frame sync 0x9C not found where a frame should start"));
                break;
            };
            let Some(frame) = frames.get(..header.length) else {
                self.frame_error(format!("{what}: frame runs past the end of the packet"));
                break;
            };
            if header.rate != self.configuration.sample_rate {
                self.issue(format!("{what}: frame sampling frequency differs from configuration"));
            }
            if self.configuration.codec == Codec::SbcXq && !header.dual_channel {
                self.issue("SBC XQ: frame is not dual channel");
            }
            if let Some(Decoder::Sbc(decoder)) = &mut self.decoder {
                match decoder.decode(frame).map(<[u8]>::to_vec) {
                    Some(pcm) => self.write_wav(&pcm, header.rate, header.channels, 2),
                    None => {
                        self.decode_errors += 1;
                        self.issue(format!("{what}: decode error"));
                    }
                }
            }
            count += 1;
            self.frames += 1;
            self.samples += header.samples;
            let step = if even { header.length.next_multiple_of(2) } else { header.length };
            frames = frames.get(step..).unwrap_or_default();
        }
        count
    }

    /// One byte with the number of frames, which is always 1, then a packet
    fn opus(&mut self, payload: &[u8]) {
        let [header, packet @ ..] = payload else { return self.issue("Opus: empty media payload") };
        if packet.is_empty() {
            return self.issue("Opus: empty media payload");
        }
        if header & 0x0F != 1 {
            self.frame_error("Opus: media payload header frame count is not 1");
        }
        let Some(mut samples) = opus_samples(packet) else {
            return self.frame_error("Opus: invalid TOC / frame count");
        };
        let expected = u64::from(OPUS_RATE * self.configuration.opus_frame_ms / 1000);
        if expected != 0 && samples != expected {
            self.issue("Opus: packet duration differs from the configured frame duration");
        }
        self.frames += 1;
        if let Some(Decoder::Opus(decoder)) = &mut self.decoder {
            let channels = decoder.channels;
            match decoder.decode(packet) {
                Ok((pcm, decoded)) => {
                    samples = decoded;
                    self.write_wav(&pcm, OPUS_RATE, channels, 2);
                }
                Err(error) => {
                    self.decode_errors += 1;
                    self.issue(format!("Opus: decode error {error}"));
                }
            }
        }
        self.samples += samples;
    }

    /// One access unit for each packet
    fn aac(&mut self, payload: &[u8]) {
        const UNIT: u64 = 1024;
        self.frames += 1;
        let Some(Decoder::Aac(decoder)) = &mut self.decoder else {
            self.samples += UNIT;
            return;
        };
        let (frames, error) = decoder.decode(payload);
        if frames.is_empty() {
            self.samples += UNIT;
        }
        for frame in frames {
            self.aac_found = true;
            self.samples += frame.samples;
            self.write_wav(&frame.pcm, frame.rate, frame.channels, 2);
        }
        if let Some(error) = error.filter(|_| self.aac_found) {
            self.decode_errors += 1;
            self.issue(match error {
                AacError::Fill => "AAC: decoder fill failed".to_string(),
                AacError::Decode(error) => format!("AAC: decode error 0x{error:04X}"),
            });
        }
    }

    fn aptx(&mut self, payload: &[u8]) {
        let unit = if self.configuration.codec == Codec::AptxHd { 6 } else { 4 };
        if !payload.len().is_multiple_of(unit) {
            self.frame_error(format!("aptX: payload size is not a multiple of {unit} bytes"));
        }
        let units = (payload.len() / unit) as u64;
        self.frames += units;
        self.samples += units * 4;
        if let Some(Decoder::Aptx(decoder)) = &mut self.decoder {
            let audio = decoder.decode(payload);
            let (pcm, synced, dropped) = (audio.pcm.to_vec(), audio.synced, audio.dropped);
            if dropped != 0 {
                self.decode_errors += 1;
                self.issue("aptX: bytes dropped by the decoder (parity / resync)");
            }
            if !synced {
                self.issue("aptX: decoder not synchronized at end of packet");
            }
            self.write_wav(&pcm, self.configuration.sample_rate, 2, 3);
        }
    }

    /// One byte with the number of frames, then the frames
    fn ldac(&mut self, payload: &[u8]) {
        let Some((&header, mut frames)) = payload.split_first() else {
            return self.issue("LDAC: empty media payload");
        };
        let mut count = 0;
        while !frames.is_empty() {
            let [sync, second, third, ..] = *frames else {
                self.frame_error("LDAC: trailing bytes after the last frame");
                break;
            };
            if sync != 0xAA {
                self.frame_error("LDAC: frame sync 0xAA not found where a frame should start");
                break;
            }
            let (rate, mode) = (second >> 5, second >> 3 & 3);
            let length = 4 + (usize::from(second & 7) << 6 | usize::from(third >> 2));
            if length > frames.len() {
                self.frame_error("LDAC: frame runs past the end of the packet");
                break;
            }
            if Some(rate) != self.configuration.ldac_rate {
                self.issue("LDAC: frame sampling rate differs from configuration");
            }
            if Some(mode) != self.configuration.ldac_mode {
                self.issue("LDAC: frame channel config differs from configuration");
            }
            count += 1;
            self.frames += 1;
            self.samples += if rate >= 2 { 256 } else { 128 };
            frames = &frames[length..];
        }
        if usize::from(header & 0x0F) != count {
            self.issue("LDAC: media payload header frame count differs from frames in packet");
        }
    }

    // --- Time

    /// Jitter, and the model of the playout buffer
    fn timing(&mut self, at: f64, audio: f64) {
        // RFC 3550, 6.4.1, against the audio received so far
        let transit = at - self.seconds(self.samples - self.playout.start);
        let playout = &mut self.playout;
        if let Some(before) = playout.transit.replace(transit) {
            self.jitter_s += ((transit - before).abs() - self.jitter_s) / 16.0;
        }
        // The rate of the sender's clock is measured from 2 s on, after the
        // burst at the start, and used 10 s later. Lost packets are not
        // concealed: they make the audio shorter
        playout.received += audio;
        match playout.reference {
            None if self.first_at.is_some_and(|first| at - first >= 2.0) => {
                playout.reference = Some((at, playout.received));
            }
            Some((since, received)) if at - since >= 10.0 => {
                let rate = (playout.received - received) / (at - since);
                playout.rate = Some(rate.clamp(1.0 - RATE_DEVIATION, 1.0 + RATE_DEVIATION));
            }
            _ => {}
        }
        let rate = playout.rate.unwrap_or(1.0);
        match playout.end {
            None => playout.end = Some(at + self.buffer_s + audio / rate),
            Some(end) if at > end => {
                // Silent since then, until the buffer is full again
                playout.end = Some(at + self.buffer_s + audio / rate);
                self.underruns += 1;
                self.underrun_s += (at - end) + self.buffer_s;
                self.issue("playout: buffer ran dry (audible dropout)");
            }
            Some(end) => {
                let end = end + audio / rate;
                let excess = (end - at) - BUFFER_FACTOR * self.buffer_s;
                let burst_began = excess > 0.0 && !playout.overflowing;
                playout.overflowing = excess > 0.0;
                playout.end = Some(if excess > 0.0 { end - excess } else { end });
                if excess > 0.0 {
                    self.overflow_s += excess;
                }
                // However many packets it has, a burst counts once
                if burst_began {
                    self.overflows += 1;
                    self.issue("playout: buffer overflowed (audio skipped)");
                }
            }
        }
    }

    // --- Reports

    /// The statistics now. The next one's interval begins here
    pub fn snapshot(&mut self, now: f64) -> Snapshot {
        let idle = self.last_at.is_some_and(|last| now - last > PAUSE_S);
        // Empty by now: the dropout counts once the next packet arrives
        let buffer = self.playout.end.filter(|_| !idle).map(|end| ((end - now) * 1000.0).max(0.0));
        let (packets, bytes, max_gap_s) = std::mem::take(&mut self.recent);
        let c = &self.configuration;
        let audio_ms =
            if c.sample_rate == 0 { 0.0 } else { rounded(1000.0 * self.samples as f64 / f64::from(c.sample_rate), 1) };
        Snapshot {
            id: self.id,
            codec: c.codec.name(),
            config: c.description.clone(),
            sample_rate: c.sample_rate,
            channels: c.channels,
            rtp: c.has_rtp(),
            decoding: self.is_decoding(),
            mtu: self.mtu,
            starts: self.starts,
            packets: self.packets,
            bytes: self.bytes,
            frames: self.frames,
            audio_ms,
            lost: self.lost,
            late: self.late,
            ts_errors: self.ts_errors,
            frame_errors: self.frame_errors,
            decode_errors: self.decode_errors,
            underruns: self.underruns,
            underrun_ms: ms(self.underrun_s),
            overflows: self.overflows,
            overflow_ms: ms(self.overflow_s),
            pauses: self.pauses,
            pause_ms: ms(self.pause_s),
            idle,
            max_gap_ms: ms(self.max_gap_s),
            long_gaps: self.long_gaps,
            jitter_ms: rounded(self.jitter_s * 1000.0, 2),
            buffer_ms: buffer.map(|b| rounded(b, 1)),
            interval: Interval { packets, bytes, max_gap_ms: ms(max_gap_s) },
            issues: self.issues.clone(),
        }
    }

    /// Completes the WAV file
    pub fn close(self) -> std::io::Result<()> {
        self.wav.map_or(Ok(()), WavFile::close)
    }
}

#[cfg(test)]
mod tests;
