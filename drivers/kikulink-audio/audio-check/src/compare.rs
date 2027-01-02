//! Bit-perfect or not: plays a known pattern and compares it, frame by
//! frame, with what the private device hands out or the microphone records.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use audio_driver_proto::volume::{DECIBEL, SILENT};
use audio_driver_proto::{FLAG_END, FLAG_PROTECTED, Status};

use crate::reader::{Device, Packet, Recorder};
use crate::rights::Rights;
use crate::stalls::Watch;
use crate::wasapi::{self, Capture, Format, Options, Render, now};
use crate::{Outcome, at};

/// Frame `n` of the pattern as signed samples of `bits` bits: a counter and
/// a scrambled counter, so that a lost, repeated or changed frame shows
pub fn pattern(n: u32, bits: u32) -> [i32; 2] {
    let scrambled = (n ^ 0x5A5A_5A5A).wrapping_mul(0x9E37_79B1);
    [(n + 1) << (32 - bits), scrambled].map(|v| v.cast_signed() >> (32 - bits))
}

/// Frames that are not the ones expected, by what they are instead. Late
/// programs cause silence and audio from another place. A changed frame would
/// be a bug.
#[derive(Default)]
struct Differences {
    silent: usize,
    /// Frames from another place of the pattern
    moved: usize,
    changed: usize,
    /// How often the place changed
    jumps: usize,
    /// How far from its place the audio is now, in frames
    offset: i64,
}

impl Differences {
    /// Judges what came in place of frame `n` of the pattern.
    fn add(&mut self, got: [i32; 2], n: u32, bits: u32) {
        // The first channel counts, modulo the sample's range
        let ahead = got[0].cast_unsigned().wrapping_sub(1).wrapping_sub(n) << (32 - bits);
        let offset = i64::from(ahead.cast_signed() >> (32 - bits));
        let from = u32::try_from(i64::from(n) + offset);
        if from.is_ok_and(|from| pattern(from, bits) == got) {
            if offset != self.offset {
                self.jumps += 1;
                self.offset = offset;
            }
            self.moved += usize::from(offset != 0);
        } else if got == [0; 2] {
            self.silent += 1;
        } else {
            self.changed += 1;
        }
    }

    fn total(&self) -> usize {
        self.silent + self.moved + self.changed
    }
}

impl std::fmt::Display for Differences {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { silent, moved, changed, jumps, .. } = self;
        write!(f, "{} differ ({silent} silent, {moved} moved in {jumps} jumps, {changed} changed)", self.total())
    }
}

/// Writes a sample of `valid` bits in the client's format
pub fn put(out: &mut [u8], sample: i32, valid: u16, format: &Format) {
    if format.float {
        let scale = f64::from(1u32 << (valid - 1));
        out.copy_from_slice(&((f64::from(sample) / scale) as f32).to_le_bytes());
    } else {
        // The valid bits are at the top of the container
        let bytes = (sample << (32 - valid)).to_le_bytes();
        out.copy_from_slice(&bytes[4 - out.len()..]);
    }
}

/// The samples of a frame the driver handed out, `valid` bits each
pub fn get(frame: &[u8], container: u16, valid: u16) -> [i32; 2] {
    let width = usize::from(container / 8);
    std::array::from_fn(|channel| {
        let mut bytes = [0; 4];
        bytes[4 - width..].copy_from_slice(&frame[channel * width..][..width]);
        i32::from_le_bytes(bytes) >> (32 - valid)
    })
}

/// Middle, 99th percentile and largest of some times, in ms
fn spread(mut times: Vec<u64>) -> String {
    times.sort_unstable();
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize] as f64 / 1e4;
    if times.is_empty() { "none".into() } else { format!("{:.3} / {:.3} / {:.3} ms", at(0.5), at(0.99), at(1.0)) }
}

/// What was played
pub struct Played {
    /// Frame number at the start of each write, and when it was handed over
    pub writes: Vec<(u32, u64)>,
    /// Frames of the pattern
    pub total: u32,
    /// Bits of a sample the format carries, and those the pattern uses
    pub valid: u16,
    pub bits: u32,
}

/// The driver's own way out: the private device.
///
/// `headroom`: how many bits below full scale the pattern stays.
/// `pause`: stop halfway for a moment and go on without a reset.
pub fn compare(options: &Options, seconds: u32, headroom: u32, pause: bool) -> Outcome {
    let (watch, begin) = (Watch::wanted(), now());
    let recorder = Recorder::start(16)?;
    let played = play_pattern(options, seconds, headroom, pause)?;
    let packets = recorder.finish()?;
    let mut losses = Vec::new();
    let result = examine(&packets, &played, &mut losses);
    watch.map_or(Ok(()), |w| w.explain(&losses, begin)).and(result)
}

