//! Wakes the emulator on time to a millisecond. Windows ends a wait on a
//! channel only with the tick of its clock, up to 16 ms late, which is more
//! than an SDU interval of LE Audio. Only a sleeping thread is woken sooner.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// Waits up to this long are left to the ticker; longer ones may be late
const CLOSE: Duration = Duration::from_millis(40);
/// How long a wait is not looked at anew
const SLICE: Duration = Duration::from_millis(1);

pub struct Ticker {
    waits: Sender<Instant>,
    /// The next tick that was asked for
    next: Option<Instant>,
}

impl Ticker {
    /// `tick` is called at the times asked for, until it returns false
    pub fn start(tick: impl Fn() -> bool + Send + 'static) -> Ticker {
        let (waits, asked) = channel();
        std::thread::spawn(move || run(&asked, tick));
        Ticker { waits, next: None }
    }

    /// Asks for a tick at this time, if it is close and none comes before
    pub fn ask(&mut self, at: Instant) {
        if !needed(self.next, at, Instant::now()) {
            return;
        }
        self.next = Some(at);
        // Without the thread, the emulator still wakes, a little later
        let _ = self.waits.send(at);
    }
}

/// Whether a tick at `at` is to be asked for, with `next` asked for last
fn needed(next: Option<Instant>, at: Instant, now: Instant) -> bool {
    at <= now + CLOSE && !next.is_some_and(|next| now <= next && next <= at)
}

/// Takes the waits that are over; true if there were any. Several at once
/// are one tick: the emulator does all that is due when it wakes.
fn over(waits: &mut Vec<Instant>, now: Instant) -> bool {
    let before = waits.len();
    waits.retain(|&at| at > now);
    waits.len() < before
}

fn run(asked: &Receiver<Instant>, tick: impl Fn() -> bool) {
    let mut waits: Vec<Instant> = Vec::new();
    loop {
        if waits.is_empty() {
            let Ok(at) = asked.recv() else { return };
            waits.push(at);
        }
        waits.extend(asked.try_iter());
        let now = Instant::now();
        if over(&mut waits, now) && !tick() {
            return;
        }
        if let Some(first) = waits.iter().min() {
            std::thread::sleep(first.saturating_duration_since(now).min(SLICE));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_close_ticks_that_none_comes_before_are_asked_for() {
        let began = Instant::now();
        let at = |ms| began + Duration::from_millis(ms);
        assert!(needed(None, at(10), at(0)));
        assert!(!needed(Some(at(10)), at(15), at(0)), "one comes before");
        assert!(needed(Some(at(10)), at(5), at(0)), "sooner than the one asked for");
        assert!(needed(Some(at(10)), at(15), at(11)), "that one was");
        assert!(!needed(None, at(5000), at(0)), "too far away");
    }

    #[test]
    fn waits_that_are_over_together_are_one_tick() {
        let began = Instant::now();
        let at = |ms| began + Duration::from_millis(ms);
        let mut waits = vec![at(10), at(5), at(20)];
        assert!(!over(&mut waits, at(4)));
        assert!(over(&mut waits, at(12)));
        assert_eq!(waits, [at(20)]);
        assert!(over(&mut waits, at(20)));
        assert!(waits.is_empty());
    }

    /// How late a tick comes is up to the machine, never that it is early
    #[test]
    fn it_ticks_at_the_times_asked_for() {
        let (sender, ticks) = channel();
        let mut ticker = Ticker::start(move || sender.send(Instant::now()).is_ok());
        for ms in [10, 1, 20] {
            let at = Instant::now() + Duration::from_millis(ms);
            ticker.ask(at);
            assert!(ticks.recv_timeout(Duration::from_secs(30)).unwrap() >= at);
        }
        assert!(ticks.try_recv().is_err(), "one tick for each");
    }
}
