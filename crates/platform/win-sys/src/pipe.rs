//! The user's Named Pipe for the UI connection: the user's SID (part of
//! the pipe name, so each logged-on user has their own core) and the server
//! end with a DACL that lets only this user (and SYSTEM) in. The default
//! DACL of a named pipe grants read access to Everyone.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FlushFileBuffers, PIPE_ACCESS_OUTBOUND, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcessToken, ResetEvent, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

/// The SID of the user this process runs as, "S-1-5-21-..."
pub fn current_user_sid() -> std::io::Result<String> {
    let mut token = HANDLE::default();
    // SAFETY: GetCurrentProcess returns a pseudo handle that needs no
    // closing; `token` is a valid out pointer.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(std::io::Error::other)?;
    let result = (|| {
        let mut needed = 0u32;
        // SAFETY: size query with no buffer; fails with
        // ERROR_INSUFFICIENT_BUFFER and sets `needed`.
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
        // u64 elements keep the TOKEN_USER (pointers) aligned
        let mut buf = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        // SAFETY: the buffer has at least `needed` bytes, its size is passed.
        unsafe {
            GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), (buf.len() * 8) as u32, &mut needed)
        }
        .map_err(std::io::Error::other)?;
        // SAFETY: GetTokenInformation(TokenUser) filled the buffer with a
        // TOKEN_USER at its start; the buffer is aligned for it and lives
        // until the end of this closure.
        let user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
        let mut sid_str = PWSTR::null();
        // SAFETY: user.User.Sid points into `buf`, a valid SID; sid_str
        // receives a LocalAlloc'ed string freed below.
        unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid_str) }.map_err(std::io::Error::other)?;
        // SAFETY: sid_str is a NUL-terminated wide string from the call above.
        let s = unsafe { sid_str.to_string() }.map_err(std::io::Error::other);
        // SAFETY: allocated by ConvertSidToStringSidW with LocalAlloc.
        unsafe { LocalFree(Some(HLOCAL(sid_str.0.cast()))) };
        s
    })();
    // SAFETY: `token` is a handle this function opened and owns.
    let _ = unsafe { CloseHandle(token) };
    result
}

fn with_user_security_attrs<T>(f: impl FnOnce(&mut SECURITY_ATTRIBUTES) -> std::io::Result<T>) -> std::io::Result<T> {
    let sid = current_user_sid()?;
    // Protected DACL: generic all for the user and SYSTEM, nobody else
    let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)").encode_utf16().chain([0]).collect();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: sddl is NUL-terminated; sd receives a LocalAlloc'ed security
    // descriptor freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut sd, None)
    }
    .map_err(std::io::Error::other)?;
    let mut attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let result = f(&mut attrs);
    // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    result
}

/// Creates one instance of the pipe `name` with access for this user and
/// SYSTEM only. `first`: the first instance (fails if another process owns
/// the name already, i.e. another core runs for this user).
pub fn create_server(name: &str, first: bool) -> std::io::Result<NamedPipeServer> {
    let sid = current_user_sid()?;
    let server = with_user_security_attrs(|attrs| {
        let mut options = ServerOptions::new();
        options.first_pipe_instance(first).reject_remote_clients(true);
        // SAFETY: attrs is a valid SECURITY_ATTRIBUTES whose descriptor lives
        // until after the call (CreateNamedPipeW copies it).
        unsafe { options.create_with_security_attributes_raw(name, std::ptr::from_mut(attrs).cast::<c_void>()) }
    });
    match &server {
        Ok(_) => tracing::debug!("pipe: instance of {name} created (first {first}, owner {sid})"),
        Err(e) => {
            tracing::debug!("pipe: creating {name} (first {first}) failed: {e} (os error {:?})", e.raw_os_error())
        }
    }
    server
}

/// Blocking byte-stream outbound Named Pipe server for streaming live data
/// (e.g. `.pklg` HCI packets to Wireshark) with cancellable overlapped I/O.
pub struct SyncPipeServer {
    handle: HANDLE,
    event: HANDLE,
}

// SAFETY: `SyncPipeServer` owns its Win32 handles exclusively and is moved to
// a dedicated writer thread before accepting/writing.
unsafe impl Send for SyncPipeServer {}

