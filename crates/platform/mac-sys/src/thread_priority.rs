//! The scheduling of the threads that carry audio. macOS has two ways:
//!
//! - [`RealTimeGuard`]: the Mach time constraint policy, which Core Audio's
//!   own threads run with. The thread says how often it works, for how long
//!   and by when it must be done, and runs ahead of every normal thread. For
//!   a thread that does a short piece of work for each audio block.
//! - [`UserInteractiveGuard`]: the highest quality of service class. The
//!   thread still shares the CPU with others by priority. For a thread whose
//!   work has no such limit.
//!
//! Both belong to the calling thread, so the guards are not `Send`.

use std::ffi::c_int;
use std::marker::PhantomData;
use std::time::Duration;

use libc::qos_class_t;
use mach2::kern_return::KERN_SUCCESS;
use mach2::mach_time::mach_timebase_info;
use mach2::mach_types::thread_t;
use mach2::thread_policy::{
    THREAD_STANDARD_POLICY, THREAD_STANDARD_POLICY_COUNT, THREAD_TIME_CONSTRAINT_POLICY,
    THREAD_TIME_CONSTRAINT_POLICY_COUNT, thread_policy_get, thread_policy_set, thread_time_constraint_policy,
};

use crate::Error;

/// How often an audio thread has work: BlueCaster's sources and encoders go
/// in blocks of about 10 ms
const PERIOD: Duration = Duration::from_millis(10);
/// The CPU time the work of one block takes at most. More than any thread
/// needs on a slow Mac; a thread that takes a little longer once is not
/// stopped.
const COMPUTATION: Duration = Duration::from_millis(2);
/// The time from waking to being done. Half a block, as a block passes
/// through several such threads one after the other.
const CONSTRAINT: Duration = Duration::from_millis(5);

fn mach(call: &'static str, code: c_int) -> Result<(), Error> {
    if code == KERN_SUCCESS { Ok(()) } else { Err(Error { call, code }) }
}

/// Real-time scheduling of the calling thread for blocks of audio. Dropping
/// it gives the thread its policy from before back.
#[derive(Debug)]
pub struct RealTimeGuard {
    /// None: it was a normal thread
    before: Option<thread_time_constraint_policy>,
    not_send: PhantomData<*const ()>,
}

impl RealTimeGuard {
    pub fn for_audio() -> Result<RealTimeGuard, Error> {
        let timebase = timebase()?;
        let policy = thread_time_constraint_policy {
            period: ticks(PERIOD, timebase),
            computation: ticks(COMPUTATION, timebase),
            constraint: ticks(CONSTRAINT, timebase),
            // Core Audio's threads may interrupt it
            preemptible: 1,
        };
        let before = time_constraint()?;
        set_time_constraint(policy)?;
        Ok(RealTimeGuard { before, not_send: PhantomData })
    }
}

impl Drop for RealTimeGuard {
    fn drop(&mut self) {
        // Nothing to do about a refusal: the thread keeps the priority
        let _ = match self.before {
            Some(policy) => set_time_constraint(policy),
            None => set_standard(),
        };
    }
}

/// The calling thread's Mach port. pthread owns it, so it is not released.
fn this_thread() -> thread_t {
    // SAFETY: pthread_self is always valid for the calling thread, and
    // pthread_mach_thread_np only reads the port kept in it.
    unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) }
}

/// The calling thread's time constraint; None if it has another policy
fn time_constraint() -> Result<Option<thread_time_constraint_policy>, Error> {
    let mut policy = thread_time_constraint_policy { period: 0, computation: 0, constraint: 0, preemptible: 0 };
    let mut count = THREAD_TIME_CONSTRAINT_POLICY_COUNT;
    // In: not the defaults, but what the thread has. Out: 1 if it has another
    // policy, and the defaults were filled in.
    let mut is_default = 0;
    // SAFETY: `policy` is the structure of this flavor and `count` its size
    // in integers; all three pointers are valid for the call.
    let code = unsafe {
        thread_policy_get(
            this_thread(),
            THREAD_TIME_CONSTRAINT_POLICY,
            (&raw mut policy).cast(),
            &mut count,
            &mut is_default,
        )
    };
    mach("thread_policy_get", code)?;
    Ok((is_default == 0).then_some(policy))
}

fn set_time_constraint(mut policy: thread_time_constraint_policy) -> Result<(), Error> {
    // SAFETY: `policy` is the structure of this flavor, given with its size
    // in integers. The kernel only reads it.
    let code = unsafe {
        thread_policy_set(
            this_thread(),
            THREAD_TIME_CONSTRAINT_POLICY,
            (&raw mut policy).cast(),
            THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        )
    };
    mach("thread_policy_set", code)
}

/// The policy a thread starts with: it shares the CPU
fn set_standard() -> Result<(), Error> {
    let mut no_data = 0;
    // SAFETY: this flavor has no data: with a count of 0 the kernel reads
    // nothing from the pointer, which is valid all the same.
    let code = unsafe {
        thread_policy_set(this_thread(), THREAD_STANDARD_POLICY, &raw mut no_data, THREAD_STANDARD_POLICY_COUNT)
    };
    mach("thread_policy_set", code)
}

