//! The scheduling of the threads that carry audio. A thread asks as it
//! starts, and [`PriorityGuard::raise`] takes the first of these that works:
//!
//! 1. a real-time priority from RealtimeKit, which desktops have;
//! 2. a real-time priority set directly: for root, or where the user's limit
//!    (`ulimit -r`) allows it;
//! 3. a nice level below 0 from RealtimeKit;
//! 4. such a nice level set directly (`ulimit -e`).
//!
//! Without any of them the thread stays a normal one.
//!
//! The real-time priorities are low ones: above every normal thread, and
//! below the sound server (often 88) and the kernel's interrupt threads (50).
//! `sched` guards against a real-time thread that never pauses.
//!
//! The priority belongs to the calling thread, so the guard is not `Send`.

use std::ffi::c_int;
use std::fmt;
use std::marker::PhantomData;
use std::time::Duration;

use rustix::io::Errno;

use crate::realtime_kit::{self, Limits};
use crate::sched;

/// The nice level asked for where no real-time priority is to be had
const NICE: i32 = -11;

/// What a thread does, which decides its priority. The order is that of
/// Windows' "Pro Audio" and "Audio".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Every packet passes through it: encoding, the Bluetooth stack, the
    /// adapter's transfers
    ProAudio,
    /// Delivers captured or generated audio, with a buffer behind it
    Audio,
    /// The PC audio link: waits for the network, and also does key exchange,
    /// which takes longer than a real-time thread should. Only a nice level.
    Link,
}

impl Level {
    fn realtime_priority(self) -> Option<u32> {
        match self {
            // The most RealtimeKit grants unless it is configured otherwise
            Level::ProAudio => Some(20),
            Level::Audio => Some(15),
            Level::Link => None,
        }
    }
}

/// What a thread got
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granted {
    RealTime {
        priority: u32,
        /// By RealtimeKit
        kit: bool,
    },
    Nice {
        level: i32,
        /// By RealtimeKit
        kit: bool,
    },
    /// The thread had a real-time priority already, such as from `chrt`, and
    /// keeps it
    Already,
}

impl fmt::Display for Granted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let through = |kit| if kit { " through RealtimeKit" } else { "" };
        match *self {
            Granted::RealTime { priority, kit } => write!(f, "real-time priority {priority}{}", through(kit)),
            Granted::Nice { level, kit } => write!(f, "nice level {level}{}", through(kit)),
            Granted::Already => f.write_str("real-time priority from before"),
        }
    }
}

/// Why one way did not work
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The system's D-Bus cannot be reached
    NoBus,
    /// RealtimeKit is not on the D-Bus and cannot be started
    NotInstalled,
    NoAnswer,
    /// RealtimeKit said no: not this user, or too many threads
    Refused,
    /// The kernel said no
    Errno(i32),
}

impl From<Errno> for Refusal {
    fn from(e: Errno) -> Refusal {
        Refusal::Errno(e.raw_os_error())
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Refusal::NoBus => f.write_str("no system D-Bus"),
            Refusal::NotInstalled => f.write_str("not installed"),
            Refusal::NoAnswer => f.write_str("no answer"),
            Refusal::Refused => f.write_str("refused"),
            Refusal::Errno(libc::EPERM | libc::EACCES) => f.write_str("not permitted"),
            Refusal::Errno(errno) => write!(f, "error {errno}"),
        }
    }
}

/// No way worked. What was tried, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotRaised {
    pub kit: Refusal,
    /// None: the thread is not to be real-time
    pub direct: Option<Refusal>,
    pub nice: Refusal,
}

impl fmt::Display for NotRaised {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RealtimeKit: {}", self.kit)?;
        if let Some(direct) = self.direct {
            write!(f, "; real-time priority: {direct}")?;
        }
        write!(f, "; nice level: {}", self.nice)
    }
}

impl std::error::Error for NotRaised {}

/// The calling thread's higher priority. Dropping it makes the thread a
/// normal one again.
#[derive(Debug)]
pub struct PriorityGuard {
    granted: Granted,
    thread: i32,
    policy_before: c_int,
    nice_before: i32,
    overruns_before: u32,
    not_send: PhantomData<*const ()>,
}

