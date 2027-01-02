//! Processes: find one by executable name (Toolhelp), tell when one has
//! exited, read an executable's description, and the Windows build number.
//!
//! Used by Application capture mode (per-process loopback), which follows an
//! app by its executable name and attaches again when it is restarted.

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetCurrentProcessId, GetPriorityClass,
    GetProcessTimes, HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, OpenProcess, OpenProcessToken,
    PROCESS_CREATION_FLAGS, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, REALTIME_PRIORITY_CLASS, SetPriorityClass,
    SetProcessWorkingSetSize, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{PCWSTR, PWSTR, s, w};

fn current_class() -> PROCESS_CREATION_FLAGS {
    // SAFETY: the current process pseudo-handle is always valid.
    PROCESS_CREATION_FLAGS(unsafe { GetPriorityClass(GetCurrentProcess()) })
}

/// The process's priority class by its name in Task Manager, including any
/// limit imposed by the OS
pub fn priority_class() -> &'static str {
    match current_class() {
        REALTIME_PRIORITY_CLASS => "Realtime",
        HIGH_PRIORITY_CLASS => "High",
        ABOVE_NORMAL_PRIORITY_CLASS => "Above normal",
        NORMAL_PRIORITY_CLASS => "Normal",
        BELOW_NORMAL_PRIORITY_CLASS => "Below normal",
        IDLE_PRIORITY_CLASS => "Low",
        _ => "Unknown",
    }
}

/// The classes in their order (their values are not)
fn rank(class: PROCESS_CREATION_FLAGS) -> u8 {
    match class {
        REALTIME_PRIORITY_CLASS => 5,
        HIGH_PRIORITY_CLASS => 4,
        ABOVE_NORMAL_PRIORITY_CLASS => 3,
        BELOW_NORMAL_PRIORITY_CLASS => 1,
        IDLE_PRIORITY_CLASS => 0,
        _ => 2,
    }
}

/// A priority class to ask Windows for
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boost {
    AboveNormal,
    High,
    /// Windows grants High instead without the privilege
    Realtime,
}

/// This process's raised priority. Remembers the original class across
/// changes, to put it back.
#[derive(Default)]
pub struct PriorityBoost(Option<(Boost, PROCESS_CREATION_FLAGS)>);

impl PriorityBoost {
    pub fn boost(&self) -> Option<Boost> {
        self.0.map(|(boost, _)| boost)
    }

    /// Raises the priority as far as Windows allows, or puts the original
    /// class back (None). An original class as high as asked for stays.
    pub fn set(&mut self, boost: Option<Boost>) -> std::io::Result<()> {
        let again = boost == self.boost();
        if again {
            // Only the playback policy is monitored. Respect higher classes
            // and keep the original class across external demotions.
            if boost != Some(Boost::AboveNormal) || rank(current_class()) >= rank(ABOVE_NORMAL_PRIORITY_CLASS) {
                return Ok(());
            }
        }
        let original = self.0.map_or_else(current_class, |(_, class)| class);
        if original.0 == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: this pseudo-handle needs no cleanup.
        let process = unsafe { GetCurrentProcess() };
        // SAFETY: a valid priority class and the current process.
        let ask = |class| unsafe { SetPriorityClass(process, class) };
        let classes: &[_] = match boost {
            None => &[],
            Some(Boost::AboveNormal) => &[ABOVE_NORMAL_PRIORITY_CLASS],
            Some(Boost::High) => &[HIGH_PRIORITY_CLASS, ABOVE_NORMAL_PRIORITY_CLASS],
            Some(Boost::Realtime) => &[REALTIME_PRIORITY_CLASS, HIGH_PRIORITY_CLASS, ABOVE_NORMAL_PRIORITY_CLASS],
        };
        let mut raised = false;
        for &class in classes.iter().take_while(|&&class| rank(class) > rank(original)) {
            let _ = ask(class);
            let now = current_class();
            // Asked for Realtime, Windows may say yes and grant High
            if now == class || (class == REALTIME_PRIORITY_CLASS && now == HIGH_PRIORITY_CLASS) {
                raised = true;
                break;
            }
        }
        if !raised && current_class() != original {
            ask(original).map_err(std::io::Error::other)?;
            if current_class() != original {
                return Err(std::io::Error::other("could not restore the original priority class"));
            }
        }
        self.0 = boost.map(|boost| (boost, original));
        // Asked again every few seconds where Windows keeps refusing it
        if raised || !again {
            tracing::info!("core: priority boost {boost:?}, process priority {}", priority_class());
        }
        Ok(())
    }
}

