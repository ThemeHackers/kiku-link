//! How often the PC itself stands still, without any audio: a program that
//! comes late loses audio with every driver, so this tells a late test
//! program from a fault of the cable. With AUDIO_CHECK_STALLS set, the
//! comparing tests watch for this meanwhile and match every loss with it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThread, INFINITE, SetThreadAffinityMask,
    SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_TIME_CRITICAL, TIMER_ALL_ACCESS, WaitForSingleObject,
};
use windows::core::PCWSTR;

use crate::Outcome;
use crate::wasapi::now;

/// Gaps from this length on are kept, in 100 ns units: a thread that wakes
/// up every millisecond is never that late on a PC that runs
const KEPT: u64 = 30_000;
/// How long before a loss shows a stall can have caused it, in 100 ns units:
/// two periods in the buffer, and one until the recording is handed over
const BEFORE: u64 = 400_000;

struct Timer(HANDLE);

impl Drop for Timer {
    fn drop(&mut self) {
        // SAFETY: created by watch(), closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// A time in which one processor did not run a thread of the highest
/// ordinary priority
#[derive(Clone, Copy, Debug)]
pub struct Stall {
    processor: usize,
    /// When it was over
    end: u64,
    length: u64,
}

/// Wakes up every millisecond on one processor. Returns the gaps between
/// wake-ups that were too long.
fn watch(processor: usize, stop: &AtomicBool) -> windows::core::Result<Vec<Stall>> {
    // SAFETY: the calls concern this thread and a timer it closes itself.
    let timer = unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL)?;
        if SetThreadAffinityMask(GetCurrentThread(), 1 << processor) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        let flags = CREATE_WAITABLE_TIMER_HIGH_RESOLUTION;
        Timer(CreateWaitableTimerExW(None, PCWSTR::null(), flags, TIMER_ALL_ACCESS.0)?)
    };
    let (mut last, mut long) = (now(), Vec::new());
    while !stop.load(Ordering::Acquire) {
        // SAFETY: the timer is open; a negative time is relative.
        unsafe {
            SetWaitableTimer(timer.0, &-10_000, 0, None, None, false)?;
            WaitForSingleObject(timer.0, INFINITE);
        }
        let time = now();
        if time - last >= KEPT {
            long.push(Stall { processor, end: time, length: time - last });
        }
        last = time;
    }
    Ok(long)
}

/// Watches every processor until it is told to stop
pub struct Watch {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<windows::core::Result<Vec<Stall>>>>,
}

impl Watch {
    pub fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let processors = thread::available_parallelism().map_or(1, |n| n.get().min(usize::BITS as usize));
        let on = |p| {
            let stop = stop.clone();
            thread::spawn(move || watch(p, &stop))
        };
        Self { threads: (0..processors).map(on).collect(), stop }
    }

    /// A watch if AUDIO_CHECK_STALLS is set
    pub fn wanted() -> Option<Self> {
        std::env::var_os("AUDIO_CHECK_STALLS").map(|_| Self::start())
    }

    /// The stalls of each processor
    fn finish(self) -> Result<Vec<Vec<Stall>>, String> {
        self.stop.store(true, Ordering::Release);
        let result = |(processor, thread): (usize, JoinHandle<_>)| {
            let stalls: windows::core::Result<_> = thread.join().map_err(|_| "a thread panicked")?;
            stalls.map_err(|e| format!("processor {processor}: {e}"))
        };
        self.threads.into_iter().enumerate().map(result).collect()
    }

    /// Says for every loss which stall came before it. `losses`: when each
    /// one showed. `begin`: when the test began.
    pub fn explain(self, losses: &[u64], begin: u64) -> Outcome {
        let took = now().saturating_sub(begin);
        let all = self.finish()?.concat();
        let losses = one_each(losses);
        let causes: Vec<_> = losses.iter().map(|&at| cause(&all, at)).collect();
        let ms = |t: u64| t as f64 / 1e4;
        let processors = thread::available_parallelism().map_or(1, usize::from);
        let whole = |s: &Stall| together(&all, s) == processors;
        for (at, stall) in losses.iter().zip(&causes).take(40) {
            let when = ms(at.saturating_sub(begin)) / 1e3;
            match stall {
                Some(s) => println!(
                    "loss at {when:.3} s: a stall of {:.1} ms on {} processors ended {:.1} ms earlier",
                    ms(s.length),
                    together(&all, s),
                    ms(at.saturating_sub(s.end))
                ),
                None => println!("loss at {when:.3} s: no stall of {:.0} ms or more", ms(KEPT)),
            }
        }
        // How likely that is for a moment picked at random
        let long = |at| cause(&all, at).is_some_and(|s| s.length >= 10_000 * 10 && s.end + 10_000 >= at);
        let picked = (0..10_000).filter(|n| long(begin + took / 10_000 * n)).count();
        println!(
            "losses: {}, {} after a stall ({} after one on all processors), {} within 1 ms after a stall of 10 ms or more; \
             {:.1} % of all moments are that close to such a stall",
            losses.len(),
            causes.iter().flatten().count(),
            causes.iter().flatten().filter(|s| whole(s)).count(),
            losses.iter().filter(|at| long(**at)).count(),
            picked as f64 / 100.0
        );
        Ok(())
    }
}

