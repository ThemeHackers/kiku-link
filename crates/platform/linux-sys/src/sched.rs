//! A thread's scheduling, and the guard against a real-time thread
//! that never pauses.
//!
//! A real-time thread runs ahead of every normal one, so one that spins would
//! take a CPU from the rest of the system. RLIMIT_RTTIME limits the CPU time
//! such a thread may use without a pause: at its soft limit the kernel sends
//! SIGXCPU, and at its hard limit it kills the process. [`limit_runtime`]
//! keeps the soft limit below the hard one and handles the signal: the
//! threads become normal ones again, and the audio goes on.

use std::ffi::c_int;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Resource, Rlimit, getpriority_process, getrlimit, setpriority_process, setrlimit};

/// The CPU time a real-time thread may use without a pause before it becomes
/// a normal one. A round of audio takes a few ms at most.
const LONGEST_RUN: Duration = Duration::from_millis(150);

/// [`LONGEST_RUN`], or less, in µs: what the signal handler sets again
static SOFT_LIMIT: AtomicU64 = AtomicU64::new(0);
/// How often a thread ran for too long
static OVERRUNS: AtomicU32 = AtomicU32::new(0);
/// The threads the signal handler makes normal ones; 0: a free place
static RAISED: [AtomicI32; 64] = [const { AtomicI32::new(0) }; 64];

/// The calling thread's ID, as the kernel and RealtimeKit know it
pub(crate) fn thread_id() -> i32 {
    rustix::thread::gettid().as_raw_nonzero().get()
}

/// The thread's scheduling policy, without its flags
pub(crate) fn policy(thread: i32) -> c_int {
    // SAFETY: takes a number and touches no memory. A thread ID that does not
    // exist (any more) is an error.
    let policy = unsafe { libc::sched_getscheduler(thread) };
    policy & !libc::SCHED_RESET_ON_FORK
}

pub(crate) fn is_realtime(policy: c_int) -> bool {
    matches!(policy, libc::SCHED_FIFO | libc::SCHED_RR)
}

/// Sets the scheduling of `thread` (0: the calling one). The threads it
/// starts are normal ones. That flag stays with the thread, as taking it back
/// needs a privilege. Safe to call in a signal handler.
fn set_policy(thread: i32, policy: c_int, priority: c_int) -> Result<(), Errno> {
    let param = libc::sched_param { sched_priority: priority };
    // SAFETY: `param` is valid for the call, which only reads it. A thread ID
    // that does not exist (any more) is an error.
    let result = unsafe { libc::sched_setscheduler(thread, policy | libc::SCHED_RESET_ON_FORK, &raw const param) };
    if result == -1 { Err(last_error()) } else { Ok(()) }
}

fn last_error() -> Errno {
    std::io::Error::last_os_error().raw_os_error().map_or(Errno::INVAL, Errno::from_raw_os_error)
}

/// Gives the thread a real-time priority. It shares the CPU in turns with
/// others of that priority.
pub(crate) fn set_realtime(thread: i32, priority: u32) -> Result<(), Errno> {
    set_policy(thread, libc::SCHED_RR, priority.try_into().map_err(|_| Errno::INVAL)?)
}

/// Gives the thread one of the policies that are not real-time
pub(crate) fn set_normal(thread: i32, policy: c_int) -> Result<(), Errno> {
    set_policy(thread, policy, 0)
}

/// On Linux a nice level is a thread's, not the process's
pub(crate) fn nice(thread: i32) -> i32 {
    getpriority_process(Pid::from_raw(thread)).unwrap_or(0)
}

pub(crate) fn set_nice(thread: i32, nice: i32) -> Result<(), Errno> {
    setpriority_process(Pid::from_raw(thread), nice)
}

/// The highest real-time priority the user may set without a privilege
pub(crate) fn realtime_limit() -> u32 {
    getrlimit(Resource::Rtprio).current.map_or(99, |p| p.min(99) as u32)
}

/// The lowest nice level the user may set without a privilege
pub(crate) fn nice_limit() -> i32 {
    getrlimit(Resource::Nice).current.map_or(-20, |n| 20 - n.min(40) as i32)
}

