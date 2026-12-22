//! The WDF device: creation, its context, the USB device object, the
//! interface and pipe table, and the PnP / power callbacks.
//!
//! Concurrency (see README.md "WDF objects"):
//! - [`Info`]: written once, in the first EvtDevicePrepareHardware, before
//!   the device interface is enabled (no handle can exist yet); read-only
//!   afterwards, behind `info_ready` (release / acquire).
//! - [`Locked`]: the interface and pipe table and every file's claims and
//!   streams, behind the device's WDFSPINLOCK.
//! - `ops` (WDFWAITLOCK): every operation that deletes or replaces pipe
//!   objects or stops I/O targets (alternate setting, release, abort,
//!   reset, stream end, cycle port, file cleanup, D0 exit) runs holding it,
//!   at PASSIVE_LEVEL, one at a time.
//! - Counters of transfers in flight per interface ([`DeviceContext::pending`]),
//!   atomics outside the lock, so completion routines need no lock.

use core::cell::UnsafeCell;
use core::mem::size_of;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use driver_proto::{INTERFACE_GUID, MAX_PIPES, PipeEntry, Speed};
use wdk_sys::{
    _WDF_EXECUTION_LEVEL, _WDF_FILEOBJECT_CLASS, _WDF_IO_QUEUE_DISPATCH_TYPE, _WDF_IO_TARGET_PURGE_IO_ACTION,
    _WDF_TRI_STATE, _WdfUsbTargetDeviceSelectConfigType, _WdfUsbTargetDeviceSelectSettingType, GUID, NTSTATUS,
    PWDFDEVICE_INIT, ULONG, USB_INTERFACE_DESCRIPTOR, WDF_DEVICE_PNP_CAPABILITIES, WDF_FILEOBJECT_CONFIG,
    WDF_IO_QUEUE_CONFIG, WDF_PNPPOWER_EVENT_CALLBACKS, WDF_POWER_DEVICE_STATE, WDF_USB_DEVICE_CREATE_CONFIG,
    WDF_USB_DEVICE_INFORMATION, WDF_USB_DEVICE_SELECT_CONFIG_PARAMS, WDF_USB_INTERFACE_SELECT_SETTING_PARAMS,
    WDF_USB_PIPE_INFORMATION, WDFCMRESLIST, WDFDEVICE, WDFDRIVER, WDFQUEUE, WDFSPINLOCK, WDFUSBDEVICE,
    WDFUSBINTERFACE, WDFUSBPIPE, WDFWAITLOCK, call_unsafe_wdf_function_binding,
};

use crate::descriptors;
use crate::file::{FILE_CONTEXT_INFO, FileContext, FileState};
use crate::ioctl;
use crate::status::{self, NtStatus};
use crate::transfer::REQUEST_CONTEXT_INFO;
use crate::wdf::{self, SpinGuard, context};

/// Interfaces the driver keeps track of (Bluetooth adapters have 2 to 4)
pub const MAX_INTERFACES: usize = 16;
/// Configurations whose descriptors are read at start (nearly every
/// device has one)
pub const MAX_CONFIGS: usize = 4;

// ---- Device context ----

/// What never changes once the adapter has started
pub struct Info {
    /// [`Speed`] as u8
    pub speed: u8,
    pub device_descriptor: [u8; 18],
    /// Configuration descriptors by index (WDFMEMORY buffers owned by the
    /// device; null when not read)
    pub configs: [*const u8; MAX_CONFIGS],
    pub config_lens: [usize; MAX_CONFIGS],
    pub config_count: usize,
}

impl Info {
    pub fn high_speed(&self) -> bool {
        self.speed >= Speed::High as u8
    }

    /// The descriptor of configuration `index`
    pub fn config(&self, index: usize) -> Option<&[u8]> {
        if index >= self.config_count || self.configs[index].is_null() {
            return None;
        }
        // SAFETY: a WDFMEMORY buffer of config_lens[index] bytes parented to
        // the device, written before info_ready and never again.
        Some(unsafe { core::slice::from_raw_parts(self.configs[index], self.config_lens[index]) })
    }

    /// The active configuration (WDF selects index 0)
    pub fn active_config(&self) -> &[u8] {
        self.config(0).unwrap_or(&[])
    }
}

/// One endpoint of an interface's current setting
#[derive(Clone, Copy)]
pub struct Pipe {
    pub entry: PipeEntry,
    pub handle: WDFUSBPIPE,
}

/// An interface and its current setting's pipes
#[derive(Clone, Copy)]
pub struct Interface {
    pub handle: WDFUSBINTERFACE,
    pub number: u8,
    /// bAlternateSetting of the current setting
    pub alt: u8,
    pub pipes: [Pipe; MAX_PIPES],
    pub pipe_count: usize,
    /// Pipes are being replaced or stopped: new transfers get DEVICE_BUSY
    pub changing: bool,
}

impl Interface {
    pub fn pipe(&self, address: u8) -> Option<&Pipe> {
        self.pipes[..self.pipe_count].iter().find(|p| p.entry.address == address)
    }
}

/// Behind the device's spin lock
pub struct Locked {
    pub interfaces: [Interface; MAX_INTERFACES],
    pub interface_count: usize,
    /// The open handle's file object (null when none)
    pub open_file: wdk_sys::WDFFILEOBJECT,
}

