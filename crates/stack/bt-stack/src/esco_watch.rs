//! The stream's rate after a voice link (#86). An RTL8761BU with a
//! WH-1000XM4 came out of some eSCO links completing less than half the ACL
//! packets of before (83 of 187 a second), with every packet type allowed
//! and 5-slot packets again; the next whole voice link put it right.
//! [`EscoWatch`] spots the slow rate after a voice link, and the encoder
//! lowers its bit rate ([`LinkStats::slow_link`]) until the next voice link
//! or another stream configuration. The rules are bt-host's `esco_watch`.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bt_engine::Time;
use bt_proto::BdAddr;
use media_queue::LinkStats;

/// How long after a voice link the rate is watched
const WATCH: Duration = Duration::from_secs(15);
/// The watch's tick
const TICK: Duration = Duration::from_secs(1);
/// Seconds below [`SLOW_PERCENT`] of the rate before that count as slow
/// after a voice link
const SLOW_TICKS: u8 = 2;
/// Seconds at the rate before that end the watch
const GOOD_TICKS: u8 = 3;
/// Slow: below this share of the rate before the voice link
const SLOW_PERCENT: u64 = 60;
/// A stream part shorter than this gives no rate
const MIN_PART: Duration = Duration::from_secs(3);
/// Rates below this a second are no stream to compare with
const MIN_RATE: u64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Nothing to do (another tick follows while [`EscoWatch::watching`])
    Wait,
    /// The rate is as before: the watch ends
    Good { rate: u64 },
    /// Slow: the bit rate lowered until the next voice link
    Lower { rate: u64, before: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    /// The rate of `acl` watched until `until`
    Watching {
        acl: BdAddr,
        until: Time,
    },
    /// The bit rate lowered on `acl`
    Lowered {
        acl: BdAddr,
    },
}

#[derive(Debug)]
struct EscoWatch {
    /// The best rate (completed ACL packets a second) of the stream's
    /// parts with this configuration
    before: Option<u64>,
    /// Since when the stream runs, and the completed packets then
    part: Option<(Time, u64)>,
    state: State,
    /// The last tick's time and completed packets
    last: Option<(Time, u64)>,
    slow: u8,
    good: u8,
}

impl Default for EscoWatch {
    fn default() -> Self {
        EscoWatch { before: None, part: None, state: State::Idle, last: None, slow: 0, good: 0 }
    }
}

impl EscoWatch {
    /// Another stream configuration: the rate before means nothing now
    fn reconfigured(&mut self) {
        self.before = None;
        self.part = None;
    }

    /// The stream started (`completed`: on its link so far)
    fn stream_started(&mut self, now: Time, completed: u64) {
        self.part = Some((now, completed));
        self.last = None;
    }

    /// The stream stopped: its part's rate counts towards the one before
    /// (not while lowered: that rate is the encoder's, not the link's)
    fn stream_stopped(&mut self, now: Time, completed: u64) {
        let Some((since, at)) = self.part.take() else { return };
        let took = now.saturating_sub(since);
        if took < MIN_PART || self.is_lowered() {
            return;
        }
        let rate = per_second(completed.saturating_sub(at), took);
        if rate >= MIN_RATE {
            self.before = Some(self.before.map_or(rate, |b| b.max(rate)));
        }
    }

    /// The voice link on `acl` went down; true when the watch starts (a
    /// tick to schedule). Whatever was lowered is over: the voice link may
    /// have put the link right.
    fn voice_link_ended(&mut self, now: Time, acl: BdAddr) -> bool {
        self.last = None;
        self.slow = 0;
        self.good = 0;
        if self.before.is_none() {
            self.state = State::Idle;
            return false;
        }
        self.state = State::Watching { acl, until: now + WATCH };
        true
    }

    /// The link watched or lowered on, if any
    fn watching(&self) -> Option<BdAddr> {
        match self.state {
            State::Idle => None,
            State::Watching { acl, .. } | State::Lowered { acl } => Some(acl),
        }
    }

