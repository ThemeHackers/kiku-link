//! The inside of a cable: how the audio of a playing stream reaches the
//! recording streams.
//!
//! [`Player`] copies the audio into a [`Ring`] in step with its clock, and
//! every [`Recorder`] copies it out in step with its own. All clocks count
//! the same performance counter at the same nominal rate, so the distance
//! between the two never drifts: it is set once, when a recorder meets a
//! playing stream, and stays.
//!
//! All times here are the cable's own ([`Cable::hold`]): it stands still
//! while the cable waits for a late program.
//!
//! The samples are never resampled. A recorder with another sample rate than
//! the player gets silence. One with other sample sizes gets the same values
//! in its own containers; only a recorder with fewer bits loses the lowest.
//!
//! The speaker's volume works on the way out of the ring, so what is recorded
//! follows it at once. At full volume the samples pass through as they are.
//!
//! A program can also write to the recorders directly ([`Cable::write`]). Its
//! audio then takes the place of the player's.

use audio_driver_proto::volume::{self, Control, Ramp, UNITY};
use audio_driver_proto::{Format, WriteHeader, Written};

use crate::PacketClock;
use crate::hold::Hold;
use crate::rights::Protection;

/// How far a recorder stays behind the player, in frames: the two clocks
/// round to whole frames at different moments, so one can be a frame ahead
const MARGIN: i64 = 1;

/// What to multiply the left and the right channel with ([`UNITY`]: nothing)
type Gains = [u32; volume::CHANNELS];

/// Audio on its way from the player to the recorders. The memory is passed
/// in with every call, because the driver allocates it.
#[derive(Debug, Default)]
pub struct Ring {
    /// The format of the audio; None until something played
    format: Option<Format>,
    /// Frames ever written
    written: u64,
    /// Where the frames of this format start
    valid: u64,
    /// Counts the runs of a playing stream
    run: u64,
    /// Where the current run started
    run_start: u64,
    /// How many frames the ring is ahead of the playing position; below 0
    /// while a writing program is late
    ahead: i64,
    /// The player itself was held up before this frame and passed over audio.
    /// No recorder can miss what came before.
    passed: u64,
}

impl Ring {
    /// A stream starts to play, whose audio comes `ahead` frames early
    fn begin(&mut self, format: Format, ahead: u64) {
        self.ahead = ahead.cast_signed();
        if self.format != Some(format) {
            self.format = Some(format);
            self.valid = self.written;
        }
        self.run += 1;
        self.run_start = self.written;
    }

    /// Another source takes over: what came before frame `from` is of no use
    /// any more
    fn begin_anew(&mut self, from: u64) {
        self.run += 1;
        (self.valid, self.run_start) = (from, from);
    }

    fn capacity(memory: &[u8], block: usize) -> u64 {
        (memory.len() / block) as u64
    }

    /// Appends `frames` frames; `fill` gets the place of each part and how
    /// many bytes came before it
    fn append(&mut self, memory: &mut [u8], frames: u64, mut fill: impl FnMut(u64, &mut [u8])) {
        let Some(block) = self.format.map(|f| f.block()) else { return };
        let capacity = Self::capacity(memory, block);
        if capacity == 0 {
            return;
        }
        // Of more than the ring holds, only the end would be left
        let mut done = frames.saturating_sub(capacity);
        while done < frames {
            let at = (self.written + done) % capacity;
            let part = (capacity - at).min(frames - done);
            let place = &mut memory[at as usize * block..][..part as usize * block];
            fill(done * block as u64, place);
            done += part;
        }
        self.written += frames;
    }

    /// Frame `frame` in the format `to`, as loud as `gains` say; None if it is
    /// not there (any more)
    fn frame(&self, memory: &[u8], frame: u64, to: &Format, gains: Gains, out: &mut [u8]) -> Option<()> {
        let from = self.format?;
        let capacity = Self::capacity(memory, from.block());
        if frame < self.valid || frame >= self.written || self.written - frame > capacity {
            return None;
        }
        let source = &memory[(frame % capacity) as usize * from.block()..][..from.block()];
        convert(source, &from, out, to, gains);
        Some(())
    }
}

