//! LE credit based channels (Core Vol 3 Part A, 3.4, 4.22 to 4.24 and 10.1):
//! opened by this side only, to send. Hearing aids take their audio on one.
//!
//! One SDU at a time per channel: [`Event::Sent`] asks for the next. It
//! waits for the device's credits, so whoever sends sees a device that does
//! not keep up.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::l2cap::frame;

use super::CID_SIGNALING;
use crate::Time;

const REJECT: u8 = 0x01;
const DISCONNECT_REQUEST: u8 = 0x06;
const DISCONNECT_RESPONSE: u8 = 0x07;
const CONNECT_REQUEST: u8 = 0x14;
const CONNECT_RESPONSE: u8 = 0x15;
const CREDITS: u8 = 0x16;

/// The dynamic channels of an LE link
const FIRST_CID: u16 = 0x0040;
const LAST_CID: u16 = 0x007F;
/// The least a side may take
const MIN_SIZE: u16 = 23;
/// What the device may send here, and in how many frames: nothing is
/// expected
const OWN_SIZE: u16 = 167;
const OWN_CREDITS: u16 = 8;

const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);

/// Why a channel did not open
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFailure {
    /// The result the device gave
    Refused(u16),
    /// It does not know such channels, or answered nonsense
    Rejected,
    Timeout,
    /// There is no such link, or it ended
    LinkDown,
    /// No channel number is free
    NoRoom,
}

/// By the number given to [`Coc::open`]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The size of the SDUs the device takes
    Opened { key: u16, result: Result<u16, OpenFailure> },
    /// The SDU is on its way
    Sent { key: u16 },
    /// A channel that was open is closed, by either side
    Closed { key: u16 },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Frame { handle: u16, frame: Vec<u8> },
    Event(Event),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Until then, for the request of this number
    Opening(Time, u8),
    Open,
    Closing(Time),
}

#[derive(Debug)]
struct Channel {
    key: u16,
    handle: u16,
    cid: u16,
    state: State,
    /// The device's side
    remote: u16,
    mtu: u16,
    mps: u16,
    credits: u16,
    /// What is left of the SDU, with its length in front
    sdu: Vec<u8>,
    at: usize,
}

#[derive(Debug, Default)]
pub struct Coc {
    channels: Vec<Channel>,
    /// Numbers of the requests
    last_id: u8,
    out: VecDeque<Output>,
}

fn signal(code: u8, id: u8, fields: &[u16]) -> Vec<u8> {
    let mut p = vec![code, id];
    p.extend((2 * fields.len() as u16).to_le_bytes());
    p.extend(fields.iter().flat_map(|f| f.to_le_bytes()));
    p
}

impl Coc {
    /// Asks for a channel, called `key` from now on, which no other one is:
    /// [`Event::Opened`] ends that. `up`: there is such a link.
    pub fn open(&mut self, now: Time, key: u16, handle: u16, psm: u16, up: bool) {
        let free = (FIRST_CID..=LAST_CID).find(|c| self.channels.iter().all(|ch| ch.cid != *c));
        let Some(cid) = free.filter(|_| up) else {
            let failure = if up { OpenFailure::NoRoom } else { OpenFailure::LinkDown };
            return self.event(Event::Opened { key, result: Err(failure) });
        };
        let id = self.next_id();
        self.signal(handle, &signal(CONNECT_REQUEST, id, &[psm, cid, OWN_SIZE, OWN_SIZE, OWN_CREDITS]));
        let state = State::Opening(now + OPEN_TIMEOUT, id);
        let (remote, mtu, mps, credits) = (0, 0, 0, 0);
        self.channels.push(Channel { key, handle, cid, state, remote, mtu, mps, credits, sdu: Vec::new(), at: 0 });
    }

    /// Sends one SDU. False: the channel is not open, still sends the last
    /// one, or takes none of this size.
    pub fn send(&mut self, key: u16, sdu: &[u8]) -> bool {
        let Some(c) = self.channels.iter_mut().find(|c| c.key == key) else { return false };
        if c.state != State::Open || c.at < c.sdu.len() || sdu.is_empty() || sdu.len() > c.mtu.into() {
            return false;
        }
        c.sdu.clear();
        c.sdu.extend((sdu.len() as u16).to_le_bytes());
        c.sdu.extend(sdu);
        c.at = 0;
        true
    }

