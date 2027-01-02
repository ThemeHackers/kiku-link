//! IOCTL dispatch. Every request passes `admit` (adapter present, handle
//! of the current power generation, not cleaned up) and then its own
//! checks before the device is touched. Unknown codes fail with
//! INVALID_DEVICE_REQUEST.
//!
//! Default queue (parallel, any IRQL up to DISPATCH_LEVEL): the handshake,
//! cached facts and every transfer. Operations that wait (alternate
//! setting, abort, reset, streams, cycle port, claim / release) are
//! forwarded to the passive queue: sequential, PASSIVE_LEVEL, each run
//! holding the device's ops lock.

use core::sync::atomic::Ordering;

use driver_logic::request::{self, Queue};
use driver_proto::{
    ConfigRequest, DeviceInfo, InterfaceRequest, MAX_PIPES, PipeEntry, PipeRequest, Speed, VersionInfo, Wire, check,
    ioctl,
};
use wdk_sys::{ULONG, WDFDEVICE, WDFFILEOBJECT, WDFQUEUE, WDFREQUEST, call_unsafe_wdf_function_binding};

use crate::device::{self, DeviceContext};
use crate::file::FileContext;
use crate::status::{self, NtStatus};
use crate::{descriptors, isoch, transfer, wdf};

/// The driver file's version, from Cargo.toml (major, minor, patch, 0)
pub const DRIVER_VERSION: [u16; 4] = [
    request::version_part(env!("CARGO_PKG_VERSION_MAJOR")),
    request::version_part(env!("CARGO_PKG_VERSION_MINOR")),
    request::version_part(env!("CARGO_PKG_VERSION_PATCH")),
    0,
];

/// What a dispatched request ended as
enum Outcome {
    /// Complete now with this status and information
    Done(NtStatus, usize),
    /// Sent to the USB stack or forwarded: a completion routine or the
    /// other queue owns it
    Owned,
}

impl From<Result<usize, NtStatus>> for Outcome {
    fn from(r: Result<usize, NtStatus>) -> Outcome {
        match r {
            Ok(n) => Outcome::Done(status::SUCCESS, n),
            Err(e) => Outcome::Done(e, 0),
        }
    }
}

fn sent(r: Result<(), NtStatus>) -> Outcome {
    match r {
        Ok(()) => Outcome::Owned,
        Err(e) => Outcome::Done(e, 0),
    }
}

fn finish(request: WDFREQUEST, outcome: Outcome) {
    if let Outcome::Done(st, information) = outcome {
        wdf::complete(request, st, information);
    }
}

fn queue_device(queue: WDFQUEUE) -> WDFDEVICE {
    // SAFETY: WDF passes our live queue.
    unsafe { call_unsafe_wdf_function_binding!(WdfIoQueueGetDevice, queue) }
}

/// The request's handle, if it may use the device now
fn admit<'a>(ctx: &DeviceContext, request: WDFREQUEST) -> Result<(WDFFILEOBJECT, &'a FileContext), NtStatus> {
    if ctx.is_gone() {
        return Err(status::DEVICE_NOT_CONNECTED);
    }
    // SAFETY: request live.
    let file = unsafe { call_unsafe_wdf_function_binding!(WdfRequestGetFileObject, request) };
    if file.is_null() {
        return Err(status::INVALID_DEVICE_REQUEST);
    }
    // SAFETY: the request keeps its file object alive.
    let fctx = unsafe { FileContext::of(file) };
    if !ctx.power.admits(fctx.generation.load(Ordering::Acquire)) {
        return Err(status::DEVICE_NOT_CONNECTED);
    }
    if ctx.info().is_none() {
        return Err(status::DEVICE_NOT_CONNECTED);
    }
    Ok((file, fctx))
}

/// The default queue's EvtIoDeviceControl
pub unsafe extern "C" fn evt_default_ioctl(
    queue: WDFQUEUE,
    request: WDFREQUEST,
    output_len: usize,
    input_len: usize,
    code: ULONG,
) {
    // SAFETY: the queue's device is ours and outlives the request.
    let ctx = unsafe { DeviceContext::of(queue_device(queue)) };
    let outcome = match admit(ctx, request) {
        Err(e) => Outcome::Done(e, 0),
        Ok((_, fctx)) => default_dispatch(ctx, fctx, request, output_len, input_len, code),
    };
    finish(request, outcome);
}

