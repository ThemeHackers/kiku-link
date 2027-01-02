//! Isochronous channels: groups of connected streams (CIG, CIS), broadcasts
//! (BIG, BIS) with the advertising they are found by, and the data of both.
//!
//! Every call is one step, as in [`crate::le`], and [`Event`] tells how it
//! went. A stream counts as up once its data paths are set up as well. The
//! controller's buffers are shared by all streams: Number Of Completed
//! Packets gives them back, and the streams take turns.
//!
//! When an SDU is due is decided above. One that is given here goes out as
//! soon as the controller has room, so whoever sends counts
//! [`Event::Completed`] and keeps few of them waiting.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::hci::iso::{
    self, BigCreated, BigParams, CigParams, CisEstablished, CisRequest, Direction, Fragment, IsoCommand, IsoHeader,
};
use bt_proto::hci::{Command, Event as HciEvent, LeCommand, LeEvent, opcode, status};

use crate::Time;

/// A device has this long to take a stream
const CREATE_TIMEOUT: Duration = Duration::from_secs(20);
/// The controller tells the end of a stream after at most the supervision
/// timeout of its link
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// The largest SDU there is, and so what is put together of a received one
const MAX_SDU: usize = 4095;
/// SDUs that wait for the controller on one stream. Whoever sends keeps far
/// fewer: more are of no use to anybody.
const MAX_WAITING: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The end of [`Iso::create_group`]: the streams' handles in the order
    /// asked for (HCI status)
    Group { cig_id: u8, result: Result<Vec<u16>, u8> },
    /// The end of [`Iso::remove_group`] (HCI status)
    GroupRemoved { cig_id: u8, status: u8 },
    /// What a stream runs with; [`Event::Stream`] follows
    Established(CisEstablished),
    /// A device wants to send a stream over the link it made to this side:
    /// [`Iso::accept`] or [`Iso::reject`] is waited for
    Asked(CisRequest),
    /// One stream of [`Iso::create_streams`] or [`Iso::accept`] is up, or
    /// failed (HCI status)
    Stream { handle: u16, status: u8 },
    /// A stream that was up ended (HCI reason)
    StreamDown { handle: u16, reason: u8 },
    /// The end of [`Iso::create_broadcast`]: the streams' handles (HCI
    /// status)
    Broadcast { big_handle: u8, result: Result<Vec<u16>, u8> },
    /// A broadcast ended, asked for or not
    BroadcastEnded { big_handle: u8 },
    /// The advertising of a broadcast, or for a device to connect, could not be set up (HCI status)
    AdvertisingFailed { set: u8, status: u8 },
    /// So many SDUs of a stream left the controller
    Completed { handle: u16, sdus: u16 },
    /// A received SDU. Status: 0 valid, 1 possibly invalid, 2 lost.
    Sdu { handle: u16, sequence: u16, status: u8, data: Vec<u8> },
    /// The answer to [`Iso::read_tx_sync`]: sequence number, time stamp and
    /// offset in us (HCI status)
    TxSync { handle: u16, result: Result<(u16, u32, u32), u8> },
    /// The answer to [`Iso::read_link_quality`] (HCI status)
    LinkQuality { handle: u16, result: Result<[u32; 7], u8> },
    /// The answer to [`Iso::read_rssi`]; None: the controller tells none
    Rssi { acl: u16, rssi: Option<i8> },
    /// Who made the controller of an LE link's device
    /// ([`Iso::read_remote_version`]; Bluetooth SIG company ID)
    RemoteCompany { acl: u16, company: u16 },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Command(Command),
    Event(Event),
}

/// The advertising a broadcast is found by
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advertising {
    /// Also the handle of the broadcast on it
    pub set: u8,
    pub sid: u8,
    /// A random address of its own; None: the adapter's
    pub addr: Option<BdAddr>,
    /// In 0.625 ms
    pub interval: (u16, u16),
    /// In 1.25 ms
    pub periodic_interval: (u16, u16),
    pub data: Vec<u8>,
    pub periodic_data: Vec<u8>,
}

/// The advertising a device connects to this side by
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connectable {
    pub set: u8,
    /// A static random address of its own
    pub addr: BdAddr,
    /// In 0.625 ms
    pub interval: (u16, u16),
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// In a group, not connected
    Idle,
    /// Asked for, until then
    Creating(Time),
    /// So many data paths are still to be set up
    Paths(u8),
    Up,
    /// Its end was asked for; until when it may take, and what failed if it
    /// never came up
    Closing(Time, Option<u8>),
}

/// A connected stream or one of a broadcast
#[derive(Debug)]
struct Stream {
    handle: u16,
    /// Its CIG or BIG
    group: u8,
    broadcast: bool,
    /// Of a device's group, not one of this side's: gone once it is down
    accepted: bool,
    state: State,
    /// The LE link it goes with
    acl: u16,
    sends: bool,
    receives: bool,
    /// Packets that wait, and whether each ends an SDU
    waiting: VecDeque<(bool, Vec<u8>)>,
    /// The same of those in the controller
    sent: VecDeque<bool>,
    /// An SDU being put together: number, status, length
    partial: Option<(u16, u8, usize)>,
    received: Vec<u8>,
}

impl Stream {
    fn new(handle: u16, group: u8, broadcast: bool, state: State) -> Stream {
        Stream {
            handle,
            group,
            broadcast,
            accepted: false,
            state,
            acl: 0,
            sends: true,
            receives: false,
            waiting: VecDeque::new(),
            sent: VecDeque::new(),
            partial: None,
            received: Vec::new(),
        }
    }

    /// Whether it is of this group, which this side made
    fn is_of_group(&self, cig_id: u8) -> bool {
        !self.broadcast && !self.accepted && self.group == cig_id
    }
}

#[derive(Debug, Default)]
pub struct Iso {
    /// Of data in one packet, with its SDU header
    packet_len: usize,
    free: u16,
    streams: Vec<Stream>,
    /// What a group being made was asked for with
    groups: Vec<CigParams>,
    /// Broadcasts that failed over a data path, and why
    broken: Vec<(u8, u8)>,
    /// Advertising sets whose failure was told
    failed_sets: Vec<u8>,
    /// Whose turn it is
    turn: usize,
    malformed: u64,
    /// The LE links whose RSSI was asked for
    rssi: Vec<u16>,
    out: VecDeque<Output>,
}

