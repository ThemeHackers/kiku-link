//! The isochronous streams of the Linux and the macOS link, over the
//! transfers the vendored nusb has there (`nusb::isoch`)

use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use nusb::isoch::{IsochCompletion, IsochEndpoint, is_disconnected};
use nusb::{Interface, Speed};

use super::os::{DEVICE_GONE, Event, os_code};
use super::{IsochInStream, IsochOutStream, NOT_SUPPORTED, WaitHandle, Win32Error, packets_for};

/// Cancelled transfers come back at once, unless the system is in trouble
const ABORT_TIMEOUT: Duration = Duration::from_secs(1);

/// The SCO thread knows Windows' codes. `e`: errno, on macOS IOReturn
fn code(e: u32) -> Win32Error {
    if is_disconnected(e) { DEVICE_GONE } else { os_code(e) }
}

/// Signalled when a transfer completes
struct Completed(Event);

impl Wake for Completed {
    fn wake(self: Arc<Self>) {
        self.0.set();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.set();
    }
}

/// An endpoint's transfers in numbered slots. They complete in the order
/// they were submitted, and only the oldest is waited for: one event does
/// for all.
struct Slots {
    endpoint: IsochEndpoint,
    completed: Arc<Completed>,
    waker: Waker,
    /// The slots in flight, the oldest first
    order: std::collections::VecDeque<usize>,
    /// Completions not asked for yet
    done: Vec<Option<IsochCompletion>>,
}

impl Slots {
    fn open(interface: &Interface, address: u8, slots: usize) -> Result<Slots, Win32Error> {
        let endpoint = interface.isoch_endpoint(address).map_err(|e| {
            tracing::debug!("USB: isochronous endpoint 0x{address:02x}: {e}");
            e.os_error().map_or(NOT_SUPPORTED, code)
        })?;
        let completed = Arc::new(Completed(Event::new(false)?));
        let waker = Waker::from(completed.clone());
        let done = std::iter::repeat_with(|| None).take(slots).collect();
        Ok(Slots { endpoint, completed, waker, order: Default::default(), done })
    }

    fn submit(&mut self, slot: usize, buffer: Vec<u8>, lengths: &[usize]) -> Result<(), Win32Error> {
        self.endpoint.submit(buffer, lengths).map_err(code)?;
        self.order.push_back(slot);
        self.collect();
        Ok(())
    }

    /// Takes what has completed. Polling also asks for the next wake.
    fn collect(&mut self) {
        let mut cx = Context::from_waker(&self.waker);
        while let Poll::Ready(c) = self.endpoint.poll_next_complete(&mut cx) {
            if let Some(done) = self.order.pop_front().and_then(|slot| self.done.get_mut(slot)) {
                *done = Some(c);
            }
        }
        self.signal();
    }

    /// The event is set as long as a completion waits to be taken
    fn signal(&self) {
        if self.done.iter().any(Option::is_some) {
            self.completed.0.set();
        }
    }

    fn complete(&mut self, slot: usize) -> Option<IsochCompletion> {
        self.collect();
        let c = self.done.get_mut(slot)?.take();
        self.signal();
        c
    }

    fn abort(&mut self) -> bool {
        self.endpoint.cancel_all();
        let until = Instant::now() + ABORT_TIMEOUT;
        while self.endpoint.pending() > 0 {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || self.endpoint.wait_next_complete(left).is_none() {
                return false;
            }
        }
        true
    }
}

pub struct IsochIn {
    slots: Slots,
    /// The room of each packet of a transfer
    lengths: Vec<usize>,
    /// What the last transfer of each slot brought
    read: Vec<Option<IsochCompletion>>,
}

impl IsochIn {
    pub fn open(
        interface: &Interface,
        address: u8,
        transfers: usize,
        packets: usize,
        packet_len: usize,
    ) -> Result<IsochIn, Win32Error> {
        let slots = Slots::open(interface, address, transfers)?;
        let read = std::iter::repeat_with(|| None).take(transfers).collect();
        Ok(IsochIn { slots, lengths: vec![packet_len; packets], read })
    }
}

impl IsochInStream for IsochIn {
    fn transfers(&self) -> usize {
        self.read.len()
    }

    /// Both ways of starting are the same here: right after the transfers in
    /// flight, or as soon as possible
    fn submit(&mut self, slot: usize, _continue_stream: bool) -> Result<(), Win32Error> {
        let len = self.lengths.iter().sum();
        let mut buffer = self.read[slot].take().map(|c| c.buffer).unwrap_or_default();
        buffer.clear();
        buffer.resize(len, 0);
        self.slots.submit(slot, buffer, &self.lengths)
    }

    fn wait_handle(&self, _slot: usize) -> WaitHandle<'_> {
        self.slots.completed.0.wait_handle()
    }

    fn complete(&mut self, slot: usize) -> Option<Result<(), Win32Error>> {
        let c = self.slots.complete(slot)?;
        let result = c.status.map_err(code);
        self.read[slot] = Some(c);
        Some(result)
    }

    fn packets(&self, slot: usize) -> Vec<Result<&[u8], i32>> {
        self.read.get(slot).and_then(Option::as_ref).map(packets_of).unwrap_or_default()
    }

    fn abort(&mut self) -> bool {
        self.slots.abort()
    }
}

