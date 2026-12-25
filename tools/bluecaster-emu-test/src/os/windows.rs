use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PROCESS_TERMINATE: u32 = 0x0001;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const JOB_BASIC_PROCESS_ID_LIST: i32 = 3;
const JOB_EXTENDED_LIMIT_INFORMATION: i32 = 9;
const JOB_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
/// Without a user interface: a question would hang the test
const CRYPTPROTECT_UI_FORBIDDEN: u32 = 1;

/// JOBOBJECT_EXTENDED_LIMIT_INFORMATION
#[repr(C)]
#[derive(Default)]
struct ExtendedLimits {
    per_process_user_time: i64,
    per_job_user_time: i64,
    limit_flags: u32,
    minimum_working_set: usize,
    maximum_working_set: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
    io_counters: [u64; 6],
    process_memory: usize,
    job_memory: usize,
    peak_process_memory: usize,
    peak_job_memory: usize,
}

/// JOBOBJECT_BASIC_PROCESS_ID_LIST with room for more than a case starts
#[repr(C)]
struct ProcessIds {
    assigned: u32,
    listed: u32,
    ids: [usize; 256],
}

/// DATA_BLOB
#[repr(C)]
struct Blob {
    size: u32,
    data: *mut u8,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> RawHandle;
    fn SetInformationJobObject(job: RawHandle, class: i32, info: *const c_void, size: u32) -> i32;
    fn QueryInformationJobObject(job: RawHandle, class: i32, info: *mut c_void, size: u32, used: *mut u32) -> i32;
    fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
    fn TerminateJobObject(job: RawHandle, exit_code: u32) -> i32;
    fn OpenProcess(access: u32, inherit: i32, id: u32) -> RawHandle;
    fn TerminateProcess(process: RawHandle, exit_code: u32) -> i32;
    fn QueryFullProcessImageNameW(process: RawHandle, flags: u32, name: *mut u16, size: *mut u32) -> i32;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptUnprotectData(
        data: *const Blob,
        description: *mut *mut u16,
        entropy: *const Blob,
        reserved: *mut c_void,
        prompt: *const c_void,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// The processes of a case, with those they start themselves: a job that
/// Windows ends when its handle closes, also when the test runner crashes
pub struct Group {
    job: OwnedHandle,
}

impl Group {
    pub fn new() -> io::Result<Group> {
        // SAFETY: both pointers may be null: no name, default security
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new handle that nothing else owns
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let limits = ExtendedLimits { limit_flags: JOB_LIMIT_KILL_ON_JOB_CLOSE, ..Default::default() };
        // SAFETY: `limits` has the layout of this class, and its size is given
        check(unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JOB_EXTENDED_LIMIT_INFORMATION,
                (&raw const limits).cast(),
                size_of::<ExtendedLimits>() as u32,
            )
        })?;
        Ok(Group { job })
    }

    /// Starts a program of the group, without a console window
    pub fn spawn(&self, command: &mut Command) -> io::Result<Child> {
        let mut child = command.creation_flags(CREATE_NO_WINDOW).spawn()?;
        // SAFETY: both handles are open: the group and the child own them
        let added = check(unsafe { AssignProcessToJobObject(self.job.as_raw_handle(), child.as_raw_handle()) });
        // A process that has ended cannot be added, and need not be
        if let Err(e) = added
            && child.try_wait()?.is_none()
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        Ok(child)
    }

    /// What still runs of the group
    pub fn left(&self) -> Vec<String> {
        let mut list = ProcessIds { assigned: 0, listed: 0, ids: [0; 256] };
        // SAFETY: `list` has the layout of this class, and its size is given.
        // With more processes than fit, the call fails after filling it
        unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JOB_BASIC_PROCESS_ID_LIST,
                (&raw mut list).cast(),
                size_of::<ProcessIds>() as u32,
                std::ptr::null_mut(),
            )
        };
        let ids = list.ids.iter().take(list.listed as usize);
        ids.filter_map(|&id| Some((process_name(id as u32)?, id)))
            // The console Windows gives a program: it goes with the program
            .filter(|(name, _)| !name.eq_ignore_ascii_case("conhost.exe"))
            .map(|(name, id)| format!("{name} (process {id})"))
            .collect()
    }

    pub fn kill_all(&self) {
        // SAFETY: the job's handle is open
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
    }
}

fn open(id: u32, access: u32) -> io::Result<OwnedHandle> {
    // SAFETY: takes no pointer
    let handle = unsafe { OpenProcess(access, 0, id) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle that nothing else owns
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// The file name of a running process; None once it has ended
fn process_name(id: u32) -> Option<String> {
    let process = open(id, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut name = [0u16; 1024];
    let mut size = name.len() as u32;
    // SAFETY: `name` has room for `size` characters
    check(unsafe { QueryFullProcessImageNameW(process.as_raw_handle(), 0, name.as_mut_ptr(), &mut size) }).ok()?;
    let path = String::from_utf16_lossy(&name[..size as usize]);
    Some(path.rsplit('\\').next().unwrap_or(&path).to_string())
}

/// Ends a process by its number
pub fn kill(id: u32) -> io::Result<()> {
    let process = open(id, PROCESS_TERMINATE)?;
    // SAFETY: the handle is open, with the right to end the process
    check(unsafe { TerminateProcess(process.as_raw_handle(), 1) })
}

/// Asks a program to end. Windows has no way to ask one without a window
pub fn terminate(child: &mut Child) {
    let _ = child.kill();
}

/// A file of the pairing folder: encrypted for the Windows user (win-sys
/// dpapi.rs: "BCDPAPI1" and a DPAPI blob), or plain text as older builds
/// wrote it. Empty if there is none
pub fn read_secret(path: &Path) -> Result<Vec<u8>, String> {
    let Ok(mut data) = std::fs::read(path) else { return Ok(Vec::new()) };
    let magic = b"BCDPAPI1";
    if !data.starts_with(magic) {
        return Ok(data);
    }
    data.drain(..magic.len());
    let mut entropy = b"BlueCaster pairing keys".to_vec();
    let source = Blob { size: data.len() as u32, data: data.as_mut_ptr() };
    let entropy = Blob { size: entropy.len() as u32, data: entropy.as_mut_ptr() };
    let mut out = Blob { size: 0, data: std::ptr::null_mut() };
    // SAFETY: `source` and `entropy` point to vectors that live until the end
    // of the function and are only read; the other pointers may be null
    let done = unsafe {
        CryptUnprotectData(
            &source,
            std::ptr::null_mut(),
            &entropy,
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    };
    check(done).map_err(|e| format!("{}: cannot be decrypted ({e})", path.display()))?;
    // SAFETY: Windows allocated `size` bytes there
    let plain = unsafe { std::slice::from_raw_parts(out.data, out.size as usize) }.to_vec();
    // SAFETY: allocated by CryptUnprotectData for the caller to free, once
    unsafe { LocalFree(out.data.cast()) };
    Ok(plain)
}
