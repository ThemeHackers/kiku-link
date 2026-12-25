//! Isochronous streams: the equivalent of WinUsb_RegisterIsochBuffer,
//! Read/WriteIsochPipeAsap and UnregisterIsochBuffer.
//!
//! ISOCH_REGISTER (passive queue) checks the pipe and the shape
//! (`driver_logic::isoch`) and makes a stream object holding one
//! preallocated isochronous URB per slot (WdfUsbTargetDeviceCreateIsochUrb,
//! which needs the USBD client contract 602 the USB device was created
//! with). ISOCH_READ / ISOCH_WRITE (default queue) name a stream and a slot:
//! the incoming request is formatted with that slot's URB and sent, and
//! the app's buffer is used in place through its MDL (READ: a partial MDL
//! of the data part, the packet results written into the head at
//! completion).
//!
//! Start frame: every transfer goes with USBD_START_ISO_TRANSFER_ASAP. The
//! first transfer on a pipe starts as soon as the stack can; the stack then
//! tracks the next frame, and each later transfer continues from it
//! (WinUSB's ContinueStream). Packets of a transfer that comes too late for
//! that frame are treated as late and not sent (their descriptors carry a
//! "late" USBD status). After 1024 frames without a transfer the stack
//! forgets the frame and the next transfer starts as soon as possible again
//! ("How to transfer data to USB isochronous endpoints", Microsoft Learn).
//! An explicit start frame (current frame from
//! WdfUsbTargetDeviceRetrieveCurrentFrameNumber plus a lead) was not
//! chosen: the lead each host controller needs is not documented, and a
//! frame out of range fails the whole transfer (USBD_STATUS_BAD_START_FRAME).
//! So ISOCH_CONTINUE is accepted and does not change the URB; the
//! difference to WinUSB is that a continued transfer after a short gap
//! loses its late packets instead of failing as a whole (see README.md
//! "Open points").
//!
//! Lifetime: a stream object is in its file's table until unregister,
//! release, a setting change, cleanup or D0 exit removes it (under the
//! device lock, so no new transfer finds it). Each sent transfer holds a
//! WDF reference on the stream object and on its slot's URB memory, so a
//! late completion never touches freed memory; the remover still aborts
//! the pipe and waits for the in-flight count to reach 0 before deleting.

use core::mem::size_of;
use core::ptr::null_mut;
use core::sync::atomic::Ordering;

use driver_logic::flight::{Busy, InFlight};
use driver_logic::isoch::{Layout, Shape, next_stream, packet_result, read_end, urb_len};
use driver_logic::stats::{self, Timeline};
use driver_proto::check::IsochPipe;
use driver_proto::{IsochPacket, IsochRegister, IsochStream, IsochTransfer, MAX_ISOCH_SLOTS, Wire};
use wdk_sys::{
    PMDL, PURB, PWDF_REQUEST_COMPLETION_PARAMS, WDFCONTEXT, WDFIOTARGET, WDFMEMORY, WDFOBJECT, WDFREQUEST, WDFUSBPIPE,
    call_unsafe_wdf_function_binding,
};

use crate::device::DeviceContext;
use crate::file::FileContext;
use crate::status::{self, NtStatus};
use crate::transfer::{self, Kind, RequestContext, request_context, urb};
use crate::wdf::{self, context};

/// One transfer slot: its URB, and whether a transfer is pending in it
pub struct Slot {
    pub memory: WDFMEMORY,
    pub urb: PURB,
    pub busy: Busy,
}

/// A registered stream. Every field but the atomics is written before the
/// stream enters its file's table and read-only afterwards. Valid zeroed.
pub struct StreamContext {
    /// The app's number for it (never 0)
    pub id: u32,
    /// Interface table index of its pipe
    pub iface: usize,
    pub pipe: WDFUSBPIPE,
    pub usbd_pipe: wdk_sys::USBD_PIPE_HANDLE,
    /// The pipe's facts and what each transfer looks like
    pub shape: Shape,
    /// Transfers sent and not completed
    pub pending: InFlight,
    /// The frames the transfers started in, for GET_STATS
    pub timeline: Timeline,
    pub slot: [Slot; MAX_ISOCH_SLOTS as usize],
}

context!(StreamContext, STREAM_CONTEXT_INFO, stream_context_ptr);