impl Locked {
    /// The table index of interface number `number`
    pub fn index_of(&self, number: u8) -> Option<usize> {
        self.interfaces[..self.interface_count].iter().position(|i| i.number == number)
    }
}

pub struct DeviceContext {
    pub device: WDFDEVICE,
    pub usb: WDFUSBDEVICE,
    pub lock: WDFSPINLOCK,
    pub ops: WDFWAITLOCK,
    pub passive_queue: WDFQUEUE,
    /// Surprise removal or D0 exit: every request fails DEVICE_NOT_CONNECTED
    pub gone: AtomicBool,
    /// Grows at each D0 entry; a handle opened in an older one is dead
    pub generation: AtomicU32,
    /// A handle is open (exclusive; WDF refuses a second open too)
    pub open: AtomicBool,
    pub info_ready: AtomicBool,
    info: UnsafeCell<Info>,
    state: UnsafeCell<Locked>,
    /// Transfers sent on each interface's pipes, not completed yet
    pub pending: [AtomicU32; MAX_INTERFACES],
}

context!(DeviceContext, DEVICE_CONTEXT_INFO, device_context_ptr);

/// The lock guard with the state it protects
pub struct Guard<'a> {
    _lock: SpinGuard,
    state: &'a mut Locked,
}

impl<'a> Guard<'a> {
    pub fn state(&mut self) -> &mut Locked {
        &mut *self.state
    }

    /// The device state and a file's state, both behind this lock
    pub fn with_file<'g>(&'g mut self, file: &'g FileContext) -> (&'g mut Locked, &'g mut FileState) {
        // SAFETY: a file's state is only touched with the device lock held,
        // which this guard proves; it is another allocation than `state`.
        (&mut *self.state, unsafe { &mut *file.state.get() })
    }
}

impl DeviceContext {
    /// The context of `device`.
    ///
    /// # Safety
    /// `device` is this driver's live WDFDEVICE. The reference must not
    /// outlive it (every caller runs inside a callback of the device or of
    /// one of its requests, which keep it alive).
    pub unsafe fn of<'a>(device: WDFDEVICE) -> &'a DeviceContext {
        // SAFETY: per the caller; the context lives as long as the device.
        unsafe { &*device_context_ptr(device.cast()) }
    }

    pub fn lock(&self) -> Guard<'_> {
        // SAFETY: the lock is created in device add before anything can call
        // this and is deleted with the device.
        let g = unsafe { SpinGuard::acquire(self.lock) };
        // SAFETY: `state` is only reached through a Guard, which holds the
        // lock, so there is one &mut at a time.
        Guard { _lock: g, state: unsafe { &mut *self.state.get() } }
    }

    /// The start-time facts; None before the first start
    pub fn info(&self) -> Option<&Info> {
        if !self.info_ready.load(Ordering::Acquire) {
            return None;
        }
        // SAFETY: written once before info_ready was set, read-only since.
        Some(unsafe { &*self.info.get() })
    }

    pub fn is_gone(&self) -> bool {
        self.gone.load(Ordering::Acquire)
    }

    /// A transfer on interface `index` finished (completion or failed send)
    pub fn transfer_done(&self, index: usize) {
        self.pending[index].fetch_sub(1, Ordering::AcqRel);
    }

    /// Holds the operations lock for its lifetime (PASSIVE_LEVEL)
    pub fn ops(&self) -> OpsGuard {
        // SAFETY: the wait lock lives as long as the device; NULL timeout =
        // wait forever, allowed at PASSIVE_LEVEL (every caller). Without a
        // timeout the call always returns STATUS_SUCCESS.
        let _ = unsafe { call_unsafe_wdf_function_binding!(WdfWaitLockAcquire, self.ops, null_mut()) };
        OpsGuard(self.ops)
    }
}

pub struct OpsGuard(WDFWAITLOCK);

impl Drop for OpsGuard {
    fn drop(&mut self) {
        // SAFETY: acquired by DeviceContext::ops.
        unsafe { call_unsafe_wdf_function_binding!(WdfWaitLockRelease, self.0) };
    }
}

fn guid(g: driver_proto::Guid) -> GUID {
    GUID { Data1: g.data1, Data2: g.data2, Data3: g.data3, Data4: g.data4 }
}

// ---- Device add ----

