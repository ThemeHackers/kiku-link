//! Whole cables, simulated: apps that write and read packets the way Windows
//! does, on a performance counter the tests move.

extern crate std;

use std::vec::Vec;
use std::{format, vec};

use super::*;

const FREQ: u64 = 10_000_000;
const MS: u64 = FREQ / 1000;
/// As in the driver
const RING: usize = 128 * 1024;

fn pcm(sample_rate: u32, valid_bits: u16, container_bits: u16) -> Format {
    Format { sample_rate, channels: 2, container_bits, valid_bits }
}

const FULL: Gains = [UNITY; 2];

const DEFAULT: Format = Format { sample_rate: 48_000, channels: 2, container_bits: 32, valid_bits: 24 };

fn clock(format: Format, packet_frames: u32) -> PacketClock {
    let block = format.block() as u32;
    PacketClock::new(FREQ, format.sample_rate, block, packet_frames * block).unwrap()
}

/// Frame `n` of what an app plays, never silence; another `seed` for another
/// app
fn sound(n: u64, seed: u32, format: Format) -> Vec<u8> {
    let bits = u32::from(format.valid_bits);
    let left = (n as u32 % ((1 << (bits.min(31) - 1)) - 1)) + 1;
    let right = (n as u32 ^ seed).wrapping_mul(0x9E37_79B1) | 1 << (32 - bits);
    let width = usize::from(format.container_bits / 8);
    [left << (32 - bits), right >> (32 - bits) << (32 - bits)]
        .iter()
        .flat_map(|v| v.to_le_bytes()[4 - width..].to_vec())
        .collect()
}

struct Play {
    number: u32,
    seed: u32,
    format: Format,
    clock: PacketClock,
    packets: [Vec<u8>; 2],
    looped: bool,
    /// Frames the app has written
    written: u64,
    completed: u64,
    copied: u64,
    protection: Protection,
}

struct Record {
    recorder: Recorder,
    format: Format,
    packets: [Vec<u8>; 2],
    /// What the app got
    heard: Vec<u8>,
}

/// One cable with its two apps
struct Sim {
    cable: Cable,
    memory: Vec<u8>,
    play: Option<Play>,
    record: Option<Record>,
    /// When the two timers are due
    due: [u64; 2],
}

fn read(packets: &[Vec<u8>; 2]) -> impl FnMut(usize, usize, &mut [u8]) + '_ {
    |slot, offset, out| out.copy_from_slice(&packets[slot][offset..][..out.len()])
}

impl Play {
    fn new(number: u32, seed: u32, format: Format, packet_frames: u32, looped: bool) -> Self {
        let clock = clock(format, packet_frames);
        let empty = vec![0xEE; clock.packet_bytes as usize];
        let packets = if looped { [empty, Vec::new()] } else { [empty.clone(), empty] };
        let mut play = Self {
            number,
            seed,
            format,
            clock,
            packets,
            looped,
            written: 0,
            completed: 0,
            copied: 0,
            protection: Protection::default(),
        };
        // The first packet is written before the stream runs
        play.write(u64::from(packet_frames));
        play
    }

    fn write(&mut self, frames: u64) {
        let block = self.format.block();
        let packet = (self.clock.packet_bytes as usize / block) as u64;
        for n in self.written..self.written + frames {
            let slot = if self.looped { 0 } else { (n / packet % 2) as usize };
            self.packets[slot][(n % packet) as usize * block..][..block].copy_from_slice(&sound(
                n,
                self.seed,
                self.format,
            ));
        }
        self.written += frames;
    }
}

impl Sim {
    fn new() -> Self {
        Self { cable: Cable::default(), memory: vec![0; RING], play: None, record: None, due: [0; 2] }
    }

    fn run_player(&mut self, now: u64) {
        let play = self.play.as_mut().unwrap();
        play.clock.run(now);
        let buffer = if play.looped { Buffer::Looped { lead: 15 * MS } } else { Buffer::Announced };
        let player = Player::new(play.number, play.clock, play.format, buffer, play.protection, play.copied, now);
        self.cable.start(player);
        let written = play.written * play.format.block() as u64;
        self.cable.announce(play.number, written, false, play.protection);
    }

    fn pause_player(&mut self, now: u64) {
        let play = self.play.as_mut().unwrap();
        play.copied = self.cable.stop(play.number, now, &mut self.memory, read(&play.packets)).unwrap();
        play.clock.pause(now);
    }

    fn start_recording(&mut self, now: u64, format: Format, packet_frames: u32, packets: u32) {
        let mut recorder = Recorder::new(clock(format, packet_frames), format, packets).unwrap();
        self.advance(now);
        recorder.start(now, &mut self.cable);
        let empty = vec![0xEE; packet_frames as usize * format.block()];
        self.record = Some(Record { recorder, format, packets: [empty.clone(), empty], heard: Vec::new() });
    }

    fn advance(&mut self, now: u64) {
        match &self.play {
            Some(play) => self.cable.advance(now, &mut self.memory, read(&play.packets)),
            None => self.cable.advance(now, &mut self.memory, |_, _, _| unreachable!()),
        }
    }

    /// The player's timer, and its app that writes the next packet
    fn player_tick(&mut self, now: u64) {
        self.advance(now);
        let Some(play) = &mut self.play else { return };
        let playing = play.clock.packet(now);
        let packet = u64::from(play.clock.packet_bytes) / play.format.block() as u64;
        if play.looped {
            // Keeps the whole buffer full
            let room = play.clock.frames(now) + packet - play.written;
            play.write(room);
        } else if play.clock.running() && play.written < (playing + 2) * packet {
            // Written once per packet, into the one that is not playing
            play.completed = playing;
            play.write(packet);
            let written = play.written * play.format.block() as u64;
            self.cable.announce(play.number, written, false, play.protection);
        }
    }

    /// The recorder's timer, and its app that reads the finished packet
    fn recorder_tick(&mut self, now: u64) {
        self.advance(now);
        let Some(record) = &mut self.record else { return };
        let packets = &mut record.packets;
        let looped = record.recorder.packets == 1;
        record.recorder.fill(now, &mut self.cable, &self.memory, |slot, offset, audio| {
            packets[slot][offset..][..audio.len()].copy_from_slice(audio);
            // A client without events reads along with the position
            if looped {
                record.heard.extend_from_slice(audio);
            }
        });
        if let Some((packet, _)) = record.recorder.complete(now, &mut self.cable) {
            assert_eq!(record.recorder.last_packet(now).unwrap().0, packet);
            let slot = (packet % record.recorder.packets) as usize;
            if !looped {
                record.heard.extend_from_slice(&record.packets[slot]);
            }
        }
    }

    /// Both timers until `to`, at times that share no pattern
    fn run(&mut self, to: u64) {
        loop {
            let [player, recorder] = self.due;
            if player.min(recorder) > to {
                return;
            }
            if player <= recorder {
                self.player_tick(player);
                self.due[0] += 11_003 + player % 1_777;
            } else {
                self.recorder_tick(recorder);
                self.due[1] += 9_011 + recorder % 2_113;
            }
        }
    }

