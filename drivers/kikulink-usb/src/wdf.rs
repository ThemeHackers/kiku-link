//! Small safe(r) wrappers over the WDF calls the driver makes often: object
//! contexts, attribute and config initialisers (the WDF_*_INIT macros of
//! the C headers, which bindgen does not generate), the spin lock guard and
//! request buffer access.

use core::mem::size_of;
use core::ptr::null_mut;

use wdk_sys::{
    _WDF_EXECUTION_LEVEL, _WDF_SYNCHRONIZATION_SCOPE, PVOID, ULONG, WDF_OBJECT_ATTRIBUTES,
    WDF_OBJECT_CONTEXT_TYPE_INFO, WDF_REQUEST_SEND_OPTIONS, WDFOBJECT, WDFREQUEST, WDFSPINLOCK,
    call_unsafe_wdf_function_binding,
};

use crate::status::{self, NtStatus};

// ---- Object contexts ----

/// A WDF_OBJECT_CONTEXT_TYPE_INFO in a static (it points at itself)
#[repr(transparent)]
pub struct ContextTypeInfo(pub WDF_OBJECT_CONTEXT_TYPE_INFO);

// SAFETY: written once at compile time, only read afterwards (by WDF and by
// the getters); the raw pointers inside point at 'static data.
unsafe impl Sync for ContextTypeInfo {}

/// Declares a context type: `context!(DeviceContext, DEVICE_CONTEXT_INFO,
/// device_context)` makes the static type info and
/// `unsafe fn device_context(WDFOBJECT) -> *mut DeviceContext`.
///
/// WDF zero-fills every context, so each context type must be valid when
/// all its bytes are zero (handles null, counters 0, flags false).
macro_rules! context {
    ($ty:ty, $info:ident, $getter:ident) => {
        pub static $info: $crate::wdf::ContextTypeInfo =
            $crate::wdf::ContextTypeInfo(wdk_sys::WDF_OBJECT_CONTEXT_TYPE_INFO {
                Size: core::mem::size_of::<wdk_sys::WDF_OBJECT_CONTEXT_TYPE_INFO>() as wdk_sys::ULONG,
                ContextName: concat!(stringify!($ty), "\0").as_ptr().cast(),
                ContextSize: core::mem::size_of::<$ty>(),
                // Its own address, as WDF_DECLARE_CONTEXT_TYPE sets it; the
                // getter passes UniqueType, as WDF_GET_CONTEXT_TYPE_INFO does
                UniqueType: &raw const $info.0,
                EvtDriverGetUniqueContextType: None,
            });

        /// The context of `handle`.
        ///
        /// # Safety
        /// `handle` is a live WDF object created with this context type.
        pub unsafe fn $getter(handle: wdk_sys::WDFOBJECT) -> *mut $ty {
            // SAFETY: the caller guarantees the handle and its context type.
            unsafe {
                wdk_sys::call_unsafe_wdf_function_binding!(
                    WdfObjectGetTypedContextWorker,
                    handle,
                    $info.0.UniqueType
                )
            }
            .cast::<$ty>()
        }
    };
}
pub(crate) use context;

/// WDF_OBJECT_ATTRIBUTES_INIT
pub fn attributes() -> WDF_OBJECT_ATTRIBUTES {
    WDF_OBJECT_ATTRIBUTES {
        Size: size_of::<WDF_OBJECT_ATTRIBUTES>() as ULONG,
        ExecutionLevel: _WDF_EXECUTION_LEVEL::WdfExecutionLevelInheritFromParent,
        SynchronizationScope: _WDF_SYNCHRONIZATION_SCOPE::WdfSynchronizationScopeInheritFromParent,
        ..Default::default()
    }
}

/// WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE
pub fn attributes_with(info: &'static ContextTypeInfo) -> WDF_OBJECT_ATTRIBUTES {
    let mut a = attributes();
    a.ContextTypeInfo = &raw const info.0;
    a
}

/// Attributes of an object WDF deletes with `parent`
pub fn attributes_parent(parent: WDFOBJECT) -> WDF_OBJECT_ATTRIBUTES {
    let mut a = attributes();
    a.ParentObject = parent;
    a
}

// ---- I/O targets ----

/// WdfUsbTargetPipeGetIoTarget: a FORCEINLINE in wdfusb.h, not in the
/// function table, that returns the pipe handle itself as the target
pub fn pipe_target(pipe: wdk_sys::WDFUSBPIPE) -> wdk_sys::WDFIOTARGET {
    pipe.cast()
}

/// WdfUsbTargetDeviceGetIoTarget: a FORCEINLINE in wdfusb.h that returns
/// the USB device handle itself as its default (control pipe) target
pub fn device_target(usb: wdk_sys::WDFUSBDEVICE) -> wdk_sys::WDFIOTARGET {
    usb.cast()
}