/// EvtDriverDeviceAdd
pub unsafe extern "C" fn evt_device_add(_driver: WDFDRIVER, mut init: PWDFDEVICE_INIT) -> NTSTATUS {
    let mut pnp = WDF_PNPPOWER_EVENT_CALLBACKS {
        Size: size_of::<WDF_PNPPOWER_EVENT_CALLBACKS>() as ULONG,
        EvtDevicePrepareHardware: Some(evt_prepare_hardware),
        EvtDeviceReleaseHardware: Some(evt_release_hardware),
        EvtDeviceD0Entry: Some(evt_d0_entry),
        EvtDeviceD0Exit: Some(evt_d0_exit),
        EvtDeviceSurpriseRemoval: Some(evt_surprise_removal),
        ..Default::default()
    };
    // SAFETY (this block): `init` is the WDFDEVICE_INIT WDF passed in, used
    // only before WdfDeviceCreate; the configs are valid for the calls.
    unsafe {
        call_unsafe_wdf_function_binding!(WdfDeviceInitSetPnpPowerEventCallbacks, init, &mut pnp);
        // One handle at a time; a second open fails with ACCESS_DENIED
        call_unsafe_wdf_function_binding!(WdfDeviceInitSetExclusive, init, 1);

        let mut file_config = WDF_FILEOBJECT_CONFIG {
            Size: size_of::<WDF_FILEOBJECT_CONFIG>() as ULONG,
            EvtDeviceFileCreate: Some(crate::file::evt_file_create),
            EvtFileClose: Some(crate::file::evt_file_close),
            EvtFileCleanup: Some(crate::file::evt_file_cleanup),
            AutoForwardCleanupClose: _WDF_TRI_STATE::WdfUseDefault,
            FileObjectClass: _WDF_FILEOBJECT_CLASS::WdfFileObjectWdfCannotUseFsContexts,
        };
        let mut file_attributes = wdf::attributes_with(&FILE_CONTEXT_INFO);
        // Cleanup waits for transfers to drain: PASSIVE_LEVEL
        file_attributes.ExecutionLevel = _WDF_EXECUTION_LEVEL::WdfExecutionLevelPassive;
        call_unsafe_wdf_function_binding!(
            WdfDeviceInitSetFileObjectConfig,
            init,
            &mut file_config,
            &mut file_attributes
        );

        let mut request_attributes = wdf::attributes_with(&REQUEST_CONTEXT_INFO);
        call_unsafe_wdf_function_binding!(WdfDeviceInitSetRequestAttributes, init, &mut request_attributes);
    }

    let mut device_attributes = wdf::attributes_with(&DEVICE_CONTEXT_INFO);
    let mut device: WDFDEVICE = null_mut();
    // SAFETY: init as above (WdfDeviceCreate takes it by pointer to pointer
    // and frees it); device is a valid out pointer.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfDeviceCreate, &mut init, &mut device_attributes, &mut device)
    };
    if !status::succeeded(st) {
        return st;
    }
    // SAFETY: the device was just created with DeviceContext; nothing else
    // can reach it before this function returns, so the raw writes race
    // with nobody.
    let ctx = unsafe { device_context_ptr(device.cast()) };
    unsafe { (*ctx).device = device };

    // Locks
    let mut lock: WDFSPINLOCK = null_mut();
    let mut lock_attributes = wdf::attributes_parent(device.cast());
    // SAFETY: valid attributes and out pointer.
    let st = unsafe { call_unsafe_wdf_function_binding!(WdfSpinLockCreate, &mut lock_attributes, &mut lock) };
    if !status::succeeded(st) {
        return st;
    }
    let mut ops: WDFWAITLOCK = null_mut();
    let mut ops_attributes = wdf::attributes_parent(device.cast());
    // SAFETY: as above.
    let st = unsafe { call_unsafe_wdf_function_binding!(WdfWaitLockCreate, &mut ops_attributes, &mut ops) };
    if !status::succeeded(st) {
        return st;
    }
    // SAFETY: see `ctx` above.
    unsafe {
        (*ctx).lock = lock;
        (*ctx).ops = ops;
    }

    // Unplugging the adapter is normal: no "unsafe removal" notice
    let mut caps = pnp_capabilities();
    // SAFETY: device is live; caps is initialised.
    unsafe { call_unsafe_wdf_function_binding!(WdfDeviceSetPnpCapabilities, device, &mut caps) };

    // Default queue: parallel, not power managed (requests while the
    // adapter is away fail at once instead of waiting)
    let mut queue_config = WDF_IO_QUEUE_CONFIG {
        Size: size_of::<WDF_IO_QUEUE_CONFIG>() as ULONG,
        PowerManaged: _WDF_TRI_STATE::WdfFalse,
        DefaultQueue: 1,
        DispatchType: _WDF_IO_QUEUE_DISPATCH_TYPE::WdfIoQueueDispatchParallel,
        EvtIoDeviceControl: Some(ioctl::evt_default_ioctl),
        ..Default::default()
    };
    // WDF_IO_QUEUE_CONFIG_INIT_DEFAULT_QUEUE: no limit on presented requests
    queue_config.Settings.Parallel.NumberOfPresentedRequests = ULONG::MAX;
    let mut default_queue: WDFQUEUE = null_mut();
    // SAFETY: device live, config valid; no attributes (parent = device).
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfIoQueueCreate, device, &mut queue_config, null_mut(), &mut default_queue)
    };
    if !status::succeeded(st) {
        return st;
    }

    // Passive queue: one request at a time at PASSIVE_LEVEL, for the
    // operations that wait (alternate setting, abort, reset, streams, cycle)
    let mut passive_config = WDF_IO_QUEUE_CONFIG {
        Size: size_of::<WDF_IO_QUEUE_CONFIG>() as ULONG,
        PowerManaged: _WDF_TRI_STATE::WdfFalse,
        DefaultQueue: 0,
        DispatchType: _WDF_IO_QUEUE_DISPATCH_TYPE::WdfIoQueueDispatchSequential,
        EvtIoDeviceControl: Some(ioctl::evt_passive_ioctl),
        ..Default::default()
    };
    let mut passive_attributes = wdf::attributes();
    passive_attributes.ExecutionLevel = _WDF_EXECUTION_LEVEL::WdfExecutionLevelPassive;
    let mut passive_queue: WDFQUEUE = null_mut();
    // SAFETY: as above.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfIoQueueCreate,
            device,
            &mut passive_config,
            &mut passive_attributes,
            &mut passive_queue
        )
    };
    if !status::succeeded(st) {
        return st;
    }
    // SAFETY: see `ctx` above.
    unsafe { (*ctx).passive_queue = passive_queue };

    let interface_guid = guid(INTERFACE_GUID);
    // SAFETY: device live; the GUID is copied by WDF; no reference string.
    unsafe {
        call_unsafe_wdf_function_binding!(WdfDeviceCreateDeviceInterface, device, &interface_guid, null_mut())
    }
}

