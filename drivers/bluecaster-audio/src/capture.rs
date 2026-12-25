//! A recording stream: the buffer Windows reads, filled with what plays on
//! the other end of the cable.
//!
//! The stream's clock always runs: while nothing plays, Windows gets
//! silence at the normal pace. packet-clock's `Recorder` decides which audio
//! goes where; this file connects it to ACX.

use core::cell::UnsafeCell;
use core::ptr::null_mut;

use audio_driver_proto::Format;
use packet_clock::PacketClock;
use packet_clock::cable::Recorder;
use wdk_sys::{
    BOOLEAN, NTSTATUS, STATUS_DEVICE_NOT_READY, STATUS_INVALID_DEVICE_STATE, STATUS_INVALID_PARAMETER,
    STATUS_NOT_SUPPORTED, STATUS_SUCCESS, ULONG, WDFDEVICE, WDFSPINLOCK, WDFTIMER, call_unsafe_wdf_function_binding,
};

use crate::acx::{
    ACX_RT_STREAM_CALLBACKS, ACX_STREAM_CALLBACKS, ACXCIRCUIT, ACXDATAFORMAT, ACXSTREAM, PACX_RTPACKET,
    PACXSTREAM_INIT, acx_call,
};
use crate::cable::Cable;
use crate::device;
use crate::packets::{self, MAX_PACKET_BYTES, WAITING_EVERY, now};
use crate::wdf::{self, attributes_with, context, locked, status};

struct CaptureContext {
    /// Guards `state`
    lock: WDFSPINLOCK,
    /// One-shot, set to the end of the packet being filled, or earlier
    timer: WDFTIMER,
    /// Part of the device's context, which outlives the device's streams
    cable: *const Cable,
    /// Performance counter ticks per second
    frequency: u64,
    format: Format,
    state: UnsafeCell<State>,
}
context!(CaptureContext, CAPTURE_CONTEXT_INFO, capture_context);

/// Both are there from the allocation of the buffer until it is freed
struct State {
    recorder: Option<Recorder>,
    /// The packets' addresses; the second is null for a client that brings
    /// its own timer
    packets: [*mut u8; 2],
}

impl CaptureContext {
    /// Runs `f` on the state, under the lock.
    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        // SAFETY: the lock lives as long as the stream, every caller runs at
        // IRQL <= DISPATCH_LEVEL, and no `f` takes the lock again (the
        // cable's lock comes second). The reference to the state exists only
        // under the lock.
        unsafe { locked(self.lock, || f(&mut *self.state.get())) }
    }

    fn cable(&self) -> &Cable {
        // SAFETY: the device's context outlives its streams.
        unsafe { &*self.cable }
    }

    /// Fills the packets up to `now`. Called under the lock.
    fn fill(&self, state: &mut State, now: u64) {
        let packets = state.packets;
        let Some(recorder) = &mut state.recorder else { return };
        self.cable().fill(recorder, now, |slot, offset, audio| {
            let packet = packets[slot];
            if !packet.is_null() {
                // SAFETY: the recorder was made for packets of this size and
                // number, and the stream's lock keeps evt_free_packets from
                // freeing them.
                unsafe { packet.add(offset).copy_from_nonoverlapping(audio.as_ptr(), audio.len()) };
            }
        });
    }

    /// Sets the timer to the end of the packet, or to the next time to
    /// collect audio; nothing while the stream is paused. Called under the
    /// lock, so that a pause either comes first or stops this timer.
    fn arm(&self, state: &State, now: u64) {
        let next = |r: &Recorder| Some(r.clock().until_packet_end(now)?.min(r.clock().look_every()));
        let Some(wait) = state.recorder.as_ref().and_then(next) else { return };
        let wait = if self.cable().waits() { WAITING_EVERY } else { wait };
        // SAFETY: the timer lives as long as the stream; at DISPATCH_LEVEL.
        unsafe { packets::set_timer(self.timer, wait) };
    }
}