/// The cable: what another app records from the microphone, in the same mode
/// and format
///
/// `reader`: another program reads the private device meanwhile.
pub fn through_the_cable(options: &Options, seconds: u32, headroom: u32, reader: bool) -> Outcome {
    let (watch, begin) = (Watch::wanted(), now());
    let reader = reader.then(|| Recorder::start(16)).transpose()?;
    // The driver's own counters, where this process may ask for them
    let counters = || Device::open().and_then(|d| d.status()).ok();
    let before = counters();
    let stop = Arc::new(AtomicBool::new(false));
    let (started, ready) = std::sync::mpsc::channel();
    let (on_stop, on_options) = (stop.clone(), *options);
    let thread = std::thread::spawn(move || record(&on_options, seconds, &on_stop, &started));
    let played = match ready.recv() {
        Ok(()) => play_pattern(options, seconds, headroom, false),
        // record() returned early and says why
        Err(_) => Err("no recording".into()),
    };
    stop.store(true, Ordering::Release);
    let recorded = thread.join().map_err(|_| "the recording thread panicked")??;
    if let (Some(before), Some(after)) = (before, counters()) {
        let (missed, lost) = (after.missed - before.missed, after.lost - before.lost);
        println!("the driver counted {missed} frames written too late and {lost} lost");
        println!("the cable waited {} ms for late programs", after.held_ms - before.held_ms);
    }
    recorded.explain_skips(begin);
    let played = played?;
    let read = reader.map_or(Ok(()), |reader| examine(&reader.finish()?, &played, &mut Vec::new()));
    let mut losses = Vec::new();
    let result = examine_recording(&recorded, &played, &options.format, &mut losses).and(read);
    watch.map_or(Ok(()), |w| w.explain(&losses, begin)).and(result)
}

/// Starts and stops a player `times` times during one recording, and compares
/// each round. A stream that started in the past would set the cable's time
/// back, and the recording would stand still or repeat audio.
pub fn restarts(options: &Options, times: u32) -> Outcome {
    let (watch, begin) = (Watch::wanted(), now());
    let status = || Device::open().and_then(|d| d.status());
    let before = status()?;
    let stop = Arc::new(AtomicBool::new(false));
    let (started, ready) = std::sync::mpsc::channel();
    let (on_stop, on_options) = (stop.clone(), *options);
    // A round takes its second of audio, half a second of silence and the time
    // to open the stream
    let thread = std::thread::spawn(move || record(&on_options, times * 3, &on_stop, &started));
    let rounds = match ready.recv() {
        Ok(()) => (0..times).map(|_| play_pattern(options, 1, 0, false)).collect::<Result<Vec<_>, _>>(),
        Err(_) => Err("no recording".into()),
    };
    stop.store(true, Ordering::Release);
    let recorded = thread.join().map_err(|_| "the recording thread panicked")??;
    let after = status()?;
    println!(
        "the driver counted {} frames written too late and {} lost",
        after.missed - before.missed,
        after.lost - before.lost
    );
    let waited = (after.held_ms - before.held_ms) as f64 / 1e3;
    recorded.explain_skips(begin);
    let (Some(first), Some(last)) = (recorded.arrivals.first(), recorded.arrivals.last()) else {
        return Err("nothing was recorded".into());
    };
    let took = (last.1 - first.1) as f64 / 1e7;
    let block = options.format.block();
    let length = (last.0 - first.0) as f64 / block as f64 / f64::from(options.format.rate);
    println!("recorded {length:.3} s in {took:.3} s; the cable waited {waited:.3} s");
    let mut losses = Vec::new();
    let good = compare_rounds(&recorded, &rounds?, &options.format, &mut losses);
    println!("rounds: {good} of {times} bit-perfect");
    watch.map_or(Ok(()), |w| w.explain(&losses, begin))?;
    if good < times as usize || !recorded.skips.is_empty() || recorded.breaks > 0 {
        return Err("not bit-perfect".into());
    }
    if (length + waited - took).abs() > 0.05 {
        return Err("the recording does not keep its pace".into());
    }
    println!("PASS: bit-perfect");
    Ok(())
}

/// Plays the pattern, copy-protected in its middle third, and checks both ways
/// out of the cable: nothing that was written under the protection may come
/// out, and what was written before and after it must.
pub fn protected(options: &Options, seconds: u32, rights: Rights) -> Outcome {
    let device = wasapi::speaker()?;
    at("volume", wasapi::full_volume(&device))?;
    let reader = Recorder::start(16)?;
    let status = || Device::open().and_then(|d| d.status());
    let stop = Arc::new(AtomicBool::new(false));
    let (started, ready) = std::sync::mpsc::channel();
    let (on_stop, on_options) = (stop.clone(), *options);
    let thread = std::thread::spawn(move || record(&on_options, seconds, &on_stop, &started));
    let played = match ready.recv() {
        Ok(()) => play_protected(options, seconds, rights, &status),
        Err(_) => Err("no recording".into()),
    };
    stop.store(true, Ordering::Release);
    let recorded = thread.join().map_err(|_| "the recording thread panicked")??;
    let packets = reader.finish()?;
    let played = played?;

    let valid = if options.format.float { 24 } else { options.format.valid };
    let bits = u32::from(valid);
    let microphone: Vec<_> =
        recorded.audio.chunks_exact(options.format.block()).map(|frame| read(frame, &options.format, valid)).collect();
    let mut direct = Vec::new();
    for packet in &packets {
        let f = packet.header.format;
        let frames: Vec<_> =
            packet.audio.chunks_exact(f.block()).map(|frame| get(frame, f.container_bits, valid)).collect();
        if packet.header.flags & FLAG_PROTECTED != 0 && frames.iter().any(|f| *f != [0; 2]) {
            return Err("a read marked as copy-protected is not silent".into());
        }
        direct.extend(frames);
    }
    println!(
        "private device: {} reads, {} of them copy-protected",
        packets.len(),
        packets.iter().filter(|p| p.header.flags & FLAG_PROTECTED != 0).count()
    );
    let ends = [("microphone", microphone), ("private device", direct)].map(|(end, frames)| {
        let [before, inside, after] = thirds(&frames, &played, bits);
        println!(
            "{end}: {before} of {} frames before the protection, {inside} of {} under it, {after} of {} after it",
            played.from,
            played.to - played.from,
            played.total - played.to
        );
        // A few packets around each change may be silent
        let most = |part: u32| part - (options.format.rate / 2).min(part);
        if inside > 0 {
            Err(format!("the {end} got copy-protected audio"))
        } else if before < most(played.from) || after < most(played.total - played.to) {
            Err(format!("the {end} lost audio that is not protected"))
        } else {
            Ok(())
        }
    });
    ends.into_iter().collect::<Outcome>()?;
    println!("PASS: only the protected audio is silent, at both ends");
    Ok(())
}

