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
        let now = Instant::now();
        if at > now + CLOSE || self.next.is_some_and(|next| now <= next && next <= at) {
            return;
        }
        self.next = Some(at);
        // Without the thread, the emulator still wakes, a little later
        let _ = self.waits.send(at);
    }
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
        let before = waits.len();
        waits.retain(|&at| at > now);
        if waits.len() < before && !tick() {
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
    fn it_ticks_at_the_times_asked_for() {
        let (sender, ticks) = channel();
        let mut ticker = Ticker::start(move || sender.send(Instant::now()).is_ok());
        let began = Instant::now();
        let at = |ms| began + Duration::from_millis(ms);
        // One comes before the second, so it is not asked for; the last is
        // too far away
        for ms in [10, 15, 5, 5000] {
            ticker.ask(at(ms));
        }
        let ticks: Vec<_> = std::iter::from_fn(|| ticks.recv_timeout(Duration::from_millis(500)).ok()).collect();
        assert_eq!(ticks.len(), 2);
        assert!(ticks[0] >= at(5) && ticks[1] >= at(10));
    }
}
