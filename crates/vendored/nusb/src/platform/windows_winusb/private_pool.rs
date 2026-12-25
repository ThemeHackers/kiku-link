//! BlueCaster addition (see SOURCE.txt and crate::io_pool): the private
//! completion pool's callback environment. Made once per process, at the
//! first open that asks for it, and never closed: the I/O objects of open
//! devices use it, and later opens share it.

use std::{
    ffi::c_void,
    mem::size_of,
    ptr,
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::Duration,
};

use log::warn;
use windows_sys::Win32::{
    Foundation::FALSE,
    System::Threading::{
        CloseThreadpool, CreateThreadpool, SetThreadpoolThreadMaximum, SetThreadpoolThreadMinimum,
        TrySubmitThreadpoolCallback, PTP_CALLBACK_INSTANCE, TP_CALLBACK_ENVIRON_V3,
        TP_CALLBACK_PRIORITY_NORMAL,
    },
};

use crate::io_pool::{decide, wanted, PrivatePool};

/// How long the pool's threads may take to run their start function
const START_WAIT: Duration = Duration::from_secs(2);

/// The callback environment of the private pool
pub(crate) struct Environment(TP_CALLBACK_ENVIRON_V3);

// SAFETY: written once when made, then only read (by CreateThreadpoolIo)
unsafe impl Send for Environment {}
unsafe impl Sync for Environment {}

/// The environment for the I/O object of a device being opened: the
/// private pool's, or null for the default pool
pub(crate) fn for_open() -> *const TP_CALLBACK_ENVIRON_V3 {
    static MADE: OnceLock<Option<Environment>> = OnceLock::new();
    let mut env = ptr::null();
    decide(wanted(), |pool| {
        if let Some(e) = MADE.get_or_init(|| make(pool)) {
            env = &e.0 as *const TP_CALLBACK_ENVIRON_V3;
        }
        !env.is_null()
    });
    env
}

/// What the pool's threads report as they start
struct Start {
    on_thread: fn() -> bool,
    threads: u32,
    /// (threads started, threads whose start function succeeded)
    count: Mutex<(u32, u32)>,
    changed: Condvar,
}

/// Makes the pool and runs `pool.on_thread` once on each of its threads;
/// None (logged) if any of that fails
pub(crate) fn make(pool: PrivatePool) -> Option<Environment> {
    let threads = pool.threads.max(1);
    // SAFETY: no reserved argument
    let tp = unsafe { CreateThreadpool(ptr::null()) };
    if tp == 0 {
        warn!("private completion pool: CreateThreadpool failed, using the default pool");
        return None;
    }
    // SAFETY: tp is the pool made above; a fixed number of threads
    unsafe { SetThreadpoolThreadMaximum(tp, threads) };
    if unsafe { SetThreadpoolThreadMinimum(tp, threads) } == FALSE {
        warn!("private completion pool: no {threads} threads, using the default pool");
        // SAFETY: nothing is bound to the pool yet
        unsafe { CloseThreadpool(tp) };
        return None;
    }
    // InitializeThreadpoolEnvironment + SetThreadpoolCallbackPool
    let env = Environment(TP_CALLBACK_ENVIRON_V3 {
        Version: 3,
        Pool: tp,
        CallbackPriority: TP_CALLBACK_PRIORITY_NORMAL,
        Size: size_of::<TP_CALLBACK_ENVIRON_V3>() as u32,
        ..Default::default()
    });
    // One start callback per thread: each waits until all have started,
    // so every thread of the pool runs exactly one
    let start = Arc::new(Start {
        on_thread: pool.on_thread,
        threads,
        count: Mutex::new((0, 0)),
        changed: Condvar::new(),
    });
    let mut submitted = 0;
    for _ in 0..threads {
        let context = Arc::into_raw(start.clone()) as *mut c_void;
        // SAFETY: the callback takes back the Arc; env lives on
        if unsafe { TrySubmitThreadpoolCallback(Some(start_thread), context, &env.0) } == FALSE {
            // SAFETY: not submitted, so still ours
            drop(unsafe { Arc::from_raw(context as *const Start) });
            break;
        }
        submitted += 1;
    }
    let (started, ok) = {
        let count = start.count.lock().unwrap_or_else(|e| e.into_inner());
        let (count, _) = start
            .changed
            .wait_timeout_while(count, START_WAIT, |c| c.0 < submitted)
            .unwrap_or_else(|e| e.into_inner());
        *count
    };
    if submitted < threads || started < threads || ok < threads {
        warn!("private completion pool: {ok} of {threads} threads ready, using the default pool");
        // SAFETY: no I/O object is bound to it; pending start callbacks
        // keep their own reference and the pool closes after them
        unsafe { CloseThreadpool(tp) };
        return None;
    }
    Some(env)
}

unsafe extern "system" fn start_thread(_instance: PTP_CALLBACK_INSTANCE, context: *mut c_void) {
    // SAFETY: an Arc<Start> handed over by make
    let start = unsafe { Arc::from_raw(context as *const Start) };
    let ok = (start.on_thread)();
    let mut count = start.count.lock().unwrap_or_else(|e| e.into_inner());
    count.0 += 1;
    count.1 += u32::from(ok);
    start.changed.notify_all();
    // Hold this thread until the others have started too
    let _ = start
        .changed
        .wait_timeout_while(count, START_WAIT, |c| c.0 < start.threads);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io_pool::PoolUse;
    use std::sync::atomic::{AtomicU32, Ordering};

    static RAN: AtomicU32 = AtomicU32::new(0);

    fn count_and_succeed() -> bool {
        RAN.fetch_add(1, Ordering::SeqCst);
        true
    }

    fn fail() -> bool {
        false
    }

    #[test]
    fn a_pool_runs_the_start_function_on_each_thread() {
        let before = RAN.load(Ordering::SeqCst);
        let env = make(PrivatePool {
            threads: 2,
            on_thread: count_and_succeed,
        });
        assert!(env.is_some());
        assert_eq!(RAN.load(Ordering::SeqCst) - before, 2);
    }

    #[test]
    fn a_failed_start_function_leaves_the_default_pool() {
        assert!(make(PrivatePool {
            threads: 2,
            on_thread: fail,
        })
        .is_none());
    }

    #[test]
    fn nothing_asked_means_the_default_pool() {
        let _one = crate::io_pool::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::io_pool::set(None);
        assert!(for_open().is_null());
        assert_eq!(crate::io_pool::last_open(), PoolUse::Default);
    }
}