/// Several programs play in shared mode, and one of them is copy-protected:
/// the cable is protected as long as that one plays. The next stream is not.
pub fn protected_players(options: &Options, rights: Rights) -> Outcome {
    let open = || at("opening the stream", Render::open(&wasapi::speaker()?, options));
    let play = |streams: &[&Render]| -> Outcome {
        for _ in 0..30 {
            for stream in streams {
                stream.wait();
                at("write", stream.room().and_then(|room| stream.write_silence(room)))?;
            }
        }
        Ok(())
    };
    let expect = |protected: bool, when: &str| -> Outcome {
        let found = Device::open()?.status()?.protected;
        println!("{when}: {}", if found { "protected" } else { "not protected" });
        if found == protected { Ok(()) } else { Err(format!("wrong {when}")) }
    };
    let start = |stream: &Render| at("start", stream.write_silence(stream.buffer).and_then(|()| stream.start()));

    let other = open()?;
    start(&other)?;
    let one = open()?;
    start(&one)?;
    play(&[&other, &one])?;
    expect(false, "with two players")?;
    let protection = at("setting the protection", one.protect(rights))?;
    play(&[&other, &one])?;
    expect(true, "with one of them protected")?;
    // As a program that ends without lifting it
    drop(protection);
    drop(one);
    play(&[&other])?;
    expect(false, "after the protected one closed")?;

    let one = open()?;
    start(&one)?;
    let protection = at("setting the protection", one.protect(rights))?;
    play(&[&other, &one])?;
    expect(true, "with a protected player again")?;
    drop(other);
    play(&[&one])?;
    expect(true, "after the other one closed")?;
    drop(protection);
    drop(one);
    let next = open()?;
    start(&next)?;
    play(&[&next])?;
    expect(false, "with a new player")?;
    println!("PASS: the cable is protected exactly while a protected stream plays");
    Ok(())
}

/// Moves Windows' volume of the speaker and checks both ways out of the cable:
/// the private device has to hand out the samples at full scale and say how
/// loud they are meant to be, and the microphone has to be that loud.
pub fn volume(options: &Options, seconds: u32) -> Outcome {
    let speaker = wasapi::speaker()?;
    let volume = at("volume", wasapi::Volume::of(&speaker))?;
    let (range, hardware) = at("volume", volume.range())?;
    println!("Windows' range: {:.2} to {:.2} dB in steps of {:.3}", range[0], range[1], range[2]);
    if !hardware {
        return Err("Windows does not use the driver's volume and mute".into());
    }
    let result = [([0.0, 0.0], false), ([-6.0, -20.0], false), ([-40.0, -3.0], false), ([-6.0, -6.0], true)]
        .into_iter()
        .try_for_each(|(levels, muted)| {
            println!("-- left {} dB, right {} dB, muted: {muted}", levels[0], levels[1]);
            at("setting the volume", volume.set(levels, muted))?;
            volume_step(options, seconds, levels, muted)
        });
    // Whatever happened, the user gets the volume back
    at("restoring the volume", volume.restore())?;
    result?;
    println!("PASS: both ways out follow the volume");
    Ok(())
}

fn volume_step(options: &Options, seconds: u32, levels: [f32; 2], muted: bool) -> Outcome {
    let reader = Recorder::start(16)?;
    let stop = Arc::new(AtomicBool::new(false));
    let (started, ready) = std::sync::mpsc::channel();
    let (on_stop, on_options) = (stop.clone(), *options);
    let thread = std::thread::spawn(move || record(&on_options, seconds, &on_stop, &started));
    let played = match ready.recv() {
        Ok(()) => play_as_it_is(options, seconds, 0, false),
        Err(_) => Err("no recording".into()),
    };
    stop.store(true, Ordering::Release);
    let recorded = thread.join().map_err(|_| "the recording thread panicked")??;
    let packets = reader.finish()?;
    let played = played?;

    examine(&packets, &played, &mut Vec::new())?;
    // Windows may round to the driver's steps
    let fits = |told: i32, level: f32| {
        if muted { told == SILENT } else { (told as f32 / DECIBEL as f32 - level).abs() <= 0.13 }
    };
    if let Some(p) = packets.iter().find(|p| !(0..2).all(|i| fits(p.header.levels[i], levels[i]))) {
        return Err(format!("the private device says {:?} (1/65536 dB)", p.header.levels));
    }
    let all = (0..played.total).map(|n| pattern(n, played.bits));
    let frames = recorded.audio.chunks_exact(options.format.block());
    let heard = frames.map(|frame| read(frame, &options.format, played.valid));
    let (whole, heard) = (energy(all), energy(heard));
    if muted {
        return if heard == [0.0; 2] { Ok(()) } else { Err("the microphone is not silent".into()) };
    }
    let found: [f64; 2] = std::array::from_fn(|i| 10.0 * (heard[i] / whole[i]).log10());
    println!("microphone: left {:.2} dB, right {:.2} dB", found[0], found[1]);
    if (0..2).any(|i| (found[i] - f64::from(levels[i])).abs() > 0.3) {
        return Err("the microphone has the wrong volume".into());
    }
    Ok(())
}