/// WDF_DEVICE_PNP_CAPABILITIES_INIT, with SurpriseRemovalOK
fn pnp_capabilities() -> WDF_DEVICE_PNP_CAPABILITIES {
    let d = _WDF_TRI_STATE::WdfUseDefault;
    WDF_DEVICE_PNP_CAPABILITIES {
        Size: size_of::<WDF_DEVICE_PNP_CAPABILITIES>() as ULONG,
        LockSupported: d,
        EjectSupported: d,
        Removable: d,
        DockDevice: d,
        UniqueID: d,
        SilentInstall: d,
        SurpriseRemovalOK: _WDF_TRI_STATE::WdfTrue,
        HardwareDisabled: d,
        NoDisplayInUI: d,
        Address: ULONG::MAX,
        UINumber: ULONG::MAX,
    }
}

// ---- Start ----

/// EvtDevicePrepareHardware: the USB device object (once), what never
/// changes (speed, descriptors; once), the configuration with every
/// interface at setting 0, the interface table
unsafe extern "C" fn evt_prepare_hardware(device: WDFDEVICE, _raw: WDFCMRESLIST, _translated: WDFCMRESLIST) -> NTSTATUS {
    // SAFETY: WDF calls this for our live device.
    let ctx = unsafe { DeviceContext::of(device) };
    if ctx.usb.is_null() {
        let mut config = WDF_USB_DEVICE_CREATE_CONFIG {
            Size: size_of::<WDF_USB_DEVICE_CREATE_CONFIG>() as ULONG,
            USBDClientContractVersion: wdk_sys::USBD_CLIENT_CONTRACT_VERSION_602,
        };
        let mut usb: WDFUSBDEVICE = null_mut();
        // SAFETY: device live, config valid, no attributes (parent = device),
        // usb a valid out pointer.
        let st = unsafe {
            call_unsafe_wdf_function_binding!(
                WdfUsbTargetDeviceCreateWithParameters,
                device,
                &mut config,
                null_mut(),
                &mut usb
            )
        };
        if !status::succeeded(st) {
            return st;
        }
        // SAFETY: PrepareHardware runs before any handle can be opened the
        // first time (the device interface is not enabled yet); later runs
        // skip this branch, so this write races with nobody.
        unsafe { (*device_context_ptr(device.cast())).usb = usb };
    }
    // SAFETY: as above.
    let ctx = unsafe { DeviceContext::of(device) };

    let st = select_configuration(ctx);
    if !status::succeeded(st) {
        return st;
    }
    if !ctx.info_ready.load(Ordering::Acquire) {
        let st = read_info(ctx);
        if !status::succeeded(st) {
            return st;
        }
    }
    build_interface_table(ctx)
}

/// WDF_USB_DEVICE_SELECT_CONFIG_PARAMS_INIT_MULTIPLE_INTERFACES(params, 0,
/// NULL): the first configuration, every interface at setting 0
fn select_configuration(ctx: &DeviceContext) -> NtStatus {
    let mut params = WDF_USB_DEVICE_SELECT_CONFIG_PARAMS {
        Size: size_of::<WDF_USB_DEVICE_SELECT_CONFIG_PARAMS>() as ULONG,
        Type: _WdfUsbTargetDeviceSelectConfigType::WdfUsbTargetDeviceSelectConfigTypeMultiInterface,
        ..Default::default()
    };
    // MultiInterface with NumberInterfaces = 0 and Pairs = NULL: every
    // interface at setting 0
    params.Types.MultiInterface.NumberInterfaces = 0;
    params.Types.MultiInterface.Pairs = null_mut();
    // SAFETY: usb created above; params valid; no pipe attributes.
    unsafe { call_unsafe_wdf_function_binding!(WdfUsbTargetDeviceSelectConfig, ctx.usb, null_mut(), &mut params) }
}