/// # Safety
/// `obj` is a live stream object (in a file's table, or referenced).
unsafe fn stream<'a>(obj: WDFOBJECT) -> &'a StreamContext {
    // SAFETY: per the caller.
    unsafe { &*stream_context_ptr(obj) }
}

/// GET_ISO_URB_SIZE(n) of usbdlib.h: sizeof(struct _URB_ISOCH_TRANSFER) +
/// n * sizeof(USBD_ISO_PACKET_DESCRIPTOR), the trailing IsoPacket[1]
/// counted once more, as in the header
fn iso_urb_size(packets: u32) -> Option<u16> {
    urb_len(size_of::<wdk_sys::_URB_ISOCH_TRANSFER>(), size_of::<wdk_sys::USBD_ISO_PACKET_DESCRIPTOR>(), packets)
}

/// Packet descriptor `i` of an isochronous URB.
///
/// # Safety
/// `urb` was allocated for more than `i` packets.
unsafe fn packet(urb: PURB, i: u32) -> *mut wdk_sys::USBD_ISO_PACKET_DESCRIPTOR {
    // SAFETY: per the caller: IsoPacket is the URB's trailing array, which
    // WdfUsbTargetDeviceCreateIsochUrb sized for the slot's packets.
    unsafe {
        (&raw mut (*urb).__bindgen_anon_1.UrbIsochronousTransfer.IsoPacket)
            .cast::<wdk_sys::USBD_ISO_PACKET_DESCRIPTOR>()
            .add(i as usize)
    }
}

/// The File argument of WdfObject(De)ReferenceActual is `_In_z_`: WDF's
/// reference tracking may print it, so it is never NULL
const REF_FILE: &core::ffi::CStr = c"isoch.rs";

// WdfObjectReference(H) is a macro in wdfobject.h:
// WdfObjectReferenceActual(H, NULL, __LINE__, __FILE__); likewise for
// WdfObjectDereference.
fn obj_ref(obj: WDFOBJECT) {
    // SAFETY: obj is live (in the table, under the lock, or referenced).
    unsafe {
        call_unsafe_wdf_function_binding!(WdfObjectReferenceActual, obj, null_mut(), line!() as i32, REF_FILE.as_ptr())
    };
}

fn obj_deref(obj: WDFOBJECT) {
    // SAFETY: balances an obj_ref.
    unsafe {
        call_unsafe_wdf_function_binding!(
            WdfObjectDereferenceActual,
            obj,
            null_mut(),
            line!() as i32,
            REF_FILE.as_ptr()
        )
    };
}

// ---- Register ----

