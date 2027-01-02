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
//!
//! A program that writes to the recording end ([`crate::cable::Cable::write`])
//! has a clock that cannot wait, so the cable does not wait for the playing
//! program meanwhile: nobody hears it anyway. When the PC was held up, the
//! time stands still as above, and then runs a little faster ([`HURRY`]) until
//! it has caught up. The delay would grow with every wait otherwise.
//!
//! The reading program can make the time run faster or slower ([`crate::pace`]).
//! Everything here then counts ticks of that rate.

use crate::PacketClock;
use crate::pace::Pace;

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

/// How much faster the time runs while it catches up: one part in this many
const HURRY: u64 = 16;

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

/// The program that writes to the recording end
#[derive(Debug)]
struct Writing {
    /// What [`Hold::held`] was when it began. The time catches up to this.
    floor: u64,
    /// How much the time catches up with at most, in ticks. What stood still
    /// before that is given up: no audio waits for so long.
    most: u64,
}

/// The time of one cable
#[derive(Debug, Default)]
pub struct Hold {
    pace: Pace,
    /// How long the time has stood still, in counter ticks
    held: u64,
    /// Since when the cable has been waiting for a program
    waiting: Option<u64>,
    /// When the time was last asked for, and the answer
    seen: u64,
    last: u64,
    playing: Option<Playing>,
    /// A program writes to the recording end.
    writing: Option<Writing>,
    recording: Option<PacketClock>,
    /// How many packets the recording program was told of
    reported: u64,
}

impl Hold {
    /// The cable's time at the counter value `counter`. It never goes back
    /// if `counter` does not.
    pub fn time(&mut self, counter: u64) -> u64 {
        let counter = self.pace.time(counter);
        let clocks = [self.playing.as_ref().map(|p| p.clock), self.recording];
        // The longest step of the time between two looks
        let step = clocks.iter().flatten().map(|c| c.ticks(c.look_every()) + slack(c)).min();
        let quiet = counter.saturating_sub(self.seen);
        self.seen = counter;
        // Nobody has to catch up with a time in which nobody looked
        self.held -= self.behind().min(quiet.min(step.unwrap_or(quiet)) / HURRY);
        if let Some(step) = step
            && counter.saturating_sub(self.held) > self.last + step
        {
            self.held = counter.saturating_sub(self.last + step);
            // The late program had no time to come either. The step still
            // counts, so that the wait ends even if every look is late.
            self.waiting = self.waiting.map(|since| since + quiet.saturating_sub(step));
        }
        let unreported = self.recording.as_ref().and_then(|c| Some(c.packet_start(self.reported + 1)? + slack(c)));
        // With several recordings, it may be past the last one's packet already
        let unreported = unreported.map(|limit| limit.max(self.last));
        if let Some(limit) = unreported.filter(|limit| counter.saturating_sub(self.held) > *limit) {
            self.held = counter.saturating_sub(limit);
        }
        self.last = self.stop_for_the_player(counter);
        if let Some(writing) = &mut self.writing {
            writing.floor = writing.floor.max(self.held.saturating_sub(writing.most));
        }
        self.last
    }

