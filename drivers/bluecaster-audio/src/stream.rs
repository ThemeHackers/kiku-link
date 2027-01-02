//! A render stream: the buffer Windows writes, the state callbacks, and the
//! timer that plays the role of the hardware interrupt.
//!
//! The stream hands every packet to the app as soon as Windows has written
//! it ([`evt_set_render_packet`]); no real speaker has to play it first.
//! Timer-driven streams have one packet and do not announce what they write.
//! There the stream reads a little ahead of the playing position, as a sound
//! card would ([`StreamContext::follow`]).
//!
//! The recording end of the cable gets the audio at another time: when it
//! plays, as from a real cable ([`crate::cable`]).

use core::cell::UnsafeCell;
use core::ptr::null_mut;

use audio_driver_proto::{FLAG_END, FLAG_PROTECTED, Format, PacketHeader, check};
use packet_clock::cable::{Buffer, Player};
use packet_clock::rights::Protection;
use packet_clock::{PacketClock, PacketWrite, check_write};
use wdk_sys::{
    NTSTATUS, STATUS_DATA_LATE_ERROR, STATUS_DATA_OVERRUN, STATUS_INVALID_DEVICE_STATE, STATUS_INVALID_PARAMETER,
    STATUS_SUCCESS, ULONG, WDFDEVICE, WDFSPINLOCK, WDFTIMER, call_unsafe_wdf_function_binding,
};

use crate::acx::{
    ACX_RT_STREAM_CALLBACKS, ACX_STREAM_CALLBACKS, ACXCIRCUIT, ACXDATAFORMAT, ACXSTREAM, PACX_RTPACKET, PACXDRMRIGHTS,
    PACXSTREAM_INIT, acx_call,
};
use crate::cable::Cable;
use crate::device;
use crate::packets::{self, MAX_PACKET_BYTES, now};
use crate::reader::{Read, Reader};
use crate::wdf::{self, attributes_with, context, locked, status};

/// How far ahead of the playing position a timer-driven stream is read, in
/// ms: enough for a late timer
const LEAD: u64 = 15;
/// KSSTREAM_HEADER_OPTIONSF_ENDOFSTREAM (ks.h)
const FLAG_END_OF_STREAM: ULONG = 0x200;

struct StreamContext {
    /// Guards `state`
    lock: WDFSPINLOCK,
    /// One-shot, set to the end of the packet being played
    timer: WDFTIMER,
    /// The app's reads; part of the device's context, which outlives the
    /// device's streams
    reader: *const Reader,
    /// Leads to the recording end; also part of the device's context
    cable: *const Cable,
    /// Identifies the stream to the app
    number: u32,
    /// Performance counter ticks per second
    frequency: u64,
    format: Format,
    state: UnsafeCell<State>,
}
context!(StreamContext, STREAM_CONTEXT_INFO, stream_context);

struct State {
    /// None while the stream has no buffer
    clock: Option<PacketClock>,
    packet_bytes: u32,
    /// The packets' addresses; the second is null for a timer-driven stream.
    /// Null while the stream has no buffer.
    packets: [*mut u8; 2],
    /// Packets reported complete
    completed: u64,
    /// Windows announced the last packet
    ended: bool,
    /// Where the audio the app was not offered yet starts, in bytes
    sent: u64,
    /// The app gets silence in place of copy-protected audio
    protection: Protection,
    /// Up to where the cable has the audio, in bytes; known while paused
    copied: u64,
}

impl State {
    /// Without a buffer
    const fn idle(protection: Protection) -> Self {
        Self {
            clock: None,
            packet_bytes: 0,
            packets: [null_mut(); 2],
            completed: 0,
            ended: false,
            sent: 0,
            protection,
            copied: 0,
        }
    }

    /// Up to where the audio is known to be written or played
    fn reached(&self, now: u64) -> u64 {
        self.sent.max(self.clock.map_or(0, |clock| clock.position(now)))
    }

