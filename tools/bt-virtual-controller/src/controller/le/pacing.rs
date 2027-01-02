//! The data of isochronous streams: SDUs from the host, one in each SDU
//! interval, and the buffers they take up (5.4.5, 7.7.19; Vol 6 Part G).
//!
//! A radio sends in the events of a group, and what comes too late for its
//! event is lost. Here an SDU waits for the start of its SDU interval and
//! then arrives, always. What came later than it should is counted, and told
//! as [`What::LeSduLate`].

use std::collections::VecDeque;

use super::{Controller, LeTimer};
use crate::codes::{event, h4};
use crate::controller::Timer;
use crate::message::IsoFrame;
use crate::wire::{Params, Reader};
use crate::{Message, Time, What};

/// The first interval of all begins this long after the first SDU: a host
/// sends the first ones of all streams of a group at once, and they belong
/// into the same interval
const LEAD: Time = Time::from_millis(2);
/// An SDU that comes this long after the start of its interval has missed it
const LATE: Time = Time::from_millis(2);
/// A host this much behind is not waited for: the SDU goes into a later
/// interval, as after a flush. The time is for short intervals.
const BEHIND: Time = Time::from_millis(30);
const BEHIND_INTERVALS: u64 = 3;
/// Late SDUs of a stream that are told one by one; then every hundredth
const TOLD: u32 = 20;

/// Packet boundary flags
const FIRST: u8 = 0;
const CONTINUES: u8 = 1;
const COMPLETE: u8 = 2;
const LAST: u8 = 3;

/// What a host sends on one stream
pub struct Sending {
    /// The SDU interval in µs
    interval: u32,
    /// How long an SDU may be on its way
    latency: Time,
    /// The longest SDU
    max_sdu: u16,
    /// The number of the next free interval
    next: Option<u64>,
    /// SDUs that wait for their interval
    waiting: VecDeque<Sdu>,
    /// An SDU that is not complete yet
    begun: Option<Sdu>,
    /// Buffers of SDUs that arrived, which are given back after a while, or
    /// not at all
    held: VecDeque<Held>,
    pub returns: Returns,
    /// The last buffer came back this late, and not because of the host: the
    /// caller did not look at the clock. The host can only be as early as
    /// that lets it
    held_up: Time,
    late: u32,
    /// Sequence number and time of the last SDU sent
    last: Option<(u16, u32)>,
}

/// When the buffer of an SDU is free again
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Returns {
    #[default]
    AtOnce,
    After(Time),
    /// Only when the stream ends
    Never,
}

impl From<Time> for Returns {
    fn from(after: Time) -> Returns {
        if after.is_zero() { Returns::AtOnce } else { Returns::After(after) }
    }
}

/// The buffers of an SDU that arrived
struct Held {
    id: u64,
    packets: usize,
    /// When they should be free
    due: Time,
}

struct Sdu {
    id: u64,
    /// µs since the link began
    at: u64,
    /// How late the host was with it
    late: Time,
    sequence: u16,
    /// The length the host told
    length: u16,
    packets: usize,
    data: Vec<u8>,
}

impl Sdu {
    /// At the start of its interval, or as soon as the host sent it
    fn should_arrive(&self) -> Time {
        Time::from_micros(self.at) + self.late
    }
}

impl Sending {
    pub fn new(interval: u32, latency_ms: u16, max_sdu: u16) -> Sending {
        Sending {
            interval,
            latency: Time::from_millis(latency_ms.into()),
            max_sdu,
            next: None,
            waiting: VecDeque::new(),
            begun: None,
            held: VecDeque::new(),
            returns: Returns::AtOnce,
            held_up: Time::ZERO,
            late: 0,
            last: None,
        }
    }

    pub fn buffers_used(&self) -> usize {
        let held = self.held.iter().map(|h| h.packets);
        self.waiting.iter().chain(&self.begun).map(|s| s.packets).chain(held).sum()
    }

    pub fn last(&self) -> Option<(u16, u32)> {
        self.last
    }

    /// The interval the next SDU goes into, and how late it is.
    /// `now`: µs since the first interval of all; negative before it.
    /// `excuse`: how long the caller was away since such a time
    fn slot(&mut self, now: i64, excuse: impl Fn(i64) -> Time) -> (u64, Time) {
        let interval = i64::from(self.interval);
        let current = (now + interval - 1).div_euclid(interval).max(0) as u64;
        let Some(next) = self.next else {
            self.next = Some(current + 1);
            return (current, Time::ZERO);
        };
        // Not its fault: the caller did not look at the clock meanwhile
        let due = next as i64 * interval + self.held_up.as_micros() as i64;
        let late = Time::from_micros((now - due - excuse(due).as_micros() as i64).max(0) as u64);
        let mut slot = next;
        if late > BEHIND.max(self.latency) {
            let behind = BEHIND.max(self.latency).as_micros().div_ceil(u128::from(self.interval)) as u64;
            slot = next.max(current.saturating_sub(behind.max(BEHIND_INTERVALS)));
        }
        self.next = Some(slot + 1);
        (slot, late)
    }
}