impl PriorityGuard {
    /// Raises the calling thread. May take a few ms, and up to 2 s if the
    /// system's D-Bus hangs: call it as the thread starts, not while it works.
    pub fn raise(level: Level) -> Result<PriorityGuard, NotRaised> {
        let (thread, policy_before, nice_before) = (sched::thread_id(), sched::policy(), sched::nice());
        let overruns_before = sched::overruns();
        // Before the thread is raised, so there is no moment without it
        sched::watch(thread);
        let raised = raise(&ThisThread(thread), level);
        if matches!(raised, Ok(Granted::Already) | Err(_)) {
            sched::unwatch(thread);
        }
        let granted = raised?;
        Ok(PriorityGuard { granted, thread, policy_before, nice_before, overruns_before, not_send: PhantomData })
    }

    pub fn granted(&self) -> Granted {
        self.granted
    }
}

impl Drop for PriorityGuard {
    fn drop(&mut self) {
        if self.granted == Granted::Already {
            return;
        }
        sched::unwatch(self.thread);
        if matches!(self.granted, Granted::RealTime { .. }) && sched::overruns() != self.overruns_before {
            let name = std::thread::current().name().unwrap_or("?").to_owned();
            tracing::warn!(
                "{name}: lost its real-time priority, as a thread used the CPU for too long without a pause"
            );
        }
        // Lowering is always allowed. Should it fail, the thread keeps the
        // priority until it ends.
        let _ = sched::set_normal(self.policy_before);
        let _ = sched::set_nice(self.nice_before);
    }
}

/// The ways to a priority, for the calling thread
trait Scheduler {
    fn is_realtime(&self) -> bool;
    fn kit_limits(&self) -> Result<Limits, Refusal>;
    fn kit_realtime(&self, priority: u32) -> Result<(), Refusal>;
    fn kit_nice(&self, level: i32) -> Result<(), Refusal>;
    /// Must work before either call that makes the thread real-time
    fn limit_runtime(&self, hard: Option<Duration>) -> Result<(), Refusal>;
    fn realtime_limit(&self) -> u32;
    fn set_realtime(&self, priority: u32) -> Result<(), Refusal>;
    fn nice(&self) -> i32;
    fn nice_limit(&self) -> i32;
    fn set_nice(&self, level: i32) -> Result<(), Refusal>;
}

struct ThisThread(i32);

impl Scheduler for ThisThread {
    fn is_realtime(&self) -> bool {
        sched::is_realtime(sched::policy())
    }

    fn kit_limits(&self) -> Result<Limits, Refusal> {
        realtime_kit::limits()
    }

    fn kit_realtime(&self, priority: u32) -> Result<(), Refusal> {
        realtime_kit::make_realtime(self.0, priority)
    }

    fn kit_nice(&self, level: i32) -> Result<(), Refusal> {
        realtime_kit::make_high_priority(self.0, level)
    }

    fn limit_runtime(&self, hard: Option<Duration>) -> Result<(), Refusal> {
        Ok(sched::limit_runtime(hard)?)
    }

    fn realtime_limit(&self) -> u32 {
        sched::realtime_limit()
    }

    fn set_realtime(&self, priority: u32) -> Result<(), Refusal> {
        Ok(sched::set_realtime(priority)?)
    }

    fn nice(&self) -> i32 {
        sched::nice()
    }

    fn nice_limit(&self) -> i32 {
        sched::nice_limit()
    }

    /// The threads this one starts do not get the level: the policy, which
    /// stays a normal one, carries that flag
    fn set_nice(&self, level: i32) -> Result<(), Refusal> {
        sched::set_nice(level)?;
        Ok(sched::set_normal(sched::policy())?)
    }
}

fn raise(thread: &impl Scheduler, level: Level) -> Result<Granted, NotRaised> {
    if thread.is_realtime() {
        return Ok(Granted::Already);
    }
    let limits = thread.kit_limits();
    let mut kit = limits.err();
    let mut direct = None;
    if let Some(wanted) = level.realtime_priority() {
        if let Ok(limits) = limits {
            match kit_realtime(thread, wanted, limits) {
                Ok(granted) => return Ok(granted),
                Err(e) => kit = Some(e),
            }
        }
        match direct_realtime(thread, wanted) {
            Ok(granted) => return Ok(granted),
            Err(e) => direct = Some(e),
        }
    }
    if thread.nice() <= NICE {
        return Ok(Granted::Nice { level: thread.nice(), kit: false });
    }
    if let Ok(limits) = limits {
        let level = NICE.max(limits.min_nice);
        match thread.kit_nice(level) {
            Ok(()) => return Ok(Granted::Nice { level, kit: true }),
            Err(e) => kit = Some(e),
        }
    }
    direct_nice(thread).map_err(|nice| NotRaised { kit: kit.unwrap_or(Refusal::Refused), direct, nice })
}