/// One frame from one sample size to another. The valid bits are at the top
/// of a container, so a wider one takes the value unchanged.
fn convert(from: &[u8], source: &Format, out: &mut [u8], target: &Format, gains: Gains) {
    let (wide, narrow) = (usize::from(source.container_bits / 8), usize::from(target.container_bits / 8));
    let unused = 32 - u32::from(target.valid_bits.clamp(1, 32));
    for (i, (sample, place)) in from.chunks_exact(wide).zip(out.chunks_exact_mut(narrow)).enumerate() {
        let mut bytes = [0; 4];
        bytes[4 - wide..].copy_from_slice(sample);
        let value = match gains[i % gains.len()] {
            UNITY => i32::from_le_bytes(bytes) >> unused << unused,
            gain => scale(i32::from_le_bytes(bytes), gain, unused),
        };
        place.copy_from_slice(&value.to_le_bytes()[4 - narrow..]);
    }
}

/// `sample` times `gain`, rounded to a value whose `unused` lowest bits are 0
fn scale(sample: i32, gain: u32, unused: u32) -> i32 {
    // UNITY is 2^31
    let shift = 31 + unused;
    let value = (i64::from(sample) * i64::from(gain) + (1 << (shift - 1))) >> shift << unused;
    // Rounding up can leave the range by one step
    value.min(i64::from(i32::MAX >> unused << unused)) as i32
}

/// How a playing stream's buffer is laid out
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buffer {
    /// Two packets in turn; Windows announces each one it wrote
    Announced,
    /// One packet, written all the time, without a word to the driver. It is
    /// read this many counter ticks ahead of the playing position, because
    /// the app may write over everything behind that position.
    Looped { lead: u64 },
}

/// The stream that plays to the cable
#[derive(Debug)]
pub struct Player {
    /// Tells the streams apart
    number: u32,
    clock: PacketClock,
    format: Format,
    buffer: Buffer,
    /// Up to where Windows has written, in bytes ([`Buffer::Announced`])
    written: u64,
    /// Up to where the audio is in the ring, in bytes
    copied: u64,
    /// The recorders get silence in place of copy-protected audio
    protection: Protection,
    /// Windows announced the last packet: what follows is no gap
    ended: bool,
}

impl Player {
    /// [`Ring::ahead`]
    fn ahead(&self) -> u64 {
        match self.buffer {
            Buffer::Announced => 0,
            Buffer::Looped { lead } => self.clock.frames_in(lead),
        }
    }

    /// The stream `number` starts to run at `now`. `copied`: where an earlier
    /// run ended ([`Cable::stop`]), 0 for a new stream.
    pub fn new(
        number: u32,
        clock: PacketClock,
        format: Format,
        buffer: Buffer,
        protection: Protection,
        copied: u64,
        now: u64,
    ) -> Self {
        let copied = copied.max(clock.position(now));
        Self { number, clock, format, buffer, written: 0, copied, protection, ended: false }
    }
}

/// The shortest lead of a writing program, in frames per second of its rate:
/// 5 ms
const LEAST_TARGET: u32 = 200;

/// A program that writes to the recorders
#[derive(Debug)]
struct Writer {
    format: Format,
    clock: PacketClock,
    /// The ring's frame for the clock's frame 0
    distance: i64,
    /// How many frames are to wait in the ring when a write comes
    target: u64,
    restarts: u32,
    skipped: u64,
}

impl Writer {
    /// The ring's frame that is recorded at `now`
    fn playing(&self, now: u64) -> i64 {
        self.clock.frames(now).cast_signed() + self.distance
    }

    fn plays(&mut self, frame: i64, now: u64) {
        self.distance = frame - self.clock.frames(now).cast_signed();
    }
}