/// Speed and descriptors, once per device object
fn read_info(ctx: &DeviceContext) -> NtStatus {
    let mut info = Info {
        speed: Speed::Full as u8,
        device_descriptor: [0; 18],
        configs: [core::ptr::null(); MAX_CONFIGS],
        config_lens: [0; MAX_CONFIGS],
        config_count: 0,
    };

    // Speed
    let mut usb_info = WDF_USB_DEVICE_INFORMATION {
        Size: size_of::<WDF_USB_DEVICE_INFORMATION>() as ULONG,
        ..Default::default()
    };
    // SAFETY: usb live; usb_info valid.
    let st =
        unsafe { call_unsafe_wdf_function_binding!(WdfUsbTargetDeviceRetrieveInformation, ctx.usb, &mut usb_info) };
    if !status::succeeded(st) {
        return st;
    }
    if usb_info.Traits & wdk_sys::_WDF_USB_DEVICE_TRAITS::WDF_USB_DEVICE_TRAIT_AT_HIGH_SPEED as ULONG != 0 {
        info.speed = Speed::High as u8;
    }
    // GUID_USB_CAPABILITY_DEVICE_CONNECTION_SUPER_SPEED_COMPATIBLE, from
    // usbdlib.h's DEFINE_GUID. wdk-sys only declares it (an extern static
    // without INITGUID); the local copy needs no library that defines it.
    const SUPER_SPEED_COMPATIBLE: GUID = GUID {
        Data1: 0x8a2f_776c,
        Data2: 0x9bd0,
        Data3: 0x4f29,
        Data4: [0x97, 0x71, 0xc7, 0xa3, 0x88, 0x46, 0xd4, 0xc7],
    };
    // SAFETY: usb live (created with USBD client contract 602, which this
    // query needs); the GUID outlives the call; no output buffer.
    let ss = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfUsbTargetDeviceQueryUsbCapability,
            ctx.usb,
            &SUPER_SPEED_COMPATIBLE,
            0,
            null_mut(),
            null_mut()
        )
    };
    if status::succeeded(ss) {
        // SuperSpeedPlus cannot be told apart here (WinUSB cannot either)
        info.speed = Speed::Super as u8;
    }

    // Device descriptor
    // usbspec.h declares it under #pragma pack(1); bindgen keeps that
    // (repr(C, packed)): 18 bytes in wire order.
    const _: () = assert!(size_of::<wdk_sys::USB_DEVICE_DESCRIPTOR>() == 18);
    const _: () = assert!(core::mem::offset_of!(wdk_sys::USB_DEVICE_DESCRIPTOR, bNumConfigurations) == 17);
    let mut dd = wdk_sys::USB_DEVICE_DESCRIPTOR::default();
    // SAFETY: usb live; dd valid.
    unsafe { call_unsafe_wdf_function_binding!(WdfUsbTargetDeviceGetDeviceDescriptor, ctx.usb, &mut dd) };
    // SAFETY: USB_DEVICE_DESCRIPTOR is the packed 18-byte descriptor in
    // wire order (asserted size), plain integers only.
    info.device_descriptor = unsafe { core::mem::transmute_copy(&dd) };
    let num_configs = (info.device_descriptor[17] as usize).clamp(1, MAX_CONFIGS);

    // Active configuration (index 0)
    let mut size: u16 = 0;
    // SAFETY: usb live; NULL buffer asks for the size.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfUsbTargetDeviceRetrieveConfigDescriptor, ctx.usb, null_mut(), &mut size)
    };
    if st != status::BUFFER_TOO_SMALL || size < 9 {
        return if status::succeeded(st) { status::ADAPTER_HARDWARE_ERROR } else { st };
    }
    let Some(buf) = alloc_buffer(ctx.device, size as usize) else {
        return status::INSUFFICIENT_RESOURCES;
    };
    // SAFETY: buf holds `size` bytes.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfUsbTargetDeviceRetrieveConfigDescriptor, ctx.usb, buf.cast(), &mut size)
    };
    if !status::succeeded(st) {
        return st;
    }
    info.configs[0] = buf;
    info.config_lens[0] = size as usize;
    info.config_count = 1;

    // Other configurations: GET_DESCRIPTOR(CONFIGURATION, index); a failure
    // leaves the list at the ones read (a device of one configuration is
    // the rule)
    for index in 1..num_configs {
        match read_other_config(ctx, index as u8) {
            Some((p, len)) => {
                info.configs[index] = p;
                info.config_lens[index] = len;
                info.config_count = index + 1;
            }
            None => break,
        }
    }

    // SAFETY: see Info: written once, before info_ready, while no handle
    // exists.
    unsafe { *ctx.info.get() = info };
    ctx.info_ready.store(true, Ordering::Release);
    status::SUCCESS
}

/// A nonpaged buffer that lives as long as the device
fn alloc_buffer(device: WDFDEVICE, len: usize) -> Option<*mut u8> {
    let mut attributes = wdf::attributes_parent(device.cast());
    let mut memory: wdk_sys::WDFMEMORY = null_mut();
    let mut buf: wdk_sys::PVOID = null_mut();
    // SAFETY: valid attributes and out pointers. Pool tag "BCUd" (the tag
    // reads as these four characters in pool dumps).
    let st = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfMemoryCreate,
            &mut attributes,
            wdk_sys::_POOL_TYPE::NonPagedPoolNx,
            u32::from_le_bytes(*b"BCUd"),
            len,
            &mut memory,
            &mut buf
        )
    };
    (status::succeeded(st) && !buf.is_null()).then_some(buf.cast())
}

