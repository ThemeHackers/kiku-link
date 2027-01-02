//! The fan-out: every captured block handed to the encode thread of each
//! output, converted to what it takes and held back by its delay
//! ([`crate::align`]). It runs on the capture thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use chain_api::OutputMap;
use media_queue::stats::LinkStats;
use pipeline::{CaptureInput, InputFormat, SampleType};

use crate::LOG_TARGET;
use crate::align::{DelayLine, added_delays_into, frames_in, ms_text};

/// The stream's own capture, delayed when an output added plays later
struct PrimaryLine {
    stats: Arc<LinkStats>,
    line: DelayLine,
    format: Option<InputFormat>,
    /// Its mapping, of which only the delay counts here: its encode thread
    /// takes the capture's channels, however many
    map: OutputMap,
    /// Silence to feed, and what is due of a block (reused)
    zeros: Vec<u8>,
    due: Vec<u8>,
}

impl PrimaryLine {
    fn new(stats: Arc<LinkStats>) -> PrimaryLine {
        PrimaryLine {
            stats,
            line: DelayLine::default(),
            format: None,
            map: OutputMap::through(2),
            zeros: Vec::new(),
            due: Vec::new(),
        }
    }
}

/// One output's share of the capture: to float, its rate, its delay, its
/// encoder
pub struct Output {
    /// The caller's number of it, from 0 (the log counts from 1)
    id: usize,
    input: CaptureInput,
    channels: usize,
    from_rate: u32,
    to_rate: u32,
    /// Per channel, at 10 ms blocks, when the rates differ
    resamplers: Vec<dsp::resample::BlockResampler>,
    /// Float samples waiting for a whole block (interleaved)
    pending: Vec<f32>,
    line: DelayLine,
    stats: Arc<LinkStats>,
    /// The developer offset (us), as the caller sets it
    offset: Arc<AtomicI32>,
    /// Its mapping, of which the delay is carried out here. Its channels go
    /// on as captured: which of them it plays, with which gains and polarity,
    /// is its encode thread's [`MapHandle`](pipeline::channels::MapHandle).
    map: OutputMap,
    floats: Vec<f32>,
    bytes: Vec<u8>,
    due: Vec<u8>,
    /// One channel's block in and out of its resampler, and the block out
    /// interleaved again
    block_in: Vec<f32>,
    block_out: Vec<f32>,
    block_mixed: Vec<f32>,
}

const _: () = {
    pipeline::path_thread::assert_state_on_heap::<Output>();
    pipeline::path_thread::assert_state_on_heap::<FanOut>();
};

impl Output {
    /// The output `id` whose encode thread takes `input`: float with
    /// `channels` channels at `to_rate`, from a capture at `from_rate`.
    /// `stats` tells the delay it reports; `offset` (us) plays it that much
    /// later than the reports say and may change while it plays.
    pub fn new(
        id: usize,
        input: CaptureInput,
        from_rate: u32,
        to_rate: u32,
        channels: usize,
        stats: Arc<LinkStats>,
        offset: Arc<AtomicI32>,
    ) -> Output {
        let block = (from_rate / 100) as usize;
        let resamplers = if from_rate != to_rate && from_rate.is_multiple_of(100) && to_rate.is_multiple_of(100) {
            (0..channels).map(|_| dsp::resample::BlockResampler::new(from_rate, to_rate, block)).collect()
        } else {
            Vec::new()
        };
        if from_rate != to_rate && resamplers.is_empty() {
            tracing::warn!(target: LOG_TARGET, "more headphones: no resampler from {from_rate} to {to_rate} Hz");
        }
        Output {
            id,
            input,
            channels,
            from_rate,
            to_rate,
            resamplers,
            pending: Vec::new(),
            line: DelayLine::default(),
            stats,
            offset,
            map: OutputMap::through(channels),
            floats: Vec::new(),
            bytes: Vec::new(),
            due: Vec::new(),
            block_in: Vec::new(),
            block_out: Vec::new(),
            block_mixed: Vec::new(),
        }
    }

    fn frame_bytes(&self) -> usize {
        self.channels * 4
    }

