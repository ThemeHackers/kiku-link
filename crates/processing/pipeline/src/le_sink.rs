//! LE Audio unicast sink decoding: LC3 frames from a phone or another LE
//! Audio source, one SDU per ASE and frame interval.
//!
//! Each ASE (stream) has its own sequence-number jitter buffer
//! ([`crate::le_rx::JitterBuffer`], PLC for lost frames) and one LC3 decoder
//! per channel. An SDU carries the channel frames of its ASE in ascending
//! Audio Location bit order (BAP), so a 2-channel ASE is one stereo frame; a
//! sink configured with one channel per ASE (left and right as two streams)
//! is paired by arrival order into stereo frames. Mono plays on both
//! channels.
//!
//! The output is stereo 16-bit PCM at the stream's sampling rate, appended
//! to the caller's buffer (interleaved L, R).

use std::collections::VecDeque;

use codec::lc3::{Lc3ChannelDecoder, Lc3Params};

use crate::le_rx::{JitterBuffer, Released};

/// One ASE's codec configuration
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamConfig {
    /// 1 or 2 channels
    pub channels: u8,
    /// Audio locations (bit 0 Front Left, bit 1 Front Right; 0 mono)
    pub allocation: u32,
    /// Octets per channel frame
    pub octets: u16,
}

/// The sink's stream configuration (from its ASCS configuration)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkConfig {
    pub sample_rate: u32,
    /// 7500 or 10000
    pub frame_us: u32,
    /// One entry per ASE (index = ASE id - 1); `channels == 0`: not configured
    pub streams: Vec<StreamConfig>,
}

/// Frames the left / right pairing queues hold before the oldest goes
const SPLIT_QUEUE_MAX: usize = 4;

struct StreamDec {
    jitter: JitterBuffer,
    decoders: Vec<Lc3ChannelDecoder>,
    channels: usize,
    allocation: u32,
    octets: usize,
    /// A configured stream (channels > 0)
    active: bool,
}

/// Counters of a decoder
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SinkCounters {
    /// Stereo frames emitted
    pub frames: u64,
    /// Frames concealed (lost or invalid SDUs)
    pub concealed: u64,
    /// SDUs with a wrong length or decoder errors
    pub errors: u64,
}

/// The LE Audio sink decoder
pub struct LeSinkDecoder {
    sample_rate: u32,
    frame_us: u32,
    frame_samples: usize,
    streams: Vec<StreamDec>,
    /// Whether both left-only and right-only streams exist: their frames are
    /// paired into stereo frames
    split: bool,
    left: VecDeque<(u16, Vec<i16>)>,
    right: VecDeque<(u16, Vec<i16>)>,
    /// One channel's decoded frame
    pcm: Vec<i16>,
    /// One stream's second channel's decoded frame
    pcm2: Vec<i16>,
    counters: SinkCounters,
}