/// The sum of the squares of each channel's samples
fn energy(frames: impl Iterator<Item = [i32; 2]>) -> [f64; 2] {
    frames.fold([0.0; 2], |sum, frame| std::array::from_fn(|i| sum[i] + f64::from(frame[i]).powi(2)))
}

/// Frames of the pattern: which ones were written while the stream was
/// protected
struct Third {
    from: u32,
    to: u32,
    total: u32,
}

/// How many different frames of the pattern are there from before, under and
/// after the protection
fn thirds(frames: &[[i32; 2]], played: &Third, bits: u32) -> [u32; 3] {
    let mut heard = vec![false; played.total as usize];
    for &frame in frames {
        // The first channel counts from 1, modulo the sample's range
        let count = frame[0].cast_unsigned() << (32 - bits) >> (32 - bits);
        let range = 1u64 << bits;
        let mut n = (u64::from(count) + range - 1) % range;
        while n < u64::from(played.total) {
            if frame == pattern(n as u32, bits) {
                heard[n as usize] = true;
            }
            n += range;
        }
    }
    [0..played.from, played.from..played.to, played.to..played.total]
        .map(|part| heard[part.start as usize..part.end as usize].iter().filter(|h| **h).count() as u32)
}

fn play_protected(
    options: &Options,
    seconds: u32,
    rights: Rights,
    status: &dyn Fn() -> Result<Status, String>,
) -> Result<Third, String> {
    let stream = at("opening the stream", Render::open(&wasapi::speaker()?, options))?;
    let valid = if options.format.float { 24 } else { options.format.valid };
    let total = options.format.rate * seconds;
    let mut next = 0;
    let mut write = |frames: u32| {
        let result = stream.write(frames, |data| {
            for frame in data.chunks_exact_mut(options.format.block()) {
                let samples = if next < total { pattern(next, u32::from(valid)) } else { [0; 2] };
                next += 1;
                let (left, right) = frame.split_at_mut(frame.len() / 2);
                put(left, samples[0], valid, &options.format);
                put(right, samples[1], valid, &options.format);
            }
        });
        at("write", result).map(|()| next)
    };
    let mut written = write(stream.buffer)?;
    at("start", stream.start())?;
    let (mut protection, mut from, mut to) = (None, None, None);
    while written < total + options.format.rate / 2 {
        if !stream.wait() {
            return Err("no event for a second".into());
        }
        if written >= total / 3 && from.is_none() {
            protection = Some(at("setting the protection", stream.protect(rights))?);
            from = Some(written);
            if !status()?.protected {
                return Err("the driver does not know that the stream is protected".into());
            }
        }
        if written >= total / 3 * 2 && to.is_none() {
            if let Some(protection) = protection.take() {
                at("ending the protection", protection.lift())?;
            }
            to = Some(written);
            if status()?.protected {
                return Err("the driver still sees the stream as protected".into());
            }
        }
        written = write(at("padding", stream.room())?)?;
    }
    at("stop", stream.stop())?;
    drop(stream);
    std::thread::sleep(std::time::Duration::from_millis(100));
    Ok(Third { from: from.unwrap_or(0), to: to.unwrap_or(0), total })
}

/// How many rounds came through unchanged, one after the other with nothing
/// but silence in between
fn compare_rounds(recorded: &Recorded, rounds: &[Played], format: &Format, losses: &mut Vec<u64>) -> usize {
    let block = format.block();
    let arrived = |frame: usize| {
        let piece = recorded.arrivals.partition_point(|a| a.0 <= frame * block).checked_sub(1)?;
        Some(recorded.arrivals[piece].1)
    };
    let (mut at, mut good) = (0, 0);
    let frames = recorded.audio.len() / block;
    for (round, played) in rounds.iter().enumerate() {
        let frame = |n: usize| read(&recorded.audio[n * block..][..block], format, played.valid);
        let Some(first) = (at..frames).find(|&n| frame(n) != [0; 2]) else {
            println!("round {round}: nothing was recorded");
            continue;
        };
        let mut wrong = Differences::default();
        let end = (first + played.total as usize).min(frames);
        for n in first..end {
            wrong.add(frame(n), (n - first) as u32, played.bits);
        }
        // What is left of a round that lost its place
        at = (end..frames).find(|&n| frame(n) == [0; 2]).unwrap_or(frames);
        if wrong.total() > 0 || end - first < played.total as usize || at > end {
            println!("round {round}: {} frames, {wrong}, {} frames too many", end - first, at - end);
            losses.extend(arrived(first));
        } else {
            good += 1;
        }
    }
    good
}

