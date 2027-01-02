//! The voice interface of the virtual controller: isochronous transfers over
//! USB/IP.
//!
//! An isochronous request is a row of packets, one for each 1 ms frame of the
//! bus. A descriptor of 16 bytes for each of them follows the request, after
//! its data, and the answer has them again, with what came of each packet.
//!
//! There is no bus here, and nothing else gives the time: Windows sends its
//! next request when one is answered. So the answers keep the pace. Each
//! direction has its own clock, and a request's packets move one by one as
//! their frames pass. A frame that was looked at late does not move the
//! clock, or the sound would run slow.
//!
//! The adapter's clock is another one. Windows' packets that wait at the
//! adapter tell how the two compare, and the clock here follows it.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read};
use std::time::{Duration, Instant};

use bt_hci::consts::HCI_SCO_DATA_PACKET;

use super::{RET_SUBMIT, STALL, UNLINKED, be32};
use crate::reassembly::Reassembler;

/// The number of the isochronous endpoints (0x03 and 0x83)
pub(super) const ENDPOINT: u32 = 3;
/// Bytes a packet holds with each alternate setting of interface 1
/// (Core Vol 4 Part B, table 2.1)
pub(super) const PACKET_SIZES: [u16; 7] = [0, 9, 17, 25, 33, 49, 63];
/// The most packets of a request
const PACKETS_MAX: usize = 1024;
/// Descriptors that are skipped at most, of a request that has too many
const SKIPPED_MAX: usize = 0xFFFF;
const DESCRIPTOR: usize = 16;
/// The most data of a request, and the most that is read to get past one
const LENGTH_MAX: usize = 1 << 16;
pub(super) const LENGTH_SKIPPED_MAX: usize = 1 << 20;
/// Requests that wait in one direction at most
const REQUESTS_MAX: usize = 128;
/// -EXDEV: the packet was not moved
const NOT_MOVED: i32 = -18;