/// ISOCH_REGISTER (passive queue, ops held). Ok: bytes written to the
/// output buffer.
pub fn register(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    input_len: usize,
    output_len: usize,
) -> Result<usize, NtStatus> {
    let req: IsochRegister = wdf::read_input(request, input_len)?;
    if output_len < IsochStream::SIZE {
        return Err(status::BUFFER_TOO_SMALL);
    }
    let info = ctx.info().ok_or(status::DEVICE_NOT_CONNECTED)?;

    // The pipe: isochronous, in a claimed interface's current setting, no
    // other stream on it; room for one more stream
    let (index, pipe) = {
        let mut g = ctx.lock();
        let (state, fstate) = g.with_file(fctx);
        if fstate.closed {
            return Err(status::CANCELLED);
        }
        let (index, pipe) = state.table.isoch_pipe(fstate.claimed, req.pipe)?;
        let mut free = false;
        for &s in &fstate.streams {
            if s.is_null() {
                free = true;
            } else {
                // SAFETY: in the table, so live; under the lock.
                if unsafe { stream(s) }.pipe == pipe.handle {
                    return Err(status::DEVICE_BUSY);
                }
            }
        }
        if !free {
            return Err(status::INSUFFICIENT_RESOURCES);
        }
        (index, pipe)
    };

    let pipe_info = IsochPipe {
        is_in: pipe.entry.address & 0x80 != 0,
        bytes_per_interval: pipe.entry.max_bytes_per_interval,
        high_speed: info.high_speed(),
        interval: pipe.entry.interval,
    };
    let shape = Shape::new(&req, pipe_info)?;

    // The stream object. Its slot URBs are its children, and
    // WdfUsbTargetDeviceCreateIsochUrb wants a parent chain that leads to
    // the WDFUSBDEVICE (or a WDFREQUEST), so the stream's parent is the USB
    // device, not the file. Every path that ends a handle deletes its
    // streams (unregister, release, setting change, cleanup, D0 exit).
    let mut attributes = wdf::attributes_with(&STREAM_CONTEXT_INFO);
    attributes.ParentObject = ctx.usb.cast();
    let mut obj: WDFOBJECT = null_mut();
    // SAFETY: valid attributes and out pointer.
    let st = unsafe { call_unsafe_wdf_function_binding!(WdfObjectCreate, &mut attributes, &mut obj) };
    if !status::succeeded(st) {
        return Err(status::INSUFFICIENT_RESOURCES);
    }
    // SAFETY: just created with StreamContext; not shared until it enters
    // the table below.
    let s = unsafe { &mut *stream_context_ptr(obj) };
    s.iface = index;
    s.pipe = pipe.handle;
    // SAFETY: pipe live (ops held: no setting change can delete it).
    s.usbd_pipe = unsafe { call_unsafe_wdf_function_binding!(WdfUsbTargetPipeWdmGetPipeHandle, pipe.handle) };
    s.shape = shape;
    for slot in s.slot.iter_mut().take(req.slots as usize) {
        let mut slot_attributes = wdf::attributes_parent(obj);
        let mut memory: WDFMEMORY = null_mut();
        let mut urb_ptr: PURB = null_mut();
        // SAFETY: usb live (created with USBD client contract 602, which
        // this call requires); valid attributes and out pointers.
        let st = unsafe {
            call_unsafe_wdf_function_binding!(
                WdfUsbTargetDeviceCreateIsochUrb,
                ctx.usb,
                &mut slot_attributes,
                shape.packets,
                &mut memory,
                &mut urb_ptr
            )
        };
        if !status::succeeded(st) || urb_ptr.is_null() {
            // SAFETY: obj is ours alone; deleting it deletes the slot URBs.
            unsafe { call_unsafe_wdf_function_binding!(WdfObjectDelete, obj) };
            return Err(status::INSUFFICIENT_RESOURCES);
        }
        slot.memory = memory;
        slot.urb = urb_ptr;
    }

    // Into the table with a fresh number (a free entry was seen above and
    // nothing could take it: ops is held)
    let id = {
        let mut g = ctx.lock();
        let (_, fstate) = g.with_file(fctx);
        match fstate.streams.iter().position(|o| o.is_null()) {
            Some(free) => {
                let id = next_stream(fstate.last_stream, |id| {
                    // SAFETY: table entries are live; under the lock.
                    fstate.streams.iter().any(|&o| !o.is_null() && unsafe { stream(o) }.id == id)
                });
                fstate.last_stream = id;
                s.id = id;
                fstate.streams[free] = obj;
                Some(id)
            }
            None => None,
        }
    };
    let Some(id) = id else {
        // SAFETY: not in the table, ours alone.
        unsafe { call_unsafe_wdf_function_binding!(WdfObjectDelete, obj) };
        return Err(status::INSUFFICIENT_RESOURCES);
    };
    let answer = IsochStream { stream: id, packet_len: shape.packet_len, reserved: [0; 2] };
    wdf::write_output(request, output_len, &answer).inspect_err(|_| {
        // The app never learns the number: take the stream back
        {
            let mut g = ctx.lock();
            let (_, fstate) = g.with_file(fctx);
            if let Some(entry) = fstate.streams.iter_mut().find(|o| **o == obj) {
                *entry = null_mut();
            }
        }
        end_stream(obj, false);
    })
}

// ---- End ----

/// ISOCH_UNREGISTER (passive queue, ops held)
pub fn unregister(ctx: &DeviceContext, fctx: &FileContext, request: WDFREQUEST, input_len: usize) -> NtStatus {
    let req: IsochStream = match wdf::read_input(request, input_len) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let obj = {
        let mut g = ctx.lock();
        let (_, fstate) = g.with_file(fctx);
        // SAFETY: table entries are live; under the lock.
        let Some(entry) = fstate.streams.iter_mut().find(|o| !o.is_null() && unsafe { stream(**o) }.id == req.stream)
        else {
            return status::INVALID_PARAMETER;
        };
        core::mem::replace(entry, null_mut())
    };
    end_stream(obj, !ctx.is_gone());
    status::SUCCESS
}

