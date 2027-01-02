//! What this process costs (quick calls into the kernel, as they are made
//! while audio plays), and how macOS may slow it down.

use std::mem;
use std::sync::Once;
use std::time::Duration;

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

/// CPU time of all threads so far, in the kernel too
pub fn cpu_time() -> Option<Duration> {
    // SAFETY: the structure holds numbers only, so all zeros are valid
    let mut usage: libc::rusage = unsafe { mem::zeroed() };
    // SAFETY: a valid out pointer
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return None;
    }
    let time = |t: libc::timeval| {
        Some(Duration::from_secs(t.tv_sec.try_into().ok()?) + Duration::from_micros(t.tv_usec.try_into().ok()?))
    };
    Some(time(usage.ru_utime)? + time(usage.ru_stime)?)
}

/// How many threads there are
pub fn threads() -> Option<u32> {
    // SAFETY: the structure holds numbers only, so all zeros are valid
    let mut info: libc::proc_taskinfo = unsafe { mem::zeroed() };
    let size = i32::try_from(size_of::<libc::proc_taskinfo>()).ok()?;
    // SAFETY: the buffer is the structure of this flavor, given with its size
    let written =
        unsafe { libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, (&raw mut info).cast(), size) };
    // The kernel returns how much it wrote, 0 for an error
    (written == size).then(|| info.pti_threadnum.try_into().ok()).flatten()
}

/// The path of the program that process `pid` runs; None if the kernel does
/// not tell, as for a process that has ended
pub fn path_of(pid: u32) -> Option<String> {
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the kernel writes at most the size given, the length of `path`
    let written = unsafe { libc::proc_pidpath(pid.try_into().ok()?, path.as_mut_ptr().cast(), path.len() as u32) };
    // The length of the path, 0 for an error
    let path = path.get(..usize::try_from(written).ok()?)?;
    std::str::from_utf8(path).ok().filter(|p| !p.is_empty()).map(str::to_owned)
}

/// The file name of the program that process `pid` runs, not its path; None
/// if the kernel does not tell
pub fn program_of(pid: u32) -> Option<String> {
    let path = path_of(pid)?;
    path.rsplit('/').next().filter(|name| !name.is_empty()).map(str::to_owned)
}

/// The start of a process, which tells it from a later one with its number
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Started {
    /// The process that started it, or the one that took it over (1)
    pub parent: u32,
    /// In seconds and microseconds of the clock on the wall
    pub at: (u64, u64),
}

/// When and by which process `pid` was started; None for one that has ended,
/// also while its parent has not noticed, and for another user's
pub fn started(pid: u32) -> Option<Started> {
    // SAFETY: the structure holds numbers only, so all zeros are valid
    let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
    let size = i32::try_from(size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: the buffer is the structure of this flavor, given with its size
    let written =
        unsafe { libc::proc_pidinfo(pid.try_into().ok()?, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    let runs = written == size && info.pbi_status != libc::SZOMB;
    runs.then_some(Started { parent: info.pbi_ppid, at: (info.pbi_start_tvsec, info.pbi_start_tvusec) })
}

/// What [`run_at_full_speed`] tells macOS that this process does: work the
/// user asked for, whose timers must be on time. Without the sleep part of
/// `UserInitiated`: the Mac may still go to sleep when nobody uses it.
const FULL_SPEED: NSActivityOptions =
    NSActivityOptions::UserInitiatedAllowingIdleSystemSleep.union(NSActivityOptions::LatencyCritical);

/// Opts this process out of App Nap and of timer coalescing until it ends.
/// Later calls change nothing.
///
/// Not run on a Mac yet: that macOS then leaves a process without a window
/// alone is Apple's documentation, not a measurement.
pub fn run_at_full_speed() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        autoreleasepool(|_| {
            // `pmset -g assertions` and Activity Monitor may show the reason
            let reason = NSString::from_str("Bluetooth audio");
            let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(FULL_SPEED, &reason);
            // The activity ends when its object is released: never
            mem::forget(activity);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn full_speed_lets_the_mac_sleep() {
        assert!(!FULL_SPEED.contains(NSActivityOptions::IdleSystemSleepDisabled));
        assert!(!FULL_SPEED.contains(NSActivityOptions::IdleDisplaySleepDisabled));
        assert!(FULL_SPEED.contains(NSActivityOptions::LatencyCritical));
        run_at_full_speed();
        run_at_full_speed();
    }

    #[test]
    fn a_process_is_known_by_its_program() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(program_of(std::process::id()).as_deref(), exe.file_name().and_then(|n| n.to_str()));
        assert_eq!(program_of(u32::MAX), None);
        assert!(path_of(std::process::id()).is_some_and(|p| p.starts_with('/')));
    }

    #[test]
    fn a_process_that_ended_has_no_start() {
        let me = started(std::process::id()).unwrap();
        assert_eq!(started(std::process::id()), Some(me));
        let mut child = std::process::Command::new("/bin/sleep").arg("60").spawn().unwrap();
        assert_eq!(started(child.id()).unwrap().parent, std::process::id());
        child.kill().unwrap();
        // Until the wait below its number is taken
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while started(child.id()).is_some() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(started(child.id()), None);
        child.wait().unwrap();
    }

    #[test]
    fn work_costs_time() {
        let before = cpu_time().unwrap();
        while cpu_time().unwrap() < before + Duration::from_millis(5) {
            std::hint::spin_loop();
        }
    }

    /// Other tests start and end threads of their own meanwhile, so the
    /// count is only compared with those that are surely there
    #[test]
    fn threads_are_counted() {
        let ends: Vec<_> = (0..8)
            .map(|_| {
                let (end, wait) = mpsc::channel::<()>();
                std::thread::spawn(move || wait.recv());
                end
            })
            .collect();
        assert!(threads().unwrap() > 8);
        drop(ends);
    }
}
