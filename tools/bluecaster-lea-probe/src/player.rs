//! The LC3 streams to hear (`--play`): decoded, and mixed into left and
//! right. Vendor codecs are only recorded.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use bluecaster_emu_host::Sdu;
use lc3_sys::Lc3Decoder;

use crate::ascs::{Endpoint, LC3};
use crate::describe::{codec, field};
use crate::log::{log, warn};
use crate::output::Output;

/// Of the output; the decoders resample to it
pub const RATE: u32 = 48_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Play {
    /// Its number in the list, or a part of its name
    pub device: String,
    pub gain: f32,
    pub buffer_ms: u32,
}

pub struct Player {
    gain: f32,
    queues: Arc<Mutex<Queues>>,
    _output: Output,
}

/// What waits to be played, for left and right
struct Queues {
    channels: [Queue; 2],
    /// Samples that wait before a channel starts
    prefill: usize,
    underruns: u32,
}

#[derive(Default)]
struct Queue {
    samples: VecDeque<f32>,
    playing: bool,
}

impl Queues {
    fn new(buffer_ms: u32) -> Queues {
        Queues { channels: Default::default(), prefill: (RATE / 1000 * buffer_ms) as usize, underruns: 0 }
    }

    /// The clocks of the radio and of the output differ: what is too much
    /// goes
    fn add(&mut self, channel: usize, samples: &[f32]) {
        let queue = &mut self.channels[channel].samples;
        queue.extend(samples);
        if queue.len() > self.prefill * 4 {
            queue.drain(..queue.len() - self.prefill);
        }
    }

    /// Left and right in turn. A channel that runs dry is silent until enough
    /// waits again
    fn fill(&mut self, output: &mut [f32]) {
        output.fill(0.0);
        let frames = output.len() / 2;
        for (side, queue) in self.channels.iter_mut().enumerate() {
            queue.playing |= queue.samples.len() >= self.prefill;
            if !queue.playing {
                continue;
            }
            if queue.samples.len() < frames {
                queue.playing = false;
                self.underruns += 1;
                continue;
            }
            for (frame, sample) in output.as_chunks_mut::<2>().0.iter_mut().zip(queue.samples.drain(..frames)) {
                frame[side] = sample;
            }
        }
    }
}

fn lock(queues: &Mutex<Queues>) -> MutexGuard<'_, Queues> {
    queues.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Player {
    pub fn start(play: &Play) -> Result<Player, String> {
        let queues = Arc::new(Mutex::new(Queues::new(play.buffer_ms)));
        let filled = queues.clone();
        let output = Output::start(&play.device, move |samples| lock(&filled).fill(samples))?;
        let name = output.name();
        // A dongle that is itself the source would send what it receives
        if name.contains("FMA120") {
            warn(&format!("play: {name} is the source itself, so its sound comes back to it"));
        }
        log(&format!("play: {name}, gain {:.2}, buffer {} ms", play.gain, play.buffer_ms));
        Ok(Player { gain: play.gain, queues, _output: output })
    }

    pub fn report(&self) -> String {
        let queues = lock(&self.queues);
        let [left, right] = queues.channels.each_ref().map(|c| c.samples.len() * 1000 / RATE as usize);
        format!("play: buffered {left}/{right} ms, {} underruns", queues.underruns)
    }

    /// The decoders for the endpoints of a stream, each with its number. None:
    /// nothing of it can be played
    pub fn attach<'a>(&self, stream: u16, endpoints: impl Iterator<Item = (usize, &'a Endpoint)>) -> Option<Decoders> {
        let mut decoders = Decoders { frames: Vec::new(), blocks: 1, gain: self.gain, queues: self.queues.clone() };
        for (number, endpoint) in endpoints {
            match decoders.add(endpoint) {
                Ok(what) => log(&format!("play: CIS 0x{stream:04X} ASE {number} {what}")),
                Err(why) => log(&format!("play: CIS 0x{stream:04X} ASE {number} is not played: {why}")),
            }
        }
        (!decoders.frames.is_empty()).then_some(decoders)
    }
}