/// Ends the streams of a file (all, or those on interface table entry
/// `only`): out of the table, the pipe aborted, in-flight transfers
/// drained, the object deleted (PASSIVE_LEVEL, ops held)
pub fn end_file_streams(ctx: &DeviceContext, fctx: &FileContext, only: Option<usize>) {
    // Abort only while the handle's pipes are the current ones (a handle of
    // an older generation had its streams ended at D0 exit)
    let current = ctx.power.is_current(fctx.generation.load(Ordering::Acquire));
    end_matching(ctx, fctx, only, current && !ctx.is_gone());
}

/// D0 exit: the pipes are stopped already (their transfers cancelled), so
/// the streams go without an abort
pub fn end_file_streams_stopped(ctx: &DeviceContext, fctx: &FileContext) {
    end_matching(ctx, fctx, None, false);
}

fn end_matching(ctx: &DeviceContext, fctx: &FileContext, only: Option<usize>, abort: bool) {
    let mut taken = [null_mut(); driver_proto::MAX_ISOCH_STREAMS as usize];
    {
        let mut g = ctx.lock();
        let (_, fstate) = g.with_file(fctx);
        for (i, entry) in fstate.streams.iter_mut().enumerate() {
            if entry.is_null() {
                continue;
            }
            // SAFETY: in the table, live; under the lock.
            if only.is_none_or(|index| unsafe { stream(*entry) }.iface == index) {
                taken[i] = core::mem::replace(entry, null_mut());
            }
        }
    }
    for obj in taken {
        if !obj.is_null() {
            end_stream(obj, abort);
        }
    }
}

const STREAM_DRAIN_LIMIT_MS: u32 = 10_000;

/// A stream already out of its table: abort its pipe (if asked), wait for
/// its transfers, delete it
fn end_stream(obj: WDFOBJECT, abort: bool) {
    // SAFETY: the caller took obj out of the table; it is live until the
    // delete below (and longer while transfers hold references).
    let s = unsafe { stream(obj) };
    if abort {
        let mut options = wdf::send_options(wdf::SYNC_TIMEOUT_MS);
        // SAFETY: PASSIVE_LEVEL, ops held: the pipe object is the current
        // setting's and stays alive for the call. A failed abort is not
        // reported: the bounded wait below covers transfers it left.
        let _ = unsafe {
            call_unsafe_wdf_function_binding!(WdfUsbTargetPipeAbortSynchronously, s.pipe, null_mut(), &mut options)
        };
    }
    wdf::wait_until_empty(&s.pending, STREAM_DRAIN_LIMIT_MS);
    // Transfers still out (if the wait gave up) keep the object's memory
    // alive through their references
    // SAFETY: obj is ours (out of the table); WDF frees it when the last
    // reference goes.
    unsafe { call_unsafe_wdf_function_binding!(WdfObjectDelete, obj) };
}

// ---- Transfers ----

/// ISOCH_READ / ISOCH_WRITE (default queue, any IRQL up to DISPATCH_LEVEL)
pub fn transfer(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    input_len: usize,
    output_len: usize,
    read: bool,
) -> Result<(), NtStatus> {
    let req: IsochTransfer = wdf::read_input(request, input_len)?;

    // Find and reserve the slot
    let (obj, layout) = {
        let mut g = ctx.lock();
        let (state, fstate) = g.with_file(fctx);
        if fstate.closed {
            return Err(status::CANCELLED);
        }
        // SAFETY: table entries are live; under the lock.
        let obj = *fstate
            .streams
            .iter()
            .find(|o| !o.is_null() && unsafe { stream(**o) }.id == req.stream)
            .ok_or(status::INVALID_PARAMETER)?;
        // SAFETY: as above.
        let s = unsafe { stream(obj) };
        let layout = s.shape.transfer(&req, read, output_len)?;
        if state.table.interfaces[s.iface].changing {
            return Err(status::DEVICE_BUSY);
        }
        let slot = &s.slot[req.slot as usize];
        if !slot.busy.take() {
            return Err(status::DEVICE_BUSY);
        }
        s.pending.add();
        ctx.pending[s.iface].add();
        obj_ref(obj);
        obj_ref(slot.memory.cast());
        (obj, layout)
    };

    // SAFETY: referenced above.
    let s = unsafe { stream(obj) };
    let result = submit(ctx, request, obj, s, req.slot, layout, output_len, read);
    if result.is_err() {
        release_slot(ctx, obj, s, req.slot);
    }
    result
}