/// GET_DESCRIPTOR(CONFIGURATION, index), synchronously at PASSIVE_LEVEL
fn read_other_config(ctx: &DeviceContext, index: u8) -> Option<(*const u8, usize)> {
    let mut head = [0u8; 9];
    let n = get_config_descriptor(ctx, index, &mut head)?;
    if n < 9 {
        return None;
    }
    let total = u16::from_le_bytes([head[2], head[3]]) as usize;
    if total < 9 {
        return None;
    }
    let buf = alloc_buffer(ctx.device, total)?;
    // SAFETY: buf holds `total` bytes owned by the device.
    let whole = unsafe { core::slice::from_raw_parts_mut(buf, total) };
    let n = get_config_descriptor(ctx, index, whole)?;
    Some((buf.cast_const(), n))
}

fn get_config_descriptor(ctx: &DeviceContext, index: u8, out: &mut [u8]) -> Option<usize> {
    let len = out.len().min(u16::MAX as usize) as u16;
    let mut setup = wdk_sys::WDF_USB_CONTROL_SETUP_PACKET::default();
    setup.Generic.Bytes = [0x80, 6, index, 2, 0, 0, len as u8, (len >> 8) as u8];
    let mut memory = wdk_sys::WDF_MEMORY_DESCRIPTOR {
        Type: wdk_sys::_WDF_MEMORY_DESCRIPTOR_TYPE::WdfMemoryDescriptorTypeBuffer,
        ..Default::default()
    };
    // WDF_MEMORY_DESCRIPTOR_INIT_BUFFER
    memory.u.BufferType.Buffer = out.as_mut_ptr().cast();
    memory.u.BufferType.Length = len as ULONG;
    let mut options = wdf::send_options(wdf::SYNC_TIMEOUT_MS);
    let mut transferred: ULONG = 0;
    // SAFETY: PASSIVE_LEVEL (PrepareHardware); usb live; setup, memory
    // (pointing into `out`, alive for the call) and options valid.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfUsbTargetDeviceSendControlTransferSynchronously,
            ctx.usb,
            null_mut(),
            &mut options,
            &mut setup,
            &mut memory,
            &mut transferred
        )
    };
    status::succeeded(st).then_some((transferred as usize).min(out.len()))
}

/// Fills the interface table from WDF's configured interfaces
fn build_interface_table(ctx: &DeviceContext) -> NtStatus {
    let Some(info) = ctx.info() else {
        return status::ADAPTER_HARDWARE_ERROR;
    };
    // SAFETY: usb live.
    let count = unsafe { call_unsafe_wdf_function_binding!(WdfUsbTargetDeviceGetNumInterfaces, ctx.usb) } as usize;
    let count = count.min(MAX_INTERFACES);
    for index in 0..count {
        // SAFETY: usb live; index below the count.
        let handle =
            unsafe { call_unsafe_wdf_function_binding!(WdfUsbTargetDeviceGetInterface, ctx.usb, index as u8) };
        if handle.is_null() {
            return status::ADAPTER_HARDWARE_ERROR;
        }
        let iface = read_interface(handle, info);
        ctx.lock().state().interfaces[index] = iface;
    }
    ctx.lock().state().interface_count = count;
    status::SUCCESS
}

/// An interface's number, current setting and its pipes, from WDF and the
/// configuration descriptor (any IRQL up to DISPATCH_LEVEL)
pub fn read_interface(handle: WDFUSBINTERFACE, info: &Info) -> Interface {
    // SAFETY (this function): handle is a live WDFUSBINTERFACE of our USB
    // device; the out structures are valid.
    let number = unsafe { call_unsafe_wdf_function_binding!(WdfUsbInterfaceGetInterfaceNumber, handle) };
    // SAFETY: as above.
    let setting = unsafe { call_unsafe_wdf_function_binding!(WdfUsbInterfaceGetConfiguredSettingIndex, handle) };
    let mut desc = USB_INTERFACE_DESCRIPTOR::default();
    // SAFETY: as above; desc valid.
    unsafe { call_unsafe_wdf_function_binding!(WdfUsbInterfaceGetDescriptor, handle, setting, &mut desc) };
    let alt = desc.bAlternateSetting;

    let mut entries = [PipeEntry::default(); MAX_PIPES];
    let speed = Speed::from_u8(info.speed);
    let parsed = descriptors::pipes_of(info.active_config(), number, alt, speed, &mut entries).unwrap_or(0);

    let mut iface = Interface {
        handle,
        number,
        alt,
        pipes: [Pipe { entry: PipeEntry::default(), handle: null_mut() }; MAX_PIPES],
        pipe_count: 0,
        changing: false,
    };
    // SAFETY: as above.
    let configured =
        unsafe { call_unsafe_wdf_function_binding!(WdfUsbInterfaceGetNumConfiguredPipes, handle) } as usize;
    for i in 0..configured.min(MAX_PIPES) {
        let mut pipe_info = WDF_USB_PIPE_INFORMATION {
            Size: size_of::<WDF_USB_PIPE_INFORMATION>() as ULONG,
            ..Default::default()
        };
        // SAFETY: as above; i below the configured count; pipe_info valid.
        let pipe = unsafe {
            call_unsafe_wdf_function_binding!(WdfUsbInterfaceGetConfiguredPipe, handle, i as u8, &mut pipe_info)
        };
        if pipe.is_null() {
            continue;
        }
        // The descriptor's view of the endpoint (bytes per interval, raw
        // bInterval); an endpoint WDF has but the descriptor lacks is left
        // out, so no transfer can reach it
        if let Some(entry) = entries[..parsed].iter().find(|e| e.address == pipe_info.EndpointAddress) {
            iface.pipes[iface.pipe_count] = Pipe { entry: *entry, handle: pipe };
            iface.pipe_count += 1;
        }
    }
    iface
}