/// For one stream
pub struct Decoders {
    /// In the order of an SDU's frames
    frames: Vec<FrameDecoder>,
    /// How often that order repeats in an SDU
    blocks: usize,
    gain: f32,
    queues: Arc<Mutex<Queues>>,
}

struct FrameDecoder {
    decoder: Lc3Decoder,
    /// Of a frame
    length: usize,
    left: bool,
    right: bool,
}

impl Decoders {
    /// Returns what it is
    fn add(&mut self, endpoint: &Endpoint) -> Result<String, String> {
        if endpoint.codec.format != LC3 {
            return Err(format!("no decoder for {}", codec(endpoint.codec)));
        }
        let number = |kind| {
            let bytes = field(&endpoint.configuration, kind)?;
            Some(bytes.iter().rev().fold(0, |n, b| n << 8 | u32::from(*b)))
        };
        // Assigned Numbers, 6.12.5.1
        let rate = match number(1) {
            Some(3) => 16_000,
            Some(1) => 8_000,
            Some(5) => 24_000,
            Some(6) => 32_000,
            Some(8) => 48_000,
            other => return Err(format!("sampling frequency {other:?}")),
        };
        let duration = if number(2) == Some(0) { 7_500 } else { 10_000 };
        let length = number(4).ok_or("no frame length")?;
        // Mono if it says nothing: on both sides. Else even bits are left
        let allocation = number(3).unwrap_or(0);
        let places = (0..32).filter(|bit| allocation >> bit & 1 == 1).map(|bit| (bit % 2 == 0, bit % 2 == 1));
        let places: Vec<_> = if allocation == 0 { vec![(true, true)] } else { places.collect() };
        for (left, right) in places {
            let decoder = Lc3Decoder::with_pcm_rate(duration, rate, RATE).map_err(|e| e.to_string())?;
            self.frames.push(FrameDecoder { decoder, length: length as usize, left, right });
        }
        self.blocks = self.blocks.max(number(5).unwrap_or(1) as usize);
        let ms = f64::from(duration) / 1000.0;
        Ok(format!("LC3 {rate} Hz {ms:.1} ms {length} octets, allocation 0x{allocation:X}"))
    }