    /// [`Event::Closed`] follows, for one that was open
    pub fn close(&mut self, now: Time, key: u16) {
        let Some(i) = self.channels.iter().position(|c| c.key == key) else { return };
        match self.channels[i].state {
            State::Open => self.hang_up(now, i),
            // Its answer is not waited for
            State::Opening(..) => {
                self.channels.remove(i);
            }
            State::Closing(_) => {}
        }
    }

    fn hang_up(&mut self, now: Time, i: usize) {
        let id = self.next_id();
        let c = &mut self.channels[i];
        c.state = State::Closing(now + CLOSE_TIMEOUT);
        c.sdu.clear();
        c.at = 0;
        let (handle, fields) = (c.handle, [c.remote, c.cid]);
        self.signal(handle, &signal(DISCONNECT_REQUEST, id, &fields));
    }

    fn next_id(&mut self) -> u8 {
        self.last_id = self.last_id.checked_add(1).unwrap_or(1);
        self.last_id
    }

    fn signal(&mut self, handle: u16, payload: &[u8]) {
        self.out.push_back(Output::Frame { handle, frame: frame(CID_SIGNALING, payload) });
    }

    fn event(&mut self, e: Event) {
        self.out.push_back(Output::Event(e));
    }

    /// The channel is gone
    fn ended(&mut self, i: usize, failure: OpenFailure) {
        let c = self.channels.remove(i);
        self.event(match c.state {
            State::Opening(..) => Event::Opened { key: c.key, result: Err(failure) },
            State::Open | State::Closing(_) => Event::Closed { key: c.key },
        });
    }

