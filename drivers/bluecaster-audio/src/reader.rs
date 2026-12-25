//! A cable's private device, from which a program reads the speaker's audio
//! (audio-driver-proto has the contract).
//!
//! A child device of its own, because the audio device's requests belong to
//! ACX and its security must let the Windows audio service in. The child is
//! raw (it needs no driver of its own) and opens only for SYSTEM and
//! Administrators. Any number of handles can ask for the cable's status;
//! only one of them can read ([`Reader::claim`]).
//!
//! The streams complete the reads ([`Reader::take`]). The queue of pending
//! reads belongs to the child, which Windows removes before the audio
//! device: [`Reader`] holds the queue only while the child is started.

use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::mem::size_of;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use audio_driver_proto::check::{self, Invalid};
use audio_driver_proto::{INTERFACE_GUID, PacketHeader, VersionInfo, ioctl};
use wdk_sys::{
    _WDF_FILEOBJECT_CLASS, _WDF_IO_QUEUE_DISPATCH_TYPE, _WDF_TRI_STATE, GUID, NTSTATUS, PVOID, PWDFDEVICE_INIT,
    STATUS_BUFFER_TOO_SMALL, STATUS_INSUFFICIENT_RESOURCES, STATUS_INVALID_DEVICE_REQUEST, STATUS_INVALID_PARAMETER,
    STATUS_SHARING_VIOLATION, STATUS_SUCCESS, ULONG, UNICODE_STRING, WDF_DEVICE_PNP_CAPABILITIES,
    WDF_FILEOBJECT_CONFIG, WDF_IO_QUEUE_CONFIG, WDF_PNPPOWER_EVENT_CALLBACKS, WDFCMRESLIST, WDFDEVICE, WDFFILEOBJECT,
    WDFQUEUE, WDFREQUEST, WDFSPINLOCK, call_unsafe_wdf_function_binding,
};

use crate::device;
use crate::wdf::{attributes_parent, attributes_with, check, context, locked, status, utf16};

static INTERFACE: GUID =
    GUID { Data1: INTERFACE_GUID.0, Data2: INTERFACE_GUID.1, Data3: INTERFACE_GUID.2, Data4: INTERFACE_GUID.3 };
/// The System class: Device Manager lists the child there when it shows
/// hidden devices
static CLASS_SYSTEM: GUID =
    GUID { Data1: 0x4D36_E97D, Data2: 0xE325, Data3: 0x11CE, Data4: [0xBF, 0xC1, 0x08, 0x00, 0x2B, 0xE1, 0x03, 0x18] };
/// SYSTEM and Administrators
static SECURITY: [u16; 27] = utf16(b"D:P(A;;GA;;;SY)(A;;GA;;;BA)");
static DEVICE_ID: [u16; 22] = utf16(br"BlueCasterAudio\Reader");
static INSTANCE_ID: [u16; 1] = utf16(b"0");
/// wdm.h: the security applies to every name below the device too
const FILE_DEVICE_SECURE_OPEN: ULONG = 0x100;

/// The driver file's version, from Cargo.toml
const DRIVER_VERSION: [u16; 4] = [
    number(env!("CARGO_PKG_VERSION_MAJOR")),
    number(env!("CARGO_PKG_VERSION_MINOR")),
    number(env!("CARGO_PKG_VERSION_PATCH")),
    0,
];

const fn number(text: &str) -> u16 {
    match u16::from_str_radix(text, 10) {
        Ok(number) => number,
        Err(_) => panic!("a version number above 65535"),
    }
}

/// Where the streams find the app's pending reads; part of the audio
/// device's context
pub struct Reader {
    /// Guards `queue`
    lock: WDFSPINLOCK,
    /// The pending reads; null while the child device is not started
    queue: UnsafeCell<WDFQUEUE>,
    last_stream: AtomicU32,
    /// The handle whose reads the driver takes; null if there is none. Only
    /// compared, never used.
    owner: AtomicPtr<c_void>,
}