    pub fn play(&mut self, sdu: &Sdu) {
        let good = sdu.status == 0;
        let mut frames = sdu.data.as_slice();
        for _ in 0..self.blocks {
            for frame in &mut self.frames {
                let data;
                (data, frames) = frames.split_at(frame.length.min(frames.len()));
                let mut pcm = vec![0; frame.decoder.frame_samples()];
                // The source has nothing to play: silence. For one that is
                // lost, or is no frame, the decoder makes something up
                if !(good && sdu.data.is_empty()) {
                    let decoded = good && frame.decoder.decode(Some(data), &mut pcm, 1).is_ok();
                    if !decoded {
                        let _ = frame.decoder.decode(None, &mut pcm, 1);
                    }
                }
                let samples: Vec<f32> =
                    pcm.iter().map(|s| (f32::from(*s) / 32768.0 * self.gain).clamp(-1.0, 1.0)).collect();
                let mut queues = lock(&self.queues);
                for (side, wanted) in [frame.left, frame.right].into_iter().enumerate() {
                    if wanted {
                        queues.add(side, &samples);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ascs::{Endpoints, Preferred};
    use lc3_sys::Lc3Encoder;

    fn decoders() -> Decoders {
        let queues = Arc::new(Mutex::new(Queues::new(10)));
        Decoders { frames: Vec::new(), blocks: 1, gain: 0.5, queues }
    }

    /// An endpoint that was set up with this codec and configuration
    fn endpoints(codec: [u8; 5], configuration: &[u8]) -> Endpoints {
        let mut e = Endpoints::new(1, 0, Preferred { framing: 0, retransmissions: 2, latency: 20 });
        e.write(&[&[1, 1, 1, 2, 2][..], &codec, &[configuration.len() as u8], configuration].concat());
        e
    }

    fn sdu(status: u8, data: Vec<u8>) -> Sdu {
        Sdu { stream: 1, sequence: 0, time_stamp: None, status, data }
    }

    #[test]
    fn a_channel_waits_until_enough_is_there() {
        let mut queues = Queues::new(1); // 48 samples
        let mut output = [9.0; 80];
        queues.add(0, &[0.5; 47]);
        queues.fill(&mut output);
        assert_eq!(output, [0.0; 80]);
        queues.add(0, &[0.5; 1]);
        queues.fill(&mut output);
        assert_eq!((output[0], output[1], output[78], queues.underruns), (0.5, 0.0, 0.5, 0));
        // 8 are left: silence, until 48 are there again
        queues.fill(&mut output);
        queues.fill(&mut output);
        assert_eq!((output, queues.underruns), ([0.0; 80], 1));
        queues.add(1, &[0.1; 193]);
        assert_eq!(queues.channels[1].samples.len(), 48);
    }

    #[test]
    fn both_channels_of_a_stream_are_played() {
        // 16 kHz, 10 ms, front left and right, 40 bytes, two blocks
        let e = endpoints([6, 0, 0, 0, 0], &[2, 1, 3, 2, 2, 1, 5, 3, 3, 0, 0, 0, 3, 4, 40, 0, 2, 5, 2]);
        let mut d = decoders();
        assert_eq!(d.add(&e.all()[0]).unwrap(), "LC3 16000 Hz 10.0 ms 40 octets, allocation 0x3");
        assert_eq!((d.frames.len(), d.blocks), (2, 2));
        let tone: Vec<i16> = (0..160).map(|i| if i / 8 % 2 == 0 { 12_000 } else { -12_000 }).collect();
        let frame = |encoder: &mut Lc3Encoder, pcm: &[i16]| {
            let mut frame = [0; 40];
            encoder.encode(pcm, 1, &mut frame).unwrap();
            frame
        };
        let mut encoders = [(); 2].map(|()| Lc3Encoder::new(10_000, 16_000).unwrap());
        let [left, right] = &mut encoders;
        let blocks = [frame(left, &tone), frame(right, &[0; 160]), frame(left, &tone), frame(right, &[0; 160])];
        d.play(&sdu(0, blocks.concat()));
        let queues = lock(&d.queues);
        let loudest = |side: usize| queues.channels[side].samples.iter().fold(0f32, |most, s| most.max(s.abs()));
        assert_eq!(queues.channels.each_ref().map(|c| c.samples.len()), [960; 2]);
        assert!((0.1..=0.5).contains(&loudest(0)) && loudest(1) < 0.01, "{} {}", loudest(0), loudest(1));
    }

    #[test]
    fn what_is_missing_keeps_its_time() {
        let e = endpoints([6, 0, 0, 0, 0], &[2, 1, 8, 2, 2, 1, 3, 4, 100, 0]);
        let mut d = decoders();
        d.add(&e.all()[0]).unwrap();
        for sdu in [sdu(0, vec![]), sdu(2, vec![]), sdu(0, vec![1; 7])] {
            d.play(&sdu);
        }
        let queues = lock(&d.queues);
        assert_eq!(queues.channels.each_ref().map(|c| c.samples.len()), [1440; 2]);
    }

    #[test]
    fn other_codecs_are_not_played() {
        let e = endpoints([0xFF, 0x0A, 0, 2, 0], &[2, 0x81, 8]);
        let why = decoders().add(&e.all()[0]).unwrap_err();
        assert_eq!(why, "no decoder for vendor company 0x000A codec 0x0002");
        let e = endpoints([6, 0, 0, 0, 0], &[2, 1, 7, 3, 4, 100, 0]);
        assert_eq!(decoders().add(&e.all()[0]).unwrap_err(), "sampling frequency Some(7)");
    }
}
