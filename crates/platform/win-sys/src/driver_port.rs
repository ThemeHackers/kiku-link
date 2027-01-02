//! Overlapped DeviceIoControl on a device of BlueCaster's own drivers (the
//! driver link of hci-transport, the cable reader of audio-capture): find
//! their devices by their device interface, open one, and run IOCTLs that
//! complete on an event.
//!
//! The requests and their layouts are the driver-proto and
//! audio-driver-proto crates'; this module only moves bytes. Each [`DriverIo`] owns its input and data buffers at a
//! fixed heap address and its OVERLAPPED until the driver has completed it.
//! Drop cancels a pending request and waits for it; one that does not come
//! back leaks its buffers instead of freeing memory the driver may still
//! write (as the isochronous slots of [`crate::usb_isoch`] do).
//!
//! Errors are Win32 error codes (`GetLastError`).

use std::ptr::NonNull;
use std::sync::Arc;
use std::time::Duration;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_IDW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS, DIGCF_DEVICEINTERFACE,
    DIGCF_PRESENT, MAX_DEVICE_ID_LEN, SP_DEVICE_INTERFACE_DATA, SPDRP_COMPATIBLEIDS, SPDRP_DEVICEDESC,
    SPDRP_FRIENDLYNAME, SPDRP_HARDWAREID, SPDRP_SERVICE, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_NO_MORE_ITEMS, GENERIC_READ, GENERIC_WRITE, HANDLE,
    WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_MODE, FILE_SHARE_NONE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::{GUID, HSTRING, PCWSTR};

use crate::usb_adapters::DevInfoSet;
use crate::usb_isoch::{Event, WaitHandle, Win32Error, code, millis};

/// A GUID, for [`devices`]
pub use windows::core::GUID as Guid;

/// How long Drop waits for a cancelled request
const CANCEL_WAIT: Duration = Duration::from_millis(1000);

/// A device that offers the driver's device interface
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriverDevice {
    /// The interface path to open
    pub path: String,
    pub instance_id: String,
    /// The device's function driver service
    pub service: Option<String>,
    pub name: Option<String>,
    pub hardware_ids: Vec<String>,
    pub compatible_ids: Vec<String>,
}