    /// The bit rate is lowered now
    fn is_lowered(&self) -> bool {
        matches!(self.state, State::Lowered { .. })
    }

    /// The link went down or the stream ended for good
    fn stop(&mut self) {
        self.state = State::Idle;
        self.last = None;
    }

    /// A tick: `completed` on the watched link, None while it does not
    /// stream
    fn tick(&mut self, now: Time, completed: Option<u64>) -> Verdict {
        let (acl, until) = match self.state {
            State::Idle | State::Lowered { .. } => return Verdict::Wait,
            State::Watching { acl, until } => (acl, until),
        };
        if now >= until {
            self.stop();
            return Verdict::Wait;
        }
        let Some(completed) = completed else {
            self.last = None;
            return Verdict::Wait;
        };
        let Some((then, at)) = self.last.replace((now, completed)) else { return Verdict::Wait };
        let Some(before) = self.before else { return Verdict::Wait };
        let rate = per_second(completed.saturating_sub(at), now.saturating_sub(then));
        if rate == 0 {
            // Nothing completed: a stalled link, not a slow one; a lower bit
            // rate would not help ([`crate::media`] drops it)
            self.slow = 0;
            self.good = 0;
            return Verdict::Wait;
        }
        if rate * 100 < before * SLOW_PERCENT {
            self.good = 0;
            self.slow += 1;
            if self.slow < SLOW_TICKS {
                return Verdict::Wait;
            }
            self.state = State::Lowered { acl };
            self.last = None;
            return Verdict::Lower { rate, before };
        }
        self.slow = 0;
        self.good += 1;
        if self.good >= GOOD_TICKS {
            self.stop();
            return Verdict::Good { rate };
        }
        Verdict::Wait
    }
}

fn per_second(n: u64, d: Duration) -> u64 {
    let ms = d.as_millis().max(1) as u64;
    n * 1000 / ms
}

/// [`EscoWatch`] for the stream's headphones, with what it does and logs
#[derive(Debug, Default)]
pub struct AfterVoice {
    watch: EscoWatch,
    tick: Option<Time>,
}

impl AfterVoice {
    pub fn configured(&mut self, stats: &LinkStats) {
        self.watch.reconfigured();
        if self.watch.is_lowered() {
            tracing::info!("stream after the voice link: new configuration, the full bit rate again");
            self.stop(stats);
        }
    }

    pub fn started(&mut self, now: Time, completed: u64) {
        self.watch.stream_started(now, completed);
    }

    pub fn stopped(&mut self, now: Time, completed: u64) {
        self.watch.stream_stopped(now, completed);
    }

    /// The voice link to `addr` ended: the full bit rate again, as it may
    /// have put the link right
    pub fn voice_ended(&mut self, now: Time, addr: BdAddr, stats: &LinkStats) {
        stats.slow_link.store(false, Ordering::Release);
        self.tick = self.watch.voice_link_ended(now, addr).then_some(now + TICK);
    }

    pub fn link_down(&mut self, addr: BdAddr, stats: &LinkStats) {
        if self.watch.watching() == Some(addr) {
            self.stop(stats);
        }
    }

    fn stop(&mut self, stats: &LinkStats) {
        self.watch.stop();
        self.tick = None;
        stats.slow_link.store(false, Ordering::Release);
    }

    pub fn next_tick(&self) -> Option<Time> {
        self.tick
    }

    /// Whose completed packets [`AfterVoice::on_tick`] takes, if it is time
    pub fn due(&self, now: Time) -> Option<BdAddr> {
        self.watch.watching().filter(|_| self.tick.is_some_and(|t| t <= now))
    }