    fn timer_driven(&self) -> bool {
        self.packets[1].is_null()
    }
}

impl StreamContext {
    /// Runs `f` on the state, under the lock.
    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        // SAFETY: the lock lives as long as the stream, every caller runs at
        // IRQL <= DISPATCH_LEVEL, and no `f` takes the lock again. The
        // reference to the state exists only under the lock.
        unsafe { locked(self.lock, || f(&mut *self.state.get())) }
    }

    /// Sets the timer to the end of the packet being played, or to the next
    /// look; nothing while the stream is paused. Called under the lock, so
    /// that a pause either comes first or stops this timer.
    fn arm(&self, state: &State, now: u64) {
        let next = |clock: PacketClock| Some(clock.until_packet_end(now)?.min(clock.look_every()));
        let Some(wait) = state.clock.and_then(next) else { return };
        // SAFETY: the timer lives as long as the stream; at DISPATCH_LEVEL.
        unsafe { packets::set_timer(self.timer, self.cable().wait_for(wait)) };
    }

    fn cable(&self) -> &Cable {
        // SAFETY: the device's context outlives its streams.
        unsafe { &*self.cable }
    }

    /// Connects the stream, which runs from `now` on, to the recording end.
    /// Called under the lock.
    fn play_to_cable(&self, state: &State, clock: PacketClock, now: u64) {
        let packet = u64::from(state.packet_bytes);
        let buffer = if state.timer_driven() {
            let rate = u64::from(self.format.sample_rate) * self.format.block() as u64;
            // As in follow()
            Buffer::Looped { lead: (LEAD * self.frequency / 1000).min(packet / 2 * self.frequency / rate) }
        } else {
            Buffer::Announced
        };
        let player = Player::new(self.number, clock, self.format, buffer, state.protection, state.copied, now);
        self.cable().start(player, state.packets.map(|p| p.cast_const()));
        // The first packet is written before the stream starts
        self.cable().announce(self.number, state.sent.max(packet), state.ended, state.protection);
    }
}

impl StreamContext {
    /// Offers the app the stream's bytes from `from` to `to`, which Windows
    /// has written. What finds no pending read is dropped.
    fn offer(&self, mut from: u64, to: u64) {
        let written = now();
        // SAFETY: the device's context outlives its streams.
        let reader = unsafe { &*self.reader };
        while from < to {
            let Some(read) = reader.take() else {
                return reader.drop_frames((to - from) / self.format.block() as u64);
            };
            // One read's worth per turn, so that the lock is held briefly
            let header = self.with(|state| {
                let bytes = self.copy(state, &read, from, to - from);
                self.header(state, from, written, bytes)
            });
            let bytes = header.bytes;
            read.finish(&header);
            if bytes == 0 {
                // The buffer is gone: the stream is closing
                return;
            }
            from += u64::from(bytes);
        }
    }

    /// Copies up to `left` bytes from stream position `from` into a read and
    /// returns how many. The app of the other side can write the source at
    /// any time; the driver only passes the bytes on.
    fn copy(&self, state: &State, read: &Read, from: u64, left: u64) -> u32 {
        if state.packets[0].is_null() {
            return 0;
        }
        let packet_bytes = u64::from(state.packet_bytes);
        let offset = from % packet_bytes;
        let source = if state.timer_driven() { 0 } else { (from / packet_bytes % 2) as usize };
        let (silent, left) = state.protection.part(from, left.min(packet_bytes - offset));
        let bytes = check::portion(read.length, left as usize, self.format.block());
        // SAFETY: the packet holds `packet_bytes` bytes, offset + bytes is at
        // most that, and the lock keeps evt_free_packets from freeing it. The
        // read has room for `bytes` bytes behind its header.
        unsafe {
            if silent {
                read.audio().write_bytes(0, bytes);
            } else {
                read.audio().copy_from_nonoverlapping(state.packets[source].add(offset as usize), bytes);
            }
        }
        bytes as u32
    }

