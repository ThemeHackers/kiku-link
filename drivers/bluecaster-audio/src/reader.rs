//! A cable's private device, from which a program reads the speaker's audio,
//! or through which it writes the microphone's (audio-driver-proto has the
//! contract).
//!
//! A child device of its own, because the audio device's requests belong to
//! ACX and its security must let the Windows audio service in. The child is
//! raw (it needs no driver of its own) and opens only for SYSTEM and
//! Administrators. Any number of handles can ask for the cable's status;
//! only one of them can read or write ([`Reader::claim`]).
//!
//! A second child of the same kind only tells the status, and signed-in users
//! may open it too: a settings page needs no administrator for it.
//!
//! The streams complete the reads ([`Reader::take`]). The queue of pending
//! reads belongs to the child, which Windows removes before the audio
//! device: [`Reader`] holds the queue only while the child is started.

use core::cell::UnsafeCell;
use core::ffi::{CStr, c_void};
use core::mem::size_of;
use core::ptr::null_mut;
use core::slice;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};

use audio_driver_proto::check::{self, Invalid};
use audio_driver_proto::{
    INTERFACE_GUID, PacketHeader, STATUS_INTERFACE_GUID, Status, VersionInfo, WriteHeader, Written, ioctl,
};
use wdk_sys::{
    _WDF_FILEOBJECT_CLASS, _WDF_IO_QUEUE_DISPATCH_TYPE, _WDF_TRI_STATE, GUID, NTSTATUS, PVOID, PWDFDEVICE_INIT,
    STATUS_BUFFER_TOO_SMALL, STATUS_CANCELLED, STATUS_INSUFFICIENT_RESOURCES, STATUS_INVALID_DEVICE_REQUEST,
    STATUS_INVALID_PARAMETER, STATUS_SHARING_VIOLATION, STATUS_SUCCESS, ULONG, UNICODE_STRING,
    WDF_DEVICE_PNP_CAPABILITIES, WDF_FILEOBJECT_CONFIG, WDF_IO_QUEUE_CONFIG, WDF_PNPPOWER_EVENT_CALLBACKS,
    WDFCMRESLIST, WDFDEVICE, WDFFILEOBJECT, WDFQUEUE, WDFREQUEST, WDFSPINLOCK, call_unsafe_wdf_function_binding,
};

use crate::cable::Cable;
use crate::device;
use crate::wdf::{attributes_parent, attributes_with, check, context, locked, status, utf16};

const fn guid((a, b, c, d): (u32, u16, u16, [u8; 8])) -> GUID {
    GUID { Data1: a, Data2: b, Data3: c, Data4: d }
}

static INTERFACE: GUID = guid(INTERFACE_GUID);
static STATUS_INTERFACE: GUID = guid(STATUS_INTERFACE_GUID);
/// Setup classes of the children, which nobody installs. If a class has an
/// access list of its own, Windows takes that one instead of the driver's:
/// the class System has one, and it lets everyone in. One class for each, so
/// that neither can get the other's. Windows keeps the driver's list with the
/// class from then on, so another list needs another GUID.
static CLASS_AUDIO: GUID =
    GUID { Data1: 0x1004_06E9, Data2: 0xFB7D, Data3: 0x49CC, Data4: [0xA3, 0x68, 0x4A, 0xDE, 0xC7, 0xDC, 0x4D, 0x9A] };
static CLASS_STATUS: GUID =
    GUID { Data1: 0xA7B8_4734, Data2: 0xFCF3, Data3: 0x4AC0, Data4: [0xA6, 0xCD, 0xBB, 0x32, 0xAE, 0xB1, 0x08, 0xAB] };
/// SYSTEM and Administrators
static SECURITY: [u16; 27] = utf16(b"D:P(A;;GA;;;SY)(A;;GA;;;BA)");
/// These, and reading for whoever is signed in at this PC, also over Remote
/// Desktop
static STATUS_SECURITY: [u16; 39] = utf16(b"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GR;;;IU)");
static DEVICE_ID: [u16; 22] = utf16(br"BlueCasterAudio\Reader");
static STATUS_DEVICE_ID: [u16; 22] = utf16(br"BlueCasterAudio\Status");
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
    /// Guards `queue`, `owner` and `writer`. What an owner does to the cable
    /// happens under it too, so that nothing of it comes after the handle's
    /// end ([`Self::release`]). The cable's own lock may be taken inside.
    lock: WDFSPINLOCK,
    /// The pending reads; null while the child device is not started
    queue: UnsafeCell<WDFQUEUE>,
    last_stream: AtomicU32,
    /// Frames that found no pending read while a program was reading
    dropped: AtomicU64,
    /// The handle whose reads the driver takes; null if there is none. Only
    /// compared, never used.
    owner: AtomicPtr<c_void>,
    /// The handle whose writes it takes, in the same way. One of the two is
    /// always null.
    writer: AtomicPtr<c_void>,
}

