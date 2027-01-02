//! The microphone as BlueCaster feeds it: a program writes to the private
//! device at the pace of a headset's clock, and another one records.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::thread::{sleep, spawn};
use std::time::Duration;

use audio_driver_proto::rate::Control;
use audio_driver_proto::{WriteHeader, Written};

use crate::compare::{self, Played, Recorded, examine_recording, pattern, put};
use crate::reader::Device;
use crate::stalls::Watch;
use crate::wasapi::{self, Capture, Format, Options, Render, now};
use crate::{Outcome, at};

/// The lead the test asks for, in µs, as BlueCaster does
const TARGET_US: u32 = 40_000;
/// What another program plays meanwhile. The pattern has no such frames in a
/// row.
const OTHER: [i32; 2] = [0x1234, 0x1234];
/// Silence before the pattern, in blocks of 10 ms
const QUIET: u64 = 50;

/// A headset: 10 ms of audio at a time, on a clock of its own
struct Headset {
    device: Device,
    format: Format,
    header: [u8; WriteHeader::SIZE],
    begin: u64,
    /// How much faster than the performance counter its clock runs, in ppm
    ppm: f64,
    block: u64,
    control: Control,
    rates: Vec<i32>,
    fills: Vec<i32>,
    last: Written,
}

impl Headset {
    fn new(format: &Format, ppm: f64) -> Result<Self, String> {
        let on_wire = audio_driver_proto::Format {
            sample_rate: format.rate,
            channels: 2,
            container_bits: format.container,
            valid_bits: format.valid,
        };
        Ok(Self {
            device: Device::open()?,
            format: *format,
            header: WriteHeader { format: on_wire, target_us: TARGET_US }.to_bytes(),
            begin: now(),
            ppm,
            block: 0,
            control: Control::new(TARGET_US),
            rates: Vec::new(),
            fills: Vec::new(),
            last: Written::default(),
        })
    }

    fn frames(&self) -> u32 {
        self.format.rate / 100
    }

    /// Waits until the next block is due and writes it. Returns when it was
    /// written.
    fn write(&mut self, mut frame: impl FnMut(u32) -> [i32; 2]) -> Result<u64, String> {
        let due = self.begin + (self.block as f64 * 100_000.0 / (1.0 + self.ppm / 1e6)) as u64;
        self.block += 1;
        let wait = due.saturating_sub(now());
        if wait > 0 {
            sleep(Duration::from_nanos(wait * 100));
        }
        let mut input = self.header.to_vec();
        input.resize(input.len() + self.frames() as usize * self.format.block(), 0);
        for (n, out) in (0..).zip(input[WriteHeader::SIZE..].chunks_exact_mut(self.format.block())) {
            let (left, right) = out.split_at_mut(self.format.block() / 2);
            let samples = frame(n);
            put(left, samples[0], self.format.valid, &self.format);
            put(right, samples[1], self.format.valid, &self.format);
        }
        let time = now();
        self.last = self.device.write(&input).map_err(|e| format!("WRITE: {e}"))?;
        self.fills.push(self.last.fill);
        // Of several blocks that are late, only the last one counts
        let next = self.begin + (self.block as f64 * 100_000.0 / (1.0 + self.ppm / 1e6)) as u64;
        if next <= now() {
            return Ok(time);
        }
        let us = u64::from(self.last.lasting().max(0).cast_unsigned()) * 1_000_000 / u64::from(self.format.rate);
        // A cable that empties is too fast; for a reader it is the other way
        if let Some(ppb) = self.control.observe(time / 10, us as u32) {
            self.device.set_rate(-ppb).map_err(|e| format!("SET_RATE: {e}"))?;
            self.rates.push(-ppb);
        }
        Ok(time)
    }