/// One running process, from a Toolhelp snapshot
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    pub parent_pid: u32,
    /// Executable file name, e.g. "player.exe" (no path)
    pub exe: String,
}

/// Safe subset of Windows process priority classes (never REALTIME).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriorityClass {
    BelowNormal,
    Normal,
    AboveNormal,
    High,
}

impl PriorityClass {
    pub fn to_win32(self) -> PROCESS_CREATION_FLAGS {
        match self {
            PriorityClass::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            PriorityClass::Normal => NORMAL_PRIORITY_CLASS,
            PriorityClass::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
            PriorityClass::High => HIGH_PRIORITY_CLASS,
        }
    }

    pub fn from_win32(raw: u32) -> Option<Self> {
        if raw == BELOW_NORMAL_PRIORITY_CLASS.0 {
            Some(PriorityClass::BelowNormal)
        } else if raw == NORMAL_PRIORITY_CLASS.0 {
            Some(PriorityClass::Normal)
        } else if raw == ABOVE_NORMAL_PRIORITY_CLASS.0 {
            Some(PriorityClass::AboveNormal)
        } else if raw == HIGH_PRIORITY_CLASS.0 {
            Some(PriorityClass::High)
        } else {
            None
        }
    }
}

/// Detailed live metrics for one running process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessDetails {
    pub pid: u32,
    pub parent_pid: u32,
    pub exe: String,
    pub threads: u32,
    pub session_id: Option<u32>,
    pub image_path: Option<String>,
    pub command_line: Option<String>,
    pub working_set_bytes: Option<u64>,
    pub private_bytes: Option<u64>,
    pub cpu_time_ns: Option<u64>,
    pub created_unix_ms: Option<u64>,
    pub priority: Option<PriorityClass>,
    pub power_throttling: Option<(u32, u32)>,
    pub elevated: Option<bool>,
}

/// Wrap a handle the caller owns so that it is closed on drop
fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: every caller passes a handle it just opened and owns, valid
    // and not closed elsewhere, so OwnedHandle may close it exactly once.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

/// All running processes (Toolhelp snapshot)
pub fn processes() -> windows::core::Result<Vec<ProcessEntry>> {
    // SAFETY: plain call; the snapshot handle is owned and closed below.
    let snap = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)? });
    let snap_handle = HANDLE(snap.as_raw_handle());
    let mut out = Vec::new();
    let mut pe = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: `snap_handle` is a live snapshot handle and `pe` is a valid
    // PROCESSENTRY32W with dwSize set, as the API requires.
    let mut ok = unsafe { Process32FirstW(snap_handle, &mut pe) }.is_ok();
    while ok {
        out.push(ProcessEntry {
            pid: pe.th32ProcessID,
            parent_pid: pe.th32ParentProcessID,
            exe: from_wide_nul(&pe.szExeFile),
        });
        // SAFETY: as for Process32FirstW above.
        ok = unsafe { Process32NextW(snap_handle, &mut pe) }.is_ok();
    }
    tracing::trace!("process: {} running", out.len());
    Ok(out)
}