/// What the handle that owns a cable does with it
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Reads,
    Writes,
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
            dropped: AtomicU64::new(0),
            owner: AtomicPtr::new(null_mut()),
            writer: AtomicPtr::new(null_mut()),
        })
    }

    /// The number of a new stream, never 0
    pub fn next_stream(&self) -> u32 {
        match self.last_stream.fetch_add(1, Ordering::Relaxed).wrapping_add(1) {
            0 => self.next_stream(),
            number => number,
        }
    }

    /// Runs `act` if `file` reads or writes.
    fn as_owner<R>(&self, file: WDFFILEOBJECT, act: impl FnOnce() -> R) -> Option<R> {
        let owns =
            || !file.is_null() && [&self.owner, &self.writer].iter().any(|o| o.load(Ordering::Acquire) == file.cast());
        // SAFETY: the lock lives as long as the audio device, and `act` does
        // not take it.
        unsafe { locked(self.lock, || owns().then(act)) }
    }

    /// Runs `act` if `file` has this role, which it gets if nobody has either
    /// and its handle is still open.
    ///
    /// # Safety
    /// As [`closed`].
    unsafe fn claim<R>(&self, file: WDFFILEOBJECT, role: Role, act: impl FnOnce() -> R) -> Option<R> {
        let (own, other) = match role {
            Role::Reads => (&self.owner, &self.writer),
            Role::Writes => (&self.writer, &self.owner),
        };
        // SAFETY: as in as_owner(); the caller guarantees the file.
        unsafe {
            locked(self.lock, || {
                if closed(file) {
                    return None;
                }
                let file = file.cast();
                let owner = own.load(Ordering::Acquire);
                let free = owner.is_null() && other.load(Ordering::Acquire).is_null();
                if free {
                    own.store(file, Ordering::Release);
                }
                (free || owner == file).then(act)
            })
        }
    }

    /// `file` was closed, and gets nothing from now on. Runs `end` with what
    /// it did, if it owned the cable.
    ///
    /// # Safety
    /// `file` is a live file of the child that reads and writes.
    unsafe fn release(&self, file: WDFFILEOBJECT, end: impl FnOnce(Role)) {
        let released = |owner: &AtomicPtr<c_void>| {
            owner.compare_exchange(file.cast(), null_mut(), Ordering::AcqRel, Ordering::Acquire).is_ok()
        };
        // SAFETY: as in claim().
        unsafe {
            locked(self.lock, || {
                (*file_context(file.cast())).closed.store(true, Ordering::Release);
                if released(&self.owner) {
                    end(Role::Reads);
                } else if released(&self.writer) {
                    end(Role::Writes);
                }
            });
        }
    }

    /// Counts audio that no pending read took. Nothing is lost if nobody reads.
    pub fn drop_frames(&self, frames: u64) {
        if self.has_owner() {
            self.dropped.fetch_add(frames, Ordering::Relaxed);
        }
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
        loop {
            let request = self.next_request()?;
            // SAFETY: the driver has the request, so its file is live.
            if unsafe { closed(call_unsafe_wdf_function_binding!(WdfRequestGetFileObject, request)) } {
                // The audio is for the next program
                complete(request, STATUS_CANCELLED, 0);
                continue;
            }
            return Read::new(request);
        }
    }

    fn next_request(&self) -> Option<WDFREQUEST> {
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
        (!request.is_null()).then_some(request)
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
    /// `request`: a read that is the driver's. Completes it if its buffer
    /// cannot be used.
    fn new(request: WDFREQUEST) -> Option<Self> {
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
        Some(Self { request, buffer: buffer.cast(), length })
    }

    /// Room for audio, behind the header
    pub fn audio(&self) -> *mut u8 {
        // new() asked for a buffer that holds the header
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
    /// The reads that wait for audio; null for the one that tells the status
    pending: WDFQUEUE,
}
context!(ChildContext, CHILD_CONTEXT_INFO, child_context);

/// Of every file of the child that reads and writes. WDF fills it with zeros.
struct FileContext {
    /// The last handle is closed. Requests that were on their way then still
    /// come afterwards.
    closed: AtomicBool,
}
context!(FileContext, FILE_CONTEXT_INFO, file_context);

/// Whether the last handle of `file` is closed; also if there is no file.
///
/// # Safety
/// `file` is null, or a live file of the child that reads and writes.
unsafe fn closed(file: WDFFILEOBJECT) -> bool {
    // SAFETY: guaranteed by the caller.
    file.is_null() || unsafe { (*file_context(file.cast())).closed.load(Ordering::Acquire) }
}

fn string(text: &'static [u16]) -> UNICODE_STRING {
    let bytes = size_of_val(text) as u16;
    UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: text.as_ptr().cast_mut() }
}