fn kit_realtime(thread: &impl Scheduler, wanted: u32, limits: Limits) -> Result<Granted, Refusal> {
    let priority = wanted.min(limits.max_priority.try_into().unwrap_or(0));
    if priority == 0 || limits.max_runtime.is_zero() {
        return Err(Refusal::Refused);
    }
    thread.limit_runtime(Some(limits.max_runtime))?;
    thread.kit_realtime(priority)?;
    Ok(Granted::RealTime { priority, kit: true })
}

/// The priority wanted, which a privilege allows whatever the user's limit,
/// or else what that limit allows
fn direct_realtime(thread: &impl Scheduler, wanted: u32) -> Result<Granted, Refusal> {
    thread.limit_runtime(None)?;
    let granted = |priority| Granted::RealTime { priority, kit: false };
    thread.set_realtime(wanted).map(|()| granted(wanted)).or_else(|e| {
        let limit = thread.realtime_limit();
        if limit == 0 || limit >= wanted {
            return Err(e);
        }
        thread.set_realtime(limit).map(|()| granted(limit))
    })
}

/// As [`direct_realtime`]
fn direct_nice(thread: &impl Scheduler) -> Result<Granted, Refusal> {
    let granted = |level| Granted::Nice { level, kit: false };
    thread.set_nice(NICE).map(|()| granted(NICE)).or_else(|e| {
        let limit = thread.nice_limit();
        if limit >= thread.nice() || limit <= NICE {
            return Err(e);
        }
        thread.set_nice(limit).map(|()| granted(limit))
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const NOT_PERMITTED: Refusal = Refusal::Errno(libc::EPERM);
    const DESKTOP: Limits = Limits { max_priority: 20, min_nice: -15, max_runtime: Duration::from_millis(200) };

    /// A system, and what was tried on it
    struct Fake {
        realtime: bool,
        kit: Result<Limits, Refusal>,
        /// What RealtimeKit answers to a real-time priority, and to a level
        kit_answers: [Result<(), Refusal>; 2],
        runtime: Result<(), Refusal>,
        root: bool,
        realtime_limit: u32,
        nice: i32,
        nice_limit: i32,
        tried: RefCell<Vec<String>>,
    }

    /// A user without any permission, and without RealtimeKit
    fn bare() -> Fake {
        Fake {
            realtime: false,
            kit: Err(Refusal::NoBus),
            kit_answers: [Ok(()), Ok(())],
            runtime: Ok(()),
            root: false,
            realtime_limit: 0,
            nice: 0,
            nice_limit: 20,
            tried: RefCell::default(),
        }
    }

    impl Fake {
        fn raise(&self, level: Level) -> (Result<Granted, NotRaised>, Vec<String>) {
            (raise(self, level), self.tried.take())
        }

        fn tried(&self, what: String) {
            self.tried.borrow_mut().push(what);
        }
    }

    impl Scheduler for Fake {
        fn is_realtime(&self) -> bool {
            self.realtime
        }

        fn kit_limits(&self) -> Result<Limits, Refusal> {
            self.kit
        }

        fn kit_realtime(&self, priority: u32) -> Result<(), Refusal> {
            self.tried(format!("kit rt {priority}"));
            self.kit_answers[0]
        }

        fn kit_nice(&self, level: i32) -> Result<(), Refusal> {
            self.tried(format!("kit nice {level}"));
            self.kit_answers[1]
        }

        fn limit_runtime(&self, hard: Option<Duration>) -> Result<(), Refusal> {
            self.tried(hard.map_or("limit".into(), |h| format!("limit {}", h.as_millis())));
            self.runtime
        }

        fn realtime_limit(&self) -> u32 {
            self.realtime_limit
        }

        fn set_realtime(&self, priority: u32) -> Result<(), Refusal> {
            self.tried(format!("rt {priority}"));
            if self.root || priority <= self.realtime_limit { Ok(()) } else { Err(NOT_PERMITTED) }
        }

        fn nice(&self) -> i32 {
            self.nice
        }

        fn nice_limit(&self) -> i32 {
            self.nice_limit
        }

        fn set_nice(&self, level: i32) -> Result<(), Refusal> {
            self.tried(format!("nice {level}"));
            if self.root || level >= self.nice_limit { Ok(()) } else { Err(NOT_PERMITTED) }
        }
    }

    #[test]
    fn a_desktop_user_gets_it_from_realtimekit() {
        let desktop = Fake { kit: Ok(DESKTOP), ..bare() };
        let (granted, tried) = desktop.raise(Level::ProAudio);
        assert_eq!(granted, Ok(Granted::RealTime { priority: 20, kit: true }));
        // The limit on the CPU time comes first
        assert_eq!(tried, ["limit 200", "kit rt 20"]);
        assert_eq!(granted.unwrap().to_string(), "real-time priority 20 through RealtimeKit");
        assert_eq!(desktop.raise(Level::Audio).0, Ok(Granted::RealTime { priority: 15, kit: true }));
    }

    #[test]
    fn realtimekits_limits_are_kept() {
        let strict = Limits { max_priority: 5, min_nice: -4, ..DESKTOP };
        let fake = Fake { kit: Ok(strict), kit_answers: [Err(Refusal::Refused), Ok(())], ..bare() };
        let (granted, tried) = fake.raise(Level::ProAudio);
        assert_eq!(granted, Ok(Granted::Nice { level: -4, kit: true }));
        assert_eq!(tried, ["limit 200", "kit rt 5", "limit", "rt 20", "kit nice -4"]);
        // One that grants no real-time priority is not asked for one
        let none = Fake { kit: Ok(Limits { max_priority: 0, ..DESKTOP }), ..bare() };
        assert_eq!(none.raise(Level::ProAudio).1, ["limit", "rt 20", "kit nice -11"]);
    }

    #[test]
    fn without_realtimekit_it_is_set_directly() {
        let root = Fake { root: true, ..bare() };
        let (granted, tried) = root.raise(Level::ProAudio);
        assert_eq!(granted, Ok(Granted::RealTime { priority: 20, kit: false }));
        assert_eq!(tried, ["limit", "rt 20"]);
        // A user with a limit below what is wanted gets the limit
        let user = Fake { realtime_limit: 7, ..bare() };
        let (granted, tried) = user.raise(Level::ProAudio);
        assert_eq!(granted, Ok(Granted::RealTime { priority: 7, kit: false }));
        assert_eq!(tried, ["limit", "rt 20", "rt 7"]);
    }

    #[test]
    fn a_nice_level_comes_last() {
        let user = Fake { nice_limit: -5, ..bare() };
        let (granted, tried) = user.raise(Level::ProAudio);
        assert_eq!(granted, Ok(Granted::Nice { level: -5, kit: false }));
        assert_eq!(tried, ["limit", "rt 20", "nice -11", "nice -5"]);
        // Not a level that would lower the priority
        let lowered = Fake { nice_limit: 5, ..bare() };
        assert_eq!(lowered.raise(Level::ProAudio).1, ["limit", "rt 20", "nice -11"]);
        // The program was started with a better one
        let started = Fake { nice: -15, ..bare() };
        assert_eq!(started.raise(Level::ProAudio).0, Ok(Granted::Nice { level: -15, kit: false }));
    }

    #[test]
    fn a_refusal_names_every_way() {
        let (granted, _) = bare().raise(Level::ProAudio);
        let refused = granted.unwrap_err().to_string();
        assert_eq!(
            refused,
            "RealtimeKit: no system D-Bus; real-time priority: not permitted; nice level: not permitted"
        );
        let kit = Err(Refusal::Refused);
        let (granted, _) = Fake { kit: Ok(DESKTOP), kit_answers: [kit, kit], ..bare() }.raise(Level::ProAudio);
        assert_eq!(granted.unwrap_err().kit, Refusal::Refused);
    }

    #[test]
    fn the_pc_audio_link_is_never_real_time() {
        let root = Fake { root: true, ..bare() };
        assert_eq!(
            root.raise(Level::Link),
            (Ok(Granted::Nice { level: -11, kit: false }), vec!["nice -11".to_owned()])
        );
        let desktop = Fake { kit: Ok(DESKTOP), ..bare() };
        assert_eq!(desktop.raise(Level::Link).1, ["kit nice -11"]);
    }

    /// Without the guard against a thread that never pauses, none is made
    /// real-time
    #[test]
    fn no_real_time_without_the_limit() {
        let fake = Fake { kit: Ok(DESKTOP), runtime: Err(Refusal::Errno(libc::EBUSY)), root: true, ..bare() };
        let (granted, tried) = fake.raise(Level::ProAudio);
        assert_eq!(granted, Ok(Granted::Nice { level: -11, kit: true }));
        assert_eq!(tried, ["limit 200", "limit", "kit nice -11"]);
    }

    #[test]
    fn a_real_time_thread_keeps_its_priority() {
        assert_eq!(Fake { realtime: true, ..bare() }.raise(Level::ProAudio), (Ok(Granted::Already), vec![]));
    }
}