fn default_dispatch(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    output_len: usize,
    input_len: usize,
    code: u32,
) -> Outcome {
    match code {
        ioctl::GET_VERSION => get_version(request, input_len, output_len).into(),
        ioctl::GET_DEVICE_INFO => get_device_info(ctx, request, input_len, output_len).into(),
        ioctl::GET_CONFIG_DESCRIPTOR => get_config_descriptor(ctx, request, input_len, output_len).into(),
        ioctl::GET_ALT_SETTING => get_alt_setting(ctx, fctx, request, input_len, output_len).into(),
        ioctl::GET_STATS => get_stats(ctx, request, input_len, output_len).into(),
        ioctl::QUERY_PIPES => query_pipes(ctx, fctx, request, input_len, output_len).into(),
        ioctl::CONTROL_IN => sent(transfer::control(ctx, request, input_len, output_len, true)),
        ioctl::CONTROL_OUT => sent(transfer::control(ctx, request, input_len, output_len, false)),
        ioctl::READ_PIPE => sent(transfer::pipe(ctx, fctx, request, input_len, output_len, true)),
        ioctl::WRITE_PIPE => sent(transfer::pipe(ctx, fctx, request, input_len, output_len, false)),
        ioctl::ISOCH_READ => sent(isoch::transfer(ctx, fctx, request, input_len, output_len, true)),
        ioctl::ISOCH_WRITE => sent(isoch::transfer(ctx, fctx, request, input_len, output_len, false)),
        _ if request::queue_of(code) == Some(Queue::Passive) => {
            // SAFETY: request ours; the passive queue belongs to the same
            // device. WDF keeps it cancelable while it waits there.
            let st =
                unsafe { call_unsafe_wdf_function_binding!(WdfRequestForwardToIoQueue, request, ctx.passive_queue) };
            if status::succeeded(st) { Outcome::Owned } else { Outcome::Done(st, 0) }
        }
        _ => Outcome::Done(status::INVALID_DEVICE_REQUEST, 0),
    }
}

/// The passive queue's EvtIoDeviceControl (PASSIVE_LEVEL, one at a time)
pub unsafe extern "C" fn evt_passive_ioctl(
    queue: WDFQUEUE,
    request: WDFREQUEST,
    output_len: usize,
    input_len: usize,
    code: ULONG,
) {
    // SAFETY: as in evt_default_ioctl.
    let ctx = unsafe { DeviceContext::of(queue_device(queue)) };
    let _ops = request::holds_ops(code).then(|| ctx.ops());
    // Checked again: time passed while the request waited
    let outcome = match admit(ctx, request) {
        Err(e) => Outcome::Done(e, 0),
        Ok((_, fctx)) => {
            let closed = {
                let mut g = ctx.lock();
                g.with_file(fctx).1.closed
            };
            if closed {
                Outcome::Done(status::CANCELLED, 0)
            } else {
                passive_dispatch(ctx, fctx, request, output_len, input_len, code)
            }
        }
    };
    finish(request, outcome);
}

fn passive_dispatch(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    output_len: usize,
    input_len: usize,
    code: u32,
) -> Outcome {
    match code {
        ioctl::CLAIM_INTERFACE => claim_interface(ctx, fctx, request, input_len).into(),
        ioctl::RELEASE_INTERFACE => release_interface(ctx, fctx, request, input_len).into(),
        ioctl::SET_ALT_SETTING => set_alt_setting(ctx, fctx, request, input_len).into(),
        ioctl::ABORT_PIPE => pipe_operation(ctx, fctx, request, input_len, PipeOp::Abort).into(),
        ioctl::RESET_PIPE => pipe_operation(ctx, fctx, request, input_len, PipeOp::Reset).into(),
        ioctl::ISOCH_REGISTER => isoch::register(ctx, fctx, request, input_len, output_len).into(),
        ioctl::ISOCH_UNREGISTER => Outcome::Done(isoch::unregister(ctx, fctx, request, input_len), 0),
        ioctl::CYCLE_PORT => cycle_port(ctx, input_len).into(),
        _ => Outcome::Done(status::INVALID_DEVICE_REQUEST, 0),
    }
}

// ---- Facts ----

fn get_version(request: WDFREQUEST, input_len: usize, output_len: usize) -> Result<usize, NtStatus> {
    request::no_input(input_len)?;
    wdf::write_output(request, output_len, &VersionInfo::current(DRIVER_VERSION))
}

fn get_stats(ctx: &DeviceContext, request: WDFREQUEST, input_len: usize, output_len: usize) -> Result<usize, NtStatus> {
    check::stats(input_len, output_len).map_err(status::invalid)?;
    wdf::write_output(request, output_len, &ctx.stats.answer())
}

fn get_device_info(
    ctx: &DeviceContext,
    request: WDFREQUEST,
    input_len: usize,
    output_len: usize,
) -> Result<usize, NtStatus> {
    request::no_input(input_len)?;
    let info = ctx.info().ok_or(status::DEVICE_NOT_CONNECTED)?;
    let answer = DeviceInfo {
        speed: info.speed,
        active_configuration: 0,
        // The configurations GET_CONFIG_DESCRIPTOR has (at most
        // MAX_CONFIGS), which can be fewer than the device descriptor's
        // bNumConfigurations
        num_configurations: info.config_count as u8,
        interfaces_left_out: ctx.lock().state().table.left_out,
        device_descriptor: info.device_descriptor,
        reserved2: [0; 2],
    };
    wdf::write_output(request, output_len, &answer)
}

