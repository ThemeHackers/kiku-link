//! Control transfers and bulk / interrupt transfers: the incoming IOCTL
//! request itself is formatted with a URB the driver builds (never one from
//! the app) and sent to the USB target asynchronously; a completion routine
//! maps the result and completes it. WDF cancels a sent request through the
//! I/O target when the app cancels it (CancelIoEx) or closes the handle.
//!
//! Own URBs instead of WdfUsbTargetPipeFormatRequestForRead/Write: one path
//! for zero-length writes (WDF would take the IOCTL's input buffer for a
//! NULL memory), no WDF max-packet-size check on reads (WinUSB allows any
//! read length), and the control transfer's timeout in the URB
//! (URB_FUNCTION_CONTROL_TRANSFER_EX) with the SETUP packet sent as given.

use core::mem::size_of;
use core::ptr::null_mut;
use core::sync::atomic::Ordering;

use driver_proto::{ControlRequest, PIPE_BULK, PIPE_INTERRUPT, PIPE_READ_TIME, PipeRequest, check};
use wdk_sys::{
    PMDL, PURB, PWDF_REQUEST_COMPLETION_PARAMS, WDFCONTEXT, WDFDEVICE, WDFIOTARGET, WDFMEMORY, WDFOBJECT,
    WDFREQUEST, WDFUSBPIPE, call_unsafe_wdf_function_binding,
};

use crate::device::{DeviceContext, Guard, Pipe};
use crate::file::FileContext;
use crate::status::{self, NtStatus};
use crate::wdf::{self, context};

/// usb.h values the driver puts into URBs, pinned to wdk-sys's constants
pub mod urb {
    pub const FUNCTION_BULK_OR_INTERRUPT_TRANSFER: u16 = 0x0009;
    pub const FUNCTION_ISOCH_TRANSFER: u16 = 0x000A;
    pub const FUNCTION_CONTROL_TRANSFER_EX: u16 = 0x0032;
    pub const TRANSFER_DIRECTION_IN: u32 = 0x0000_0001;
    pub const SHORT_TRANSFER_OK: u32 = 0x0000_0002;
    pub const START_ISO_TRANSFER_ASAP: u32 = 0x0000_0004;
    pub const DEFAULT_PIPE_TRANSFER: u32 = 0x0000_0008;

    const _: () = {
        assert!(FUNCTION_BULK_OR_INTERRUPT_TRANSFER as u32 == wdk_sys::URB_FUNCTION_BULK_OR_INTERRUPT_TRANSFER);
        assert!(FUNCTION_ISOCH_TRANSFER as u32 == wdk_sys::URB_FUNCTION_ISOCH_TRANSFER);
        assert!(FUNCTION_CONTROL_TRANSFER_EX as u32 == wdk_sys::URB_FUNCTION_CONTROL_TRANSFER_EX);
        assert!(TRANSFER_DIRECTION_IN == wdk_sys::USBD_TRANSFER_DIRECTION_IN);
        assert!(SHORT_TRANSFER_OK == wdk_sys::USBD_SHORT_TRANSFER_OK);
        assert!(START_ISO_TRANSFER_ASAP == wdk_sys::USBD_START_ISO_TRANSFER_ASAP);
        assert!(DEFAULT_PIPE_TRANSFER == wdk_sys::USBD_DEFAULT_PIPE_TRANSFER);
    };
}

/// What a sent request needs at completion
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    /// A zeroed context (WDF zero-fills it); never written by the driver
    #[allow(dead_code)]
    None = 0,
    Control = 1,
    Pipe = 2,
    IsochIn = 3,
    IsochOut = 4,
}