/// Each packet lies where the room of those before it ends
fn packets_of(c: &IsochCompletion) -> Vec<Result<&[u8], i32>> {
    let mut at = 0;
    c.packets
        .iter()
        .map(|p| {
            let data = c.buffer.get(at..at + p.actual_length).unwrap_or_default();
            at += p.length;
            if p.status == 0 { Ok(data) } else { Err(p.status) }
        })
        .collect()
}

pub struct IsochOut {
    slots: Slots,
    packet_len: usize,
    /// Packets the bus takes in a frame of 1 ms
    per_frame: usize,
}

impl IsochOut {
    pub fn open(interface: &Interface, address: u8, slots: usize) -> Result<IsochOut, Win32Error> {
        let endpoint = interface
            .descriptor()
            .and_then(|d| d.endpoints().find(|e| e.address() == address))
            .map(|e| (e.max_packet_size() * usize::from(e.packets_per_microframe()), e.interval()));
        let Some((packet_len, interval)) = endpoint.filter(|e| e.0 > 0) else { return Err(NOT_SUPPORTED) };
        let slots = Slots::open(interface, address, slots)?;
        let high_speed = matches!(slots.endpoint.speed(), Some(Speed::High | Speed::Super | Speed::SuperPlus));
        Ok(IsochOut { slots, packet_len, per_frame: packets_for(high_speed, interval, 1) })
    }
}

impl IsochOutStream for IsochOut {
    fn slots(&self) -> usize {
        self.slots.done.len()
    }

    fn submit(&mut self, slot: usize, data: &[u8], _continue_stream: bool) -> Result<(), Win32Error> {
        self.slots.submit(slot, data.to_vec(), &out_lengths(data.len(), self.packet_len, self.per_frame))
    }

    fn wait_handle(&self, _slot: usize) -> WaitHandle<'_> {
        self.slots.completed.0.wait_handle()
    }

    fn complete(&mut self, slot: usize) -> Option<Result<u32, Win32Error>> {
        let c = self.slots.complete(slot)?;
        let written: usize = c.packets.iter().map(|p| p.actual_length).sum();
        Some(c.status.map(|()| written as u32).map_err(code))
    }

    fn abort(&mut self) -> bool {
        self.slots.abort()
    }
}

/// The packets `len` bytes go out in: one with data in each frame, and empty
/// ones where the bus would take more, so that the audio keeps its pace
fn out_lengths(len: usize, packet_len: usize, per_frame: usize) -> Vec<usize> {
    let frames = len.div_ceil(packet_len.max(1));
    let mut lengths = vec![0; frames * per_frame.max(1)];
    for frame in 0..frames {
        lengths[frame * per_frame.max(1)] = packet_len.min(len - frame * packet_len);
    }
    lengths
}

#[cfg(test)]
mod tests {
    use nusb::isoch::IsochPacket;

    use super::*;

    #[test]
    fn a_packet_goes_out_over_whole_frames() {
        // Full speed: 3 + 24 bytes at 9 a frame, 3 + 48 at 17
        assert_eq!(out_lengths(27, 9, 1), [9, 9, 9]);
        assert_eq!(out_lengths(51, 17, 1), [17, 17, 17]);
        assert_eq!(out_lengths(10, 9, 1), [9, 1]);
        assert_eq!(out_lengths(0, 9, 1), [0; 0]);
        // High speed, a packet every 250 µs
        assert_eq!(out_lengths(18, 9, 4), [9, 0, 0, 0, 9, 0, 0, 0]);
    }

    #[test]
    fn packets_are_found_behind_short_and_failed_ones() {
        let packet = |actual_length, status| IsochPacket { length: 4, actual_length, status };
        let c = IsochCompletion {
            status: Ok(()),
            packets: vec![packet(2, 0), packet(0, -71), packet(4, 0), packet(0, 0)],
            buffer: (0..16).collect(),
        };
        assert_eq!(packets_of(&c), [Ok(&[0, 1][..]), Err(-71), Ok(&[8, 9, 10, 11][..]), Ok(&[][..])]);
        // Never beyond the buffer
        let c = IsochCompletion { status: Ok(()), packets: vec![packet(4, 0)], buffer: vec![1, 2] };
        assert_eq!(packets_of(&c), [Ok(&[][..])]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_device_that_is_gone_ends_the_stream() {
        // ENODEV, ESHUTDOWN
        assert_eq!((code(19), code(108)), (DEVICE_GONE, DEVICE_GONE));
        // EINVAL and ENOENT have the numbers of Windows' codes for that
        assert!([22, 2, 6].iter().all(|&e| code(e) > 10_000));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_device_that_is_gone_ends_the_stream() {
        // kIOReturnNoDevice, kIOReturnNotAttached
        assert_eq!((code(0xE000_02C0), code(0xE000_02D9)), (DEVICE_GONE, DEVICE_GONE));
        // kIOReturnAborted and kIOReturnNotResponding stay as they are
        assert_eq!((code(0xE000_02EB), code(0xE000_02ED)), (0xE000_02EB, 0xE000_02ED));
    }
}