/// Selects setting `alt` of interface table entry `index` (PASSIVE_LEVEL,
/// ops held, the interface's transfers drained). WDF deletes the old
/// pipe objects. Ok: the new table entry.
pub fn select_setting(ctx: &DeviceContext, handle: WDFUSBINTERFACE, alt: u8) -> Result<Interface, NtStatus> {
    let info = ctx.info().ok_or(status::DEVICE_NOT_CONNECTED)?;
    // WDF selects by setting index, not bAlternateSetting: find it
    // SAFETY: handle live (the table entry, under ops).
    let settings = unsafe { call_unsafe_wdf_function_binding!(WdfUsbInterfaceGetNumSettings, handle) };
    let mut setting_index = None;
    for s in 0..settings {
        let mut desc = USB_INTERFACE_DESCRIPTOR::default();
        // SAFETY: as above; desc valid.
        unsafe { call_unsafe_wdf_function_binding!(WdfUsbInterfaceGetDescriptor, handle, s, &mut desc) };
        if desc.bAlternateSetting == alt {
            setting_index = Some(s);
            break;
        }
    }
    let setting_index = setting_index.ok_or(status::INVALID_PARAMETER)?;
    let mut params = WDF_USB_INTERFACE_SELECT_SETTING_PARAMS {
        Size: size_of::<WDF_USB_INTERFACE_SELECT_SETTING_PARAMS>() as ULONG,
        Type: _WdfUsbTargetDeviceSelectSettingType::WdfUsbInterfaceSelectSettingTypeSetting,
        ..Default::default()
    };
    params.Types.Interface.SettingIndex = setting_index;
    // SAFETY: PASSIVE_LEVEL; handle live; params valid; no pipe attributes.
    let st = unsafe { call_unsafe_wdf_function_binding!(WdfUsbInterfaceSelectSetting, handle, null_mut(), &mut params) };
    if !status::succeeded(st) {
        return Err(status::sync_call(st, ctx.is_gone()));
    }
    Ok(read_interface(handle, info))
}

// ---- Stopping and starting pipes ----

/// Purges every pipe of interface table entry `index`, cancelling what was
/// sent, and waits until no transfer of it is in flight (PASSIVE_LEVEL,
/// ops held). New transfers on it get DEVICE_BUSY until [`resume_interface`];
/// one that passed that check just before is refused by the purged target
/// (WdfRequestSend fails) instead of waiting in its queue.
pub fn quiesce_interface(ctx: &DeviceContext, index: usize) {
    let mut pipes = [null_mut(); MAX_PIPES];
    let count = {
        let mut g = ctx.lock();
        let iface = &mut g.state().interfaces[index];
        iface.changing = true;
        for (i, p) in iface.pipes[..iface.pipe_count].iter().enumerate() {
            pipes[i] = p.handle;
        }
        iface.pipe_count
    };
    for &pipe in &pipes[..count] {
        purge_target(wdf::pipe_target(pipe));
    }
    wait_drained(ctx, index);
}

/// Restarts the pipes of table entry `index` and accepts transfers again.
/// The first failed start's status, if any: transfers on that pipe then
/// fail and map to DEVICE_NOT_CONNECTED.
pub fn resume_interface(ctx: &DeviceContext, index: usize) -> NtStatus {
    let mut pipes = [null_mut(); MAX_PIPES];
    let count = {
        let mut g = ctx.lock();
        let iface = &g.state().interfaces[index];
        for (i, p) in iface.pipes[..iface.pipe_count].iter().enumerate() {
            pipes[i] = p.handle;
        }
        iface.pipe_count
    };
    let mut result = status::SUCCESS;
    for &pipe in &pipes[..count] {
        let st = start_target(wdf::pipe_target(pipe));
        if status::succeeded(result) {
            result = st;
        }
    }
    ctx.lock().state().interfaces[index].changing = false;
    result
}

/// WdfIoTargetPurge(IoAndWait): cancels what was sent and waits for it,
/// cancels what is queued, and fails new sends until WdfIoTargetStart.
/// (WdfIoTargetStop would keep accepting and queueing new requests, which
/// then never complete while the target is stopped.)
fn purge_target(target: wdk_sys::WDFIOTARGET) {
    // SAFETY: PASSIVE_LEVEL (needed with IoAndWait); ops held, so the target
    // (a pipe of the current setting, or the USB device) is not deleted
    // meanwhile and no other thread starts, stops or purges it.
    unsafe {
        call_unsafe_wdf_function_binding!(
            WdfIoTargetPurge,
            target,
            _WDF_IO_TARGET_PURGE_IO_ACTION::WdfIoTargetPurgeIoAndWait
        );
    }
}

fn start_target(target: wdk_sys::WDFIOTARGET) -> NtStatus {
    // SAFETY: as purge_target.
    unsafe { call_unsafe_wdf_function_binding!(WdfIoTargetStart, target) }
}

/// How long a purged interface may take to return its transfers
const DRAIN_LIMIT_MS: u32 = 10_000;