/// Records without playing anything: how loud it is, and whether the
/// recording keeps the pace of the PC's clock
pub fn record_only(options: &Options, seconds: u64) -> Outcome {
    let watch = Watch::wanted();
    let held = || Device::open().and_then(|d| d.status()).map_or(0, |s| s.held_ms);
    let held_before = held();
    let stream = at("opening the recording", Capture::open(&wasapi::microphone()?, options))?;
    at("start of the recording", stream.start())?;
    let (mut due, mut skipped, mut losses) = (None, 0, Vec::new());
    let (begin, mut frames, mut breaks, mut loud) = (now(), 0, 0, 0u64);
    let (mut first, mut last) = (None, (0, 0));
    let mut wakes = Vec::new();
    while now() < begin + seconds * 10_000_000 {
        if !stream.wait() {
            return Err("no event for the recording for a second".into());
        }
        let time = now();
        wakes.push(time);
        let read = stream.read(|audio, lost, place| {
            if due.is_some_and(|due| due != place) {
                skipped += place.wrapping_sub(due.unwrap_or(place)).cast_signed();
                losses.push(time);
            }
            due = Some(place + (audio.len() / options.format.block()) as u64);
            breaks += usize::from(lost && frames > 0);
            frames += (audio.len() / options.format.block()) as u64;
            loud += audio.chunks_exact(options.format.block()).filter(|f| f.iter().any(|&b| b != 0)).count() as u64;
        });
        at("reading the recording", read)?;
        if frames > last.1 {
            last = (time, frames);
            first = first.or(Some(last));
        }
    }
    let first = first.ok_or("nothing was recorded")?;
    let (took, recorded) =
        ((last.0 - first.0) as f64 / 1e7, (last.1 - first.1) as f64 / f64::from(options.format.rate));
    println!("recorded {recorded:.4} s of audio in {took:.4} s, {:+.1} ms off", (recorded - took) * 1000.0);
    let waited = f64::from(held() - held_before) / 1000.0;
    println!("the cable waited {:.0} ms for late programs", waited * 1000.0);
    // A program that comes a whole period late has lost a packet
    println!("wake-ups: {}, {}", wakes.len(), crate::gaps(&wakes));
    let mean = (took * 1e7 / wakes.len() as f64) as u64;
    let late: Vec<u64> = wakes.windows(2).map(|w| w[1] - w[0]).filter(|gap| *gap > mean * 3 / 2).collect();
    println!("late wake-ups: {}, {:.1} ms in all", late.len(), late.iter().map(|g| g - mean).sum::<u64>() as f64 / 1e4);
    println!("frames that are not silent: {loud} of {frames}; breaks Windows reported: {breaks}");
    println!("frames missing from the numbering: {skipped}, in {} places", losses.len());
    watch.map_or(Ok(()), |w| w.explain(&losses, begin))?;
    if (recorded + waited - took).abs() > 0.05 || breaks > 0 || skipped != 0 {
        return Err("the recording does not keep its pace".into());
    }
    println!("PASS");
    Ok(())
}

/// What the microphone delivered
#[derive(Default)]
pub struct Recorded {
    pub audio: Vec<u8>,
    /// Where each piece begins in `audio`, and when it arrived
    arrivals: Vec<(usize, u64)>,
    /// How often Windows said that audio is missing
    breaks: usize,
    /// Pieces whose place Windows gives does not follow on the last one: when
    /// they arrived, how long after the last piece, and how many frames are
    /// missing
    skips: Vec<(u64, u64, i64)>,
}

impl Recorded {
    /// How late the program was when packets were missing
    pub fn explain_skips(&self, begin: u64) {
        let missing: i64 = self.skips.iter().map(|s| s.2).sum();
        println!("missing according to Windows: {missing} frames in {} places", self.skips.len());
        for &(at, gap, frames) in self.skips.iter().take(40) {
            println!(
                "missing at {:.3} s: {frames} frames; {:.1} ms passed since the previous read",
                at.saturating_sub(begin) as f64 / 1e7,
                gap as f64 / 1e4
            );
        }
        let gaps = self.arrivals.windows(2).map(|w| w[1].1 - w[0].1).collect();
        println!("time between reads: {} (median / 99 % / largest)", spread(gaps));
    }
}

/// `seconds`: how long the pattern is
pub fn record(options: &Options, seconds: u32, stop: &AtomicBool, started: &Sender<()>) -> Result<Recorded, String> {
    at("priority", wasapi::init())?;
    let stream = at("opening the recording", Capture::open(&wasapi::microphone()?, options))?;
    // Moving a growing buffer takes longer than a few packets, and those
    // would be lost. The cable may wait, so there is room for more.
    let room = (seconds as usize * 3 / 2 + 10) * options.format.rate as usize * options.format.block();
    let mut recorded =
        Recorded { audio: Vec::with_capacity(room), arrivals: Vec::with_capacity(room / 1024), ..Default::default() };
    let mut due = None;
    at("start of the recording", stream.start())?;
    let _ = started.send(());
    while !stop.load(Ordering::Acquire) {
        if !stream.wait() {
            return Err("no event for the recording for a second".into());
        }
        let time = now();
        let read = stream.read(|audio, lost, place| {
            if let Some(due) = due.filter(|due| *due != place) {
                let gap = recorded.arrivals.last().map_or(0, |last| time - last.1);
                recorded.skips.push((time, gap, place.wrapping_sub(due).cast_signed()));
            }
            due = Some(place + (audio.len() / options.format.block()) as u64);
            // The first piece always counts as a break
            recorded.breaks += usize::from(lost && !recorded.arrivals.is_empty());
            recorded.arrivals.push((recorded.audio.len(), time));
            recorded.audio.extend_from_slice(audio);
        });
        at("reading the recording", read)?;
    }
    Ok(recorded)
}