    /// The numbers of the frames the recorder heard, without the silence
    /// around them; fails at a frame nobody played
    fn heard(&self, seed: u32, played: Format) -> Vec<u64> {
        let record = self.record.as_ref().unwrap();
        let mut found = Vec::new();
        for frame in record.heard.chunks_exact(record.format.block()) {
            if frame.iter().all(|&b| b == 0) {
                continue;
            }
            let expected = |n| {
                let mut out = vec![0; record.format.block()];
                convert(&sound(n, seed, played), &played, &mut out, &record.format, FULL);
                out
            };
            let next = match found.last() {
                Some(&last) => last + 1,
                None => (0..200_000).find(|&n| expected(n) == frame).expect("a frame nobody played"),
            };
            assert_eq!(frame, expected(next), "frame {next}");
            found.push(next);
        }
        found
    }
}

/// Every frame once, in order, from the first one on
fn assert_all(heard: &[u64], at_least: u64) {
    assert_eq!(heard.first(), Some(&0));
    assert!(heard.len() as u64 >= at_least, "{} of {at_least} frames", heard.len());
}

#[test]
fn every_format_arrives_unchanged() {
    for rate in audio_driver_proto::cable::RATES {
        for (valid, container) in [(24, 32), (16, 16), (32, 32)] {
            for looped in [false, true] {
                let format = pcm(rate, valid, container);
                let packet = if looped { 4096 } else { rate / 100 };
                let mut sim = Sim::new();
                sim.start_recording(1_000, format, rate / 100, 2);
                sim.run(7 * MS);
                sim.play = Some(Play::new(1, 5, format, packet, looped));
                sim.run_player(7 * MS + 321);
                sim.run(1000 * MS);
                assert_all(&sim.heard(5, format), u64::from(rate) * 9 / 10);
                assert_eq!((sim.cable.missed, sim.cable.lost), (0, 0), "{format:?} {looped}");
            }
        }
    }
}

#[test]
fn packets_of_different_lengths() {
    for (play, record, packets) in [(144, 480, 2), (480, 144, 2), (4800, 480, 2), (480, 4800, 2), (480, 4096, 1)] {
        let mut sim = Sim::new();
        sim.start_recording(0, DEFAULT, record, packets);
        sim.run(3 * MS);
        sim.play = Some(Play::new(1, 5, DEFAULT, play, false));
        sim.run_player(3 * MS);
        sim.run(2000 * MS);
        assert_all(&sim.heard(5, DEFAULT), 48_000);
        assert_eq!((sim.cable.missed, sim.cable.lost), (0, 0));
    }
}

/// The distance is set once and never changes
#[test]
fn the_ends_do_not_drift_apart() {
    for (freq, rate) in [(10_000_000, 44_100), (3_579_545, 48_000), (24_000_000, 88_200)] {
        let format = pcm(rate, 16, 16);
        let packet = rate / 100 * 4;
        let mut play = PacketClock::new(freq, rate, 4, packet).unwrap();
        let mut cable = Cable::default();
        let mut memory = vec![0; RING];
        let mut recorder = Recorder::new(play, format, 2).unwrap();
        recorder.start(17, &mut cable);
        play.run(4_242);
        cable.start(Player::new(1, play, format, Buffer::Looped { lead: 0 }, Protection::default(), 0, 4_242));
        let mut now = 5_000;
        let end = 120 * freq;
        while now < end {
            cable.advance(now, &mut memory, |_, _, out| out.fill(1));
            recorder.fill(now, &mut cable, &memory, |_, _, _| {});
            let next = (recorder.filled / 4).cast_signed() + recorder.distance;
            let behind = cable.ring.written.cast_signed() - next;
            assert!((0..=2).contains(&behind), "{behind} frames behind after {now}");
            now += freq / 97 + now % 1_009;
        }
        assert_eq!((cable.missed, cable.lost), (0, 0));
    }
}

#[test]
fn a_pause_loses_nothing() {
    for pause in [0, 100, 700, MS / 3, 2 * MS, 40 * MS] {
        let mut sim = Sim::new();
        sim.start_recording(0, DEFAULT, 480, 2);
        sim.play = Some(Play::new(1, 5, DEFAULT, 480, false));
        sim.run_player(100);
        let mut now = 100;
        for round in 1..8 {
            let stop = now + 53 * MS + round * 1_237;
            sim.run(stop);
            sim.pause_player(stop);
            now = stop + pause;
            sim.run(now);
            sim.run_player(now);
        }
        sim.run(now + 100 * MS);
        assert_all(&sim.heard(5, DEFAULT), 48 * 400);
        assert_eq!((sim.cable.missed, sim.cable.lost), (0, 0), "pause {pause}");
    }
}

#[test]
fn silence_when_nothing_plays() {
    let mut sim = Sim::new();
    sim.start_recording(0, DEFAULT, 480, 2);
    sim.run(100 * MS);
    let record = sim.record.as_ref().unwrap();
    // The clock ran all the same
    assert!(record.heard.len() >= 9 * 480 * 8);
    assert!(record.heard.iter().all(|&b| b == 0));
}

#[test]
fn a_recorder_that_comes_later_gets_only_what_is_new() {
    let mut sim = Sim::new();
    sim.play = Some(Play::new(1, 5, DEFAULT, 480, false));
    sim.run_player(0);
    sim.start_recording(0, DEFAULT, 480, 2);
    sim.run(50 * MS);
    let mut record = sim.record.take().unwrap();
    record.recorder.stop(50 * MS, &mut sim.cable);
    sim.run(202 * MS);
    sim.start_recording(202 * MS, DEFAULT, 480, 2);
    sim.run(300 * MS);
    let heard = sim.heard(5, DEFAULT);
    assert!((202 * 48 - 2..202 * 48 + 2).contains(&heard[0]), "{}", heard[0]);
}

#[test]
fn another_rate_is_silence_and_another_size_is_converted() {
    let mut sim = Sim::new();
    sim.start_recording(0, pcm(44_100, 24, 32), 441, 2);
    sim.play = Some(Play::new(1, 5, DEFAULT, 480, false));
    sim.run_player(0);
    assert!(!sim.cable.fits(44_100) && sim.cable.fits(48_000));
    sim.run(100 * MS);
    assert!(sim.record.as_ref().unwrap().heard.iter().all(|&b| b == 0));

    for (played, recorded) in [(pcm(48_000, 16, 16), pcm(48_000, 32, 32)), (DEFAULT, pcm(48_000, 32, 32))] {
        let mut sim = Sim::new();
        sim.start_recording(0, recorded, 480, 2);
        sim.play = Some(Play::new(1, 5, played, 480, false));
        sim.run_player(0);
        sim.run(200 * MS);
        assert_all(&sim.heard(5, played), 48 * 170);
    }
}

