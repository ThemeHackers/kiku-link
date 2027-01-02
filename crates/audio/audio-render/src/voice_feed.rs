//! A voice from one clock to another: the headphones' to an output device or
//! on Linux to BlueCaster's own microphone, and the PC's to the headphones.
//!
//! The voice comes in bursts and by its sender's clock, the device asks for it
//! in packets and by its own. So the voice waits in a queue: silence until
//! the prefill is there and after a gap, and a speed that follows the queue's
//! level.

use std::sync::atomic::Ordering;

use resample::Varispeed;

use super::{PcmConsumer, RenderCounters};

/// The length of the blocks in which the voice is read
const BLOCK_MS: usize = 5;
/// The time over which the lowest level of the queue is taken
const WINDOW_MS: usize = 200;
/// Most that the speed changes: 9 cents, which nobody hears in a voice
const MAX_SPEED: f64 = 0.005;
/// An error of the level is taken up in about this many seconds
const TAKE_UP_S: f64 = 2.0;
/// How much of the way to a new speed one window goes: packets that come at
/// other times than they are read move the level by a few milliseconds
const SMOOTH: f64 = 0.3;
/// More than this above the target is too late to take up by speed: the
/// device did not ask for a while
const TOO_MUCH_MS: usize = 60;
/// How much of what is left out is processed. The noise suppression is the
/// slowest: it gives the voice a little more than 20 ms late, and after 40 ms
/// a trace of about -40 dB is left of what it had before.
const PROCESSED_MS: usize = 40;

/// A sound that goes on after its end gets at most this much louder than it
/// was, and never louder than full scale. Mostly it is a tenth: with less
/// room here, a voice that is just getting louder would bend too sharply.
const LOUDER: f32 = 1.5;

/// How much faster than it comes the voice plays, so that the queue keeps its
/// level: the device asks by one clock, the headphones send by another.
struct Speed {
    rate: usize,
    target: usize,
    /// Samples read in this window, and the lowest level in it. Just before
    /// the next packet comes, the level is lowest: what is left then is what
    /// a late one may take.
    read: usize,
    lowest: usize,
    now: f64,
    /// The level may be so much off the target before the speed changes
    slack: usize,
}

impl Speed {
    fn new(rate: u32, target: usize) -> Speed {
        Speed { rate: rate as usize, target, read: 0, lowest: usize::MAX, now: 1.0, slack: 0 }
    }

    /// Before `n` of the `level` samples are read. Some: the lowest level is
    /// this much above the target, too much for the speed alone.
    fn observe(&mut self, level: usize, n: usize) -> Option<usize> {
        self.lowest = self.lowest.min(level);
        self.read += n;
        if self.read * 1000 < self.rate * WINDOW_MS {
            return None;
        }
        let off = self.lowest as f64 - self.target as f64;
        let slack = self.slack as f64;
        let above = (off - off.clamp(-slack, slack)) / self.rate as f64;
        (self.read, self.lowest) = (0, usize::MAX);
        let speed = 1.0 + (above / TAKE_UP_S).clamp(-MAX_SPEED, MAX_SPEED);
        self.now += (speed - self.now) * SMOOTH;
        let above = (above * self.rate as f64) as usize;
        (above * 1000 > self.rate * TOO_MUCH_MS).then_some(above)
    }

    /// The queue starts again. The speed stays: the clocks are the same.
    fn restart(&mut self) {
        (self.read, self.lowest) = (0, usize::MAX);
    }
}

/// Reads the voice in blocks and gives it to the device at its rate, a
/// little faster or slower as the queue fills or empties. Nothing is dropped
/// or repeated for that: each time would be a click. Once made it neither
/// blocks nor allocates.
pub struct VoiceFeed {
    voice: PcmConsumer,
    counters: RenderCounters,
    rate: u32,
    device_rate: u32,
    prefill: usize,
    /// The voice's processing and tap get the silence of a gap too
    silence_too: bool,
    /// So much has to wait before the voice plays: a whole request
    start: usize,
    /// The voice plays; before, and after a gap, `start` has to come
    playing: bool,
    speed: Speed,
    block: Vec<i16>,
    /// This one, `old` and `last` change places, so each has room for the two
    /// blocks that `last` may take
    input: Vec<f32>,
    /// The block that a cut leaves, while it is faded into the one after it
    old: Vec<f32>,
    /// The block before this one: a sound that breaks off goes on from it
    last: Vec<f32>,
    resampler: Varispeed,
    /// The block at the device's rate and the next sample of it to play
    ready: Vec<f32>,
    at: usize,
}

impl VoiceFeed {
    /// The mono `voice` at `rate` Hz, `prefill` samples of which wait, for a
    /// device at `device_rate` Hz. Neither rate may be 0.
    ///
    /// The prefill is what waits when the last block of a request is read. A
    /// device that asks for more at once starts with more, so it still gets
    /// all of a request that is longer than the prefill.
    pub fn new(voice: PcmConsumer, rate: u32, prefill: usize, device_rate: u32) -> VoiceFeed {
        let block = (rate as usize * BLOCK_MS / 1000).max(1);
        let prefill = prefill.max(block);
        // Slower: longer, and the resampler rounds either way
        let most = device_rate as usize * BLOCK_MS / 1000 * 11 / 10 + 2;
        VoiceFeed {
            counters: voice.counters(),
            voice,
            rate,
            device_rate,
            prefill,
            silence_too: false,
            start: prefill,
            playing: false,
            speed: Speed::new(rate, prefill),
            block: vec![0; block],
            input: Vec::with_capacity(2 * block),
            old: Vec::with_capacity(2 * block),
            last: Vec::with_capacity(2 * block),
            resampler: Varispeed::new(rate, device_rate, block),
            ready: Vec::with_capacity(most),
            at: 0,
        }
    }