/// `losses`: gets the times at which something wrong arrived
pub fn examine_recording(recorded: &Recorded, played: &Played, format: &Format, losses: &mut Vec<u64>) -> Outcome {
    let block = format.block();
    let want = |n| pattern(n, played.bits);
    let frames: Vec<[i32; 2]> = recorded.audio.chunks_exact(block).map(|f| read(f, format, played.valid)).collect();
    let first = frames.iter().position(|f| *f == want(0)).ok_or("the pattern does not start in the recording")?;
    let before = frames[..first].iter().filter(|f| **f != [0; 2]).count();
    let pattern = &frames[first..];
    let compared = pattern.len().min(played.total as usize);
    let mut wrong = Differences::default();
    let arrived = |frame: usize| {
        let piece = recorded.arrivals.partition_point(|a| a.0 <= frame * block).checked_sub(1)?;
        Some(recorded.arrivals[piece].1)
    };
    for (n, frame) in pattern[..compared].iter().enumerate() {
        let before = (wrong.silent, wrong.jumps, wrong.changed);
        wrong.add(*frame, n as u32, played.bits);
        if (wrong.silent, wrong.jumps, wrong.changed) != before {
            losses.extend(arrived(first + n));
        }
    }
    if let Some(n) = (0..compared).find(|&n| pattern[n] != want(n as u32)) {
        println!("first difference: frame {n} is {:X?}, not {:X?}", pattern[n], want(n as u32));
    }
    // From the write that contains a frame to the arrival of the piece that
    // contains it
    let delay = played.writes.iter().filter_map(|&(frame, written)| {
        let frame = first + frame as usize;
        (frame * block < recorded.audio.len()).then(|| arrived(frame).map(|at| at.saturating_sub(written)))?
    });
    println!("write to recording: {} (median / 99 % / largest)", spread(delay.collect()));
    println!("breaks Windows reported: {}", recorded.breaks);
    println!("compared {compared} of {} frames: {wrong}", played.total);
    if before > 0 {
        println!("{before} frames of something else came first");
    }
    if compared < played.total as usize || wrong.total() > 0 || before > 0 || recorded.breaks > 0 {
        return Err("not bit-perfect".into());
    }
    println!("PASS: bit-perfect");
    Ok(())
}

/// The samples of a frame in the client's format, `valid` bits each
fn read(frame: &[u8], format: &Format, valid: u16) -> [i32; 2] {
    if !format.float {
        return get(frame, format.container, valid);
    }
    std::array::from_fn(|channel| {
        let sample = f32::from_le_bytes(std::array::from_fn(|i| frame[channel * 4 + i]));
        (f64::from(sample) * f64::from(1u32 << (valid - 1))).round() as i32
    })
}

/// At full volume
fn play_pattern(options: &Options, seconds: u32, headroom: u32, pause: bool) -> Result<Played, String> {
    at("volume", wasapi::full_volume(&wasapi::speaker()?))?;
    play_as_it_is(options, seconds, headroom, pause)
}

/// At the speaker's volume as it is
fn play_as_it_is(options: &Options, seconds: u32, headroom: u32, mut pause: bool) -> Result<Played, String> {
    let device = wasapi::speaker()?;
    let stream = at("opening the stream", Render::open(&device, options))?;
    if !options.exclusive {
        let (level, muted) = at("volume", stream.full_volume())?;
        if level != 1.0 || muted {
            println!("the stream's volume was {level:.2}, muted: {muted}");
        }
    }
    // 24 bits survive the engine's 32-bit float
    let valid = if options.format.float { 24 } else { options.format.valid };
    let bits = u32::from(valid) - headroom;
    let total = options.format.rate * seconds;
    let mut next = 0;
    let mut writes: Vec<(u32, u64)> = Vec::with_capacity(seconds as usize * 1000);
    let mut write = |frames: u32| {
        let first = next;
        let result = stream.write(frames, |data| {
            for frame in data.chunks_exact_mut(options.format.block()) {
                let samples = if next < total { pattern(next, bits) } else { [0; 2] };
                next += 1;
                let (left, right) = frame.split_at_mut(frame.len() / 2);
                put(left, samples[0], valid, &options.format);
                put(right, samples[1], valid, &options.format);
            }
            if first < total {
                writes.push((first, now()));
            }
        });
        at("write", result).map(|()| next)
    };
    write(stream.buffer)?;
    at("start", stream.start())?;
    // A bit of silence at the end, so that the pattern's end is out
    let end = total + options.format.rate / 2;
    let (mut written, mut peak) = (0, 0.0f32);
    while written < end {
        if !stream.wait() {
            return Err("no event for a second".into());
        }
        written = write(at("padding", stream.room())?)?;
        if pause && written > total / 2 {
            pause = false;
            at("stop", stream.stop())?;
            std::thread::sleep(std::time::Duration::from_millis(300));
            at("start", stream.start())?;
        }
        if !options.exclusive && written > total / 2 && peak == 0.0 {
            peak = at("peak", wasapi::peak(&device))?;
        }
    }
    if !options.exclusive {
        println!("engine's peak meter halfway: {peak:.3}");
    }
    at("stop", stream.stop())?;
    drop(stream);
    std::thread::sleep(std::time::Duration::from_millis(100));
    Ok(Played { writes, total, valid, bits })
}