    /// `completed`: None while nothing plays; `keep`: the bit rate is never
    /// lowered
    pub fn on_tick(&mut self, now: Time, completed: Option<u64>, keep: bool, stats: &LinkStats) {
        if keep && self.watch.is_lowered() {
            tracing::info!("stream after the voice link: the full bit rate again (developer mode keeps it)");
            return self.stop(stats);
        }
        match self.watch.tick(now, completed) {
            Verdict::Wait => {}
            Verdict::Good { rate } => {
                tracing::info!("stream after the voice link: {rate} packets/s, as before");
            }
            Verdict::Lower { rate, before } if keep => {
                tracing::warn!(
                    "stream after the voice link: {rate} packets/s of {before} before; the full bit rate kept (developer mode)"
                );
                self.watch.stop();
            }
            Verdict::Lower { rate, before } => {
                tracing::warn!(
                    "stream after the voice link: {rate} packets/s of {before} before; lowering the bit rate until \
                     the next voice link or another stream setting"
                );
                stats.slow_link.store(true, Ordering::Release);
            }
        }
        self.tick = self.watch.watching().map(|_| now + TICK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: BdAddr = BdAddr([1; 6]);
    const S: Duration = Duration::from_secs(1);

    /// A stream of `rate` a second for `secs`, from `t` and `n`
    fn stream(w: &mut EscoWatch, t: &mut Time, n: &mut u64, rate: u64, secs: u32) {
        w.stream_started(*t, *n);
        *t += S * secs;
        *n += rate * u64::from(secs);
        w.stream_stopped(*t, *n);
    }

    /// Ticks at `rate` a second until a verdict other than Wait (or the
    /// watch ends), with the ticks it took
    fn run(w: &mut EscoWatch, t: &mut Time, n: &mut u64, rate: u64) -> (Verdict, u32) {
        for i in 0..400 {
            let v = w.tick(*t, Some(*n));
            if v != Verdict::Wait || w.watching().is_none() {
                return (v, i);
            }
            *t += S;
            *n += rate;
        }
        (Verdict::Wait, 400)
    }

    fn slow_after_a_voice_link() -> (EscoWatch, Time, u64) {
        let (mut w, mut t, mut n) = (EscoWatch::default(), Time::ZERO, 0);
        stream(&mut w, &mut t, &mut n, 187, 10);
        assert!(w.voice_link_ended(t, A));
        w.stream_started(t, n);
        (w, t, n)
    }

    #[test]
    fn the_slow_rate_after_a_voice_link_lowers_the_bit_rate() {
        let (mut w, mut t, mut n) = slow_after_a_voice_link();
        let (v, ticks) = run(&mut w, &mut t, &mut n, 83);
        assert_eq!(v, Verdict::Lower { rate: 83, before: 187 });
        assert_eq!(ticks, 2, "two slow seconds after the first tick");
        assert!(w.is_lowered());
        assert_eq!(w.watching(), Some(A));
    }

    #[test]
    fn the_bit_rate_stays_lowered_until_the_next_voice_link() {
        let (mut w, mut t, mut n) = slow_after_a_voice_link();
        assert!(matches!(run(&mut w, &mut t, &mut n, 83).0, Verdict::Lower { .. }));
        // An hour at the lowered rate (LDAC MQ): no try of the full one
        for _ in 0..3600 {
            assert_eq!(w.tick(t, Some(n)), Verdict::Wait);
            t += S;
            n += 62;
        }
        assert!(w.is_lowered());
        assert_eq!(w.watching(), Some(A));
        // The microphone used again: the full bit rate, the rate watched
        assert!(w.voice_link_ended(t, A));
        assert!(!w.is_lowered());
        w.stream_started(t, n);
        assert_eq!(run(&mut w, &mut t, &mut n, 187).0, Verdict::Good { rate: 187 });
        assert_eq!(w.watching(), None);
    }

    #[test]
    fn still_slow_after_the_next_voice_link_lowers_it_again() {
        let (mut w, mut t, mut n) = slow_after_a_voice_link();
        assert!(matches!(run(&mut w, &mut t, &mut n, 83).0, Verdict::Lower { .. }));
        assert!(w.voice_link_ended(t, A));
        w.stream_started(t, n);
        assert_eq!(run(&mut w, &mut t, &mut n, 83), (Verdict::Lower { rate: 83, before: 187 }, 2));
    }

    #[test]
    fn a_link_that_completes_nothing_is_not_slow() {
        let (mut w, mut t, mut n) = slow_after_a_voice_link();
        let (v, _) = run(&mut w, &mut t, &mut n, 0);
        assert_eq!(v, Verdict::Wait);
        assert!(!w.is_lowered());
        assert_eq!(w.watching(), None, "the watch expired");
    }

    #[test]
    fn the_rate_as_before_ends_the_watch() {
        let (mut w, mut t, mut n) = slow_after_a_voice_link();
        assert_eq!(run(&mut w, &mut t, &mut n, 185).0, Verdict::Good { rate: 185 });
    }

    #[test]
    fn the_rate_before_is_the_best_part_and_slow_or_lowered_parts_do_not_change_it() {
        let (mut w, mut t, mut n) = (EscoWatch::default(), Time::ZERO, 0);
        stream(&mut w, &mut t, &mut n, 187, 10);
        stream(&mut w, &mut t, &mut n, 83, 10);
        stream(&mut w, &mut t, &mut n, 300, 1); // too short to count
        assert!(w.voice_link_ended(t, A));
        assert!(matches!(run(&mut w, &mut t, &mut n, 83).0, Verdict::Lower { before: 187, .. }));
        // A part while lowered counts for nothing
        stream(&mut w, &mut t, &mut n, 300, 10);
        assert!(w.voice_link_ended(t, A));
        assert!(matches!(run(&mut w, &mut t, &mut n, 83).0, Verdict::Lower { before: 187, .. }));
    }

    #[test]
    fn nothing_is_watched_without_a_rate_before() {
        let (mut w, mut t, mut n) = (EscoWatch::default(), Time::ZERO, 0);
        assert!(!w.voice_link_ended(t, A));
        stream(&mut w, &mut t, &mut n, 187, 10);
        w.reconfigured();
        assert!(!w.voice_link_ended(t, A));
        assert_eq!(w.tick(t, Some(n)), Verdict::Wait);
    }

    #[test]
    fn seconds_without_the_stream_are_not_slow_and_the_watch_expires() {
        let (mut w, mut t, mut n) = (EscoWatch::default(), Time::ZERO, 0);
        stream(&mut w, &mut t, &mut n, 187, 10);
        assert!(w.voice_link_ended(t, A));
        for _ in 0..16 {
            assert_eq!(w.tick(t, None), Verdict::Wait);
            t += S;
        }
        assert_eq!(w.watching(), None);
    }

    #[test]
    fn a_slow_link_is_told_and_taken_back() {
        let stats = LinkStats::default();
        let slow = || stats.slow_link.load(Ordering::Acquire);
        let after = |keep| {
            let mut v = AfterVoice::default();
            v.started(Time::ZERO, 0);
            v.stopped(S * 10, 1870);
            v.voice_ended(S * 12, A, &stats);
            v.started(S * 12, 1870);
            assert_eq!((v.due(S * 12), v.next_tick()), (None, Some(S * 13)));
            for i in 0..3 {
                assert_eq!(v.due(S * (13 + i)), Some(A));
                v.on_tick(S * (13 + i), Some(1870 + 80 * u64::from(i)), keep, &stats);
            }
            v
        };
        assert_eq!((after(true).next_tick(), slow()), (None, false));
        let mut v = after(false);
        assert!(slow());
        v.link_down(BdAddr([2; 6]), &stats);
        assert!(slow());
        v.link_down(A, &stats);
        assert_eq!((slow(), v.next_tick()), (false, None));
        after(false).configured(&stats);
        assert!(!slow());
        // Developer mode switched on later
        let mut v = after(false);
        v.on_tick(S * 16, Some(0), true, &stats);
        assert!(!slow());
        after(false).voice_ended(S * 20, A, &stats);
        assert!(!slow());
    }
}