impl Controller {
    pub(in crate::controller) fn carries_isochronous(&self) -> bool {
        self.le.anchor.is_some()
    }

    pub(crate) fn on_iso_from_host(&mut self, packet: &[u8]) {
        let mut r = Reader(packet);
        let (Some(head), Some(length)) = (r.u16(), r.u16()) else { return };
        let (handle, boundary, stamped) = (head & 0x0FFF, (head >> 12) as u8 & 3, head & 1 << 14 != 0);
        self.counters.iso_from_host += 1;
        if !self.le.streams.contains_key(&handle) {
            // Sent before the host heard of the disconnection
            self.counters.iso_dropped += 1;
            return;
        }
        let (longest, packets) = self.config.le.as_ref().and_then(|c| c.iso_buffers).unwrap_or_default();
        let used: usize = self.le.streams.values().map(|s| s.sending.buffers_used()).sum();
        if used >= packets.into() || length & 0x3FFF > longest {
            self.counters.iso_dropped += 1;
            self.mistake("more isochronous data than the controller has buffers for");
            // Link type ISO
            self.event(event::DATA_BUFFER_OVERFLOW, Params::new().u8(2));
            return;
        }
        let id = self.next_count();
        let stream = self.le.streams.get_mut(&handle).expect("found above");
        let sends = stream.sends();
        let sending = &mut stream.sending;
        let header = if boundary == FIRST || boundary == COMPLETE {
            let _stamp = if stamped { r.u32() } else { None };
            let (Some(sequence), Some(length)) = (r.u16(), r.u16()) else { return };
            let begun =
                Sdu { id, at: 0, late: Time::ZERO, sequence, length: length & 0x0FFF, packets: 0, data: Vec::new() };
            sending.begun.replace(begun).is_none()
        } else {
            sending.begun.is_some()
        };
        let Some(sdu) = &mut sending.begun else {
            self.counters.iso_dropped += 1;
            self.mistake("the end of an SDU without its start");
            self.completed_iso(handle, 1);
            return;
        };
        sdu.packets += 1;
        sdu.data.extend_from_slice(r.0);
        if !header {
            self.mistake("a new SDU before the end of the last");
        }
        if boundary == FIRST || boundary == CONTINUES {
            return;
        }
        debug_assert!(boundary == COMPLETE || boundary == LAST);
        let stream = self.le.streams.get_mut(&handle).expect("found above");
        let Some(sdu) = stream.sending.begun.take() else { return };
        let mistake = if !sends {
            Some("isochronous data without a data path for it")
        } else if sdu.data.len() != usize::from(sdu.length) || sdu.length > stream.sending.max_sdu {
            Some("an SDU with a wrong length")
        } else {
            None
        };
        if let Some(mistake) = mistake {
            self.counters.iso_dropped += 1;
            self.mistake(mistake);
            self.completed_iso(handle, sdu.packets);
            return;
        }
        self.schedule(handle, sdu);
    }

    /// Gives a complete SDU its interval
    fn schedule(&mut self, handle: u16, mut sdu: Sdu) {
        let anchor = *self.le.anchor.get_or_insert(self.now + LEAD);
        let now = self.now.as_micros() as i64 - anchor.as_micros() as i64;
        let sending = &mut self.le.streams.get_mut(&handle).expect("the stream of the SDU").sending;
        let (real, lag, stalls) = (self.now, self.lag, &self.stalls);
        let (slot, late) = sending.slot(now, |due| {
            let due = Time::from_micros((anchor.as_micros() as i64 + due).max(0) as u64);
            let away = stalls.iter().map(|&(from, to)| to.min(real).saturating_sub(from.max(due))).sum();
            // Both tell of the same time
            lag.max(away)
        });
        sdu.at = anchor.as_micros() as u64 + slot * u64::from(sending.interval);
        // Less if it went into a later interval
        sdu.late = late.min(self.now.saturating_sub(Time::from_micros(sdu.at)));
        let (id, sequence, at) = (sdu.id, sdu.sequence, Time::from_micros(sdu.at));
        sending.waiting.push_back(sdu);
        if late > LATE {
            sending.late += 1;
            let count = sending.late;
            self.counters.iso_late += 1;
            if count <= TOLD || count.is_multiple_of(100) {
                self.note(What::LeSduLate { handle, sequence, by: late, count });
            }
        }
        self.start_timer(at.saturating_sub(self.now), Timer::Le(LeTimer::Sdu { handle, id }));
    }

    /// The interval of an SDU begins
    pub(super) fn sdu_due(&mut self, handle: u16, id: u64) {
        let real = self.now + self.lag;
        let Some(stream) = self.le.streams.get_mut(&handle) else { return };
        // One that went early, with the end of an earlier stream
        let Some(sdu) = stream.sending.waiting.front().filter(|s| s.id == id) else { return };
        stream.sending.held_up = real.saturating_sub(sdu.should_arrive());
        self.send_sdu(handle);
    }

