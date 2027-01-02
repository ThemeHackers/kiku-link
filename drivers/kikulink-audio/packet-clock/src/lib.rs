//! The clock of a device that has none: where a stream of the virtual audio
//! device stands at a given performance counter value, and when its next
//! packet ends.
//!
//! Every result is computed from the time the stream started, never from the
//! previous result, so a late timer shifts one notification and not the
//! stream's rate.
//!
//! [`cable`] builds on it: how the audio of one end of a cable reaches the
//! other. [`rights`] decides which audio must not.

#![no_std]
#![forbid(unsafe_code)]

pub mod cable;
pub mod hold;
pub mod pace;
pub mod rights;

/// 100 ns units per second (Windows' relative timer unit)
const HNS_PER_SEC: u128 = 10_000_000;

/// A stream's timeline. Positions are bytes since the stream was created;
/// times are performance counter values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketClock {
    /// Performance counter ticks per second
    frequency: u64,
    /// Bytes per audio frame (all channels)
    block: u32,
    bytes_per_sec: u32,
    packet_bytes: u32,
    /// The position while paused, or where the current run started
    base: u64,
    /// When the current run started; None while paused
    started: Option<u64>,
}

impl PacketClock {
    /// A paused clock at position 0. None if a value is 0, or a packet or a
    /// second is no whole number of audio frames.
    pub const fn new(frequency: u64, sample_rate: u32, block: u32, packet_bytes: u32) -> Option<Self> {
        let Some(bytes_per_sec) = sample_rate.checked_mul(block) else { return None };
        if frequency == 0 || bytes_per_sec == 0 || packet_bytes == 0 || !packet_bytes.is_multiple_of(block) {
            return None;
        }
        Some(Self { frequency, block, bytes_per_sec, packet_bytes, base: 0, started: None })
    }

    pub const fn running(&self) -> bool {
        self.started.is_some()
    }

    /// Starts the clock at `now`; no effect while it runs
    pub fn run(&mut self, now: u64) {
        if self.started.is_none() {
            self.started = Some(now);
        }
    }

    /// Stops the clock at `now`; it continues from there on the next run
    pub fn pause(&mut self, now: u64) {
        self.base = self.position(now);
        self.started = None;
    }

    /// Back to position 0, paused
    pub fn reset(&mut self) {
        self.base = 0;
        self.started = None;
    }

    /// Bytes played at `now`, in whole audio frames
    pub fn position(&self, now: u64) -> u64 {
        let Some(started) = self.started else { return self.base };
        let frames = self.frames_in(now.saturating_sub(started));
        self.base.saturating_add(frames.saturating_mul(u64::from(self.block)))
    }

    /// How often a stream's timer has to look, in 100 ns units: three times
    /// per packet, but every 1 to 3.3 ms ([`hold`])
    pub fn look_every(&self) -> u64 {
        self.third().clamp(10_000, 33_000)
    }

    /// A third of a packet, in 100 ns units
    fn third(&self) -> u64 {
        u64::from(self.packet_bytes) * HNS_PER_SEC as u64 / u64::from(self.bytes_per_sec) / 3
    }

    /// 100 ns units as counter ticks
    fn ticks(&self, hns: u64) -> u64 {
        (u128::from(hns) * u128::from(self.frequency) / HNS_PER_SEC) as u64
    }

    /// Whole frames that `ticks` counter ticks take
    fn frames_in(&self, ticks: u64) -> u64 {
        let frames = u128::from(ticks) * u128::from(self.bytes_per_sec / self.block) / u128::from(self.frequency);
        u64::try_from(frames).unwrap_or(u64::MAX)
    }

    /// Audio frames played at `now`
    pub fn frames(&self, now: u64) -> u64 {
        self.position(now) / u64::from(self.block)
    }

    /// The packet being played at `now`, counted from 0; also the number of
    /// packets that are complete
    pub fn packet(&self, now: u64) -> u64 {
        self.position(now) / u64::from(self.packet_bytes)
    }

    /// When packet `packet` starts to play: the first counter value at which
    /// packet() returns it. None while paused, and for a packet that started
    /// before the current run.
    pub fn packet_start(&self, packet: u64) -> Option<u64> {
        let bytes = packet.checked_mul(u64::from(self.packet_bytes))?.checked_sub(self.base)?;
        let ticks = (u128::from(bytes) * u128::from(self.frequency)).div_ceil(u128::from(self.bytes_per_sec));
        self.started?.checked_add(u64::try_from(ticks).ok()?)
    }

    /// How long from `now` until the packet being played ends, in 100 ns
    /// units rounded up (at least 1). None while paused.
    pub fn until_packet_end(&self, now: u64) -> Option<u64> {
        let left = u128::from(self.packet_start(self.packet(now) + 1)?.checked_sub(now)?);
        let hns = (left * HNS_PER_SEC).div_ceil(u128::from(self.frequency));
        Some(u64::try_from(hns).ok()?.max(1))
    }
}

/// What to answer when Windows says it wrote packet `written`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacketWrite {
    Accepted,
    /// The packet is being played or already was
    Late,
    /// The packet lies further ahead than the buffer reaches
    TooEarly,
}