impl SyncPipeServer {
    /// Creates an outbound byte-stream Named Pipe accessible only to the
    /// current user and SYSTEM.
    pub fn create(name: &str) -> std::io::Result<Self> {
        let wname: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let handle = with_user_security_attrs(|attrs| {
            // SAFETY: `wname` is NUL-terminated and `attrs` is valid for the call.
            let h = unsafe {
                CreateNamedPipeW(
                    PCWSTR(wname.as_ptr()),
                    PIPE_ACCESS_OUTBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    65536,
                    0,
                    0,
                    Some(attrs),
                )
            };
            if h == INVALID_HANDLE_VALUE { Err(std::io::Error::last_os_error()) } else { Ok(h) }
        })?;
        // SAFETY: creating a manual-reset unnamed event owned by `self`.
        let event = match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
            Ok(e) => e,
            Err(e) => {
                // SAFETY: `handle` was opened above and is not yet owned elsewhere.
                let _ = unsafe { CloseHandle(handle) };
                return Err(std::io::Error::other(e));
            }
        };
        Ok(Self { handle, event })
    }

    fn wait_overlapped(&self, ov: &mut OVERLAPPED, stop: &AtomicBool) -> std::io::Result<bool> {
        loop {
            if stop.load(Ordering::Acquire) {
                self.cancel(ov);
                return Ok(false);
            }
            // SAFETY: `self.event` is a valid event handle.
            let wait = unsafe { WaitForSingleObject(self.event, 50) };
            if wait == WAIT_TIMEOUT {
                continue;
            }
            if wait != WAIT_OBJECT_0 {
                self.cancel(ov);
                return Err(std::io::Error::last_os_error());
            }
            let mut transferred = 0u32;
            // SAFETY: `ov` is live until this returns and refers to `self.handle`.
            unsafe { GetOverlappedResult(self.handle, ov, &mut transferred, false) }.map_err(std::io::Error::other)?;
            return Ok(true);
        }
    }

    fn cancel(&self, ov: &mut OVERLAPPED) {
        // SAFETY: `ov` is in-flight on `self.handle`; we wait synchronously for
        // cancellation completion before the caller drops `ov` or any buffer.
        let _ = unsafe { CancelIoEx(self.handle, Some(ov)) };
        let mut transferred = 0u32;
        // SAFETY: see above.
        let _ = unsafe { GetOverlappedResult(self.handle, ov, &mut transferred, true) };
    }

    /// Waits for a client connection until one connects (`Ok(true)`) or
    /// `stop` is signaled (`Ok(false)`).
    pub fn accept_poll(&self, stop: &AtomicBool) -> std::io::Result<bool> {
        // SAFETY: `self.event` is a valid manual-reset event.
        unsafe { ResetEvent(self.event) }.map_err(std::io::Error::other)?;
        let mut ov = OVERLAPPED { hEvent: self.event, ..Default::default() };
        // SAFETY: `self.handle` is an overlapped Named Pipe server handle.
        match unsafe { ConnectNamedPipe(self.handle, Some(&mut ov)) } {
            Ok(()) => Ok(true),
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.into() => Ok(true),
            Err(e) if e.code() == ERROR_IO_PENDING.into() => self.wait_overlapped(&mut ov, stop),
            Err(e) => Err(std::io::Error::other(e)),
        }
    }

    /// Writes all of `data` to the connected client, aborting if `stop` is signaled.
    pub fn write_all(&self, data: &[u8], stop: &AtomicBool) -> std::io::Result<()> {
        let mut pos = 0usize;
        while pos < data.len() {
            if stop.load(Ordering::Acquire) {
                return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pipe stopped"));
            }
            // SAFETY: `self.event` is a valid manual-reset event.
            unsafe { ResetEvent(self.event) }.map_err(std::io::Error::other)?;
            let mut ov = OVERLAPPED { hEvent: self.event, ..Default::default() };
            let chunk = &data[pos..];
            // SAFETY: `chunk` and `ov` stay valid until `GetOverlappedResult` completes below.
            let pending = match unsafe { WriteFile(self.handle, Some(chunk), None, Some(&mut ov)) } {
                Ok(()) => false,
                Err(e) if e.code() == ERROR_IO_PENDING.into() => true,
                Err(e) => return Err(std::io::Error::other(e)),
            };
            let mut written = 0u32;
            if pending {
                loop {
                    if stop.load(Ordering::Acquire) {
                        self.cancel(&mut ov);
                        return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pipe stopped"));
                    }
                    // SAFETY: `self.event` is a valid event handle.
                    let wait = unsafe { WaitForSingleObject(self.event, 50) };
                    if wait == WAIT_TIMEOUT {
                        continue;
                    }
                    if wait != WAIT_OBJECT_0 {
                        self.cancel(&mut ov);
                        return Err(std::io::Error::last_os_error());
                    }
                    // SAFETY: `ov` completed on `self.handle`.
                    unsafe { GetOverlappedResult(self.handle, &ov, &mut written, false) }
                        .map_err(std::io::Error::other)?;
                    break;
                }
            } else {
                // SAFETY: `WriteFile` finished synchronously; collect exact bytes transferred.
                unsafe { GetOverlappedResult(self.handle, &ov, &mut written, false) }.map_err(std::io::Error::other)?;
            }
            if written == 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "pipe wrote zero bytes"));
            }
            pos += written as usize;
        }
        Ok(())
    }

    /// Flushes and disconnects the current client so the server can accept another.
    pub fn disconnect(&self) {
        // SAFETY: `self.handle` is a valid Named Pipe server handle.
        let _ = unsafe { FlushFileBuffers(self.handle) };
        // SAFETY: see above.
        let _ = unsafe { DisconnectNamedPipe(self.handle) };
    }
}

