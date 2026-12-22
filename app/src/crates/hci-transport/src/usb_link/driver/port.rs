//! How the driver link reaches the driver: list its devices, open one,
//! start an IOCTL and collect it. [`SystemPort`] is Windows (win-sys
//! driver_port); the tests put an in-memory driver behind the same traits.

use std::time::Duration;

use win_sys::driver_port::{self, DriverFile, DriverIo};
use win_sys::usb_isoch::{self, WaitHandle, Win32Error};

/// A device of the driver, as Windows lists it
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PortDevice {
    /// What [`DriverPort::open`] takes
    pub path: String,
    pub instance_id: String,
    /// The function driver's service
    pub service: Option<String>,
    pub name: Option<String>,
    pub compatible_ids: Vec<String>,
}

/// Where the driver's devices are
pub trait DriverPort: Send + Sync + 'static {
    type File: PortFile;

    /// Whether the driver's service is installed; Err: Windows could not
    /// be asked
    fn installed(&self) -> Result<bool, String>;
    fn devices(&self) -> Result<Vec<PortDevice>, String>;
    /// Whether this process may open the driver's devices: their security
    /// (the INF's) lets only LocalSystem and elevated administrators in.
    /// None: it cannot be checked (the open then tells).
    fn may_open(&self) -> Option<bool>;
    fn open(&self, path: &str) -> Result<Self::File, Win32Error>;
}

/// An open device
pub trait PortFile: Send + Sync + 'static {
    type Io: PortIo;

    /// Starts an IOCTL: `input`, and `buffer` as the output buffer (for
    /// METHOD_IN_DIRECT codes, the bytes sent)
    fn start(&self, ioctl: u32, input: &[u8], buffer: Vec<u8>) -> Result<Self::Io, Win32Error>;
}

/// A started IOCTL
pub trait PortIo: Send + 'static {
    /// Signalled when it completes
    fn wait_handle(&self) -> WaitHandle<'_>;
    /// Ok(bytes) or the error once complete; None while pending
    fn poll(&mut self) -> Option<Result<u32, Win32Error>>;
    fn cancel(&self);
    /// The data buffer, once complete (empty before)
    fn take_buffer(&mut self) -> Vec<u8>;
}

/// ERROR_SEM_TIMEOUT: a request that did not complete in time
pub(crate) const TIMED_OUT: Win32Error = driver_proto::status::win32::SEM_TIMEOUT;
/// How long a cancelled request may take to come back
pub(crate) const CANCEL_WAIT: Duration = Duration::from_millis(1000);

/// Waits up to `timeout` for `io`; then cancels it and waits
/// [`CANCEL_WAIT`] more. Its result, or [`TIMED_OUT`] if it never came back
/// (the port then keeps its buffers).
pub(crate) fn finish<I: PortIo>(io: &mut I, timeout: Duration) -> Result<u32, Win32Error> {
    if let Some(r) = wait(io, timeout) {
        return r;
    }
    io.cancel();
    match wait(io, CANCEL_WAIT) {
        Some(Err(e)) if e == driver_proto::status::win32::OPERATION_ABORTED => Err(TIMED_OUT),
        Some(r) => r,
        None => Err(TIMED_OUT),
    }
}

/// The result of `io` within `timeout`
pub(crate) fn wait<I: PortIo>(io: &mut I, timeout: Duration) -> Option<Result<u32, Win32Error>> {
    if let Some(r) = io.poll() {
        return Some(r);
    }
    usb_isoch::wait_any(&[io.wait_handle()], timeout);
    io.poll()
}

/// One IOCTL to its end: Ok(the data buffer cut to the bytes returned)
pub(crate) fn call<F: PortFile>(
    file: &F,
    ioctl: u32,
    input: &[u8],
    buffer: Vec<u8>,
    timeout: Duration,
) -> Result<Vec<u8>, Win32Error> {
    let mut io = file.start(ioctl, input, buffer)?;
    let n = finish(&mut io, timeout)?;
    let mut data = io.take_buffer();
    data.truncate(n as usize);
    Ok(data)
}

/// Windows: SetupAPI and the service manager for the lists, overlapped
/// DeviceIoControl for the requests
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemPort;

impl DriverPort for SystemPort {
    type File = DriverFile;

    fn installed(&self) -> Result<bool, String> {
        driver_port::service_installed(driver_proto::SERVICE_NAME)
            .ok_or_else(|| "the service manager could not be asked".to_owned())
    }

    fn devices(&self) -> Result<Vec<PortDevice>, String> {
        let p = driver_proto::INTERFACE_GUID;
        let guid = windows_guid(p.data1, p.data2, p.data3, p.data4);
        let devices = driver_port::devices(&guid).map_err(|e| format!("error {e}"))?;
        Ok(devices
            .into_iter()
            .map(|d| PortDevice {
                path: d.path,
                instance_id: d.instance_id,
                service: d.service,
                name: d.name,
                compatible_ids: d.compatible_ids,
            })
            .collect())
    }

    fn may_open(&self) -> Option<bool> {
        win_sys::elevation::is_system_or_admin()
    }

    fn open(&self, path: &str) -> Result<DriverFile, Win32Error> {
        DriverFile::open(path)
    }
}

fn windows_guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> win_sys::driver_port::Guid {
    win_sys::driver_port::Guid::from_values(data1, data2, data3, data4)
}

impl PortFile for DriverFile {
    type Io = DriverIo;

    fn start(&self, ioctl: u32, input: &[u8], buffer: Vec<u8>) -> Result<DriverIo, Win32Error> {
        DriverFile::start(self, ioctl, input, buffer)
    }
}

impl PortIo for DriverIo {
    fn wait_handle(&self) -> WaitHandle<'_> {
        DriverIo::wait_handle(self)
    }

    fn poll(&mut self) -> Option<Result<u32, Win32Error>> {
        DriverIo::poll(self)
    }

    fn cancel(&self) {
        DriverIo::cancel(self)
    }

    fn take_buffer(&mut self) -> Vec<u8> {
        DriverIo::take_buffer(self)
    }
}