fn image_path_of_handle(raw: HANDLE) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` is writable for `len` UTF-16 units, and the call writes
    // the length it used back into `len`.
    unsafe { QueryFullProcessImageNameW(raw, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    let len = (len as usize).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Full path of a process's executable, or None (exited, or not accessible:
/// PROCESS_QUERY_LIMITED_INFORMATION is enough for most processes,
/// including elevated ones, but not for protected system processes)
pub fn image_path(pid: u32) -> Option<String> {
    // SAFETY: plain call; the handle is owned and closed on drop.
    let process = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) => owned(h),
        Err(e) => {
            tracing::trace!("process: cannot open {pid} for its image path: {e}");
            return None;
        }
    };
    image_path_of_handle(HANDLE(process.as_raw_handle()))
}

/// FileDescription from an executable's version resource, e.g.
/// "Music Player" (the name Windows shows for it), or None
pub fn file_description(path: &str) -> Option<String> {
    version_string(path, "FileDescription")
}

/// A string of an executable's version resource (the first translation's
/// table), e.g. "ProductVersion", or None
pub fn version_string(path: &str, name: &str) -> Option<String> {
    let wpath: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let wpath = PCWSTR(wpath.as_ptr());
    // SAFETY: `wpath` is NUL-terminated and outlives the call.
    let size = unsafe { GetFileVersionInfoSizeW(wpath, None) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: `data` is writable for `size` bytes, as passed.
    unsafe { GetFileVersionInfoW(wpath, None, size, data.as_mut_ptr().cast()) }.ok()?;

    // The first translation (language, code page) names the string table
    let translation = query_value(&data, "\\VarFileInfo\\Translation")?;
    if translation.len() < 4 {
        return None;
    }
    let lang = u16::from_le_bytes([translation[0], translation[1]]);
    let code_page = u16::from_le_bytes([translation[2], translation[3]]);
    let key = format!("\\StringFileInfo\\{lang:04x}{code_page:04x}\\{name}");
    let desc = query_value(&data, &key)?;
    let units: Vec<u16> = desc.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect();
    let s = from_wide_nul(&units);
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

/// VerQueryValueW over a version-info block: the bytes of `sub_block`,
/// bounds-checked against `block`. String values come back as UTF-16 bytes.
fn query_value<'a>(block: &'a [u8], sub_block: &str) -> Option<&'a [u8]> {
    let wsub: Vec<u16> = sub_block.encode_utf16().chain(Some(0)).collect();
    let mut ptr: *mut core::ffi::c_void = core::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: `block` is the buffer GetFileVersionInfoW filled, `wsub` is
    // NUL-terminated, and both out pointers are valid.
    let found = unsafe { VerQueryValueW(block.as_ptr().cast(), PCWSTR(wsub.as_ptr()), &mut ptr, &mut len) };
    if !found.as_bool() || ptr.is_null() || len == 0 {
        return None;
    }
    // The value points into `block`. String values report their length in
    // UTF-16 units, binary ones in bytes: take the larger reading and clamp
    // it to the block, so a malformed resource cannot make us read past it.
    let start = (ptr as usize).checked_sub(block.as_ptr() as usize)?;
    if start >= block.len() {
        return None;
    }
    let bytes = if sub_block.starts_with("\\StringFileInfo") { len as usize * 2 } else { len as usize };
    let end = (start + bytes).min(block.len());
    Some(&block[start..end])
}

/// UTF-16 up to the first NUL
fn from_wide_nul(units: &[u16]) -> String {
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// A process being watched for its exit. Keeps a SYNCHRONIZE handle open,
/// so the answer stays right even if Windows reuses the process ID for a new
/// process after this one exits.
#[derive(Debug)]
pub struct ProcessWatch {
    pid: u32,
    handle: OwnedHandle,
}

impl ProcessWatch {
    /// Start watching `pid`; None when there is no such process (or it
    /// cannot be opened, which SYNCHRONIZE access almost never prevents)
    pub fn open(pid: u32) -> Option<ProcessWatch> {
        Self::open_with(pid, false)
    }

    /// Like [`ProcessWatch::open`], but the handle may also terminate
    /// the process ([`ProcessWatch::terminate`]): the caller pins the
    /// exact process it adopted, so stopping it later cannot hit a
    /// new process that reused the PID in between
    pub fn open_terminable(pid: u32) -> Option<ProcessWatch> {
        Self::open_with(pid, true)
    }

    fn open_with(pid: u32, terminable: bool) -> Option<ProcessWatch> {
        let access = if terminable {
            PROCESS_SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION
        } else {
            PROCESS_SYNCHRONIZE
        };
        // SAFETY: plain call; the handle is owned and closed on drop.
        let handle = match unsafe { OpenProcess(access, false, pid) } {
            Ok(h) => h,
            Err(e) => {
                tracing::debug!("process: cannot watch {pid}: {e}");
                return None;
            }
        };
        tracing::debug!("process: watching {pid}");
        Some(ProcessWatch { pid, handle: owned(handle) })
    }

    /// Terminates the watched process through this handle (opened with
    /// [`ProcessWatch::open_terminable`]) and waits up to `wait_ms`
    /// for it to exit. The handle pins the process object, so the
    /// termination cannot land on a PID-reusing newcomer.
    pub fn terminate(&self, wait_ms: u32) -> std::io::Result<()> {
        let raw = HANDLE(self.handle.as_raw_handle());
        // SAFETY: valid handle opened with PROCESS_TERMINATE.
        unsafe { TerminateProcess(raw, 1) }.map_err(std::io::Error::other)?;
        if wait_ms > 0 {
            // SAFETY: valid handle opened with PROCESS_SYNCHRONIZE.
            let _ = unsafe { WaitForSingleObject(raw, wait_ms) };
        }
        Ok(())
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Executable path queried directly from the pinned process handle
    /// (requires [`ProcessWatch::open_terminable`], immune to PID reuse).
    pub fn image_path(&self) -> Option<String> {
        image_path_of_handle(HANDLE(self.handle.as_raw_handle()))
    }

    /// True once the process has exited (a process handle is signaled then)
    pub fn exited(&self) -> bool {
        // SAFETY: the handle is open for the lifetime of `self`; a zero
        // timeout only polls its state.
        let r = unsafe { WaitForSingleObject(HANDLE(self.handle.as_raw_handle()), 0) };
        r == WAIT_OBJECT_0
    }
}

/// True while the machine runs on battery (no AC adapter attached), so a
/// background surface can slow its timers down. False when on AC power or
/// when the status cannot be read (a desktop reports AC)
pub fn on_battery_power() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: GetSystemPowerStatus only fills the struct it is given
    let ok = unsafe { GetSystemPowerStatus(&mut status) }.is_ok();
    // ACLineStatus: 0 = offline (battery), 1 = online (AC), 255 = unknown
    ok && status.ACLineStatus == 0
}

/// Windows build number, e.g. 19045 or 26100. Uses RtlGetVersion, which
/// (unlike GetVersionEx) is not subject to the manifest's compatibility
/// shims. 0 if it cannot be read.
pub fn windows_build() -> u32 {
    type RtlGetVersionFn = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
    // SAFETY: ntdll.dll is mapped into every process; the module handle is
    // not reference counted and needs no release.
    let Ok(ntdll) = (unsafe { GetModuleHandleW(w!("ntdll.dll")) }) else {
        return 0;
    };
    // SAFETY: plain lookup in a loaded module, with a NUL-terminated name.
    let Some(proc) = (unsafe { GetProcAddress(ntdll, s!("RtlGetVersion")) }) else {
        return 0;
    };
    // SAFETY: RtlGetVersion has exactly this signature:
    // NTSTATUS RtlGetVersion(PRTL_OSVERSIONINFOW), with RTL_OSVERSIONINFOW
    // laid out like OSVERSIONINFOW and NTSTATUS an i32.
    let rtl_get_version: RtlGetVersionFn = unsafe { core::mem::transmute(proc) };
    let mut vi = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // SAFETY: `vi` is a valid OSVERSIONINFOW with its size field set.
    let status = unsafe { rtl_get_version(&mut vi) };
    if status != 0 {
        tracing::debug!("process: RtlGetVersion failed (0x{:08X})", status as u32);
        return 0;
    }
    tracing::debug!("process: Windows {}.{} build {}", vi.dwMajorVersion, vi.dwMinorVersion, vi.dwBuildNumber);
    vi.dwBuildNumber
}

/// Lowercase executable file name (e.g. `"cs2.exe"`) of the current
/// foreground window process, or `None` if unavailable.
pub fn foreground_exe() -> Option<String> {
    // SAFETY: GetForegroundWindow takes no pointers and returns null HWND if none.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: `hwnd` is non-null and `pid` is a valid out pointer.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    let path = image_path(pid)?;
    std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).map(|s| s.to_ascii_lowercase())
}

fn filetime_to_100ns(t: FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | (t.dwLowDateTime as u64)
}

/// Converts a Windows FILETIME (100ns intervals since 1601-01-01) to Unix epoch milliseconds.
fn filetime_to_unix_ms(t: FILETIME) -> Option<u64> {
    const UNIX_EPOCH_IN_100NS: u64 = 116_444_736_000_000_000;
    filetime_to_100ns(t).checked_sub(UNIX_EPOCH_IN_100NS).map(|v| v / 10_000)
}

/// Opens `pid` with `PROCESS_QUERY_LIMITED_INFORMATION` (or returns current process handle when `pid == current`).
fn open_query(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: plain call; the handle is owned and closed on drop.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok().map(owned)
}

fn process_handle_for_query(pid: u32) -> Option<EitherHandle> {
    // SAFETY: GetCurrentProcessId takes no pointers.
    if pid == unsafe { GetCurrentProcessId() } {
        // SAFETY: GetCurrentProcess returns a pseudo-handle that must not be closed.
        Some(EitherHandle::Pseudo(unsafe { GetCurrentProcess() }))
    } else {
        open_query(pid).map(EitherHandle::Owned)
    }
}

enum EitherHandle {
    Pseudo(HANDLE),
    Owned(OwnedHandle),
}

impl EitherHandle {
    fn raw(&self) -> HANDLE {
        match self {
            EitherHandle::Pseudo(h) => *h,
            EitherHandle::Owned(h) => HANDLE(h.as_raw_handle()),
        }
    }
}

fn image_path_handle(process: HANDLE) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` is writable for `len` UTF-16 units, and the call writes
    // the length it used back into `len`.
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    let len = (len as usize).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn memory_handle(process: HANDLE) -> Option<(u64, u64)> {
    let mut counters =
        PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    // SAFETY: `PROCESS_MEMORY_COUNTERS` is the prefix of `PROCESS_MEMORY_COUNTERS_EX`
    // and `cb` is set to the exact size of `PROCESS_MEMORY_COUNTERS_EX`.
    unsafe {
        GetProcessMemoryInfo(
            process,
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
    }
    .ok()?;
    Some((counters.WorkingSetSize as u64, counters.PrivateUsage as u64))
}

fn times_handle(process: HANDLE) -> Option<(u64, u64)> {
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: `process` is a valid queryable handle and all four FILETIME pointers are valid.
    unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    let cpu_ns = (filetime_to_100ns(kernel).saturating_add(filetime_to_100ns(user))).saturating_mul(100);
    let created_ms = filetime_to_unix_ms(created)?;
    Some((created_ms, cpu_ns))
}

fn elevated_handle(process: HANDLE) -> Option<bool> {
    let mut token = HANDLE::default();
    // SAFETY: `process` is a valid process handle and `token` is closed by `owned`.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.ok()?;
    let token = owned(token);
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    // SAFETY: `token` was opened with TOKEN_QUERY and `elevation` matches `TOKEN_ELEVATION`.
    let ok = unsafe {
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenElevation,
            Some(std::ptr::from_mut(&mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    }
    .is_ok();
    ok.then_some(elevation.TokenIsElevated != 0)
}

/// Reads the process command line via `NtQueryInformationProcess(ProcessCommandLineInformation = 60)`
/// using only `PROCESS_QUERY_LIMITED_INFORMATION`.
fn command_line_handle(process: HANDLE) -> Option<String> {
    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = -1_073_741_820; // 0xC0000004
    const STATUS_BUFFER_TOO_SMALL: i32 = -1_073_741_789; // 0xC0000023
    const STATUS_BUFFER_OVERFLOW: i32 = -2_147_483_643; // 0x80000005

    type NtQueryInformationProcessFn = unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *const u16,
    }

    // SAFETY: ntdll.dll is mapped into every process; handle needs no release.
    let ntdll = unsafe { GetModuleHandleW(w!("ntdll.dll")) }.ok()?;
    // SAFETY: plain lookup in a loaded module with a NUL-terminated ASCII name.
    let proc = unsafe { GetProcAddress(ntdll, s!("NtQueryInformationProcess")) }?;
    // SAFETY: NtQueryInformationProcess matches this exact stdcall/system signature.
    let query: NtQueryInformationProcessFn = unsafe { core::mem::transmute(proc) };

    let mut needed = 0u32;
    // SAFETY: zero-length probe writes required byte length into `needed`.
    let status = unsafe { query(process, PROCESS_COMMAND_LINE_INFORMATION, core::ptr::null_mut(), 0, &mut needed) };
    if status != STATUS_INFO_LENGTH_MISMATCH
        && status != STATUS_BUFFER_TOO_SMALL
        && status != STATUS_BUFFER_OVERFLOW
        && status != 0
    {
        return None;
    }
    let words = ((needed as usize).max(size_of::<UnicodeString>())).div_ceil(8).max(64);
    let mut buf = vec![0u64; words];
    let byte_len = (buf.len() * 8) as u32;
    // SAFETY: `buf` is 8-byte aligned and writable for `byte_len` bytes.
    let status =
        unsafe { query(process, PROCESS_COMMAND_LINE_INFORMATION, buf.as_mut_ptr().cast(), byte_len, &mut needed) };
    if status != 0 {
        return None;
    }
    // SAFETY: `buf` starts with a `UNICODE_STRING` written by the kernel.
    let us = unsafe { &*(buf.as_ptr().cast::<UnicodeString>()) };
    if us.length == 0 || us.buffer.is_null() {
        return Some(String::new());
    }
    let buf_start = buf.as_ptr() as usize;
    let buf_end = buf_start + buf.len() * 8;
    let ptr = us.buffer as usize;
    let bytes = usize::from(us.length);
    if ptr < buf_start
        || ptr > buf_end
        || !ptr.is_multiple_of(align_of::<u16>())
        || ptr.checked_add(bytes).is_none_or(|e| e > buf_end)
    {
        return None;
    }
    // SAFETY: bounds and alignment inside `buf` were just verified above.
    let slice = unsafe { std::slice::from_raw_parts(us.buffer, bytes / 2) };
    Some(String::from_utf16_lossy(slice))
}

/// Command line of `pid`, or None if inaccessible or exited.
pub fn command_line(pid: u32) -> Option<String> {
    let h = process_handle_for_query(pid)?;
    command_line_handle(h.raw())
}

/// Priority class of `pid`, or None if inaccessible or unknown.
pub fn get_priority(pid: u32) -> Option<PriorityClass> {
    let h = process_handle_for_query(pid)?;
    // SAFETY: `h` is a valid queryable process handle.
    let raw = unsafe { GetPriorityClass(h.raw()) };
    if raw == 0 { None } else { PriorityClass::from_win32(raw) }
}

/// Sets priority class of `pid`.
pub fn set_priority(pid: u32, priority: PriorityClass) -> windows::core::Result<()> {
    // SAFETY: GetCurrentProcessId takes no pointers.
    if pid == unsafe { GetCurrentProcessId() } {
        return set_current_priority(priority);
    }
    // SAFETY: handle is owned and closed by `owned`.
    let handle = owned(unsafe { OpenProcess(PROCESS_SET_INFORMATION, false, pid) }?);
    // SAFETY: valid handle with PROCESS_SET_INFORMATION.
    unsafe { SetPriorityClass(HANDLE(handle.as_raw_handle()), priority.to_win32()) }
}

/// Sets priority class of the calling process.
pub fn set_current_priority(priority: PriorityClass) -> windows::core::Result<()> {
    // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing.
    unsafe { SetPriorityClass(GetCurrentProcess(), priority.to_win32()) }
}

/// Releases the calling process's idle working-set pages to Windows' standby
/// lists: the process and its state stay, only resident pages it is not
/// touching go back (SetProcessWorkingSetSize with -1/-1 sizes, the trim
/// every "shrink working set" tool uses). Meant for a window process hiding
/// in the tray or a folded overlay: the next paint faults the pages back in.
/// Harmless to call when Windows refuses (returns the error).
pub fn trim_working_set() -> windows::core::Result<()> {
    // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing;
    // -1/-1 sizes ask Windows to trim this process to its working-set minimum.
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) }
}