#[test]
fn samples_change_their_container_only() {
    let mut out = [0; 8];
    convert(&[0x34, 0x12, 0xFF, 0xFF], &pcm(1, 16, 16), &mut out, &pcm(1, 24, 32), FULL);
    assert_eq!(out, [0, 0, 0x34, 0x12, 0, 0, 0xFF, 0xFF]);
    // A 24-bit recorder never sees more than 24 bits
    convert(&[1, 2, 3, 4, 5, 6, 7, 8], &pcm(1, 32, 32), &mut out, &pcm(1, 24, 32), FULL);
    assert_eq!(out, [0, 2, 3, 4, 0, 6, 7, 8]);
    convert(&[1, 2, 3, 4, 5, 6, 7, 8], &pcm(1, 32, 32), &mut out[..4], &pcm(1, 16, 16), FULL);
    assert_eq!(out[..4], [3, 4, 7, 8]);
}

#[test]
fn a_volume_scales_and_rounds() {
    let (half, mut out) = (UNITY / 2, [0; 4]);
    let mut scaled = |left: i16, right: i16, gains| {
        let from = [left.to_le_bytes(), right.to_le_bytes()].concat();
        convert(&from, &pcm(1, 16, 16), &mut out, &pcm(1, 16, 16), gains);
        [i16::from_le_bytes([out[0], out[1]]), i16::from_le_bytes([out[2], out[3]])]
    };
    assert_eq!(scaled(1000, -1000, [half, UNITY]), [500, -1000]);
    assert_eq!(scaled(3, -3, [half; 2]), [2, -1]);
    assert_eq!(scaled(i16::MIN, i16::MAX, [half; 2]), [-16384, 16384]);
    assert_eq!(scaled(i16::MIN, i16::MAX, [0; 2]), [0, 0]);
    // Almost full volume does not wrap around
    assert_eq!(scaled(i16::MIN, i16::MAX, [UNITY - 1; 2]), [i16::MIN, i16::MAX]);
    assert_eq!(scale(i32::MAX, UNITY - 1, 0), i32::MAX - 1);
    // A 24-bit recorder still gets 24 bits
    assert_eq!(scale(0x1234_5700, half, 8) & 0xFF, 0);
}

#[test]
fn the_recorder_hears_the_volume_and_the_mute() {
    let mut sim = Sim::new();
    sim.start_recording(0, DEFAULT, 480, 2);
    sim.play = Some(Play::new(1, 5, DEFAULT, 480, false));
    sim.run_player(0);
    sim.run(500 * MS);
    sim.cable.volume.set_level(1, -20 * volume::DECIBEL);
    sim.run(1000 * MS);
    sim.cable.volume.set_mute(volume::ALL_CHANNELS, true);
    sim.run(1500 * MS);
    sim.cable.volume.set_mute(volume::ALL_CHANNELS, false);
    sim.cable.volume.set_level(1, 0);
    sim.run(2000 * MS);

    let heard = &sim.record.as_ref().unwrap().heard;
    let frame = |n: usize| -> [i32; 2] {
        std::array::from_fn(|c| i32::from_le_bytes(heard[n * 8 + c * 4..][..4].try_into().unwrap()))
    };
    let number = |n: usize| (frame(n)[0] >> 8) as u32;
    let first = (0..).find(|&n| number(n) == 1).unwrap();
    let played = |n: usize| {
        let sound = sound((n - first) as u64, 5, DEFAULT);
        [0, 4].map(|at| i32::from_le_bytes(sound[at..at + 4].try_into().unwrap()))
    };
    let ms = |n: usize| n * 48;
    // Well inside each part: untouched, right channel at a tenth, silence,
    // untouched again
    assert!((first..ms(450)).chain(ms(1600)..ms(1900)).all(|n| frame(n) == played(n)));
    for n in ms(600)..ms(950) {
        let ([left, right], [was_left, was_right]) = (frame(n), played(n));
        assert_eq!(left, was_left);
        assert!((f64::from(right) - f64::from(was_right) / 10.0).abs() <= 129.0, "{right} for {was_right}");
        assert_eq!(right & 0xFF, 0);
    }
    assert!((ms(1100)..ms(1450)).all(|n| frame(n) == [0; 2]));
}

#[test]
fn a_recording_starts_at_the_volume() {
    let mut sim = Sim::new();
    sim.cable.volume.set_mute(volume::ALL_CHANNELS, true);
    sim.start_recording(0, DEFAULT, 480, 2);
    sim.play = Some(Play::new(1, 5, DEFAULT, 480, false));
    sim.run_player(0);
    sim.run(300 * MS);
    // Not even a fade of the first frames
    assert!(sim.record.unwrap().heard.iter().all(|&b| b == 0));
}

#[test]
fn late_audio_is_silence() {
    // The app writes nothing after its first packet
    let mut sim = Sim::new();
    sim.start_recording(0, DEFAULT, 480, 2);
    let play = Play::new(1, 5, DEFAULT, 480, false);
    sim.play = Some(play);
    sim.run_player(0);
    for n in 1..60 {
        sim.recorder_tick(n * MS);
    }
    assert_eq!(sim.heard(5, DEFAULT), (0..480).collect::<Vec<_>>());
    assert!(sim.cable.missed > 48 * 40);
}

impl Sim {
    /// Windows sets the rights, as the driver does it
    fn protect(&mut self, now: u64, on: bool) {
        let play = self.play.as_mut().unwrap();
        let block = play.format.block() as u32;
        let announced = if play.looped { 0 } else { play.written * u64::from(block) };
        let reached = announced.max(play.clock.position(now));
        play.protection.set(on, false, reached, play.clock.packet_bytes, block);
        self.cable.announce(play.number, announced, false, play.protection);
    }

    /// The first channel's frame numbers, silence left out; the format is
    /// [`DEFAULT`]
    fn numbers(&self) -> Vec<u64> {
        let sample = |f: &[u8]| u64::from(u32::from_le_bytes([f[0], f[1], f[2], f[3]]) >> 8);
        self.record
            .as_ref()
            .unwrap()
            .heard
            .as_chunks::<8>()
            .0
            .iter()
            .map(|frame| sample(frame))
            .filter(|&n| n > 0)
            .map(|n| n - 1)
            .collect()
    }
}

#[test]
fn protection_covers_exactly_the_audio_written_under_it() {
    for looped in [false, true] {
        let mut sim = Sim::new();
        sim.start_recording(0, DEFAULT, 480, 2);
        sim.play = Some(Play::new(1, 5, DEFAULT, if looped { 4096 } else { 480 }, looped));
        sim.run_player(0);
        sim.run(300 * MS);
        assert!(!sim.cable.protected());
        let from = sim.play.as_ref().unwrap().written;
        sim.protect(300 * MS, true);
        assert!(sim.cable.protected());
        sim.run(600 * MS);
        // What the program writes until it hears of the end counts too
        let to = sim.play.as_ref().unwrap().written;
        sim.protect(600 * MS, false);
        assert!(!sim.cable.protected());
        sim.run(1000 * MS);
        let heard = sim.numbers();
        assert!(!heard.iter().any(|n| (from..to).contains(n)), "{looped}");
        // Before and after, everything but the audio in the buffers
        let packet = if looped { 4096 } else { 480 };
        assert!(heard.iter().filter(|&&n| n < from).count() as u64 > from - 3 * packet - 960, "{looped}");
        assert_eq!(heard.iter().find(|&&n| n >= to).map(|n| n - to <= packet), Some(true), "{looped}");
        assert!(heard.windows(2).filter(|w| w[1] != w[0] + 1).count() == 1, "{looped}");
        assert_eq!((sim.cable.missed, sim.cable.lost), (0, 0));
    }
}