    /// The header of `bytes` bytes from `from` on, which copy() has copied
    fn header(&self, state: &State, from: u64, written: u64, bytes: u32) -> PacketHeader {
        PacketHeader {
            position: from / self.format.block() as u64,
            written,
            stream: self.number,
            flags: if state.protection.part(from, u64::from(bytes)).0 { FLAG_PROTECTED } else { 0 },
            format: self.format,
            bytes,
            levels: self.cable().levels(),
        }
    }

    /// Offers what Windows has written without telling: a timer-driven
    /// stream's audio up to [`LEAD`] ahead of the playing position, as Windows
    /// may write over everything behind it, and the first packet of the
    /// others, which is written before the stream starts.
    fn follow(&self, now: u64) {
        let part = self.with(|state| {
            let clock = state.clock?;
            let packet = u64::from(state.packet_bytes);
            let (from, to) = if state.timer_driven() {
                let played = clock.position(now);
                let block = self.format.block() as u64;
                let lead = clock.position(now + LEAD * self.frequency / 1000) - played;
                let half = packet / 2 / block * block;
                // A late timer may still find the audio behind the position;
                // after a longer stall it is lost
                (state.sent.max(played.saturating_sub(half)), played + lead.min(half))
            } else if state.sent == 0 {
                (0, packet)
            } else {
                return None;
            };
            state.sent = state.sent.max(to);
            Some((from, to))
        });
        if let Some((from, to)) = part {
            self.offer(from, to);
        }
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
    let mut callbacks = ACX_STREAM_CALLBACKS {
        EvtAcxStreamPrepareHardware: Some(evt_prepare_hardware),
        EvtAcxStreamReleaseHardware: Some(evt_release_hardware),
        EvtAcxStreamRun: Some(evt_run),
        EvtAcxStreamPause: Some(evt_pause),
        EvtAcxStreamAssignDrmContentId: Some(evt_assign_drm_content),
        ..ACX_STREAM_CALLBACKS::init()
    };
    let mut rt_callbacks = ACX_RT_STREAM_CALLBACKS {
        EvtAcxStreamGetHwLatency: Some(evt_get_hw_latency),
        EvtAcxStreamAllocateRtPackets: Some(evt_allocate_packets),
        EvtAcxStreamFreeRtPackets: Some(evt_free_packets),
        EvtAcxStreamSetRenderPacket: Some(evt_set_render_packet),
        EvtAcxStreamGetCurrentPacket: Some(evt_get_current_packet),
        EvtAcxStreamGetPresentationPosition: Some(evt_get_presentation_position),
        ..ACX_RT_STREAM_CALLBACKS::init()
    };
    let mut attributes = attributes_with(&STREAM_CONTEXT_INFO);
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

    // SAFETY: the format object is live during this call. The device is live,
    // and add_device has filled in its context.
    let (format, reader, cable) =
        unsafe { (packets::format_of(format), device::reader(device), device::cable(device)) };
    // SAFETY: the stream exists.
    let context = unsafe {
        StreamContext {
            lock: packets::create_lock(stream)?,
            timer: packets::create_timer(stream, evt_timer)?,
            reader,
            cable,
            number: reader.next_stream(),
            frequency: packets::frequency(),
            format,
            state: UnsafeCell::new(State::idle(Protection::default())),
        }
    };
    // SAFETY: the stream has a StreamContext of this type, which nothing
    // reads before this function returns to ACX.
    unsafe { stream_context(stream.cast()).write(context) };
    Ok(())
}

/// The context of the stream a callback is for.
///
/// # Safety
/// `stream` is the live stream ACX or the timer passed to a callback.
unsafe fn of<'a>(stream: ACXSTREAM) -> &'a StreamContext {
    // SAFETY: create() wrote the context before ACX got the stream, and it
    // lives until the last callback has returned.
    unsafe { &*stream_context(stream.cast()) }
}

// ---- States: stop -> (prepare) -> pause <-> run, and back ----

unsafe extern "C" fn evt_prepare_hardware(_stream: ACXSTREAM) -> NTSTATUS {
    // The clock was set up with the buffer, which ACX allocates before this
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_release_hardware(stream: ACXSTREAM) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    stream.with(|state| {
        let reached = state.reached(stream.cable().time());
        state.protection.reset(reached, state.packet_bytes);
        if let Some(clock) = &mut state.clock {
            clock.reset();
        }
        state.completed = 0;
        state.ended = false;
        state.sent = 0;
        state.copied = 0;
    });
    // SAFETY: as in offer().
    if let Some(read) = unsafe { &*stream.reader }.take() {
        let header = stream.with(|state| stream.header(state, 0, now(), 0));
        read.finish(&PacketHeader { flags: header.flags | FLAG_END, ..header });
    }
    STATUS_SUCCESS
}

/// Windows says what the driver may do with the audio. Both ways out of a
/// cable lead to other programs, so protected audio stays here. Nothing is
/// forwarded, so the content ID is not needed.
unsafe extern "C" fn evt_assign_drm_content(stream: ACXSTREAM, _content: ULONG, rights: PACXDRMRIGHTS) -> NTSTATUS {
    // SAFETY: ACX passes the live stream and valid rights.
    let (stream, rights) = unsafe { (of(stream), rights.read()) };
    stream.with(|state| {
        let reached = state.reached(stream.cable().time());
        let (copy_protect, no_digital_output) = (rights.CopyProtect != 0, rights.DigitalOutputDisable != 0);
        let block = stream.format.block() as u32;
        state.protection.set(copy_protect, no_digital_output, reached, state.packet_bytes, block);
        stream.cable().announce(stream.number, state.sent, state.ended, state.protection);
    });
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_run(stream: ACXSTREAM) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    let started = stream.with(|state| {
        let Some(clock) = &mut state.clock else { return Err(STATUS_INVALID_DEVICE_STATE) };
        // Under the lock, where nothing interrupts this thread: a stream that
        // starts in the past could set the cable's time back
        let now = stream.cable().time();
        clock.run(now);
        let clock = *clock;
        stream.play_to_cable(state, clock, now);
        stream.arm(state, now);
        Ok(now)
    });
    // The same instant, so that no frame is played in between
    status(started.map(|now| stream.follow(now)))
}

unsafe extern "C" fn evt_pause(stream: ACXSTREAM) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    stream.with(|state| {
        let now = stream.cable().time();
        if let Some(copied) = stream.cable().stop(stream.number, now) {
            state.copied = copied;
        }
        if let Some(clock) = &mut state.clock {
            clock.pause(now);
        }
    });
    // The clock is paused, so evt_timer does not set the timer again.
    // SAFETY: at PASSIVE_LEVEL and without the lock.
    unsafe { packets::stop_timer(stream.timer) };
    STATUS_SUCCESS
}