/// Windows session ID of `pid`, or None if unavailable.
pub fn session_id(pid: u32) -> Option<u32> {
    let mut session = 0u32;
    // SAFETY: `session` is a valid out pointer.
    unsafe { ProcessIdToSessionId(pid, &mut session) }.ok()?;
    Some(session)
}

/// Enumerates and inspects all running processes whose executable name matches
/// any entry in `exe_names` (case-insensitive, e.g. `["kikulink-core.exe", "kikulink.exe"]`).
pub fn inspect_processes(exe_names: &[&str]) -> windows::core::Result<Vec<ProcessDetails>> {
    // SAFETY: plain call; the snapshot handle is owned and closed below.
    let snap = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)? });
    let snap_handle = HANDLE(snap.as_raw_handle());
    let mut out = Vec::new();
    let mut pe = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: `snap_handle` is a live snapshot handle and `pe` has `dwSize` set.
    let mut ok = unsafe { Process32FirstW(snap_handle, &mut pe) }.is_ok();
    while ok {
        let exe = from_wide_nul(&pe.szExeFile);
        if exe_names.iter().any(|want| exe.eq_ignore_ascii_case(want)) {
            let pid = pe.th32ProcessID;
            let h = process_handle_for_query(pid);
            let raw = h.as_ref().map(EitherHandle::raw);
            let (created_unix_ms, cpu_time_ns) = raw.and_then(times_handle).unzip();
            let (working_set_bytes, private_bytes) = raw.and_then(memory_handle).unzip();
            let raw_prio = raw.map(|p| {
                // SAFETY: `p` is a valid queryable process handle.
                unsafe { GetPriorityClass(p) }
            });
            let priority = raw_prio.and_then(PriorityClass::from_win32);
            out.push(ProcessDetails {
                pid,
                parent_pid: pe.th32ParentProcessID,
                exe,
                threads: pe.cntThreads,
                session_id: session_id(pid),
                image_path: raw.and_then(image_path_handle),
                command_line: raw.and_then(command_line_handle),
                working_set_bytes,
                private_bytes,
                cpu_time_ns,
                created_unix_ms,
                priority,
                power_throttling: crate::qos::process_power_throttling(pid),
                elevated: raw.and_then(elevated_handle),
            });
        }
        // SAFETY: as for Process32FirstW above.
        ok = unsafe { Process32NextW(snap_handle, &mut pe) }.is_ok();
    }
    Ok(out)
}