/// The longest stall that can have caused a loss that showed at `at`
fn cause(stalls: &[Stall], at: u64) -> Option<Stall> {
    let fits = |s: &&Stall| s.end <= at + KEPT && s.end + BEFORE >= at;
    stalls.iter().filter(fits).max_by_key(|s| s.length).copied()
}

/// How many processors stood still for most of this stall
fn together(stalls: &[Stall], one: &Stall) -> usize {
    let start = |s: &Stall| s.end - s.length;
    let most = |s: &&Stall| {
        let both = s.end.min(one.end).saturating_sub(start(s).max(start(one)));
        2 * both >= one.length
    };
    let processors: std::collections::BTreeSet<_> = stalls.iter().filter(most).map(|s| s.processor).collect();
    processors.len()
}

/// One stall can show in several places shortly after each other
fn one_each(losses: &[u64]) -> Vec<u64> {
    let mut one: Vec<u64> = Vec::new();
    let mut last = None;
    for &at in losses {
        if last.is_none_or(|last| at > last + BEFORE) {
            one.push(at);
        }
        last = Some(at);
    }
    one
}

pub fn stalls(seconds: u64) -> Outcome {
    let watch = Watch::start();
    thread::sleep(std::time::Duration::from_secs(seconds));
    for (processor, stalls) in watch.finish()?.into_iter().enumerate() {
        let over = |ms: u64| stalls.iter().filter(|s| s.length >= ms * 10_000).count();
        let longest = stalls.iter().map(|s| s.length).max().unwrap_or(0) as f64 / 1e4;
        println!(
            "processor {processor}: held up {} times for 5 ms or more, {} for 10, {} for 20; longest {longest:.1} ms",
            over(5),
            over(10),
            over(20)
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loss_finds_the_longest_stall_before_it() {
        let ms = |n: u64| n * 10_000;
        let stalls = [(100, 4), (110, 12), (111, 5), (300, 50)].map(|(end, l)| Stall {
            processor: 0,
            end: ms(end),
            length: ms(l),
        });
        assert_eq!(cause(&stalls, ms(125)).map(|s| s.length), Some(ms(12)));
        // The stall came after the loss, or long before
        assert!(cause(&stalls, ms(290)).is_none());
        assert!(cause(&stalls, ms(160)).is_none());
    }

    #[test]
    fn stalls_of_one_processor_and_of_all_are_told_apart() {
        let stall = |processor, end, length| Stall { processor, end, length };
        let all = [stall(0, 1000, 100), stall(1, 990, 80), stall(1, 5000, 100), stall(2, 5080, 90)];
        assert_eq!(together(&all, &all[0]), 2);
        assert_eq!(together(&all, &all[2]), 1);
    }

    #[test]
    fn what_shows_shortly_after_belongs_to_the_same_loss() {
        let ms = |n: u64| n * 10_000;
        assert_eq!(one_each(&[ms(100), ms(110), ms(140), ms(500)]), [ms(100), ms(500)]);
    }
}