fn get_config_descriptor(
    ctx: &DeviceContext,
    request: WDFREQUEST,
    input_len: usize,
    output_len: usize,
) -> Result<usize, NtStatus> {
    let req: ConfigRequest = wdf::read_input(request, input_len)?;
    request::config(&req)?;
    let room = check::config_buffer(output_len).map_err(status::invalid)?;
    let info = ctx.info().ok_or(status::DEVICE_NOT_CONNECTED)?;
    let config = info.config(req.index as usize).ok_or(status::INVALID_PARAMETER)?;
    let n = config.len().min(room);
    let out = wdf::output_bytes(request, output_len, n)?;
    out[..n].copy_from_slice(&config[..n]);
    Ok(n)
}

/// The table index of a claimed interface named by an InterfaceRequest
fn claimed_index(ctx: &DeviceContext, fctx: &FileContext, number: u8) -> Result<usize, NtStatus> {
    let mut g = ctx.lock();
    let (state, fstate) = g.with_file(fctx);
    state.table.claimed_index(fstate.claimed, number)
}

fn read_interface_request(request: WDFREQUEST, input_len: usize) -> Result<InterfaceRequest, NtStatus> {
    let req: InterfaceRequest = wdf::read_input(request, input_len)?;
    request::interface(&req)?;
    Ok(req)
}

fn get_alt_setting(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    input_len: usize,
    output_len: usize,
) -> Result<usize, NtStatus> {
    let req = read_interface_request(request, input_len)?;
    let index = claimed_index(ctx, fctx, req.interface)?;
    let alt = ctx.lock().state().table.interfaces[index].alt;
    wdf::write_output(request, output_len, &InterfaceRequest { interface: req.interface, alt, reserved: [0; 2] })
}

fn query_pipes(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    input_len: usize,
    output_len: usize,
) -> Result<usize, NtStatus> {
    let req = read_interface_request(request, input_len)?;
    claimed_index(ctx, fctx, req.interface)?;
    let info = ctx.info().ok_or(status::DEVICE_NOT_CONNECTED)?;
    let mut entries = [PipeEntry::default(); MAX_PIPES];
    let n =
        descriptors::pipes_of(info.active_config(), req.interface, req.alt, Speed::from_u8(info.speed), &mut entries)
            .ok_or(status::INVALID_PARAMETER)?;
    let len = n * PipeEntry::SIZE;
    let out = wdf::output_bytes(request, output_len, len)?;
    for (i, e) in entries[..n].iter().enumerate() {
        e.encode_into(&mut out[i * PipeEntry::SIZE..(i + 1) * PipeEntry::SIZE]);
    }
    Ok(len)
}

// ---- Interfaces ----

fn claim_interface(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    input_len: usize,
) -> Result<usize, NtStatus> {
    let req = read_interface_request(request, input_len)?;
    let mut g = ctx.lock();
    let (state, fstate) = g.with_file(fctx);
    let index = state.table.index_of(req.interface).ok_or(status::INVALID_PARAMETER)?;
    if fstate.claimed.add(index) { Ok(0) } else { Err(status::INVALID_PARAMETER) }
}

fn release_interface(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    input_len: usize,
) -> Result<usize, NtStatus> {
    let req = read_interface_request(request, input_len)?;
    let index = claimed_index(ctx, fctx, req.interface)?;
    isoch::end_file_streams(ctx, fctx, Some(index));
    let result = reset_interface(ctx, index);
    // Released either way: the app cannot do anything more with it
    let mut g = ctx.lock();
    g.with_file(fctx).1.claimed.remove(index);
    result.map(|()| 0)
}

/// Ends the transfers of interface table entry `index` and puts it back on
/// setting 0 (release and cleanup; PASSIVE_LEVEL, ops held, the caller's
/// streams on it ended). The first failure: setting 0 was refused, or a
/// pipe did not start again. The next claim's SET_ALT_SETTING tries both
/// anew.
pub fn reset_interface(ctx: &DeviceContext, index: usize) -> Result<(), NtStatus> {
    device::quiesce_interface(ctx, index);
    let (handle, alt) = {
        let mut g = ctx.lock();
        let iface = &g.state().table.interfaces[index];
        (iface.handle, iface.alt)
    };
    let selected = if alt != 0 && !ctx.is_gone() { select_and_store(ctx, index, handle, 0) } else { Ok(()) };
    // Also after a refused setting: the pipes there are must run again
    let started = resume(ctx, index);
    selected.and(started)
}

