//! The time a cable counts: the performance counter without the moments in
//! which the cable waited.
//!
//! A sound card's clock runs on whatever happens, so audio is lost whenever
//! the PC or a program is held up. A cable has no such clock, and its time
//! can stand still:
//!
//! - **The PC was held up.** The streams' timers look at the time several
//!   times per packet. If a look comes too late, the programs were probably
//!   held up as well, so the time goes on as if the look had come in time.
//!   It also does not pass the end of a recorded packet before the driver
//!   has reported it. The recording program then always has most of a packet
//!   to read the last one. Windows does not tell the driver when it has, so
//!   this is all the cable can do for it.
//! - **The playing program is late.** If the next packet is not written, the
//!   time stops before it until it is, or for [`PATIENCE`] at most.
//!
//! Both ends count the same time, so their distance does not change, and the
//! cable's delay does not grow.

use crate::PacketClock;

/// How long the cable waits for a program, in ms. Times in which the whole
/// PC stood still do not count.
const PATIENCE: u64 = 100;
/// How many packets in a row a program that was given up has to write before
/// the cable waits for it again
const TRUST: u32 = 100;

/// How late a look may be, in 100 ns units: high-resolution timers come up to
/// a millisecond late on a PC without trouble. Never more than a third of a
/// packet, so that the programs keep another third.
const SLACK: u64 = 10_000;

fn slack(clock: &PacketClock) -> u64 {
    clock.ticks(SLACK.min(clock.third()))
}

/// The stream that plays
#[derive(Debug)]
struct Playing {
    clock: PacketClock,
    /// Up to where the audio is there, in bytes. The time stops before the
    /// packet that starts here. None: it does not stop.
    until: Option<u64>,
    /// How many packets the program has written since it was given up
    trust: u32,
}

impl Playing {
    fn limit(&self) -> Option<u64> {
        let packet = self.until.filter(|_| self.trust >= TRUST)? / u64::from(self.clock.packet_bytes);
        self.clock.packet_start(packet).map(|start| start.saturating_sub(1))
    }
}

/// The time of one cable
#[derive(Debug, Default)]
pub struct Hold {
    /// How long the time has stood still, in counter ticks
    held: u64,
    /// Since when the cable has been waiting for a program
    waiting: Option<u64>,
    /// When the time was last asked for, and the answer
    seen: u64,
    last: u64,
    playing: Option<Playing>,
    recording: Option<PacketClock>,
    /// How many packets the recording program was told of
    reported: u64,
}

impl Hold {
    /// The cable's time at the counter value `counter`. It never goes back
    /// if `counter` does not.
    pub fn time(&mut self, counter: u64) -> u64 {
        let clocks = [self.playing.as_ref().map(|p| p.clock), self.recording];
        // The longest step of the time between two looks
        let step = clocks.iter().flatten().map(|c| c.ticks(c.look_every()) + slack(c)).min();
        let quiet = counter.saturating_sub(self.seen);
        self.seen = counter;
        if let Some(step) = step
            && counter.saturating_sub(self.held) > self.last + step
        {
            self.held = counter.saturating_sub(self.last + step);
            // The late program had no time to come either. The step still
            // counts, so that the wait ends even if every look is late.
            self.waiting = self.waiting.map(|since| since + quiet.saturating_sub(step));
        }
        let unreported = self.recording.as_ref().and_then(|c| Some(c.packet_start(self.reported + 1)? + slack(c)));
        if let Some(limit) = unreported.filter(|limit| counter.saturating_sub(self.held) > *limit) {
            self.held = counter.saturating_sub(limit);
        }
        self.last = self.stop_for_the_player(counter);
        self.last
    }

    fn stop_for_the_player(&mut self, counter: u64) -> u64 {
        let time = counter.saturating_sub(self.held);
        let Some((playing, limit)) = self.playing.as_mut().and_then(|p| p.limit().map(|limit| (p, limit))) else {
            self.waiting = None;
            return time;
        };
        if time <= limit {
            self.waiting = None;
            return time;
        }
        self.held = counter.saturating_sub(limit);
        let since = *self.waiting.get_or_insert(counter);
        if counter.saturating_sub(since) >= playing.clock.ticks(PATIENCE * 10_000) {
            // Goes on without it
            self.waiting = None;
            playing.trust = 0;
        }
        limit
    }

    /// Whether the cable waited for a program when the time was last asked
    /// for
    pub fn waits(&self) -> bool {
        self.waiting.is_some()
    }

    /// How long the time has stood still, in counter ticks
    pub fn held(&self) -> u64 {
        self.held
    }

    /// A stream plays, whose clock runs in this time. Ask for the time before
    /// a stream starts.
    pub(crate) fn player_starts(&mut self, clock: PacketClock) {
        self.playing = Some(Playing { clock, until: None, trust: TRUST });
    }

    pub(crate) fn player_stops(&mut self) {
        self.playing = None;
    }

    /// The program has written up to byte `written`; `ended`: that was all
    pub(crate) fn wrote(&mut self, written: u64, ended: bool) {
        if let Some(playing) = &mut self.playing {
            playing.trust = playing.trust.saturating_add(1);
            playing.until = (!ended).then_some(written);
        }
    }

    /// A stream records, whose program was told of `reported` packets. With
    /// several streams, the cable keeps to the last one.
    pub(crate) fn recorder_starts(&mut self, clock: PacketClock, reported: u64) {
        (self.recording, self.reported) = (Some(clock), reported);
    }

    /// The stream with this clock has reported this many packets.
    pub(crate) fn reported(&mut self, clock: &PacketClock, packets: u64) {
        if self.recording.as_ref() == Some(clock) {
            self.reported = packets;
        }
    }