/// Terminates `pid` and waits up to `wait_ms` for it to exit.
/// Refuses PID 0 and the current process.
pub fn terminate_process(pid: u32, wait_ms: u32) -> std::io::Result<()> {
    // SAFETY: GetCurrentProcessId takes no pointers.
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "refusing to terminate self or PID 0"));
    }
    // SAFETY: handle is owned and closed by `owned`.
    let handle = owned(
        unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) }.map_err(std::io::Error::other)?,
    );
    let raw = HANDLE(handle.as_raw_handle());
    // SAFETY: valid handle opened with PROCESS_TERMINATE.
    unsafe { TerminateProcess(raw, 1) }.map_err(std::io::Error::other)?;
    if wait_ms > 0 {
        // SAFETY: valid handle opened with PROCESS_SYNCHRONIZE.
        let _ = unsafe { WaitForSingleObject(raw, wait_ms) };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_number_is_plausible() {
        // Windows 10 RTM is build 10240
        assert!(windows_build() >= 10240, "build {}", windows_build());
    }

    #[test]
    fn trims_own_working_set() {
        // Touch a page first, then let this process give its idle pages back:
        // the call itself must succeed for our own (pseudo) handle.
        let page = vec![1u8; 64 * 1024];
        std::hint::black_box(page[0] + page[page.len() - 1]);
        trim_working_set().expect("own working set trims");
    }

    #[test]
    fn finds_own_process() {
        let me = std::process::id();
        let list = processes().unwrap();
        let entry = list.iter().find(|p| p.pid == me).expect("own process listed");
        assert!(entry.exe.to_ascii_lowercase().ends_with(".exe"));
        let path = image_path(me).expect("own image path");
        assert!(path.to_ascii_lowercase().ends_with(&entry.exe.to_ascii_lowercase()));
    }

    #[test]
    fn inspects_own_process_details() {
        let me = std::process::id();
        let path = image_path(me).expect("own image path");
        let exe = std::path::Path::new(&path).file_name().unwrap().to_str().unwrap().to_owned();
        let list = inspect_processes(&[&exe]).unwrap();
        let mine = list.into_iter().find(|p| p.pid == me).expect("own process inspected");
        assert!(mine.threads >= 1);
        assert!(mine.working_set_bytes.is_some_and(|b| b > 0));
        assert!(mine.cpu_time_ns.is_some());
        assert!(mine.created_unix_ms.is_some_and(|t| t > 1_500_000_000_000));
        assert!(mine.command_line.is_some());
        assert!(mine.priority.is_some());
        assert!(mine.session_id.is_some());
    }

    #[test]
    fn priority_round_trip_on_child() {
        let mut child = std::os::windows::process::CommandExt::creation_flags(
            std::process::Command::new("cmd").args(["/C", "ping -n 3 127.0.0.1 >NUL"]),
            0x0800_0000,
        )
        .spawn()
        .unwrap();
        let pid = child.id();
        set_priority(pid, PriorityClass::BelowNormal).unwrap();
        assert_eq!(get_priority(pid), Some(PriorityClass::BelowNormal));
        set_priority(pid, PriorityClass::Normal).unwrap();
        assert_eq!(get_priority(pid), Some(PriorityClass::Normal));
        terminate_process(pid, 2000).unwrap();
        let _ = child.wait();
    }

    #[test]
    fn watch_own_process() {
        let w = ProcessWatch::open(std::process::id()).expect("open self");
        assert!(!w.exited());
        // PID 0 (System Idle Process) cannot be opened
        assert!(ProcessWatch::open(0).is_none());
    }

    #[test]
    fn watch_exited_process() {
        // No terminal window (CREATE_NO_WINDOW): cmd.exe is a console program
        let mut child = std::os::windows::process::CommandExt::creation_flags(
            std::process::Command::new("cmd").args(["/C", "exit 0"]),
            0x0800_0000,
        )
        .spawn()
        .unwrap();
        let w = ProcessWatch::open(child.id());
        child.wait().unwrap();
        // The child may have exited before we opened it; if we did open it,
        // the kept handle must report the exit.
        if let Some(w) = w {
            assert!(w.exited());
        }
    }

    #[test]
    fn description_of_a_system_exe() {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        let desc = file_description(&format!("{windir}\\System32\\notepad.exe"));
        // Localised, but present on every Windows with notepad installed
        if let Some(d) = desc {
            assert!(!d.is_empty());
        }
        assert_eq!(file_description("Z:\\no\\such\\file.exe"), None);
    }
}