impl Reader {
    /// # Safety
    /// `device` is the live audio device, at PASSIVE_LEVEL.
    pub unsafe fn new(device: WDFDEVICE) -> Result<Self, NTSTATUS> {
        let mut attributes = attributes_parent(device.cast());
        let mut lock: WDFSPINLOCK = null_mut();
        // SAFETY: all pointers are valid for the call.
        check(unsafe { call_unsafe_wdf_function_binding!(WdfSpinLockCreate, &mut attributes, &mut lock) })?;
        Ok(Self {
            lock,
            queue: UnsafeCell::new(null_mut()),
            last_stream: AtomicU32::new(0),
            owner: AtomicPtr::new(null_mut()),
        })
    }

    /// The number of a new stream, never 0
    pub fn next_stream(&self) -> u32 {
        match self.last_stream.fetch_add(1, Ordering::Relaxed).wrapping_add(1) {
            0 => self.next_stream(),
            number => number,
        }
    }

    /// Whether `file` is the reader, which it becomes if there is none
    fn claim(&self, file: WDFFILEOBJECT) -> bool {
        let file = file.cast();
        match self.owner.compare_exchange(null_mut(), file, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => true,
            Err(owner) => owner == file,
        }
    }

    /// `file` was closed
    fn release(&self, file: WDFFILEOBJECT) {
        // Fails if another handle is the reader
        let _ = self.owner.compare_exchange(file.cast(), null_mut(), Ordering::AcqRel, Ordering::Acquire);
    }

    fn has_owner(&self) -> bool {
        !self.owner.load(Ordering::Acquire).is_null()
    }

    fn set_queue(&self, queue: WDFQUEUE) {
        // SAFETY: the lock lives as long as the audio device; the queue is
        // only touched under it.
        unsafe { locked(self.lock, || *self.queue.get() = queue) };
    }

    /// The oldest pending read, if there is one. At IRQL <= DISPATCH_LEVEL.
    pub fn take(&self) -> Option<Read> {
        // SAFETY: as in set_queue(). A queue in the cell is live: the child
        // clears the cell before its queues go.
        let request = unsafe {
            locked(self.lock, || {
                let queue = *self.queue.get();
                let mut request: WDFREQUEST = null_mut();
                if !queue.is_null() {
                    // Fails when the queue is empty; request stays null
                    let _ = call_unsafe_wdf_function_binding!(WdfIoQueueRetrieveNextRequest, queue, &mut request);
                }
                request
            })
        };
        if request.is_null() {
            return None;
        }
        let (mut buffer, mut length): (PVOID, usize) = (null_mut(), 0);
        // SAFETY: the request is the driver's until it completes it; both
        // pointers are valid.
        let found = unsafe {
            call_unsafe_wdf_function_binding!(
                WdfRequestRetrieveOutputBuffer,
                request,
                PacketHeader::SIZE,
                &mut buffer,
                &mut length
            )
        };
        if found < 0 {
            // No memory to map the app's buffer
            complete(request, found, 0);
            return None;
        }
        Some(Read { request, buffer: buffer.cast(), length })
    }
}

/// A read the driver has to complete with [`Read::finish`]
#[must_use]
pub struct Read {
    request: WDFREQUEST,
    buffer: *mut u8,
    /// Bytes the buffer holds, header included
    pub length: usize,
}

impl Read {
    /// Room for audio, behind the header
    pub fn audio(&self) -> *mut u8 {
        // take() asked for a buffer that holds the header
        self.buffer.wrapping_add(PacketHeader::SIZE)
    }

