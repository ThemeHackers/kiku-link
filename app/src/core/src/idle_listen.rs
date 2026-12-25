//! When [`crate::state::CoreState::watch_idle_listen`] looks at the stack:
//! by its timers, and at once when an adapter arrived.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bluecaster_core::IdleListen;
use bluecaster_core::adapter_watch::AdapterChange;

/// How long after the core starts it first looks: the window and the tray
/// come first
pub(crate) const INITIAL_WAIT: Duration = Duration::from_secs(3);
/// How often it looks whether the stack is still up while nothing streams
const CHECK: Duration = Duration::from_secs(30);
/// How long it leaves an adapter alone that is not there or did not start
const RETRY: Duration = Duration::from_secs(300);
/// The looks after one that found an adapter that just arrived not ready:
/// its driver may still be starting
const AFTER_ARRIVAL: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];
/// After a removal: an adapter that restarts (its port reset, its driver
/// changed) is back by then, and no other adapter is opened in its place
const AFTER_REMOVAL: Duration = Duration::from_secs(5);
/// The looks that fail within [`RETRY`] before arrivals count for nothing
/// and only the timer is left: a chip that restarts on USB each time its
/// start fails would otherwise be started for ever
const FAILURES: usize = 6;

/// When to look next
#[derive(Debug)]
pub(crate) struct IdlePlan {
    /// Not before: also when a stream ends
    not_before: Instant,
    /// The timer
    next: Instant,
    /// The next one of [`AFTER_ARRIVAL`]
    quick: usize,
    failures: VecDeque<Instant>,
}

impl IdlePlan {
    pub fn new(now: Instant) -> IdlePlan {
        let first = now + INITIAL_WAIT;
        IdlePlan { not_before: first, next: first, quick: AFTER_ARRIVAL.len(), failures: VecDeque::new() }
    }

    fn at(&mut self, at: Instant) {
        self.not_before = at;
        self.next = at;
    }

    /// A stream ended: looked at now, unless an adapter is left alone
    pub fn stream_ended(&mut self, now: Instant) {
        self.next = now.max(self.not_before);
    }

    /// An adapter arrived or left
    pub fn adapter_changed(&mut self, change: AdapterChange, now: Instant) {
        if change.arrivals == 0 {
            self.quick = AFTER_ARRIVAL.len();
            self.at(now + AFTER_REMOVAL);
        } else if self.may_hurry(now) {
            self.quick = 0;
            self.at(now);
        } else {
            tracing::debug!("idle: an adapter arrived, but {FAILURES} starts failed lately: left to the timer");
        }
    }

    fn may_hurry(&mut self, now: Instant) -> bool {
        self.failures.retain(|t| now.saturating_duration_since(*t) < RETRY);
        self.failures.len() < FAILURES
    }

    /// How long to wait; zero: look now
    pub fn wait(&self, now: Instant) -> Duration {
        self.next.saturating_duration_since(now)
    }

    /// What a look found
    pub fn looked(&mut self, found: IdleListen, now: Instant) {
        match found {
            IdleListen::NoAdapter => {
                self.failures.push_back(now);
                let quick = AFTER_ARRIVAL.get(self.quick).copied().filter(|_| self.may_hurry(now));
                self.quick += 1;
                self.at(now + quick.unwrap_or(RETRY));
            }
            IdleListen::Listening | IdleListen::NotNow => {
                if found == IdleListen::Listening {
                    self.failures.clear();
                    self.quick = AFTER_ARRIVAL.len();
                }
                self.next = now + CHECK;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARRIVED: AdapterChange = AdapterChange { arrivals: 2, removals: 0 };
    const LEFT: AdapterChange = AdapterChange { arrivals: 0, removals: 2 };
    const RESTARTED: AdapterChange = AdapterChange { arrivals: 1, removals: 1 };

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// The first look is over and found `found`
    fn after_the_start(t: Instant, found: IdleListen) -> IdlePlan {
        let mut p = IdlePlan::new(t);
        assert_eq!(p.wait(t), INITIAL_WAIT);
        p.looked(found, t);
        p
    }

    #[test]
    fn the_timers_without_a_notification() {
        let t = Instant::now();
        let mut p = after_the_start(t, IdleListen::NoAdapter);
        assert_eq!(p.wait(t), RETRY);
        // The end of a stream does not hurry it
        p.stream_ended(t + secs(10));
        assert_eq!(p.wait(t), RETRY);
        let mut p = after_the_start(t, IdleListen::Listening);
        assert_eq!(p.wait(t), CHECK);
        p.stream_ended(t + secs(10));
        assert_eq!(p.wait(t + secs(10)), Duration::ZERO);
    }

    #[test]
    fn an_arrival_is_looked_at_now_and_twice_more() {
        let t = Instant::now();
        for change in [ARRIVED, RESTARTED] {
            let mut p = after_the_start(t, IdleListen::NoAdapter);
            p.adapter_changed(change, t + secs(79));
            assert_eq!(p.wait(t + secs(79)), Duration::ZERO);
            p.looked(IdleListen::NoAdapter, t);
            assert_eq!(p.wait(t), secs(1));
            p.looked(IdleListen::NoAdapter, t);
            assert_eq!(p.wait(t), secs(3));
            p.looked(IdleListen::NoAdapter, t);
            assert_eq!(p.wait(t), RETRY);
        }
    }

    #[test]
    fn a_removal_waits_for_an_adapter_that_restarts() {
        let t = Instant::now();
        let mut p = after_the_start(t, IdleListen::Listening);
        p.adapter_changed(LEFT, t);
        assert_eq!(p.wait(t), AFTER_REMOVAL);
        p.stream_ended(t);
        assert_eq!(p.wait(t), AFTER_REMOVAL);
        // Back before that
        p.adapter_changed(ARRIVED, t + secs(1));
        assert_eq!(p.wait(t + secs(1)), Duration::ZERO);
        // Gone for good: one look, then the timer
        p.adapter_changed(LEFT, t);
        p.looked(IdleListen::NoAdapter, t);
        assert_eq!(p.wait(t), RETRY);
    }

    /// A chip that restarts on USB each time its start fails
    #[test]
    fn failing_starts_do_not_go_on_for_ever() {
        let t = Instant::now();
        let mut p = after_the_start(t, IdleListen::Listening);
        let mut looks = 0;
        for i in 0..100 {
            let now = t + secs(i);
            p.adapter_changed(RESTARTED, now);
            if p.wait(now).is_zero() {
                looks += 1;
                p.looked(IdleListen::NoAdapter, now);
            }
        }
        assert_eq!(looks, FAILURES);
        // The timer goes on, and arrivals count again after a while
        assert!(p.wait(t + secs(100)) <= RETRY);
        p.adapter_changed(ARRIVED, t + secs(400));
        assert_eq!(p.wait(t + secs(400)), Duration::ZERO);
        // A start that works forgets the failures
        p.looked(IdleListen::Listening, t + secs(400));
        assert!(p.failures.is_empty());
    }
}