#[test]
fn protection_outlives_a_pause_and_ends_with_its_stream() {
    for looped in [false, true] {
        let packet = if looped { 4096 } else { 480 };
        let mut sim = Sim::new();
        sim.play = Some(Play::new(1, 5, DEFAULT, packet, looped));
        // Set before the stream runs, and before anything records
        sim.protect(0, true);
        sim.run_player(0);
        sim.run(50 * MS);
        sim.start_recording(50 * MS, DEFAULT, 480, 2);
        sim.due[1] = 50 * MS;
        sim.run(200 * MS);
        sim.pause_player(200 * MS);
        sim.due[0] = 1000 * MS;
        sim.run(300 * MS);
        sim.run_player(300 * MS);
        sim.due[0] = 300 * MS;
        sim.run(500 * MS);
        assert!(sim.cable.protected());
        assert_eq!(sim.numbers(), []);
        // The next stream has no rights of its own yet
        sim.pause_player(500 * MS);
        sim.play = Some(Play::new(2, 6, DEFAULT, packet, looped));
        sim.run_player(500 * MS);
        sim.run(900 * MS);
        assert!(!sim.cable.protected());
        let heard = sim.numbers();
        assert_eq!(heard[0], 0);
        assert!(heard.len() > 48 * 370, "{}", heard.len());
    }
}

#[test]
fn a_stopped_streams_rights_do_not_reach_the_one_that_plays() {
    let mut sim = Sim::new();
    sim.start_recording(0, DEFAULT, 480, 2);
    sim.play = Some(Play::new(2, 5, DEFAULT, 480, false));
    sim.run_player(0);
    let mut other = Protection::default();
    other.set(true, true, 0, 3840, 8);
    sim.cable.announce(1, 0, false, other);
    assert!(!sim.cable.protected());
    sim.run(200 * MS);
    assert_all(&sim.heard(5, DEFAULT), 48 * 170);
}

#[test]
fn a_stalled_recorder_loses_audio_and_goes_on() {
    let mut sim = Sim::new();
    sim.start_recording(0, DEFAULT, 480, 2);
    sim.play = Some(Play::new(1, 5, DEFAULT, 480, false));
    sim.run_player(0);
    sim.run(100 * MS);
    // Only the player's timer runs for half a second
    let mut now = 102 * MS;
    while now < 600 * MS {
        sim.player_tick(now);
        now += MS;
    }
    let before = std::mem::take(&mut sim.record.as_mut().unwrap().heard).len() / DEFAULT.block();
    sim.due = [now; 2];
    sim.run(1000 * MS);
    let heard = sim.heard(5, DEFAULT);
    // What came in between is counted, except for the packet that was half
    // full and the one the app then came too late for
    let missing = heard[0] - before as u64;
    assert!(
        sim.cable.lost <= missing && missing - sim.cable.lost <= 2 * 480,
        "{} counted, {missing} missing",
        sim.cable.lost
    );
    assert_eq!(sim.cable.missed, 0);
    assert!(heard[0] >= 575 * 48 && heard.len() > 380 * 48, "{} from {}", heard.len(), heard[0]);
}

/// A PC with real programs: they come some time after the timers, and now and
/// then everything stands still, or only one of them does
struct Pc {
    sim: Sim,
    seed: u64,
    counter: u64,
    /// When the streams' timers run next
    timers: u64,
    /// When each program comes for its packet. Windows asks for the second one
    /// as soon as the stream runs.
    programs: [Option<u64>; 2],
    /// The packets the recording program was told of, and those it has read
    told: Option<u64>,
    /// Counter value and packet of the copy the recording program works on
    copying: Option<(u64, u64)>,
}

impl Pc {
    fn new(player: Format, recorder: Format, frames: u32) -> Self {
        let mut sim = Sim::new();
        sim.start_recording(0, recorder, frames, 2);
        sim.play = Some(Play::new(1, 5, player, frames, false));
        sim.run_player(0);
        Self { sim, seed: 1, counter: 0, timers: 0, programs: [Some(MS / 5), None], told: None, copying: None }
    }

    fn random(&mut self, below: u64) -> u64 {
        self.seed = self.seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.seed >> 33) % below
    }

    /// Lets the PC run for `ms`, in steps of 100 us
    fn run(&mut self, ms: u64, mut late: impl FnMut(&mut Self) -> [u64; 2]) {
        let end = self.counter + ms * MS;
        while self.counter < end {
            self.counter += MS / 10;
            if self.counter < self.timers {
                self.playing_program();
                self.recording_program();
                continue;
            }
            let time = self.sim.cable.hold.time(self.counter);
            self.sim.advance(time);
            // The player's timer
            let play = self.sim.play.as_mut().unwrap();
            if play.clock.packet(time) > play.completed {
                play.completed += 1;
                assert_eq!(play.clock.packet(time), play.completed, "a packet was passed over");
                self.programs[0] = Some(self.counter + late(self)[0]);
            }
            // The recorder's timer
            let record = self.sim.record.as_mut().unwrap();
            let packets = &mut record.packets;
            record.recorder.fill(time, &mut self.sim.cable, &self.sim.memory, |slot, offset, audio| {
                packets[slot][offset..][..audio.len()].copy_from_slice(audio);
            });
            if let Some((packet, _)) = record.recorder.complete(time, &mut self.sim.cable) {
                assert_eq!(packet, self.told.map_or(0, |last| last + 1), "a packet was passed over");
                self.told = Some(packet);
                self.programs[1] = Some(self.counter + late(self)[1]);
            }
            let clock = self.sim.play.as_ref().unwrap().clock;
            let wait = clock.until_packet_end(time).unwrap().min(clock.look_every());
            self.timers = self.counter + if self.sim.cable.hold.waits() { MS } else { wait };
            self.playing_program();
            self.recording_program();
        }
    }

    fn playing_program(&mut self) {
        if self.programs[0].take_if(|at| *at <= self.counter).is_some() {
            let play = self.sim.play.as_mut().unwrap();
            play.write(u64::from(play.clock.packet_bytes) / play.format.block() as u64);
            let written = play.written * play.format.block() as u64;
            self.sim.cable.hold.time(self.counter);
            self.sim.cable.announce(1, written, false, play.protection);
        }
    }

    fn recording_program(&mut self) {
        let record = self.sim.record.as_mut().unwrap();
        // It takes a moment to copy
        if let Some((_, packet)) = self.copying.take_if(|(at, _)| *at <= self.counter) {
            record.heard.extend_from_slice(&record.packets[(packet % 2) as usize]);
        }
        if self.programs[1].take_if(|at| *at <= self.counter).is_some() {
            let packet = self.told.unwrap();
            self.copying = Some((self.counter + MS / 5, packet));
        }
    }
}