/// The present devices with device interface `guid`
pub fn devices(guid: &GUID) -> Result<Vec<DriverDevice>, Win32Error> {
    // SAFETY: interface class GUID and flags as documented; no window.
    let set = DevInfoSet(
        unsafe { SetupDiGetClassDevsW(Some(guid), PCWSTR::null(), None, DIGCF_DEVICEINTERFACE | DIGCF_PRESENT) }
            .map_err(|e| code(&e))?,
    );
    let mut result = Vec::new();
    for index in 0.. {
        let mut intf =
            SP_DEVICE_INTERFACE_DATA { cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
        // SAFETY: valid set, GUID and out structure with its size set.
        if let Err(e) = unsafe { SetupDiEnumDeviceInterfaces(set.0, None, guid, index, &mut intf) } {
            if e.code() != ERROR_NO_MORE_ITEMS.to_hresult() {
                return Err(code(&e));
            }
            break;
        }
        let Some((path, data)) = set.interface_detail(&intf) else { continue };
        let Some(instance_id) = set.instance_id(&data) else { continue };
        result.push(DriverDevice {
            path,
            instance_id,
            service: set.registry_string(&data, SPDRP_SERVICE),
            name: set
                .registry_string(&data, SPDRP_FRIENDLYNAME)
                .or_else(|| set.registry_string(&data, SPDRP_DEVICEDESC)),
            hardware_ids: set.registry_multi_sz(&data, SPDRP_HARDWAREID),
            compatible_ids: set.registry_multi_sz(&data, SPDRP_COMPATIBLEIDS),
        });
    }
    Ok(result)
}

/// The instance ID of the parent of the present device `instance_id`
pub fn parent(instance_id: &str) -> Option<String> {
    let (mut device, mut parent) = (0, 0);
    let mut id = [0u16; MAX_DEVICE_ID_LEN as usize + 1];
    // SAFETY: a NUL-terminated ID, valid out pointers, and a buffer whose
    // length the binding passes on.
    let found = unsafe {
        CM_Locate_DevNodeW(&mut device, &HSTRING::from(instance_id), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS
            && CM_Get_Parent(&mut parent, device, 0) == CR_SUCCESS
            && CM_Get_Device_IDW(parent, &mut id, 0) == CR_SUCCESS
    };
    found.then(|| String::from_utf16_lossy(id.split(|&c| c == 0).next().unwrap_or_default()))
}

/// Whether service `name` is installed: None when the service manager
/// cannot be asked
pub fn service_installed(name: &str) -> Option<bool> {
    match crate::service_query::query(name) {
        Ok(crate::service_query::ServiceInfo::NotInstalled) => Some(false),
        Ok(_) => Some(true),
        Err(_) => None,
    }
}

/// Interrupt time in 100 ns units, precise (QueryInterruptTimePrecise): the
/// clock of the driver's read completion times (driver_proto::PIPE_READ_TIME,
/// KeQueryInterruptTimePrecise in the driver)
pub fn interrupt_time_precise() -> u64 {
    // SAFETY: no arguments; reads the system's interrupt time.
    unsafe { windows::Win32::System::WindowsProgramming::QueryInterruptTimePrecise() }
}

struct FileHandle(HANDLE);

// SAFETY: a file handle may be used from any thread; DeviceIoControl,
// GetOverlappedResult and CancelIoEx are thread-safe.
unsafe impl Send for FileHandle {}
// SAFETY: as above.
unsafe impl Sync for FileHandle {}

impl Drop for FileHandle {
    fn drop(&mut self) {
        // SAFETY: opened by CreateFileW, closed only here, after every
        // DriverIo on it (they hold an Arc of it).
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// An open device of the driver (overlapped)
#[derive(Clone)]
pub struct DriverFile(Arc<FileHandle>);

impl DriverFile {
    /// Opens the interface path for overlapped I/O, not shared
    pub fn open(path: &str) -> Result<DriverFile, Win32Error> {
        Self::open_with(path, (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_NONE)
    }

    /// Opens the interface path to ask only, beside other programs: for a
    /// device that signed-in users may read but not write
    pub fn open_to_ask(path: &str) -> Result<DriverFile, Win32Error> {
        Self::open_with(path, GENERIC_READ.0, FILE_SHARE_READ | FILE_SHARE_WRITE)
    }

    fn open_with(path: &str, access: u32, share: FILE_SHARE_MODE) -> Result<DriverFile, Win32Error> {
        // SAFETY: a NUL-terminated path; no security attributes or template.
        let handle = unsafe {
            CreateFileW(
                &HSTRING::from(path),
                access,
                share,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(|e| code(&e))?;
        Ok(DriverFile(Arc::new(FileHandle(handle))))
    }

    /// For [`crate::handle_notify`]
    pub(crate) fn raw(&self) -> HANDLE {
        self.0.0
    }

    /// Starts IOCTL `ioctl` with `input` and the data buffer `buffer` (the
    /// output buffer; for METHOD_IN_DIRECT codes the bytes sent). Ok: the
    /// request is pending or done; collect it with [`DriverIo::poll`].
    pub fn start(&self, ioctl: u32, input: &[u8], buffer: Vec<u8>) -> Result<DriverIo, Win32Error> {
        let event = Event::new(true)?;
        let mut io = DriverIo {
            file: self.0.clone(),
            ov: NonNull::from(Box::leak(Box::new(OVERLAPPED { hEvent: event.raw(), ..Default::default() }))),
            event,
            input: RawBuf::new(input.to_vec()),
            buffer: RawBuf::new(buffer),
            pending: false,
            result: None,
        };
        let mut returned = 0u32;
        // SAFETY: the handle is open (self); both buffers and the
        // OVERLAPPED are owned by `io` at fixed heap addresses and stay
        // allocated until the request has completed (Drop waits for it or
        // leaks them); the event is io's own.
        let r = unsafe {
            DeviceIoControl(
                self.0.0,
                ioctl,
                io.input.ptr_or_none().map(|p| p.cast_const().cast()),
                io.input.len as u32,
                io.buffer.ptr_or_none().map(|p| p.cast()),
                io.buffer.len as u32,
                Some(&mut returned),
                Some(io.ov.as_ptr()),
            )
        };
        match r {
            Ok(()) => io.pending = true,
            Err(e) if code(&e) == ERROR_IO_PENDING.0 => io.pending = true,
            Err(e) => return Err(code(&e)),
        }
        Ok(io)
    }
}

/// A heap buffer the driver may use while a request is pending: reached
/// only through its raw parts until the request has completed
struct RawBuf {
    ptr: NonNull<u8>,
    len: usize,
    cap: usize,
}

// SAFETY: owned memory; only the owner (and the driver, while pending)
// touches it.
unsafe impl Send for RawBuf {}

impl RawBuf {
    fn new(v: Vec<u8>) -> RawBuf {
        let mut v = std::mem::ManuallyDrop::new(v);
        let (len, cap) = (v.len(), v.capacity());
        // A Vec's pointer is never null (dangling when empty)
        let ptr = NonNull::new(v.as_mut_ptr()).unwrap_or(NonNull::dangling());
        RawBuf { ptr, len, cap }
    }

    fn ptr_or_none(&self) -> Option<*mut u8> {
        (self.len > 0).then_some(self.ptr.as_ptr())
    }

    /// The buffer back (no request uses it any more)
    fn take(&mut self) -> Vec<u8> {
        let old = std::mem::replace(self, RawBuf::new(Vec::new()));
        let (ptr, len, cap) = (old.ptr, old.len, old.cap);
        // Not dropped: its parts become the Vec below
        std::mem::forget(old);
        // SAFETY: the raw parts of a Vec<u8> made in `new`, taken once
        // (self now holds an empty Vec's parts).
        unsafe { Vec::from_raw_parts(ptr.as_ptr(), len, cap) }
    }

    fn as_slice(&self) -> &[u8] {
        // SAFETY: len initialised bytes of the allocation; called only when
        // no request uses the buffer (DriverIo::buffer checks).
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for RawBuf {
    fn drop(&mut self) {
        drop(self.take());
    }
}

/// One IOCTL on a [`DriverFile`], pending until [`poll`](Self::poll) gives
/// its result
pub struct DriverIo {
    file: Arc<FileHandle>,
    ov: NonNull<OVERLAPPED>,
    event: Event,
    input: RawBuf,
    buffer: RawBuf,
    pending: bool,
    result: Option<Result<u32, Win32Error>>,
}

// SAFETY: the OVERLAPPED and buffers are owned by this object and used only
// by its owner (and the driver while pending).
unsafe impl Send for DriverIo {}

impl DriverIo {
    /// For [`crate::usb_isoch::wait_any`]: signalled when the request
    /// completes
    pub fn wait_handle(&self) -> WaitHandle<'_> {
        self.event.wait_handle()
    }

    /// The result once the request has completed: Ok(bytes returned) or
    /// the error; None while it is pending
    pub fn poll(&mut self) -> Option<Result<u32, Win32Error>> {
        if self.pending {
            let mut bytes = 0u32;
            // SAFETY: the OVERLAPPED of the request started on this handle;
            // no wait (bWait false).
            let r = unsafe { GetOverlappedResult(self.file.0, self.ov.as_ptr(), &mut bytes, false) };
            match r {
                Err(e) if code(&e) == ERROR_IO_INCOMPLETE.0 => return None,
                Err(e) => self.result = Some(Err(code(&e))),
                Ok(()) => self.result = Some(Ok(bytes)),
            }
            self.pending = false;
        }
        self.result
    }

    /// Asks the driver to cancel the request (it completes, cancelled or
    /// not, later)
    pub fn cancel(&self) {
        if self.pending {
            // SAFETY: the handle and this request's OVERLAPPED.
            let _ = unsafe { CancelIoEx(self.file.0, Some(self.ov.as_ptr())) };
        }
    }

    /// The data buffer of a completed request (empty while pending)
    pub fn buffer(&self) -> &[u8] {
        if self.pending { &[] } else { self.buffer.as_slice() }
    }

    /// Takes the data buffer of a completed request (empty while pending)
    pub fn take_buffer(&mut self) -> Vec<u8> {
        if self.pending { Vec::new() } else { self.buffer.take() }
    }
}

impl Drop for DriverIo {
    fn drop(&mut self) {
        if self.pending {
            self.cancel();
            // SAFETY: the request's own event.
            let _ = unsafe { WaitForSingleObject(self.event.raw(), millis(CANCEL_WAIT)) } == WAIT_OBJECT_0;
            if self.poll().is_none() {
                tracing::error!("driver: a cancelled request did not return; its buffers are left allocated");
                // The driver may still write them: leaked on purpose
                std::mem::forget(std::mem::replace(&mut self.input, RawBuf::new(Vec::new())));
                std::mem::forget(std::mem::replace(&mut self.buffer, RawBuf::new(Vec::new())));
                std::mem::forget(std::mem::replace(&mut self.event, Event::leaked()));
                return;
            }
        }
        // SAFETY: allocated by Box in start; the request has completed.
        drop(unsafe { Box::from_raw(self.ov.as_ptr()) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_buffers_give_back_what_they_took() {
        let mut b = RawBuf::new(vec![1, 2, 3]);
        assert_eq!(b.as_slice(), &[1, 2, 3]);
        assert!(b.ptr_or_none().is_some());
        let v = b.take();
        assert_eq!(v, vec![1, 2, 3]);
        assert!(b.ptr_or_none().is_none());
        assert!(b.take().is_empty());
    }

    #[test]
    fn interrupt_time_runs_forward_in_100_ns_steps() {
        let a = interrupt_time_precise();
        std::thread::sleep(Duration::from_millis(20));
        let b = interrupt_time_precise();
        // 20 ms or more, and not wildly more (a busy machine may oversleep)
        assert!(b - a >= 190_000 && b - a < 50_000_000, "{a} -> {b}");
    }

    #[test]
    fn a_missing_device_fails_to_open() {
        // ERROR_FILE_NOT_FOUND or ERROR_PATH_NOT_FOUND
        let e = DriverFile::open(r"\\?\bluecaster-test#no-such-device").err();
        assert!(matches!(e, Some(2 | 3 | 123)), "{e:?}");
    }

    #[test]
    fn every_present_usb_device_has_a_parent() {
        assert_eq!(parent(r"ROOT\BLUECASTER-TEST\0000"), None);
        // GUID_DEVINTERFACE_USB_DEVICE
        let usb = GUID::from_u128(0xa5dcbf10_6530_11d2_901f_00c04fb951ed);
        for d in devices(&usb).unwrap_or_default() {
            assert!(parent(&d.instance_id).is_some_and(|p| !p.is_empty()), "a USB device without a parent");
        }
    }

    #[test]
    fn listing_an_unknown_interface_finds_nothing() {
        let guid = GUID::from_u128(0x0bad_0000_0000_4000_8000_0000_0000_0001);
        assert_eq!(devices(&guid), Ok(Vec::new()));
    }
}