    /// Writes the header and completes the read; its audio is in place.
    pub fn finish(self, header: &PacketHeader) {
        let bytes = header.to_bytes();
        // SAFETY: the buffer is mapped until the request completes and holds
        // at least the header.
        unsafe { self.buffer.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
        complete(self.request, STATUS_SUCCESS, bytes.len() + header.bytes as usize);
    }
}

/// Completes a request the driver owns; it is gone afterwards.
fn complete(request: WDFREQUEST, status: NTSTATUS, information: usize) {
    // SAFETY: every caller owns the request and drops it here.
    unsafe {
        call_unsafe_wdf_function_binding!(WdfRequestCompleteWithInformation, request, status, information as u64)
    };
}

struct ChildContext {
    /// The reads that wait for audio
    pending: WDFQUEUE,
}
context!(ChildContext, CHILD_CONTEXT_INFO, child_context);

fn string(text: &'static [u16]) -> UNICODE_STRING {
    let bytes = size_of_val(text) as u16;
    UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: text.as_ptr().cast_mut() }
}

/// Creates the child device; Windows removes it with the audio device.
///
/// # Safety
/// `parent` is the live audio device whose context holds a [`Reader`], from
/// EvtDriverDeviceAdd.
pub unsafe fn create_device(parent: WDFDEVICE) -> Result<(), NTSTATUS> {
    // SAFETY: guaranteed by the caller.
    let mut init = unsafe { call_unsafe_wdf_function_binding!(WdfPdoInitAllocate, parent) };
    if init.is_null() {
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    }
    // SAFETY: init was allocated above.
    let created = unsafe { create_child(&mut init) };
    if !init.is_null() {
        // SAFETY: WdfDeviceCreate clears init when it takes it over, so this
        // one is still the driver's.
        unsafe { call_unsafe_wdf_function_binding!(WdfDeviceInitFree, init) };
    }
    let child = created?;
    // SAFETY: both devices are live. From here on, the parent owns the child.
    check(unsafe { call_unsafe_wdf_function_binding!(WdfFdoAddStaticChild, parent, child) }).inspect_err(|_| {
        // SAFETY: the child is still the driver's.
        unsafe { call_unsafe_wdf_function_binding!(WdfObjectDelete, child.cast()) }
    })
}

/// # Safety
/// `init` comes from WdfPdoInitAllocate, at PASSIVE_LEVEL.
unsafe fn create_child(init: &mut PWDFDEVICE_INIT) -> Result<WDFDEVICE, NTSTATUS> {
    let (id, instance, security) = (string(&DEVICE_ID), string(&INSTANCE_ID), string(&SECURITY));
    let mut callbacks = WDF_PNPPOWER_EVENT_CALLBACKS {
        Size: size_of::<WDF_PNPPOWER_EVENT_CALLBACKS>() as ULONG,
        EvtDevicePrepareHardware: Some(evt_prepare_hardware),
        EvtDeviceReleaseHardware: Some(evt_release_hardware),
        ..Default::default()
    };
    let mut files = WDF_FILEOBJECT_CONFIG {
        Size: size_of::<WDF_FILEOBJECT_CONFIG>() as ULONG,
        EvtFileCleanup: Some(evt_file_cleanup),
        AutoForwardCleanupClose: _WDF_TRI_STATE::WdfUseDefault,
        FileObjectClass: _WDF_FILEOBJECT_CLASS::WdfFileObjectWdfCannotUseFsContexts,
        ..Default::default()
    };
    let mut attributes = attributes_with(&CHILD_CONTEXT_INFO);
    let mut child: WDFDEVICE = null_mut();
    // SAFETY: init is valid until WdfDeviceCreate takes it over; WDF copies
    // the strings and callbacks.
    unsafe {
        check(call_unsafe_wdf_function_binding!(WdfPdoInitAssignDeviceID, *init, &id))?;
        check(call_unsafe_wdf_function_binding!(WdfPdoInitAssignInstanceID, *init, &instance))?;
        check(call_unsafe_wdf_function_binding!(WdfPdoInitAssignRawDevice, *init, &CLASS_SYSTEM))?;
        check(call_unsafe_wdf_function_binding!(WdfDeviceInitAssignSDDLString, *init, &security))?;
        call_unsafe_wdf_function_binding!(WdfDeviceInitSetCharacteristics, *init, FILE_DEVICE_SECURE_OPEN, 1);
        call_unsafe_wdf_function_binding!(WdfDeviceInitSetFileObjectConfig, *init, &mut files, null_mut());
        call_unsafe_wdf_function_binding!(WdfDeviceInitSetPnpPowerEventCallbacks, *init, &mut callbacks);
        check(call_unsafe_wdf_function_binding!(WdfDeviceCreate, init, &mut attributes, &mut child))?;
    }
    // SAFETY: the child was created above; nothing else uses it yet.
    unsafe { set_up_child(child) }.inspect_err(|_| {
        // SAFETY: the parent does not know the child yet, so the driver
        // deletes it.
        unsafe { call_unsafe_wdf_function_binding!(WdfObjectDelete, child.cast()) }
    })?;
    Ok(child)
}

