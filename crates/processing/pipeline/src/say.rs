//! Classic surround: a speaker says its channel. Speech (mono) plays once
//! in place of one lane's audio of the classic stream that runs (the main
//! core's FL and FR, the rear core's RL and RR); the LE stream has its own
//! ([`crate::le::announce`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

struct Say {
    /// The mixer's lane (0 FL, 1 FR, 2 RL, 3 RR)
    lane: usize,
    samples: Arc<Vec<i16>>,
    rate: u32,
    /// Frames played since it started, each encode thread its own (a TWS
    /// pair's second speaker encodes the same lanes apart)
    done: Vec<(std::thread::ThreadId, u64)>,
    /// When asked: it is dropped once long over
    at: std::time::Instant,
}

impl Say {
    fn seconds(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.rate)
    }
}

/// How long speech is kept after its length: a thread that starts on it
/// late still plays it whole
const KEPT: f64 = 2.0;

static SAYING: Mutex<Vec<Say>> = Mutex::new(Vec::new());
/// Any speech waiting: the encode thread looks only then
static ANY: AtomicBool = AtomicBool::new(false);

/// Plays `samples` (mono, `rate` Hz) once on `lane` in place of its audio;
/// asked again for the same lane it starts over
pub fn say(lane: usize, samples: Vec<i16>, rate: u32) -> bool {
    if samples.is_empty() || rate == 0 || lane >= crate::le::LANES {
        return false;
    }
    let mut s = SAYING.lock().unwrap_or_else(|e| e.into_inner());
    s.retain(|x| x.lane != lane);
    s.push(Say { lane, samples: Arc::new(samples), rate, done: Vec::new(), at: std::time::Instant::now() });
    ANY.store(true, Ordering::Release);
    true
}

/// The speech over one round of interleaved stereo frames that carry lanes
/// `first` and `first + 1`, at `out_rate`: `put(frame, channel, sample)`
/// sets a sample (-1..1)
pub(crate) fn overlay(first: usize, frames: usize, out_rate: u32, mut put: impl FnMut(usize, usize, f32)) {
    if !ANY.load(Ordering::Acquire) || out_rate == 0 {
        return;
    }
    // Never waits on the request's thread: a round without it is fine
    let Ok(mut list) = SAYING.try_lock() else { return };
    let me = std::thread::current().id();
    for s in list.iter_mut().filter(|s| s.lane >= first && s.lane < first + 2) {
        let step = f64::from(s.rate) / f64::from(out_rate);
        let done = match s.done.iter().position(|(t, _)| *t == me) {
            Some(i) => i,
            None => {
                s.done.push((me, 0));
                s.done.len() - 1
            }
        };
        let from = s.done[done].1;
        if (from as f64 * step) as usize >= s.samples.len() {
            continue;
        }
        for f in 0..frames {
            let at = ((from + f as u64) as f64 * step) as usize;
            let v = s.samples.get(at).map_or(0.0, |v| f32::from(*v) / 32_768.0);
            put(f, s.lane - first, v);
        }
        s.done[done].1 += frames as u64;
    }
    list.retain(|s| s.at.elapsed().as_secs_f64() < s.seconds() + KEPT);
    ANY.store(!list.is_empty(), Ordering::Release);
}

/// Nothing said, for as long as a test holds it (the tests of a process
/// share the speech)
#[cfg(test)]
pub(crate) fn quiet() -> std::sync::MutexGuard<'static, ()> {
    static TESTS: Mutex<()> = Mutex::new(());
    let alone = TESTS.lock().unwrap_or_else(|e| e.into_inner());
    SAYING.lock().unwrap_or_else(|e| e.into_inner()).clear();
    alone
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_plays_once_on_its_lane_for_each_thread() {
        let _alone = quiet();
        assert!(say(3, vec![16_384; 4], 48_000));
        let mut got = Vec::new();
        // The front's lanes: nothing
        overlay(0, 4, 48_000, |f, c, v| got.push((f, c, v)));
        assert!(got.is_empty());
        overlay(2, 3, 48_000, |f, c, v| got.push((f, c, v)));
        assert_eq!(got, vec![(0, 1, 0.5), (1, 1, 0.5), (2, 1, 0.5)]);
        // Another thread (the pair's second speaker) from the start
        let other = std::thread::spawn(|| {
            let mut got = Vec::new();
            overlay(2, 3, 48_000, |f, c, v| got.push((f, c, v)));
            got
        })
        .join()
        .unwrap();
        assert_eq!(other, vec![(0, 1, 0.5), (1, 1, 0.5), (2, 1, 0.5)]);
        got.clear();
        overlay(2, 3, 48_000, |f, c, v| got.push((f, c, v)));
        assert_eq!(got, vec![(0, 1, 0.5), (1, 1, 0.0), (2, 1, 0.0)]);
        got.clear();
        // Done for this thread
        overlay(2, 3, 48_000, |f, c, v| got.push((f, c, v)));
        assert!(got.is_empty());
    }
}