/// Waits until no transfer of interface `index` is in flight. The purge
/// waits for sent requests already, so this only covers a transfer between
/// its DEVICE_BUSY check and its failed send. If the wait ever gives up,
/// the pipe objects stay alive (WDF keeps a reference per sent request),
/// so a late completion still finds valid objects.
pub fn wait_drained(ctx: &DeviceContext, index: usize) {
    wdf::wait_until_zero(&ctx.pending[index], DRAIN_LIMIT_MS);
}

/// Purges every pipe and the default pipe target (D0 exit, PASSIVE_LEVEL,
/// ops held)
fn stop_all(ctx: &DeviceContext) {
    let count = ctx.lock().state().interface_count;
    for index in 0..count {
        quiesce_interface(ctx, index);
    }
    purge_target(wdf::device_target(ctx.usb));
}

/// Starts the default target and every pipe (D0 entry); the first failure
fn start_all(ctx: &DeviceContext) -> NtStatus {
    let mut result = start_target(wdf::device_target(ctx.usb));
    let count = ctx.lock().state().interface_count;
    for index in 0..count {
        let st = resume_interface(ctx, index);
        if status::succeeded(result) {
            result = st;
        }
    }
    result
}

// ---- Power and removal ----

unsafe extern "C" fn evt_d0_entry(device: WDFDEVICE, _previous: WDF_POWER_DEVICE_STATE) -> NTSTATUS {
    // SAFETY: our live device.
    let ctx = unsafe { DeviceContext::of(device) };
    if ctx.usb.is_null() {
        return status::ADAPTER_HARDWARE_ERROR;
    }
    let _ops = ctx.ops();
    // Handles opened before this entry are dead (their claims and settings
    // may not hold after a power cycle); the app opens again
    ctx.generation.fetch_add(1, Ordering::AcqRel);
    // A target that does not start fails D0 entry (the KMDF rule
    // FailD0EntryIoTargetState): PnP then stops the device instead of
    // leaving it half started
    let st = start_all(ctx);
    if !status::succeeded(st) {
        return st;
    }
    ctx.gone.store(false, Ordering::Release);
    status::SUCCESS
}

/// How long D0 exit waits for a running operation before stopping the
/// pipes anyway
const D0_EXIT_OPS_WAIT_MS: i64 = 10_000;

unsafe extern "C" fn evt_d0_exit(device: WDFDEVICE, _target: WDF_POWER_DEVICE_STATE) -> NTSTATUS {
    // SAFETY: our live device.
    let ctx = unsafe { DeviceContext::of(device) };
    ctx.gone.store(true, Ordering::Release);
    if ctx.usb.is_null() {
        return status::SUCCESS;
    }
    // Wait for a running passive operation, but not forever: an operation
    // stuck on a device that is leaving must not block the power change.
    let mut timeout: i64 = -D0_EXIT_OPS_WAIT_MS * 10_000;
    // SAFETY: wait lock live; PASSIVE_LEVEL; timeout valid.
    let acquired = unsafe { call_unsafe_wdf_function_binding!(WdfWaitLockAcquire, ctx.ops, &mut timeout) };
    // STATUS_TIMEOUT (0x102) is a success code: check for exactly SUCCESS
    let held = acquired == status::SUCCESS;
    if !held {
        // The operation still running owns the pipe targets (WDF forbids
        // overlapping start / stop / purge calls on one target, and the
        // operation may be replacing the pipes). Only the default target,
        // which no operation starts or stops, is purged; `gone` makes new
        // requests fail, and the pipes' transfers end when the adapter
        // powers down.
        purge_target(wdf::device_target(ctx.usb));
        return status::SUCCESS;
    }
    stop_all(ctx);
    // The open handle is dead from here on (see evt_d0_entry): its streams
    // go now, while their pipe objects still exist (EvtDeviceReleaseHardware
    // may delete them before the app closes the handle). EvtFileClose takes
    // ops too, so the file object cannot go away meanwhile.
    {
        let file = ctx.lock().state().open_file;
        if !file.is_null() {
            // SAFETY: open_file is set from create to close; close waits for
            // ops, which this thread holds.
            let fctx = unsafe { crate::file::FileContext::of(file) };
            crate::isoch::end_file_streams_stopped(ctx, fctx);
        }
        // SAFETY: acquired above.
        unsafe { call_unsafe_wdf_function_binding!(WdfWaitLockRelease, ctx.ops) };
    }
    status::SUCCESS
}

unsafe extern "C" fn evt_surprise_removal(device: WDFDEVICE) {
    // SAFETY: our live device.
    let ctx = unsafe { DeviceContext::of(device) };
    ctx.gone.store(true, Ordering::Release);
}

/// EvtDeviceReleaseHardware: the interface table goes; WDF deletes the
/// interface and pipe objects with the configuration. The USB device
/// object and the start-time facts stay for the next start.
unsafe extern "C" fn evt_release_hardware(device: WDFDEVICE, _translated: WDFCMRESLIST) -> NTSTATUS {
    // SAFETY: our live device.
    let ctx = unsafe { DeviceContext::of(device) };
    ctx.gone.store(true, Ordering::Release);
    let _ops = ctx.ops();
    let mut g = ctx.lock();
    let state = g.state();
    state.interface_count = 0;
    status::SUCCESS
}