impl LeSinkDecoder {
    pub fn new(config: &SinkConfig) -> Result<LeSinkDecoder, String> {
        let frame_samples = (u64::from(config.sample_rate) * u64::from(config.frame_us) / 1_000_000) as usize;
        if frame_samples == 0 {
            return Err(format!("bad frame timing: {} Hz, {} us", config.sample_rate, config.frame_us));
        }
        let mut streams = Vec::with_capacity(config.streams.len());
        let mut has_left = false;
        let mut has_right = false;
        for s in &config.streams {
            let active = s.channels > 0;
            let channels = usize::from(s.channels.max(1));
            let mut decoders = Vec::new();
            if active {
                let params = Lc3Params { sample_rate: config.sample_rate, frame_us: config.frame_us, octets: s.octets };
                for _ in 0..channels {
                    let d = Lc3ChannelDecoder::new(params).map_err(|e| format!("LC3 decoder: {e}"))?;
                    if d.frame_samples() != frame_samples {
                        return Err("LC3 frame length does not match the sampling rate".into());
                    }
                    decoders.push(d);
                }
                if s.channels == 1 {
                    if s.allocation & 1 != 0 && s.allocation & 2 == 0 {
                        has_left = true;
                    } else if s.allocation & 2 != 0 && s.allocation & 1 == 0 {
                        has_right = true;
                    }
                }
            }
            streams.push(StreamDec {
                jitter: JitterBuffer::new(crate::le_rx::PREFILL_SDUS),
                decoders,
                channels,
                allocation: s.allocation,
                octets: usize::from(s.octets),
                active,
            });
        }
        if !streams.iter().any(|s| s.active) {
            return Err("no configured stream".into());
        }
        Ok(LeSinkDecoder {
            sample_rate: config.sample_rate,
            frame_us: config.frame_us,
            frame_samples,
            streams,
            split: has_left && has_right,
            left: VecDeque::new(),
            right: VecDeque::new(),
            pcm: vec![0; frame_samples],
            pcm2: vec![0; frame_samples],
            counters: SinkCounters::default(),
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn frame_us(&self) -> u32 {
        self.frame_us
    }

    pub fn counters(&self) -> SinkCounters {
        self.counters
    }

    /// One SDU of stream `stream` (ASE id - 1): its sequence number, status
    /// (0 valid) and payload. Decoded stereo frames are appended to `out`
    /// (interleaved L, R, 16-bit).
    pub fn push(&mut self, stream: u8, sequence: u16, status: u8, sdu: &[u8], out: &mut Vec<i16>) {
        let idx = usize::from(stream);
        let Some(s) = self.streams.get(idx) else {
            self.counters.errors += 1;
            return;
        };
        if !s.active {
            self.counters.errors += 1;
            return;
        }
        let (channels, allocation, octets) = (s.channels, s.allocation, s.octets);
        let valid = status == 0 && sdu.len() == channels * octets;
        if status == 0 && sdu.len() != channels * octets {
            self.counters.errors += 1;
        }
        if let Some(s) = self.streams.get_mut(idx) {
            s.jitter.push(sequence, valid, sdu);
        }
        loop {
            // Copy the released SDU out before borrowing self again
            let next: Option<(u16, Option<Vec<u8>>)> = self.streams.get_mut(idx).and_then(|s| {
                s.jitter.pop_seq().map(|(seq, r)| {
                    let frame = match r {
                        Released::Sdu(bytes) => Some(bytes.to_vec()),
                        Released::Lost => None,
                    };
                    (seq, frame)
                })
            });
            let Some((seq, frame)) = next else { break };
            self.emit_frame(stream, seq, (channels, allocation, octets), frame.as_deref(), out);
        }
    }

    fn emit_frame(&mut self, stream: u8, seq: u16, shape: (usize, u32, usize), sdu: Option<&[u8]>, out: &mut Vec<i16>) {
        let (channels, allocation, octets) = shape;
        let idx = usize::from(stream);
        // Decode channel 0 into self.pcm
        {
            let Some(s) = self.streams.get_mut(idx) else { return };
            let Some(dec) = s.decoders.get_mut(0) else { return };
            let frame = sdu.and_then(|b| b.get(..octets));
            match dec.decode(frame, &mut self.pcm) {
                Ok(concealed) => {
                    if concealed {
                        self.counters.concealed += 1;
                    }
                }
                Err(_) => {
                    self.counters.errors += 1;
                    self.pcm.fill(0);
                }
            }
        }
        if channels >= 2 {
            {
                let Some(s) = self.streams.get_mut(idx) else { return };
                let Some(dec) = s.decoders.get_mut(1) else { return };
                let frame = sdu.and_then(|b| b.get(octets..2 * octets));
                match dec.decode(frame, &mut self.pcm2) {
                    Ok(concealed) => {
                        if concealed {
                            self.counters.concealed += 1;
                        }
                    }
                    Err(_) => {
                        self.counters.errors += 1;
                        self.pcm2.fill(0);
                    }
                }
            }
            let n = self.frame_samples;
            out.reserve(2 * n);
            for i in 0..n {
                out.push(self.pcm[i]);
                out.push(self.pcm2[i]);
            }
            self.counters.frames += 1;
            return;
        }
        // One channel
        if self.split {
            if allocation & 1 != 0 && allocation & 2 == 0 {
                if self.left.len() >= SPLIT_QUEUE_MAX {
                    self.left.pop_front();
                }
                self.left.push_back((seq, self.pcm.clone()));
            } else if allocation & 2 != 0 && allocation & 1 == 0 {
                if self.right.len() >= SPLIT_QUEUE_MAX {
                    self.right.pop_front();
                }
                self.right.push_back((seq, self.pcm.clone()));
            } else {
                self.push_mono(out);
                return;
            }
            self.pair_split(out);
        } else if allocation & 1 != 0 && allocation & 2 == 0 {
            // Left only
            self.push_stereo(out, true, false);
        } else if allocation & 2 != 0 && allocation & 1 == 0 {
            // Right only
            self.push_stereo(out, false, true);
        } else {
            self.push_mono(out);
        }
    }

    /// Pairs left / right frames with the same sequence number; frames
    /// without a partner on the other side are dropped
    fn pair_split(&mut self, out: &mut Vec<i16>) {
        while let (Some(l), Some(r)) = (self.left.front(), self.right.front()) {
            let order = l.0.wrapping_sub(r.0) as i16;
            if order < 0 {
                self.left.pop_front();
            } else if order > 0 {
                self.right.pop_front();
            } else {
                let l = self.left.pop_front().expect("non-empty");
                let r = self.right.pop_front().expect("non-empty");
                let n = self.frame_samples;
                out.reserve(2 * n);
                for i in 0..n {
                    out.push(l.1[i]);
                    out.push(r.1[i]);
                }
                self.counters.frames += 1;
            }
        }
    }

    fn push_mono(&mut self, out: &mut Vec<i16>) {
        let n = self.frame_samples;
        out.reserve(2 * n);
        for &x in &self.pcm {
            out.push(x);
            out.push(x);
        }
        self.counters.frames += 1;
    }

    fn push_stereo(&mut self, out: &mut Vec<i16>, left: bool, right: bool) {
        let n = self.frame_samples;
        out.reserve(2 * n);
        for &x in &self.pcm {
            out.push(if left { x } else { 0 });
            out.push(if right { x } else { 0 });
        }
        self.counters.frames += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::lc3::Lc3ChannelEncoder;

    fn tone(n: usize, f: f64, rate: u32) -> Vec<i16> {
        (0..n).map(|i| ((i as f64 * f * std::f64::consts::TAU / f64::from(rate)).sin() * 8000.0) as i16).collect()
    }

    #[test]
    fn stereo_sdus_decode_to_stereo_pcm() {
        let params = Lc3Params { sample_rate: 48000, frame_us: 10000, octets: 100 };
        let mut enc = Lc3ChannelEncoder::new(params).unwrap();
        let mut dec = LeSinkDecoder::new(&SinkConfig {
            sample_rate: 48000,
            frame_us: 10000,
            streams: vec![StreamConfig { channels: 2, allocation: 3, octets: 100 }],
        })
        .unwrap();
        let left = tone(480, 1000.0, 48000);
        let right = tone(480, 1500.0, 48000);
        let mut out = Vec::new();
        let mut frames = Vec::new();
        for _ in 0..6 {
            let mut sdu = vec![0u8; 200];
            enc.encode(&left, &mut sdu[..100]).unwrap();
            enc.encode(&right, &mut sdu[100..]).unwrap();
            frames.push(sdu);
        }
        for (i, sdu) in frames.iter().enumerate() {
            dec.push(0, i as u16, 0, sdu, &mut out);
        }
        // Prefill 2 frames: 6 - 2 = 4 frames emitted
        assert_eq!(out.len(), 4 * 480 * 2);
        let c = dec.counters();
        assert_eq!((c.frames, c.errors), (4, 0));
        // Both channels carry energy and differ (1 kHz vs 1.5 kHz)
        let frames = out.as_chunks::<2>().0;
        let rms = |channel: usize| -> f64 {
            let sum: f64 = frames.iter().map(|f| f64::from(f[channel]).powi(2)).sum();
            (sum / frames.len() as f64).sqrt()
        };
        assert!(rms(0) > 1000.0, "left rms {}", rms(0));
        assert!(rms(1) > 1000.0, "right rms {}", rms(1));
        let diff: f64 = frames.iter().map(|f| f64::from(f[0] - f[1]).abs()).sum();
        assert!(diff > 1.0);
    }

    #[test]
    fn lost_sdus_are_concealed_and_counted() {
        let params = Lc3Params { sample_rate: 32000, frame_us: 10000, octets: 80 };
        let mut enc = Lc3ChannelEncoder::new(params).unwrap();
        let mut dec = LeSinkDecoder::new(&SinkConfig {
            sample_rate: 32000,
            frame_us: 10000,
            streams: vec![StreamConfig { channels: 1, allocation: 0, octets: 80 }],
        })
        .unwrap();
        let pcm = tone(320, 1000.0, 32000);
        let mut frame = vec![0u8; 80];
        enc.encode(&pcm, &mut frame).unwrap();
        let mut out = Vec::new();
        dec.push(0, 0, 0, &frame, &mut out);
        dec.push(0, 1, 2, &[], &mut out); // lost
        dec.push(0, 2, 0, &frame, &mut out);
        dec.push(0, 3, 0, &frame, &mut out);
        assert!(dec.counters().concealed >= 1);
        assert!(dec.counters().frames >= 2);
        // Mono plays on both channels
        assert!(out.as_chunks::<2>().0.iter().all(|f| f[0] == f[1]));
    }

    #[test]
    fn split_left_and_right_streams_pair_into_stereo() {
        let params = Lc3Params { sample_rate: 48000, frame_us: 10000, octets: 100 };
        let mut enc_l = Lc3ChannelEncoder::new(params).unwrap();
        let mut enc_r = Lc3ChannelEncoder::new(params).unwrap();
        let mut dec = LeSinkDecoder::new(&SinkConfig {
            sample_rate: 48000,
            frame_us: 10000,
            streams: vec![
                StreamConfig { channels: 1, allocation: 1, octets: 100 },
                StreamConfig { channels: 1, allocation: 2, octets: 100 },
            ],
        })
        .unwrap();
        let left = tone(480, 1000.0, 48000);
        let right = tone(480, 1500.0, 48000);
        let mut lf = vec![0u8; 100];
        let mut rf = vec![0u8; 100];
        enc_l.encode(&left, &mut lf).unwrap();
        enc_r.encode(&right, &mut rf).unwrap();
        let mut out = Vec::new();
        for i in 0..5u16 {
            dec.push(0, i, 0, &lf, &mut out);
            dec.push(1, i, 0, &rf, &mut out);
        }
        assert!(dec.counters().frames >= 2);
        let frames = out.as_chunks::<2>().0;
        let left_rms: f64 = (frames.iter().map(|f| f64::from(f[0]).powi(2)).sum::<f64>() / frames.len() as f64).sqrt();
        let right_rms: f64 = (frames.iter().map(|f| f64::from(f[1]).powi(2)).sum::<f64>() / frames.len() as f64).sqrt();
        assert!(left_rms > 1000.0 && right_rms > 1000.0);
    }

    #[test]
    fn split_streams_pair_by_sequence_number() {
        let mut dec = LeSinkDecoder::new(&SinkConfig {
            sample_rate: 48000,
            frame_us: 10000,
            streams: vec![
                StreamConfig { channels: 1, allocation: 1, octets: 100 },
                StreamConfig { channels: 1, allocation: 2, octets: 100 },
            ],
        })
        .unwrap();
        // Left has seq 0, right starts at seq 1: seq 0 must not pair with 1
        dec.left.push_back((0, vec![10; 480]));
        dec.right.push_back((1, vec![20; 480]));
        let mut out = Vec::new();
        dec.pair_split(&mut out);
        assert!(out.is_empty());
        dec.left.push_back((1, vec![11; 480]));
        dec.pair_split(&mut out);
        assert_eq!(out.len(), 480 * 2);
        assert_eq!((out[0], out[1]), (11, 20));
    }

    /// One ASE of a left / right pair stopped: the configuration of the other
    /// one alone plays it on its own side
    #[test]
    fn the_stream_left_of_a_pair_plays_alone() {
        let params = Lc3Params { sample_rate: 48000, frame_us: 10000, octets: 100 };
        let mut enc = Lc3ChannelEncoder::new(params).unwrap();
        let mut dec = LeSinkDecoder::new(&SinkConfig {
            sample_rate: 48000,
            frame_us: 10000,
            streams: vec![
                StreamConfig { channels: 0, allocation: 0, octets: 0 },
                StreamConfig { channels: 1, allocation: 2, octets: 100 },
            ],
        })
        .unwrap();
        let right = tone(480, 1000.0, 48000);
        let mut frame = vec![0u8; 100];
        let mut out = Vec::new();
        for i in 0..6u16 {
            enc.encode(&right, &mut frame).unwrap();
            dec.push(1, i, 0, &frame, &mut out);
        }
        assert_eq!(dec.counters().frames, 4);
        assert!(out.as_chunks::<2>().0.iter().all(|f| f[0] == 0));
        assert!(out.as_chunks::<2>().0.iter().any(|f| f[1].abs() > 1000));
    }
}