    fn report(&self) {
        let ms = |frames: i32| f64::from(frames) * 1000.0 / f64::from(self.format.rate);
        let mut fills = self.fills.clone();
        fills.sort_unstable();
        let part = |p: f64| ms(fills[((fills.len() - 1) as f64 * p) as usize]);
        println!(
            "waiting before each write: {:.1} / {:.1} / {:.1} / {:.1} / {:.1} ms (least / 1 % / median / 99 % / most)",
            part(0.0),
            part(0.01),
            part(0.5),
            part(0.99),
            part(1.0)
        );
        println!("the cable started anew {} times and left out {} frames", self.last.restarts, self.last.skipped);
        let late = &self.rates[self.rates.len() / 2..];
        if !late.is_empty() {
            let mean = late.iter().map(|&r| f64::from(r)).sum::<f64>() / late.len() as f64 / 1e3;
            println!("rate in the second half: {mean:+.1} ppm on average for a clock that is {:+.1} ppm off", self.ppm);
            let ends = [late.iter().min(), late.iter().max()].map(|r| r.map_or(0.0, |&r| f64::from(r) / 1e3));
            println!("rate at the least and at the most: {:+.0} and {:+.0} ppm", ends[0], ends[1]);
        }
    }
}

/// Another program that plays until it is stopped
fn play_other(format: Format, stop: Arc<AtomicBool>) -> Result<std::thread::JoinHandle<Outcome>, String> {
    let (started, ready) = channel();
    let thread = spawn(move || {
        at("priority", wasapi::init())?;
        let options = Options { exclusive: true, event: true, format, period: 0 };
        let stream = at("opening the stream", Render::open(&wasapi::speaker()?, &options))?;
        let write = |frames: u32| {
            at(
                "write",
                stream.write(frames, |data| {
                    for sample in data.chunks_exact_mut(format.block() / 2) {
                        put(sample, OTHER[0], format.valid, &format);
                    }
                }),
            )
        };
        write(stream.buffer)?;
        at("start", stream.start())?;
        let _ = started.send(());
        while !stop.load(Ordering::Acquire) {
            if !stream.wait() {
                return Err("no event for a second".into());
            }
            write(at("padding", stream.room())?)?;
        }
        at("stop", stream.stop())
    });
    match ready.recv() {
        Ok(()) => Ok(thread),
        Err(_) => Err(thread.join().map_err(|_| "the playing thread panicked")?.err().unwrap_or_default()),
    }
}

/// Records on another thread while `f` runs.
fn recording<R>(format: &Format, seconds: u32, f: impl FnOnce() -> Result<R, String>) -> Result<(Recorded, R), String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (started, ready) = channel();
    let on_stop = stop.clone();
    let options = Options { exclusive: true, event: true, format: *format, period: 0 };
    let thread = spawn(move || compare::record(&options, seconds, &on_stop, &started));
    let result = match ready.recv() {
        Ok(()) => f(),
        Err(_) => Err("no recording".into()),
    };
    stop.store(true, Ordering::Release);
    let recorded = thread.join().map_err(|_| "the recording thread panicked")??;
    Ok((recorded, result?))
}