impl Drop for SyncPipeServer {
    fn drop(&mut self) {
        // SAFETY: closing handles exclusively owned by `self`.
        unsafe {
            let _ = CancelIoEx(self.handle, None);
            let _ = DisconnectNamedPipe(self.handle);
            let _ = CloseHandle(self.event);
            let _ = CloseHandle(self.handle);
        }
    }
}

/// The process ID of the client connected to the server end `pipe`
/// (GetNamedPipeClientProcessId): who is on the other side, for the
/// session agent's authorization
pub fn client_process_id(pipe: std::os::windows::io::BorrowedHandle<'_>) -> std::io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    let mut pid = 0u32;
    // SAFETY: the handle is a pipe handle borrowed for the call; `pid` is a
    // valid out pointer.
    unsafe { windows::Win32::System::Pipes::GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }
        .map_err(std::io::Error::other)?;
    Ok(pid)
}

/// The Remote Desktop Services session (logon session number) process
/// `pid` runs in (ProcessIdToSessionId); 0 is the services' session
pub fn process_session_id(pid: u32) -> std::io::Result<u32> {
    let mut session = 0u32;
    // SAFETY: plain value in, valid out pointer.
    unsafe { windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(pid, &mut session) }
        .map_err(std::io::Error::other)?;
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sid_looks_like_one() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
    }

    #[test]
    fn this_process_has_a_session() {
        // Tests run in the signed-in user's session or a service's (0)
        assert!(process_session_id(std::process::id()).is_ok());
        assert!(process_session_id(3).is_err(), "PIDs are multiples of 4");
    }

    #[test]
    fn sync_pipe_streams_bytes_and_stops_cleanly() {
        use std::io::Read;
        let name = format!(r"\\.\pipe\kikulink-test-sync-pipe-{}", std::process::id());
        let server = SyncPipeServer::create(&name).unwrap();
        let stop = AtomicBool::new(false);
        let client_name = name.clone();
        let client = std::thread::spawn(move || {
            let mut file = std::fs::OpenOptions::new().read(true).open(&client_name).unwrap();
            let mut buf = [0u8; 5];
            file.read_exact(&mut buf).unwrap();
            buf
        });
        assert!(server.accept_poll(&stop).unwrap());
        server.write_all(b"hello", &stop).unwrap();
        server.disconnect();
        assert_eq!(&client.join().unwrap(), b"hello");

        // Signaled stop exits accept_poll promptly without any client
        stop.store(true, Ordering::Release);
        assert!(!server.accept_poll(&stop).unwrap());
    }
}
