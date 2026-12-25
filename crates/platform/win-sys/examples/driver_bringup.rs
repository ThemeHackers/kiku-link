//! Bring-up test for BlueCaster's own USB driver (BlueCasterUsb, see
//! drivers/bluecaster-usb/README.md, "First hardware bring-up"). Run it on
//! the test PC or test VM, never on a development PC, with the adapter
//! already bound to the driver (`bluecaster-driver assign <id> --method
//! driver`).
//!
//! ```text
//! driver_bringup [all | basic | hci | close | sco | cycle]
//! driver_bringup hold <seconds>     opens, starts transfers, waits (unplug or disable meanwhile)
//! driver_bringup sleep <seconds>    sleeps the PC with transfers pending, wakes by timer
//! driver_bringup open               only opens the device and asks GET_VERSION
//! driver_bringup open-filtered      opens as a non-elevated token would (must be refused)
//! ```
//!
//! Each check prints PASS or FAIL with the status it got. The exit code is
//! the number of failed checks. It speaks the driver's IOCTLs directly
//! (driver-proto), with its own overlapped I/O, so it can also close a
//! handle while transfers are still pending.

use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use driver_proto::{
    CAP_READ_TIME, CAP_STATS, ConfigRequest, ControlRequest, DeviceInfo, DriverStats, INTERFACE_GUID, ISOCH_CONTINUE,
    InterfaceRequest, IsochRegister, IsochStream, IsochTransfer, PIPE_BULK, PIPE_INTERRUPT, PIPE_ISOCHRONOUS,
    PIPE_READ_TIME, PipeEntry, PipeRequest, READ_TIME_LEN, Speed, VersionInfo, Wire, ioctl, isoch_read_len,
    isoch_read_packets, status,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, LUID, NTSTATUS, RtlNtStatusToDosError,
    WAIT_OBJECT_0,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, CreateRestrictedToken, CreateWellKnownSid, DISABLE_MAX_PRIVILEGE, ImpersonateLoggedOnUser,
    LookupPrivilegeValueW, PSID, RevertToSelf, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, SID_AND_ATTRIBUTES,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_PRIVILEGES, TOKEN_QUERY,
    WinBuiltinAdministratorsSid,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING,
};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, OVERLAPPED};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Threading::{
    CreateEventW, CreateWaitableTimerW, GetCurrentProcess, OpenProcessToken, SetWaitableTimer, WaitForSingleObject,
};
use windows::core::{GUID, HSTRING, PCWSTR};

/// How long a request that should complete may take
const WAIT: Duration = Duration::from_secs(2);
/// How long a request that should stay pending is left alone
const LINGER: Duration = Duration::from_millis(300);

// ---- Results ----

/// What a request ended as: the NTSTATUS when the I/O manager reported one
/// (pending requests), and the Win32 code the app would see
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Status {
    win32: u32,
    nt: Option<u32>,
}

impl Status {
    const OK: Status = Status { win32: 0, nt: Some(0) };

    fn from_nt(nt: u32) -> Status {
        // SAFETY: a pure conversion function of ntdll.
        let win32 = unsafe { RtlNtStatusToDosError(NTSTATUS(nt as i32)) };
        Status { win32: if nt == 0 { 0 } else { win32 }, nt: Some(nt) }
    }

    fn is(&self, nt: u32) -> bool {
        match self.nt {
            Some(n) => n == nt,
            None => self.win32 == Status::from_nt(nt).win32,
        }
    }

    fn ok(&self) -> bool {
        self.win32 == 0
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.nt {
            Some(nt) => write!(f, "0x{nt:08X} (Win32 {})", self.win32),
            None => write!(f, "Win32 {}", self.win32),
        }
    }
}

/// A request that never came back
const NO_ANSWER: Status = Status { win32: 1460, nt: None };

#[derive(Default)]
struct Report {
    passed: u32,
    failed: u32,
}

impl Report {
    fn check(&mut self, name: &str, ok: bool, detail: impl std::fmt::Display) -> bool {
        if ok {
            self.passed += 1;
            println!("PASS  {name}: {detail}");
        } else {
            self.failed += 1;
            println!("FAIL  {name}: {detail}");
        }
        ok
    }

    fn expect(&mut self, name: &str, got: Status, want: u32) -> bool {
        let ok = got.is(want);
        self.check(name, ok, format_args!("{got}, want 0x{want:08X}"))
    }

    fn note(&self, text: impl std::fmt::Display) {
        println!("      {text}");
    }
}

// ---- Overlapped I/O ----

struct Device(HANDLE);