/// The PC in the test VM: everything stops for up to 90 ms, several times a
/// second. Nothing gets lost.
#[test]
fn stalls_lose_nothing() {
    for (player, recorder, frames) in
        [(DEFAULT, DEFAULT, 480), (DEFAULT, DEFAULT, 144), (pcm(44_100, 16, 16), pcm(44_100, 32, 32), 441)]
    {
        let mut pc = Pc::new(player, recorder, frames);
        for _ in 0..150 {
            let run = 1 + pc.random(200);
            pc.run(run, |_| [MS / 10, MS / 10]);
            pc.counter += pc.random(90 * MS);
        }
        pc.run(100, |_| [MS / 10; 2]);
        assert_eq!((pc.sim.cable.missed, pc.sim.cable.lost), (0, 0));
        let seconds = pc.sim.play.as_ref().unwrap().written / u64::from(player.sample_rate);
        assert!(seconds >= 14, "{seconds}");
        assert_all(&pc.sim.heard(5, player), pc.sim.play.as_ref().unwrap().written - 4 * u64::from(frames));
    }
}

/// A player that is late by more than a packet now and then
#[test]
fn a_late_player_loses_nothing() {
    let mut pc = Pc::new(DEFAULT, DEFAULT, 480);
    pc.run(20_000, |pc| [if pc.random(20) == 0 { pc.random(60 * MS) } else { MS / 5 }, MS / 5]);
    assert_eq!((pc.sim.cable.missed, pc.sim.cable.lost), (0, 0));
    assert_all(&pc.sim.heard(5, DEFAULT), 48 * 14_000);
    assert!(pc.sim.cable.hold.held() > 500 * MS);
}

/// Without trouble the time never stands still, so the cable keeps the PC's
/// pace
#[test]
fn a_smooth_pc_never_waits() {
    let mut pc = Pc::new(DEFAULT, DEFAULT, 480);
    pc.run(20_000, |pc| [pc.random(8 * MS), pc.random(8 * MS)]);
    assert_eq!(pc.sim.cable.hold.held(), 0);
    assert_all(&pc.sim.heard(5, DEFAULT), 48 * 19_900);
}

/// A correction that changes all the time, up to its limits, loses nothing
/// and is no reason to wait
#[test]
fn another_rate_loses_nothing() {
    let mut pc = Pc::new(DEFAULT, DEFAULT, 480);
    let max = audio_driver_proto::rate::MAX_PPB;
    for i in 0..200 {
        let ppb = pc.random(2 * max as u64 + 1) as i32 - max;
        pc.sim.cable.hold.set_rate(pc.counter, if i % 10 == 0 { ppb.signum() * max } else { ppb });
        pc.run(100, |pc| [pc.random(6 * MS), pc.random(6 * MS)]);
    }
    assert_eq!((pc.sim.cable.missed, pc.sim.cable.lost, pc.sim.cable.hold.held()), (0, 0, 0));
    assert_all(&pc.sim.heard(5, DEFAULT), 48 * 19_850);
    // At the limit, 100 s are 100 ms longer
    let written = |pc: &Pc| pc.sim.play.as_ref().unwrap().written;
    let before = written(&pc);
    pc.sim.cable.hold.set_rate(pc.counter, max);
    pc.run(100_000, |_| [MS / 5; 2]);
    let more = (written(&pc) - before).cast_signed() - 48 * 100_000;
    assert!((4_800 - 480..=4_800 + 480).contains(&more), "{more}");
}

/// If the whole PC stood still, the recording is as long as the playback:
/// that is no loss of the cable
#[test]
fn a_stall_of_both_ends_is_no_loss() {
    let mut sim = Sim::new();
    sim.start_recording(0, DEFAULT, 480, 2);
    sim.play = Some(Play::new(1, 5, DEFAULT, 480, false));
    sim.run_player(0);
    sim.run(100 * MS);
    sim.recorder_tick(8 * 3600 * FREQ);
    assert!(sim.cable.lost <= (RING / DEFAULT.block()) as u64, "{}", sim.cable.lost);
}

/// Two cables at once, with other rates, starts and pauses: neither hears or
/// disturbs the other
#[test]
fn cables_are_independent() {
    let other = pcm(96_000, 16, 16);
    let (mut a, mut b) = (Sim::new(), Sim::new());
    a.start_recording(10, DEFAULT, 480, 2);
    b.start_recording(5_000, other, 288, 2);
    a.run(2 * MS);
    b.run(3 * MS + 7);
    a.play = Some(Play::new(1, 5, DEFAULT, 480, false));
    b.play = Some(Play::new(1, 77, other, 960, false));
    a.run_player(2 * MS);
    b.run_player(3 * MS + 7);
    let mut now = 3 * MS + 7;
    for round in 0..10 {
        a.run(now + 50 * MS);
        b.run(now + 50 * MS);
        now += 50 * MS;
        // Cable b stops and starts; cable a plays on
        if round % 2 == 1 {
            b.pause_player(now);
            b.run_player(now + 100);
        }
    }
    assert_all(&a.heard(5, DEFAULT), 48 * 480);
    assert_all(&b.heard(77, other), 96 * 450);
    assert_eq!((a.cable.missed, a.cable.lost, b.cable.missed, b.cable.lost), (0, 0, 0, 0));
    assert_eq!(format!("{:?}", a.cable.playing()), format!("{:?}", Some(DEFAULT)));
}

#[test]
fn a_stream_that_is_not_playing_changes_nothing() {
    let mut cable = Cable::default();
    let mut memory = vec![0; RING];
    cable.start(Player::new(1, clock(DEFAULT, 480), DEFAULT, Buffer::Announced, Protection::default(), 0, 0));
    cable.start(Player::new(2, clock(DEFAULT, 480), DEFAULT, Buffer::Announced, Protection::default(), 0, 0));
    assert_eq!(cable.stop(1, 0, &mut memory, |_, _, _| {}), None);
    assert!(cable.playing().is_some());
    assert_eq!(cable.stop(2, 0, &mut memory, |_, _, _| {}), Some(0));
    assert!(cable.playing().is_none());
}

/// Copying happens under a spin lock, so its length must not depend on how
/// long nobody came
#[test]
fn a_night_asleep_is_not_copied() {
    for looped in [false, true] {
        let mut sim = Sim::new();
        sim.play = Some(Play::new(1, 3, DEFAULT, 480, looped));
        sim.run_player(0);
        sim.start_recording(0, DEFAULT, 480, 2);
        let play = sim.play.as_ref().unwrap();
        let mut copied = 0;
        let mut count = |slot: usize, offset: usize, out: &mut [u8]| {
            copied += out.len();
            read(&play.packets)(slot, offset, out);
        };
        let hours = 8 * 3600 * FREQ;
        sim.cable.advance(hours, &mut sim.memory, &mut count);
        assert!(copied <= RING, "{copied}");
        // Both ends go on from where the clock is
        let next = play.clock.position(hours + MS);
        assert_eq!(
            sim.cable.stop(1, hours + MS, &mut sim.memory, |_, _, out| out.fill(0)).map(|c| c >= next),
            Some(true)
        );
        assert!(sim.cable.ring.written >= next / DEFAULT.block() as u64);
    }
}