/// A packet has ended, or it is time to look. The timer is set again only at
/// the end: if this processor stalls for a whole packet, a timer set earlier would run this
/// function on another one meanwhile, and ACX would get the packets out of
/// order.
unsafe extern "C" fn evt_timer(timer: WDFTIMER) {
    // SAFETY: create_timer() made the stream the timer's parent.
    let handle: ACXSTREAM = unsafe { call_unsafe_wdf_function_binding!(WdfTimerGetParentObject, timer) }.cast();
    // SAFETY: the timer is deleted before its parent.
    let stream = unsafe { of(handle) };
    stream.follow(stream.cable().time());
    let ended = stream.with(|state| {
        let clock = state.clock?;
        let now = stream.cable().time();
        // Before Windows hears that the packet is free to write
        stream.cable().advance(now);
        let playing = clock.packet(now);
        if !clock.running() || playing <= state.completed {
            return None;
        }
        // After a stall this skips to the newest packet, as a device whose
        // interrupts were held up would
        state.completed = playing;
        Some((playing - 1, stream.cable().counter(clock.packet_start(playing).unwrap_or(now))))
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
    // SAFETY: ACX passes valid pointers. Nothing lies behind the buffer yet.
    unsafe {
        fifo_size.write(0);
        delay.write(0);
    }
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_get_current_packet(stream: ACXSTREAM, packet: *mut ULONG) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    let current = stream.with(|state| state.clock.map_or(0, |clock| clock.packet(stream.cable().time())));
    // SAFETY: ACX passes a valid pointer. Packet numbers wrap at 32 bits.
    unsafe { packet.write(current as ULONG) };
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_get_presentation_position(stream: ACXSTREAM, blocks: *mut u64, qpc: *mut u64) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    let (position, time) = stream.with(|state| {
        let time = stream.cable().time();
        (state.clock.map_or(0, |clock| clock.frames(time)), now())
    });
    // SAFETY: ACX passes valid pointers.
    unsafe {
        blocks.write(position);
        qpc.write(time);
    }
    STATUS_SUCCESS
}

/// Windows wrote a packet
unsafe extern "C" fn evt_set_render_packet(
    stream: ACXSTREAM,
    packet: ULONG,
    flags: ULONG,
    end_length: ULONG,
) -> NTSTATUS {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    let accepted = stream.with(|state| {
        let Some(clock) = state.clock else { return Err(STATUS_INVALID_DEVICE_STATE) };
        if state.ended {
            return Err(STATUS_INVALID_DEVICE_STATE);
        }
        let last = flags & FLAG_END_OF_STREAM != 0;
        if flags & !FLAG_END_OF_STREAM != 0 || (last && end_length > state.packet_bytes) {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let current = clock.packet(stream.cable().time());
        match check_write(packet, current as u32, clock.running()) {
            PacketWrite::Accepted => {
                state.ended = last;
                let from = (current + u64::from(clock.running())) * u64::from(state.packet_bytes);
                let to = from + u64::from(if last { end_length } else { state.packet_bytes });
                state.sent = to;
                stream.cable().announce(stream.number, to, last, state.protection);
                Ok((from, to))
            }
            PacketWrite::Late => Err(STATUS_DATA_LATE_ERROR),
            PacketWrite::TooEarly => Err(STATUS_DATA_OVERRUN),
        }
    });
    status(accepted.map(|(from, to)| stream.offer(from, to)))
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
    let Some(clock) =
        PacketClock::new(stream.frequency, stream.format.sample_rate, stream.format.block() as u32, bytes)
    else {
        return STATUS_INVALID_PARAMETER;
    };
    // SAFETY: called at PASSIVE_LEVEL.
    status(unsafe { packets::allocate(count, bytes) }.map(|array| {
        // SAFETY: allocated above with this count.
        let addresses = unsafe { packets::addresses(array, count) };
        stream.with(|state| {
            state.protection.new_buffer();
            let idle = State::idle(state.protection);
            *state = State { clock: Some(clock), packet_bytes: bytes, packets: addresses, ..idle };
        });
        // SAFETY: ACX passes a valid pointer. It hands the array back to
        // evt_free_packets.
        unsafe { packets.write(array) };
    }))
}

unsafe extern "C" fn evt_free_packets(stream: ACXSTREAM, packets: PACX_RTPACKET, count: ULONG) {
    // SAFETY: the stream comes from ACX.
    let stream = unsafe { of(stream) };
    stream.with(|state| {
        // ACX pauses a stream first; the cable must not read freed packets
        // in any case
        stream.cable().stop(stream.number, stream.cable().time());
        *state = State::idle(state.protection);
    });
    // SAFETY: the array comes from allocate(), with the same count.
    unsafe { packets::free(packets, count) };
}
