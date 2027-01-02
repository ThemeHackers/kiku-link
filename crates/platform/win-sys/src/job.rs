//! A process that never outlives whoever started it, with everything it
//! starts itself: a job object that Windows ends when its handle closes,
//! also when the starting process is killed.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
};

/// A started process that ends when this is dropped, with the processes it
/// started
#[derive(Debug)]
pub struct Tied {
    child: Child,
    /// None once closed ([`Tied`]'s drop)
    job: Option<OwnedHandle>,
}

impl Tied {
    /// Ties `child`, just started, to this process. A process that `child`
    /// started before this call is not in the job. If the job cannot be
    /// made, `child` is ended.
    pub fn new(mut child: Child) -> io::Result<Tied> {
        match job_of(&child) {
            Ok(job) => Ok(Tied { child, job: Some(job) }),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(e)
            }
        }
    }
}

fn job_of(child: &Child) -> io::Result<OwnedHandle> {
    // SAFETY: no attributes and no name; the new handle is owned from here
    // and closed nowhere else.
    let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, None)?.0) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: a valid job handle, and the structure this class takes with
    // its size.
    unsafe {
        SetInformationJobObject(
            HANDLE(job.as_raw_handle()),
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        )?;
    }
    // SAFETY: both handles are open for the whole call.
    unsafe { AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle()))? };
    Ok(job)
}

impl std::ops::Deref for Tied {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}

impl std::ops::DerefMut for Tied {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

impl Drop for Tied {
    fn drop(&mut self) {
        // Its last handle: Windows ends the processes
        drop(self.job.take());
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    #[test]
    fn what_a_tied_process_started_ends_with_it() {
        // cmd.exe starts ping, which runs on when only cmd.exe is killed.
        // CREATE_NO_WINDOW: no terminal window pops up on the desktop
        let mut tied = Tied::new(
            Command::new("cmd")
                .creation_flags(0x0800_0000)
                .args(["/C", "ping -n 60 127.0.0.1"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
        .unwrap();
        let mut out = std::io::BufReader::new(tied.stdout.take().unwrap());
        // Its first line, in the PC's language and code page
        assert!(out.read_until(b'\n', &mut Vec::new()).unwrap() > 0, "ping says something");
        let started = crate::process::processes().unwrap();
        let of_cmd: Vec<u32> = started.iter().filter(|p| p.parent_pid == tied.id()).map(|p| p.pid).collect();
        let watches: Vec<_> = of_cmd.iter().filter_map(|&p| crate::process::ProcessWatch::open(p)).collect();
        assert!(!watches.is_empty(), "cmd.exe started ping");
        drop(tied);
        // Its output ends once every process that held it is gone
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut out, &mut rest).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !watches.iter().all(crate::process::ProcessWatch::exited) {
            assert!(std::time::Instant::now() < until, "ping outlived cmd.exe");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