    /// The same for an output device ([`Renderer`](super::Renderer)):
    ///
    /// - The prefill is what waits when the last 10 ms of a request are read,
    ///   which is all of it for most devices.
    /// - The microphone's processing and tap get the silence too, so that a
    ///   sound that a filter still holds does not come out after a gap.
    pub(crate) fn for_device(voice: PcmConsumer, rate: u32, prefill: usize, device_rate: u32) -> VoiceFeed {
        // Before the last block of those 10 ms
        let block = (rate as usize * BLOCK_MS / 1000).max(1);
        VoiceFeed { silence_too: true, ..VoiceFeed::new(voice, rate, prefill.saturating_sub(block), device_rate) }
    }

    /// The speed stays as it is while the level is at most `slack` samples off
    /// the prefill: for a voice whose sender follows the device's clock itself
    pub fn set_slack(&mut self, slack: usize) {
        self.speed.slack = slack;
    }

    /// The voice plays: not before the prefill is there, nor in a gap
    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Samples of the voice that wait in the queue
    pub fn queued(&self) -> usize {
        self.voice.queued()
    }

    /// The same as [`VoiceFeed::fill`], as 16 bits
    pub fn fill_pcm(&mut self, samples: &mut [i16]) {
        self.request(samples.len());
        for sample in samples {
            *sample = (self.next_sample() * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
        }
    }

    /// Fills all of `samples`
    pub fn fill(&mut self, samples: &mut [f32]) {
        self.request(samples.len());
        for sample in samples {
            *sample = self.next_sample();
        }
    }

    /// The device asks for this many samples at once
    pub(crate) fn request(&mut self, samples: usize) {
        let asked = (samples as u64 * u64::from(self.rate)).div_ceil(u64::from(self.device_rate)) as usize;
        let start = self.prefill + asked.saturating_sub(self.block.len());
        // The queue may have no room for what comes until the next request:
        // then this one is all that can wait, or for a still longer one that
        // has a gap in any case, most of what the queue holds
        let capacity = self.voice.capacity();
        let most = if start + asked <= capacity { start } else { asked.min(capacity * 3 / 4) };
        self.start = most.max(self.prefill);
    }

    pub(crate) fn next_sample(&mut self) -> f32 {
        // The first block can be shorter than the filter's reach and give
        // nothing yet
        while self.at == self.ready.len() {
            self.next_block();
        }
        let sample = self.ready[self.at];
        self.at += 1;
        sample
    }

    fn next_block(&mut self) {
        std::mem::swap(&mut self.input, &mut self.last);
        self.input.clear();
        let level = self.voice.queued();
        let len = self.block.len();
        if !self.playing && level >= self.start {
            self.playing = true;
            self.speed.restart();
            // More than that came at once: only the newest is played
            self.skip(level - self.start);
            self.read();
            fade(&mut self.input, false);
        } else if self.playing {
            let too_much = self.speed.observe(level, len);
            self.read();
            if let Some(n) = too_much {
                // From the old place in the voice to the new one
                std::mem::swap(&mut self.input, &mut self.old);
                self.skip(n);
                self.input.clear();
                self.read();
                fade(&mut self.input, false);
                fade(&mut self.old, true);
                self.input.iter_mut().zip(&self.old).for_each(|(new, old)| *new += *old);
            }
        }
        let got = self.input.len();
        if self.playing && got < len {
            self.playing = false;
            self.last.extend_from_slice(&self.input);
            let peak = loudest(&self.last);
            go_on(&mut self.last, len - got, len);
            self.input.extend_from_slice(&self.last[len + got..]);
            fade(&mut self.input, true);
            keep_down(&mut self.input[got..], peak, len);
            self.counters.0.underruns.fetch_add(1, Ordering::Relaxed);
        }
        if self.silence_too && got < len {
            let silence = &mut self.block[got..];
            silence.fill(0);
            self.voice.finish(silence);
        }
        self.input.resize(len, 0.0);
        let counters = &self.counters.0;
        counters.frames_written.fetch_add(got as u64, Ordering::Relaxed);
        counters.silence_frames.fetch_add((len - got) as u64, Ordering::Relaxed);
        counters.queued.store(self.voice.queued() as u64, Ordering::Relaxed);
        counters.ratio_ppm.store(((self.speed.now - 1.0) * 1e6).round() as i32, Ordering::Relaxed);
        self.ready.clear();
        self.at = 0;
        self.resampler.process(&self.input, self.speed.now, &mut self.ready);
    }

    /// The next block of the voice, or what is there of it
    fn read(&mut self) {
        let n = self.voice.pop(&mut self.block);
        self.input.extend(self.block[..n].iter().map(|&s| f32::from(s) / 32_768.0));
    }

    /// Leaves out `n` samples. Only the last of them go through the
    /// processing: enough that only a trace of what came before them is left
    /// in its filters ([`PROCESSED_MS`]), and no more, because all of this is
    /// within one request.
    fn skip(&mut self, mut n: usize) {
        let processed = self.block.len() * PROCESSED_MS / BLOCK_MS;
        if n > processed {
            let discarded = self.voice.discard(n - processed);
            self.counters.0.dropped.fetch_add(discarded as u64, Ordering::Relaxed);
            n = processed;
        }
        while n > 0 {
            let most = n.min(self.block.len());
            let skipped = self.voice.pop(&mut self.block[..most]);
            if skipped == 0 {
                return;
            }
            n -= skipped;
            self.counters.0.dropped.fetch_add(skipped as u64, Ordering::Relaxed);
        }
    }
}

impl std::fmt::Debug for VoiceFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceFeed").field("rate", &self.rate).field("device_rate", &self.device_rate).finish()
    }
}

/// From silence to the full level, or the other way round
fn fade(samples: &mut [f32], out: bool) {
    let len = samples.len() as f32;
    for (n, s) in samples.iter_mut().enumerate() {
        let up = (n as f32 + 0.5) / len;
        *s *= if out { 1.0 - up } else { up };
    }
}

fn loudest(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |most, s| most.max(s.abs()))
}