/// A headset whose clock is off by `ppm`: it writes 10 ms of audio at a time,
/// up to 6 ms late, while a recorder and maybe a player run
struct Headset {
    sim: Sim,
    format: Format,
    seed: u32,
    frames: u64,
    ppm: f64,
    written: u64,
    fills: Vec<i32>,
    answer: Written,
}

const TARGET_US: u32 = 40_000;

impl Headset {
    fn new(format: Format, ppm: f64) -> Self {
        let frames = u64::from(format.sample_rate / 100);
        Self {
            sim: Sim::new(),
            format,
            seed: 7,
            frames,
            ppm,
            written: 0,
            fills: Vec::new(),
            answer: Written::default(),
        }
    }

    /// When the headset has block `n` ready
    fn due(&self, n: u64) -> u64 {
        let exact = (n * self.frames) as f64 / f64::from(self.format.sample_rate) / (1.0 + self.ppm / 1e6);
        (exact * FREQ as f64) as u64 + n * 7_919 % (6 * MS)
    }

    fn write(&mut self, now: u64) {
        let audio: Vec<u8> =
            (self.written..self.written + self.frames).flat_map(|n| sound(n, self.seed, self.format)).collect();
        self.written += self.frames;
        let header = WriteHeader { format: self.format, target_us: TARGET_US };
        self.answer = self.sim.cable.write(now, FREQ, &mut self.sim.memory, &header, &audio);
        self.fills.push(self.answer.fill);
    }

    /// Blocks `from` to `to`, `off` ticks after they are due
    fn run(&mut self, from: u64, to: u64, off: u64) {
        for n in from..to {
            let now = self.due(n) + off;
            self.sim.run(now);
            self.write(now);
        }
    }
}

#[test]
fn what_a_program_writes_is_recorded_unchanged() {
    for (written, recorded) in [
        (pcm(48_000, 16, 16), pcm(48_000, 16, 16)),
        (pcm(48_000, 16, 16), DEFAULT),
        (pcm(96_000, 24, 32), pcm(96_000, 32, 32)),
        (pcm(44_100, 24, 32), pcm(44_100, 24, 32)),
    ] {
        let mut h = Headset::new(written, 0.0);
        h.sim.start_recording(0, recorded, recorded.sample_rate / 100, 2);
        // The speaker is muted, which is none of the headset's business
        h.sim.cable.volume.set_mute(0, true);
        h.run(0, 200, 0);
        assert_all(&h.sim.heard(7, written), u64::from(written.sample_rate) * 19 / 10);
        assert_eq!((h.answer.restarts, h.answer.skipped, h.answer.recording), (0, 0, recorded.sample_rate));
        assert_eq!(h.sim.cable.lost, 0);
    }
}

#[test]
fn a_written_frame_is_recorded_after_the_target() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.sim.start_recording(0, DEFAULT, 480, 1);
    h.run(0, 100, 0);
    let heard = &h.sim.record.as_ref().unwrap().heard;
    let first = heard.as_chunks::<8>().0.iter().position(|f| *f == *sound(0, 7, DEFAULT)).unwrap();
    assert!((1920..=1922).contains(&first), "{first}");
}

/// The recording starts long after the program that writes
#[test]
fn a_late_recorder_gets_what_is_due_now() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.run(0, 100, 0);
    let now = h.due(99) + MS;
    let playing = h.sim.cable.writer.as_ref().unwrap().playing(now) as u64;
    h.sim.due = [now; 2];
    h.sim.start_recording(now, DEFAULT, 480, 2);
    h.run(100, 200, 0);
    let heard = h.sim.heard(7, DEFAULT);
    assert_all_from(&heard, playing - 1, 47_000);
}

fn assert_all_from(heard: &[u64], first: u64, at_least: usize) {
    assert_eq!(heard[0], first);
    assert!(heard.len() >= at_least, "{}", heard.len());
}

#[test]
fn the_rate_follows_the_headsets_clock() {
    use audio_driver_proto::rate::Control;
    for ppm in [-300.0, 80.0] {
        let mut h = Headset::new(pcm(48_000, 16, 16), ppm);
        h.sim.start_recording(0, DEFAULT, 480, 2);
        let mut control = Control::new(TARGET_US);
        let mut last = 0;
        for n in 0..20_000 {
            // The simulation runs on the cable's time, the headset on the
            // counter's
            let counter = h.due(n);
            let now = h.sim.cable.hold.pace().time(counter);
            if n % 100 == 0 {
                h.sim.record.as_mut().unwrap().heard.clear();
            }
            h.sim.run(now);
            h.write(now);
            let us = h.answer.fill.max(0) as u32 * 125 / 6;
            // `target` before each write; filling means the cable is too slow
            if let Some(ppb) = control.observe(counter / 10, us) {
                last = -ppb;
                h.sim.cable.hold.set_rate(counter, last);
            }
        }
        assert_eq!((h.answer.restarts, h.answer.skipped), (0, 0), "{ppm}");
        assert!((f64::from(last) / 1000.0 - ppm).abs() < 40.0, "{ppm}: {last}");
        let settled = &h.fills[15_000..];
        assert!(settled.iter().all(|f| (1_300..=2_300).contains(f)), "{ppm}: {:?}", settled.iter().max());
        // Nothing was repeated or left out: the first channel counts
        let heard = &h.sim.record.as_ref().unwrap().heard;
        let count = |f: &[u8; 8]| (i32::from_le_bytes([f[0], f[1], f[2], f[3]]) >> 16) - 1;
        let counts: Vec<i32> = heard.as_chunks::<8>().0.iter().map(count).collect();
        assert!(counts.len() > 40_000 && counts.windows(2).all(|w| w[1] == (w[0] + 1) % 32_767));
    }
}

#[test]
fn a_late_program_starts_anew() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.sim.start_recording(0, DEFAULT, 480, 2);
    h.run(0, 50, 0);
    // 100 ms of trouble in the radio
    h.run(50, 100, 100 * MS);
    assert_eq!((h.answer.restarts, h.answer.skipped), (1, 0));
    assert!(h.fills.iter().any(|&f| f < 0));
    // Everything was recorded, with a gap in between
    assert_all(&h.sim.heard(7, DEFAULT), 21_000);
}

/// The cable has still to catch up when the program's audio runs out: there is
/// nothing left to catch up with
#[test]
fn a_program_that_is_late_after_a_stall_starts_anew() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.write(0);
    let mut recorder = Recorder::new(clock(DEFAULT, 480), DEFAULT, 2).unwrap();
    recorder.start(h.sim.cable.hold.time(0), &mut h.sim.cable);
    // Nothing runs for 150 ms, and the program not for another 70
    let mut now = 0;
    for ms in 150..220 {
        now = h.sim.cable.hold.time(ms * MS);
        recorder.complete(now, &mut h.sim.cable);
    }
    assert!(h.sim.cable.hold.behind() > 50 * MS);
    h.write(now);
    assert!(h.answer.fill < 0, "{}", h.answer.fill);
    assert_eq!((h.answer.restarts, h.answer.catching_up), (1, 0));
}