    /// Takes a message of the signaling channel; false: it is about
    /// something else
    pub fn on_signal(&mut self, now: Time, handle: u16, payload: &[u8]) -> bool {
        let [code, id, l0, l1, data @ ..] = payload else { return false };
        if usize::from(u16::from_le_bytes([*l0, *l1])) != data.len() {
            return false;
        }
        let field = |n: usize| data.get(2 * n..2 * n + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
        let opening = |c: &Channel| c.handle == handle && matches!(c.state, State::Opening(_, n) if n == *id);
        match *code {
            CONNECT_RESPONSE => {
                if let Some(i) = self.channels.iter().position(opening) {
                    let whole = data.len() >= 10;
                    self.on_answer(i, whole.then(|| [field(0), field(1), field(2), field(3), field(4)]));
                }
                true
            }
            REJECT => {
                let Some(i) = self.channels.iter().position(opening) else { return false };
                self.ended(i, OpenFailure::Rejected);
                true
            }
            CREDITS => {
                let (cid, more) = (field(0), field(1));
                if let Some(i) = self.channels.iter().position(|c| {
                    c.handle == handle && c.remote == cid && c.state == State::Open && data.len() >= 4 && more > 0
                }) {
                    match self.channels[i].credits.checked_add(more) {
                        Some(all) => self.channels[i].credits = all,
                        // More than there can be: such a channel is closed
                        None => self.hang_up(now, i),
                    }
                }
                true
            }
            DISCONNECT_REQUEST => {
                let (local, remote) = (field(0), field(1));
                let is = |c: &Channel| c.handle == handle && c.cid == local && c.remote == remote;
                let Some(i) = self.channels.iter().position(is).filter(|_| data.len() >= 4) else { return false };
                self.signal(handle, &signal(DISCONNECT_RESPONSE, *id, &[local, remote]));
                self.ended(i, OpenFailure::Rejected);
                true
            }
            DISCONNECT_RESPONSE => {
                let is = |c: &Channel| c.handle == handle && c.cid == field(1) && matches!(c.state, State::Closing(_));
                if let Some(i) = self.channels.iter().position(is).filter(|_| data.len() >= 4) {
                    self.ended(i, OpenFailure::Rejected);
                }
                true
            }
            _ => false,
        }
    }

    /// The device's answer: its channel, sizes, credits and result
    fn on_answer(&mut self, i: usize, answer: Option<[u16; 5]>) {
        let Some([remote, mtu, mps, credits, result]) = answer else { return self.ended(i, OpenFailure::Rejected) };
        if result != 0 {
            return self.ended(i, OpenFailure::Refused(result));
        }
        let handle = self.channels[i].handle;
        let taken = self.channels.iter().any(|c| c.handle == handle && c.remote == remote);
        if !(FIRST_CID..=LAST_CID).contains(&remote) || taken || mtu < MIN_SIZE || mps < MIN_SIZE {
            return self.ended(i, OpenFailure::Rejected);
        }
        let c = &mut self.channels[i];
        (c.remote, c.mtu, c.mps, c.credits, c.state) = (remote, mtu, mps, credits, State::Open);
        let key = c.key;
        self.event(Event::Opened { key, result: Ok(mtu) });
    }

    /// Data of the device is of no use; its credits come back
    pub fn on_data(&mut self, handle: u16, cid: u16) {
        let is = |c: &&Channel| c.handle == handle && c.cid == cid && c.state == State::Open;
        if self.channels.iter().any(|c| is(&c)) {
            let id = self.next_id();
            self.signal(handle, &signal(CREDITS, id, &[cid, 1]));
        }
    }

    pub fn on_link_down(&mut self, handle: u16) {
        while let Some(i) = self.channels.iter().position(|c| c.handle == handle) {
            self.ended(i, OpenFailure::LinkDown);
        }
    }

    /// The next frame of an SDU, on a link `ready` says has room
    pub fn next_data(&mut self, ready: impl Fn(u16) -> bool) -> Option<(u16, Vec<u8>)> {
        let sends = |c: &Channel| c.state == State::Open && c.credits > 0 && c.at < c.sdu.len() && ready(c.handle);
        let i = self.channels.iter().position(sends)?;
        let c = &mut self.channels[i];
        let end = c.sdu.len().min(c.at + usize::from(c.mps));
        let data = frame(c.remote, &c.sdu[c.at..end]);
        c.credits -= 1;
        c.at = end;
        let (handle, key, sent) = (c.handle, c.key, end == c.sdu.len());
        if sent {
            self.event(Event::Sent { key });
        }
        Some((handle, data))
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    pub fn next_timeout(&self) -> Option<Time> {
        let until = |c: &Channel| match c.state {
            State::Opening(t, _) | State::Closing(t) => Some(t),
            State::Open => None,
        };
        self.channels.iter().filter_map(until).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        let late = |c: &Channel| matches!(c.state, State::Opening(t, _) | State::Closing(t) if t <= now);
        while let Some(i) = self.channels.iter().position(late) {
            self.ended(i, OpenFailure::Timeout);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: Time = Time::ZERO;
    const H: u16 = 1;
    /// The channel, by its key and here
    const K: u16 = 7;
    const CID: u16 = 0x40;

    fn sent(c: &mut Coc) -> Vec<u8> {
        match c.next_output() {
            Some(Output::Frame { handle: H, frame }) => {
                assert_eq!(frame[2..4], [5, 0]);
                frame[4..].to_vec()
            }
            o => panic!("{o:?}"),
        }
    }

    fn told(c: &mut Coc) -> Option<Event> {
        match c.next_output() {
            Some(Output::Event(e)) => Some(e),
            None => None,
            o => panic!("{o:?}"),
        }
    }

    /// Open, for SDUs of 100 in frames of 40
    fn open(credits: u16) -> Coc {
        let mut c = Coc::default();
        c.open(T0, K, H, 0x80, true);
        assert_eq!(sent(&mut c), [0x14, 1, 10, 0, 0x80, 0, 0x40, 0, 167, 0, 167, 0, 8, 0]);
        assert!(c.on_signal(T0, H, &signal(CONNECT_RESPONSE, 1, &[0x50, 100, 40, credits, 0])));
        assert_eq!(told(&mut c), Some(Event::Opened { key: K, result: Ok(100) }));
        c
    }

    #[test]
    fn an_sdu_goes_in_frames_as_credits_allow() {
        let mut c = open(2);
        assert!(!c.send(K, &[1; 101]) && !c.send(K, &[]) && !c.send(9, &[1]));
        assert!(c.send(K, &[7; 90]) && !c.send(K, &[7; 90]));
        assert_eq!(c.next_data(|_| false), None);
        let (_, first) = c.next_data(|_| true).unwrap();
        // The frame's length, the channel, the SDU's length
        assert_eq!((first.len(), &first[..7]), (44, &[40, 0, 0x50, 0, 90, 0, 7][..]));
        assert_eq!(c.next_data(|_| true).unwrap().1.len(), 44);
        assert_eq!((c.next_data(|_| true), told(&mut c)), (None, None));
        assert!(c.on_signal(T0, H, &signal(CREDITS, 3, &[0x50, 1])));
        assert_eq!(c.next_data(|_| true).unwrap().1.len(), 4 + 12);
        assert_eq!(told(&mut c), Some(Event::Sent { key: K }));
        assert!(c.send(K, &[1]));
        // What it sends itself is dropped
        c.on_data(H, CID);
        assert_eq!(sent(&mut c), [0x16, 2, 4, 0, 0x40, 0, 1, 0]);
    }

    #[test]
    fn either_side_closes_it() {
        let mut c = open(1);
        c.close(T0, K);
        assert_eq!(sent(&mut c), [6, 2, 4, 0, 0x50, 0, 0x40, 0]);
        assert!(!c.send(K, &[1]));
        assert!(c.on_signal(T0, H, &signal(DISCONNECT_RESPONSE, 2, &[0x50, CID])));
        assert_eq!(told(&mut c), Some(Event::Closed { key: K }));

        let mut c = open(1);
        // Another channel is somebody else's
        assert!(!c.on_signal(T0, H, &signal(DISCONNECT_REQUEST, 9, &[CID, 0x51])));
        assert!(c.on_signal(T0, H, &signal(DISCONNECT_REQUEST, 9, &[CID, 0x50])));
        assert_eq!(sent(&mut c), [7, 9, 4, 0, 0x40, 0, 0x50, 0]);
        assert_eq!(told(&mut c), Some(Event::Closed { key: K }));

        let mut c = open(1);
        c.close(T0, K);
        sent(&mut c);
        c.on_timeout(c.next_timeout().unwrap());
        assert_eq!(told(&mut c), Some(Event::Closed { key: K }));

        let mut c = open(1);
        c.on_link_down(H);
        assert_eq!((told(&mut c), c.next_timeout()), (Some(Event::Closed { key: K }), None));

        // More credits than there can be
        let mut c = open(2);
        c.on_signal(T0, H, &signal(CREDITS, 3, &[0x50, 0xFFFF]));
        assert_eq!(sent(&mut c)[0], DISCONNECT_REQUEST);
    }

    #[test]
    fn a_channel_that_does_not_open() {
        let fails = |answer: &[u8]| {
            let mut c = Coc::default();
            c.open(T0, K, H, 0x80, true);
            sent(&mut c);
            if answer.is_empty() {
                c.on_timeout(T0 + OPEN_TIMEOUT);
            } else {
                assert!(c.on_signal(T0, H, answer));
            }
            match told(&mut c) {
                Some(Event::Opened { key: K, result: Err(e) }) => e,
                e => panic!("{e:?}"),
            }
        };
        assert_eq!(fails(&[]), OpenFailure::Timeout);
        assert_eq!(fails(&signal(CONNECT_RESPONSE, 1, &[0, 0, 0, 0, 5])), OpenFailure::Refused(5));
        assert_eq!(fails(&signal(REJECT, 1, &[0])), OpenFailure::Rejected);
        // Cut short, a fixed channel, sizes too small
        assert_eq!(fails(&signal(CONNECT_RESPONSE, 1, &[0x50, 100])), OpenFailure::Rejected);
        assert_eq!(fails(&signal(CONNECT_RESPONSE, 1, &[4, 100, 100, 1, 0])), OpenFailure::Rejected);
        assert_eq!(fails(&signal(CONNECT_RESPONSE, 1, &[0x50, 22, 100, 1, 0])), OpenFailure::Rejected);
        assert_eq!(fails(&signal(CONNECT_RESPONSE, 1, &[0x50, 100, 0, 1, 0])), OpenFailure::Rejected);

        let mut c = Coc::default();
        c.open(T0, K, H, 0x80, false);
        assert_eq!(told(&mut c), Some(Event::Opened { key: K, result: Err(OpenFailure::LinkDown) }));
        for _ in FIRST_CID..=LAST_CID {
            c.open(T0, K, H, 0x80, true);
            sent(&mut c);
        }
        c.open(T0, K, H, 0x80, true);
        assert_eq!(told(&mut c), Some(Event::Opened { key: K, result: Err(OpenFailure::NoRoom) }));
    }

    #[test]
    fn nonsense_changes_nothing() {
        let mut c = open(1);
        for p in
            [&[][..], &[0x16], &[0x16, 1, 4, 0, 0x50], &[0x16, 1, 2, 0, 0x50, 0], &[0x07, 1, 0, 0], &[0x15, 1, 0, 0]]
        {
            c.on_signal(T0, H, p);
            assert_eq!(c.next_output(), None, "{p:02X?}");
        }
        // Not one of its own
        assert!(!c.on_signal(T0, H, &[0x12, 1, 0, 0]) && !c.on_signal(T0, H, &signal(REJECT, 1, &[0])));
        assert!(c.send(K, &[1]));
    }
}