/// # Safety
/// `child` is live and not yet reported, at PASSIVE_LEVEL.
unsafe fn set_up_child(child: WDFDEVICE) -> Result<(), NTSTATUS> {
    let mut capabilities = WDF_DEVICE_PNP_CAPABILITIES {
        Size: size_of::<WDF_DEVICE_PNP_CAPABILITIES>() as ULONG,
        LockSupported: _WDF_TRI_STATE::WdfUseDefault,
        EjectSupported: _WDF_TRI_STATE::WdfUseDefault,
        Removable: _WDF_TRI_STATE::WdfUseDefault,
        DockDevice: _WDF_TRI_STATE::WdfUseDefault,
        UniqueID: _WDF_TRI_STATE::WdfUseDefault,
        SilentInstall: _WDF_TRI_STATE::WdfTrue,
        SurpriseRemovalOK: _WDF_TRI_STATE::WdfTrue,
        HardwareDisabled: _WDF_TRI_STATE::WdfUseDefault,
        NoDisplayInUI: _WDF_TRI_STATE::WdfTrue,
        // WDF_DEVICE_PNP_CAPABILITIES_INIT: not set
        Address: ULONG::MAX,
        UINumber: ULONG::MAX,
    };
    // SAFETY: the child is live; WDF copies the structure and the GUID.
    unsafe {
        call_unsafe_wdf_function_binding!(WdfDeviceSetPnpCapabilities, child, &mut capabilities);
        check(call_unsafe_wdf_function_binding!(WdfDeviceCreateDeviceInterface, child, &INTERFACE, null_mut()))?;
    }
    // Neither queue is power-managed: a pending read must not keep the PC
    // from sleeping
    let mut config = WDF_IO_QUEUE_CONFIG {
        Size: size_of::<WDF_IO_QUEUE_CONFIG>() as ULONG,
        DispatchType: _WDF_IO_QUEUE_DISPATCH_TYPE::WdfIoQueueDispatchParallel,
        PowerManaged: _WDF_TRI_STATE::WdfFalse,
        DefaultQueue: 1,
        EvtIoDeviceControl: Some(evt_ioctl),
        ..Default::default()
    };
    config.Settings.Parallel.NumberOfPresentedRequests = ULONG::MAX;
    // SAFETY: as above.
    let _ = unsafe { create_queue(child, &mut config)? };
    let mut config = WDF_IO_QUEUE_CONFIG {
        Size: size_of::<WDF_IO_QUEUE_CONFIG>() as ULONG,
        DispatchType: _WDF_IO_QUEUE_DISPATCH_TYPE::WdfIoQueueDispatchManual,
        PowerManaged: _WDF_TRI_STATE::WdfFalse,
        ..Default::default()
    };
    // SAFETY: as above; the child has a ChildContext.
    unsafe { (*child_context(child.cast())).pending = create_queue(child, &mut config)? };
    Ok(())
}

/// # Safety
/// `device` is live, at PASSIVE_LEVEL.
unsafe fn create_queue(device: WDFDEVICE, config: &mut WDF_IO_QUEUE_CONFIG) -> Result<WDFQUEUE, NTSTATUS> {
    let mut queue: WDFQUEUE = null_mut();
    // SAFETY: all pointers are valid for the call; no attributes.
    check(unsafe { call_unsafe_wdf_function_binding!(WdfIoQueueCreate, device, config, null_mut(), &mut queue) })?;
    Ok(queue)
}