/// Restarts the interface's pipes, with the contract's status for a pipe
/// that did not start
fn resume(ctx: &DeviceContext, index: usize) -> Result<(), NtStatus> {
    let st = device::resume_interface(ctx, index);
    if status::succeeded(st) { Ok(()) } else { Err(status::sync_call(st, ctx.is_gone())) }
}

/// Selects setting `alt` and puts the interface's new pipes into table
/// entry `index`, still marked changing (PASSIVE_LEVEL, ops held, the
/// interface quiesced). On failure the entry is read again from what WDF
/// holds now: Microsoft's docs do not say whether a failed
/// WdfUsbInterfaceSelectSetting keeps the old pipe objects, so the cached
/// handles are never trusted after one.
fn select_and_store(
    ctx: &DeviceContext,
    index: usize,
    handle: wdk_sys::WDFUSBINTERFACE,
    alt: u8,
) -> Result<(), NtStatus> {
    let (result, fresh) = match device::select_setting(ctx, handle, alt) {
        Ok(fresh) => (Ok(()), Some(fresh)),
        Err(e) => (Err(e), ctx.info().map(|info| device::read_interface(handle, info))),
    };
    if let Some(mut fresh) = fresh {
        fresh.changing = true;
        ctx.lock().state().table.interfaces[index] = fresh;
    }
    result
}

fn set_alt_setting(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    input_len: usize,
) -> Result<usize, NtStatus> {
    let req = read_interface_request(request, input_len)?;
    let index = claimed_index(ctx, fctx, req.interface)?;
    let info = ctx.info().ok_or(status::DEVICE_NOT_CONNECTED)?;
    if !descriptors::has_setting(info.active_config(), req.interface, req.alt) {
        return Err(status::INVALID_PARAMETER);
    }
    // The interface's streams end and its transfers are cancelled, as
    // WinUSB does on a setting change
    isoch::end_file_streams(ctx, fctx, Some(index));
    device::quiesce_interface(ctx, index);
    let handle = ctx.lock().state().table.interfaces[index].handle;
    let selected = select_and_store(ctx, index, handle, req.alt);
    let started = resume(ctx, index);
    // A pipe that does not start fails the request, but the new setting
    // stays, as the table and GET_ALT_SETTING say: the old pipe objects are
    // gone, and going back would need the same start again. Repeating the
    // request purges, selects and starts anew.
    selected.and(started).map(|()| 0)
}

// ---- Pipes ----

#[derive(Clone, Copy)]
enum PipeOp {
    Abort,
    Reset,
}

/// ABORT_PIPE / RESET_PIPE on any pipe of a claimed interface's current
/// setting (isochronous included)
fn pipe_operation(
    ctx: &DeviceContext,
    fctx: &FileContext,
    request: WDFREQUEST,
    input_len: usize,
    op: PipeOp,
) -> Result<usize, NtStatus> {
    let req: PipeRequest = wdf::read_input(request, input_len)?;
    request::pipe_operation(&req)?;
    // Reserved like a transfer, so the lookup rules are the same; ops is
    // held, so the pipe cannot be replaced meanwhile anyway
    let (index, pipe) = transfer::reserve_pipe(&mut ctx.lock(), ctx, fctx, |t, claims| t.any_pipe(claims, req.pipe))?;
    let mut options = wdf::send_options(wdf::SYNC_TIMEOUT_MS);
    // SAFETY: PASSIVE_LEVEL; pipe live (ops held, in-flight count raised);
    // options valid; no request object (WDF makes one).
    let st = unsafe {
        match op {
            PipeOp::Abort => call_unsafe_wdf_function_binding!(
                WdfUsbTargetPipeAbortSynchronously,
                pipe.handle,
                core::ptr::null_mut(),
                &mut options
            ),
            PipeOp::Reset => call_unsafe_wdf_function_binding!(
                WdfUsbTargetPipeResetSynchronously,
                pipe.handle,
                core::ptr::null_mut(),
                &mut options
            ),
        }
    };
    ctx.transfer_done(index);
    if status::succeeded(st) { Ok(0) } else { Err(status::sync_call(st, ctx.is_gone())) }
}

// ---- Cycle port ----

fn cycle_port(ctx: &DeviceContext, input_len: usize) -> Result<usize, NtStatus> {
    request::no_input(input_len)?;
    // SAFETY: PASSIVE_LEVEL; usb live. The adapter re-enumerates: the
    // device is removed (surprise removal) and comes back as a new one.
    let st = unsafe { call_unsafe_wdf_function_binding!(WdfUsbTargetDeviceCyclePortSynchronously, ctx.usb) };
    if status::succeeded(st) { Ok(0) } else { Err(status::sync_call(st, ctx.is_gone())) }
}