/// One packet for each frame of a full speed device
const FRAME: Duration = Duration::from_millis(1);
/// A stream that had no request for this long starts again: a shorter break
/// is only this process or Windows being late
const DRY: Duration = Duration::from_millis(20);
/// Frames looked at together at most: 3 ms, a voice packet
const LOOK_EVERY: u32 = 3;
/// Voice packets kept for Windows' reads, and before there are any
const WAITING_MAX: usize = 12;
const WAITING_AT_START: usize = 2;
/// Windows' voice packets that should wait at the adapter: when fewer than
/// the first are left, the next are taken early, up to the second
const QUEUE_LOW: usize = 2;
const QUEUE_GOOD: usize = 4;
const QUEUE_HIGH: usize = 6;
const EARLY_EVERY: Duration = Duration::from_millis(500);
/// How far a frame gives way, to follow the adapter's clock: 1 %
const NUDGE: Duration = Duration::from_micros(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Packet {
    offset: u32,
    length: u32,
}

/// The packets of an isochronous request
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Packets {
    start_frame: u32,
    /// None: they do not fit the request. It is refused
    list: Option<Vec<Packet>>,
    count: u32,
}

/// Whether the header of a request on [`ENDPOINT`] announces packets: 0 and
/// -1 are requests without
pub(super) fn has_packets(count: u32) -> bool {
    !matches!(count, 0 | u32::MAX)
}

/// The descriptors after a request's data, whose length is `length`. An
/// error only if the next request cannot be found
pub(super) fn read_packets(r: &mut impl Read, start_frame: u32, count: u32, length: usize) -> io::Result<Packets> {
    let n = count as usize;
    if n > SKIPPED_MAX {
        return Err(io::Error::new(ErrorKind::InvalidData, "invalid number of isochronous packets"));
    }
    let mut bytes = vec![0; n * DESCRIPTOR];
    r.read_exact(&mut bytes)?;
    let list: Vec<Packet> =
        bytes.chunks(DESCRIPTOR).map(|d| Packet { offset: be32(d, 0), length: be32(d, 4) }).collect();
    let fits = |p: &Packet| u64::from(p.offset) + u64::from(p.length) <= length as u64;
    // Together too: packets that overlap are more than the buffer holds
    let sum: u64 = list.iter().map(|p| u64::from(p.length)).sum();
    let good = n <= PACKETS_MAX && length <= LENGTH_MAX && sum <= length as u64 && list.iter().all(fits);
    Ok(Packets { start_frame, list: good.then_some(list), count })
}

/// What came of a packet: bytes moved, and its status
type Moved = (u32, i32);

/// The answer to a request
fn reply(seq: u32, start_frame: u32, status: i32, packets: &[Packet], moved: &[Moved], data: &[u8]) -> Vec<u8> {
    let bytes: u32 = moved.iter().map(|m| m.0).sum();
    let errors = moved.iter().filter(|m| m.1 != 0).count() as u32;
    let mut r = Vec::with_capacity(48 + data.len() + packets.len() * DESCRIPTOR);
    let head = [RET_SUBMIT, seq, 0, 0, 0, status as u32, bytes, start_frame, packets.len() as u32, errors, 0, 0];
    head.iter().for_each(|v| r.extend_from_slice(&v.to_be_bytes()));
    r.extend_from_slice(data);
    for (p, &(bytes, status)) in packets.iter().zip(moved) {
        [p.offset, p.length, bytes, status as u32].iter().for_each(|v| r.extend_from_slice(&v.to_be_bytes()));
    }
    r
}

/// The whole request refused
pub(super) fn refusal(seq: u32, packets: &Packets) -> Vec<u8> {
    let none = vec![Packet { offset: 0, length: 0 }; (packets.count as usize).min(PACKETS_MAX)];
    let list = packets.list.as_ref().unwrap_or(&none);
    reply(seq, packets.start_frame, STALL, list, &vec![(0, NOT_MOVED); list.len()], &[])
}

#[derive(Debug)]
struct Request {
    seq: u32,
    start_frame: u32,
    packets: Vec<Packet>,
    moved: Vec<Moved>,
    /// OUT: what was sent; IN: what was read so far
    data: Vec<u8>,
}

/// One direction: its requests, and its clock
#[derive(Debug)]
struct Stream {
    requests: VecDeque<Request>,
    /// When the frame of the next packet begins
    next: Instant,
    /// It had a request
    started: bool,
}

impl Stream {
    fn new(now: Instant) -> Self {
        Self { requests: VecDeque::new(), next: now, started: false }
    }

    fn dry(&self, now: Instant) -> bool {
        self.requests.is_empty() && (!self.started || self.next + DRY < now)
    }

    /// True: the stream starts with it, or again
    fn push(&mut self, request: Request, now: Instant) -> bool {
        let dry = self.dry(now);
        if dry {
            self.next = now;
            self.started = true;
        }
        self.requests.push_back(request);
        dry
    }

    fn due(&self, now: Instant) -> bool {
        self.next + FRAME <= now
    }

    fn deadline(&self) -> Option<Instant> {
        let first = self.requests.front()?;
        let left = (first.packets.len() - first.moved.len()) as u32;
        Some(self.next + FRAME * left.clamp(1, LOOK_EVERY))
    }

    /// The answer to the first request, if all its packets were moved
    fn finished(&mut self, read: bool) -> Option<Vec<u8>> {
        let r = self.requests.pop_front_if(|r| r.moved.len() == r.packets.len())?;
        Some(reply(r.seq, r.start_frame, 0, &r.packets, &r.moved, if read { &r.data } else { &[] }))
    }

    /// True: it was here
    fn unlink(&mut self, seq: u32) -> bool {
        let before = self.requests.len();
        self.requests.retain(|r| r.seq != seq);
        self.requests.len() != before
    }
}

/// What came of the frames that passed
#[derive(Debug, Default)]
pub(super) struct Passed {
    /// USB/IP answers, for Windows
    pub answers: Vec<u8>,
    /// Windows' voice packets (H4)
    pub voice: Vec<Vec<u8>>,
}

/// The voice interface: its alternate setting, and both directions
pub(super) struct Voice {
    alternate: u8,
    reads: Stream,
    writes: Stream,
    /// The adapter's voice packets that wait for Windows' reads
    waiting: VecDeque<Vec<u8>>,
    /// Bytes of the first one that are read
    taken: usize,
    written: Reassembler,
    /// When packets were last taken early
    early: Option<Instant>,
}

impl Default for Voice {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            alternate: 0,
            reads: Stream::new(now),
            writes: Stream::new(now),
            waiting: VecDeque::new(),
            taken: 0,
            written: Reassembler::new(HCI_SCO_DATA_PACKET),
            early: None,
        }
    }
}

impl Voice {
    pub fn alternate(&self) -> u8 {
        self.alternate
    }

    /// SET_INTERFACE: None if there is no such setting, else the answers to
    /// the requests that waited
    pub fn select(&mut self, alternate: u16) -> Option<Vec<u8>> {
        let alternate = u8::try_from(alternate).ok().filter(|a| usize::from(*a) < PACKET_SIZES.len())?;
        let mut answers = Vec::new();
        for r in self.reads.requests.drain(..).chain(self.writes.requests.drain(..)) {
            let moved = vec![(0, NOT_MOVED); r.packets.len()];
            answers.extend(reply(r.seq, r.start_frame, UNLINKED, &r.packets, &moved, &[]));
        }
        *self = Self { alternate, ..Self::default() };
        Some(answers)
    }