/// What connects the two ends of one cable. Every cable has its own.
#[derive(Debug, Default)]
pub struct Cable {
    /// The time both ends count
    pub hold: Hold,
    /// What Windows set the speaker's volume and mute to
    pub volume: Control,
    ring: Ring,
    player: Option<Player>,
    writer: Option<Writer>,
    /// Recording streams that run
    recorders: u32,
    recording: Option<Format>,
    /// Frames that were due before Windows had written them
    pub missed: u64,
    /// Frames that left the ring before a recorder came for them
    pub lost: u64,
}

impl Cable {
    /// The format of the stream that plays
    pub fn playing(&self) -> Option<Format> {
        self.player.as_ref().map(|p| p.format)
    }

    /// Whether what plays is copy-protected now
    pub fn protected(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.protection.on())
    }

    /// The format of the recorder that started last; None if none runs
    pub fn recording(&self) -> Option<Format> {
        self.recording
    }

    /// Whether a recorder with this rate can get what plays now. A program
    /// that writes is told the rate and changes to it.
    pub fn fits(&self, sample_rate: u32) -> bool {
        self.writer.is_some() || self.playing().is_none_or(|f| f.sample_rate == sample_rate)
    }

    /// The format of the program that writes
    pub fn writing(&self) -> Option<Format> {
        self.writer.as_ref().map(|w| w.format)
    }

    /// How far the program that writes is ahead at `now`, and what happened to
    /// it so far. Only [`Self::write`] tells what the cable catches up with.
    pub fn written(&self, now: u64) -> Written {
        let recording = self.recording.map_or(0, |f| f.sample_rate);
        self.writer.as_ref().map_or(Written { recording, ..Written::default() }, |w| Written {
            fill: saturating(self.ring.written.cast_signed() - w.playing(now)),
            recording,
            restarts: w.restarts,
            skipped: w.skipped,
            catching_up: 0,
        })
    }

    /// A program writes `audio` to the recorders at `now`; `frequency`: of the
    /// performance counter. From the first write to [`Self::end_writer`], the
    /// recorders get nothing of what plays.
    ///
    /// The time decides which frame is recorded, never the write. A program
    /// that is late, or far too early, is put back to its target.
    pub fn write(
        &mut self,
        now: u64,
        frequency: u64,
        memory: &mut [u8],
        header: &WriteHeader,
        audio: &[u8],
    ) -> Written {
        let format = header.format;
        let block = format.block();
        let known = self.writer.take_if(|w| w.format == format);
        let started = known.is_none();
        let Some(mut writer) = known.or_else(|| {
            let mut clock = PacketClock::new(frequency, format.sample_rate, block as u32, block as u32)?;
            clock.run(now);
            let (restarts, skipped) = self.writer.as_ref().map_or((0, 0), |w| (w.restarts, w.skipped));
            Some(Writer { format, clock, distance: 0, target: 0, restarts, skipped })
        }) else {
            return self.written(now);
        };
        let wanted = u64::from(header.target_us) * u64::from(format.sample_rate) / 1_000_000;
        // A quarter, so that the ring also holds a target too much and the
        // longest write
        let quarter = Ring::capacity(memory, block) / 4;
        writer.target = wanted.max(u64::from(format.sample_rate / LEAST_TARGET)).min(quarter);
        let target = writer.target.cast_signed();
        let end = self.ring.written.cast_signed();
        // How long the ring's audio lasts
        let ring = writer.clock.ticks(quarter * 4 * 10_000_000 / u64::from(format.sample_rate));
        if started {
            self.ring.format = Some(format);
            writer.plays(end - target, now);
            self.ring.begin_anew(self.ring.written);
            self.hold.writer_starts(ring);
        }
        let fill = end - writer.playing(now);
        // This much goes away by itself
        let mut catching_up = writer.clock.frames_in(self.hold.behind()).cast_signed();
        if fill < 0 {
            catching_up = 0;
            self.hold.writer_starts(ring);
            writer.restarts = writer.restarts.saturating_add(1);
            writer.plays(end - target, now);
            self.ring.begin_anew(self.ring.written);
        } else if fill - catching_up > target * 5 / 2 || fill > 3 * quarter.cast_signed() {
            self.hold.writer_starts(ring);
            catching_up = fill - target;
            // Not to audio from before this program, which has written nothing
            // for the time before its first frame
            let first = |frame: i64| frame.max(0).cast_unsigned().max(self.ring.valid);
            let from = first(end - target);
            writer.skipped += from - first(writer.playing(now)).min(from);
            writer.plays(end - target, now);
            self.ring.begin_anew(from);
        }
        self.ring.append(memory, (audio.len() / block) as u64, |before, out| {
            out.copy_from_slice(&audio[before as usize..][..out.len()]);
        });
        self.writer = Some(writer);
        Written { fill: saturating(fill), catching_up: saturating(catching_up).cast_unsigned(), ..self.written(now) }
    }

    /// The program that writes is gone; the recorders get what plays again.
    pub fn end_writer(&mut self) {
        if self.writer.take().is_some() {
            self.hold.writer_stops();
            self.ring.ahead = 0;
            if let Some(player) = &self.player {
                self.ring.begin(player.format, player.ahead());
            }
            self.ring.begin_anew(self.ring.written);
        }
    }

    /// How loud the recorders get what they get. The volume is the speaker's.
    fn levels(&self) -> [i32; volume::CHANNELS] {
        if self.writer.is_some() { [volume::MAX_LEVEL; volume::CHANNELS] } else { self.volume.levels() }
    }

    /// A stream plays from now on. Windows runs one at a time; if two run
    /// all the same, the recorders hear the newer one.
    pub fn start(&mut self, player: Player) {
        if self.writer.is_none() {
            self.ring.begin(player.format, player.ahead());
        }
        self.hold.player_starts(player.clock);
        self.player = Some(player);
    }

    /// Up to where Windows has written, in bytes, whether that was the last
    /// packet, and which audio is copy-protected
    pub fn announce(&mut self, number: u32, written: u64, ended: bool, protection: Protection) {
        if let Some(player) = self.player.as_mut().filter(|p| p.number == number) {
            player.written = player.written.max(written);
            player.ended = ended;
            player.protection = protection;
            if player.buffer == Buffer::Announced {
                self.hold.wrote(player.written, ended);
            }
        }
    }

    /// The stream stops at `now`, or its buffer goes. Returns up to where its
    /// audio was copied; None if it is not the one that plays.
    pub fn stop(
        &mut self,
        number: u32,
        now: u64,
        memory: &mut [u8],
        source: impl FnMut(usize, usize, &mut [u8]),
    ) -> Option<u64> {
        if self.player.as_ref()?.number != number {
            return None;
        }
        self.advance(now, memory, source);
        self.hold.player_stops();
        self.player.take().map(|p| p.copied)
    }

    /// Copies what has been played by `now`. `source` reads a packet: which
    /// one, from which byte, into what. The player's timer calls this before
    /// it reports a packet complete, as Windows then writes over the packet.
    pub fn advance(&mut self, now: u64, memory: &mut [u8], mut source: impl FnMut(usize, usize, &mut [u8])) {
        if let Some(writer) = &self.writer {
            self.ring.ahead = self.ring.written.cast_signed() - writer.playing(now);
        }
        let Some(player) = &mut self.player else { return };
        let block = player.format.block() as u64;
        let packet = u64::from(player.clock.packet_bytes);
        let lead = match player.buffer {
            Buffer::Announced => 0,
            Buffer::Looped { lead } => lead,
        };
        let end = player.clock.position(now.saturating_add(lead));
        if self.recorders == 0 || self.writer.is_some() {
            player.copied = player.copied.max(end);
            return;
        }
        // After a long stall (the PC slept, say) only what the ring holds:
        // the driver calls this under a spin lock
        let most = Ring::capacity(memory, player.format.block()) * block;
        let skipped = end.saturating_sub(player.copied).saturating_sub(most);
        if skipped > 0 {
            self.ring.written += skipped / block;
            self.ring.passed = self.ring.written;
        }
        player.copied += skipped;
        while player.copied < end {
            let at = player.copied;
            let offset = at % packet;
            let (silent, mut bytes) = player.protection.part(at, (end - at).min(packet - offset));
            let there = match player.buffer {
                Buffer::Announced => player.written.saturating_sub(at),
                Buffer::Looped { .. } => u64::MAX,
            };
            if there == 0 || silent {
                if there == 0 && !player.ended {
                    self.missed += bytes / block;
                }
                self.ring.append(memory, bytes / block, |_, out| out.fill(0));
            } else {
                // The last packet can end in the middle of the buffer
                bytes = bytes.min((there / block * block).max(block));
                let slot = match player.buffer {
                    Buffer::Announced => (at / packet % 2) as usize,
                    Buffer::Looped { .. } => 0,
                };
                self.ring.append(memory, bytes / block, |before, out| source(slot, (offset + before) as usize, out));
            }
            player.copied += bytes;
        }
    }

    fn recorder_starts(&mut self, format: Format) {
        if self.recorders == 0 && self.writer.is_none() {
            // Nothing was copied while nobody recorded: what is in the ring
            // is older
            if let Some(player) = &self.player {
                self.ring.begin(player.format, player.ahead());
            } else {
                self.ring.run_start = self.ring.written;
                self.ring.valid = self.ring.written;
            }
        }
        self.recorders += 1;
        self.recording = Some(format);
    }

    fn recorder_stops(&mut self) {
        self.recorders = self.recorders.saturating_sub(1);
        if self.recorders == 0 {
            self.recording = None;
        }
    }
}