fn command(c: IsoCommand) -> Output {
    Output::Command(Command::Le(LeCommand::Iso(c)))
}

impl Iso {
    /// The controller's buffers
    pub fn on_ready(&mut self, packet_len: u16, packets: u8) {
        *self = Iso { packet_len: packet_len.into(), free: packets.into(), ..Iso::default() };
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    fn send(&mut self, c: IsoCommand) {
        self.out.push_back(command(c));
    }

    fn event(&mut self, e: Event) {
        self.out.push_back(Output::Event(e));
    }

    fn index(&self, handle: u16) -> Option<usize> {
        self.streams.iter().position(|s| s.handle == handle)
    }

    /// Whether a stream has this handle
    pub fn has(&self, handle: u16) -> bool {
        self.index(handle).is_some()
    }

    // ---- connected streams ----

    /// Makes a group: [`Event::Group`] follows
    pub fn create_group(&mut self, params: CigParams) {
        let cig_id = params.cig_id;
        let taken =
            self.groups.iter().any(|g| g.cig_id == cig_id) || self.streams.iter().any(|s| s.is_of_group(cig_id));
        if taken {
            return self.event(Event::Group { cig_id, result: Err(status::CONNECTION_ALREADY_EXISTS) });
        }
        self.groups.push(params.clone());
        self.send(IsoCommand::SetCigParameters(params));
    }

    /// Connects streams of a group, each over its LE link:
    /// [`Event::Stream`] follows for every one
    pub fn create_streams(&mut self, now: Time, streams: Vec<(u16, u16)>) {
        let idle = |h: u16| self.streams.iter().any(|s| s.handle == h && !s.broadcast && s.state == State::Idle);
        let (known, unknown): (Vec<_>, Vec<_>) = streams.into_iter().partition(|s| idle(s.0));
        for (handle, _) in unknown {
            self.event(Event::Stream { handle, status: status::UNKNOWN_CONNECTION });
        }
        for s in &mut self.streams {
            if let Some((_, acl)) = known.iter().find(|k| k.0 == s.handle) {
                (s.acl, s.state) = (*acl, State::Creating(now + CREATE_TIMEOUT));
            }
        }
        if !known.is_empty() {
            self.send(IsoCommand::CreateCis { streams: known });
        }
    }

    /// Takes the stream of [`Event::Asked`], to receive it: [`Event::Stream`]
    /// follows
    pub fn accept(&mut self, now: Time, r: CisRequest) {
        // One of an earlier link whose end was not told
        if let Some(i) = self.index(r.cis_handle) {
            self.clear(i);
            self.streams.remove(i);
        }
        let mut s = Stream::new(r.cis_handle, r.cig_id, false, State::Creating(now + CREATE_TIMEOUT));
        (s.accepted, s.acl, s.sends, s.receives) = (true, r.acl_handle, false, true);
        self.streams.push(s);
        self.send(IsoCommand::AcceptCis { handle: r.cis_handle });
    }

    /// Refuses the stream of [`Event::Asked`]
    pub fn reject(&mut self, handle: u16) {
        self.send(IsoCommand::RejectCis { handle, reason: status::REJECTED_LIMITED_RESOURCES });
    }

    /// Ends a stream: [`Event::StreamDown`] follows, or [`Event::Stream`]
    /// for one that was not up
    pub fn disconnect(&mut self, now: Time, handle: u16) {
        self.close(now, handle, None);
    }

    fn close(&mut self, now: Time, handle: u16, failed: Option<u8>) {
        let Some(s) = self.streams.iter_mut().find(|s| s.handle == handle && !s.broadcast) else { return };
        let failed = match s.state {
            State::Creating(_) | State::Paths(_) => Some(failed.unwrap_or(status::LOCAL_HOST_TERMINATED)),
            State::Up => None,
            State::Idle | State::Closing(..) => return,
        };
        s.state = State::Closing(now + CLOSE_TIMEOUT, failed);
        let reason = status::REMOTE_USER_TERMINATED;
        self.out.push_back(Output::Command(Command::Disconnect { handle, reason }));
    }

    /// Takes a group away whose streams are down: [`Event::GroupRemoved`]
    /// follows
    pub fn remove_group(&mut self, cig_id: u8) {
        self.send(IsoCommand::RemoveCig { cig_id });
    }

    /// The stream is not connected any more: told once
    fn on_down(&mut self, i: usize, reason: u8) {
        let s = &mut self.streams[i];
        let handle = s.handle;
        let failed = match s.state {
            State::Idle => return,
            State::Up | State::Closing(_, None) => None,
            State::Creating(_) | State::Paths(_) => Some(reason.max(1)),
            State::Closing(_, Some(status)) => Some(status),
        };
        s.state = State::Idle;
        let accepted = s.accepted;
        self.clear(i);
        if accepted {
            self.streams.remove(i);
        }
        self.event(match failed {
            Some(status) => Event::Stream { handle, status },
            None => Event::StreamDown { handle, reason },
        });
    }

    /// What the controller had of a stream is gone with it
    fn clear(&mut self, i: usize) {
        let s = &mut self.streams[i];
        self.free += s.sent.len() as u16;
        s.sent.clear();
        s.waiting.clear();
        s.partial = None;
    }

    fn on_established(&mut self, now: Time, e: CisEstablished) {
        let Some(i) = self.index(e.cis_handle) else { return };
        if e.status != status::SUCCESS {
            return self.on_down(i, e.status);
        }
        let s = &mut self.streams[i];
        match s.state {
            State::Creating(_) => {
                let handle = s.handle;
                let paths = [(s.sends, Direction::Input), (s.receives, Direction::Output)];
                s.state = State::Paths(paths.iter().filter(|p| p.0).count() as u8);
                self.event(Event::Established(e));
                for (_, direction) in paths.into_iter().filter(|p| p.0) {
                    self.send(IsoCommand::SetupDataPath { handle, direction });
                }
            }
            // Given up meanwhile; the end asked for then may have missed it
            State::Closing(..) => {}
            _ => {
                let handle = s.handle;
                s.state = State::Creating(now + CREATE_TIMEOUT);
                self.close(now, handle, None);
            }
        }
    }

    fn on_path(&mut self, handle: u16) {
        let Some(s) = self.streams.iter_mut().find(|s| s.handle == handle) else { return };
        let State::Paths(left) = s.state else { return };
        if left > 1 {
            s.state = State::Paths(left - 1);
            return;
        }
        s.state = State::Up;
        let (group, broadcast) = (s.group, s.broadcast);
        if !broadcast {
            return self.event(Event::Stream { handle, status: status::SUCCESS });
        }
        let of_it = || self.streams.iter().filter(|s| s.broadcast && s.group == group);
        if of_it().all(|s| s.state == State::Up) {
            let handles = of_it().map(|s| s.handle).collect();
            self.event(Event::Broadcast { big_handle: group, result: Ok(handles) });
        }
    }

    // ---- broadcasts ----

    /// Sets up the advertising of a broadcast. Only a failure is told
    /// ([`Event::AdvertisingFailed`]).
    pub fn advertise(&mut self, a: Advertising) {
        let set = a.set;
        self.failed_sets.retain(|s| *s != set);
        self.send(IsoCommand::SetAdvertisingParameters {
            set,
            sid: a.sid,
            interval: a.interval,
            random: a.addr.is_some(),
            connectable: false,
        });
        if let Some(addr) = a.addr {
            self.send(IsoCommand::SetAdvertisingAddress { set, addr });
        }
        for part in iso::advertising_parts(&a.data) {
            self.send(IsoCommand::SetAdvertisingData { set, part });
        }
        self.send(IsoCommand::SetPeriodicParameters { set, interval: a.periodic_interval });
        self.set_periodic_data(set, &a.periodic_data);
        self.send(IsoCommand::SetPeriodicEnable { set, on: true });
        self.send(IsoCommand::SetAdvertisingEnable { set, on: true });
    }

    /// Lets a device connect to this side, once: after it has, the
    /// controller stops, and this starts it again. Only a failure is told
    /// ([`Event::AdvertisingFailed`]).
    pub fn advertise_connectable(&mut self, a: Connectable) {
        let Connectable { set, addr, interval, data } = a;
        self.failed_sets.retain(|s| *s != set);
        self.send(IsoCommand::SetAdvertisingParameters { set, sid: 0, interval, random: true, connectable: true });
        self.send(IsoCommand::SetAdvertisingAddress { set, addr });
        for part in iso::advertising_parts(&data) {
            self.send(IsoCommand::SetAdvertisingData { set, part });
        }
        self.send(IsoCommand::SetAdvertisingEnable { set, on: true });
    }

    pub fn stop_connectable(&mut self, set: u8) {
        // As in Iso::stop_advertising
        self.failed_sets.push(set);
        self.send(IsoCommand::SetAdvertisingEnable { set, on: false });
        self.send(IsoCommand::RemoveAdvertisingSet { set });
    }

    /// Replaces the periodic data, also while the advertising runs: it is
    /// taken then if it fits one command
    pub fn set_periodic_data(&mut self, set: u8, data: &[u8]) {
        for part in iso::periodic_parts(data) {
            self.send(IsoCommand::SetPeriodicData { set, part });
        }
    }

    pub fn stop_advertising(&mut self, set: u8) {
        // Its end is asked for: what fails now is told to nobody
        self.failed_sets.push(set);
        self.send(IsoCommand::SetAdvertisingEnable { set, on: false });
        self.send(IsoCommand::SetPeriodicEnable { set, on: false });
        self.send(IsoCommand::RemoveAdvertisingSet { set });
    }

    /// Broadcasts on the advertising set of the same number:
    /// [`Event::Broadcast`] follows
    pub fn create_broadcast(&mut self, params: BigParams) {
        self.send(IsoCommand::CreateBig(params));
    }

    /// [`Event::BroadcastEnded`] follows
    pub fn end_broadcast(&mut self, big_handle: u8) {
        self.send(IsoCommand::TerminateBig { big_handle });
    }

    fn drop_broadcast(&mut self, big_handle: u8) {
        while let Some(i) = self.streams.iter().position(|s| s.broadcast && s.group == big_handle) {
            self.clear(i);
            self.streams.remove(i);
        }
    }

    fn on_broadcast(&mut self, b: BigCreated) {
        if b.status != status::SUCCESS || b.bis_handles.is_empty() {
            let result = Err(b.status.max(1));
            return self.event(Event::Broadcast { big_handle: b.big_handle, result });
        }
        for &handle in &b.bis_handles {
            self.streams.push(Stream::new(handle, b.big_handle, true, State::Paths(1)));
            self.send(IsoCommand::SetupDataPath { handle, direction: Direction::Input });
        }
    }

    fn on_broadcast_ended(&mut self, big_handle: u8) {
        self.drop_broadcast(big_handle);
        if let Some(i) = self.broken.iter().position(|b| b.0 == big_handle) {
            let status = self.broken.remove(i).1;
            self.event(Event::Broadcast { big_handle, result: Err(status) });
        } else {
            self.event(Event::BroadcastEnded { big_handle });
        }
    }

    // ---- readings ----

    pub fn read_tx_sync(&mut self, handle: u16) {
        self.send(IsoCommand::ReadTxSync { handle });
    }

    pub fn read_link_quality(&mut self, handle: u16) {
        self.send(IsoCommand::ReadLinkQuality { handle });
    }

    /// The signal of the LE link the streams run beside
    pub fn read_rssi(&mut self, acl: u16) {
        if !self.rssi.contains(&acl) {
            self.rssi.push(acl);
            let params = acl.to_le_bytes().to_vec();
            self.out.push_back(Output::Command(Command::Raw { opcode: opcode::READ_RSSI, params }));
        }
    }

    pub fn read_remote_version(&mut self, acl: u16) {
        let params = acl.to_le_bytes().to_vec();
        self.out.push_back(Output::Command(Command::Raw { opcode: opcode::READ_REMOTE_VERSION, params }));
    }

    /// What came for [`Iso::read_rssi`]: the handle again, then the value
    fn on_rssi(&mut self, command: &Command, answer: Option<&[u8]>) {
        let Command::Raw { opcode: opcode::READ_RSSI, params } = command else { return };
        let Some(&[a, b]) = params.first_chunk() else { return };
        let acl = u16::from_le_bytes([a, b]);
        if let Some(i) = self.rssi.iter().position(|h| *h == acl) {
            self.rssi.remove(i);
            let rssi = answer.and_then(|v| v.get(2)).map(|v| v.cast_signed());
            self.event(Event::Rssi { acl, rssi });
        }
    }

    // ---- data ----

    /// An SDU for a stream. False: it is not up, or takes no more.
    pub fn send_sdu(&mut self, handle: u16, sequence: u16, sdu: &[u8]) -> bool {
        let first = self.packet_len.saturating_sub(IsoHeader::SDU_SIZE);
        if first == 0 || sdu.len() > MAX_SDU {
            return false;
        }
        let packet_len = self.packet_len;
        let Some(s) = self.streams.iter_mut().find(|s| s.handle == handle && s.state == State::Up && s.sends) else {
            return false;
        };
        if s.waiting.iter().filter(|w| w.0).count() >= MAX_WAITING {
            return false;
        }
        let (head, mut rest) = sdu.split_at(first.min(sdu.len()));
        let fragment = if rest.is_empty() { Fragment::Complete } else { Fragment::First };
        let packet = IsoHeader { handle, fragment }.packet(Some((sequence, sdu.len() as u16)), head);
        s.waiting.push_back((rest.is_empty(), packet));
        while !rest.is_empty() {
            let (part, after) = rest.split_at(packet_len.min(rest.len()));
            let fragment = if after.is_empty() { Fragment::Last } else { Fragment::Continuing };
            s.waiting.push_back((after.is_empty(), IsoHeader { handle, fragment }.packet(None, part)));
            rest = after;
        }
        true
    }

    pub fn has_packet(&self) -> bool {
        self.free > 0 && self.streams.iter().any(|s| !s.waiting.is_empty())
    }

    /// The next data packet, if the controller has room for it
    pub fn next_packet(&mut self) -> Option<Vec<u8>> {
        if self.free == 0 {
            return None;
        }
        let n = self.streams.len();
        let i = (0..n).map(|k| (self.turn + k) % n).find(|&i| !self.streams[i].waiting.is_empty())?;
        let (last, packet) = self.streams[i].waiting.pop_front()?;
        self.streams[i].sent.push_back(last);
        self.free -= 1;
        self.turn = i + 1;
        Some(packet)
    }

    /// Of any handle: those that are no streams change nothing
    pub fn on_completed(&mut self, handle: u16, packets: u16) {
        let Some(s) = self.streams.iter_mut().find(|s| s.handle == handle) else { return };
        // Not more than it has
        let n = s.sent.len().min(packets.into());
        let sdus = s.sent.drain(..n).filter(|last| *last).count() as u16;
        self.free += n as u16;
        if sdus > 0 {
            self.event(Event::Completed { handle, sdus });
        }
    }

    /// A received data packet
    pub fn on_data(&mut self, packet: &[u8]) {
        let Ok((header, sdu, data)) = IsoHeader::parse(packet) else {
            self.malformed += 1;
            return;
        };
        let up = |s: &&mut Stream| s.handle == header.handle && s.receives && s.state == State::Up;
        let Some(s) = self.streams.iter_mut().find(up) else { return };
        if let Some(h) = sdu {
            s.received.clear();
            s.partial = Some((h.sequence, h.status, h.len.into()));
        }
        // The rest of one whose start is missing
        let Some((sequence, status, len)) = s.partial else { return };
        s.received.extend_from_slice(data);
        let ends = matches!(header.fragment, Fragment::Complete | Fragment::Last);
        if s.received.len() > len || (ends && s.received.len() < len) {
            s.partial = None;
            self.malformed += 1;
        } else if ends {
            s.partial = None;
            let data = std::mem::take(&mut s.received);
            self.event(Event::Sdu { handle: header.handle, sequence, status, data });
        }
    }

    /// Data packets nobody could read
    pub fn malformed(&self) -> u64 {
        self.malformed
    }

    // ---- the controller ----

    pub fn on_event(&mut self, now: Time, event: &HciEvent) {
        match event {
            HciEvent::Le(LeEvent::CisEstablished(e)) => self.on_established(now, e.clone()),
            HciEvent::Le(LeEvent::CisRequest(r)) => self.event(Event::Asked(*r)),
            HciEvent::Le(LeEvent::BigCreated(b)) => self.on_broadcast(b.clone()),
            HciEvent::Le(LeEvent::BigTerminated { big_handle, .. }) => self.on_broadcast_ended(*big_handle),
            HciEvent::RemoteVersion { status: status::SUCCESS, handle, company, .. } => {
                self.event(Event::RemoteCompany { acl: *handle, company: *company });
            }
            HciEvent::DisconnectionComplete { status: status::SUCCESS, handle, reason } => {
                if let Some(i) = self.index(*handle) {
                    self.on_down(i, *reason);
                }
            }
            _ => {}
        }
    }

    /// An LE link ended: its streams do too, whether the controller says so
    /// or not
    pub fn on_link_down(&mut self, now: Time, acl: u16) {
        for s in self.streams.iter_mut().filter(|s| !s.broadcast && s.acl == acl) {
            s.state = match s.state {
                State::Creating(_) => State::Creating(now + CLOSE_TIMEOUT),
                State::Paths(_) => State::Closing(now + CLOSE_TIMEOUT, Some(status::CONNECTION_TIMEOUT)),
                State::Up => State::Closing(now + CLOSE_TIMEOUT, None),
                other => other,
            };
        }
    }

    pub fn on_answered(&mut self, command: &Command, answer: &[u8]) {
        self.on_rssi(command, Some(answer));
        let Command::Le(LeCommand::Iso(c)) = command else { return };
        match c {
            IsoCommand::SetCigParameters(p) => {
                self.groups.retain(|g| g.cig_id != p.cig_id);
                let handles = iso::cig_handles(answer).ok().filter(|h| h.len() == p.cis.len());
                let Some(handles) = handles else {
                    self.send(IsoCommand::RemoveCig { cig_id: p.cig_id });
                    return self.event(Event::Group { cig_id: p.cig_id, result: Err(status::UNSPECIFIED_ERROR) });
                };
                for (&handle, c) in handles.iter().zip(&p.cis) {
                    let mut s = Stream::new(handle, p.cig_id, false, State::Idle);
                    (s.sends, s.receives) = (c.max_sdu_c_to_p > 0, c.max_sdu_p_to_c > 0);
                    // One with neither has no data path: it is of no use
                    s.sends |= !s.receives;
                    self.streams.push(s);
                }
                self.event(Event::Group { cig_id: p.cig_id, result: Ok(handles) });
            }
            IsoCommand::RemoveCig { cig_id } => self.group_gone(*cig_id, status::SUCCESS),
            IsoCommand::SetupDataPath { handle, .. } => self.on_path(*handle),
            IsoCommand::ReadTxSync { handle } => {
                let result = iso::tx_sync(answer).map(|(_, s, t, o)| (s, t, o)).map_err(|_| status::UNSPECIFIED_ERROR);
                self.event(Event::TxSync { handle: *handle, result });
            }
            IsoCommand::ReadLinkQuality { handle } => {
                let result = iso::link_quality(answer).map(|q| q.1).map_err(|_| status::UNSPECIFIED_ERROR);
                self.event(Event::LinkQuality { handle: *handle, result });
            }
            _ => {}
        }
    }

    fn group_gone(&mut self, cig_id: u8, status: u8) {
        // One the controller does not know is gone as well
        if status == status::SUCCESS || status == status::UNKNOWN_CONNECTION {
            while let Some(i) = self.streams.iter().position(|s| s.is_of_group(cig_id)) {
                self.clear(i);
                self.streams.remove(i);
            }
        }
        self.event(Event::GroupRemoved { cig_id, status });
    }

    pub fn on_refused(&mut self, now: Time, command: &Command, code: u8) {
        self.on_rssi(command, None);
        if let Command::Disconnect { handle, .. } = command
            && let Some(i) = self.index(*handle)
            // It is down already
            && code == status::UNKNOWN_CONNECTION
        {
            return self.on_down(i, code);
        }
        let Command::Le(LeCommand::Iso(c)) = command else { return };
        match c {
            IsoCommand::SetCigParameters(p) => {
                self.groups.retain(|g| g.cig_id != p.cig_id);
                self.event(Event::Group { cig_id: p.cig_id, result: Err(code) });
            }
            IsoCommand::RemoveCig { cig_id } => self.group_gone(*cig_id, code),
            IsoCommand::CreateCis { streams } => {
                for (handle, _) in streams {
                    if let Some(i) = self.index(*handle) {
                        self.on_down(i, code);
                    }
                }
            }
            IsoCommand::AcceptCis { handle } => {
                if let Some(i) = self.index(*handle) {
                    self.on_down(i, code);
                }
            }
            IsoCommand::SetupDataPath { handle, .. } => {
                let Some(s) = self.streams.iter().find(|s| s.handle == *handle) else { return };
                let (big, broadcast) = (s.group, s.broadcast);
                if !broadcast {
                    self.close(now, *handle, Some(code));
                } else if self.broken.iter().all(|b| b.0 != big) {
                    self.broken.push((big, code));
                    self.end_broadcast(big);
                }
            }
            IsoCommand::CreateBig(p) => {
                self.event(Event::Broadcast { big_handle: p.big_handle, result: Err(code) });
            }
            // It is not there: ended all the same
            IsoCommand::TerminateBig { big_handle } => self.on_broadcast_ended(*big_handle),
            IsoCommand::ReadTxSync { handle } => self.event(Event::TxSync { handle: *handle, result: Err(code) }),
            IsoCommand::ReadLinkQuality { handle } => {
                self.event(Event::LinkQuality { handle: *handle, result: Err(code) });
            }
            IsoCommand::SetAdvertisingAddress { set, .. }
            | IsoCommand::SetAdvertisingParameters { set, .. }
            | IsoCommand::SetAdvertisingData { set, .. }
            | IsoCommand::SetAdvertisingEnable { set, .. }
            | IsoCommand::SetPeriodicParameters { set, .. }
            | IsoCommand::SetPeriodicData { set, .. }
            | IsoCommand::SetPeriodicEnable { set, .. } => {
                if !self.failed_sets.contains(set) {
                    self.failed_sets.push(*set);
                    self.event(Event::AdvertisingFailed { set: *set, status: code });
                }
            }
            IsoCommand::SetHostFeature { .. }
            | IsoCommand::RemoveAdvertisingSet { .. }
            | IsoCommand::RejectCis { .. } => {}
        }
    }

    fn deadline(s: &Stream) -> Option<Time> {
        match s.state {
            State::Creating(t) | State::Closing(t, _) => Some(t),
            State::Idle | State::Paths(_) | State::Up => None,
        }
    }

    pub fn next_timeout(&self) -> Option<Time> {
        self.streams.iter().filter_map(Iso::deadline).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        let due = |s: &Stream| Iso::deadline(s).is_some_and(|t| t <= now);
        // None is due any more after either: it closes, or is down
        while let Some(i) = self.streams.iter().position(due) {
            let s = &self.streams[i];
            match s.state {
                // Told once the controller has given it up as well
                State::Creating(_) => self.close(now, s.handle, Some(status::CONNECTION_TIMEOUT)),
                _ => self.on_down(i, status::CONNECTION_TIMEOUT),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use bt_proto::hci::iso::CisParams;

    use super::*;

    const T0: Time = Time::ZERO;

    fn out(i: &mut Iso) -> Vec<Output> {
        std::iter::from_fn(|| i.next_output()).collect()
    }

    fn events(i: &mut Iso) -> Vec<Event> {
        out(i)
            .into_iter()
            .filter_map(|o| match o {
                Output::Event(e) => Some(e),
                Output::Command(_) => None,
            })
            .collect()
    }

    fn cis(id: u8, down: u16, up: u16) -> CisParams {
        CisParams { cis_id: id, max_sdu_c_to_p: down, max_sdu_p_to_c: up, ..CisParams::default() }
    }

    fn cig() -> CigParams {
        CigParams { cig_id: 1, cis: vec![cis(1, 100, 40), cis(2, 100, 0)], ..CigParams::default() }
    }

    #[test]
    fn the_signal_of_the_link_beside_it() {
        let mut i = Iso::default();
        let c = Command::Raw { opcode: opcode::READ_RSSI, params: vec![1, 0] };
        // Another's reading
        i.on_answered(&c, &[1, 0, 0xC4]);
        assert_eq!(i.next_output(), None);
        for (answer, rssi) in [(&[1, 0, 0xC4][..], Some(-60)), (&[1, 0], None)] {
            i.read_rssi(1);
            i.read_rssi(1);
            assert_eq!((i.next_output(), i.next_output()), (Some(Output::Command(c.clone())), None));
            i.on_answered(&c, answer);
            assert_eq!(i.next_output(), Some(Output::Event(Event::Rssi { acl: 1, rssi })));
        }
        i.on_event(T0, &HciEvent::RemoteVersion { status: 0, handle: 1, lmp: 12, company: 0x1D, subversion: 0 });
        assert_eq!(i.next_output(), Some(Output::Event(Event::RemoteCompany { acl: 1, company: 0x1D })));
        i.read_rssi(1);
        i.on_refused(T0, &c, 0x02);
        i.next_output();
        assert_eq!(i.next_output(), Some(Output::Event(Event::Rssi { acl: 1, rssi: None })));
    }

    fn answered(i: &mut Iso, c: IsoCommand, answer: &[u8]) {
        i.on_answered(&Command::Le(LeCommand::Iso(c)), answer);
    }

    fn refused(i: &mut Iso, c: IsoCommand, code: u8) {
        i.on_refused(T0, &Command::Le(LeCommand::Iso(c)), code);
    }

    fn established(i: &mut Iso, cis_handle: u16, status: u8) {
        let e = CisEstablished { status, cis_handle, ..CisEstablished::default() };
        i.on_event(T0, &HciEvent::Le(LeEvent::CisEstablished(e)));
    }

    fn down(i: &mut Iso, handle: u16) {
        i.on_event(T0, &HciEvent::DisconnectionComplete { status: 0, handle, reason: 0x13 });
    }

    fn path(handle: u16, direction: Direction) -> IsoCommand {
        IsoCommand::SetupDataPath { handle, direction }
    }

    fn grouped() -> Iso {
        let mut i = Iso::default();
        i.on_ready(104, 3);
        i.create_group(cig());
        assert_eq!(out(&mut i), [command(IsoCommand::SetCigParameters(cig()))]);
        answered(&mut i, IsoCommand::SetCigParameters(cig()), &[1, 2, 0x60, 0, 0x61, 0]);
        assert_eq!(out(&mut i), [Output::Event(Event::Group { cig_id: 1, result: Ok(vec![0x60, 0x61]) })]);
        i
    }

    fn creating() -> Iso {
        let mut i = grouped();
        i.create_streams(T0, vec![(0x60, 0x40), (0x61, 0x41)]);
        assert_eq!(out(&mut i), [command(IsoCommand::CreateCis { streams: vec![(0x60, 0x40), (0x61, 0x41)] })]);
        i
    }

    /// Both streams up
    pub(crate) fn up() -> Iso {
        let mut i = creating();
        established(&mut i, 0x60, 0);
        assert_eq!(out(&mut i).len(), 3);
        answered(&mut i, path(0x60, Direction::Input), &[]);
        assert_eq!(out(&mut i), []);
        answered(&mut i, path(0x60, Direction::Output), &[]);
        established(&mut i, 0x61, 0);
        answered(&mut i, path(0x61, Direction::Input), &[]);
        let ends: Vec<_> = events(&mut i).into_iter().filter(|e| matches!(e, Event::Stream { .. })).collect();
        assert_eq!(ends, [Event::Stream { handle: 0x60, status: 0 }, Event::Stream { handle: 0x61, status: 0 }]);
        i
    }

    #[test]
    fn a_group_comes_and_goes() {
        let mut i = up();
        i.create_group(cig());
        assert_eq!(events(&mut i), [Event::Group { cig_id: 1, result: Err(0x0B) }]);
        i.disconnect(T0, 0x60);
        i.disconnect(T0, 0x60);
        assert_eq!(out(&mut i), [Output::Command(Command::Disconnect { handle: 0x60, reason: 0x13 })]);
        down(&mut i, 0x60);
        down(&mut i, 0x60);
        // The device ends the other
        down(&mut i, 0x61);
        let ended = |handle| Event::StreamDown { handle, reason: 0x13 };
        assert_eq!(events(&mut i), [ended(0x60), ended(0x61)]);
        i.remove_group(1);
        answered(&mut i, IsoCommand::RemoveCig { cig_id: 1 }, &[1]);
        assert_eq!(events(&mut i), [Event::GroupRemoved { cig_id: 1, status: 0 }]);
        assert!(!i.has(0x60));
        // The controller refuses one, or answers with too few streams
        i.create_group(cig());
        refused(&mut i, IsoCommand::SetCigParameters(cig()), 0x11);
        assert_eq!(events(&mut i), [Event::Group { cig_id: 1, result: Err(0x11) }]);
        i.create_group(cig());
        answered(&mut i, IsoCommand::SetCigParameters(cig()), &[1, 1, 0x60, 0]);
        assert_eq!(events(&mut i), [Event::Group { cig_id: 1, result: Err(0x1F) }]);
    }

    #[test]
    fn a_stream_fails_in_every_way() {
        let failed = |handle, status| Event::Stream { handle, status };
        let mut i = creating();
        established(&mut i, 0x60, 0x1E);
        assert_eq!(events(&mut i), [failed(0x60, 0x1E)]);
        // Nothing comes of the other: its end is asked for, then assumed
        i.on_timeout(CREATE_TIMEOUT);
        assert_eq!(out(&mut i).len(), 1);
        i.on_timeout(CREATE_TIMEOUT + CLOSE_TIMEOUT);
        assert_eq!(events(&mut i), [failed(0x61, status::CONNECTION_TIMEOUT)]);
        assert_eq!(i.next_timeout(), None);
        let mut i = creating();
        refused(&mut i, IsoCommand::CreateCis { streams: vec![(0x60, 0x40), (0x61, 0x41)] }, 0x0C);
        assert_eq!(events(&mut i), [failed(0x60, 0x0C), failed(0x61, 0x0C)]);
        // No data path
        let mut i = creating();
        established(&mut i, 0x61, 0);
        refused(&mut i, path(0x61, Direction::Input), 0x0C);
        down(&mut i, 0x61);
        assert_eq!(events(&mut i)[1..], [failed(0x61, 0x0C)]);
        // A stream that is no idle one of a group
        i.create_streams(T0, vec![(0x70, 0x40)]);
        assert_eq!(events(&mut i), [failed(0x70, 2)]);
    }

    #[test]
    fn a_devices_stream_is_taken_and_received() {
        // Its numbers may be those of a group of this side
        let asked = CisRequest { acl_handle: 0x42, cis_handle: 0x70, cig_id: 1, cis_id: 1 };
        let ask = HciEvent::Le(LeEvent::CisRequest(asked));
        let accept = || command(IsoCommand::AcceptCis { handle: 0x70 });
        let mut i = up();
        i.on_event(T0, &ask);
        assert_eq!(out(&mut i), [Output::Event(Event::Asked(asked))]);
        i.reject(0x70);
        assert_eq!(out(&mut i), [command(IsoCommand::RejectCis { handle: 0x70, reason: 0x0D })]);
        i.accept(T0, asked);
        assert_eq!(out(&mut i), [accept()]);
        established(&mut i, 0x70, 0);
        assert_eq!(out(&mut i)[1..], [command(path(0x70, Direction::Output))]);
        answered(&mut i, path(0x70, Direction::Output), &[]);
        assert_eq!(events(&mut i), [Event::Stream { handle: 0x70, status: 0 }]);
        i.on_data(&[0x70, 0x20, 6, 0, 1, 0, 2, 0, 7, 8]);
        assert_eq!(events(&mut i), [Event::Sdu { handle: 0x70, sequence: 1, status: 0, data: vec![7, 8] }]);
        assert!(!i.send_sdu(0x70, 0, &[1]));
        // The group of this side goes without it
        answered(&mut i, IsoCommand::RemoveCig { cig_id: 1 }, &[]);
        assert!(i.has(0x70) && !i.has(0x60));
        down(&mut i, 0x70);
        assert_eq!(events(&mut i)[1..], [Event::StreamDown { handle: 0x70, reason: 0x13 }]);
        assert!(!i.has(0x70));
        // The controller refuses, or nothing comes of it
        i.accept(T0, asked);
        refused(&mut i, IsoCommand::AcceptCis { handle: 0x70 }, 0x0C);
        assert_eq!(events(&mut i), [Event::Stream { handle: 0x70, status: 0x0C }]);
        i.accept(T0, asked);
        i.accept(T0, asked);
        assert_eq!(out(&mut i).len(), 2);
        i.on_timeout(CREATE_TIMEOUT);
        i.on_timeout(CREATE_TIMEOUT + CLOSE_TIMEOUT);
        assert_eq!(events(&mut i), [Event::Stream { handle: 0x70, status: status::CONNECTION_TIMEOUT }]);
        assert_eq!((i.next_timeout(), i.has(0x70)), (None, false));
    }

    #[test]
    fn a_stream_ends_with_its_link() {
        let mut i = up();
        i.on_link_down(T0, 0x40);
        assert_eq!(out(&mut i), []);
        i.on_timeout(CLOSE_TIMEOUT);
        assert_eq!(events(&mut i), [Event::StreamDown { handle: 0x60, reason: status::CONNECTION_TIMEOUT }]);
        assert!(i.send_sdu(0x61, 0, &[1]) && !i.send_sdu(0x60, 0, &[1]));
    }

    #[test]
    fn data_waits_for_room_and_the_streams_take_turns() {
        let mut i = up();
        for n in 0..2 {
            assert!(i.send_sdu(0x60, n, &[1; 100]) && i.send_sdu(0x61, n, &[2; 100]));
        }
        let first = i.next_packet().unwrap();
        assert_eq!((first.len(), &first[..8]), (108, &[0x60, 0x20, 104, 0, 0, 0, 100, 0][..]));
        assert_eq!(i.next_packet().unwrap()[0], 0x61);
        assert_eq!(i.next_packet().unwrap()[..6], [0x60, 0x20, 104, 0, 1, 0]);
        // Three buffers
        assert!(!i.has_packet() && i.next_packet().is_none());
        i.on_completed(0x60, 1);
        i.on_completed(0x99, 1);
        assert_eq!(events(&mut i), [Event::Completed { handle: 0x60, sdus: 1 }]);
        assert_eq!(i.next_packet().unwrap()[0], 0x61);
        // More than it has; what a stream had comes back with its end
        i.on_completed(0x61, 9);
        assert_eq!(events(&mut i), [Event::Completed { handle: 0x61, sdus: 2 }]);
        down(&mut i, 0x60);
        assert_eq!(i.free, 3);
    }

    #[test]
    fn a_long_sdu_goes_in_parts_and_counts_once() {
        let mut i = up();
        assert!(i.send_sdu(0x61, 7, &[5; 250]));
        let p: Vec<_> = std::iter::from_fn(|| i.next_packet()).collect();
        assert_eq!(p.iter().map(|p| (p[1] >> 4, p.len())).collect::<Vec<_>>(), [(0, 108), (1, 108), (3, 50)]);
        i.on_completed(0x61, 2);
        assert_eq!(events(&mut i), []);
        i.on_completed(0x61, 1);
        assert_eq!(events(&mut i), [Event::Completed { handle: 0x61, sdus: 1 }]);
        // Nobody waits for ever
        let taken = (0..100).filter(|n| i.send_sdu(0x61, *n, &[1])).count();
        assert_eq!(taken, MAX_WAITING);
        assert!(!i.send_sdu(0x60, 0, &[0; MAX_SDU + 1]));
    }

    #[test]
    fn received_sdus_are_put_together() {
        let mut i = up();
        let packet = |fragment, sdu, data: &[u8]| IsoHeader { handle: 0x60, fragment }.packet(sdu, data);
        i.on_data(&packet(Fragment::Complete, Some((1, 2)), &[7, 8]));
        i.on_data(&packet(Fragment::First, Some((2, 5)), &[1, 2]));
        i.on_data(&packet(Fragment::Continuing, None, &[3, 4]));
        i.on_data(&packet(Fragment::Last, None, &[5]));
        let sdu = |sequence, data: &[u8]| Event::Sdu { handle: 0x60, sequence, status: 0, data: data.to_vec() };
        assert_eq!(events(&mut i), [sdu(1, &[7, 8]), sdu(2, &[1, 2, 3, 4, 5])]);
        // Too long, too short, without a start, cut short, on another stream
        i.on_data(&packet(Fragment::Complete, Some((3, 1)), &[7, 8]));
        i.on_data(&packet(Fragment::Complete, Some((4, 3)), &[7, 8]));
        i.on_data(&packet(Fragment::Last, None, &[5]));
        i.on_data(&[0x60]);
        i.on_data(&IsoHeader { handle: 0x61, fragment: Fragment::Complete }.packet(Some((1, 1)), &[7]));
        assert_eq!(events(&mut i), []);
        assert_eq!(i.malformed(), 3);
    }

    fn big() -> BigParams {
        BigParams { big_handle: 1, num_bis: 2, ..BigParams::default() }
    }

    fn created(i: &mut Iso, status: u8) {
        let b = BigCreated { status, big_handle: 1, bis_handles: vec![0x70, 0x71] };
        i.on_event(T0, &HciEvent::Le(LeEvent::BigCreated(b)));
    }

    #[test]
    fn a_broadcast_comes_and_goes() {
        let mut i = Iso::default();
        i.on_ready(104, 4);
        i.create_broadcast(big());
        created(&mut i, 0);
        assert_eq!(out(&mut i)[1..], [command(path(0x70, Direction::Input)), command(path(0x71, Direction::Input))]);
        answered(&mut i, path(0x70, Direction::Input), &[]);
        assert_eq!(out(&mut i), []);
        answered(&mut i, path(0x71, Direction::Input), &[]);
        assert_eq!(events(&mut i), [Event::Broadcast { big_handle: 1, result: Ok(vec![0x70, 0x71]) }]);
        assert!(i.send_sdu(0x70, 0, &[1]));
        assert!(i.next_packet().is_some());
        i.end_broadcast(1);
        i.on_event(T0, &HciEvent::Le(LeEvent::BigTerminated { big_handle: 1, reason: 0x16 }));
        assert_eq!(events(&mut i), [Event::BroadcastEnded { big_handle: 1 }]);
        assert_eq!((i.free, i.has(0x70)), (4, false));
        // One that is not there
        refused(&mut i, IsoCommand::TerminateBig { big_handle: 1 }, 0x42);
        assert_eq!(events(&mut i), [Event::BroadcastEnded { big_handle: 1 }]);
    }

    #[test]
    fn a_broadcast_fails_as_a_whole() {
        let failed = |code| Event::Broadcast { big_handle: 1, result: Err(code) };
        let mut i = Iso::default();
        i.on_ready(104, 4);
        i.create_broadcast(big());
        refused(&mut i, IsoCommand::CreateBig(big()), 0x0C);
        created(&mut i, 0x0D);
        assert_eq!(events(&mut i), [failed(0x0C), failed(0x0D)]);
        created(&mut i, 0);
        out(&mut i);
        refused(&mut i, path(0x70, Direction::Input), 0x0C);
        refused(&mut i, path(0x71, Direction::Input), 0x0C);
        assert_eq!(out(&mut i), [command(IsoCommand::TerminateBig { big_handle: 1 })]);
        i.on_event(T0, &HciEvent::Le(LeEvent::BigTerminated { big_handle: 1, reason: 0x16 }));
        assert_eq!(events(&mut i), [failed(0x0C)]);
    }

    #[test]
    fn advertising_tells_its_first_failure() {
        let a = Advertising {
            set: 1,
            sid: 2,
            addr: Some(BdAddr([0xC0; 6])),
            interval: (0xA0, 0xF0),
            periodic_interval: (0x50, 0x78),
            data: vec![1],
            periodic_data: vec![2],
        };
        let mut i = Iso::default();
        i.advertise(a);
        let sent = out(&mut i);
        assert_eq!(sent.len(), 7);
        assert_eq!(sent[6], command(IsoCommand::SetAdvertisingEnable { set: 1, on: true }));
        refused(&mut i, IsoCommand::SetPeriodicEnable { set: 1, on: true }, 0x0C);
        refused(&mut i, IsoCommand::SetAdvertisingEnable { set: 1, on: true }, 0x42);
        assert_eq!(events(&mut i), [Event::AdvertisingFailed { set: 1, status: 0x0C }]);
        i.stop_advertising(2);
        refused(&mut i, IsoCommand::SetPeriodicEnable { set: 2, on: false }, 0x42);
        assert_eq!(events(&mut i), []);
    }

    #[test]
    fn readings() {
        let mut i = up();
        i.read_tx_sync(0x60);
        answered(&mut i, IsoCommand::ReadTxSync { handle: 0x60 }, &[0x60, 0, 5, 0, 1, 0, 0, 0, 9, 0, 0]);
        refused(&mut i, IsoCommand::ReadTxSync { handle: 0x60 }, 0x0C);
        answered(&mut i, IsoCommand::ReadLinkQuality { handle: 0x60 }, &[1]);
        assert_eq!(
            events(&mut i),
            [
                Event::TxSync { handle: 0x60, result: Ok((5, 1, 9)) },
                Event::TxSync { handle: 0x60, result: Err(0x0C) },
                Event::LinkQuality { handle: 0x60, result: Err(0x1F) },
            ]
        );
    }
}