/// Per-request context (WdfDeviceInitSetRequestAttributes). Valid when
/// zeroed (Kind::None).
pub struct RequestContext {
    pub kind: Kind,
    pub device: WDFDEVICE,
    /// Interface table index + 1 of the transfer's pipe (0: none, control)
    pub iface: u32,
    /// The URB the request was formatted with
    pub urb: PURB,
    /// Isochronous: the stream object and slot
    pub stream: WDFOBJECT,
    pub slot: u32,
    /// Isochronous IN and PIPE_READ_TIME reads: the partial MDL of the data
    /// part (freed at completion)
    pub partial_mdl: PMDL,
    /// Isochronous IN: system address of the packet results (the head of
    /// the output buffer). PIPE_READ_TIME reads: of the completion time
    /// (the buffer's last READ_TIME_LEN bytes)
    pub results: *mut u8,
    /// Isochronous: packets in the URB; IN: bytes per packet
    pub packets: u32,
    pub packet_len: u32,
    /// Bytes the app's buffer holds for data (the most a completion may
    /// report)
    pub length: usize,
    /// Transfers with a timeout: when sent and the limit
    pub sent_at: u64,
    pub timeout_ms: u32,
}

context!(RequestContext, REQUEST_CONTEXT_INFO, request_context_ptr);

/// The context of a request of this device.
///
/// # Safety
/// `request` is live and owned by the caller; one reference at a time.
pub unsafe fn request_context<'a>(request: WDFREQUEST) -> &'a mut RequestContext {
    // SAFETY: per the caller; every request of the device carries the
    // context (WdfDeviceInitSetRequestAttributes).
    unsafe { &mut *request_context_ptr(request.cast()) }
}

// ---- Lookup ----

/// A pipe of a claimed interface's current setting, reserved for one
/// transfer: the interface's in-flight count is raised (release with
/// `DeviceContext::transfer_done`). DEVICE_BUSY while the interface's
/// setting is changing.
pub fn reserve_pipe(
    g: &mut Guard<'_>,
    ctx: &DeviceContext,
    fctx: &FileContext,
    address: u8,
) -> Result<(usize, Pipe), NtStatus> {
    let (state, fstate) = g.with_file(fctx);
    if fstate.closed {
        return Err(status::CANCELLED);
    }
    for index in 0..state.interface_count {
        if !fstate.claims(index) {
            continue;
        }
        let iface = &state.interfaces[index];
        if let Some(pipe) = iface.pipe(address) {
            if iface.changing {
                return Err(status::DEVICE_BUSY);
            }
            ctx.pending[index].fetch_add(1, Ordering::AcqRel);
            return Ok((index, *pipe));
        }
    }
    Err(status::INVALID_PARAMETER)
}

// ---- URBs ----

/// A URB in memory parented to the request (freed when it completes)
fn create_urb(ctx: &DeviceContext, request: WDFREQUEST) -> Result<(WDFMEMORY, PURB), NtStatus> {
    let mut attributes = wdf::attributes_parent(request.cast());
    let mut memory: WDFMEMORY = null_mut();
    let mut urb: PURB = null_mut();
    // SAFETY: usb live; valid attributes and out pointers. Callable at
    // DISPATCH_LEVEL or below.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfUsbTargetDeviceCreateUrb, ctx.usb, &mut attributes, &mut memory, &mut urb)
    };
    if !status::succeeded(st) || urb.is_null() {
        return Err(status::INSUFFICIENT_RESOURCES);
    }
    Ok((memory, urb))
}

/// Sends a formatted request; Err: not sent, complete it with this
/// (contract) status
pub fn send(ctx: &DeviceContext, request: WDFREQUEST, target: WDFIOTARGET, timeout_ms: u32) -> Result<(), NtStatus> {
    let mut options = wdf::send_options(timeout_ms);
    let options_ptr: *mut wdk_sys::WDF_REQUEST_SEND_OPTIONS =
        if timeout_ms != 0 { &raw mut options } else { null_mut() };
    // SAFETY: request formatted for `target` with its completion routine set;
    // the options live for the call.
    let sent = unsafe { call_unsafe_wdf_function_binding!(WdfRequestSend, request, target, options_ptr) };
    if sent != 0 {
        return Ok(());
    }
    // SAFETY: the request was not sent, so it is still ours.
    let st = unsafe { call_unsafe_wdf_function_binding!(WdfRequestGetStatus, request) };
    Err(status::not_sent(st, ctx.is_gone()))
}