/// Must come before a thread becomes real-time: limits the CPU time one may
/// use without a pause. `hard`: the most RealtimeKit accepts as the limit at
/// which the kernel ends the process; without it that limit stays as it is.
pub(crate) fn limit_runtime(hard: Option<Duration>) -> Result<(), Errno> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    static HANDLER: OnceLock<Result<(), Errno>> = OnceLock::new();
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    (*HANDLER.get_or_init(handle_overruns))?;
    let limit = getrlimit(Resource::Rttime);
    let hard = [limit.maximum, hard.map(micros)].into_iter().flatten().min();
    // Room below the hard limit for the signal to be handled
    let soft = hard.map_or(u64::MAX, |h| h / 4 * 3).min(micros(LONGEST_RUN));
    SOFT_LIMIT.store(soft, Ordering::Release);
    setrlimit(Resource::Rttime, Rlimit { current: Some(soft), maximum: hard })
}

fn micros(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

/// How often a thread ran for too long since the program started
pub(crate) fn overruns() -> u32 {
    OVERRUNS.load(Ordering::Acquire)
}

/// Adds a thread to those that become normal ones when one runs for too
/// long. With no place left the thread is left out; the handler still sees to
/// the one it runs on.
pub(crate) fn watch(thread: i32) {
    for place in &RAISED {
        if place.compare_exchange(0, thread, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            return;
        }
    }
}

/// Before the thread ends, as its ID may then be given to another
pub(crate) fn unwatch(thread: i32) {
    for place in &RAISED {
        let _ = place.compare_exchange(thread, 0, Ordering::AcqRel, Ordering::Relaxed);
    }
}

/// Installs [`on_overrun`], unless the signal has another handler: then no
/// thread may become real-time
fn handle_overruns() -> Result<(), Errno> {
    // SAFETY: all zeros is a valid sigaction (no handler, no flags).
    let mut before: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: without a new action the call only fills in `before`.
    if unsafe { libc::sigaction(libc::SIGXCPU, std::ptr::null(), &raw mut before) } == -1 {
        return Err(last_error());
    }
    if before.sa_sigaction != libc::SIG_DFL {
        return Err(Errno::BUSY);
    }
    // SAFETY: as above.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = on_overrun as extern "C" fn(c_int) as usize;
    action.sa_flags = libc::SA_RESTART | libc::SA_ONSTACK;
    // SAFETY: `action` is a complete sigaction whose handler has the
    // signature it needs without SA_SIGINFO, and only does what a signal
    // handler may.
    if unsafe { libc::sigaction(libc::SIGXCPU, &raw const action, std::ptr::null_mut()) } == -1 {
        return Err(last_error());
    }
    Ok(())
}

/// SIGXCPU: a real-time thread used up its time. The signal is the whole
/// process's, so it does not say which one. All of them become normal
/// threads: one missed would end the process at the hard limit.
///
/// Only atomics and plain system calls: nothing here allocates or locks.
extern "C" fn on_overrun(_signal: c_int) {
    // SAFETY: the calling thread's own errno, which lives as long as it does.
    let errno = unsafe { libc::__errno_location() };
    // SAFETY: as above. The interrupted code must find it as it was.
    let saved = unsafe { *errno };
    OVERRUNS.fetch_add(1, Ordering::AcqRel);
    // Also a thread that is not BlueCaster's own, such as PipeWire's
    let _ = set_policy(0, libc::SCHED_OTHER, 0);
    for place in &RAISED {
        let thread = place.load(Ordering::Acquire);
        if thread != 0 {
            let _ = set_policy(thread, libc::SCHED_OTHER, 0);
        }
    }
    // The kernel moves the soft limit up with each signal
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `limit` is valid for both calls: the first fills it in, the
    // second reads it.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_RTTIME, &raw mut limit) == 0 {
            limit.rlim_cur = SOFT_LIMIT.load(Ordering::Acquire).min(limit.rlim_max);
            libc::setrlimit(libc::RLIMIT_RTTIME, &raw const limit);
        }
        *errno = saved;
    }
}