/// Undoes a slot reservation (a failed submit, or after completion)
fn release_slot(ctx: &DeviceContext, obj: WDFOBJECT, s: &StreamContext, slot: u32) {
    let memory = s.slot[slot as usize].memory;
    s.slot[slot as usize].busy.release();
    let iface = s.iface;
    s.pending.done();
    ctx.transfer_done(iface);
    // `s` must not be used past here: the remover may delete the stream
    obj_deref(memory.cast());
    obj_deref(obj);
}

#[allow(clippy::too_many_arguments)]
fn submit(
    ctx: &DeviceContext,
    request: WDFREQUEST,
    obj: WDFOBJECT,
    s: &StreamContext,
    slot: u32,
    layout: Layout,
    output_len: usize,
    read: bool,
) -> Result<(), NtStatus> {
    let full = wdf::output_mdl(request, output_len)?.ok_or(status::INVALID_PARAMETER)?;
    let urb_ptr = s.slot[slot as usize].urb;

    let urb_size = iso_urb_size(layout.packets).ok_or(status::INVALID_PARAMETER)?;
    // READ: the data part of the buffer, after the packet results
    // (Shape::transfer: output_len = results_len + data_len, data_len > 0)
    let partial = if read {
        // SAFETY: full is the request's locked output MDL of output_len
        // bytes; the data part lies inside it.
        unsafe { wdf::partial_mdl(full, layout.results_len, layout.data_len) }.ok_or(status::INSUFFICIENT_RESOURCES)?
    } else {
        null_mut()
    };
    let data_mdl = if read { partial } else { full };
    let free_partial = |p: PMDL| {
        if !p.is_null() {
            // SAFETY: allocated above, not handed to anyone.
            unsafe { wdk_sys::ntddk::IoFreeMdl(p) };
        }
    };

    // READ: where the packet results go (the head of the output buffer;
    // WDF maps the MDL to a system address that lives until completion)
    let results = if read {
        match wdf::output_bytes(request, output_len, output_len) {
            Ok(b) => b.as_mut_ptr(),
            Err(e) => {
                free_partial(partial);
                return Err(e);
            }
        }
    } else {
        null_mut()
    };

    // SAFETY: the slot's URB, reserved for this transfer (busy flag), sized
    // for s.shape.packets >= layout.packets; nothing else touches it until completion.
    // Hdr.UsbdDeviceHandle / UsbdFlags stay as the allocator set them.
    unsafe {
        let iso = &mut (*urb_ptr).__bindgen_anon_1.UrbIsochronousTransfer;
        iso.Hdr.Length = urb_size;
        iso.Hdr.Function = urb::FUNCTION_ISOCH_TRANSFER;
        iso.Hdr.Status = 0;
        iso.PipeHandle = s.usbd_pipe;
        iso.TransferFlags = urb::START_ISO_TRANSFER_ASAP | if read { urb::TRANSFER_DIRECTION_IN } else { 0 };
        iso.TransferBufferLength = layout.data_len;
        iso.TransferBuffer = null_mut();
        iso.TransferBufferMDL = data_mdl;
        iso.UrbLink = null_mut();
        iso.StartFrame = 0;
        iso.NumberOfPackets = layout.packets;
        iso.ErrorCount = 0;
        for i in 0..layout.packets {
            let p = &mut *packet(urb_ptr, i);
            p.Offset = layout.offset(i);
            p.Length = 0;
            p.Status = 0;
        }
    }

    let memory = s.slot[slot as usize].memory;
    // SAFETY: pipe live (its interface cannot change setting while the
    // in-flight count is raised); request ours; memory holds the URB.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfUsbTargetPipeFormatRequestForUrb, s.pipe, request, memory, null_mut())
    };
    if !status::succeeded(st) {
        free_partial(partial);
        return Err(status::not_sent(st, ctx.is_gone()));
    }
    // SAFETY: request ours, not sent yet.
    let rctx = unsafe { request_context(request) };
    *rctx = RequestContext {
        kind: if read { Kind::IsochIn } else { Kind::IsochOut },
        device: ctx.device,
        iface: s.iface as u32 + 1,
        urb: urb_ptr,
        stream: obj,
        slot,
        partial_mdl: partial,
        results,
        packets: layout.packets,
        packet_len: s.shape.packet_len,
        length: output_len,
        sent_at: 0,
        timeout_ms: 0,
    };
    transfer::set_completion(request, completed);
    // No WDF timeout: isochronous transfers end by completion, abort or
    // cancel. The pipe is live as above.
    transfer::send(ctx, request, wdf::pipe_target(s.pipe), 0).inspect_err(|_| free_partial(partial))
}