// ---- Control ----

/// CONTROL_IN / CONTROL_OUT. Ok: sent (completion routine owns the
/// request); Err: complete it with this status.
pub fn control(
    ctx: &DeviceContext,
    request: WDFREQUEST,
    input_len: usize,
    output_len: usize,
    ioctl_in: bool,
) -> Result<(), NtStatus> {
    let req: ControlRequest = wdf::read_input(request, input_len)?;
    check::control(ioctl_in, &req, output_len).map_err(status::invalid)?;
    let mdl = wdf::output_mdl(request, output_len)?;
    let (memory, urb) = create_urb(ctx, request)?;

    let mut flags = urb::DEFAULT_PIPE_TRANSFER;
    if ioctl_in {
        flags |= urb::TRANSFER_DIRECTION_IN | urb::SHORT_TRANSFER_OK;
    }
    // SAFETY: urb points at a zeroed URB union of the right size owned by
    // `memory`; only the control-transfer member is written.
    unsafe {
        let t = &mut (*urb).__bindgen_anon_1.UrbControlTransferEx;
        t.Hdr.Length = size_of::<wdk_sys::_URB_CONTROL_TRANSFER_EX>() as u16;
        t.Hdr.Function = urb::FUNCTION_CONTROL_TRANSFER_EX;
        t.Hdr.Status = 0;
        t.PipeHandle = null_mut();
        t.TransferFlags = flags;
        t.TransferBufferLength = output_len as u32;
        t.TransferBuffer = null_mut();
        t.TransferBufferMDL = mdl.unwrap_or(null_mut());
        t.Timeout = req.timeout_ms;
        t.SetupPacket = req.setup;
    }
    // SAFETY: usb live; request ours; memory holds the URB.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfUsbTargetDeviceFormatRequestForUrb, ctx.usb, request, memory, null_mut())
    };
    if !status::succeeded(st) {
        return Err(status::not_sent(st, ctx.is_gone()));
    }
    // SAFETY: request ours, not sent yet.
    let rctx = unsafe { request_context(request) };
    *rctx = RequestContext {
        kind: Kind::Control,
        device: ctx.device,
        iface: 0,
        urb,
        stream: null_mut(),
        slot: 0,
        partial_mdl: null_mut(),
        results: null_mut(),
        packets: 0,
        packet_len: 0,
        length: output_len,
        sent_at: wdf::now_100ns(),
        timeout_ms: req.timeout_ms,
    };
    set_completion(request, completed);
    // A WDF timeout a second after the URB's, in case a controller ignores
    // the URB timeout; either way the app sees IO_TIMEOUT
    send(ctx, request, wdf::device_target(ctx.usb), req.timeout_ms.saturating_add(1000))
}

// ---- Bulk and interrupt ----

/// READ_PIPE / WRITE_PIPE
pub fn pipe(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    input_len: usize,
    output_len: usize,
    read: bool,
) -> Result<(), NtStatus> {
    let req: PipeRequest = wdf::read_input(request, input_len)?;
    if req.reserved != [0; 3] {
        return Err(status::INVALID_PARAMETER);
    }
    let data_len = check::pipe_transfer(read, output_len, req.flags).map_err(status::invalid)?;
    let is_in = req.pipe & 0x80 != 0;
    if is_in != read {
        return Err(status::INVALID_PARAMETER);
    }
    let (index, pipe) = reserve_pipe(&mut ctx.lock(), ctx, fctx, req.pipe)?;
    let result = (|| {
        if pipe.entry.kind != PIPE_BULK && pipe.entry.kind != PIPE_INTERRUPT {
            return Err(status::INVALID_PARAMETER);
        }
        let shape = PipeShape { len: output_len, data_len, read, timed: req.flags & PIPE_READ_TIME != 0 };
        send_pipe(ctx, request, index, pipe.handle, shape, req.timeout_ms)
    })();
    if result.is_err() {
        ctx.transfer_done(index);
    }
    result
}