    /// A request. Some: the answer, as it is refused
    pub fn submit(&mut self, seq: u32, read: bool, packets: &Packets, data: &[u8], now: Instant) -> Option<Vec<u8>> {
        let stream = if read { &mut self.reads } else { &mut self.writes };
        let Some(list) = packets.list.as_ref().filter(|_| self.alternate != 0 && stream.requests.len() < REQUESTS_MAX)
        else {
            return Some(refusal(seq, packets));
        };
        let request = Request {
            seq,
            start_frame: packets.start_frame,
            packets: list.clone(),
            moved: Vec::with_capacity(list.len()),
            data: if read { Vec::new() } else { data.to_vec() },
        };
        if stream.push(request, now) && !read {
            self.written.reset();
        }
        None
    }

    /// True: the request was pending, and is not answered any more
    pub fn unlink(&mut self, seq: u32) -> bool {
        // What the request had is lost, and with it the rest of a voice
        // packet that it had a part of
        if self.reads.unlink(seq) {
            self.drop_first_if_taken();
            return true;
        }
        let was = self.writes.unlink(seq);
        if was {
            self.written.reset();
        }
        was
    }

    fn drop_first_if_taken(&mut self) {
        if std::mem::take(&mut self.taken) > 0 {
            self.waiting.pop_front();
        }
    }

    /// A voice packet of the adapter's (without its H4 type)
    pub fn deliver(&mut self, packet: &[u8], now: Instant) {
        if self.alternate == 0 {
            return;
        }
        self.waiting.push_back(packet.to_vec());
        let most = if self.reads.dry(now) { WAITING_AT_START } else { WAITING_MAX };
        while self.waiting.len() > most {
            // Whole ones only: Windows finds the next one by the length of
            // the one before
            self.waiting.remove(usize::from(self.taken > 0));
        }
    }

    /// When to look at the frames again
    pub fn deadline(&self) -> Option<Instant> {
        [self.reads.deadline(), self.writes.deadline()].into_iter().flatten().min()
    }

    pub fn writes(&self) -> bool {
        !self.writes.requests.is_empty()
    }

    /// Moves the packets whose frames have passed. `queued`: Windows' voice
    /// packets at the adapter, if it has a link and they are counted
    pub fn pass(&mut self, now: Instant, queued: Option<usize>) -> Passed {
        let mut passed = Passed::default();
        while !self.reads.requests.is_empty() && self.reads.due(now) {
            self.read_frame();
            self.reads.next += FRAME;
            if self.waiting.len() > WAITING_AT_START {
                self.reads.next -= NUDGE;
            }
            passed.answers.extend(self.reads.finished(true).into_iter().flatten());
        }
        while self.writes() && self.writes.due(now) {
            self.write_frame(&mut passed);
            self.writes.next += FRAME;
            match queued {
                Some(n) if n > QUEUE_HIGH => self.writes.next += NUDGE,
                Some(n) if n < QUEUE_GOOD => self.writes.next -= NUDGE,
                _ => {}
            }
        }
        // The adapter is about to run out: the next packets go before their
        // time, which stays that far ahead from then on
        let low = queued.map(|n| n + passed.voice.len()).filter(|n| *n < QUEUE_LOW);
        if let Some(n) = low
            && self.writes()
            && self.early.is_none_or(|t| t + EARLY_EVERY <= now)
        {
            self.early = Some(now);
            let enough = passed.voice.len() + QUEUE_GOOD - n;
            while self.writes() && passed.voice.len() < enough {
                self.write_frame(&mut passed);
            }
        }
        passed
    }

    /// The first read's next packet: as much of the voice data as it holds
    fn read_frame(&mut self) {
        let Some(request) = self.reads.requests.front_mut() else { return };
        let most = usize::from(PACKET_SIZES[usize::from(self.alternate)]);
        let room = most.min(request.packets[request.moved.len()].length as usize);
        let mut moved = 0;
        while moved < room
            && let Some(first) = self.waiting.front()
        {
            let part = &first[self.taken..first.len().min(self.taken + room - moved)];
            request.data.extend_from_slice(part);
            moved += part.len();
            self.taken += part.len();
            if self.taken == first.len() {
                self.waiting.pop_front();
                self.taken = 0;
            }
        }
        request.moved.push((moved as u32, 0));
    }

    /// The first write's next packet
    fn write_frame(&mut self, passed: &mut Passed) {
        let Some(request) = self.writes.requests.front_mut() else { return };
        let p = request.packets[request.moved.len()];
        let start = p.offset as usize;
        self.written.push(&request.data[start..start + p.length as usize], |packet| {
            passed.voice.push([&[HCI_SCO_DATA_PACKET], packet].concat());
        });
        request.moved.push((p.length, 0));
        passed.answers.extend(self.writes.finished(false).into_iter().flatten());
    }
}

#[cfg(test)]
mod tests;