#[test]
fn too_much_audio_is_left_out() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.sim.start_recording(0, DEFAULT, 480, 2);
    h.run(0, 50, 0);
    // A lump, as after a stall of the program that did not hold up the cable
    let now = h.due(50);
    h.sim.run(now);
    let answers: Vec<Written> = (0..9)
        .map(|_| {
            h.write(now);
            h.answer
        })
        .collect();
    assert_eq!(h.answer.restarts, 0);
    // The answer tells how much had waited, and that only the target stays
    let left_out = answers.iter().find(|a| a.skipped > 0).unwrap();
    assert!(left_out.fill > 4_800, "{}", left_out.fill);
    assert_eq!(left_out.lasting(), 1_920);
    // Back from more than 100 ms to 40
    assert!((2_880..4_000).contains(&h.answer.skipped), "{}", h.answer.skipped);
    assert!(h.answer.fill <= 4_800);
    h.sim.run(now + 200 * MS);
    let record = h.sim.record.as_ref().unwrap();
    let last = record.heard.as_chunks::<8>().0.iter().rposition(|f| f.iter().any(|&b| b != 0)).unwrap();
    assert_eq!(record.heard[last * 8..][..8], *sound(h.written - 1, 7, DEFAULT));
}

/// The cable stood still for 80 ms, and the headset did not
#[test]
fn a_wait_is_caught_up_and_nothing_left_out() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.write(0);
    let mut recorder = Recorder::new(clock(DEFAULT, 480), DEFAULT, 2).unwrap();
    recorder.start(h.sim.cable.hold.time(0), &mut h.sim.cable);
    let mut highest = 0;
    for ms in 1..3_000 {
        if ms % 10 == 0 {
            // The recorder's timer does not run at first
            let now = h.sim.cable.hold.time(ms * MS);
            h.write(now);
            highest = highest.max(h.answer.fill);
        }
        if ms > 90 {
            let now = h.sim.cable.hold.time(ms * MS);
            recorder.complete(now, &mut h.sim.cable);
        }
    }
    // From 40 ms to about 120, and back
    assert!(highest > 5_300, "{highest}");
    assert!((1_900..=2_450).contains(&h.answer.fill), "{}", h.answer.fill);
    assert_eq!((h.answer.restarts, h.answer.skipped), (0, 0));
}

#[test]
fn the_writer_takes_the_speakers_place_and_gives_it_back() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.sim.play = Some(Play::new(1, 99, DEFAULT, 480, false));
    h.sim.run_player(0);
    h.sim.start_recording(0, DEFAULT, 480, 2);
    h.sim.run(300 * MS);
    assert_all(&h.sim.heard(99, DEFAULT), 13_000);

    h.sim.record.as_mut().unwrap().heard.clear();
    let begin = 300 * MS;
    h.sim.run(begin);
    h.run(0, 30, begin);
    // The rest of the packet in which the program came is the speaker's
    let heard = &mut h.sim.record.as_mut().unwrap().heard;
    let first = heard.as_chunks::<8>().0.iter().position(|f| *f == *sound(0, 7, DEFAULT)).unwrap();
    heard.drain(..first * 8);
    assert_all(&h.sim.heard(7, DEFAULT), 10_000);
    assert_eq!(h.sim.cable.playing(), Some(DEFAULT));

    h.sim.cable.end_writer();
    let end = h.due(29) + begin;
    h.sim.record.as_mut().unwrap().heard.clear();
    h.sim.run(end + 300 * MS);
    let heard = &mut h.sim.record.as_mut().unwrap().heard;
    // What was recorded before the program left is still its audio
    let silence =
        heard.as_chunks::<8>().0.iter().position(|f| (0..200_000).any(|n| *f == *sound(n, 99, DEFAULT))).unwrap();
    heard.drain(..silence * 8);
    let heard = h.sim.heard(99, DEFAULT);
    assert_all_from(&heard, heard[0], 12_000);
    assert_eq!((h.sim.cable.missed, h.sim.cable.lost), (0, 0));
}

/// A playing program that hangs does not hold up the headset
#[test]
fn nobody_waits_for_a_player_that_is_not_heard() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.sim.play = Some(Play::new(1, 99, DEFAULT, 480, false));
    h.sim.run_player(0);
    h.write(0);
    assert!((1..50).all(|ms| h.sim.cable.hold.time(ms * MS) == ms * MS));
    h.sim.cable.end_writer();
    // Now the cable waits for it, from where the time is
    assert!((50..100).all(|ms| h.sim.cable.hold.time(ms * MS) == 49 * MS));
    assert!(h.sim.cable.hold.waits());
}

/// A recording goes on when the program that writes leaves, however long a
/// playing program has been hanging by then
#[test]
fn a_hanging_player_does_not_silence_a_recording_after_the_writer() {
    for seconds in [1, 60, 600] {
        let mut h = Headset::new(DEFAULT, 0.0);
        h.sim.play = Some(Play::new(1, 99, DEFAULT, 480, false));
        h.sim.run_player(0);
        h.write(0);
        let mut recorder = Recorder::new(clock(DEFAULT, 480), DEFAULT, 2).unwrap();
        recorder.start(0, &mut h.sim.cable);
        let mut packets = 0;
        let mut record = |cable: &mut Cable, from: u64, to: u64| {
            for ms in from..to {
                let now = cable.hold.time(ms * MS);
                packets += u64::from(recorder.complete(now, cable).is_some());
            }
            std::mem::take(&mut packets)
        };
        let end = seconds * 1000;
        assert_eq!(record(&mut h.sim.cable, 1, end + 1), seconds * 100);
        h.sim.cable.end_writer();
        // 100 ms for the player, then every packet
        assert!((89..=90).contains(&record(&mut h.sim.cable, end + 1, end + 1001)), "{seconds}");
    }
}