/// Adds `n` samples that go on from the last ones: those before the end,
/// backwards and upside down, which leaves neither a step nor a corner there.
/// Wherever a voice breaks off, there is then a sound to fade out, in a block
/// of `len` samples. It can be three times as loud ([`keep_down`]).
fn go_on(sound: &mut Vec<f32>, n: usize, len: usize) {
    let Some(end) = sound.len().checked_sub(1) else {
        sound.resize(n, 0.0);
        return;
    };
    let last = sound[end];
    for k in 1..=n {
        // Turned over at the last sample at first, after half a block at zero
        let share = (2 * k) as f32 / len as f32;
        let around = if share < 1.0 { 1.0 + (std::f32::consts::PI * share).cos() } else { 0.0 };
        let before = sound[end.saturating_sub(k)];
        sound.push(last * around - before);
    }
}

/// Makes `more`, which goes on from a sound with this `peak`, about as loud as
/// that was. Not at once, but within an eighth of the block of `len` samples:
/// at once would be an edge. What is still above the peak is rounded off
/// ([`LOUDER`]).
fn keep_down(more: &mut [f32], peak: f32, len: usize) {
    let over = loudest(more);
    if over <= peak {
        return;
    }
    let less = 1.0 - peak / over;
    let room = ((peak * LOUDER).min(1.0) - peak).max(0.0);
    for (k, s) in (1..).zip(more) {
        let share = ((8 * k) as f32 / len as f32).min(1.0);
        *s *= 1.0 - less * (0.5 - 0.5 * (std::f32::consts::PI * share).cos());
        let above = s.abs() - peak;
        if above > 0.0 {
            let rounded = if room > 0.0 { room * (above / room).tanh() } else { 0.0 };
            *s = (peak + rounded).copysign(*s);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use super::super::{PcmProducer, RenderStats, pcm_channel};
    use super::*;
    use crate::drift::Primed;

    const PREFILL_MS: usize = 40;
    const TONE_HZ: f64 = 500.0;
    const LEVEL: f64 = 8192.0;

    /// The headphones' tone, from sample `sent` on
    fn tone(rate: u32, sent: usize, samples: usize) -> Vec<i16> {
        let at = |n| (TAU * TONE_HZ * n as f64 / f64::from(rate)).sin();
        (sent..sent + samples).map(|n| (at(n) * LEVEL) as i16).collect()
    }

    /// Where the sound bends more from sample to sample than the tone does: a
    /// click. A sample repeated at 16 kHz bends it 5 times as much, and 50
    /// times when it is heard at 48 kHz.
    fn clicks(heard: &[f32], rate: u32) -> Vec<usize> {
        let most = LEVEL / 32_768.0 * (TAU * TONE_HZ / f64::from(rate)).powi(2) * 1.1 + 4.0 / 32_768.0;
        let bend = |w: &[f32]| f64::from((w[0] - 2.0 * w[1] + w[2]).abs());
        heard.windows(3).enumerate().filter(|(_, w)| bend(w) > most).map(|(n, _)| n).collect()
    }

    #[track_caller]
    fn no_click(heard: &[f32], rate: u32) {
        let clicks = clicks(heard, rate);
        assert!(clicks.is_empty(), "{} clicks, the first at {} ms", clicks.len(), clicks[0] * 1000 / rate as usize);
    }

    // As BlueCaster's own microphone uses it

    const OWN_RATE: u32 = 48_000;

    fn feed(rate: u32) -> (PcmProducer, VoiceFeed) {
        let prefill = rate as usize * PREFILL_MS / 1000;
        let (producer, consumer) = pcm_channel(rate as usize / 4);
        (producer, VoiceFeed::new(consumer, rate, prefill, OWN_RATE))
    }

    fn stats(feed: &VoiceFeed) -> RenderStats {
        feed.counters.stats()
    }

    /// The headphones' packets of 7.5 ms with a tone, by a clock that is
    /// `ppm` fast, and the microphone's of 512 frames. For `pause`, a time in
    /// seconds and a length, nobody asks. What the microphone took.
    fn run(rate: u32, seconds: usize, ppm: f64, pause: Option<(f64, f64)>) -> (Vec<f32>, VoiceFeed) {
        let (mut producer, mut feed) = feed(rate);
        let packet = rate as usize * 75 / 10_000;
        let (mut heard, mut sent, mut paused) = (Vec::new(), 0usize, 0.0);
        let mut samples = [9.0f32; 512];
        while heard.len() < seconds * OWN_RATE as usize {
            let taken = heard.len() as f64 / f64::from(OWN_RATE);
            if let Some((_, length)) = pause.filter(|(at, _)| paused == 0.0 && taken >= *at) {
                paused = length;
            }
            while sent as f64 / f64::from(rate) <= (taken + paused) * (1.0 + ppm * 1e-6) {
                assert_eq!(producer.push(&tone(rate, sent, packet)), packet);
                sent += packet;
            }
            feed.fill(&mut samples);
            heard.extend_from_slice(&samples);
        }
        (heard, feed)
    }

    #[test]
    fn the_voice_plays_after_the_prefill_without_gaps() {
        for rate in [8_000, 16_000, 32_000, 48_000] {
            let (heard, feed) = run(rate, 2, 0.0, None);
            let first = heard.iter().position(|s| s.abs() > 0.1).unwrap();
            let ms = first * 1000 / OWN_RATE as usize;
            assert!((PREFILL_MS - 15..PREFILL_MS + 25).contains(&ms), "{rate} Hz: after {ms} ms");
            no_click(&heard[first + 480..], OWN_RATE);
            let s = stats(&feed);
            assert_eq!((s.underruns, s.overflow), (0, 0), "{rate} Hz");
            // At most what comes between two requests, and one packet
            assert!(s.dropped <= u64::from(rate) * 18 / 1000, "{rate} Hz");
        }
    }

    /// Two clocks 300 ppm apart are 18 ms apart after a minute
    #[test]
    fn another_clock_is_followed_without_a_click() {
        for ppm in [300.0, -300.0] {
            let (heard, feed) = run(16_000, 60, ppm, None);
            no_click(&heard[4800..], OWN_RATE);
            assert_eq!(stats(&feed).underruns, 0, "{ppm}");
            let level = feed.voice.queued() / 16;
            assert!((PREFILL_MS - 12..PREFILL_MS + 20).contains(&level), "{ppm}: {level} ms");
        }
    }

    /// PipeWire leaves out a packet now and then when the computer is busy:
    /// the voice that came meanwhile is taken up in a few seconds
    #[test]
    fn a_packet_nobody_asked_for_is_taken_up_without_a_click() {
        let (heard, feed) = run(16_000, 10, 0.0, Some((2.0, 0.011)));
        no_click(&heard[4800..], OWN_RATE);
        assert!(stats(&feed).dropped <= 288);
        assert!(feed.voice.queued() / 16 < PREFILL_MS + 15, "{} ms", feed.voice.queued() / 16);
    }

    /// PipeWire can ask for 2048 or 4096 frames at once: longer than the
    /// prefill, so the voice may only start once all of them are there
    #[test]
    fn a_long_packet_of_the_own_microphone_gets_all_of_it() {
        for request in [512, 1024, 2048, 4096] {
            for ppm in [300.0, -300.0] {
                let device = Device { device_rate: OWN_RATE, requests: [request; 2], ..windows(16_000, ppm) };
                let h = play_own(device);
                assert_eq!((h.stats.underruns, h.stats.overflow), (0, 0), "{request}, {ppm}");
                no_click(after_start(&h.samples, OWN_RATE), OWN_RATE);
            }
        }
    }

    #[test]
    fn a_long_pause_is_cut_once_from_one_place_to_the_other() {
        let (heard, feed) = run(16_000, 6, 0.0, Some((2.0, 0.1)));
        // What is left out is what came in the pause
        let dropped = stats(&feed).dropped / 16;
        assert!((85..125).contains(&dropped), "{dropped} ms");
        assert!(feed.voice.queued() / 16 < PREFILL_MS + 20);
        // Faded within a block: far from the jump of a hard cut
        let bend = heard[4800..].windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0.0, f32::max);
        assert!(bend < 0.01, "{bend}");
        assert_eq!(stats(&feed).underruns, 0);
    }

    /// Noise suppression takes time, and all of it is within one request
    #[test]
    fn little_of_what_is_left_out_is_processed() {
        let (mut producer, mut feed) = feed(16_000);
        let count = Arc::new(AtomicUsize::new(0));
        let counted = count.clone();
        // As the noise suppression, it gives each sample 20 ms late
        let mut held = std::collections::VecDeque::from(vec![0i16; 320]);
        producer.set_processing(Box::new(move |pcm| {
            counted.fetch_add(pcm.len(), Ordering::Relaxed);
            for s in pcm {
                held.push_back(*s);
                *s = held.pop_front().unwrap();
            }
        }));
        let (mut heard, mut sent, mut most) = (Vec::new(), 0, 0);
        let mut samples = [0.0f32; 480];
        for n in 0..300 {
            // Nobody asks for 170 ms
            let packets = if n == 100 { 18 } else { 1 };
            for _ in 0..packets {
                producer.push(&tone(16_000, sent, 160));
                sent += 160;
            }
            count.store(0, Ordering::Relaxed);
            feed.fill(&mut samples);
            most = most.max(count.load(Ordering::Relaxed));
            heard.extend_from_slice(&samples);
        }
        let dropped = stats(&feed).dropped / 16;
        assert!((155..195).contains(&dropped), "{dropped} ms");
        // With the request's own two or three blocks and the one that is faded
        assert!(most <= 16 * (PROCESSED_MS + 4 * BLOCK_MS), "{most}");
        // Of what was before the cut, this processing holds nothing any more
        let bend = heard[9600..].windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0.0, f32::max);
        assert!(bend < 0.01, "{bend}");
    }

    #[test]
    fn a_voice_that_stops_leaves_silence() {
        let (mut producer, mut feed) = feed(16_000);
        producer.push(&[8192; 1600]);
        let mut samples = vec![9.0f32; OWN_RATE as usize];
        samples.chunks_mut(512).for_each(|s| feed.fill(s));
        assert!(samples[samples.len() / 2..].iter().all(|&s| s == 0.0));
        assert_eq!((stats(&feed).underruns, stats(&feed).queued), (1, 0));
    }

    /// The voice ends everywhere in a packet, so everywhere in a block, and
    /// comes back
    #[test]
    fn a_voice_that_breaks_off_has_no_edge() {
        // A tone, and the first harmonics of a voice, as loud as a voice gets
        for partials in [&[(TONE_HZ, 1.0)][..], &[(150.0, 1.6), (300.0, 1.2), (450.0, 0.8), (900.0, 0.4)]] {
            for rate in [8_000, 16_000, 32_000] {
                let sound = |n: usize| {
                    let at = |(hz, share): &(f64, f64)| share * (TAU * hz * n as f64 / f64::from(rate) + 0.7).sin();
                    partials.iter().map(at).sum::<f64>() * LEVEL
                };
                let bend = |w: &[f32]| (w[0] - 2.0 * w[1] + w[2]).abs();
                let voice: Vec<i16> = (0..rate as usize).map(|n| sound(n) as i16).collect();
                let exact: Vec<f32> = (0..rate as usize).map(|n| (sound(n) / 32_768.0) as f32).collect();
                let own = exact.windows(3).map(bend).fold(0.0, f32::max);
                let peak = loudest(&exact);
                let prefill = rate as usize * PREFILL_MS / 1000;
                let mut worst = 0.0f32;
                for packet in [rate as usize * 75 / 10_000, rate as usize / 100] {
                    let request = rate as usize / 100;
                    for more in (0..packet).step_by(rate as usize / 8000) {
                        let (mut producer, consumer) = pcm_channel(rate as usize);
                        let mut feed = VoiceFeed::for_device(consumer, rate, prefill, rate);
                        // So much of it, a gap of 100 ms, and it goes on
                        let first = prefill + 4 * packet + more;
                        let (mut sent, mut heard) = (0, Vec::new());
                        for part in 0..30 {
                            let time = (part + 5) * request;
                            let until = if time < first + rate as usize / 10 { time.min(first) } else { time };
                            while sent < until {
                                let next = (sent + packet).min(until);
                                producer.push(&voice[sent..next]);
                                sent = next;
                            }
                            let from = heard.len();
                            heard.resize(from + request, 0.0);
                            feed.fill(&mut heard[from..]);
                        }
                        assert_eq!(stats(&feed).underruns, 1, "{rate} Hz, {packet}, {more}");
                        let most = heard.windows(3).map(bend).fold(0.0, f32::max);
                        worst = worst.max(most / own);
                        assert!(most < 2.0 * own, "{rate} Hz, {packet}, {more}: {most} for {own}");
                        let most = loudest(&heard);
                        assert!(most < 1.2 * peak && most < 1.0, "{rate} Hz, {packet}, {more}: {most} for {peak}");
                    }
                }
                println!("{rate} Hz, peak {peak:.2}: bends {worst:.2} times as much as the sound");
            }
        }
    }

    #[test]
    fn a_sound_goes_on_from_where_it_is() {
        for hz in [50.0, 300.0, 440.0, 3000.0] {
            for phase in 0..16 {
                let tone = |n: usize| (TAU * hz * n as f64 / 8000.0 + f64::from(phase)).sin() as f32;
                let mut sound: Vec<f32> = (0..80).map(tone).collect();
                go_on(&mut sound, 40, 80);
                assert_eq!(sound.len(), 120);
                let was = loudest(&sound[..80]);
                keep_down(&mut sound[80..], was, 80);
                let goes_on = loudest(&sound[80..]);
                assert!(goes_on <= (was * LOUDER).min(1.0) + 1e-6, "{hz} Hz, {phase}: {goes_on} after {was}");
                // No corner at the join: it bends no more than the tone
                let own = (TAU * hz / 8000.0).powi(2) as f32;
                assert!((sound[78] - 2.0 * sound[79] + sound[80]).abs() < own + 0.02, "{hz} Hz, {phase}");
            }
        }
        // Nothing to go on from
        let mut none = Vec::new();
        go_on(&mut none, 3, 4);
        assert_eq!(none, [0.0; 3]);
        let mut one = vec![0.5];
        go_on(&mut one, 2, 4);
        assert_eq!(one.len(), 3);
        // Nor after silence, or louder than full scale
        keep_down(&mut none, 0.0, 4);
        assert_eq!(none, [0.0; 3]);
        let mut full = [1.5, -2.0, 1.2];
        keep_down(&mut full, 1.0, 4);
        assert!(loudest(&full) <= 1.0);
    }

    /// The device's thread may not allocate. The buffers change places in a
    /// block, so each has to have room for the longest.
    #[test]
    fn neither_a_gap_nor_a_cut_makes_a_buffer_grow() {
        for rate in [8_000, 16_000, 32_000] {
            let block = rate as usize * BLOCK_MS / 1000;
            let (mut producer, consumer) = pcm_channel(rate as usize);
            let mut feed = VoiceFeed::for_device(consumer, rate, rate as usize * PREFILL_MS / 1000, rate);
            let rooms = |f: &VoiceFeed| [&f.input, &f.old, &f.last, &f.ready].map(|b| b.capacity());
            let new = rooms(&feed);
            let (mut sent, mut out) = (0, vec![0.0f32; block]);
            let mut push = |samples: usize| {
                assert_eq!(producer.push(&tone(rate, sent, samples)), samples);
                sent += samples;
            };
            let mut before = stats(&feed);
            // It breaks off all over a block, after no, one or two cuts
            for more in (0..block).step_by(rate as usize / 8000) {
                for cuts in 0..3 {
                    push(rate as usize / 10 + more);
                    for _ in 0..4 {
                        feed.fill(&mut out);
                        assert_eq!(rooms(&feed), new, "{rate} Hz, {more}, {cuts}");
                    }
                    for _ in 0..cuts {
                        // Far too much waits at the end of a window
                        push(rate as usize / 2);
                        let dropped = stats(&feed).dropped;
                        while stats(&feed).dropped == dropped {
                            assert!(feed.playing());
                            feed.fill(&mut out);
                            assert_eq!(rooms(&feed), new, "{rate} Hz, {more}, {cuts}");
                        }
                    }
                    while feed.playing() {
                        feed.fill(&mut out);
                        assert_eq!(rooms(&feed), new, "{rate} Hz, {more}, {cuts}");
                    }
                    let now = stats(&feed);
                    assert_eq!(now.underruns, before.underruns + 1);
                    before = now;
                }
            }
        }
    }

    #[test]
    fn the_processing_changes_what_is_heard() {
        let (mut producer, mut feed) = feed(48_000);
        producer.set_processing(Box::new(|pcm| pcm.iter_mut().for_each(|s| *s /= 2)));
        producer.push(&[8192; 9600]);
        // Of what is older than the prefill, nothing is played
        let mut samples = vec![0.0f32; 1200];
        feed.fill(&mut samples);
        assert!(samples[480..].iter().all(|&s| (s - 0.125).abs() < 1e-4));
    }

    // As an output device uses it

    /// The device does not ask at this second for so many seconds, and then
    /// for what it missed, or not
    #[derive(Clone, Copy)]
    struct Pause {
        at: f64,
        length: f64,
        made_up: bool,
    }

    /// An output device and its clock against the headphones'
    #[derive(Clone, Copy)]
    struct Device {
        rate: u32,
        device_rate: u32,
        /// How much faster than the headphones' its clock is
        ppm: f64,
        /// The samples of a request, and the ones after half of the time
        requests: [usize; 2],
        seconds: usize,
        pause: Option<Pause>,
    }

    /// The device of most virtual cables: 10 ms at a time
    fn windows(rate: u32, ppm: f64) -> Device {
        let request = rate as usize / 100;
        Device { rate, device_rate: rate, ppm, requests: [request; 2], seconds: 60, pause: None }
    }

    struct Heard {
        samples: Vec<f32>,
        stats: RenderStats,
        /// Requests with samples dropped or repeated for the clock's sake
        steps: usize,
        /// What waited after a request, in ms: on average, the least and the
        /// most, of the last two thirds of the time
        waits: [f64; 3],
        /// The highest and the lowest speed
        speeds: [i32; 2],
    }

    fn play(device: Device, old: bool) -> Heard {
        play_with(device, old, usize::MAX)
    }

    /// [`VoiceFeed::new`] or [`VoiceFeed::for_device`]
    type Make = fn(PcmConsumer, u32, usize, u32) -> VoiceFeed;

    /// As BlueCaster's own microphone reads it
    fn play_own(device: Device) -> Heard {
        play_through(device, Some(VoiceFeed::new), 0)
    }

    /// `old`: as it was before, with samples dropped and repeated; it read
    /// `old_block` at a time
    fn play_with(device: Device, old: bool, old_block: usize) -> Heard {
        play_through(device, (!old).then_some(VoiceFeed::for_device), old_block)
    }

    fn play_through(device: Device, make: Option<Make>, old_block: usize) -> Heard {
        let Device { rate, device_rate, ppm, requests, seconds, pause } = device;
        let prefill = rate as usize * PREFILL_MS / 1000;
        let (mut producer, mut consumer) = pcm_channel(rate as usize / 4);
        let mut primed = Primed::new(rate, prefill, requests[0]);
        let mut feed = None;
        if let Some(make) = make {
            let (p, c) = pcm_channel(rate as usize / 4);
            producer = p;
            feed = Some(make(c, rate, prefill, device_rate));
        } else {
            assert_eq!(rate, device_rate);
        }
        let packet = rate as usize * 75 / 10_000;
        let (mut samples, mut sent, mut steps, mut paused) = (Vec::new(), 0usize, 0, 0.0);
        let (mut waits, mut speeds) = (Vec::new(), [i32::MIN, i32::MAX]);
        // The headphones' time
        let second = f64::from(device_rate) * (1.0 + ppm * 1e-6);
        let mut now = 0.0;
        while now < seconds as f64 {
            let mut request = requests[usize::from(now >= seconds as f64 / 2.0)];
            now += request as f64 / second;
            if let Some(pause) = pause.filter(|p| paused == 0.0 && now >= p.at) {
                paused = pause.length;
                now += paused;
                if pause.made_up {
                    request += (paused * second) as usize;
                }
            }
            while sent as f64 / f64::from(rate) <= now {
                producer.push(&tone(rate, sent, packet));
                sent += packet;
            }
            let from = samples.len();
            samples.resize(from + request, 9.0);
            let wait = if let Some(feed) = &mut feed {
                feed.fill(&mut samples[from..]);
                let ppm = stats(feed).ratio_ppm;
                speeds = [speeds[0].max(ppm), speeds[1].min(ppm)];
                let ready = (feed.ready.len() - feed.at) as f64 / f64::from(device_rate);
                (feed.voice.queued() + feed.resampler.latency()) as f64 / f64::from(rate) + ready
            } else {
                let mut out = vec![0i16; request];
                for part in out.chunks_mut(old_block) {
                    let r = primed.pull(&mut consumer.queue, part);
                    steps += usize::from(r.dropped + r.duplicated > 0);
                }
                samples.truncate(from);
                samples.extend(out.iter().map(|&s| f32::from(s) / 32_768.0));
                consumer.queued() as f64 / f64::from(rate)
            };
            if now > seconds as f64 / 3.0 {
                waits.push(wait * 1000.0);
            }
        }
        let mean = waits.iter().sum::<f64>() / waits.len() as f64;
        let waits = [mean, waits.iter().copied().fold(f64::MAX, f64::min), waits.iter().copied().fold(0.0, f64::max)];
        let stats = feed.map_or_else(|| consumer.stats(), |f| f.counters.stats());
        Heard { samples, stats, steps, waits, speeds }
    }

    /// What is heard after the first sound has faded in
    fn after_start(samples: &[f32], rate: u32) -> &[f32] {
        let first = samples.iter().position(|s| s.abs() > 0.1).expect("a sound");
        &samples[first + rate as usize / 50..]
    }

    /// The tone's pitch in each tenth of a second, from its zero crossings
    fn pitches(samples: &[f32], rate: u32) -> Vec<f64> {
        let part = |part: &[f32]| {
            let up = |(n, w): (usize, &[f32])| {
                (w[0] < 0.0 && w[1] >= 0.0).then(|| n as f64 + f64::from(w[0] / (w[0] - w[1])))
            };
            let ups: Vec<f64> = part.windows(2).enumerate().filter_map(up).collect();
            (ups.len() - 1) as f64 * f64::from(rate) / (ups[ups.len() - 1] - ups[0])
        };
        samples.chunks_exact(rate as usize / 10).map(part).collect()
    }

    #[test]
    fn an_output_device_with_another_clock_gets_every_sample_once() {
        for rate in [8_000, 16_000, 32_000] {
            for ppm in [0.0, 300.0, -300.0, 2000.0, -2000.0] {
                let h = play(windows(rate, ppm), false);
                let s = h.stats;
                let [mean, least, most] = h.waits;
                println!("{rate} Hz {ppm:+} ppm: waits {mean:.1} ms ({least:.1} to {most:.1}), {:?} ppm", h.speeds);
                let heard = after_start(&h.samples, rate);
                no_click(heard, rate);
                assert_eq!((s.underruns, s.overflow), (0, 0), "{ppm}: {s:?}");
                // Only of what came before the first sound
                assert!(s.dropped <= u64::from(rate) / 100, "{ppm}: {s:?}");
                assert!(least > 20.0 && most < 65.0, "{rate} Hz {ppm}: {least} to {most} ms");
                for pitch in pitches(heard, rate) {
                    assert!((pitch / TONE_HZ - 1.0).abs() <= MAX_SPEED + 1e-4, "{ppm}: {pitch} Hz");
                }
            }
        }
    }

    #[test]
    fn dropping_and_repeating_samples_clicked() {
        for ppm in [300.0, -300.0, 2000.0, -2000.0] {
            let (old, new) = (play(windows(16_000, ppm), true), play(windows(16_000, ppm), false));
            let heard = clicks(after_start(&old.samples, 16_000), 16_000).len();
            println!("{ppm:+} ppm: {} steps, {heard} bends, waits {:?} -> {:?} ms", old.steps, old.waits, new.waits);
            assert!(old.steps > 0 && heard > 0, "{ppm}");
        }
    }

    #[test]
    fn a_request_that_a_device_leaves_out_is_no_click() {
        for (length, made_up) in [(0.01, true), (0.01, false), (0.02, true), (0.02, false)] {
            let pause = Some(Pause { at: 3.0, length, made_up });
            let h = play(Device { pause, seconds: 20, ..windows(16_000, 0.0) }, false);
            no_click(after_start(&h.samples, 16_000), 16_000);
            assert_eq!(h.stats.underruns, 0, "{length} {made_up}");
            assert!(h.stats.dropped <= 160, "{length} {made_up}: {:?}", h.stats);
        }
    }

    #[test]
    fn a_device_that_pauses_for_long_continues_with_the_present() {
        let pause = Some(Pause { at: 3.0, length: 0.15, made_up: false });
        let h = play(Device { pause, seconds: 20, ..windows(16_000, 0.0) }, false);
        let cut = h.stats.dropped / 16;
        assert!((135..175).contains(&cut), "{cut} ms");
        assert_eq!((h.stats.underruns, h.stats.overflow), (0, 0));
        // One place, faded over 5 ms: 80 samples
        let clicks = clicks(after_start(&h.samples, 16_000), 16_000);
        if let (Some(first), Some(last)) = (clicks.first(), clicks.last()) {
            assert!(last - first < 100, "{first} to {last}");
        }
        assert!(h.waits[2] < 65.0, "{:?}", h.waits);
    }

    #[test]
    fn a_device_at_another_rate_is_the_same() {
        for (rate, device_rate, request) in [(16_000, 48_000, 512), (16_000, 44_100, 441), (8_000, 48_000, 1024)] {
            let device = Device { device_rate, requests: [request; 2], ..windows(rate, -300.0) };
            let h = play(device, false);
            no_click(after_start(&h.samples, device_rate), device_rate);
            assert_eq!((h.stats.underruns, h.stats.overflow), (0, 0), "{rate} to {device_rate}");
        }
    }

    /// PipeWire's largest packets are longer than the prefill
    #[test]
    fn a_device_that_asks_for_more_than_the_prefill_gets_it() {
        for request in [2048, 4096] {
            let device = Device { device_rate: 48_000, requests: [request; 2], ..windows(16_000, 300.0) };
            let h = play(device, false);
            no_click(after_start(&h.samples, 48_000), 48_000);
            assert_eq!((h.stats.underruns, h.stats.overflow), (0, 0), "{request}: {:?}", h.stats);
        }
    }

    /// The queue has no room for the prefill beside the largest one, so the
    /// start has nothing to spare
    #[test]
    fn a_device_that_asks_for_most_of_the_queue_settles() {
        let device = Device { device_rate: 48_000, requests: [8192; 2], ..windows(16_000, 300.0) };
        let h = play(device, false);
        assert!(h.stats.underruns <= 3 && h.stats.overflow == 0, "{:?}", h.stats);
        no_click(&h.samples[10 * 48_000..], 48_000);
    }

    #[test]
    fn a_device_that_changes_its_requests_has_one_gap_at_most() {
        let device = Device { device_rate: 48_000, requests: [480, 4096], ..windows(16_000, 0.0) };
        let h = play(device, false);
        assert!(h.stats.underruns <= 1, "{:?}", h.stats);
        no_click(&h.samples[45 * 48_000..], 48_000);
    }

    #[test]
    fn what_a_filter_still_holds_does_not_come_after_the_gap() {
        // It gives each sample 10 ms late
        let (mut producer, consumer) = pcm_channel(4000);
        let mut held = std::collections::VecDeque::from(vec![0i16; 160]);
        producer.set_processing(Box::new(move |pcm| {
            for s in pcm {
                held.push_back(*s);
                *s = held.pop_front().unwrap();
            }
        }));
        let mut feed = VoiceFeed::for_device(consumer, 16_000, 640, 16_000);
        let hear = |feed: &mut VoiceFeed| {
            let mut heard = vec![0.0f32; 3200];
            heard.chunks_mut(160).for_each(|request| feed.fill(request));
            heard.iter().any(|s| s.abs() > 0.01)
        };
        producer.push(&[8192; 1600]);
        assert!(hear(&mut feed));
        assert_eq!(stats(&feed).underruns, 1);
        // The next words are silent
        producer.push(&[0; 1600]);
        assert!(!hear(&mut feed));
    }

    /// Of 0 to 1, the same ones each time
    struct Random(u32);

    impl Random {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            f64::from(self.0) / 4_294_967_296.0
        }
    }

    /// Packets of 7.5 ms, each up to `late` ms late at random, a few of them
    /// by `more` ms on top (their share and the ms), and a device that asks
    /// for 10 ms each time, up to 5 ms late. The gaps in so many minutes.
    fn gaps_when_late(ppm: f64, prefill_ms: usize, late: f64, more: (f64, f64), minutes: u32, seed: u32) -> u64 {
        const RATE: u32 = 16_000;
        let (mut producer, consumer) = pcm_channel(RATE as usize / 4);
        let mut feed = VoiceFeed::for_device(consumer, RATE, 16 * prefill_ms, RATE);
        let mut random = Random(0x0123_4567 ^ seed);
        let mut comes = |n: usize, after: f64| {
            let more = if random.next() < more.0 { more.1 } else { 0.0 };
            // None overtakes another
            after.max(n as f64 * 7.5 + random.next() * late + more)
        };
        let mut asks = Random(0x89ab_cdef ^ seed);
        let (mut sent, mut next) = (0, comes(0, 0.0));
        let mut samples = [0.0f32; 160];
        for request in 0..minutes * 60 * 100 {
            let now = f64::from(request) * 10.0 * (1.0 - ppm * 1e-6) + asks.next() * 5.0;
            while next <= now {
                producer.push(&[1000; 120]);
                sent += 1;
                next = comes(sent, next);
            }
            feed.fill(&mut samples);
        }
        assert_eq!(stats(&feed).overflow, 0);
        stats(&feed).underruns
    }

    /// Of the packets, 0.5 % come 30 ms later
    const FAR_TOO_LATE: (f64, f64) = (0.005, 30.0);

    /// The prefill of a call, and the one of the shorter call buffer. In a
    /// minute, clocks 300 ppm apart are 18 ms apart, more than is to spare.
    #[test]
    fn packets_that_come_late_leave_no_gap() {
        for ppm in [300.0, -300.0, 2000.0, -2000.0] {
            for prefill_ms in [30, 40] {
                for late in [0.0, 15.0] {
                    let gaps = gaps_when_late(ppm, prefill_ms, late, (0.0, 0.0), 1, 0);
                    assert_eq!(gaps, 0, "{ppm:+} ppm, {prefill_ms} ms, {late} ms late");
                }
            }
            // What the shorter one costs
            let [short, usual] = [30, 40].map(|prefill_ms| gaps_when_late(ppm, prefill_ms, 5.0, FAR_TOO_LATE, 1, 0));
            println!("{ppm:+} ppm, 30 ms late: {short} gaps with 30 ms, {usual} with 40 ms");
            assert!(usual <= 10 && short > 3 * usual, "{ppm:+} ppm: {short}, {usual}");
        }
    }

    /// `cargo test --release -p audio-render -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn gaps_a_minute_with_packets_far_too_late() {
        const MINUTES: u32 = 5;
        for ppm in [0.0, 300.0, -300.0, 1000.0, -1000.0, 2000.0, -2000.0, 4000.0, -4000.0] {
            let [short, usual] = [30, 40].map(|prefill_ms| {
                let runs = (1..=20u32).map(|run| {
                    let seed = run.wrapping_mul(0x9e37_79b9);
                    gaps_when_late(ppm, prefill_ms, 5.0, FAR_TOO_LATE, MINUTES, seed) as f64 / f64::from(MINUTES)
                });
                let runs: Vec<f64> = runs.collect();
                let mean = runs.iter().sum::<f64>() / runs.len() as f64;
                let least = runs.iter().copied().fold(f64::MAX, f64::min);
                format!("{mean:.1} ({least:.1} to {:.1})", runs.iter().copied().fold(0.0, f64::max))
            });
            println!("{ppm:+} ppm: gaps a minute {short} with 30 ms, {usual} with 40 ms");
        }
    }

    /// `cargo test --release -p audio-render -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn clicks_a_minute_and_waits() {
        const MINUTES: usize = 20;
        for ppm in [0.0, 50.0, -50.0, 300.0, -300.0, 2000.0, -2000.0] {
            // A cable on Windows, and PipeWire's 512 frames
            for (what, request, old_block) in [("10 ms", 160, 160), ("10.7 ms in blocks", 171, 80)] {
                let device = Device { requests: [request; 2], seconds: MINUTES * 60, ..windows(16_000, ppm) };
                let (old, new) = (play_with(device, true, old_block), play(device, false));
                let bends = clicks(after_start(&new.samples, 16_000), 16_000).len();
                println!(
                    "{ppm:+} ppm, {what}: {:.1} -> {:.1} clicks a minute, waits {:.1?} -> {:.1?} ms",
                    old.steps as f64 / MINUTES as f64,
                    bends as f64 / MINUTES as f64,
                    old.waits,
                    new.waits
                );
            }
        }
    }

    /// `cargo test --release -p audio-render -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn cpu_time_for_a_second_of_audio() {
        const SECONDS: usize = 600;
        for (rate, device_rate) in [(8_000, 8_000), (16_000, 16_000), (32_000, 32_000), (16_000, 48_000)] {
            let packet = vec![1000i16; rate as usize / 100];
            let prefill = rate as usize * PREFILL_MS / 1000;
            let (mut producer, consumer) = pcm_channel(rate as usize / 4);
            let mut feed = VoiceFeed::for_device(consumer, rate, prefill, device_rate);
            let mut samples = vec![0.0f32; device_rate as usize / 100];
            let started = std::time::Instant::now();
            for _ in 0..SECONDS * 100 {
                producer.push(&packet);
                feed.fill(&mut samples);
                std::hint::black_box(&samples);
            }
            let new = started.elapsed().as_secs_f64() * 1e6 / SECONDS as f64;
            let (mut producer, mut consumer) = pcm_channel(rate as usize / 4);
            let mut primed = Primed::new(rate, prefill, packet.len());
            let mut out = packet.clone();
            let started = std::time::Instant::now();
            for _ in 0..SECONDS * 100 {
                producer.push(&packet);
                primed.pull(&mut consumer.queue, &mut out);
                std::hint::black_box(&out);
            }
            let old = started.elapsed().as_secs_f64() * 1e6 / SECONDS as f64;
            println!("{rate} to {device_rate} Hz: {old:.1} -> {new:.1} us per second of audio");
        }
    }
}
