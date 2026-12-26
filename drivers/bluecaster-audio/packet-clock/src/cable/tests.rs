//! Whole cables, simulated: apps that write and read packets the way Windows
//! does, on a performance counter the tests move.

extern crate std;

use std::vec::Vec;
use std::{format, vec};

use super::*;

const FREQ: u64 = 10_000_000;
const MS: u64 = FREQ / 1000;
/// As in the driver
const RING: usize = 64 * 1024;

fn pcm(sample_rate: u32, valid_bits: u16, container_bits: u16) -> Format {
    Format { sample_rate, channels: 2, container_bits, valid_bits }
}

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
        if let Some(play) = &self.play {
            self.cable.advance(now, &mut self.memory, read(&play.packets));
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
                convert(&sound(n, seed, played), &played, &mut out, &record.format);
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
    convert(&[0x34, 0x12, 0xFF, 0xFF], &pcm(1, 16, 16), &mut out, &pcm(1, 24, 32));
    assert_eq!(out, [0, 0, 0x34, 0x12, 0, 0, 0xFF, 0xFF]);
    // A 24-bit recorder never sees more than 24 bits
    convert(&[1, 2, 3, 4, 5, 6, 7, 8], &pcm(1, 32, 32), &mut out, &pcm(1, 24, 32));
    assert_eq!(out, [0, 2, 3, 4, 0, 6, 7, 8]);
    convert(&[1, 2, 3, 4, 5, 6, 7, 8], &pcm(1, 32, 32), &mut out[..4], &pcm(1, 16, 16));
    assert_eq!(out[..4], [3, 4, 7, 8]);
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