/// Completion of isochronous transfers (any IRQL up to DISPATCH_LEVEL)
unsafe extern "C" fn completed(
    request: WDFREQUEST,
    _target: WDFIOTARGET,
    _params: PWDF_REQUEST_COMPLETION_PARAMS,
    _context: WDFCONTEXT,
) {
    let returned_at = wdf::interrupt_time_precise();
    // SAFETY: WDF returns the request we sent; its context was filled.
    let rctx = unsafe { request_context(request) };
    // SAFETY: the device outlives its requests.
    let ctx = unsafe { DeviceContext::of(rctx.device) };
    // SAFETY: the transfer holds a reference on the stream object.
    let s = unsafe { stream(rctx.stream) };
    // SAFETY: request ours again.
    let nt = unsafe { call_unsafe_wdf_function_binding!(WdfRequestGetStatus, request) };
    // SAFETY: the slot's URB (its memory referenced by this transfer); the
    // USB stack is done with it.
    let (usbd, start_frame, error_count) = unsafe {
        let iso = &(*rctx.urb).__bindgen_anon_1.UrbIsochronousTransfer;
        (iso.Hdr.Status, iso.StartFrame, iso.ErrorCount)
    };
    let ran = status::succeeded(nt) && usbd >= 0;
    let mut st = transfer::finish_status(ctx, rctx, nt, usbd);

    let mut information = 0;
    // OUT: the stack's own count; IN: counted below with the results
    let (mut bytes, mut failed_packets) = (rctx.length, error_count);
    let read = rctx.kind == Kind::IsochIn;
    if read {
        (bytes, failed_packets) = (0, 0);
        let urb = rctx.urb;
        // SAFETY: the URB holds rctx.packets descriptors.
        let statuses = (0..rctx.packets).map(|i| unsafe { (*packet(urb, i)).Status });
        let end = read_end(st, usbd, statuses);
        st = end.status;
        if !rctx.results.is_null() {
            for i in 0..rctx.packets {
                // SAFETY: the URB holds rctx.packets descriptors.
                let d = unsafe { &*packet(rctx.urb, i) };
                let result = packet_result(i, rctx.packet_len, d.Length, d.Status, end.failed);
                // SAFETY: results points at the output buffer's system
                // address, which holds rctx.packets results first
                // (isoch_read_len, checked at submit).
                let out = unsafe {
                    core::slice::from_raw_parts_mut(rctx.results.add(i as usize * IsochPacket::SIZE), IsochPacket::SIZE)
                };
                result.encode_into(out);
                if result.status == 0 {
                    bytes += result.length as usize;
                } else {
                    failed_packets += 1;
                }
            }
        }
        if !rctx.partial_mdl.is_null() {
            // SAFETY: allocated at submit; the USB stack is done with it.
            unsafe { wdk_sys::ntddk::IoFreeMdl(rctx.partial_mdl) };
            rctx.partial_mdl = null_mut();
        }
    }
    if status::succeeded(st) {
        information = rctx.length;
    }
    // The frame it started in: only of a URB that ran, and 0 (as sent) when
    // the stack left it out
    let start = (ran && start_frame != 0).then_some(start_frame);
    if let Some(frames) = stats::frames(rctx.packets, &s.shape.pipe)
        && s.timeline.transfer(start, frames)
    {
        ctx.stats.isoch_gap();
    }
    ctx.stats.packets(read, st, failed_packets, rctx.packets);
    let kind = if read { stats::Kind::IsochIn } else { stats::Kind::IsochOut };
    ctx.stats.transfer(kind, st, bytes, wdf::interrupt_time_precise().saturating_sub(returned_at));
    release_slot(ctx, rctx.stream, s, rctx.slot);
    wdf::complete(request, st, information);
}
