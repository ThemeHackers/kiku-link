//! The open handle: its context (claimed interfaces, isochronous streams)
//! and what create, cleanup and close do.
//!
//! The device is exclusive (one handle at a time), but every bit of
//! per-handle state still lives here and is undone on cleanup, so nothing
//! of one session leaks into the next.

use core::cell::UnsafeCell;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicU32, Ordering};

use driver_proto::MAX_ISOCH_STREAMS;
use wdk_sys::{WDFDEVICE, WDFFILEOBJECT, WDFOBJECT, WDFREQUEST, call_unsafe_wdf_function_binding};

use crate::device::DeviceContext;
use crate::status;
use crate::wdf::{self, context};

/// Behind the device's spin lock (see `device::Guard::with_file`)
pub struct FileState {
    /// Bit per interface table index: interfaces this handle claimed
    pub claimed: u32,
    /// Cleanup started: requests still queued for this handle are cancelled
    pub closed: bool,
    /// Registered streams (WDF objects with a `StreamContext`; null = free)
    pub streams: [WDFOBJECT; MAX_ISOCH_STREAMS as usize],
    /// The last stream number handed out
    pub last_stream: u32,
}

impl FileState {
    pub fn claims(&self, index: usize) -> bool {
        index < 32 && self.claimed & (1 << index) != 0
    }
}

pub struct FileContext {
    /// The device's generation when the handle was opened
    pub generation: AtomicU32,
    pub state: UnsafeCell<FileState>,
}

context!(FileContext, FILE_CONTEXT_INFO, file_context_ptr);

impl FileContext {
    /// # Safety
    /// `file` is a live file object of this driver's device; the reference
    /// must not outlive it (callers run inside a request or file callback
    /// that keeps it alive).
    pub unsafe fn of<'a>(file: WDFFILEOBJECT) -> &'a FileContext {
        // SAFETY: per the caller.
        unsafe { &*file_context_ptr(file.cast()) }
    }
}

/// The device of a file object
fn device_of(file: WDFFILEOBJECT) -> WDFDEVICE {
    // SAFETY: file is live (WDF passed it in).
    unsafe { call_unsafe_wdf_function_binding!(WdfFileObjectGetDevice, file) }
}

/// EvtDeviceFileCreate
pub unsafe extern "C" fn evt_file_create(device: WDFDEVICE, request: WDFREQUEST, file: WDFFILEOBJECT) {
    // SAFETY: WDF passes our live device and file.
    let ctx = unsafe { DeviceContext::of(device) };
    let fctx = unsafe { FileContext::of(file) };

    if ctx.is_gone() || ctx.info().is_none() {
        wdf::complete(request, status::DEVICE_NOT_CONNECTED, 0);
        return;
    }
    // The device has no namespace: "\\?\...\{guid}\anything" is refused
    // SAFETY: file live; WDF returns its name (possibly NULL).
    let name = unsafe { call_unsafe_wdf_function_binding!(WdfFileObjectGetFileName, file) };
    // SAFETY: when not NULL, a UNICODE_STRING owned by the file object.
    if !name.is_null() && unsafe { (*name).Length } != 0 {
        wdf::complete(request, status::INVALID_PARAMETER, 0);
        return;
    }
    // WdfDeviceInitSetExclusive already refuses a second open; this keeps
    // the driver's own "one handle" assumption true even if it did not.
    if ctx.open.swap(true, Ordering::AcqRel) {
        wdf::complete(request, status::ACCESS_DENIED, 0);
        return;
    }
    fctx.generation.store(ctx.generation.load(Ordering::Acquire), Ordering::Release);
    {
        let mut g = ctx.lock();
        let (state, fstate) = g.with_file(fctx);
        state.open_file = file;
        *fstate = FileState {
            claimed: 0,
            closed: false,
            streams: [null_mut(); MAX_ISOCH_STREAMS as usize],
            last_stream: 0,
        };
    }
    wdf::complete(request, status::SUCCESS, 0);
}

/// EvtFileCleanup (the last handle closed; PASSIVE_LEVEL): ends the
/// handle's streams and transfers and releases its interfaces, putting
/// each back on alternate setting 0.
///
/// Setting 0 on close differs from WinUSB, which leaves the setting as it
/// was: an isochronous setting reserves bus bandwidth, and the next
/// session starts from a known state. The app reads the setting after
/// each claim (GET_ALT_SETTING), so it does not depend on either.
pub unsafe extern "C" fn evt_file_cleanup(file: WDFFILEOBJECT) {
    let device = device_of(file);
    // SAFETY: WDF passes a live file of our live device.
    let ctx = unsafe { DeviceContext::of(device) };
    let fctx = unsafe { FileContext::of(file) };
    let _ops = ctx.ops();

    let claimed = {
        let mut g = ctx.lock();
        let (_, fstate) = g.with_file(fctx);
        fstate.closed = true;
        core::mem::take(&mut fstate.claimed)
    };
    // Streams first: they hold slots on the interfaces' pipes
    crate::isoch::end_file_streams(ctx, fctx, None);

    let current = fctx.generation.load(Ordering::Acquire) == ctx.generation.load(Ordering::Acquire);
    if !current || ctx.is_gone() {
        // The handle died at a power change (the interface table is the new
        // start's, nothing this handle did survives in it), or the adapter
        // is leaving: its pipes are stopped already
        return;
    }
    let count = ctx.lock().state().interface_count;
    for index in 0..count.min(32) {
        if claimed & (1 << index) != 0 {
            crate::ioctl::reset_interface(ctx, index);
        }
    }
}

/// EvtFileClose: the handle is gone; the next open may come
pub unsafe extern "C" fn evt_file_close(file: WDFFILEOBJECT) {
    let device = device_of(file);
    // SAFETY: WDF passes a live file of our live device.
    let ctx = unsafe { DeviceContext::of(device) };
    // D0 exit reads open_file while holding ops (see device::evt_d0_exit)
    let _ops = ctx.ops();
    {
        let mut g = ctx.lock();
        let state = g.state();
        if state.open_file == file {
            state.open_file = null_mut();
        }
    }
    ctx.open.store(false, Ordering::Release);
}