/// What a child device is for
#[derive(Clone, Copy, PartialEq, Eq)]
enum Child {
    /// Hands out the audio
    Audio,
    /// Only tells what the cable does
    Status,
}

/// Creates the child devices; Windows removes them with the audio device.
///
/// # Safety
/// `parent` is the live audio device whose context holds a [`Reader`], from
/// EvtDriverDeviceAdd.
pub unsafe fn create_devices(parent: WDFDEVICE) -> Result<(), NTSTATUS> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        create_device(parent, Child::Audio)?;
        create_device(parent, Child::Status)
    }
}

/// # Safety
/// As [`create_devices`].
unsafe fn create_device(parent: WDFDEVICE, kind: Child) -> Result<(), NTSTATUS> {
    // SAFETY: guaranteed by the caller.
    let mut init = unsafe { call_unsafe_wdf_function_binding!(WdfPdoInitAllocate, parent) };
    if init.is_null() {
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    }
    // SAFETY: init was allocated above.
    let created = unsafe { create_child(&mut init, kind) };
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
unsafe fn create_child(init: &mut PWDFDEVICE_INIT, kind: Child) -> Result<WDFDEVICE, NTSTATUS> {
    let (id, security, class) = match kind {
        Child::Audio => (string(&DEVICE_ID), string(&SECURITY), &CLASS_AUDIO),
        Child::Status => (string(&STATUS_DEVICE_ID), string(&STATUS_SECURITY), &CLASS_STATUS),
    };
    let instance = string(&INSTANCE_ID);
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
    let mut file_attributes = attributes_with(&FILE_CONTEXT_INFO);
    let mut attributes = attributes_with(&CHILD_CONTEXT_INFO);
    let mut child: WDFDEVICE = null_mut();
    // SAFETY: init is valid until WdfDeviceCreate takes it over; WDF copies
    // the strings and callbacks.
    unsafe {
        check(call_unsafe_wdf_function_binding!(WdfPdoInitAssignDeviceID, *init, &id))?;
        check(call_unsafe_wdf_function_binding!(WdfPdoInitAssignInstanceID, *init, &instance))?;
        check(call_unsafe_wdf_function_binding!(WdfPdoInitAssignRawDevice, *init, class))?;
        check(call_unsafe_wdf_function_binding!(WdfDeviceInitAssignSDDLString, *init, &security))?;
        call_unsafe_wdf_function_binding!(WdfDeviceInitSetCharacteristics, *init, FILE_DEVICE_SECURE_OPEN, 1);
        // The status has no queue of reads and no owner to keep
        if kind == Child::Audio {
            call_unsafe_wdf_function_binding!(
                WdfDeviceInitSetFileObjectConfig,
                *init,
                &mut files,
                &mut file_attributes
            );
            call_unsafe_wdf_function_binding!(WdfDeviceInitSetPnpPowerEventCallbacks, *init, &mut callbacks);
        }
        check(call_unsafe_wdf_function_binding!(WdfDeviceCreate, init, &mut attributes, &mut child))?;
    }
    // SAFETY: the child was created above; nothing else uses it yet.
    unsafe { set_up_child(child, kind) }.inspect_err(|_| {
        // SAFETY: the parent does not know the child yet, so the driver
        // deletes it.
        unsafe { call_unsafe_wdf_function_binding!(WdfObjectDelete, child.cast()) }
    })?;
    Ok(child)
}

/// # Safety
/// `child` is live and not yet reported, at PASSIVE_LEVEL.
unsafe fn set_up_child(child: WDFDEVICE, kind: Child) -> Result<(), NTSTATUS> {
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
    let interface = match kind {
        Child::Audio => &INTERFACE,
        Child::Status => &STATUS_INTERFACE,
    };
    // SAFETY: the child is live; WDF copies the structure and the GUID.
    unsafe {
        call_unsafe_wdf_function_binding!(WdfDeviceSetPnpCapabilities, child, &mut capabilities);
        check(call_unsafe_wdf_function_binding!(WdfDeviceCreateDeviceInterface, child, interface, null_mut()))?;
    }
    // Neither queue is power-managed: a pending read must not keep the PC
    // from sleeping
    let mut config = WDF_IO_QUEUE_CONFIG {
        Size: size_of::<WDF_IO_QUEUE_CONFIG>() as ULONG,
        DispatchType: _WDF_IO_QUEUE_DISPATCH_TYPE::WdfIoQueueDispatchParallel,
        PowerManaged: _WDF_TRI_STATE::WdfFalse,
        DefaultQueue: 1,
        EvtIoDeviceControl: Some(match kind {
            Child::Audio => evt_ioctl,
            Child::Status => evt_status_ioctl,
        }),
        ..Default::default()
    };
    config.Settings.Parallel.NumberOfPresentedRequests = ULONG::MAX;
    // SAFETY: as above.
    let _ = unsafe { create_queue(child, &mut config)? };
    if kind == Child::Status {
        return Ok(());
    }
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

/// The cable in the context of the child's parent.
///
/// # Safety
/// As [`reader_of`].
unsafe fn cable_of<'a>(child: WDFDEVICE) -> &'a Cable {
    // SAFETY: guaranteed by the caller.
    unsafe { device::cable(call_unsafe_wdf_function_binding!(WdfPdoGetParent, child)) }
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

/// The last handle of a file closed. WDF calls this first, and then cancels
/// the reads the file has in the queues.
unsafe extern "C" fn evt_file_cleanup(file: WDFFILEOBJECT) {
    // SAFETY: the file belongs to the child, which is live.
    unsafe {
        let child = call_unsafe_wdf_function_binding!(WdfFileObjectGetDevice, file);
        reader_of(child).release(file, |role| {
            if role == Role::Writes {
                cable_of(child).end_writer();
            }
            // The clock it kept up with is gone
            cable_of(child).set_rate(0);
        });
    }
}

unsafe extern "C" fn evt_ioctl(queue: WDFQUEUE, request: WDFREQUEST, output: usize, input: usize, code: ULONG) {
    let refused = match check::request(code, input, output) {
        Ok(()) if code == ioctl::READ => {
            // SAFETY: as for SET_RATE.
            status(unsafe { read(queue, request) })
        }
        Ok(()) if code == ioctl::SET_RATE => {
            // SAFETY: the queue's device is the child, and the request is the
            // driver's.
            let result = unsafe { set_rate(queue, request) };
            return complete(request, status(result), 0);
        }
        Ok(()) if code == ioctl::WRITE => {
            // SAFETY: as for SET_RATE.
            return match unsafe { write(queue, request, input) } {
                Ok(written) => reply(request, &written.to_bytes()),
                Err(e) => complete(request, e, 0),
            };
        }
        // SAFETY: the queue belongs to a child.
        Ok(()) => return unsafe { tell(queue, request, code) },
        Err(e) => refusal(e),
    };
    if refused < 0 {
        complete(request, refused, 0);
    }
}

/// The child that tells the status takes nothing else, whoever asks.
unsafe extern "C" fn evt_status_ioctl(queue: WDFQUEUE, request: WDFREQUEST, output: usize, input: usize, code: ULONG) {
    match check::status_request(code, input, output) {
        // SAFETY: the queue belongs to a child.
        Ok(()) => unsafe { tell(queue, request, code) },
        Err(e) => complete(request, refusal(e), 0),
    }
}

/// Answers GET_STATUS, or GET_VERSION as every other code.
///
/// # Safety
/// `queue` belongs to a child; `request` is the driver's.
unsafe fn tell(queue: WDFQUEUE, request: WDFREQUEST, code: ULONG) {
    if code != ioctl::GET_STATUS {
        return reply(request, &VersionInfo::current(DRIVER_VERSION).to_bytes());
    }
    // SAFETY: the queue's device is the child, whose parent has its context
    // filled in and outlives it.
    let status = unsafe {
        let child = call_unsafe_wdf_function_binding!(WdfIoQueueGetDevice, queue);
        let reader = reader_of(child);
        Status {
            reader: reader.has_owner(),
            dropped: reader.dropped.load(Ordering::Relaxed),
            ..cable_of(child).status()
        }
    };
    reply(request, &status.to_bytes());
}

fn refusal(why: Invalid) -> NTSTATUS {
    match why {
        Invalid::Code => STATUS_INVALID_DEVICE_REQUEST,
        Invalid::Parameter => STATUS_INVALID_PARAMETER,
        Invalid::BufferTooSmall => STATUS_BUFFER_TOO_SMALL,
    }
}

/// Lets a read wait for audio. If this fails, the request is still the
/// driver's.
///
/// # Safety
/// `queue` belongs to the child; `request` is the driver's.
unsafe fn read(queue: WDFQUEUE, request: WDFREQUEST) -> Result<(), NTSTATUS> {
    /// Who holds the reference, for WDF's debugging aids
    const HERE: &CStr = c"reader.rs";
    // SAFETY: guaranteed by the caller. The reference keeps the file and its
    // context while the request may already be complete.
    unsafe {
        let child = call_unsafe_wdf_function_binding!(WdfIoQueueGetDevice, queue);
        let file = call_unsafe_wdf_function_binding!(WdfRequestGetFileObject, request);
        reader_of(child).claim(file, Role::Reads, || ()).ok_or(STATUS_SHARING_VIOLATION)?;
        let pending = (*child_context(child.cast())).pending;
        call_unsafe_wdf_function_binding!(WdfObjectReferenceActual, file.cast(), null_mut(), 0, HERE.as_ptr());
        // Not under the reader's lock: WDF may call evt_ioctl with the next
        // request before this returns. WDF keeps the request cancelable while
        // it waits.
        let forwarded = check(call_unsafe_wdf_function_binding!(WdfRequestForwardToIoQueue, request, pending));
        // So the handle may have closed meanwhile, and WDF may have looked for
        // its reads before this one was in the queue
        while closed(file) {
            let mut late: WDFREQUEST = null_mut();
            let found =
                call_unsafe_wdf_function_binding!(WdfIoQueueRetrieveRequestByFileObject, pending, file, &mut late);
            if found < 0 || late.is_null() {
                break;
            }
            complete(late, STATUS_CANCELLED, 0);
        }
        call_unsafe_wdf_function_binding!(WdfObjectDereferenceActual, file.cast(), null_mut(), 0, HERE.as_ptr());
        forwarded
    }
}

/// Only the program that reads or writes knows the clock the cable has to
/// follow.
///
/// # Safety
/// `queue` belongs to the child; `request` is the driver's, a SET_RATE whose
/// lengths were checked.
unsafe fn set_rate(queue: WDFQUEUE, request: WDFREQUEST) -> Result<(), NTSTATUS> {
    let mut input: PVOID = null_mut();
    // SAFETY: guaranteed by the caller; WDF checks that the buffer holds the
    // four bytes.
    unsafe {
        check(call_unsafe_wdf_function_binding!(
            WdfRequestRetrieveInputBuffer,
            request,
            size_of::<i32>(),
            &mut input,
            null_mut()
        ))?;
        let ppb = check::rate(input.cast::<[u8; 4]>().read()).map_err(|_| STATUS_INVALID_PARAMETER)?;
        let child = call_unsafe_wdf_function_binding!(WdfIoQueueGetDevice, queue);
        let file = call_unsafe_wdf_function_binding!(WdfRequestGetFileObject, request);
        reader_of(child).as_owner(file, || cable_of(child).set_rate(ppb)).ok_or(STATUS_SHARING_VIOLATION)
    }
}

/// Takes a program's audio for the microphone.
///
/// # Safety
/// As [`set_rate`], for a WRITE of `length` bytes.
unsafe fn write(queue: WDFQUEUE, request: WDFREQUEST, length: usize) -> Result<Written, NTSTATUS> {
    let mut input: PVOID = null_mut();
    // SAFETY: guaranteed by the caller; WDF checks that the buffer holds
    // `length` bytes. It is the I/O manager's copy, which the program cannot
    // change, and nothing writes the answer into it before this returns.
    unsafe {
        check(call_unsafe_wdf_function_binding!(
            WdfRequestRetrieveInputBuffer,
            request,
            WriteHeader::SIZE,
            &mut input,
            null_mut()
        ))?;
        let input = slice::from_raw_parts(input.cast::<u8>(), length);
        let (header, audio) = check::write(input).map_err(refusal)?;
        let child = call_unsafe_wdf_function_binding!(WdfIoQueueGetDevice, queue);
        let file = call_unsafe_wdf_function_binding!(WdfRequestGetFileObject, request);
        reader_of(child)
            .claim(file, Role::Writes, || cable_of(child).write(&header, audio))
            .ok_or(STATUS_SHARING_VIOLATION)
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