    fn set_added(&mut self, us: u32) {
        if us.abs_diff(self.map.delay_us) >= 1000 || (us != self.map.delay_us && us.is_multiple_of(1000)) {
            tracing::info!(
                target: LOG_TARGET,
                "more headphones: output {} gets the audio {} later (was {})",
                self.id + 1,
                ms_text(us),
                ms_text(self.map.delay_us)
            );
        }
        self.map.delay_us = us;
        self.line.set_target(frames_in(self.to_rate, us) * self.frame_bytes());
    }

    /// Captured audio (`format`), or `silence` frames of it
    fn feed(&mut self, data: &[u8], silence: usize, format: InputFormat) {
        to_float(data, silence, format, self.channels, &mut self.floats);
        if self.resamplers.is_empty() {
            floats_to_bytes(&self.floats, &mut self.bytes);
        } else {
            self.pending.extend_from_slice(&self.floats);
            self.bytes.clear();
            let ch = self.channels;
            let block = (self.from_rate / 100) as usize;
            let out_len = self.resamplers[0].output_len();
            self.block_in.resize(block, 0.0);
            self.block_out.resize(out_len, 0.0);
            self.block_mixed.resize(out_len * ch, 0.0);
            while self.pending.len() >= block * ch {
                for (c, r) in self.resamplers.iter_mut().enumerate() {
                    for (i, v) in self.block_in.iter_mut().enumerate() {
                        *v = self.pending[i * ch + c];
                    }
                    r.process(&self.block_in, &mut self.block_out);
                    for (i, v) in self.block_out.iter().enumerate() {
                        self.block_mixed[i * ch + c] = *v;
                    }
                }
                self.pending.drain(..block * ch);
                for v in &self.block_mixed {
                    self.bytes.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        self.line.feed(&self.bytes, &mut self.due);
        if !self.due.is_empty() {
            self.input.push_held(&self.due, self.map.delay_us);
        }
    }
}

/// `data` (or `silence` frames) of `format` as interleaved float with
/// `channels` channels: the first ones kept, mono doubled
fn to_float(data: &[u8], silence: usize, format: InputFormat, channels: usize, out: &mut Vec<f32>) {
    out.clear();
    let in_ch = usize::from(format.channels).max(1);
    if silence > 0 {
        out.resize(silence * channels, 0.0);
        return;
    }
    let bps = format.sample.bytes();
    for frame in data.chunks_exact(in_ch * bps) {
        for c in 0..channels {
            let s = &frame[c.min(in_ch - 1) * bps..][..bps];
            out.push(match format.sample {
                SampleType::F32 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                SampleType::I16 => f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0,
                SampleType::I32 => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
            });
        }
    }
}

fn floats_to_bytes(f: &[f32], out: &mut Vec<u8>) {
    out.clear();
    for v in f {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

/// The capture of one stream for its own output (the primary) and the ones
/// added beside it. The caller keeps it and hands it each captured block:
/// [`FanOut::primary`] for the primary's encoder, [`FanOut::feed`] for the
/// others.
pub struct FanOut {
    primary: PrimaryLine,
    outs: Vec<Output>,
    next_align: Instant,
    /// Each output's report and offset, and the delay they ask for (reused)
    reports: Vec<(u32, i32)>,
    delays: Vec<u32>,
}

impl FanOut {
    /// Nothing added yet; `primary` tells the delay the stream's own output
    /// reports
    pub fn new(primary: Arc<LinkStats>) -> FanOut {
        FanOut {
            primary: PrimaryLine::new(primary),
            outs: Vec::new(),
            next_align: Instant::now(),
            reports: Vec::new(),
            delays: Vec::new(),
        }
    }

    /// Adds an output (in place of one with its number)
    pub fn add(&mut self, mut out: Output) {
        self.outs.retain(|o| o.id != out.id);
        // The delay it starts with: filled with silence, so it plays at once
        out.set_added(0);
        self.outs.push(out);
        self.align();
    }

    /// Takes the output `id` out; the others are aligned without it
    pub fn remove(&mut self, id: usize) -> Option<Output> {
        let i = self.outs.iter().position(|o| o.id == id);
        let out = i.map(|i| self.outs.remove(i));
        self.align();
        out
    }

    /// How much later the output `id` gets the audio now (ms)
    pub fn added_ms(&self, id: usize) -> u32 {
        self.outs.iter().find(|o| o.id == id).map_or(0, |o| o.map.delay_us / 1000)
    }

    /// Captured audio (`format`), or `silence` frames of it, for the
    /// stream's own encoder (`input`): delayed when an output added plays
    /// later. False when there is nothing to do here (the caller pushes as
    /// always).
    pub fn primary(&mut self, input: &mut CaptureInput, data: &[u8], silence: usize, format: InputFormat) -> bool {
        let p = &mut self.primary;
        if p.format != Some(format) {
            p.format = Some(format);
            p.line = DelayLine::default();
            p.line.set_target(frames_in(format.sample_rate, p.map.delay_us) * format.frame_bytes());
        }
        if p.line.idle() {
            return false;
        }
        if silence > 0 {
            p.zeros.clear();
            p.zeros.resize(silence * format.frame_bytes(), 0);
            p.line.feed(&p.zeros, &mut p.due);
        } else {
            p.line.feed(data, &mut p.due);
        }
        if !p.due.is_empty() {
            input.push_held(&p.due, p.map.delay_us);
        }
        true
    }

    /// Captured audio (`format`), or `silence` frames of it, for every
    /// output added
    pub fn feed(&mut self, data: &[u8], silence: usize, format: InputFormat) {
        if self.outs.is_empty() {
            return;
        }
        if self.next_align <= Instant::now() {
            // The reports change rarely: looked at every 200 ms
            self.next_align = Instant::now() + Duration::from_millis(200);
            self.align();
        }
        for o in &mut self.outs {
            o.feed(data, silence, format);
        }
    }

    /// Each one's added delay from the modules' delays, the reports and the
    /// offsets now
    fn align(&mut self) {
        // How long the audio takes from here to the ear, as far as known: the
        // modules of the output's encode thread, then the delay it reports
        let us = |s: &LinkStats| {
            let modules = s.stages_delay_us.load(Ordering::Relaxed);
            s.sink_delay().map_or(0, |d| d.as_micros() as u32).saturating_add(modules)
        };
        self.reports.clear();
        for o in &mut self.outs {
            o.map.offset_us = o.offset.load(Ordering::Acquire);
            self.reports.push((us(&o.stats), o.map.offset_us));
        }
        let primary = added_delays_into(us(&self.primary.stats), &self.reports, &mut self.delays);
        for (o, &d) in self.outs.iter_mut().zip(&self.delays) {
            o.set_added(d);
        }
        if primary.abs_diff(self.primary.map.delay_us) >= 1000
            || (primary != self.primary.map.delay_us && primary.is_multiple_of(1000))
        {
            tracing::info!(
                target: LOG_TARGET,
                "more headphones: the stream's headphones get the audio {} later (was {})",
                ms_text(primary),
                ms_text(self.primary.map.delay_us)
            );
        }
        self.primary.map.delay_us = primary;
        if let Some(f) = self.primary.format {
            self.primary.line.set_target(frames_in(f.sample_rate, primary) * f.frame_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_audio_becomes_float_with_the_channels_asked_for() {
        let mut out = Vec::new();
        let f = InputFormat { sample_rate: 48000, channels: 1, sample: SampleType::I16 };
        to_float(&i16::MIN.to_le_bytes(), 0, f, 2, &mut out);
        assert_eq!(out, [-1.0, -1.0]);
        let f = InputFormat { sample_rate: 48000, channels: 4, sample: SampleType::F32 };
        let data: Vec<u8> = [0.5f32, -0.5, 0.1, 0.2].iter().flat_map(|v| v.to_le_bytes()).collect();
        to_float(&data, 0, f, 2, &mut out);
        assert_eq!(out, [0.5, -0.5]);
        to_float(&[], 3, f, 2, &mut out);
        assert_eq!(out, [0.0; 6]);
    }
}