/// Checks the packet Windows wrote against the one being played. Windows
/// fills the current packet before the stream runs and the next one while it
/// runs. Packet numbers wrap at 32 bits.
pub const fn check_write(written: u32, current: u32, running: bool) -> PacketWrite {
    let expected = current.wrapping_add(running as u32);
    match written.wrapping_sub(expected).cast_signed() {
        0 => PacketWrite::Accepted,
        ..0 => PacketWrite::Late,
        _ => PacketWrite::TooEarly,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREQ: u64 = 10_000_000;
    /// 48 kHz, stereo, 32-bit containers: 384,000 bytes per second
    const BLOCK: u32 = 8;
    /// 10 ms
    const PACKET: u32 = 480 * BLOCK;

    fn clock() -> PacketClock {
        PacketClock::new(FREQ, 48_000, BLOCK, PACKET).unwrap()
    }

    #[test]
    fn refuses_unusable_values() {
        assert_eq!(PacketClock::new(0, 48_000, BLOCK, PACKET), None);
        assert_eq!(PacketClock::new(FREQ, 0, BLOCK, PACKET), None);
        assert_eq!(PacketClock::new(FREQ, 48_000, 0, PACKET), None);
        assert_eq!(PacketClock::new(FREQ, 48_000, BLOCK, 0), None);
        assert_eq!(PacketClock::new(FREQ, 48_000, BLOCK, PACKET + 1), None);
        assert_eq!(PacketClock::new(FREQ, u32::MAX, BLOCK, PACKET), None);
    }

    #[test]
    fn stands_still_until_it_runs() {
        let mut c = clock();
        assert_eq!((c.position(5 * FREQ), c.until_packet_end(5 * FREQ)), (0, None));
        c.run(5 * FREQ);
        assert_eq!(c.position(5 * FREQ), 0);
        assert_eq!(c.frames(6 * FREQ), 48_000);
        assert_eq!(c.packet(6 * FREQ), 100);
    }

    #[test]
    fn a_packet_ends_after_its_length() {
        let mut c = clock();
        c.run(1000);
        assert_eq!(c.until_packet_end(1000), Some(100_000));
        // 3 ms into packet 0
        assert_eq!(c.until_packet_end(31_000), Some(70_000));
        // Exactly at the end, packet 1 plays
        assert_eq!(c.packet(101_000), 1);
        assert_eq!(c.until_packet_end(101_000), Some(100_000));
    }

    #[test]
    fn a_late_timer_does_not_slow_the_stream() {
        let mut c = clock();
        c.run(0);
        // The timer for packet 0 fires 0.7 ms late: packet 1 still ends at 20 ms
        assert_eq!(c.packet(107_000), 1);
        assert_eq!(c.packet_start(1), Some(100_000));
        assert_eq!(c.until_packet_end(107_000), Some(93_000));
        // A stall of several packets skips them
        assert_eq!(c.packet(455_000), 4);
        assert_eq!(c.until_packet_end(455_000), Some(45_000));
    }

    #[test]
    fn a_pause_keeps_the_position() {
        let mut c = clock();
        c.run(0);
        c.pause(250_000);
        assert_eq!((c.frames(9_000_000), c.running()), (1200, false));
        c.run(9_000_000);
        assert_eq!(c.frames(9_000_000), 1200);
        // Packet 2 started before the pause; half of it is left
        assert_eq!((c.packet_start(2), c.packet_start(3)), (None, Some(9_050_000)));
        assert_eq!(c.until_packet_end(9_000_000), Some(50_000));
        c.reset();
        assert_eq!(c.position(20_000_000), 0);
    }

    #[test]
    fn waiting_for_the_end_always_reaches_the_next_packet() {
        // Rates and counter frequencies that divide badly
        for (freq, rate) in [(3_579_545, 44_100), (10_000_000, 88_200), (24_000_000, 96_000), (2_441_406, 44_100)] {
            let mut c = PacketClock::new(freq, rate, BLOCK, 147 * BLOCK).unwrap();
            let mut now = 12_345;
            c.run(now);
            for n in 0..5000 {
                assert_eq!(c.packet(now), n);
                let start = c.packet_start(n).unwrap();
                assert_eq!(c.packet(start), n);
                assert!(n == 0 || c.packet(start - 1) == n - 1);
                let wait = c.until_packet_end(now).unwrap();
                now += (u128::from(wait) * u128::from(freq)).div_ceil(HNS_PER_SEC) as u64;
            }
        }
    }

    #[test]
    fn no_overflow_after_a_year() {
        let mut c = PacketClock::new(FREQ, 192_000, 32, 192 * 32).unwrap();
        c.run(0);
        let year = 365 * 24 * 3600;
        assert_eq!(c.frames(year * FREQ), year * 192_000);
        assert!(c.until_packet_end(year * FREQ).is_some());
    }

    #[test]
    fn packet_writes() {
        // Before the run, Windows fills the packet the stream starts with
        assert_eq!(check_write(0, 0, false), PacketWrite::Accepted);
        assert_eq!(check_write(1, 0, false), PacketWrite::TooEarly);
        assert_eq!(check_write(0, 0, true), PacketWrite::Late);
        assert_eq!(check_write(1, 0, true), PacketWrite::Accepted);
        assert_eq!(check_write(2, 0, true), PacketWrite::TooEarly);
        assert_eq!(check_write(0, u32::MAX, true), PacketWrite::Accepted);
        assert_eq!(check_write(u32::MAX, u32::MAX, true), PacketWrite::Late);
    }
}