    /// The stream with this clock stops.
    pub(crate) fn recorder_stops(&mut self, clock: &PacketClock) {
        self.recording = self.recording.filter(|c| c != clock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREQ: u64 = 10_000_000;
    const MS: u64 = FREQ / 1000;
    /// 10 ms at 48 kHz
    const PACKET: u64 = 480 * 8;

    fn running() -> PacketClock {
        let mut clock = PacketClock::new(FREQ, 48_000, 8, PACKET as u32).unwrap();
        clock.run(0);
        clock
    }

    /// Asks for the time every ms; returns the last answer
    fn ask(hold: &mut Hold, from: u64, to: u64) -> u64 {
        (from..=to).map(|ms| hold.time(ms * MS)).last().unwrap()
    }

    #[test]
    fn time_is_the_counter_while_everybody_is_in_time() {
        let mut hold = Hold::default();
        assert_eq!(hold.time(5), 5);
        hold.player_starts(running());
        hold.recorder_starts(running(), 0);
        hold.wrote(PACKET, false);
        for n in 0..1000 {
            hold.reported(&running(), n);
            // Written late, but within the packet
            assert_eq!(ask(&mut hold, n * 10, n * 10 + 9), (n * 10 + 9) * MS);
            hold.wrote((n + 2) * PACKET, false);
        }
        assert_eq!((hold.held(), hold.waits()), (0, false));
    }

    #[test]
    fn a_late_program_stops_the_time() {
        let mut hold = Hold::default();
        hold.player_starts(running());
        hold.wrote(PACKET, false);
        // Packet 1 is missing: the time stays in packet 0
        assert_eq!(ask(&mut hold, 1, 25), 10 * MS - 1);
        assert!(hold.waits());
        hold.wrote(2 * PACKET, false);
        assert_eq!(hold.time(26 * MS), 11 * MS - 1);
        assert_eq!((hold.waits(), hold.held()), (false, 15 * MS + 1));
    }

    #[test]
    fn a_stall_of_any_length_costs_one_step() {
        for night in [30 * MS, 8 * 3600 * FREQ] {
            let mut hold = Hold::default();
            hold.recorder_starts(running(), 0);
            assert_eq!(hold.time(3 * MS), 3 * MS);
            // As if the look had come 1 ms late
            let step = 43_000;
            assert_eq!(hold.time(night), 3 * MS + step);
            assert_eq!(hold.time(night + MS), 4 * MS + step);
            assert_eq!(hold.held(), night - 3 * MS - step);
        }
        // Without a stream there is nobody to wait for
        let mut hold = Hold::default();
        hold.time(3 * MS);
        assert_eq!(hold.time(FREQ), FREQ);
    }

    #[test]
    fn a_program_that_hangs_stops_the_time_once() {
        let mut hold = Hold::default();
        hold.player_starts(running());
        hold.wrote(PACKET, false);
        assert_eq!(ask(&mut hold, 1, 1000), 900 * MS - 1);
        let held = hold.held();
        assert!((100 * MS..=102 * MS).contains(&held), "{held}");
        // It comes back, but late every time: nobody waits for it now
        for ms in 1001..1500 {
            hold.time(ms * MS);
            if ms % 50 == 0 {
                hold.wrote(PACKET, false);
            }
        }
        assert_eq!(hold.held(), held);
        // Until it has been in time for a while
        (0..100).for_each(|_| hold.wrote(PACKET, false));
        hold.time(1500 * MS);
        assert!(hold.waits());
    }

    #[test]
    fn a_stall_does_not_use_up_the_patience() {
        let mut hold = Hold::default();
        hold.player_starts(running());
        hold.wrote(PACKET, false);
        ask(&mut hold, 1, 20);
        assert_eq!(hold.time(500 * MS), 10 * MS - 1);
        assert_eq!(ask(&mut hold, 501, 580), 10 * MS - 1);
        assert!(hold.waits());
    }

    /// With 3 ms packets, a step is 2 ms: a timer set to 1 ms that is a
    /// little more than 1 ms late every time comes after it
    #[test]
    fn looks_that_are_always_late_still_end_the_wait() {
        let mut short = PacketClock::new(FREQ, 48_000, 8, 144 * 8).unwrap();
        short.run(0);
        let mut hold = Hold::default();
        hold.player_starts(short);
        hold.wrote(144 * 8, false);
        let last = (1..=100).map(|n| hold.time(n * 21_000)).last().unwrap();
        assert!(last > 3 * MS && !hold.waits(), "{last}");
    }

    #[test]
    fn the_last_packet_is_followed_by_silence() {
        let mut hold = Hold::default();
        hold.player_starts(running());
        hold.wrote(PACKET, true);
        assert_eq!(ask(&mut hold, 1, 50), 50 * MS);
        hold.player_stops();
        assert_eq!(hold.time(60 * MS), 60 * MS);
    }

    #[test]
    fn short_packets_get_short_steps() {
        let mut short = PacketClock::new(FREQ, 48_000, 8, 144 * 8).unwrap();
        short.run(0);
        let mut hold = Hold::default();
        hold.recorder_starts(short, 0);
        assert_eq!(hold.time(50 * MS), 2 * MS);
        hold.recorder_stops(&running());
        assert_eq!(hold.time(100 * MS), 4 * MS);
        hold.recorder_stops(&short);
        assert_eq!(hold.time(200 * MS), 104 * MS);
    }

    #[test]
    fn no_packet_ends_before_the_last_one_was_reported() {
        let mut hold = Hold::default();
        hold.recorder_starts(running(), 0);
        // The other stream's timer looks, but not the recorder's
        assert_eq!(ask(&mut hold, 1, 30), 11 * MS);
        hold.reported(&running(), 1);
        assert_eq!(ask(&mut hold, 31, 35), 16 * MS);
    }
}
