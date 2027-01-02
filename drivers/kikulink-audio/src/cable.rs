//! The connection between the two ends of one cable: packet-clock's
//! [`cable::Cable`] with its lock and its memory. Every device has one, in
//! its context.
//!
//! Lock order: a stream's own lock or the reader's first, then the cable's.
//! The code inside runs at DISPATCH_LEVEL and only copies non-paged memory.

use core::cell::UnsafeCell;
use core::ptr::{null, null_mut};
use core::slice;

use audio_driver_proto::volume::{self, Control};
use audio_driver_proto::{Status, WriteHeader, Written};
use packet_clock::cable::{self, Player, Recorder};
use packet_clock::rights::Protection;
use wdk_sys::{_POOL_TYPE, NTSTATUS, PVOID, WDFDEVICE, WDFMEMORY, WDFSPINLOCK, call_unsafe_wdf_function_binding};

use crate::packets::{self, POOL_TAG, WAITING_EVERY, now};
use crate::wdf::{attributes_parent, check, locked};

/// The audio on its way through the cable: 170 ms of the largest format. The
/// streams come for it every few milliseconds, so this only has to cover a
/// processor that is held up, and what a program that writes is ahead.
const MEMORY: usize = 128 * 1024;

pub struct Cable {
    /// Guards `state` and the memory
    lock: WDFSPINLOCK,
    state: UnsafeCell<State>,
    /// [`MEMORY`] bytes of non-paged pool; WDF frees them with the device
    memory: *mut u8,
}

struct State {
    cable: cable::Cable,
    /// The packets of the stream that plays; null while none does
    packets: [*const u8; 2],
}

impl State {
    /// Runs `f` with the cable, its memory, and a function that reads the
    /// player's packets.
    ///
    /// # Safety
    /// The caller holds the cable's lock; `memory` is the cable's.
    unsafe fn with<R>(
        &mut self,
        memory: *mut u8,
        f: impl FnOnce(&mut cable::Cable, &mut [u8], &mut dyn FnMut(usize, usize, &mut [u8])) -> R,
    ) -> R {
        let packets = self.packets;
        let mut source = |slot: usize, offset: usize, out: &mut [u8]| {
            let packet = packets[slot];
            if packet.is_null() {
                return out.fill(0);
            }
            // SAFETY: the stream gave the cable the address and the size of
            // its packets, and takes them back (stop) before it frees them.
            // The app can write them at any time; the bytes are only passed
            // on.
            unsafe { out.as_mut_ptr().copy_from_nonoverlapping(packet.add(offset), out.len()) };
        };
        // SAFETY: the memory has this size, and only the holder of the lock
        // touches it.
        f(&mut self.cable, unsafe { slice::from_raw_parts_mut(memory, MEMORY) }, &mut source)
    }
}

impl Cable {
    /// # Safety
    /// `device` is the live audio device, at PASSIVE_LEVEL.
    pub unsafe fn new(device: WDFDEVICE) -> Result<Self, NTSTATUS> {
        let mut attributes = attributes_parent(device.cast());
        let mut lock: WDFSPINLOCK = null_mut();
        let (mut handle, mut memory): (WDFMEMORY, PVOID) = (null_mut(), null_mut());
        // SAFETY: all pointers are valid for the calls. The pool is not
        // executable.
        unsafe {
            check(call_unsafe_wdf_function_binding!(WdfSpinLockCreate, &mut attributes, &mut lock))?;
            check(call_unsafe_wdf_function_binding!(
                WdfMemoryCreate,
                &mut attributes,
                _POOL_TYPE::NonPagedPoolNx,
                POOL_TAG,
                MEMORY,
                &mut handle,
                &mut memory
            ))?;
            memory.cast::<u8>().write_bytes(0, MEMORY);
        }
        let state = State { cable: cable::Cable::default(), packets: [null(); 2] };
        Ok(Self { lock, state: UnsafeCell::new(state), memory: memory.cast() })
    }