impl Device {
    fn open(path: &str) -> Result<Device, Status> {
        // SAFETY: a NUL-terminated path; no security attributes or template.
        let handle = unsafe {
            CreateFileW(
                &HSTRING::from(path),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(|e| win32_of(&e))?;
        Ok(Device(handle))
    }

    /// Closes the handle now, whatever is pending on it
    fn close(self) {
        // Drop closes it
    }

    fn start(&self, code: u32, input: &[u8], buffer: Vec<u8>) -> Io {
        Io::start(self.0, code, input, buffer)
    }

    /// One request to its end; Ok(the data cut to the bytes returned)
    fn call(&self, code: u32, input: &[u8], buffer: Vec<u8>) -> Result<Vec<u8>, Status> {
        let mut io = self.start(code, input, buffer);
        let st = io.finish(WAIT);
        if st.ok() { Ok(io.take_data()) } else { Err(st) }
    }

    fn status_of(&self, code: u32, input: &[u8], buffer: Vec<u8>) -> Status {
        match self.call(code, input, buffer) {
            Ok(_) => Status::OK,
            Err(e) => e,
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: our handle, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn win32_of(e: &windows::core::Error) -> Status {
    let hr = e.code().0 as u32;
    let win32 = if hr & 0xFFFF_0000 == 0x8007_0000 { hr & 0xFFFF } else { hr };
    Status { win32, nt: None }
}

/// One IOCTL. Its OVERLAPPED and buffers live on the heap and stay there
/// until the request has completed; one that never completes leaks them.
struct Io {
    handle: HANDLE,
    ov: ManuallyDrop<Box<OVERLAPPED>>,
    event: HANDLE,
    input: ManuallyDrop<Vec<u8>>,
    buffer: ManuallyDrop<Vec<u8>>,
    pending: bool,
    result: Option<Status>,
}

impl Io {
    fn start(handle: HANDLE, code: u32, input: &[u8], buffer: Vec<u8>) -> Io {
        // SAFETY: a manual-reset event, no name.
        let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.expect("CreateEventW");
        let mut io = Io {
            handle,
            ov: ManuallyDrop::new(Box::new(OVERLAPPED { hEvent: event, ..Default::default() })),
            event,
            input: ManuallyDrop::new(input.to_vec()),
            buffer: ManuallyDrop::new(buffer),
            pending: false,
            result: None,
        };
        let in_ptr = (!io.input.is_empty()).then(|| io.input.as_ptr().cast());
        let out_ptr = (!io.buffer.is_empty()).then(|| io.buffer.as_mut_ptr().cast());
        let ov: *mut OVERLAPPED = &mut **io.ov;
        // SAFETY: the buffers and the OVERLAPPED stay allocated until the
        // request completes (Drop waits for it or leaks them).
        let r = unsafe {
            DeviceIoControl(
                handle,
                code,
                in_ptr,
                io.input.len() as u32,
                out_ptr,
                io.buffer.len() as u32,
                None,
                Some(ov),
            )
        };
        match r {
            Ok(()) => io.pending = true,
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => io.pending = true,
            Err(e) => io.result = Some(win32_of(&e)),
        }
        io
    }

    /// The result once complete; None while pending
    fn wait(&mut self, timeout: Duration) -> Option<Status> {
        if self.pending {
            // SAFETY: our event.
            let w = unsafe { WaitForSingleObject(self.event, timeout.as_millis() as u32) };
            if w != WAIT_OBJECT_0 {
                return None;
            }
            // Internal holds the request's NTSTATUS once the event is set;
            // read it from memory, as the handle may be closed already
            // SAFETY: the OVERLAPPED is ours; the request has completed.
            let nt = unsafe { std::ptr::read_volatile(&self.ov.Internal) } as u32;
            self.result = Some(Status::from_nt(nt));
            self.pending = false;
        }
        self.result
    }

    fn cancel(&self) {
        if self.pending {
            // SAFETY: the handle and this request's OVERLAPPED.
            let _ = unsafe { CancelIoEx(self.handle, Some(&**self.ov)) };
        }
    }

    /// Waits `timeout`; then cancels and waits a second more
    fn finish(&mut self, timeout: Duration) -> Status {
        if let Some(st) = self.wait(timeout) {
            return st;
        }
        self.cancel();
        match self.wait(Duration::from_secs(1)) {
            Some(st) if st.is(status::CANCELLED) => Status { win32: 1460, nt: None },
            Some(st) => st,
            None => NO_ANSWER,
        }
    }

    fn bytes(&self) -> usize {
        if self.pending { 0 } else { self.ov.InternalHigh }
    }

    fn take_data(&mut self) -> Vec<u8> {
        if self.pending {
            return Vec::new();
        }
        let n = self.bytes().min(self.buffer.len());
        let mut v = std::mem::take(&mut *self.buffer);
        v.truncate(n);
        v
    }

    /// The bytes returned and the whole buffer (a timed read's time is at
    /// its end)
    fn take_whole(&mut self) -> (usize, Vec<u8>) {
        if self.pending {
            return (0, Vec::new());
        }
        (self.bytes(), std::mem::take(&mut *self.buffer))
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        if self.pending {
            self.cancel();
            if self.wait(Duration::from_secs(2)).is_none() {
                println!("WARN  a cancelled request did not come back; its buffers are leaked");
                return;
            }
        }
        // SAFETY: the request has completed; each is dropped once.
        unsafe {
            ManuallyDrop::drop(&mut self.ov);
            ManuallyDrop::drop(&mut self.input);
            ManuallyDrop::drop(&mut self.buffer);
            let _ = CloseHandle(self.event);
        }
    }
}

// ---- Requests ----

fn interface_req(interface: u8, alt: u8) -> [u8; 4] {
    InterfaceRequest { interface, alt, reserved: [0; 2] }.to_bytes()
}

fn pipe_req(pipe: u8, timeout_ms: u32) -> [u8; 12] {
    PipeRequest { pipe, reserved: [0; 3], flags: 0, timeout_ms }.to_bytes()
}

/// A transfer with `flags` (driver_proto::PIPE_READ_TIME), no timeout
fn pipe_req_flags(pipe: u8, flags: u32) -> [u8; 12] {
    PipeRequest { pipe, reserved: [0; 3], flags, timeout_ms: 0 }.to_bytes()
}

fn hci_command(dev: &Device, opcode: u16, params: &[u8]) -> Status {
    let mut data = opcode.to_le_bytes().to_vec();
    data.push(params.len() as u8);
    data.extend_from_slice(params);
    let len = (data.len() as u16).to_le_bytes();
    let req = ControlRequest { setup: [0x20, 0, 0, 0, 0, 0, len[0], len[1]], timeout_ms: 1000, flags: 0 };
    dev.status_of(ioctl::CONTROL_OUT, &req.to_bytes(), data)
}

/// Reads events until the Command Complete of `opcode`; its parameters
/// after the opcode
fn command_complete(dev: &Device, event_in: u8, opcode: u16, first: Option<Io>) -> Result<Vec<u8>, Status> {
    let mut next = first;
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        let mut io = next.take().unwrap_or_else(|| dev.start(ioctl::READ_PIPE, &pipe_req(event_in, 0), vec![0; 260]));
        let st = io.finish(deadline.saturating_duration_since(Instant::now()));
        if !st.ok() {
            return Err(st);
        }
        let ev = io.take_data();
        if ev.len() >= 6 && ev[0] == 0x0E && u16::from_le_bytes([ev[3], ev[4]]) == opcode {
            return Ok(ev[5..].to_vec());
        }
        println!("      (other event {:02X?})", &ev[..ev.len().min(8)]);
    }
    Err(NO_ANSWER)
}

// ---- The device ----

fn interface_guid() -> GUID {
    let g = INTERFACE_GUID;
    GUID::from_values(g.data1, g.data2, g.data3, g.data4)
}

/// The driver's device path, waiting up to `timeout` for it to appear
fn find_device(timeout: Duration) -> Option<String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(list) = win_sys::driver_port::devices(&interface_guid())
            && let Some(d) = list.into_iter().next()
        {
            return Some(d.path);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Endpoints of interface 0 (HCI) and what the config descriptor says of
/// interface 1 (SCO)
#[derive(Default, Debug)]
struct Layout {
    event_in: u8,
    acl_in: u8,
    acl_out: u8,
    /// Alternate settings of interface 1
    sco_alts: u8,
}

fn layout_of(config: &[u8]) -> Layout {
    let mut l = Layout::default();
    let (mut iface, mut alt) = (0xFF, 0);
    let mut i = 0;
    while i + 2 <= config.len() {
        let len = config[i] as usize;
        if len < 2 || i + len > config.len() {
            break;
        }
        let d = &config[i..i + len];
        match d[1] {
            4 if len >= 9 => {
                (iface, alt) = (d[2], d[3]);
                if iface == 1 {
                    l.sco_alts = l.sco_alts.max(alt + 1);
                }
            }
            5 if len >= 7 && iface == 0 && alt == 0 => match (d[3] & 3, d[2] & 0x80 != 0) {
                (3, true) => l.event_in = d[2],
                (2, true) => l.acl_in = d[2],
                (2, false) => l.acl_out = d[2],
                _ => {}
            },
            _ => {}
        }
        i += len;
    }
    l
}

fn open_checked(r: &mut Report, path: &str) -> Option<Device> {
    let dev = match Device::open(path) {
        Ok(d) => d,
        Err(e) => {
            r.check("open", false, e);
            return None;
        }
    };
    match dev.call(ioctl::GET_VERSION, &[], vec![0; VersionInfo::SIZE]) {
        Ok(b) => {
            let v = VersionInfo::decode(&b);
            let ok = v.is_some_and(|v| v.compatible().is_ok());
            r.check("open + GET_VERSION", ok, format_args!("{v:?}"));
        }
        Err(e) => {
            r.check("open + GET_VERSION", false, e);
            return None;
        }
    }
    Some(dev)
}

fn read_layout(r: &mut Report, dev: &Device) -> Option<(Layout, DeviceInfo)> {
    let info = match dev.call(ioctl::GET_DEVICE_INFO, &[], vec![0; DeviceInfo::SIZE]) {
        Ok(b) => DeviceInfo::decode(&b),
        Err(e) => {
            r.check("GET_DEVICE_INFO", false, e);
            return None;
        }
    }?;
    let dd = info.device_descriptor;
    let (vid, pid) = (u16::from_le_bytes([dd[8], dd[9]]), u16::from_le_bytes([dd[10], dd[11]]));
    r.check(
        "GET_DEVICE_INFO",
        dd[0] == 18 && dd[1] == 1,
        format_args!(
            "{vid:04X}:{pid:04X}, speed {:?}, {} configuration(s)",
            Speed::from_u8(info.speed),
            info.num_configurations
        ),
    );
    let req = ConfigRequest { index: 0, reserved: [0; 3] }.to_bytes();
    let head = dev.call(ioctl::GET_CONFIG_DESCRIPTOR, &req, vec![0; 9]);
    let total = match &head {
        Ok(h) if h.len() == 9 => u16::from_le_bytes([h[2], h[3]]) as usize,
        _ => {
            r.check("GET_CONFIG_DESCRIPTOR (header)", false, format_args!("{:?}", head.err()));
            return None;
        }
    };
    let config = match dev.call(ioctl::GET_CONFIG_DESCRIPTOR, &req, vec![0; 4096]) {
        Ok(c) => c,
        Err(e) => {
            r.check("GET_CONFIG_DESCRIPTOR", false, e);
            return None;
        }
    };
    let layout = layout_of(&config);
    r.check(
        "GET_CONFIG_DESCRIPTOR",
        config.len() == total && layout.event_in != 0 && layout.acl_in != 0 && layout.acl_out != 0,
        format_args!("{} bytes (wTotalLength {total}), {layout:?}", config.len()),
    );
    let bad = ConfigRequest { index: 9, reserved: [0; 3] }.to_bytes();
    r.expect(
        "GET_CONFIG_DESCRIPTOR of a missing index",
        dev.status_of(ioctl::GET_CONFIG_DESCRIPTOR, &bad, vec![0; 64]),
        status::INVALID_PARAMETER,
    );
    Some((layout, info))
}

/// Protocol 1.1: reads that carry their completion time (PIPE_READ_TIME),
/// on the claimed interface 0 after HCI Reset
fn read_time(r: &mut Report, dev: &Device, l: &Layout) {
    let caps = dev.call(ioctl::GET_VERSION, &[], vec![0; VersionInfo::SIZE]).ok().and_then(|b| VersionInfo::decode(&b));
    if !caps.is_some_and(|v| v.capabilities & CAP_READ_TIME != 0) {
        r.note("driver without CAP_READ_TIME (protocol 1.0): read time checks skipped");
        return;
    }
    let timed = pipe_req_flags(l.event_in, PIPE_READ_TIME);
    // An event read with its time: Read Local Version's Command Complete
    let mut io = dev.start(ioctl::READ_PIPE, &timed, vec![0; 260 + READ_TIME_LEN]);
    let before = win_sys::driver_port::interrupt_time_precise();
    r.expect("HCI Read Local Version (timed read)", hci_command(dev, 0x1001, &[]), status::SUCCESS);
    let st = io.finish(WAIT);
    let after = win_sys::driver_port::interrupt_time_precise();
    let (n, whole) = io.take_whole();
    let time = driver_proto::read_time(&whole).unwrap_or(0);
    let event_ok = (6..=260).contains(&n) && whole[0] == 0x0E && whole[3..5] == [0x01, 0x10];
    r.check(
        "timed event read: data, then the completion time",
        st.ok() && event_ok && whole.len() == 260 + READ_TIME_LEN,
        format_args!("{st}, {n} bytes, event {:02X?}", &whole[..n.min(6)]),
    );
    r.check(
        "completion time between the command and the pickup",
        before <= time && time <= after,
        format_args!(
            "{} us after the command, picked up {} us later",
            time.saturating_sub(before) / 10,
            after.saturating_sub(time) / 10
        ),
    );
    // A timed read that is cancelled (its partial MDL freed on that path)
    let mut io = dev.start(ioctl::READ_PIPE, &pipe_req_flags(l.acl_in, PIPE_READ_TIME), vec![0; 1024 + READ_TIME_LEN]);
    let still = io.wait(LINGER).is_none();
    io.cancel();
    let st = io.wait(WAIT).unwrap_or(NO_ANSWER);
    r.check("timed bulk IN read stays pending, then cancels", still && st.is(status::CANCELLED), st);
    // Refused: on a write, without room for data, with an unknown bit
    let acl = vec![0x01, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00];
    r.expect(
        "PIPE_READ_TIME on a write",
        dev.status_of(ioctl::WRITE_PIPE, &pipe_req_flags(l.acl_out, PIPE_READ_TIME), acl),
        status::INVALID_PARAMETER,
    );
    r.expect(
        "timed read with no room for data",
        dev.status_of(ioctl::READ_PIPE, &timed, vec![0; READ_TIME_LEN]),
        status::INVALID_PARAMETER,
    );
    r.expect(
        "read with an unknown flag",
        dev.status_of(ioctl::READ_PIPE, &pipe_req_flags(l.event_in, 1 << 1), vec![0; 64]),
        status::INVALID_PARAMETER,
    );
}

// ---- Steps ----

/// Protocol 1.2: the driver's counters (GET_STATS); None when the driver
/// has none
fn stats(r: &mut Report, dev: &Device) -> Option<DriverStats> {
    let caps = dev.call(ioctl::GET_VERSION, &[], vec![0; VersionInfo::SIZE]).ok().and_then(|b| VersionInfo::decode(&b));
    if !caps.is_some_and(|v| v.capabilities & CAP_STATS != 0) {
        r.note("driver without CAP_STATS (before protocol 1.2): counter checks skipped");
        return None;
    }
    match dev.call(ioctl::GET_STATS, &[], vec![0; DriverStats::SIZE]) {
        Ok(b) => {
            let s = DriverStats::decode(&b);
            r.check("GET_STATS", s.is_some(), format_args!("{} bytes", b.len()));
            s
        }
        Err(e) => {
            r.check("GET_STATS", false, e);
            None
        }
    }
}

/// The checks of GET_STATS itself, on a device just opened
fn stats_request(r: &mut Report, dev: &Device) {
    let Some(s) = stats(r, dev) else { return };
    r.check(
        "counters after an open",
        s.opens > 0 && s.d0_entries == s.d0_exits + 1 && s.reserved == [0; 8] && s.reserved2 == [0; 7],
        format_args!("opens {}, power up {} down {}", s.opens, s.d0_entries, s.d0_exits),
    );
    r.expect(
        "GET_STATS with input",
        dev.status_of(ioctl::GET_STATS, &[0; 4], vec![0; DriverStats::SIZE]),
        status::INVALID_PARAMETER,
    );
    r.expect(
        "GET_STATS, short output",
        dev.status_of(ioctl::GET_STATS, &[], vec![0; DriverStats::SIZE - 1]),
        status::BUFFER_TOO_SMALL,
    );
}

/// One transfer of each end on interface 0 (claimed, nothing pending), and
/// what the driver counted for them
fn stats_of_transfers(r: &mut Report, dev: &Device, l: &Layout) {
    let Some(before) = stats(r, dev) else { return };
    r.expect("HCI Reset (counted)", hci_command(dev, 0x0C03, &[]), status::SUCCESS);
    let event = command_complete(dev, l.event_in, 0x0C03, None);
    r.check("its Command Complete", event.is_ok(), format_args!("{event:02X?}"));
    r.expect(
        "bulk IN that times out (counted)",
        dev.status_of(ioctl::READ_PIPE, &pipe_req(l.acl_in, 200), vec![0; 1024]),
        status::IO_TIMEOUT,
    );
    let mut io = dev.start(ioctl::READ_PIPE, &pipe_req(l.acl_in, 0), vec![0; 1024]);
    let _ = io.wait(LINGER);
    io.cancel();
    r.expect("bulk IN cancelled (counted)", io.wait(WAIT).unwrap_or(NO_ANSWER), status::CANCELLED);
    let acl = vec![0x01, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00];
    r.expect("bulk OUT (counted)", dev.status_of(ioctl::WRITE_PIPE, &pipe_req(l.acl_out, 1000), acl), status::SUCCESS);
    // Refused before it is sent: not a transfer
    let _ = dev.status_of(ioctl::WRITE_PIPE, &pipe_req(l.acl_in, 1000), vec![0; 4]);
    let Some(now) = stats(r, dev) else { return };
    let d = now.since(&before);
    let ends = |t: &driver_proto::TransferStats| (t.completed, t.failed, t.timed_out, t.cancelled, t.bytes);
    r.check("control transfers counted", ends(&d.control) == (1, 0, 0, 0, 3), format_args!("{:?}", d.control));
    r.check("bulk OUT counted", ends(&d.pipe_out) == (1, 0, 0, 0, 8), format_args!("{:?}", d.pipe_out));
    let i = &d.pipe_in;
    r.check(
        "interrupt and bulk IN counted",
        i.completed >= 1 && i.bytes >= 6 && (i.failed, i.timed_out, i.cancelled) == (0, 1, 1),
        format_args!("{i:?}"),
    );
    r.check(
        "longest completion measured",
        d.completion_max < 10_000_000,
        format_args!("{:.1} us", d.completion_max as f64 / 10.0),
    );
}

/// What was counted since `before` on the isochronous pipes
fn stats_of_streams(r: &mut Report, dev: &Device, before: Option<DriverStats>, what: &str) -> Option<DriverStats> {
    let before = before?;
    let now = stats(r, dev)?;
    let d = now.since(&before);
    r.check(
        &format!("isochronous transfers counted ({what})"),
        d.isoch_in.completed > 0 && d.isoch_out.completed > 0 && d.isoch_out.bytes > 0,
        format_args!("in {:?}, out {:?}", d.isoch_in, d.isoch_out),
    );
    r.note(format_args!(
        "{what}: packets failed in {} out {}, reads without one good packet {}, gaps {}, completions <= {:.1} us",
        d.isoch_in_packets_failed,
        d.isoch_out_packets_failed,
        d.isoch_reads_lost,
        d.isoch_gaps,
        d.completion_max as f64 / 10.0
    ));
    Some(now)
}

fn basic(r: &mut Report, path: &str) -> Option<(Layout, DeviceInfo)> {
    println!("== 1. open, GET_VERSION, GET_DEVICE_INFO, GET_CONFIG_DESCRIPTOR");
    let dev = open_checked(r, path)?;
    let facts = read_layout(r, &dev);
    r.expect(
        "unknown IOCTL",
        dev.status_of(driver_proto::ctl_code(0xB1C0, 0x8FF, 0, 0), &[], vec![]),
        status::INVALID_DEVICE_REQUEST,
    );
    r.expect(
        "GET_VERSION with input",
        dev.status_of(ioctl::GET_VERSION, &[0; 4], vec![0; 24]),
        status::INVALID_PARAMETER,
    );
    r.expect("GET_VERSION, short output", dev.status_of(ioctl::GET_VERSION, &[], vec![0; 8]), status::BUFFER_TOO_SMALL);
    stats_request(r, &dev);
    let second = Device::open(path);
    r.check(
        "second open refused",
        matches!(&second, Err(e) if e.win32 == status::win32::ACCESS_DENIED || e.win32 == status::win32::SHARING_VIOLATION),
        format_args!("{:?}", second.as_ref().err().map(|e| e.to_string())),
    );
    facts
}

fn hci(r: &mut Report, path: &str, l: &Layout) {
    println!("== 2. interface 0: HCI Reset, events, ACL");
    let Some(dev) = open_checked(r, path) else { return };
    r.expect(
        "transfer before claim",
        dev.status_of(ioctl::READ_PIPE, &pipe_req(l.event_in, 100), vec![0; 64]),
        status::INVALID_PARAMETER,
    );
    r.expect("CLAIM_INTERFACE 0", dev.status_of(ioctl::CLAIM_INTERFACE, &interface_req(0, 0), vec![]), status::SUCCESS);
    match dev.call(ioctl::GET_ALT_SETTING, &interface_req(0, 0), vec![0; 4]) {
        Ok(b) => r.check(
            "GET_ALT_SETTING 0",
            InterfaceRequest::decode(&b).is_some_and(|x| x.alt == 0),
            format_args!("{b:02X?}"),
        ),
        Err(e) => r.check("GET_ALT_SETTING 0", false, e),
    };
    match dev.call(ioctl::QUERY_PIPES, &interface_req(0, 0), vec![0; 32 * PipeEntry::SIZE]) {
        Ok(b) => {
            let pipes: Vec<_> = b.chunks(PipeEntry::SIZE).filter_map(PipeEntry::decode).collect();
            let kinds_ok = pipes.iter().any(|p| p.address == l.event_in && p.kind == PIPE_INTERRUPT)
                && pipes.iter().any(|p| p.address == l.acl_in && p.kind == PIPE_BULK);
            r.check("QUERY_PIPES 0/0", kinds_ok, format_args!("{pipes:?}"))
        }
        Err(e) => r.check("QUERY_PIPES 0/0", false, e),
    };

    // GET_DESCRIPTOR(device) over CONTROL_IN
    let get_dev = ControlRequest { setup: [0x80, 6, 0, 1, 0, 0, 18, 0], timeout_ms: 1000, flags: 0 };
    match dev.call(ioctl::CONTROL_IN, &get_dev.to_bytes(), vec![0; 18]) {
        Ok(b) => {
            r.check("CONTROL_IN GET_DESCRIPTOR(device)", b.len() == 18 && b[1] == 1, format_args!("{} bytes", b.len()))
        }
        Err(e) => r.check("CONTROL_IN GET_DESCRIPTOR(device)", false, e),
    };
    let set_config = ControlRequest { setup: [0x00, 9, 1, 0, 0, 0, 0, 0], timeout_ms: 1000, flags: 0 };
    r.expect(
        "SET_CONFIGURATION refused",
        dev.status_of(ioctl::CONTROL_OUT, &set_config.to_bytes(), vec![]),
        status::INVALID_PARAMETER,
    );
    let wrong_dir = ControlRequest { setup: [0x20, 0, 0, 0, 0, 0, 3, 0], timeout_ms: 1000, flags: 0 };
    r.expect(
        "CONTROL_IN with an OUT setup",
        dev.status_of(ioctl::CONTROL_IN, &wrong_dir.to_bytes(), vec![0; 3]),
        status::INVALID_PARAMETER,
    );

    // HCI Reset: the event read is pending before the command goes out
    let first = dev.start(ioctl::READ_PIPE, &pipe_req(l.event_in, 0), vec![0; 260]);
    r.expect("HCI Reset over CONTROL_OUT", hci_command(&dev, 0x0C03, &[]), status::SUCCESS);
    match command_complete(&dev, l.event_in, 0x0C03, Some(first)) {
        Ok(p) => r.check(
            "Command Complete (Reset) on the interrupt pipe",
            p.first() == Some(&0),
            format_args!("status {p:02X?}"),
        ),
        Err(e) => r.check("Command Complete (Reset) on the interrupt pipe", false, e),
    };
    r.expect("HCI Read Local Version", hci_command(&dev, 0x1001, &[]), status::SUCCESS);
    match command_complete(&dev, l.event_in, 0x1001, None) {
        Ok(p) if p.len() >= 9 => r.check(
            "Command Complete (Read Local Version)",
            p[0] == 0,
            format_args!(
                "HCI {:#04x} rev {:#06x}, LMP {:#04x} subversion {:#06x}, manufacturer {:#06x}",
                p[1],
                u16::from_le_bytes([p[2], p[3]]),
                p[4],
                u16::from_le_bytes([p[7], p[8]]),
                u16::from_le_bytes([p[5], p[6]])
            ),
        ),
        Ok(p) => r.check("Command Complete (Read Local Version)", false, format_args!("{p:02X?}")),
        Err(e) => r.check("Command Complete (Read Local Version)", false, e),
    };
    read_time(r, &dev, l);
    stats_of_transfers(r, &dev, l);

    // ACL: no remote device, so bulk IN stays pending; test its ends
    r.expect(
        "READ_PIPE bulk IN, 200 ms timeout",
        dev.status_of(ioctl::READ_PIPE, &pipe_req(l.acl_in, 200), vec![0; 1024]),
        status::IO_TIMEOUT,
    );
    let mut io = dev.start(ioctl::READ_PIPE, &pipe_req(l.acl_in, 0), vec![0; 1024]);
    let still = io.wait(LINGER).is_none();
    r.check("bulk IN stays pending", still, "no ACL data without a link");
    io.cancel();
    let st = io.wait(WAIT).unwrap_or(NO_ANSWER);
    r.expect("bulk IN cancelled (CancelIoEx)", st, status::CANCELLED);

    let mut io = dev.start(ioctl::READ_PIPE, &pipe_req(l.acl_in, 0), vec![0; 1024]);
    let _ = io.wait(LINGER);
    r.expect("ABORT_PIPE bulk IN", dev.status_of(ioctl::ABORT_PIPE, &pipe_req(l.acl_in, 0), vec![]), status::SUCCESS);
    r.expect("bulk IN ended by ABORT_PIPE", io.wait(WAIT).unwrap_or(NO_ANSWER), status::CANCELLED);

    let mut io = dev.start(ioctl::READ_PIPE, &pipe_req(l.acl_in, 0), vec![0; 1024]);
    let _ = io.wait(LINGER);
    let reset = dev.status_of(ioctl::RESET_PIPE, &pipe_req(l.acl_in, 0), vec![]);
    r.check("RESET_PIPE bulk IN with a read pending (open point 7)", true, format_args!("RESET_PIPE {reset}"));
    let after = io.wait(LINGER);
    r.note(format_args!(
        "pending read after RESET_PIPE: {}",
        after.map_or("still pending".to_string(), |s| s.to_string())
    ));
    drop(io);
    r.expect(
        "RESET_PIPE bulk IN, idle",
        dev.status_of(ioctl::RESET_PIPE, &pipe_req(l.acl_in, 0), vec![]),
        status::SUCCESS,
    );

    // An ACL packet to a connection that does not exist: the controller
    // drops it, the USB transfer itself succeeds
    let acl = vec![0x01, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00];
    r.expect(
        "WRITE_PIPE bulk OUT (ACL to no link)",
        dev.status_of(ioctl::WRITE_PIPE, &pipe_req(l.acl_out, 1000), acl),
        status::SUCCESS,
    );
    r.expect(
        "WRITE_PIPE to an IN pipe",
        dev.status_of(ioctl::WRITE_PIPE, &pipe_req(l.acl_in, 1000), vec![0; 4]),
        status::INVALID_PARAMETER,
    );
    r.expect("HCI Reset again", hci_command(&dev, 0x0C03, &[]), status::SUCCESS);
    match command_complete(&dev, l.event_in, 0x0C03, None) {
        Ok(p) => r.check("Command Complete (Reset, second)", p.first() == Some(&0), format_args!("{p:02X?}")),
        Err(e) => r.check("Command Complete (Reset, second)", false, e),
    };
    r.expect(
        "RELEASE_INTERFACE 0",
        dev.status_of(ioctl::RELEASE_INTERFACE, &interface_req(0, 0), vec![]),
        status::SUCCESS,
    );
    r.expect(
        "transfer after release",
        dev.status_of(ioctl::READ_PIPE, &pipe_req(l.event_in, 100), vec![0; 64]),
        status::INVALID_PARAMETER,
    );
}

fn close_pending(r: &mut Report, path: &str, l: &Layout) {
    println!("== 3. close with transfers pending, reopen");
    let Some(dev) = open_checked(r, path) else { return };
    r.expect("CLAIM_INTERFACE 0", dev.status_of(ioctl::CLAIM_INTERFACE, &interface_req(0, 0), vec![]), status::SUCCESS);
    let mut ios: Vec<Io> = vec![
        dev.start(ioctl::READ_PIPE, &pipe_req(l.event_in, 0), vec![0; 260]),
        dev.start(ioctl::READ_PIPE, &pipe_req(l.acl_in, 0), vec![0; 1024]),
        dev.start(ioctl::READ_PIPE, &pipe_req(l.acl_in, 0), vec![0; 1024]),
    ];
    std::thread::sleep(LINGER);
    let pending = ios.iter_mut().map(|io| io.wait(Duration::ZERO)).filter(Option::is_none).count();
    r.check("transfers pending before close", pending == ios.len(), format_args!("{pending} of {}", ios.len()));
    let t = Instant::now();
    dev.close();
    for (i, io) in ios.iter_mut().enumerate() {
        let st = io.wait(WAIT).unwrap_or(NO_ANSWER);
        r.expect(&format!("pending transfer {i} ended by the close"), st, status::CANCELLED);
    }
    r.note(format_args!("all ended {} ms after CloseHandle", t.elapsed().as_millis()));
    drop(ios);
    let Some(dev) = open_checked(r, path) else { return };
    r.expect(
        "CLAIM_INTERFACE 0 after reopen",
        dev.status_of(ioctl::CLAIM_INTERFACE, &interface_req(0, 0), vec![]),
        status::SUCCESS,
    );
    r.expect("HCI Reset after reopen", hci_command(&dev, 0x0C03, &[]), status::SUCCESS);
    match command_complete(&dev, l.event_in, 0x0C03, None) {
        Ok(p) => r.check("Command Complete after reopen", p.first() == Some(&0), format_args!("{p:02X?}")),
        Err(e) => r.check("Command Complete after reopen", false, e),
    };
}

struct Streams {
    sin: u32,
    sout: u32,
    packets: u32,
    in_len: u32,
    out_len: u32,
    slots: u32,
}

fn sco_pipes(dev: &Device, alt: u8) -> Option<(PipeEntry, PipeEntry)> {
    let b = dev.call(ioctl::QUERY_PIPES, &interface_req(1, alt), vec![0; 32 * PipeEntry::SIZE]).ok()?;
    let pipes: Vec<_> = b.chunks(PipeEntry::SIZE).filter_map(PipeEntry::decode).collect();
    let i = pipes.iter().find(|p| p.kind == PIPE_ISOCHRONOUS && p.address & 0x80 != 0)?;
    let o = pipes.iter().find(|p| p.kind == PIPE_ISOCHRONOUS && p.address & 0x80 == 0)?;
    Some((*i, *o))
}

fn register(r: &mut Report, dev: &Device, alt: u8) -> Option<Streams> {
    let (pin, pout) = sco_pipes(dev, alt)?;
    let (slots, packets) = (4, 8);
    let in_req =
        IsochRegister { pipe: pin.address, reserved: [0; 3], slots, packets, packet_len: pin.max_bytes_per_interval };
    let out_len = pout.max_bytes_per_interval * packets;
    let out_req = IsochRegister { pipe: pout.address, reserved: [0; 3], slots, packets: 0, packet_len: out_len };
    let sin = match dev.call(ioctl::ISOCH_REGISTER, &in_req.to_bytes(), vec![0; IsochStream::SIZE]) {
        Ok(b) => IsochStream::decode(&b)?,
        Err(e) => {
            r.check(&format!("ISOCH_REGISTER IN (alt {alt})"), false, e);
            return None;
        }
    };
    r.check(&format!("ISOCH_REGISTER IN (alt {alt})"), sin.stream != 0, format_args!("{sin:?}"));
    let sout = match dev.call(ioctl::ISOCH_REGISTER, &out_req.to_bytes(), vec![0; IsochStream::SIZE]) {
        Ok(b) => IsochStream::decode(&b)?,
        Err(e) => {
            r.check(&format!("ISOCH_REGISTER OUT (alt {alt})"), false, e);
            return None;
        }
    };
    r.check(&format!("ISOCH_REGISTER OUT (alt {alt})"), sout.stream != 0, format_args!("{sout:?}"));
    Some(Streams { sin: sin.stream, sout: sout.stream, packets, in_len: sin.packet_len, out_len, slots })
}

fn isoch_req(stream: u32, slot: u32, flags: u32) -> [u8; 16] {
    IsochTransfer { stream, slot, flags, reserved: 0 }.to_bytes()
}

fn start_round(dev: &Device, s: &Streams, cont: bool) -> (Vec<Io>, Vec<Io>) {
    let flags = if cont { ISOCH_CONTINUE } else { 0 };
    let (_, read_len) = isoch_read_len(s.packets, s.in_len).unwrap_or((0, 0));
    let reads = (0..s.slots)
        .map(|slot| dev.start(ioctl::ISOCH_READ, &isoch_req(s.sin, slot, flags), vec![0; read_len]))
        .collect();
    let writes = (0..s.slots)
        .map(|slot| dev.start(ioctl::ISOCH_WRITE, &isoch_req(s.sout, slot, flags), vec![0; s.out_len as usize]))
        .collect();
    (reads, writes)
}

fn stream(r: &mut Report, dev: &Device, s: &Streams, rounds: u32, label: &str) {
    let (mut ok_reads, mut ok_writes, mut good_packets, mut bad_packets, mut bytes) = (0, 0, 0, 0, 0);
    let mut first_error = None;
    let mut packet_errors = std::collections::BTreeSet::new();
    let t = Instant::now();
    for round in 0..rounds {
        let (mut reads, mut writes) = start_round(dev, s, round > 0);
        for io in reads.iter_mut() {
            let st = io.finish(WAIT);
            if st.ok() {
                ok_reads += 1;
                let data = io.take_data();
                for p in isoch_read_packets(&data, s.packets) {
                    match p {
                        Ok(b) => {
                            good_packets += 1;
                            bytes += b.len();
                        }
                        Err(e) => {
                            bad_packets += 1;
                            packet_errors.insert(e as u32);
                        }
                    }
                }
            } else {
                first_error.get_or_insert(st);
            }
        }
        for io in writes.iter_mut() {
            let st = io.finish(WAIT);
            if st.ok() {
                ok_writes += 1;
            } else {
                first_error.get_or_insert(st);
            }
        }
    }
    let n = rounds * s.slots;
    r.check(
        &format!("ISOCH_READ / ISOCH_WRITE ({label})"),
        ok_reads == n && ok_writes == n,
        format_args!(
            "{ok_reads}/{n} reads, {ok_writes}/{n} writes in {} ms; packets ok {good_packets}, with a USBD error {bad_packets} {packet_errors:08X?}, {bytes} bytes in; first error {}",
            t.elapsed().as_millis(),
            first_error.map_or("none".into(), |e| e.to_string())
        ),
    );
}

/// Reads that come too late: after a pause the USB stack still continues
/// from the frame behind the last transfer, so some or all of a read's
/// packets lie in the past (Microsoft's docs on isochronous transfers).
/// Such a read succeeds with its packets marked (driver README, open point
/// 10).
fn late_reads(r: &mut Report, dev: &Device, s: &Streams) {
    let (_, read_len) = isoch_read_len(s.packets, s.in_len).unwrap_or((0, 0));
    let (mut reads, mut lost, mut errors) = (0u32, 0u32, Vec::new());
    let mut packet_errors = std::collections::BTreeMap::<u32, u32>::new();
    // Below 1024 frames, after which the stack starts the stream anew
    for pause_ms in [5, 20, 50, 100, 300] {
        std::thread::sleep(Duration::from_millis(pause_ms));
        for _ in 0..3 {
            let mut io = dev.start(ioctl::ISOCH_READ, &isoch_req(s.sin, 0, ISOCH_CONTINUE), vec![0; read_len]);
            let st = io.finish(WAIT);
            reads += 1;
            if !st.ok() {
                errors.push(st.to_string());
            }
            // Also after an error: the driver fills in the packet results
            let (_, whole) = io.take_whole();
            let failed: Vec<u32> =
                isoch_read_packets(&whole, s.packets).filter_map(|p| p.err()).map(|e| e as u32).collect();
            lost += u32::from(failed.len() == s.packets as usize);
            failed.iter().for_each(|e| *packet_errors.entry(*e).or_default() += 1);
        }
    }
    r.check(
        "ISOCH_READ after a pause succeeds, also without one good packet",
        errors.is_empty(),
        format_args!(
            "{reads} reads, {lost} without one good packet, packet statuses {packet_errors:08X?}, errors {errors:?}"
        ),
    );
    if lost == 0 {
        r.note("no read lost every packet: this run says nothing about open point 10");
    }
}

fn sco(r: &mut Report, path: &str, l: &Layout) {
    println!("== 4. interface 1: SCO streams");
    if l.sco_alts < 2 {
        r.check("interface 1 has isochronous settings", false, format_args!("{} settings", l.sco_alts));
        return;
    }
    let Some(dev) = open_checked(r, path) else { return };
    r.expect("CLAIM_INTERFACE 1", dev.status_of(ioctl::CLAIM_INTERFACE, &interface_req(1, 0), vec![]), status::SUCCESS);
    for alt in 0..l.sco_alts {
        let p = sco_pipes(&dev, alt);
        r.note(format_args!(
            "alt {alt}: {}",
            p.map_or("no isochronous pair".into(), |(i, o)| format!(
                "IN {:#04x} {} B, OUT {:#04x} {} B",
                i.address, i.max_bytes_per_interval, o.address, o.max_bytes_per_interval
            ))
        ));
    }
    r.expect(
        "QUERY_PIPES of a missing setting",
        dev.status_of(ioctl::QUERY_PIPES, &interface_req(1, 99), vec![0; 384]),
        status::INVALID_PARAMETER,
    );
    r.expect(
        "SET_ALT_SETTING 1/1",
        dev.status_of(ioctl::SET_ALT_SETTING, &interface_req(1, 1), vec![]),
        status::SUCCESS,
    );
    match dev.call(ioctl::GET_ALT_SETTING, &interface_req(1, 0), vec![0; 4]) {
        Ok(b) => r.check(
            "GET_ALT_SETTING 1",
            InterfaceRequest::decode(&b).is_some_and(|x| x.alt == 1),
            format_args!("{b:02X?}"),
        ),
        Err(e) => r.check("GET_ALT_SETTING 1", false, e),
    };
    let Some(s) = register(r, &dev, 1) else { return };
    if let Some((pin, _)) = sco_pipes(&dev, 1) {
        let again = IsochRegister {
            pipe: pin.address,
            reserved: [0; 3],
            slots: 2,
            packets: 8,
            packet_len: pin.max_bytes_per_interval,
        };
        r.expect(
            "second stream on one pipe",
            dev.status_of(ioctl::ISOCH_REGISTER, &again.to_bytes(), vec![0; 16]),
            status::DEVICE_BUSY,
        );
    }
    stream(r, &dev, &s, 20, "alt 1, 20 rounds");

    // A slot with a transfer pending is busy
    let (_, read_len) = isoch_read_len(s.packets, s.in_len).unwrap_or((0, 0));
    let mut a = dev.start(ioctl::ISOCH_READ, &isoch_req(s.sin, 0, 0), vec![0; read_len]);
    let b = dev.status_of(ioctl::ISOCH_READ, &isoch_req(s.sin, 0, 0), vec![0; read_len]);
    r.expect("ISOCH_READ on a busy slot", b, status::DEVICE_BUSY);
    let _ = a.finish(WAIT);
    r.expect(
        "ISOCH_READ on a missing slot",
        dev.status_of(ioctl::ISOCH_READ, &isoch_req(s.sin, 9, 0), vec![0; read_len]),
        status::INVALID_PARAMETER,
    );

    // Change the setting while every slot is pending
    let (mut reads, mut writes) = start_round(&dev, &s, false);
    let t = Instant::now();
    r.expect(
        "SET_ALT_SETTING 1/2 while streaming",
        dev.status_of(ioctl::SET_ALT_SETTING, &interface_req(1, 2), vec![]),
        status::SUCCESS,
    );
    r.note(format_args!("the setting change took {} ms", t.elapsed().as_millis()));
    let ended: Vec<String> = reads.iter_mut().chain(writes.iter_mut()).map(|io| io.finish(WAIT).to_string()).collect();
    let all_back = !ended.iter().any(|e| e.starts_with("Win32 1460"));
    r.check("transfers pending at the change came back", all_back, format_args!("{ended:?}"));
    drop((reads, writes));
    r.expect(
        "old stream after the change",
        dev.status_of(ioctl::ISOCH_READ, &isoch_req(s.sin, 0, 0), vec![0; read_len]),
        status::INVALID_PARAMETER,
    );
    let Some(s2) = register(r, &dev, 2) else { return };
    let counted = stats(r, &dev);
    stream(r, &dev, &s2, 10, "alt 2, 10 rounds");
    let counted = stats_of_streams(r, &dev, counted, "alt 2, 10 rounds");
    late_reads(r, &dev, &s2);
    if let (Some(before), Some(now)) = (counted, stats(r, &dev)) {
        let d = now.since(&before);
        r.note(format_args!(
            "late reads: {} completed, packets failed {}, reads without one good packet {}, gaps {}",
            d.isoch_in.completed, d.isoch_in_packets_failed, d.isoch_reads_lost, d.isoch_gaps
        ));
    }

    // Unregister with a read pending
    let (_, read_len2) = isoch_read_len(s2.packets, s2.in_len).unwrap_or((0, 0));
    let mut pending = dev.start(ioctl::ISOCH_READ, &isoch_req(s2.sin, 0, ISOCH_CONTINUE), vec![0; read_len2]);
    let un = IsochStream { stream: s2.sin, packet_len: 0, reserved: [0; 2] }.to_bytes();
    r.expect(
        "ISOCH_UNREGISTER IN with a read pending",
        dev.status_of(ioctl::ISOCH_UNREGISTER, &un, vec![]),
        status::SUCCESS,
    );
    let st = pending.finish(WAIT);
    r.check("its read came back", st != NO_ANSWER, st);
    let un = IsochStream { stream: s2.sout, packet_len: 0, reserved: [0; 2] }.to_bytes();
    r.expect("ISOCH_UNREGISTER OUT", dev.status_of(ioctl::ISOCH_UNREGISTER, &un, vec![]), status::SUCCESS);
    r.expect("ISOCH_UNREGISTER twice", dev.status_of(ioctl::ISOCH_UNREGISTER, &un, vec![]), status::INVALID_PARAMETER);

    // Close with streams registered and transfers pending
    let Some(s3) = register(r, &dev, 2) else { return };
    let (mut reads, mut writes) = start_round(&dev, &s3, false);
    std::thread::sleep(Duration::from_millis(5));
    dev.close();
    let ended: Vec<String> = reads.iter_mut().chain(writes.iter_mut()).map(|io| io.finish(WAIT).to_string()).collect();
    let all_back = !ended.iter().any(|e| e.starts_with("Win32 1460"));
    r.check("close with streams pending", all_back, format_args!("{ended:?}"));
    drop((reads, writes));
    let Some(dev) = open_checked(r, path) else { return };
    r.expect(
        "CLAIM_INTERFACE 1 after close",
        dev.status_of(ioctl::CLAIM_INTERFACE, &interface_req(1, 0), vec![]),
        status::SUCCESS,
    );
    match dev.call(ioctl::GET_ALT_SETTING, &interface_req(1, 0), vec![0; 4]) {
        Ok(b) => r.check(
            "close put interface 1 back on alt 0",
            InterfaceRequest::decode(&b).is_some_and(|x| x.alt == 0),
            format_args!("{b:02X?}"),
        ),
        Err(e) => r.check("close put interface 1 back on alt 0", false, e),
    };
    r.expect(
        "RELEASE_INTERFACE 1",
        dev.status_of(ioctl::RELEASE_INTERFACE, &interface_req(1, 0), vec![]),
        status::SUCCESS,
    );
}

/// Starts reads on the event and bulk IN pipes of a claimed interface 0
fn start_pending(dev: &Device, l: &Layout) -> Vec<Io> {
    vec![
        dev.start(ioctl::READ_PIPE, &pipe_req(l.event_in, 0), vec![0; 260]),
        dev.start(ioctl::READ_PIPE, &pipe_req(l.acl_in, 0), vec![0; 1024]),
    ]
}

fn cycle(r: &mut Report, path: &str, l: &Layout) {
    println!("== 5b. CYCLE_PORT with transfers pending (the adapter re-enumerates, as on a replug)");
    let Some(dev) = open_checked(r, path) else { return };
    r.expect("CLAIM_INTERFACE 0", dev.status_of(ioctl::CLAIM_INTERFACE, &interface_req(0, 0), vec![]), status::SUCCESS);
    let mut ios = start_pending(&dev, l);
    std::thread::sleep(LINGER);
    let t = Instant::now();
    let mut c = dev.start(ioctl::CYCLE_PORT, &[], vec![]);
    let st = c.wait(Duration::from_secs(15)).unwrap_or(NO_ANSWER);
    r.expect("CYCLE_PORT", st, status::SUCCESS);
    r.note(format_args!("CYCLE_PORT took {} ms", t.elapsed().as_millis()));
    for (i, io) in ios.iter_mut().enumerate() {
        let st = io.wait(WAIT).unwrap_or(NO_ANSWER);
        r.check(
            &format!("pending transfer {i} ended by the cycle"),
            st.is(status::DEVICE_NOT_CONNECTED) || st.is(status::CANCELLED),
            st,
        );
    }
    drop(ios);
    // CYCLE_PORT returns once the hub took the request; the removal follows
    let st = wait_dead(&dev, Duration::from_secs(10));
    r.expect("old handle dies after the cycle", st, status::DEVICE_NOT_CONNECTED);
    r.note(format_args!("old handle dead {} ms after CYCLE_PORT", t.elapsed().as_millis()));
    drop(c);
    dev.close();
    reopen_after(r, l, "cycle");
}

/// Polls the handle until a request fails with something other than
/// success; that status
fn wait_dead(dev: &Device, timeout: Duration) -> Status {
    let t = Instant::now();
    loop {
        let st = dev.status_of(ioctl::GET_DEVICE_INFO, &[], vec![0; 24]);
        if !st.ok() || t.elapsed() >= timeout {
            return st;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn reopen_after(r: &mut Report, l: &Layout, what: &str) {
    let t = Instant::now();
    // The old device interface stays listed until the removal is done
    let mut gone_ms = None;
    while t.elapsed() < Duration::from_secs(10) {
        if find_device(Duration::ZERO).is_none() {
            gone_ms = Some(t.elapsed().as_millis());
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    r.note(format_args!("device interface gone after {gone_ms:?} ms"));
    let Some(path) = find_device(Duration::from_secs(30)) else {
        r.check(&format!("device back after the {what}"), false, "no device interface within 30 s");
        return;
    };
    let mut dev = None;
    while t.elapsed() < Duration::from_secs(30) {
        if let Ok(d) = Device::open(&path) {
            dev = Some(d);
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    r.check(&format!("device back after the {what}"), dev.is_some(), format_args!("{} ms", t.elapsed().as_millis()));
    drop(dev);
    let Some(dev) = open_checked(r, &path) else { return };
    if let Some(s) = stats(r, &dev) {
        r.check(
            &format!("power changes counted after the {what}"),
            s.d0_entries == s.d0_exits + 1,
            format_args!("up {} down {}, opens {}", s.d0_entries, s.d0_exits, s.opens),
        );
    }
    r.expect("CLAIM_INTERFACE 0", dev.status_of(ioctl::CLAIM_INTERFACE, &interface_req(0, 0), vec![]), status::SUCCESS);
    r.expect(&format!("HCI Reset after the {what}"), hci_command(&dev, 0x0C03, &[]), status::SUCCESS);
    match command_complete(&dev, l.event_in, 0x0C03, None) {
        Ok(p) => {
            r.check(&format!("Command Complete after the {what}"), p.first() == Some(&0), format_args!("{p:02X?}"))
        }
        Err(e) => r.check(&format!("Command Complete after the {what}"), false, e),
    };
}

fn hold(r: &mut Report, path: &str, l: &Layout, secs: u64) {
    println!("== hold: transfers pending for {secs} s (unplug or disable the adapter now)");
    let Some(dev) = open_checked(r, path) else { return };
    r.expect("CLAIM_INTERFACE 0", dev.status_of(ioctl::CLAIM_INTERFACE, &interface_req(0, 0), vec![]), status::SUCCESS);
    let mut ios = start_pending(&dev, l);
    let t = Instant::now();
    let mut ended = vec![None; ios.len()];
    while t.elapsed() < Duration::from_secs(secs) && ended.iter().any(Option::is_none) {
        for (i, io) in ios.iter_mut().enumerate() {
            if ended[i].is_none()
                && let Some(st) = io.wait(Duration::from_millis(50))
            {
                println!("      transfer {i} ended after {} ms: {st}", t.elapsed().as_millis());
                ended[i] = Some(st);
            }
        }
    }
    for (i, e) in ended.iter().enumerate() {
        r.check(&format!("hold: transfer {i}"), true, e.map_or("still pending".into(), |s| s.to_string()));
    }
    r.note(format_args!("GET_DEVICE_INFO now: {}", dev.status_of(ioctl::GET_DEVICE_INFO, &[], vec![0; 24])));
}

fn enable_shutdown_privilege() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: our own process token, documented calls, the handle closed.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut luid = LUID::default();
        let ok = LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid).is_ok() && {
            let mut tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
            tp.Privileges[0].Luid = luid;
            tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None).is_ok()
        };
        let _ = CloseHandle(token);
        ok
    }
}

fn sleep_resume(r: &mut Report, path: &str, l: &Layout, secs: u64) {
    println!("== 5a. sleep and resume with the handle open (wake timer {secs} s)");
    let Some(dev) = open_checked(r, path) else { return };
    r.expect("CLAIM_INTERFACE 0", dev.status_of(ioctl::CLAIM_INTERFACE, &interface_req(0, 0), vec![]), status::SUCCESS);
    let mut ios = start_pending(&dev, l);
    std::thread::sleep(LINGER);
    // SAFETY: a waitable timer, no name; relative due time in 100 ns units.
    let timer = unsafe { CreateWaitableTimerW(None, true, PCWSTR::null()) }.expect("CreateWaitableTimerW");
    let due = -((secs as i64) * 10_000_000);
    // SAFETY: our timer; no completion routine; resume = wake the PC.
    let armed = unsafe { SetWaitableTimer(timer, &due, 0, None, None, true) };
    r.check("wake timer", armed.is_ok(), format_args!("{armed:?}"));
    r.check("shutdown privilege", enable_shutdown_privilege(), "SeShutdownPrivilege");
    let t = Instant::now();
    // SAFETY: plain call; sleep (not hibernate), not forced, wake events on.
    let slept = unsafe { SetSuspendState(false, false, false) };
    r.check("SetSuspendState", slept, format_args!("returned after {} ms", t.elapsed().as_millis()));
    // SAFETY: our timer.
    unsafe {
        let _ = WaitForSingleObject(timer, 5000);
        let _ = CloseHandle(timer);
    }
    for (i, io) in ios.iter_mut().enumerate() {
        let st = io.wait(WAIT).unwrap_or(NO_ANSWER);
        r.check(
            &format!("pending transfer {i} after resume"),
            st.is(status::DEVICE_NOT_CONNECTED) || st.is(status::CANCELLED),
            st,
        );
    }
    drop(ios);
    r.expect(
        "old handle after resume",
        dev.status_of(ioctl::GET_DEVICE_INFO, &[], vec![0; 24]),
        status::DEVICE_NOT_CONNECTED,
    );
    dev.close();
    reopen_after(r, l, "resume");
}

/// Opens the device while impersonating this process's token with
/// Administrators turned deny-only and every privilege dropped, as UAC's
/// filtered token has it. The open's status (OK when it opened).
fn open_filtered(path: &str) -> Status {
    let mut token = HANDLE::default();
    let mut restricted = HANDLE::default();
    let mut sid = [0u8; 68];
    let mut sid_len = sid.len() as u32;
    let psid = PSID(sid.as_mut_ptr().cast());
    // SAFETY: our own process token; a SID buffer of SECURITY_MAX_SID_SIZE;
    // the impersonation is undone and both handles closed before return.
    unsafe {
        if let Err(e) =
            OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_IMPERSONATE, &mut token)
        {
            return win32_of(&e);
        }
        if let Err(e) = CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(psid), &mut sid_len) {
            let _ = CloseHandle(token);
            return win32_of(&e);
        }
        let disable = [SID_AND_ATTRIBUTES { Sid: psid, Attributes: 0 }];
        let made = CreateRestrictedToken(token, DISABLE_MAX_PRIVILEGE, Some(&disable), None, None, &mut restricted);
        let _ = CloseHandle(token);
        if let Err(e) = made {
            return win32_of(&e);
        }
        if let Err(e) = ImpersonateLoggedOnUser(restricted) {
            let _ = CloseHandle(restricted);
            return win32_of(&e);
        }
        let result = Device::open(path).map(drop);
        let _ = RevertToSelf();
        let _ = CloseHandle(restricted);
        match result {
            Ok(()) => Status::OK,
            Err(e) => e,
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let what = args.next().unwrap_or_else(|| "all".into());
    let secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(20);
    let mut r = Report::default();
    let Some(path) = find_device(Duration::from_secs(5)) else {
        println!("FAIL  no device with the driver's interface {}", driver_proto::INTERFACE_GUID_STR);
        std::process::exit(1);
    };
    if what == "open-filtered" {
        // As a non-elevated process of an administrator: Administrators
        // deny-only. The device's security allows only SYSTEM and
        // Administrators, so this open must fail with access denied.
        let st = open_filtered(&path);
        r.check("open with Administrators deny-only is refused", st.win32 == status::win32::ACCESS_DENIED, st);
        std::process::exit(r.failed as i32);
    }
    if what == "open" {
        if let Some(dev) = open_checked(&mut r, &path) {
            drop(dev);
        }
        std::process::exit(r.failed as i32);
    }
    let Some((layout, _)) = basic(&mut r, &path) else {
        std::process::exit(r.failed.max(1) as i32);
    };
    let all = what == "all";
    if all || what == "hci" {
        hci(&mut r, &path, &layout);
    }
    if all || what == "close" {
        close_pending(&mut r, &path, &layout);
    }
    if all || what == "sco" {
        sco(&mut r, &path, &layout);
    }
    if all || what == "cycle" {
        cycle(&mut r, &path, &layout);
    }
    if what == "hold" {
        hold(&mut r, &path, &layout, secs);
    }
    if what == "sleep" {
        sleep_resume(&mut r, &path, &layout, secs);
    }
    println!("== {} passed, {} failed", r.passed, r.failed);
    std::process::exit(r.failed as i32);
}
