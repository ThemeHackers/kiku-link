//! What this process costs. Quick calls into the kernel, as they are made
//! while audio plays.

use std::mem;
use std::time::Duration;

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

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