fn saturating(frames: i64) -> i32 {
    frames.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// A recording stream: its clock, and what it has got from the cable
#[derive(Debug)]
pub struct Recorder {
    clock: PacketClock,
    format: Format,
    /// Packets in the buffer: 2, or 1 for a client that brings its own timer
    packets: u64,
    /// Up to where the buffer is filled, in bytes
    filled: u64,
    /// Packets reported complete
    completed: u64,
    /// The ring's frame for this stream's frame 0
    distance: i64,
    /// The player's run `distance` belongs to
    run: Option<u64>,
    /// Frames of the ring before this one are not for this recorder, or it
    /// has them already
    from: u64,
    /// The volume of the next frame
    ramp: Ramp,
}

impl Recorder {
    /// A stopped recorder. None if the clock's packets do not consist of
    /// whole frames of the format.
    pub fn new(clock: PacketClock, format: Format, packets: u32) -> Option<Self> {
        let sound = clock.block as usize == format.block() && matches!(packets, 1 | 2);
        sound.then_some(Self {
            clock,
            format,
            packets: u64::from(packets),
            filled: 0,
            completed: 0,
            distance: 0,
            run: None,
            from: 0,
            ramp: Ramp::new(format.sample_rate, [volume::MAX_LEVEL; volume::CHANNELS]),
        })
    }

    pub fn clock(&self) -> &PacketClock {
        &self.clock
    }

    pub fn start(&mut self, now: u64, cable: &mut Cable) {
        if !self.clock.running() {
            self.clock.run(now);
            self.run = None;
            self.ramp = Ramp::new(self.format.sample_rate, cable.levels());
            cable.recorder_starts(self.format);
            cable.hold.recorder_starts(self.clock, self.completed);
        }
    }

    pub fn stop(&mut self, now: u64, cable: &mut Cable) {
        if self.clock.running() {
            cable.hold.recorder_stops(&self.clock);
            self.clock.pause(now);
            cable.recorder_stops();
        }
    }

    /// Back to position 0; only while stopped
    pub fn reset(&mut self) {
        self.clock.reset();
        (self.filled, self.completed, self.run) = (0, 0, None);
    }

    /// Fills the buffer up to `now`; the caller has brought the cable there
    /// first ([`Cable::advance`]). `put` writes a packet: which one, from
    /// which byte, what.
    pub fn fill(&mut self, now: u64, cable: &mut Cable, memory: &[u8], mut put: impl FnMut(usize, usize, &[u8])) {
        let block = self.format.block() as u64;
        let packet = u64::from(self.clock.packet_bytes);
        let end = self.clock.position(now);
        let fits = cable.ring.format.is_some_and(|f| f.sample_rate == self.format.sample_rate);
        // After a long stall only the newest part still fits
        let newest = end.saturating_sub(self.packets * packet);
        if newest > self.filled {
            if fits && self.run == Some(cable.ring.run) {
                cable.lost += self.audible(self.filled / block, newest / block, &cable.ring);
            }
            self.filled = newest;
        }
        if self.filled >= end {
            return;
        }
        if fits {
            self.meet(end / block, &cable.ring);
        } else {
            self.run = None;
        }
        let volume = cable.levels().map(volume::gain);
        let mut chunk = [0; 512];
        while self.filled < end {
            let offset = self.filled % packet;
            let bytes = (end - self.filled).min(packet - offset).min(chunk.len() as u64 / block * block);
            let part = &mut chunk[..bytes as usize];
            part.fill(0);
            if fits {
                let first = (self.filled / block).cast_signed() + self.distance;
                for (frame, out) in (first..).zip(part.chunks_exact_mut(block as usize)) {
                    let gains = self.ramp.next(volume);
                    let Some(frame) = u64::try_from(frame).ok().filter(|&f| f >= self.from) else { continue };
                    let there = cable.ring.frame(memory, frame, &self.format, gains, out).is_some();
                    if !there && frame < cable.ring.written && frame >= cable.ring.valid {
                        cable.lost += 1;
                    }
                }
            }
            put((self.filled / packet % self.packets) as usize, offset as usize, part);
            self.filled += bytes;
        }
    }

    /// How many of this stream's frames from `first` to `end` were audio for
    /// this recorder
    fn audible(&self, first: u64, end: u64, ring: &Ring) -> u64 {
        let there = |frame: u64| {
            let frame = u64::try_from(frame.cast_signed() + self.distance).unwrap_or(0);
            frame.clamp(self.from.max(ring.valid).max(ring.passed).min(ring.written), ring.written)
        };
        there(end) - there(first)
    }

    /// Sets the distance to the player when it began to run since the last
    /// time. Frame `now` of this stream then gets what plays now.
    fn meet(&mut self, now: u64, ring: &Ring) {
        if self.run == Some(ring.run) {
            return;
        }
        let filled = (self.filled / self.format.block() as u64).cast_signed();
        // Not the newest audio of a looped buffer: its first frames, read
        // before their time, would be lost
        let playing = ring.written.cast_signed() - ring.ahead - MARGIN - now.cast_signed();
        let next = filled + self.distance;
        // A short pause of the player: the last frames before it are still to
        // come, and none may get lost
        let rest = self.run.is_some() && next >= ring.valid.cast_signed() && next < ring.run_start.cast_signed();
        (self.distance, self.from) =
            if rest { (playing.min(next - filled), next.cast_unsigned()) } else { (playing, ring.run_start) };
        self.run = Some(ring.run);
    }

    /// The packet that ended by `now` and was not reported yet, and when it
    /// ended. After a stall this is the newest one. Call [`Self::fill`] with
    /// the same `now` first.
    pub fn complete(&mut self, now: u64, cable: &mut Cable) -> Option<(u64, u64)> {
        let current = self.clock.packet(now);
        if !self.clock.running() || current <= self.completed {
            return None;
        }
        self.completed = current;
        cable.hold.reported(&self.clock, current);
        Some((current - 1, self.clock.packet_start(current).unwrap_or(now)))
    }

    /// The newest complete packet and when its first frame was recorded; None
    /// before the first one ended
    pub fn last_packet(&self, now: u64) -> Option<(u64, u64)> {
        let last = self.completed.checked_sub(1)?;
        // A packet that began before a pause has no start on this run's
        // clock; its end is the closest there is
        let start = self.clock.packet_start(last).or_else(|| self.clock.packet_start(last + 1));
        Some((last, start.unwrap_or(now)))
    }
}

#[cfg(test)]
mod tests;