/// Creates a stream; ACX owns it from here on.
///
/// # Safety
/// Called from EvtAcxCircuitCreateStream with its arguments.
pub unsafe fn create(
    device: WDFDEVICE,
    circuit: ACXCIRCUIT,
    mut init: PACXSTREAM_INIT,
    format: ACXDATAFORMAT,
) -> Result<(), NTSTATUS> {
    // SAFETY: the format is live; the device's context is filled in.
    let (format, cable) = unsafe { (packets::format_of(format), device::cable(device)) };
    // The driver does not resample. An error tells the app at once; a
    // recording that runs already gets silence instead.
    if !cable.fits(format.sample_rate) {
        return Err(STATUS_NOT_SUPPORTED);
    }
    let mut callbacks = ACX_STREAM_CALLBACKS {
        EvtAcxStreamPrepareHardware: Some(evt_prepare_hardware),
        EvtAcxStreamReleaseHardware: Some(evt_release_hardware),
        EvtAcxStreamRun: Some(evt_run),
        EvtAcxStreamPause: Some(evt_pause),
        ..ACX_STREAM_CALLBACKS::init()
    };
    let mut rt_callbacks = ACX_RT_STREAM_CALLBACKS {
        EvtAcxStreamGetHwLatency: Some(evt_get_hw_latency),
        EvtAcxStreamAllocateRtPackets: Some(evt_allocate_packets),
        EvtAcxStreamFreeRtPackets: Some(evt_free_packets),
        EvtAcxStreamGetCapturePacket: Some(evt_get_capture_packet),
        EvtAcxStreamGetCurrentPacket: Some(evt_get_current_packet),
        EvtAcxStreamGetPresentationPosition: Some(evt_get_presentation_position),
        ..ACX_RT_STREAM_CALLBACKS::init()
    };
    let mut attributes = attributes_with(&CAPTURE_CONTEXT_INFO);
    let mut stream: ACXSTREAM = null_mut();
    // SAFETY: init is valid until AcxRtStreamCreate takes it over; ACX
    // copies the callbacks.
    unsafe {
        wdf::check(acx_call!(AcxStreamInitAssignAcxStreamCallbacks(init, &mut callbacks)))?;
        wdf::check(acx_call!(AcxStreamInitAssignAcxRtStreamCallbacks(init, &mut rt_callbacks)))?;
        // Event-driven clients: they wait for AcxRtStreamNotifyPacketComplete
        acx_call!(AcxStreamInitSetAcxRtStreamSupportsNotifications(init));
        wdf::check(acx_call!(AcxRtStreamCreate(device, circuit, &mut attributes, &mut init, &mut stream)))?;
    }
    // SAFETY: the stream exists.
    let context = unsafe {
        CaptureContext {
            lock: packets::create_lock(stream)?,
            timer: packets::create_timer(stream, evt_timer)?,
            cable,
            frequency: packets::frequency(),
            format,
            state: UnsafeCell::new(State { recorder: None, packets: [null_mut(); 2] }),
        }
    };
    // SAFETY: the stream has a CaptureContext of this type, which nothing
    // reads before this function returns to ACX.
    unsafe { capture_context(stream.cast()).write(context) };
    Ok(())
}

/// The context of the stream a callback is for.
///
/// # Safety
/// `stream` is the live stream ACX or the timer passed to a callback.
unsafe fn of<'a>(stream: ACXSTREAM) -> &'a CaptureContext {
    // SAFETY: create() wrote the context before ACX got the stream, and it
    // lives until the last callback has returned.
    unsafe { &*capture_context(stream.cast()) }
}

// ---- States: stop -> (prepare) -> pause <-> run, and back ----

unsafe extern "C" fn evt_prepare_hardware(_stream: ACXSTREAM) -> NTSTATUS {
    // The recorder was set up with the buffer, which ACX allocates before this
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_release_hardware(stream: ACXSTREAM) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    unsafe { of(stream) }.with(|state| {
        if let Some(recorder) = &mut state.recorder {
            recorder.reset();
        }
    });
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_run(stream: ACXSTREAM) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    stream.with(|state| {
        let Some(recorder) = &mut state.recorder else { return STATUS_INVALID_DEVICE_STATE };
        let now = stream.cable().time();
        stream.cable().start_recorder(recorder, now);
        stream.arm(state, now);
        STATUS_SUCCESS
    })
}

unsafe extern "C" fn evt_pause(stream: ACXSTREAM) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    stream.with(|state| {
        let now = stream.cable().time();
        stream.fill(state, now);
        if let Some(recorder) = &mut state.recorder {
            stream.cable().stop_recorder(recorder, now);
        }
    });
    // The clock is paused, so evt_timer does not set the timer again.
    // SAFETY: at PASSIVE_LEVEL and without the lock.
    unsafe { packets::stop_timer(stream.timer) };
    STATUS_SUCCESS
}