    fn send_sdu(&mut self, handle: u16) {
        let Some(stream) = self.le.streams.get_mut(&handle) else { return };
        let Some(sdu) = stream.sending.waiting.pop_front() else { return };
        // The controller's clock wraps
        let stamp = sdu.at as u32;
        stream.sending.last = Some((sdu.sequence, stamp));
        let returns = stream.sending.returns;
        if returns != Returns::AtOnce {
            let due = sdu.should_arrive() + if let Returns::After(time) = returns { time } else { Time::ZERO };
            stream.sending.held.push_back(Held { id: sdu.id, packets: sdu.packets, due });
        }
        let to = stream.to();
        let frame = IsoFrame { stream: stream.name(), sequence: sdu.sequence, stamp, data: sdu.data };
        match to {
            Some(peer) => self.send(peer, Message::Iso(frame)),
            None => self.send_to_all(Message::Iso(frame)),
        }
        match returns {
            Returns::AtOnce => self.completed_iso(handle, sdu.packets),
            Returns::After(time) => self.start_timer(time, Timer::Le(LeTimer::SduReturns { handle, id: sdu.id })),
            Returns::Never => {}
        }
    }

    pub(super) fn sdu_returns(&mut self, handle: u16, id: u64) {
        let real = self.now + self.lag;
        let Some(stream) = self.le.streams.get_mut(&handle) else { return };
        let Some(at) = stream.sending.held.iter().position(|h| h.id == id) else { return };
        let Some(held) = stream.sending.held.remove(at) else { return };
        stream.sending.held_up = real.saturating_sub(held.due);
        self.completed_iso(handle, held.packets);
    }

    /// A stream is about to end: what waits goes out, and every buffer comes
    /// back
    pub(super) fn flush_sending(&mut self, handle: u16) {
        while self.le.streams.get(&handle).is_some_and(|s| !s.sending.waiting.is_empty()) {
            self.send_sdu(handle);
        }
        let Some(stream) = self.le.streams.get_mut(&handle) else { return };
        let sending = &mut stream.sending;
        let packets = sending.buffers_used();
        (sending.next, sending.begun) = (None, None);
        sending.held.clear();
        self.completed_iso(handle, packets);
    }

    fn completed_iso(&mut self, handle: u16, count: usize) {
        if count > 0 {
            self.counters.iso_completed += count as u64;
            let params = Params::new().u8(1).u16(handle).u16(count as u16);
            self.event(event::NUMBER_OF_COMPLETED_PACKETS, params);
        }
    }

    /// An SDU arrives, whole, on the stream with this handle
    pub(super) fn sdu_to_host(&mut self, handle: u16, frame: &IsoFrame) {
        self.counters.iso_to_host += 1;
        let head = handle | u16::from(COMPLETE) << 12 | 1 << 14;
        let packet = Params::new().u8(h4::ISO).u16(head).u16(8 + frame.data.len() as u16).u32(frame.stamp);
        let packet = packet.u16(frame.sequence).u16(frame.data.len() as u16).bytes(&frame.data);
        self.to_host.push_back(packet.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1000;

    fn slots(sending: &mut Sending, at: &[i64]) -> Vec<(u64, u64)> {
        at.iter().map(|&t| sending.slot(t, |_| Time::ZERO)).map(|(n, late)| (n, late.as_millis() as u64)).collect()
    }

    #[test]
    fn each_sdu_gets_the_next_free_interval() {
        let mut s = Sending::new(10_000, 20, 100);
        // Three at once, then one per interval
        assert_eq!(slots(&mut s, &[-2 * MS, -2 * MS, -2 * MS, 5 * MS]), [(0, 0), (1, 0), (2, 0), (3, 0)]);
        // A stream that begins later begins in the interval that comes
        assert_eq!(slots(&mut Sending::new(10_000, 20, 100), &[41 * MS]), [(5, 0)]);
        assert_eq!(slots(&mut Sending::new(10_000, 20, 100), &[40 * MS]), [(4, 0)]);
    }

    #[test]
    fn a_late_sdu_keeps_its_interval_until_it_is_far_behind() {
        let mut s = Sending::new(10_000, 20, 100);
        assert_eq!(slots(&mut s, &[0, 13 * MS, 50 * MS]), [(0, 0), (1, 3), (2, 30)]);
        // 70 ms behind: into the interval three before the current one
        assert_eq!(slots(&mut s, &[100 * MS]), [(7, 70)]);
        // A group with more latency is waited for longer
        let mut s = Sending::new(10_000, 100, 100);
        assert_eq!(slots(&mut s, &[0, 100 * MS, 130 * MS]), [(0, 0), (1, 90), (3, 110)]);
    }

    #[test]
    fn time_the_clock_stood_still_is_not_the_hosts() {
        let mut s = Sending::new(10_000, 20, 100);
        s.slot(0, |_| Time::ZERO);
        assert_eq!(s.slot(18 * MS, |_| Time::from_millis(5)), (1, Time::from_millis(3)));
        s.held_up = Time::from_millis(8);
        assert_eq!(s.slot(28 * MS, |_| Time::ZERO), (2, Time::ZERO));
    }
}
