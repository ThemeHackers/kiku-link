//! Keeps the virtual controller attached. Windows lets it go when the USB/IP
//! driver restarts, when the PC sleeps, or when somebody detaches it. It is
//! then offered again, with growing pauses, and nothing else of the shared
//! radio stops for that: the adapter and this host's audio go on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// How often `stop` and `attached` are looked at
const POLL: Duration = Duration::from_millis(50);

/// The pauses before the controller is offered again
#[derive(Debug, Clone, Copy)]
pub(super) struct Pauses {
    pub first: Duration,
    /// Each is twice as long as the one before, up to this
    pub longest: Duration,
    /// A controller that stayed attached this long starts over with `first`
    pub settled: Duration,
}

/// A driver that restarts needs a moment, and one that is gone for good must
/// not have a program started every second
pub(super) const PAUSES: Pauses =
    Pauses { first: Duration::from_secs(1), longest: Duration::from_secs(60), settled: Duration::from_secs(60) };

/// Has the system attach the controller (`attach`), and again each time it
/// let it go, until `stop`. `attached`: the system has it now. An error of
/// the first time is final: something is missing or refuses. Later ones are
/// tried again, as the driver may be just restarting.
pub(super) fn keep_attached(
    mut attach: impl FnMut() -> Result<(), String>,
    attached: &AtomicBool,
    stop: &AtomicBool,
    pauses: Pauses,
) -> Result<(), String> {
    let has_it = || attached.load(Ordering::Acquire);
    let stopped = || stop.load(Ordering::Acquire);
    // Until `done`, `until` or the end
    let wait = |until: Option<Instant>, done: &dyn Fn() -> bool| {
        while !stopped() && !done() && until.is_none_or(|t| Instant::now() < t) {
            thread::sleep(POLL);
        }
    };
    let (mut pause, mut worked, mut failures) = (pauses.first, false, 0u32);
    while !stopped() {
        // usbip-win2 may have attached it again by itself meanwhile
        if !has_it() {
            match attach() {
                Ok(()) => worked = true,
                Err(_) if stopped() => return Ok(()),
                // Another attach won: it is there
                Err(_) if has_it() => worked = true,
                Err(e) if !worked => return Err(e),
                Err(e) => {
                    failures += 1;
                    if failures == 1 {
                        tracing::warn!(target: "shared_radio", "{e}; trying again");
                    } else {
                        tracing::debug!(target: "shared_radio", "attempt {failures}: {e}");
                    }
                }
            }
        }
        if has_it() {
            failures = 0;
            let since = Instant::now();
            wait(None, &|| !has_it());
            if stopped() {
                break;
            }
            if since.elapsed() >= pauses.settled {
                pause = pauses.first;
            }
            tracing::info!(
                target: "shared_radio",
                "Windows let the virtual controller go; offering it again in {} s",
                pause.as_secs_f32()
            );
        }
        wait(Some(Instant::now() + pause), &has_it);
        pause = (pause * 2).min(pauses.longest);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;

    use super::*;

    const LONG: Duration = Duration::from_secs(10);
    const QUICK: Pauses = Pauses { first: Duration::from_millis(1), longest: Duration::from_millis(4), settled: LONG };

    /// A system whose attach answers what the test sends, once per attempt
    struct System {
        attached: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        asked: mpsc::Receiver<()>,
        answer: mpsc::Sender<Result<(), String>>,
        thread: thread::JoinHandle<Result<(), String>>,
    }

    impl System {
        fn new(pauses: Pauses) -> System {
            let (attached, stop) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
            let (ask, asked) = mpsc::channel();
            let (answer, answers) = mpsc::channel::<Result<(), String>>();
            let (a, s) = (attached.clone(), stop.clone());
            let thread = thread::spawn(move || {
                let attach = || {
                    let _ = ask.send(());
                    let result = answers.recv().unwrap_or(Ok(()));
                    if result.is_ok() {
                        a.store(true, Ordering::Release);
                    }
                    result
                };
                keep_attached(attach, &a, &s, pauses)
            });
            System { attached, stop, asked, answer, thread }
        }

        fn attempt(&self, result: Result<(), &str>) {
            self.asked.recv_timeout(LONG).expect("no attempt");
            self.answer.send(result.map_err(str::to_owned)).unwrap();
        }

        fn lets_go(&self) {
            while !self.attached.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(1));
            }
            self.attached.store(false, Ordering::Release);
        }

        fn end(self) -> Result<(), String> {
            self.stop.store(true, Ordering::Release);
            drop(self.answer);
            self.thread.join().unwrap()
        }
    }

    #[test]
    fn it_is_offered_again_each_time_the_system_lets_it_go() {
        let s = System::new(QUICK);
        for _ in 0..3 {
            s.attempt(Ok(()));
            s.lets_go();
        }
        s.attempt(Ok(()));
        // Nothing more while the system has it
        assert!(s.asked.recv_timeout(Duration::from_millis(300)).is_err());
        assert_eq!(s.end(), Ok(()));
    }

    #[test]
    fn only_the_first_failure_is_final() {
        let s = System::new(QUICK);
        s.attempt(Err("not installed"));
        assert_eq!(s.thread.join().unwrap(), Err("not installed".into()));

        let s = System::new(QUICK);
        s.attempt(Ok(()));
        s.lets_go();
        for _ in 0..5 {
            s.attempt(Err("the driver restarts"));
        }
        s.attempt(Ok(()));
        assert_eq!(s.end(), Ok(()));
    }

    #[test]
    fn a_pause_ends_with_the_radio_or_when_the_system_has_it_again() {
        let pauses = Pauses { first: Duration::from_secs(600), longest: Duration::from_secs(600), settled: LONG };
        let s = System::new(pauses);
        s.attempt(Ok(()));
        s.lets_go();
        thread::sleep(Duration::from_millis(200));
        // By itself
        s.attached.store(true, Ordering::Release);
        thread::sleep(Duration::from_millis(200));
        assert!(s.asked.try_recv().is_err());
        s.lets_go();
        let ending = Instant::now();
        assert_eq!(s.end(), Ok(()));
        assert!(ending.elapsed() < LONG);
    }
}