/// The reader in the context of the child's parent.
///
/// # Safety
/// `child` is live; its parent outlives it.
unsafe fn reader_of<'a>(child: WDFDEVICE) -> &'a Reader {
    // SAFETY: guaranteed by the caller.
    unsafe { device::reader(call_unsafe_wdf_function_binding!(WdfPdoGetParent, child)) }
}

unsafe extern "C" fn evt_prepare_hardware(child: WDFDEVICE, _raw: WDFCMRESLIST, _translated: WDFCMRESLIST) -> NTSTATUS {
    // SAFETY: set_up_child() filled in the child's context.
    unsafe { reader_of(child).set_queue((*child_context(child.cast())).pending) };
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_release_hardware(child: WDFDEVICE, _translated: WDFCMRESLIST) -> NTSTATUS {
    // SAFETY: as above.
    unsafe { reader_of(child).set_queue(null_mut()) };
    STATUS_SUCCESS
}

/// The last handle of a file closed. WDF cancels the reads it left behind.
unsafe extern "C" fn evt_file_cleanup(file: WDFFILEOBJECT) {
    // SAFETY: the file belongs to the child, which is live.
    unsafe { reader_of(call_unsafe_wdf_function_binding!(WdfFileObjectGetDevice, file)).release(file) };
}

unsafe extern "C" fn evt_ioctl(queue: WDFQUEUE, request: WDFREQUEST, output: usize, input: usize, code: ULONG) {
    let refused = match check::request(code, input, output) {
        Ok(()) if code == ioctl::READ => {
            // SAFETY: the queue's device is the child; WDF keeps the request
            // cancelable while it waits in the other queue.
            status(unsafe {
                let child = call_unsafe_wdf_function_binding!(WdfIoQueueGetDevice, queue);
                if reader_of(child).claim(call_unsafe_wdf_function_binding!(WdfRequestGetFileObject, request)) {
                    let pending = (*child_context(child.cast())).pending;
                    check(call_unsafe_wdf_function_binding!(WdfRequestForwardToIoQueue, request, pending))
                } else {
                    Err(STATUS_SHARING_VIOLATION)
                }
            })
        }
        Ok(()) if code == ioctl::GET_STATUS => {
            // SAFETY: the queue's device is the child, whose parent has its
            // context filled in and outlives it.
            let answer = unsafe {
                let child = call_unsafe_wdf_function_binding!(WdfIoQueueGetDevice, queue);
                let reader = reader_of(child).has_owner();
                device::cable(call_unsafe_wdf_function_binding!(WdfPdoGetParent, child)).status(reader)
            };
            return reply(request, &answer.to_bytes());
        }
        Ok(()) => return reply(request, &VersionInfo::current(DRIVER_VERSION).to_bytes()),
        Err(Invalid::Code) => STATUS_INVALID_DEVICE_REQUEST,
        Err(Invalid::Parameter) => STATUS_INVALID_PARAMETER,
        Err(Invalid::BufferTooSmall) => STATUS_BUFFER_TOO_SMALL,
    };
    if refused < 0 {
        complete(request, refused, 0);
    }
}

/// Completes a buffered request with its answer
fn reply(request: WDFREQUEST, answer: &[u8]) {
    let mut buffer: PVOID = null_mut();
    // SAFETY: the request is the driver's; WDF checks the buffer's length.
    let found = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfRequestRetrieveOutputBuffer,
            request,
            answer.len(),
            &mut buffer,
            null_mut()
        )
    };
    if found < 0 {
        return complete(request, found, 0);
    }
    // SAFETY: the buffer holds at least the answer.
    unsafe { buffer.cast::<u8>().copy_from_nonoverlapping(answer.as_ptr(), answer.len()) };
    complete(request, STATUS_SUCCESS, answer.len());
}
