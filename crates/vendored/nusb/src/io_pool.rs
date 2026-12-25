//! BlueCaster addition (see SOURCE.txt): where the completions of
//! transfers on Windows run. By default they run on the process's default
//! thread pool, as in upstream nusb. [`set`] can put the devices opened
//! afterwards on a private pool of a few threads, each of which runs a
//! given function first (BlueCaster raises them to MMCSS "Pro Audio").
//! Devices opened earlier keep the pool they were opened with.
//!
//! The private pool is made once, at the first open that asks for it, and
//! lives as long as the process; later opens that ask for it share it. If
//! it cannot be made, or one of its threads' functions reports a failure,
//! devices use the default pool until the process restarts ([`last_open`]
//! says so).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

/// A private completion pool
#[derive(Debug, Clone, Copy)]
pub struct PrivatePool {
    /// Threads of the pool (at least 1)
    pub threads: u32,
    /// Runs once on each of the pool's threads before any completion;
    /// false: the pool is not used
    pub on_thread: fn() -> bool,
}

/// Where the completions of the device opened last run
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolUse {
    /// The process's default thread pool (no private pool asked for)
    Default,
    /// A private pool of this many threads
    Private(u32),
    /// A private pool was asked for but could not be made: the default pool
    Fallback,
}

static WANTED: Mutex<Option<PrivatePool>> = Mutex::new(None);
/// [`PoolUse`] of the last open: 0 default, u32::MAX fallback, else threads
static LAST: AtomicU32 = AtomicU32::new(0);

/// The pool of devices opened from now on: `Some` a private pool, `None`
/// the default pool. Devices already open keep theirs.
pub fn set(pool: Option<PrivatePool>) {
    *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = pool;
}

/// Where the completions of the device opened last run
pub fn last_open() -> PoolUse {
    match LAST.load(Ordering::Acquire) {
        0 => PoolUse::Default,
        u32::MAX => PoolUse::Fallback,
        n => PoolUse::Private(n),
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn wanted() -> Option<PrivatePool> {
    *WANTED.lock().unwrap_or_else(|e| e.into_inner())
}

/// What an open decided, from what was asked for and whether the private
/// pool exists (`made`; only asked when a private pool is wanted)
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn decide(
    wanted: Option<PrivatePool>,
    made: impl FnOnce(PrivatePool) -> bool,
) -> PoolUse {
    let use_ = match wanted {
        None => PoolUse::Default,
        Some(p) if made(p) => PoolUse::Private(p.threads.max(1)),
        Some(_) => PoolUse::Fallback,
    };
    let last = match use_ {
        PoolUse::Default => 0,
        PoolUse::Fallback => u32::MAX,
        PoolUse::Private(n) => n.min(u32::MAX - 1),
    };
    LAST.store(last, Ordering::Release);
    use_
}

/// Tests that change [`set`] or read [`last_open`] run one at a time
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn yes() -> bool {
        true
    }

    #[test]
    fn an_open_takes_the_pool_asked_for_or_falls_back() {
        let _one = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let pool = PrivatePool {
            threads: 2,
            on_thread: yes,
        };
        assert_eq!(decide(None, |_| unreachable!()), PoolUse::Default);
        assert_eq!(last_open(), PoolUse::Default);
        assert_eq!(decide(Some(pool), |_| true), PoolUse::Private(2));
        assert_eq!(last_open(), PoolUse::Private(2));
        assert_eq!(decide(Some(pool), |_| false), PoolUse::Fallback);
        assert_eq!(last_open(), PoolUse::Fallback);
        let zero = PrivatePool { threads: 0, ..pool };
        assert_eq!(decide(Some(zero), |_| true), PoolUse::Private(1));
    }
}