/// `losses`: gets the times at which something wrong arrived
fn examine(packets: &[Packet], played: &Played, losses: &mut Vec<u64>) -> Outcome {
    let Played { writes, total, valid, bits } = played;
    let (total, valid, bits) = (*total, *valid, *bits);
    let first = packets.first().ok_or("the driver handed out nothing")?;
    let f = first.header.format;
    println!(
        "driver: {} reads ({} copy-protected) from position {}, stream {}, {} Hz {}/{}, {} channels",
        packets.len(),
        packets.iter().filter(|p| p.header.flags & FLAG_PROTECTED != 0).count(),
        first.header.position,
        first.header.stream,
        f.sample_rate,
        f.valid_bits,
        f.container_bits,
        f.channels
    );
    // A device with more bits than the source has the samples at the top
    let shift = u32::from(f.valid_bits.saturating_sub(valid));
    let (mut expected, mut gaps, mut ended) = (first.header.position, 0, false);
    // The pattern's next frame; None until its first frame appeared
    let mut n: Option<u32> = None;
    let (mut wrong, mut skipped) = (Differences::default(), 0u32);
    let mut wake = Vec::new();
    let mut delay = Vec::new();
    let mut writes = writes.iter().peekable();
    for packet in packets {
        let h = &packet.header;
        if h.stream != first.header.stream || h.format != f {
            return Err("another stream in between".into());
        }
        if h.flags & FLAG_END != 0 {
            ended = true;
            continue;
        }
        if h.position != expected {
            if gaps == 0 {
                println!("first gap: position {} where {expected} was due", h.position);
            }
            gaps += 1;
            losses.push(packet.arrived);
            // Go on comparing behind the gap
            n = n.map(|n| n.wrapping_add(h.position.wrapping_sub(expected) as u32));
        }
        expected = h.position + (packet.audio.len() / f.block()) as u64;
        wake.push(packet.arrived.saturating_sub(wasapi::to_hns(h.written)));
        for frame in packet.audio.chunks_exact(f.block()) {
            let got = get(frame, f.container_bits, f.valid_bits);
            let want = |n| pattern(n, bits).map(|v| v << shift);
            let Some(at) = n else {
                if got == want(0) {
                    n = Some(1);
                } else if got != [0; 2] {
                    if skipped == 0 {
                        println!("before the pattern: {got:X?} in the read at position {}", h.position);
                    }
                    skipped += 1;
                }
                continue;
            };
            if at >= total {
                continue;
            }
            // The frame that starts a write: how long it took to get here
            while writes.next_if(|w| w.0 < at).is_some() {}
            if let Some(w) = writes.next_if(|w| w.0 == at) {
                delay.push(packet.arrived.saturating_sub(w.1));
            }
            if got != want(at) && wrong.total() == 0 {
                println!("first difference: frame {at} is {got:X?}, not {:X?} (read at {})", want(at), h.position);
            }
            let before = (wrong.silent, wrong.jumps, wrong.changed);
            wrong.add(got.map(|v| v >> shift), at, bits);
            if (wrong.silent, wrong.jumps, wrong.changed) != before {
                losses.push(packet.arrived);
            }
            n = Some(at + 1);
        }
    }
    println!("position gaps: {gaps}, end of stream seen: {ended}");
    println!("driver to reader: {} (median / 99 % / largest)", spread(wake));
    println!("write to reader: {} (median / 99 % / largest)", spread(delay));
    let compared = n.unwrap_or(0);
    println!("compared {compared} of {total} frames: {wrong}");
    if skipped > 0 {
        println!("{skipped} frames of something else came first");
    }
    if compared < total || wrong.total() > 0 || gaps > 0 || skipped > 0 || !ended {
        return Err("not bit-perfect".into());
    }
    println!("PASS: bit-perfect");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_the_samples_have_a_quarter_of_the_energy() {
        let [whole, half] = [1, 2].map(|part| energy([[100, -40], [-60, 80]].into_iter().map(|f| f.map(|v| v / part))));
        assert_eq!(whole, [13_600.0, 8_000.0]);
        assert_eq!(whole, half.map(|e| e * 4.0));
    }

    #[test]
    fn samples_survive_every_container() {
        for (valid, container) in [(16, 16), (24, 24), (24, 32), (32, 32)] {
            let format = Format { rate: 48_000, container, valid, float: false };
            for n in [0, 1, 77, 40_000, 9_000_000] {
                let samples = pattern(n, u32::from(valid));
                let mut frame = vec![0; format.block()];
                let (left, right) = frame.split_at_mut(format.block() / 2);
                put(left, samples[0], valid, &format);
                put(right, samples[1], valid, &format);
                assert_eq!(get(&frame, container, valid), samples);
            }
        }
    }

    #[test]
    fn differences_are_told_apart() {
        for bits in [14, 16, 22, 24, 32] {
            let mut d = Differences::default();
            for n in 100_000..100_010 {
                d.add(pattern(n, bits), n, bits);
            }
            assert_eq!(d.total(), 0);
            // A period dropped, one played twice, a gap and a flipped bit
            d.add(pattern(100_490, bits), 100_010, bits);
            d.add(pattern(100_491, bits), 100_011, bits);
            d.add(pattern(99_532, bits), 100_012, bits);
            d.add([0; 2], 100_013, bits);
            let [left, right] = pattern(100_014, bits);
            d.add([left, right ^ 1], 100_014, bits);
            assert_eq!((d.moved, d.jumps, d.silent, d.changed), (3, 2, 1, 1), "{bits} bits");
        }
    }

    #[test]
    fn frames_are_found_before_under_and_after_the_protection() {
        for bits in [16, 24, 32] {
            let played = Third { from: 30_000, to: 60_000, total: 90_000 };
            let mut frames = vec![[0; 2]; 100];
            frames.extend((0..29_000).map(|n| pattern(n, bits)));
            frames.extend([[0; 2]; 100]);
            frames.extend((61_000..90_000).map(|n| pattern(n, bits)));
            assert_eq!(thirds(&frames, &played, bits), [29_000, 0, 29_000], "{bits}");
            frames.push(pattern(59_999, bits));
            assert_eq!(thirds(&frames, &played, bits)[1], 1);
        }
    }

    /// A recording of the pattern in pieces of 480 frames, after some silence
    fn recording(format: &Format, valid: u16, bits: u32, total: u32) -> Recorded {
        let mut audio = vec![0; 1000 * format.block()];
        for n in 0..total {
            for sample in pattern(n, bits) {
                let from = audio.len();
                audio.resize(from + format.block() / 2, 0);
                put(&mut audio[from..], sample, valid, format);
            }
        }
        let piece = 480 * format.block();
        let arrivals = (0..audio.len().div_ceil(piece)).map(|i| (i * piece, 100_000 * i as u64)).collect();
        Recorded { audio, arrivals, ..Default::default() }
    }

    #[test]
    fn a_recording_is_judged_frame_by_frame() {
        for format in [
            Format { rate: 48_000, container: 32, valid: 24, float: false },
            Format { rate: 48_000, container: 16, valid: 16, float: false },
            Format { rate: 48_000, container: 32, valid: 32, float: true },
        ] {
            let valid = if format.float { 24 } else { format.valid };
            let played = Played { writes: vec![(0, 0), (480, 0)], total: 4000, valid, bits: u32::from(valid) - 2 };
            let good = || recording(&format, valid, played.bits, played.total);
            assert_eq!(examine_recording(&good(), &played, &format, &mut Vec::new()), Ok(()));

            let mut changed = good();
            changed.audio[(1000 + 2000) * format.block() + 1] ^= 0x10;
            assert!(examine_recording(&changed, &played, &format, &mut Vec::new()).is_err());

            let mut lost = good();
            lost.audio.drain(3000 * format.block()..3001 * format.block());
            assert!(examine_recording(&lost, &played, &format, &mut Vec::new()).is_err());

            let mut short = good();
            short.audio.truncate(3000 * format.block());
            assert!(examine_recording(&short, &played, &format, &mut Vec::new()).is_err());

            let mut broken = good();
            broken.breaks = 1;
            assert!(examine_recording(&broken, &played, &format, &mut Vec::new()).is_err());
        }
    }

    #[test]
    fn every_round_is_judged_on_its_own() {
        let format = Format { rate: 48_000, container: 32, valid: 24, float: false };
        let rounds: Vec<_> = (0..3).map(|_| Played { writes: Vec::new(), total: 4000, valid: 24, bits: 24 }).collect();
        let block = format.block();
        let one = recording(&format, 24, 24, 4000);
        let mut all = Recorded { arrivals: one.arrivals.clone(), ..Default::default() };
        for _ in 0..3 {
            all.audio.extend_from_slice(&one.audio);
        }
        all.audio.resize(all.audio.len() + 100 * block, 0);
        assert_eq!(compare_rounds(&all, &rounds, &format, &mut Vec::new()), 3);
        // The second round repeats a packet
        let from = (5000 + 1000 + 960) * block;
        let packet = all.audio[from..from + 480 * block].to_vec();
        all.audio.splice(from..from, packet);
        let mut losses = Vec::new();
        assert_eq!((compare_rounds(&all, &rounds, &format, &mut losses), losses.len()), (2, 1));
        // The third one is missing
        all.audio.truncate((10_000 + 480) * block);
        assert_eq!(compare_rounds(&all, &rounds, &format, &mut Vec::new()), 1);
    }

    #[test]
    fn the_pattern_stays_in_its_headroom() {
        for n in 0..100_000 {
            assert!(pattern(n, 22).iter().all(|v| (-(1 << 21)..1 << 21).contains(v)));
        }
    }
}