    fn stop_for_the_player(&mut self, counter: u64) -> u64 {
        let time = counter.saturating_sub(self.held);
        let heard = self.playing.as_mut().filter(|_| self.writing.is_none());
        let Some((playing, limit)) = heard.and_then(|p| p.limit().map(|limit| (p, limit))) else {
            self.waiting = None;
            return time;
        };
        // The time may be past the player's audio already: nobody waited for
        // it while a program wrote. It stops where it is then.
        let limit = limit.max(self.last);
        // Two looks at the same moment must not end a wait and begin another
        if time < limit || (time == limit && self.waiting.is_none()) {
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

    /// The performance counter at a time of the cable that is not long ago
    pub fn counter(&self, time: u64) -> u64 {
        self.pace.counter(time.saturating_add(self.held))
    }

    /// The time runs this much faster than the performance counter from the
    /// counter value `counter` on, in parts per billion.
    pub fn set_rate(&mut self, counter: u64, ppb: i32) {
        self.pace.set(counter, ppb);
    }

    pub fn pace(&self) -> &Pace {
        &self.pace
    }

    /// Whether the cable waited for a program when the time was last asked
    /// for
    pub fn waits(&self) -> bool {
        self.waiting.is_some()
    }

    /// How much of the time in which the cable stood still it still has to
    /// catch up with
    pub(crate) fn behind(&self) -> u64 {
        self.writing.as_ref().map_or(0, |w| self.held.saturating_sub(w.floor))
    }

    /// How long a span of the time takes on the PC's clock now
    pub fn real(&self, span: u64) -> u64 {
        let real = self.pace.real(span);
        if self.behind() > 0 { real - real / (HURRY + 1) } else { real }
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

    /// A program that writes to the recording end begins now, or begins anew.
    /// The time catches up with `most` ticks at most.
    pub(crate) fn writer_starts(&mut self, most: u64) {
        self.writing = Some(Writing { floor: self.held, most });
    }

    pub(crate) fn writer_stops(&mut self) {
        self.writing = None;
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
            // Another stream with an equal clock may be further
            self.reported = self.reported.max(packets);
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

    /// The timers of the two ends can look at the same moment, and one timer
    /// looks several times in a row
    #[test]
    fn looks_at_the_same_moment_do_not_prolong_the_wait() {
        for looks in 1..4 {
            let mut hold = Hold::default();
            hold.player_starts(running());
            hold.wrote(PACKET, false);
            for ms in 1..=1000 {
                let time = hold.time(ms * MS);
                assert!((1..looks).all(|_| hold.time(ms * MS) == time));
            }
            assert_eq!(hold.last, 900 * MS - 1, "{looks}");
        }
    }

    /// Two recordings that started at the same time of the cable: the stream
    /// that is behind looked at the time before the other one reported
    #[test]
    fn a_stale_report_does_not_turn_the_time_back() {
        let mut hold = Hold::default();
        hold.recorder_starts(running(), 0);
        ask(&mut hold, 1, 10);
        hold.reported(&running(), 1);
        ask(&mut hold, 11, 20);
        hold.reported(&running(), 2);
        assert_eq!(ask(&mut hold, 21, 29), 29 * MS);
        hold.reported(&running(), 1);
        assert_eq!(ask(&mut hold, 29, 30), 30 * MS);
        // Or it starts only now, and has reported nothing yet
        hold.recorder_starts(running(), 0);
        assert_eq!(ask(&mut hold, 30, 40), 30 * MS);
        hold.reported(&running(), 3);
        assert_eq!(ask(&mut hold, 41, 45), 35 * MS);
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
    fn the_time_catches_up_while_a_program_writes() {
        let mut hold = Hold::default();
        // 7 ms from an earlier wait stay
        hold.time(7 * MS);
        hold.held = 7 * MS;
        hold.writer_starts(u64::MAX);
        hold.recorder_starts(running(), 0);
        let mut last = hold.time(8 * MS) + 43_000;
        // 40 ms in which nothing ran
        assert_eq!(hold.time(48 * MS), last);
        assert_eq!(hold.real(17 * MS), 16 * MS);
        let behind = hold.held() - 7 * MS;
        for ms in 49..=1000 {
            hold.reported(&running(), ms / 10);
            let time = hold.time(ms * MS);
            assert!((MS..=MS + MS / 16).contains(&(time - last)), "{ms}: {}", time - last);
            last = time;
        }
        assert!(behind > 35 * MS && hold.held() == 7 * MS);
        assert_eq!(hold.real(17 * MS), 17 * MS);
        // Without the program there is no hurry
        hold.time(1500 * MS);
        hold.writer_stops();
        let held = hold.held();
        hold.reported(&running(), 1000);
        assert_eq!((hold.time(1501 * MS), hold.held()), (1501 * MS - held, held));
    }

    #[test]
    fn the_time_does_not_catch_up_with_a_night() {
        let mut hold = Hold::default();
        hold.writer_starts(200 * MS);
        hold.recorder_starts(running(), 0);
        let night = 8 * 3600 * 1000;
        let morning = hold.time(night * MS);
        assert_eq!(hold.behind(), 200 * MS);
        for ms in 1..=10_000 {
            hold.reported(&running(), u64::MAX / PACKET / FREQ);
            hold.time((night + ms) * MS);
        }
        assert_eq!((hold.last - morning, hold.behind()), (10_200 * MS, 0));
    }

    /// Nobody waited for the player while a program wrote, so the time is far
    /// past the player's audio when that program leaves
    #[test]
    fn the_time_stops_where_it_is_when_the_writer_leaves() {
        let mut hold = Hold::default();
        hold.player_starts(running());
        hold.writer_starts(u64::MAX);
        hold.wrote(PACKET, false);
        assert_eq!(ask(&mut hold, 1, 60_000), 60_000 * MS);
        hold.writer_stops();
        // The usual patience, no more
        assert_eq!(ask(&mut hold, 60_001, 60_050), 60_000 * MS);
        assert!(hold.waits());
        assert_eq!(ask(&mut hold, 60_051, 60_200), 60_100 * MS - MS);
        assert!(!hold.waits());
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