// ---- Send options ----

/// WDF_REQUEST_SEND_OPTION_TIMEOUT (wdfrequest.h)
pub const SEND_OPTION_TIMEOUT: ULONG = 0x0000_0001;

/// WDF_REQUEST_SEND_OPTIONS with a relative timeout (0 = none)
pub fn send_options(timeout_ms: u32) -> WDF_REQUEST_SEND_OPTIONS {
    let mut o = WDF_REQUEST_SEND_OPTIONS { Size: size_of::<WDF_REQUEST_SEND_OPTIONS>() as ULONG, ..Default::default() };
    if timeout_ms != 0 {
        o.Flags |= SEND_OPTION_TIMEOUT;
        // WDF_REL_TIMEOUT_IN_MS: negative, in 100 ns units
        o.Timeout = -(timeout_ms as i64) * 10_000;
    }
    o
}

/// How long the driver's own synchronous USB calls (abort, reset, the
/// descriptor reads at start) may take before WDF cancels them
pub const SYNC_TIMEOUT_MS: u32 = 5_000;

// ---- Spin lock ----

/// Holds a WDFSPINLOCK until dropped (raises to DISPATCH_LEVEL)
pub struct SpinGuard(WDFSPINLOCK);

impl SpinGuard {
    /// # Safety
    /// `lock` is a live WDFSPINLOCK (created in device add, deleted with
    /// the device, which outlives every caller).
    pub unsafe fn acquire(lock: WDFSPINLOCK) -> SpinGuard {
        // SAFETY: the caller guarantees the lock is live.
        unsafe { call_unsafe_wdf_function_binding!(WdfSpinLockAcquire, lock) };
        SpinGuard(lock)
    }
}

impl Drop for SpinGuard {
    fn drop(&mut self) {
        // SAFETY: acquired in `acquire`, released once here.
        unsafe { call_unsafe_wdf_function_binding!(WdfSpinLockRelease, self.0) };
    }
}

// ---- Request buffers ----

/// The request's input buffer, exactly `T::SIZE` bytes, decoded. The I/O
/// manager's copy (system buffer) is read once into a local value, so a
/// METHOD_BUFFERED answer written into the same buffer cannot change it.
pub fn read_input<T: driver_proto::Wire>(request: WDFREQUEST, input_len: usize) -> Result<T, NtStatus> {
    if input_len != T::SIZE {
        return Err(status::INVALID_PARAMETER);
    }
    let mut buf: PVOID = null_mut();
    let mut len: usize = 0;
    // SAFETY: request is the live request being dispatched; buf and len are
    // valid out pointers.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfRequestRetrieveInputBuffer, request, T::SIZE, &mut buf, &mut len)
    };
    if !status::succeeded(st) || buf.is_null() || len != T::SIZE {
        return Err(status::INVALID_PARAMETER);
    }
    // SAFETY: WDF returned a buffer of `len` bytes owned by the request,
    // alive until it completes; it is only read here, into a copy.
    let bytes = unsafe { core::slice::from_raw_parts(buf.cast::<u8>(), len) };
    T::decode(bytes).ok_or(status::INVALID_PARAMETER)
}

/// Writes `value` to the start of the output buffer; Ok(bytes written)
pub fn write_output<T: driver_proto::Wire>(request: WDFREQUEST, output_len: usize, value: &T) -> Result<usize, NtStatus> {
    let out = output_bytes(request, output_len, T::SIZE)?;
    value.encode_into(&mut out[..T::SIZE]);
    Ok(T::SIZE)
}

/// The whole output buffer (system address; for direct-method IOCTLs WDF
/// maps the MDL), at least `min` bytes long
pub fn output_bytes<'r>(request: WDFREQUEST, output_len: usize, min: usize) -> Result<&'r mut [u8], NtStatus> {
    if output_len < min {
        return Err(status::BUFFER_TOO_SMALL);
    }
    if output_len == 0 {
        return Ok(&mut []);
    }
    let mut buf: PVOID = null_mut();
    let mut len: usize = 0;
    // SAFETY: as in read_input.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfRequestRetrieveOutputBuffer, request, min.max(1), &mut buf, &mut len)
    };
    if !status::succeeded(st) || buf.is_null() {
        return Err(if st == status::BUFFER_TOO_SMALL { st } else { status::INSUFFICIENT_RESOURCES });
    }
    // SAFETY: WDF returned `len` writable bytes owned by the request until it
    // completes. Callers drop the slice before completing the request ('r is
    // tied to that by convention: no caller keeps it past completion).
    Ok(unsafe { core::slice::from_raw_parts_mut(buf.cast::<u8>(), len) })
}