/// Writes the pattern for `seconds` on a clock that is `ppm` off, and compares
/// what another program records.
///
/// `play`: a third program plays meanwhile, at a lowered volume. Neither may
/// reach the recording.
pub fn write(seconds: u32, format: &Format, ppm: f64, play: bool) -> Outcome {
    let (watch, begin) = (Watch::wanted(), now());
    let speaker = wasapi::speaker()?;
    let volume = at("volume", wasapi::Volume::of(&speaker))?;
    if play {
        at("setting the volume", volume.set([-20.0, -30.0], false))?;
    }
    let status = || Device::open().and_then(|d| d.status());
    let before = status()?;
    let result = recording(format, seconds + 1, || {
        let mut headset = Headset::new(format, ppm)?;
        let stop = Arc::new(AtomicBool::new(false));
        let mut other = None;
        for n in 0..QUIET {
            headset.write(|_| [0; 2])?;
            if play && n == QUIET / 2 {
                other = Some(play_other(*format, stop.clone())?);
            }
        }
        // The other program took its time to start
        headset.begin = now();
        headset.block = 0;
        let total = format.rate * seconds;
        let mut writes = Vec::with_capacity(seconds as usize * 100);
        let mut next = 0;
        while next < total + format.rate / 5 {
            let time =
                headset.write(|n| if next + n < total { pattern(next + n, format.valid.into()) } else { [0; 2] })?;
            if next < total {
                writes.push((next, time));
            }
            next += headset.frames();
        }
        let during = status()?;
        stop.store(true, Ordering::Release);
        if let Some(other) = other {
            other.join().map_err(|_| "the playing thread panicked")??;
            if during.speaker.is_none() {
                return Err("the status does not know the program that plays".into());
            }
        }
        headset.report();
        let same = |f: audio_driver_proto::Format| (f.sample_rate, f.container_bits) == (format.rate, format.container);
        if !during.writer.is_some_and(same) || headset.last.recording != format.rate {
            return Err("the driver does not know the writer or the recording".into());
        }
        Ok(Played { writes, total, valid: format.valid, bits: format.valid.into() })
    });
    if play {
        at("restoring the volume", volume.restore())?;
    }
    let (recorded, played) = result?;
    let after = status()?;
    println!("the driver counted {} lost frames", after.lost - before.lost);
    println!("the cable stood still for {} ms", after.held_ms - before.held_ms);
    recorded.explain_skips(begin);
    let mut losses = Vec::new();
    let result = examine_recording(&recorded, &played, format, &mut losses);
    watch.map_or(Ok(()), |w| w.explain(&losses, begin)).and(result)
}

/// What a recorded frame is
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Heard {
    Silence,
    Speaker,
    Writer,
}

/// The parts of a recording, without silence: what they are, and their first
/// and last frame
fn parts(frames: impl Iterator<Item = [i32; 2]>) -> Vec<(Heard, usize, usize)> {
    let mut parts: Vec<(Heard, usize, usize)> = Vec::new();
    for (n, frame) in frames.enumerate() {
        let what = match frame {
            [0, 0] => Heard::Silence,
            OTHER => Heard::Speaker,
            _ => Heard::Writer,
        };
        match parts.last_mut() {
            _ if what == Heard::Silence => {}
            Some(part) if part.0 == what => part.2 = n,
            _ => parts.push((what, n, n)),
        }
    }
    parts
}

/// A program plays all the time, and another one takes the microphone in the
/// middle third: the recording has to change to it and back.
pub fn ends(seconds: u32) -> Outcome {
    let format = Format { rate: 48_000, container: 32, valid: 24, float: false };
    at("volume", wasapi::full_volume(&wasapi::speaker()?))?;
    let third = Duration::from_millis(u64::from(seconds) * 1000 / 3);
    let (recorded, [came, left]) = recording(&format, seconds + 1, || {
        let stop = Arc::new(AtomicBool::new(false));
        let other = play_other(format, stop.clone())?;
        sleep(third);
        let mut headset = Headset::new(&format, 0.0)?;
        let came = now();
        let mut next = 0;
        while next < seconds * format.rate / 3 {
            headset.write(|n| pattern(next + n, 24))?;
            next += headset.frames();
        }
        headset.report();
        drop(headset);
        let left = now();
        sleep(third);
        stop.store(true, Ordering::Release);
        other.join().map_err(|_| "the playing thread panicked")??;
        Ok([came, left])
    })?;
    let samples = recorded
        .audio
        .chunks_exact(format.block())
        .map(|frame| [0, 4].map(|i| i32::from_le_bytes([frame[i], frame[i + 1], frame[i + 2], frame[i + 3]]) >> 8));
    let parts = parts(samples);
    let ms = |frames: usize| frames as f64 / 48.0;
    for (what, first, last) in &parts {
        println!("{what:?}: {:.1} to {:.1} ms", ms(*first), ms(*last));
    }
    let [(Heard::Speaker, ..), (Heard::Writer, first, last), (Heard::Speaker, again, _)] = parts[..] else {
        return Err("the recording did not change to the writer and back once each".into());
    };
    let (took, wrote) = (ms(last - first), (left - came) as f64 / 1e4);
    println!("written for {wrote:.0} ms, recorded for {took:.0} ms; {:.1} ms of silence after it", ms(again - last));
    if (took - wrote).abs() > 100.0 || ms(again - last) > 100.0 {
        return Err("the change took too long".into());
    }
    println!("PASS: the recording changed to the writer and back");
    Ok(())
}