/// A bulk / interrupt transfer's buffer: `len` bytes (the app's data
/// buffer), of which the USB transfer moves up to `data_len`; `timed`: a
/// PIPE_READ_TIME read, whose completion time goes after them
#[derive(Clone, Copy)]
struct PipeShape {
    len: usize,
    data_len: usize,
    read: bool,
    timed: bool,
}

fn send_pipe(
    ctx: &DeviceContext,
    request: WDFREQUEST,
    index: usize,
    pipe: WDFUSBPIPE,
    shape: PipeShape,
    timeout_ms: u32,
) -> Result<(), NtStatus> {
    let PipeShape { len, data_len, read, timed } = shape;
    let full = wdf::output_mdl(request, len)?;
    // PIPE_READ_TIME: the transfer reads into a partial MDL of the data
    // part; the time is written through the buffer's system address
    let (mdl, partial, time_at) = if timed {
        let full = full.ok_or(status::INVALID_PARAMETER)?;
        // check::pipe_transfer: len = data_len + READ_TIME_LEN, data_len > 0
        let bytes = wdf::output_bytes(request, len, len)?;
        let time_at = match bytes.get_mut(data_len..) {
            Some(t) if t.len() == driver_proto::READ_TIME_LEN => t.as_mut_ptr(),
            _ => return Err(status::INVALID_PARAMETER),
        };
        // SAFETY: full is the request's locked output MDL of `len` bytes;
        // the data part, 0..data_len, lies inside it and is not empty.
        let partial = unsafe { wdf::partial_mdl(full, data_len) }.ok_or(status::INSUFFICIENT_RESOURCES)?;
        (Some(partial), partial, time_at)
    } else {
        (full, null_mut(), null_mut())
    };
    let free_partial = || {
        if !partial.is_null() {
            // SAFETY: allocated above, not handed to anyone.
            unsafe { wdk_sys::ntddk::IoFreeMdl(partial) };
        }
    };
    let (memory, urb) = create_urb(ctx, request).inspect_err(|_| free_partial())?;
    // SAFETY: pipe live (reserved: its interface cannot change setting
    // while the in-flight count is raised).
    let handle = unsafe { call_unsafe_wdf_function_binding!(WdfUsbTargetPipeWdmGetPipeHandle, pipe) };
    // SAFETY: urb is a zeroed URB union owned by `memory`.
    unsafe {
        let t = &mut (*urb).__bindgen_anon_1.UrbBulkOrInterruptTransfer;
        t.Hdr.Length = size_of::<wdk_sys::_URB_BULK_OR_INTERRUPT_TRANSFER>() as u16;
        t.Hdr.Function = urb::FUNCTION_BULK_OR_INTERRUPT_TRANSFER;
        t.Hdr.Status = 0;
        t.PipeHandle = handle;
        t.TransferFlags = if read { urb::TRANSFER_DIRECTION_IN | urb::SHORT_TRANSFER_OK } else { 0 };
        t.TransferBufferLength = data_len as u32;
        t.TransferBuffer = null_mut();
        t.TransferBufferMDL = mdl.unwrap_or(null_mut());
    }
    // SAFETY: pipe live; request ours; memory holds the URB.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfUsbTargetPipeFormatRequestForUrb, pipe, request, memory, null_mut())
    };
    if !status::succeeded(st) {
        free_partial();
        return Err(status::not_sent(st, ctx.is_gone()));
    }
    // SAFETY: request ours, not sent yet.
    let rctx = unsafe { request_context(request) };
    *rctx = RequestContext {
        kind: Kind::Pipe,
        device: ctx.device,
        iface: index as u32 + 1,
        urb,
        stream: null_mut(),
        slot: 0,
        partial_mdl: partial,
        results: time_at,
        packets: 0,
        packet_len: 0,
        length: data_len,
        sent_at: wdf::now_100ns(),
        timeout_ms,
    };
    set_completion(request, completed);
    // Not sent: the completion routine does not run, the MDL is ours
    send(ctx, request, wdf::pipe_target(pipe), timeout_ms).inspect_err(|_| free_partial())
}