/// Whatever the programs do, and whenever somebody looks
#[test]
fn the_time_never_goes_back() {
    let formats = [pcm(48_000, 16, 16), DEFAULT, pcm(44_100, 16, 16), pcm(96_000, 24, 32)];
    let mut state = 0x1234_5678_9ABC_DEFF_u64;
    let mut random = move |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    let mut memory = vec![0; RING];
    for run in 0..400 {
        let mut cable = Cable::default();
        let mut recorders: [Option<Recorder>; 2] = [None, None];
        let (mut counter, mut last) = (random(1 << 40), 0);
        let (mut number, mut announced) = (0, 0);
        for step in 0..300 {
            counter += match random(20) {
                0 => random(30 * 24 * 3600 * FREQ),
                1 | 2 => random(FREQ),
                _ => random(10 * MS),
            };
            let now = cable.hold.time(counter);
            assert!(now >= last, "run {run}, step {step}: {} ticks back", last - now);
            // As the timers do
            assert_eq!(cable.hold.time(counter), now, "run {run}, step {step}");
            last = now;
            let format = formats[random(4) as usize];
            let recorder = &mut recorders[random(2) as usize];
            match random(14) {
                0..=3 => {
                    let audio = vec![5; random(500) as usize * format.block()];
                    let header = WriteHeader { format, target_us: random(100_001) as u32 };
                    cable.write(now, FREQ, &mut memory, &header, &audio);
                }
                4 => cable.end_writer(),
                5 => {
                    let mut clock = clock(format, 480);
                    clock.run(now);
                    let buffer = if random(3) == 0 { Buffer::Looped { lead: 15 * MS } } else { Buffer::Announced };
                    (number, announced) = (number + 1, 480 * format.block() as u64);
                    cable.start(Player::new(number, clock, format, buffer, Protection::default(), 0, now));
                    cable.announce(number, announced, false, Protection::default());
                }
                6 => {
                    announced += announced / u64::from(number.max(1));
                    cable.announce(number, announced, random(9) == 0, Protection::default());
                }
                7 => {
                    cable.stop(number, now, &mut memory, |_, _, out| out.fill(3));
                }
                8 => cable.hold.set_rate(counter, random(2_000_001) as i32 - 1_000_000),
                9 => match recorder {
                    Some(old) if random(2) == 0 => old.stop(now, &mut cable),
                    // Goes on where it was, if it was stopped
                    Some(old) => old.start(now, &mut cable),
                    None => {
                        let mut new = Recorder::new(clock(format, 480), format, 2).unwrap();
                        new.start(now, &mut cable);
                        *recorder = Some(new);
                    }
                },
                _ => {
                    cable.advance(now, &mut memory, |_, _, out| out.fill(3));
                    if let Some(recorder) = recorder {
                        // The stream may have looked at the time long ago
                        let now = if random(4) == 0 { now - random(30 * MS).min(now) } else { now };
                        recorder.fill(now, &mut cable, &memory, |_, _, _| {});
                        recorder.complete(now, &mut cable);
                    }
                }
            }
        }
    }
}

/// The headset's clock is 80 ppm fast, and nothing runs for `stall` ms after
/// 40 s. `net`: what the driver tells since protocol 2.4. Returns the largest
/// correction afterwards, in ppm, and how much waited at least, in ms.
fn control_after_a_stall(stall: u64, net: bool) -> (i32, i32) {
    use audio_driver_proto::rate::Control;
    let mut h = Headset::new(pcm(48_000, 16, 16), 80.0);
    let mut recorder = Recorder::new(clock(DEFAULT, 480), DEFAULT, 2).unwrap();
    recorder.start(h.sim.cable.hold.time(0), &mut h.sim.cable);
    let mut control = Control::new(TARGET_US);
    let (mut n, mut least, mut largest) = (0, i32::MAX, 0);
    for ms in (1..80_000).filter(|ms| !(40_000..40_000 + stall).contains(ms)) {
        let counter = ms * MS;
        let mut wrote = false;
        while h.due(n) <= counter {
            let now = h.sim.cable.hold.time(counter);
            h.write(now);
            (n, wrote) = (n + 1, true);
        }
        if wrote {
            // Once for all that came together, as BlueCaster does
            let frames = if net { h.answer.lasting() } else { h.answer.fill };
            if let Some(ppb) = control.observe(counter / 10, frames.max(0).cast_unsigned() * 125 / 6) {
                h.sim.cable.hold.set_rate(counter, -ppb);
                if ms > 40_000 {
                    largest = largest.max(ppb.abs() / 1000);
                }
            }
            if ms > 41_000 {
                least = least.min(h.answer.fill / 48);
            }
        }
        let now = h.sim.cable.hold.time(counter);
        recorder.complete(now, &mut h.sim.cable);
    }
    assert_eq!((h.answer.restarts, h.answer.skipped), (0, 0), "{stall}");
    (largest, least)
}

/// What the cable catches up with by itself is nothing for the rate
#[test]
fn a_stall_does_not_disturb_the_rate() {
    for stall in [50, 200, 335] {
        let (largest, least) = control_after_a_stall(stall, true);
        assert!(largest < 200 && least >= 35, "{stall} ms: {largest} ppm, {least} ms");
        // An older BlueCaster looks at all of it
        let (largest, _) = control_after_a_stall(stall, false);
        assert!(largest > 500, "{stall} ms: {largest} ppm");
    }
}

/// The program that writes was idle while the PC slept
#[test]
fn an_idle_writer_catches_up_with_no_more_than_the_ring() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.write(0);
    h.sim.start_recording(0, DEFAULT, 480, 2);
    let night = 8 * 3600 * FREQ;
    let morning = h.sim.cable.hold.time(night);
    let ring = (RING / DEFAULT.block()) as u64 * FREQ / 48_000;
    assert_eq!(h.sim.cable.hold.behind(), ring);
    let mut recorder = h.sim.record.take().unwrap().recorder;
    for ms in 1..=60_000 {
        let now = h.sim.cable.hold.time(night + ms * MS);
        recorder.complete(now, &mut h.sim.cable);
    }
    let ran = h.sim.cable.hold.time(night + 60_000 * MS) - morning;
    assert!((60_000 * MS..=60_000 * MS + ring).contains(&ran), "{ran}");
    assert_eq!(h.sim.cable.hold.behind(), 0);
}

/// What was in the ring before the program began to write is not its audio
#[test]
fn a_changed_target_does_not_reach_older_audio() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.sim.play = Some(Play::new(1, 99, DEFAULT, 480, false));
    h.sim.run_player(0);
    h.sim.start_recording(0, DEFAULT, 480, 2);
    let now = 300 * MS;
    h.sim.run(now);
    let begin = h.sim.cable.ring.written;
    for target_us in [100_000, 0] {
        let header = WriteHeader { format: DEFAULT, target_us };
        h.sim.cable.write(now, FREQ, &mut h.sim.memory, &header, &[]);
        assert_eq!((h.sim.cable.ring.valid, h.sim.cable.ring.run_start), (begin, begin), "{target_us}");
    }
    // Nothing was written, so nothing was left out
    assert_eq!(h.sim.cable.written(now).skipped, 0);
    // 10 of the 60 ms that the shorter target leaves out were audio: 50 to 60
    // ms from now
    let write = |cable: &mut Cable, memory: &mut [u8], now, target_us, frames: usize| {
        let header = WriteHeader { format: DEFAULT, target_us };
        cable.write(now, FREQ, memory, &header, &vec![5; frames * DEFAULT.block()])
    };
    h.sim.cable.end_writer();
    write(&mut h.sim.cable, &mut h.sim.memory, now, 50_000, 960);
    assert_eq!(write(&mut h.sim.cable, &mut h.sim.memory, now, 10_000, 0).skipped, 480);
}

#[test]
fn a_new_format_starts_anew_and_another_rate_is_silent() {
    let mut h = Headset::new(DEFAULT, 0.0);
    h.sim.start_recording(0, pcm(96_000, 24, 32), 960, 2);
    assert!(h.sim.cable.fits(44_100));
    h.run(0, 20, 0);
    assert!(h.sim.record.as_ref().unwrap().heard.iter().all(|&b| b == 0));
    assert_eq!(h.answer.recording, 96_000);
    let begin = h.due(20);
    (h.format, h.frames, h.written) = (pcm(96_000, 24, 32), 960, 0);
    h.run(0, 50, begin);
    assert_all(&h.sim.heard(7, h.format), 40_000);
    assert_eq!(h.answer.restarts, 0);
}