/// A program plays one packet and hangs, while another one has the microphone
/// for `seconds`. The recording has to go on when that one leaves.
pub fn hang(seconds: u32) -> Outcome {
    /// The cable waits 100 ms for the hanging program; the rest is for a slow PC
    const MOST: u64 = 400;
    let format = Format { rate: 48_000, container: 32, valid: 24, float: false };
    let options = Options { exclusive: true, event: true, format, period: 0 };
    let mut headset = Headset::new(&format, 0.0)?;
    let player = at("opening the stream", Render::open(&wasapi::speaker()?, &options))?;
    let stop = Arc::new(AtomicBool::new(false));
    let on_stop = stop.clone();
    let (started, ready) = channel();
    // Everything that was recorded: when it came, and how many frames
    let recorder = spawn(move || {
        at("priority", wasapi::init())?;
        let recording = at("opening the recording", Capture::open(&wasapi::microphone()?, &options))?;
        at("start of the recording", recording.start())?;
        let _ = started.send(());
        let mut packets = Vec::new();
        while !on_stop.load(Ordering::Acquire) {
            // No event for a second is a result here
            if recording.wait() {
                let read = recording.read(|audio, _, _| packets.push((now(), audio.len() / format.block())));
                at("reading the recording", read)?;
            }
        }
        Ok::<_, String>(packets)
    });
    if ready.recv().is_err() {
        return Err(recorder.join().map_err(|_| "the recording thread panicked")?.err().unwrap_or_default());
    }
    headset.begin = now();
    for n in 0..seconds * 100 {
        headset.write(|_| [1; 2])?;
        if n == 20 {
            at("write", player.write(player.buffer, |data| data.fill(0)))?;
            at("start", player.start())?;
        }
    }
    drop(headset);
    let left = now();
    // Long enough to see the end of a silence as long as the hang
    sleep(Duration::from_secs(u64::from(seconds) + 3));
    stop.store(true, Ordering::Release);
    let end = now();
    let packets = recorder.join().map_err(|_| "the recording thread panicked")??;
    at("stop", player.stop())?;
    let times: Vec<u64> = std::iter::once(left)
        .chain(packets.iter().map(|p| p.0).filter(|&t| t > left && t < end))
        .chain(std::iter::once(end))
        .collect();
    let gap = times.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0) / 10_000;
    let heard = packets.iter().filter(|p| p.0 > left).map(|p| p.1).sum::<usize>() / 48;
    println!("hung for {seconds} s; after the writer left, {heard} ms were recorded in {} ms", (end - left) / 10_000);
    println!("longest time without a recorded packet: {gap} ms");
    if gap > MOST {
        return Err("the recording stopped when the writer left".into());
    }
    println!("PASS: the recording went on");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_of_a_recording() {
        let frames = [[0, 0], OTHER, OTHER, [0, 0], [1, 2], [0, 0], [3, 4], OTHER];
        assert_eq!(parts(frames.into_iter()), [(Heard::Speaker, 1, 2), (Heard::Writer, 4, 6), (Heard::Speaker, 7, 7)]);
        // The pattern never looks like the other program
        assert!((0..2_000_000).all(|n| pattern(n, 24) != OTHER && pattern(n, 16) != OTHER));
    }
}