pub type Completion = unsafe extern "C" fn(WDFREQUEST, WDFIOTARGET, PWDF_REQUEST_COMPLETION_PARAMS, WDFCONTEXT);

pub fn set_completion(request: WDFREQUEST, routine: Completion) {
    // SAFETY: request ours, not sent yet; the routine is a 'static fn.
    unsafe { call_unsafe_wdf_function_binding!(WdfRequestSetCompletionRoutine, request, Some(routine), null_mut()) };
}

/// The contract status of a finished transfer; a cancel after the
/// transfer's own timeout is a timeout
pub fn finish_status(ctx: &DeviceContext, rctx: &RequestContext, nt: NtStatus, usbd: i32) -> NtStatus {
    let st = status::transfer(nt, usbd, ctx.is_gone());
    if st == status::CANCELLED && rctx.timeout_ms != 0 {
        let elapsed_ms = wdf::now_100ns().saturating_sub(rctx.sent_at) / 10_000;
        if elapsed_ms >= rctx.timeout_ms as u64 {
            return status::IO_TIMEOUT;
        }
    }
    st
}

/// Completion of control and bulk / interrupt transfers (any IRQL up to
/// DISPATCH_LEVEL)
unsafe extern "C" fn completed(
    request: WDFREQUEST,
    _target: WDFIOTARGET,
    _params: PWDF_REQUEST_COMPLETION_PARAMS,
    _context: WDFCONTEXT,
) {
    // SAFETY: WDF returns the request we sent, ours again; its context was
    // filled before sending.
    let rctx = unsafe { request_context(request) };
    // SAFETY: the device outlives its requests.
    let ctx = unsafe { DeviceContext::of(rctx.device) };
    // SAFETY: request ours.
    let nt = unsafe { call_unsafe_wdf_function_binding!(WdfRequestGetStatus, request) };
    // SAFETY: rctx.urb is the request's URB (memory parented to the request,
    // alive until it completes); the USB stack is done with it.
    let (usbd, transferred) = unsafe {
        match rctx.kind {
            Kind::Control => {
                let t = &(*rctx.urb).__bindgen_anon_1.UrbControlTransferEx;
                (t.Hdr.Status, t.TransferBufferLength as usize)
            }
            _ => {
                let t = &(*rctx.urb).__bindgen_anon_1.UrbBulkOrInterruptTransfer;
                (t.Hdr.Status, t.TransferBufferLength as usize)
            }
        }
    };
    let st = finish_status(ctx, rctx, nt, usbd);
    if rctx.kind == Kind::Pipe {
        // PIPE_READ_TIME: when it completed, after the data part
        if !rctx.results.is_null() {
            let time = wdf::interrupt_time_precise().to_le_bytes();
            // SAFETY: results points at the READ_TIME_LEN bytes after the
            // data part, in the output buffer's system address, which lives
            // until the request completes (below).
            unsafe { core::ptr::copy_nonoverlapping(time.as_ptr(), rctx.results, time.len()) };
            rctx.results = null_mut();
        }
        if !rctx.partial_mdl.is_null() {
            // SAFETY: allocated at send; the USB stack is done with it.
            unsafe { wdk_sys::ntddk::IoFreeMdl(rctx.partial_mdl) };
            rctx.partial_mdl = null_mut();
        }
    }
    if rctx.iface != 0 {
        ctx.transfer_done(rctx.iface as usize - 1);
    }
    // Never report more than the app's buffer holds
    let transferred = transferred.min(rctx.length);
    wdf::complete(request, st, if status::succeeded(st) { transferred } else { 0 });
}