    /// Runs `f` on the state, under the lock.
    fn locked<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        // SAFETY: the lock lives as long as the device, every caller runs at
        // IRQL <= DISPATCH_LEVEL, and no `f` takes the lock again. The
        // reference to the state exists only under the lock.
        unsafe { locked(self.lock, || f(&mut *self.state.get())) }
    }

    /// The cable's time, which every clock of its streams counts. It stands
    /// still while the cable waits (packet-clock, `hold`).
    pub fn time(&self) -> u64 {
        // The counter is read under the lock, so that the time never goes back
        self.locked(|state| state.cable.hold.time(now()))
    }

    /// How long a stream's timer has to wait for `span` of the cable's time to
    /// pass, both in 100 ns units
    pub fn wait_for(&self, span: u64) -> u64 {
        self.locked(|state| if state.cable.hold.waits() { WAITING_EVERY } else { state.cable.hold.real(span) })
    }

    /// Makes the cable faster than the PC's clock, in parts per billion
    pub fn set_rate(&self, ppb: i32) {
        // The counter is read under the lock, as in time()
        self.locked(|state| state.cable.hold.set_rate(now(), ppb));
    }

    /// The performance counter at a time of the cable that is not long ago
    pub fn counter(&self, time: u64) -> u64 {
        self.locked(|state| state.cable.hold.counter(time))
    }

    /// A stream plays from now on; its packets stay valid until stop().
    pub fn start(&self, player: Player, packets: [*const u8; 2]) {
        self.locked(|state| {
            state.packets = packets;
            state.cable.start(player);
        });
    }

    /// packet-clock's `Cable::announce`
    pub fn announce(&self, number: u32, written: u64, ended: bool, protection: Protection) {
        self.locked(|state| state.cable.announce(number, written, ended, protection));
    }

    /// Copies what has been played by `now`
    pub fn advance(&self, now: u64) {
        // SAFETY: under the lock, with the cable's memory.
        self.locked(|state| unsafe {
            state.with(self.memory, |cable, memory, source| cable.advance(now, memory, source))
        });
    }

    /// The stream stops; its packets are not touched any more. Returns up to
    /// where its audio was copied; None if it was not the one that plays.
    pub fn stop(&self, number: u32, now: u64) -> Option<u64> {
        self.locked(|state| {
            // SAFETY: as above.
            let copied =
                unsafe { state.with(self.memory, |cable, memory, source| cable.stop(number, now, memory, source)) };
            if copied.is_some() {
                state.packets = [null(); 2];
            }
            copied
        })
    }

    /// Whether a recording with this rate can get what plays now
    pub fn fits(&self, sample_rate: u32) -> bool {
        self.locked(|state| state.cable.fits(sample_rate))
    }

    pub fn start_recorder(&self, recorder: &mut Recorder, now: u64) {
        // SAFETY: as above.
        self.locked(|state| unsafe {
            state.with(self.memory, |cable, memory, source| {
                cable.advance(now, memory, source);
                recorder.start(now, cable);
            });
        });
    }

    pub fn stop_recorder(&self, recorder: &mut Recorder, now: u64) {
        self.locked(|state| recorder.stop(now, &mut state.cable));
    }

    /// Fills a recording stream's packets up to `now`; `put` writes them.
    pub fn fill(&self, recorder: &mut Recorder, now: u64, put: impl FnMut(usize, usize, &[u8])) {
        // SAFETY: as above.
        self.locked(|state| unsafe {
            state.with(self.memory, |cable, memory, source| {
                cable.advance(now, memory, source);
                recorder.fill(now, cable, memory, put);
            });
        });
    }

    /// packet-clock's `Recorder::complete`, with the end as a counter value
    pub fn complete(&self, recorder: &mut Recorder, now: u64) -> Option<(u64, u64)> {
        self.locked(|state| {
            let (packet, time) = recorder.complete(now, &mut state.cable)?;
            Some((packet, state.cable.hold.counter(time)))
        })
    }

    /// Puts a program's audio on the microphone, in place of what plays
    pub fn write(&self, header: &WriteHeader, audio: &[u8]) -> Written {
        // SAFETY: as above.
        self.locked(|state| unsafe {
            state.with(self.memory, |cable, memory, _| {
                // The counter is read under the lock, as in time()
                let time = cable.hold.time(now());
                cable.write(time, packets::frequency(), memory, header, audio)
            })
        })
    }

    /// The program that wrote is gone, and its rate with it.
    pub fn end_writer(&self) {
        self.locked(|state| state.cable.end_writer());
    }

    /// Runs `f` on the speaker's volume and mute.
    pub fn volume<R>(&self, f: impl FnOnce(&mut Control) -> R) -> R {
        self.locked(|state| f(&mut state.cable.volume))
    }

    /// How loud the audio is meant to be, as the reader is told it
    pub fn levels(&self) -> [i32; volume::CHANNELS] {
        self.volume(|control| control.levels())
    }

    /// What the cable does; the reader's part is [`crate::reader`]'s
    pub fn status(&self) -> Status {
        self.locked(|state| {
            // Asking for the time also counts as a look at the streams, so it
            // is left alone without need
            let writer = state.cable.writing();
            let time = if writer.is_some() { state.cable.hold.time(now()) } else { 0 };
            let written = state.cable.written(time);
            Status {
                speaker: state.cable.playing(),
                protected: state.cable.protected(),
                microphone: state.cable.recording(),
                missed: state.cable.missed,
                lost: state.cable.lost,
                held_ms: u32::try_from(state.cable.hold.held() / (packets::frequency() / 1000)).unwrap_or(u32::MAX),
                levels: state.cable.volume.levels(),
                rate_ppb: state.cable.hold.pace().ppb(),
                writer,
                fill: written.fill,
                restarts: written.restarts,
                skipped: written.skipped,
                ..Status::default()
            }
        })
    }
}