/// The output buffer's MDL (direct-method IOCTLs), None for an empty one
pub fn output_mdl(request: WDFREQUEST, output_len: usize) -> Result<Option<wdk_sys::PMDL>, NtStatus> {
    if output_len == 0 {
        return Ok(None);
    }
    let mut mdl: wdk_sys::PMDL = null_mut();
    // SAFETY: request is live; mdl is a valid out pointer.
    let st = unsafe { call_unsafe_wdf_function_binding!(WdfRequestRetrieveOutputWdmMdl, request, &mut mdl) };
    if !status::succeeded(st) || mdl.is_null() {
        return Err(status::INVALID_PARAMETER);
    }
    Ok(Some(mdl))
}

/// A partial MDL for the first `len` bytes of `full` (IoAllocateMdl +
/// IoBuildPartialMdl, at or below DISPATCH_LEVEL); free it with IoFreeMdl
/// once the USB stack is done with it. None: out of memory.
///
/// # Safety
/// `full` is a valid, locked MDL of at least `len` bytes, and `len` > 0.
pub unsafe fn partial_mdl(full: wdk_sys::PMDL, len: usize) -> Option<wdk_sys::PMDL> {
    // SAFETY: per the caller (MmGetMdlVirtualAddress).
    let va = unsafe { (*full).StartVa.cast::<u8>().add((*full).ByteOffset as usize) };
    // SAFETY: IoAllocateMdl at <= DISPATCH_LEVEL; no IRP.
    let partial = unsafe { wdk_sys::ntddk::IoAllocateMdl(va.cast(), len as u32, 0, 0, null_mut()) };
    if partial.is_null() {
        return None;
    }
    // SAFETY: both MDLs valid; the range lies inside `full`.
    unsafe { wdk_sys::ntddk::IoBuildPartialMdl(full, partial, va.cast(), len as u32) };
    Some(partial)
}

/// Interrupt time in 100 ns units, precise (KeQueryInterruptTimePrecise):
/// the clock QueryInterruptTimePrecise reads in user mode
pub fn interrupt_time_precise() -> u64 {
    let mut qpc: u64 = 0;
    // SAFETY: any IRQL; qpc is a valid out pointer.
    unsafe { wdk_sys::ntddk::KeQueryInterruptTimePrecise(&raw mut qpc) }
}

/// Completes a request
pub fn complete(request: WDFREQUEST, st: NtStatus, information: usize) {
    // SAFETY: the caller owns the request (dispatched to it, or returned by
    // a completion routine) and completes it once.
    unsafe {
        call_unsafe_wdf_function_binding!(WdfRequestCompleteWithInformation, request, st, information as u64)
    };
}

/// Interrupt time in 100 ns units (KeQueryInterruptTime), for the transfer
/// timeouts' "did it run out" test
pub fn now_100ns() -> u64 {
    // On x64 and ARM64, wdm.h defines KeQueryInterruptTime() as a macro (no
    // kernel export, so no binding): a volatile 64-bit read of
    // SharedInterruptTime = KI_USER_SHARED_DATA (0xFFFFF78000000000) + 0x8.
    const SHARED_INTERRUPT_TIME: usize = 0xFFFF_F780_0000_0008;
    // SAFETY: KUSER_SHARED_DATA is mapped at that address in every kernel
    // context at any IRQL; the field is 8-byte aligned, so the read is a
    // single access, as in the macro.
    unsafe { core::ptr::read_volatile(SHARED_INTERRUPT_TIME as *const u64) }
}

/// Waits until `count` is 0 or `limit_ms` have passed (PASSIVE_LEVEL).
/// Bounded by elapsed time: each sleep lasts at least a clock tick
/// (about 15.6 ms by default), not the 1 ms asked for.
pub fn wait_until_zero(count: &core::sync::atomic::AtomicU32, limit_ms: u32) -> bool {
    let start = now_100ns();
    let limit = limit_ms as u64 * 10_000;
    loop {
        if count.load(core::sync::atomic::Ordering::Acquire) == 0 {
            return true;
        }
        if now_100ns().wrapping_sub(start) >= limit {
            return false;
        }
        sleep_ms(1);
    }
}

/// Sleeps the calling thread (PASSIVE_LEVEL only)
pub fn sleep_ms(ms: u32) {
    let mut interval: i64 = -(ms as i64) * 10_000;
    // SAFETY: PASSIVE_LEVEL (every caller is a passive-queue handler, file
    // cleanup or a PnP callback); interval is a valid pointer. Not
    // alertable, so it returns STATUS_SUCCESS when the time is up.
    let _ = unsafe {
        wdk_sys::ntddk::KeDelayExecutionThread(
            wdk_sys::_MODE::KernelMode as i8,
            0,
            (&raw mut interval).cast(),
        )
    };
}