/// A packet is full, or it is time to collect audio. The timer is set again
/// only at the end, for the same reason as for a playing stream.
unsafe extern "C" fn evt_timer(timer: WDFTIMER) {
    // SAFETY: create_timer() made the stream the timer's parent.
    let handle: ACXSTREAM = unsafe { call_unsafe_wdf_function_binding!(WdfTimerGetParentObject, timer) }.cast();
    // SAFETY: the timer is deleted before its parent.
    let stream = unsafe { of(handle) };
    let ended = stream.with(|state| {
        let now = stream.cable().time();
        stream.fill(state, now);
        stream.cable().complete(state.recorder.as_mut()?, now)
    });
    if let Some((packet, time)) = ended {
        // SAFETY: the stream is live; allowed at DISPATCH_LEVEL. A failure
        // means the stream is being torn down.
        let _ = unsafe { acx_call!(AcxRtStreamNotifyPacketComplete(handle, packet, time)) };
    }
    stream.with(|state| stream.arm(state, stream.cable().time()));
}

// ---- Position ----

unsafe extern "C" fn evt_get_hw_latency(_stream: ACXSTREAM, fifo_size: *mut ULONG, delay: *mut ULONG) -> NTSTATUS {
    // SAFETY: ACX passes valid pointers. Nothing lies before the buffer.
    unsafe {
        fifo_size.write(0);
        delay.write(0);
    }
    STATUS_SUCCESS
}

/// Windows asks which packet it can read
unsafe extern "C" fn evt_get_capture_packet(
    stream: ACXSTREAM,
    packet: *mut ULONG,
    start: *mut u64,
    more: *mut BOOLEAN,
) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    let last = stream.with(|state| {
        let (number, time) = state.recorder.as_ref()?.last_packet(stream.cable().time())?;
        Some((number, stream.cable().counter(time)))
    });
    let Some((number, time)) = last else { return STATUS_DEVICE_NOT_READY };
    // SAFETY: ACX passes valid pointers. Packet numbers wrap at 32 bits.
    unsafe {
        packet.write(number as ULONG);
        start.write(time);
        more.write(0);
    }
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_get_current_packet(stream: ACXSTREAM, packet: *mut ULONG) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    let time = stream.cable().time();
    let current = stream.with(|state| state.recorder.as_ref().map_or(0, |r| r.clock().packet(time)));
    // SAFETY: ACX passes a valid pointer. Packet numbers wrap at 32 bits.
    unsafe { packet.write(current as ULONG) };
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_get_presentation_position(stream: ACXSTREAM, blocks: *mut u64, qpc: *mut u64) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    let (position, time) = stream.with(|state| {
        let time = stream.cable().time();
        // A client without events reads the buffer up to this position
        stream.fill(state, time);
        (state.recorder.as_ref().map_or(0, |r| r.clock().frames(time)), now())
    });
    // SAFETY: ACX passes valid pointers.
    unsafe {
        blocks.write(position);
        qpc.write(time);
    }
    STATUS_SUCCESS
}

// ---- The buffer Windows shares with the driver ----

unsafe extern "C" fn evt_allocate_packets(
    stream: ACXSTREAM,
    count: ULONG,
    bytes: ULONG,
    packets: *mut PACX_RTPACKET,
) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    if bytes > MAX_PACKET_BYTES {
        return STATUS_INVALID_PARAMETER;
    }
    let recorder = PacketClock::new(stream.frequency, stream.format.sample_rate, stream.format.block() as u32, bytes)
        .and_then(|clock| Recorder::new(clock, stream.format, count));
    let Some(recorder) = recorder else { return STATUS_INVALID_PARAMETER };
    // SAFETY: called at PASSIVE_LEVEL.
    status(unsafe { packets::allocate(count, bytes) }.map(|array| {
        // SAFETY: allocated above with this count.
        let addresses = unsafe { packets::addresses(array, count) };
        stream.with(|state| *state = State { recorder: Some(recorder), packets: addresses });
        // SAFETY: ACX passes a valid pointer. It hands the array back to
        // evt_free_packets.
        unsafe { packets.write(array) };
    }))
}

unsafe extern "C" fn evt_free_packets(stream: ACXSTREAM, packets: PACX_RTPACKET, count: ULONG) {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    stream.with(|state| {
        // ACX pauses a stream first; if not, the cable must still not count
        // this recorder for ever
        if let Some(recorder) = &mut state.recorder {
            stream.cable().stop_recorder(recorder, stream.cable().time());
        }
        *state = State { recorder: None, packets: [null_mut(); 2] };
    });
    // SAFETY: the array comes from allocate(), with the same count.
    unsafe { packets::free(packets, count) };
}