/// The length of a tick of the Mach clock, in which the policy counts
fn timebase() -> Result<mach_timebase_info, Error> {
    let mut info = mach_timebase_info::default();
    // SAFETY: a valid out pointer
    let code = unsafe { mach2::mach_time::mach_timebase_info(&mut info) };
    mach("mach_timebase_info", code)?;
    Ok(info)
}

/// `time` in ticks of `timebase.numer / timebase.denom` nanoseconds
fn ticks(time: Duration, timebase: mach_timebase_info) -> u32 {
    let ticks = time.as_nanos() * u128::from(timebase.denom) / u128::from(timebase.numer.max(1));
    u32::try_from(ticks).unwrap_or(u32::MAX)
}

/// The "user interactive" quality of service class for the calling thread.
/// Dropping it gives the thread its class from before back.
#[derive(Debug)]
pub struct UserInteractiveGuard {
    class: qos_class_t,
    relative: c_int,
    not_send: PhantomData<*const ()>,
}

impl UserInteractiveGuard {
    /// Not for a thread that has or had a [`RealTimeGuard`]: setting a policy
    /// takes a thread out of the classes, and the system may refuse this then
    pub fn raise() -> Result<UserInteractiveGuard, Error> {
        let (class, relative) = quality_of_service()?;
        set_quality_of_service(qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)?;
        // A thread cannot be set back to "unspecified"; it runs as "default"
        let class = match class {
            qos_class_t::QOS_CLASS_UNSPECIFIED => qos_class_t::QOS_CLASS_DEFAULT,
            c => c,
        };
        Ok(UserInteractiveGuard { class, relative, not_send: PhantomData })
    }
}

impl Drop for UserInteractiveGuard {
    fn drop(&mut self) {
        // Nothing to do about a refusal: the thread keeps the priority
        let _ = set_quality_of_service(self.class, self.relative);
    }
}

fn set_quality_of_service(class: qos_class_t, relative: c_int) -> Result<(), Error> {
    // SAFETY: plain call for the calling thread; it checks both values
    let code = unsafe { libc::pthread_set_qos_class_self_np(class, relative) };
    if code == 0 { Ok(()) } else { Err(Error { call: "pthread_set_qos_class_self_np", code }) }
}

/// The calling thread's class and its priority within the class
fn quality_of_service() -> Result<(qos_class_t, c_int), Error> {
    let mut class = qos_class_t::QOS_CLASS_UNSPECIFIED;
    let mut relative = 0;
    // SAFETY: the calling thread is valid, and so are both out pointers. The
    // system only writes classes of <sys/qos.h>, all of which the type has.
    let code = unsafe { libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative) };
    if code == 0 { Ok((class, relative)) } else { Err(Error { call: "pthread_get_qos_class_np", code }) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each test changes the priority of a thread of its own
    fn on_a_thread(f: impl FnOnce() + Send + 'static) {
        std::thread::spawn(f).join().unwrap();
    }

    #[test]
    fn times_are_counted_in_the_clocks_ticks() {
        // An Intel Mac counts nanoseconds, Apple silicon 24 MHz
        assert_eq!(ticks(PERIOD, mach_timebase_info { numer: 1, denom: 1 }), 10_000_000);
        assert_eq!(ticks(PERIOD, mach_timebase_info { numer: 125, denom: 3 }), 240_000);
        assert_eq!(ticks(Duration::from_secs(3600), mach_timebase_info { numer: 1, denom: 1 }), u32::MAX);
    }

    #[test]
    fn a_thread_is_real_time_while_the_guard_lives() {
        on_a_thread(|| {
            assert!(time_constraint().unwrap().is_none());
            let guard = RealTimeGuard::for_audio().unwrap();
            let period = ticks(PERIOD, timebase().unwrap());
            assert_eq!(time_constraint().unwrap().map(|p| p.period), Some(period));
            drop(guard);
            assert!(time_constraint().unwrap().is_none());
        });
    }

    #[test]
    fn an_inner_guard_leaves_the_outer_ones_policy() {
        on_a_thread(|| {
            let _outer = RealTimeGuard::for_audio().unwrap();
            drop(RealTimeGuard::for_audio().unwrap());
            assert!(time_constraint().unwrap().is_some());
        });
    }

    #[test]
    fn a_thread_is_user_interactive_while_the_guard_lives() {
        on_a_thread(|| {
            let guard = UserInteractiveGuard::raise().unwrap();
            assert_eq!(quality_of_service().unwrap().0 as u32, qos_class_t::QOS_CLASS_USER_INTERACTIVE as u32);
            drop(guard);
            assert_ne!(quality_of_service().unwrap().0 as u32, qos_class_t::QOS_CLASS_USER_INTERACTIVE as u32);
        });
    }
}
