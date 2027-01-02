//! Connected isochronous streams: groups, streams, and the data paths of all
//! (7.8.95 to 7.8.103, 7.8.109, 7.8.110, 7.7.65.25, 7.7.65.26; Vol 6 Part G).
//! Their data is in `pacing.rs`, broadcast ones are in `broadcast.rs`.
//!
//! A stream loses nothing on air: retransmissions, sub-events and flush
//! timeouts are told and not carried out.

use super::pacing::{Returns, Sending};
use super::{Controller, LeTimer, link::PROCEDURE_TIMEOUT};
use crate::codes::{error, event, le_event};
use crate::commands as cmd;
use crate::controller::{SLOT, Timer};
use crate::message::{CisParameters, Direction, IsoFrame, Ll, StreamName};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Fault, LeStreamState, Role, Time, What};

/// Streams in a group (7.8.97)
const MOST_STREAMS: u8 = 0x1F;
/// In units of 1.25 ms: the shortest ISO interval
const SHORTEST_INTERVAL: u16 = 4;
const TO_PERIPHERAL: usize = 0;
const TO_CENTRAL: usize = 1;

pub struct Stream {
    kind: Kind,
    /// A data path from the host, and one to it
    paths: [bool; 2],
    pub sending: Sending,
}

pub enum Kind {
    Cis(Cis),
    Bis(Broadcast),
}

/// A stream of a broadcast group
pub struct Broadcast {
    /// The broadcaster's handle of the group
    pub big: u8,
    /// From 1 on
    pub index: u8,
    /// Who sends it; None: this controller
    pub from: Option<BdAddr>,
}

pub struct Cis {
    group: u8,
    id: u8,
    role: Role,
    parameters: CisParameters,
    state: State,
    /// It was up once: its group is what it is
    used: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The central's: without a connection
    Configured,
    /// The peripheral's host is asked, or the peer
    Requested {
        peer: BdAddr,
        attempt: u64,
    },
    /// The peripheral's host agreed
    Accepted {
        peer: BdAddr,
    },
    Up {
        peer: BdAddr,
    },
}

impl State {
    fn peer(self) -> Option<BdAddr> {
        match self {
            State::Configured => None,
            State::Requested { peer, .. } | State::Accepted { peer } | State::Up { peer } => Some(peer),
        }
    }
}

impl Cis {
    /// Which of the two directions this side sends in
    fn sends(&self) -> usize {
        if self.role == Role::Central { TO_PERIPHERAL } else { TO_CENTRAL }
    }

    fn is_up(&self) -> bool {
        matches!(self.state, State::Up { .. })
    }
}

impl Stream {
    fn cis(group: u8, id: u8, role: Role, parameters: CisParameters, state: State) -> Stream {
        let cis = Cis { group, id, role, parameters, state, used: false };
        let sent = cis.parameters.directions[cis.sends()];
        let sending = Sending::new(sent.sdu_interval, sent.latency, sent.max_sdu);
        Stream { kind: Kind::Cis(cis), paths: [false; 2], sending }
    }

    pub fn broadcast(stream: Broadcast, sdu_interval: u32, latency_ms: u16, max_sdu: u16) -> Stream {
        let sending = Sending::new(sdu_interval, latency_ms, max_sdu);
        Stream { kind: Kind::Bis(stream), paths: [false; 2], sending }
    }

    /// Whether data from the host goes anywhere
    pub fn sends(&self) -> bool {
        self.paths[0]
    }

    /// Whom its data goes to; None: whoever hears it
    pub fn to(&self) -> Option<BdAddr> {
        self.as_cis()?.state.peer()
    }

    /// What both ends know it by
    pub fn name(&self) -> StreamName {
        match &self.kind {
            Kind::Cis(cis) => StreamName::Cis { group: cis.group, stream: cis.id },
            Kind::Bis(bis) => StreamName::Bis { big: bis.big, index: bis.index },
        }
    }

    fn as_cis(&self) -> Option<&Cis> {
        match &self.kind {
            Kind::Cis(cis) => Some(cis),
            Kind::Bis(_) => None,
        }
    }

    fn as_cis_mut(&mut self) -> Option<&mut Cis> {
        match &mut self.kind {
            Kind::Cis(cis) => Some(cis),
            Kind::Bis(_) => None,
        }
    }

    /// Whether data can go from the host (0) or to it (1)
    fn carries(&self, direction: usize) -> bool {
        match &self.kind {
            Kind::Cis(cis) => {
                // Data comes in and goes out in opposite directions of the stream
                let carried = if direction == 0 { cis.sends() } else { 1 - cis.sends() };
                cis.is_up() && cis.parameters.directions[carried].burst != 0
            }
            Kind::Bis(bis) => bis.from.is_some() == (direction == 1),
        }
    }

    /// Whether the row of SDU intervals goes on for it
    fn uses_intervals(&self) -> bool {
        match &self.kind {
            Kind::Cis(cis) => cis.is_up(),
            Kind::Bis(bis) => bis.from.is_none(),
        }
    }
}

/// Nothing is told before an attempt has an outcome
fn established(status: u8, handle: u16, p: Option<&CisParameters>) -> Params {
    let params = Params::new().u8(status).u16(handle);
    let Some(p) = p.filter(|_| status == error::SUCCESS) else { return params.bytes(&[0; 25]) };
    let [down, up] = p.directions;
    let params = params.u24(p.sync_delay).u24(p.sync_delay);
    let params = params.u24(p.transport_latency(down)).u24(p.transport_latency(up));
    let params = params.u8(down.phy).u8(up.phy).u8(p.sub_events);
    let params = params.u8(down.burst).u8(up.burst).u8(down.flush_timeout).u8(up.flush_timeout);
    params.u16(down.max_pdu).u16(up.max_pdu).u16(p.interval)
}

/// The fastest PHY of those a host allows; None: there is none
fn phy(allowed: u8) -> Option<Result<u8, u8>> {
    match allowed {
        0 | 8.. => None,
        p if p & 2 != 0 => Some(Ok(2)),
        p if p & 1 != 0 => Some(Ok(1)),
        // Coded alone
        _ => Some(Err(error::UNSUPPORTED_PARAMETER)),
    }
}

/// How often an SDU interval fits into the ISO interval
fn burst(max_sdu: u16, sdu_interval: u32, interval: u16) -> u8 {
    if max_sdu == 0 { 0 } else { (u32::from(interval) * 1250).div_ceil(sdu_interval).min(15) as u8 }
}

/// The streams of a group, each with its number; or why there can be none
type Streams = Result<Vec<(u8, CisParameters)>, u8>;

/// The parameters of LE Set CIG Parameters after the group's number
fn read_group(r: &mut Reader<'_>, completes_after: Time) -> Option<Streams> {
    let mut sdu_interval = || r.u24().filter(|i| (0xFF..=0x0F_FFFF).contains(i));
    let sdu_intervals = [sdu_interval()?, sdu_interval()?];
    let (_accuracy, _packing, _framing) = (r.u8()?, r.u8()?, r.u8()?);
    let mut latency = || r.u16().filter(|l| (5..=0x0FA0).contains(l));
    let latencies = [latency()?, latency()?];
    let count = r.u8().filter(|&n| n <= MOST_STREAMS)?;
    let interval = (sdu_intervals[0].min(sdu_intervals[1]) / 1250).max(SHORTEST_INTERVAL.into()) as u16;
    let mut streams = Vec::new();
    for _ in 0..count {
        let id = r.u8().filter(|&i| i <= 0xEF)?;
        let mut sdu = || r.u16().filter(|&s| s <= 0x0FFF);
        let sdus = [sdu()?, sdu()?];
        let phys = [phy(r.u8()?)?, phy(r.u8()?)?];
        let retransmissions = [r.u8()?, r.u8()?];
        let mut directions = [Direction::default(); 2];
        for (i, d) in directions.iter_mut().enumerate() {
            let phy = match phys[i] {
                Ok(phy) => phy,
                Err(status) => return Some(Err(status)),
            };
            // An SDU whose buffer comes back later was on its way for longer
            let events = completes_after.as_micros().div_ceil(u128::from(interval) * 1250).clamp(1, 255) as u8;
            *d = Direction {
                sdu_interval: sdu_intervals[i],
                latency: latencies[i],
                max_sdu: sdus[i],
                max_pdu: sdus[i].min(251),
                phy,
                burst: burst(sdus[i], sdu_intervals[i], interval),
                flush_timeout: if i == TO_PERIPHERAL { events } else { 1 },
            };
        }
        let sub_events = retransmissions[0].max(retransmissions[1]).saturating_add(1).min(31);
        streams.push((id, CisParameters::new(interval, sub_events, directions)));
    }
    Some(Ok(streams))
}

/// ... of LE Set CIG Parameters Test, which says all of it
fn read_test_group(r: &mut Reader<'_>) -> Option<Streams> {
    let mut sdu_interval = || r.u24().filter(|i| (0xFF..=0x0F_FFFF).contains(i));
    let sdu_intervals = [sdu_interval()?, sdu_interval()?];
    let flush_timeouts = [r.u8().filter(|&f| f > 0)?, r.u8().filter(|&f| f > 0)?];
    let interval = r.u16().filter(|i| (SHORTEST_INTERVAL..=0x0C80).contains(i))?;
    let (_accuracy, _packing, _framing) = (r.u8()?, r.u8()?, r.u8()?);
    let count = r.u8().filter(|&n| n <= MOST_STREAMS)?;
    let mut streams = Vec::new();
    for _ in 0..count {
        let (id, sub_events) = (r.u8().filter(|&i| i <= 0xEF)?, r.u8().filter(|n| (1..=31).contains(n))?);
        let sdus = [r.u16().filter(|&s| s <= 0x0FFF)?, r.u16().filter(|&s| s <= 0x0FFF)?];
        let pdus = [r.u16().filter(|&s| s <= 251)?, r.u16().filter(|&s| s <= 251)?];
        let phys = [phy(r.u8()?)?, phy(r.u8()?)?];
        let bursts = [r.u8().filter(|&b| b <= 15)?, r.u8().filter(|&b| b <= 15)?];
        let mut directions = [Direction::default(); 2];
        for (i, d) in directions.iter_mut().enumerate() {
            let phy = match phys[i] {
                Ok(phy) => phy,
                Err(status) => return Some(Err(status)),
            };
            let latency = Time::from_micros(1250) * u32::from(interval) * u32::from(flush_timeouts[i]);
            *d = Direction {
                sdu_interval: sdu_intervals[i],
                latency: latency.as_micros().div_ceil(1000) as u16,
                max_sdu: sdus[i],
                max_pdu: pdus[i],
                phy,
                burst: bursts[i],
                flush_timeout: flush_timeouts[i],
            };
        }
        streams.push((id, CisParameters::new(interval, sub_events, directions)));
    }
    Some(Ok(streams))
}

impl Controller {
    pub fn le_streams(&self) -> impl Iterator<Item = LeStreamState> {
        self.le.streams.iter().filter_map(|(&handle, s)| {
            let cis = s.as_cis()?;
            Some(LeStreamState {
                handle,
                peer: cis.state.peer(),
                group: cis.group,
                stream: cis.id,
                role: cis.role,
                up: cis.is_up(),
                buffers_used: s.sending.buffers_used(),
            })
        })
    }

    pub(super) fn iso_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        match opcode {
            cmd::LE_SET_CIG_PARAMETERS | cmd::LE_SET_CIG_PARAMETERS_TEST => {
                let group = r.u8().filter(|&g| g <= 0xEF)?;
                let streams = if opcode == cmd::LE_SET_CIG_PARAMETERS {
                    read_group(&mut r, self.config.le.as_ref()?.iso_completes_after)?
                } else {
                    read_test_group(&mut r)?
                };
                self.set_group(opcode, group, streams);
            }
            cmd::LE_CREATE_CIS => {
                let count = r.u8().filter(|n| (1..=MOST_STREAMS).contains(n))?;
                let pairs = (0..count).map(|_| Some((r.handle()?, r.handle()?))).collect::<Option<Vec<_>>>()?;
                self.create_streams(opcode, &pairs);
            }
            cmd::LE_REMOVE_CIG => {
                let group = r.u8()?;
                let handles = self.group(group);
                let busy = handles.iter().any(|&h| self.cis(h).state != State::Configured);
                let status = if handles.is_empty() {
                    error::UNKNOWN_CONNECTION
                } else if busy {
                    error::COMMAND_DISALLOWED
                } else {
                    self.le.streams.retain(|h, _| !handles.contains(h));
                    error::SUCCESS
                };
                self.complete(opcode, Params::new().u8(status).u8(group));
            }
            cmd::LE_ACCEPT_CIS_REQUEST => {
                let handle = r.handle()?;
                let Some(peer) = self.asked_for(opcode, handle) else { return Some(()) };
                self.status(opcode, error::SUCCESS);
                let cis = self.cis(handle);
                cis.state = State::Accepted { peer };
                let (group, stream) = (cis.group, cis.id);
                self.send(peer, Ll::CisAccepted { group, stream });
            }
            cmd::LE_REJECT_CIS_REQUEST => {
                let (handle, reason) = (r.handle()?, r.u8()?);
                let Some(peer) = self.asked_for(opcode, handle) else { return Some(()) };
                self.complete(opcode, Params::new().u8(error::SUCCESS).u16(handle));
                self.reject_stream(handle, peer, reason);
            }
            cmd::LE_SETUP_ISO_DATA_PATH | cmd::LE_REMOVE_ISO_DATA_PATH => {
                let (handle, direction) = (r.handle()?, r.u8()?);
                let status = if opcode == cmd::LE_SETUP_ISO_DATA_PATH {
                    let (id, _codec, _delay, length) = (r.u8()?, r.bytes(5)?, r.u24()?, r.u8()?);
                    let _configuration = r.bytes(length.into())?;
                    self.set_up_path(handle, direction, id)?
                } else {
                    self.remove_paths(handle, direction)?
                };
                self.complete(opcode, Params::new().u8(status).u16(handle));
            }
            cmd::LE_READ_ISO_TX_SYNC => {
                let handle = r.handle()?;
                let known = self.le.streams.get(&handle).map(|s| s.sending.last());
                let status = match known {
                    None => error::UNKNOWN_CONNECTION,
                    Some(None) => error::COMMAND_DISALLOWED,
                    Some(Some(_)) => error::SUCCESS,
                };
                let (sequence, stamp) = known.flatten().unwrap_or_default();
                // Unframed SDUs have no offset
                self.complete(opcode, Params::new().u8(status).u16(handle).u16(sequence).u32(stamp).u24(0));
            }
            _ => {
                // Read ISO Link Quality: nothing is ever lost or sent again
                let handle = r.handle()?;
                let known = self.le.streams.contains_key(&handle);
                let status = if known { error::SUCCESS } else { error::UNKNOWN_CONNECTION };
                self.complete(opcode, Params::new().u8(status).u16(handle).bytes(&[0; 28]));
            }
        }
        Some(())
    }

    fn cis(&mut self, handle: u16) -> &mut Cis {
        self.stream_as_cis(handle).expect("the stream was found by its handle or its name")
    }

    fn stream_as_cis(&mut self, handle: u16) -> Option<&mut Cis> {
        self.le.streams.get_mut(&handle)?.as_cis_mut()
    }

    /// The central's streams of a group, in the order they were set
    fn group(&self, group: u8) -> Vec<u16> {
        let of_group = |s: &Stream| s.as_cis().is_some_and(|c| c.role == Role::Central && c.group == group);
        self.le.streams.iter().filter(|(_, s)| of_group(s)).map(|(&h, _)| h).collect()
    }

    fn set_group(&mut self, opcode: u16, group: u8, streams: Streams) {
        let old = self.group(group);
        let used = old.iter().any(|&h| self.cis(h).used);
        let busy = old.iter().any(|&h| self.cis(h).state != State::Configured);
        let refused = |status| Params::new().u8(status).u8(group).u8(0);
        let result = match streams {
            _ if used || busy => refused(error::COMMAND_DISALLOWED),
            Err(status) => refused(status),
            Ok(streams) => {
                let mut handles = Vec::new();
                for (id, parameters) in streams {
                    let known = old.iter().find(|&&h| self.cis(h).id == id);
                    let handle = known.copied().unwrap_or_else(|| self.free_handle());
                    let stream = Stream::cis(group, id, Role::Central, parameters, State::Configured);
                    self.le.streams.insert(handle, stream);
                    handles.push(handle);
                }
                let result = Params::new().u8(error::SUCCESS).u8(group).u8(handles.len() as u8);
                handles.iter().fold(result, |p, &h| p.u16(h))
            }
        };
        self.complete(opcode, result);
    }

    fn create_streams(&mut self, opcode: u16, pairs: &[(u16, u16)]) {
        let mut peers = Vec::new();
        for &(handle, connection) in pairs {
            let state = self.le.streams.get(&handle).and_then(Stream::as_cis).filter(|c| c.role == Role::Central);
            let peer = self.le_peer_of(connection).filter(|p| self.le.links[p].role == Role::Central);
            let status = match (state.map(|c| c.state), peer) {
                (None, _) | (_, None) => error::UNKNOWN_CONNECTION,
                (Some(State::Configured), Some(peer)) => {
                    peers.push(peer);
                    continue;
                }
                (Some(State::Up { .. }), _) => error::CONNECTION_ALREADY_EXISTS,
                _ => error::COMMAND_DISALLOWED,
            };
            self.status(opcode, status);
            return;
        }
        // One command after the other (7.8.99)
        let requested = |c: &Cis| c.role == Role::Central && matches!(c.state, State::Requested { .. });
        if self.le.streams.values().filter_map(Stream::as_cis).any(requested) {
            self.mistake("streams created while others are not up yet");
            self.status(opcode, error::COMMAND_DISALLOWED);
            return;
        }
        self.status(opcode, error::SUCCESS);
        let after = self.config.le.as_ref().map_or(Time::ZERO, |c| c.iso_completes_after);
        for (i, (&(handle, _), peer)) in pairs.iter().zip(peers).enumerate() {
            let i = i as u8;
            if let Some(Fault::LeStreamRefused { status, .. }) =
                self.take_fault(|f| matches!(*f, Fault::LeStreamRefused { stream, .. } if stream == i))
            {
                self.le_event(le_event::CIS_ESTABLISHED, established(status, handle, None));
                continue;
            }
            let withheld = self.take_fault(|f| matches!(*f, Fault::LeStreamNeverCompletes { stream } if stream == i));
            let attempt = self.next_count();
            let stream = self.le.streams.get_mut(&handle).expect("found above");
            stream.sending.returns = if withheld.is_some() { Returns::Never } else { after.into() };
            let cis = self.cis(handle);
            cis.state = State::Requested { peer, attempt };
            let (group, id, parameters) = (cis.group, cis.id, cis.parameters.clone());
            self.send(peer, Ll::CisRequest { group, stream: id, parameters });
            self.start_timer(PROCEDURE_TIMEOUT, Timer::Le(LeTimer::CisUnanswered { handle, attempt }));
        }
    }

    /// The peer behind a stream this host is asked about; without one, the
    /// answer is refused
    fn asked_for(&mut self, opcode: u16, handle: u16) -> Option<BdAddr> {
        match self.le.streams.get(&handle).map(Stream::as_cis) {
            Some(Some(Cis { role: Role::Peripheral, state: State::Requested { peer, .. }, .. })) => Some(*peer),
            Some(_) => {
                self.answer(opcode, error::COMMAND_DISALLOWED);
                None
            }
            None => {
                self.unknown_handle(opcode, handle);
                None
            }
        }
    }

    fn reject_stream(&mut self, handle: u16, peer: BdAddr, reason: u8) {
        let Some(cis) = self.stream_as_cis(handle) else { return };
        let (group, stream) = (cis.group, cis.id);
        self.le.streams.remove(&handle);
        self.send(peer, Ll::CisRejected { group, stream, reason });
    }

    fn set_up_path(&mut self, handle: u16, direction: u8, _id: u8) -> Option<u8> {
        let direction = usize::from(direction).min(2);
        if direction > 1 {
            return None;
        }
        let Some(stream) = self.le.streams.get_mut(&handle) else { return Some(error::UNKNOWN_CONNECTION) };
        Some(if !stream.carries(direction) || stream.paths[direction] {
            error::COMMAND_DISALLOWED
        } else {
            stream.paths[direction] = true;
            error::SUCCESS
        })
    }

    /// `directions`: a bit each
    fn remove_paths(&mut self, handle: u16, directions: u8) -> Option<u8> {
        if !(1..=3).contains(&directions) {
            return None;
        }
        let Some(stream) = self.le.streams.get_mut(&handle) else { return Some(error::UNKNOWN_CONNECTION) };
        let removed = [directions & 1 != 0, directions & 2 != 0];
        if (0..2).any(|i| removed[i] && !stream.paths[i]) {
            return Some(error::COMMAND_DISALLOWED);
        }
        for (path, removed) in stream.paths.iter_mut().zip(removed) {
            *path &= !removed;
        }
        Some(error::SUCCESS)
    }

    // --- The end

    /// Disconnect with the handle of a stream
    pub(in crate::controller) fn disconnect_stream(&mut self, opcode: u16, handle: u16, reason: u8) {
        let Some(cis) = self.stream_as_cis(handle) else {
            // One of a broadcast is no connection
            self.status(opcode, error::UNKNOWN_CONNECTION);
            return;
        };
        let (state, group, stream) = (cis.state, cis.group, cis.id);
        match state {
            State::Configured => self.status(opcode, error::UNKNOWN_CONNECTION),
            State::Up { peer } => {
                self.status(opcode, error::SUCCESS);
                self.flush_sending(handle);
                self.send(peer, Ll::CisTerminate { group, stream, reason });
            }
            State::Requested { peer, .. } if self.cis(handle).role == Role::Central => {
                self.status(opcode, error::SUCCESS);
                self.send(peer, Ll::CisTerminate { group, stream, reason });
                self.stream_failed(handle, error::CANCELLED_BY_HOST);
            }
            State::Requested { .. } | State::Accepted { .. } => self.status(opcode, error::COMMAND_DISALLOWED),
        }
    }

    pub(in crate::controller) fn is_stream(&self, handle: u16) -> bool {
        self.le.streams.contains_key(&handle)
    }

    /// An attempt had no success: the central can try again, the peripheral
    /// forgets the stream
    fn stream_failed(&mut self, handle: u16, status: u8) {
        self.release(handle);
        self.le_event(le_event::CIS_ESTABLISHED, established(status, handle, None));
    }

    /// The handle stays with the central's group
    fn release(&mut self, handle: u16) {
        let Some(cis) = self.stream_as_cis(handle) else { return };
        if cis.role == Role::Peripheral {
            self.le.streams.remove(&handle);
        } else {
            let used = cis.used;
            let fresh = Stream::cis(cis.group, cis.id, cis.role, cis.parameters.clone(), State::Configured);
            self.le.streams.insert(handle, fresh);
            self.cis(handle).used = used;
        }
        self.streams_ended();
    }

    /// The next stream begins a new row of intervals, unless there is another
    pub(super) fn streams_ended(&mut self) {
        if !self.le.streams.values().any(Stream::uses_intervals) {
            self.le.anchor = None;
        }
    }

    fn drop_stream(&mut self, handle: u16, reason: u8) {
        let Some(peer) = self.le.streams.get(&handle).and_then(Stream::to) else { return };
        self.flush_sending(handle);
        self.release(handle);
        self.note(What::LeStreamDown { peer, handle, reason });
        self.event(event::DISCONNECTION_COMPLETE, Params::new().u8(error::SUCCESS).u16(handle).u8(reason));
    }

    /// The connection to `peer` is about to end: its streams have their end
    /// first (Vol 4 Part E, 7.7.5)
    pub(super) fn drop_streams_of(&mut self, peer: BdAddr, reason: u8) {
        for handle in self.streams_of(peer) {
            match self.cis(handle) {
                Cis { state: State::Up { .. }, .. } => self.drop_stream(handle, reason),
                Cis { role: Role::Peripheral, state: State::Requested { .. }, .. } => self.release(handle),
                _ => self.stream_failed(handle, reason),
            }
        }
    }

    /// What still waits goes out before the connection ends
    pub(in crate::controller) fn flush_streams_of(&mut self, peer: BdAddr) {
        for handle in self.streams_of(peer) {
            self.flush_sending(handle);
        }
    }

    fn streams_of(&self, peer: BdAddr) -> Vec<u16> {
        self.le.streams.iter().filter(|(_, s)| s.to() == Some(peer)).map(|(&h, _)| h).collect()
    }

    pub(super) fn cis_unanswered(&mut self, handle: u16, attempt: u64) {
        let Some(&mut Cis { state, role, .. }) = self.stream_as_cis(handle) else { return };
        let State::Requested { peer, attempt: a } = state else { return };
        if a != attempt {
            return;
        }
        if role == Role::Peripheral {
            self.reject_stream(handle, peer, error::CONNECTION_ACCEPT_TIMEOUT);
        } else {
            self.stream_failed(handle, error::LMP_RESPONSE_TIMEOUT);
        }
    }

    // --- The peer's side

    fn stream_with(&self, peer: BdAddr, name: StreamName) -> Option<u16> {
        self.le.streams.iter().find(|(_, s)| s.to() == Some(peer) && s.name() == name).map(|(&h, _)| h)
    }

    pub(super) fn on_cis_message(&mut self, from: BdAddr, ll: Ll) {
        let find = |c: &Controller, group, stream| c.stream_with(from, StreamName::Cis { group, stream });
        match ll {
            Ll::CisRequest { group, stream, parameters } => self.on_cis_request(from, group, stream, parameters),
            Ll::CisAccepted { group, stream } => match find(self, group, stream) {
                Some(handle) => {
                    self.send(from, Ll::CisStarted { group, stream });
                    self.stream_up(handle, from);
                }
                // It gave up meanwhile
                None => self.send(from, Ll::CisTerminate { group, stream, reason: error::CONNECTION_TIMEOUT }),
            },
            Ll::CisRejected { group, stream, reason } => {
                if let Some(handle) = find(self, group, stream) {
                    self.stream_failed(handle, reason);
                }
            }
            Ll::CisStarted { group, stream } => {
                if let Some(handle) = find(self, group, stream) {
                    self.stream_up(handle, from);
                }
            }
            Ll::CisTerminate { group, stream, reason } => {
                let Some(handle) = find(self, group, stream) else { return };
                if self.cis(handle).is_up() {
                    // What it still sends goes before the answer
                    self.flush_sending(handle);
                    self.send(from, Ll::CisTerminateTaken { group, stream });
                    self.drop_stream(handle, reason);
                } else if matches!(self.cis(handle).state, State::Accepted { .. }) {
                    self.stream_failed(handle, reason);
                } else {
                    self.release(handle);
                }
            }
            Ll::CisTerminateTaken { group, stream } => {
                if let Some(handle) = find(self, group, stream) {
                    self.drop_stream(handle, error::LOCAL_HOST_TERMINATED);
                }
            }
            _ => {}
        }
    }

    fn on_cis_request(&mut self, from: BdAddr, group: u8, stream: u8, parameters: CisParameters) {
        let has_iso = self.config.le.as_ref().is_some_and(|c| c.iso_buffers.is_some());
        if !has_iso || !self.le.streams_hosted || !self.hears_le_event(le_event::CIS_REQUEST) {
            self.send(from, Ll::CisRejected { group, stream, reason: error::UNSUPPORTED_REMOTE_FEATURE });
            return;
        }
        let (handle, attempt) = (self.free_handle(), self.next_count());
        let state = State::Requested { peer: from, attempt };
        self.le.streams.insert(handle, Stream::cis(group, stream, Role::Peripheral, parameters, state));
        let connection = self.le_link(from).handle;
        self.le_event(le_event::CIS_REQUEST, Params::new().u16(connection).u16(handle).u8(group).u8(stream));
        let timeout = SLOT * u32::from(self.settings.accept_timeout());
        self.start_timer(timeout, Timer::Le(LeTimer::CisUnanswered { handle, attempt }));
    }

    fn stream_up(&mut self, handle: u16, peer: BdAddr) {
        let cis = self.cis(handle);
        (cis.state, cis.used) = (State::Up { peer }, true);
        let params = established(error::SUCCESS, handle, Some(&cis.parameters));
        let (group, stream) = (cis.group, cis.id);
        self.note(What::LeStreamUp { peer, handle, group, stream });
        let late = self.take_fault(|f| matches!(f, Fault::LeStreamToldLate { .. }));
        if let Some(Fault::LeStreamToldLate { by }) = late {
            self.start_timer(by, Timer::Le(LeTimer::CisTold { handle, params: params.0 }));
        } else {
            self.le_event(le_event::CIS_ESTABLISHED, params);
        }
    }

    /// Unless the stream has ended since
    pub(super) fn cis_told(&mut self, handle: u16, params: Vec<u8>) {
        if self.stream_as_cis(handle).is_some_and(|c| c.is_up()) {
            self.le_event(le_event::CIS_ESTABLISHED, Params(params));
        }
    }

    pub(super) fn on_iso_frame(&mut self, from: BdAddr, frame: &IsoFrame) {
        let handle = self.stream_with(from, frame.stream);
        match handle.filter(|h| self.le.streams[h].paths[1]) {
            Some(handle) => self.sdu_to_host(handle, frame),
            // Nobody listens
            None => self.counters.iso_dropped += 1,
        }
    }

    /// An SDU of a broadcast, which this host may not be interested in
    pub(super) fn on_broadcast(&mut self, sender: BdAddr, frame: &IsoFrame) {
        let takes = |s: &Stream| {
            let heard = matches!(&s.kind, Kind::Bis(Broadcast { from: Some(from), .. }) if *from == sender);
            heard && s.paths[1] && s.name() == frame.stream
        };
        let handles: Vec<u16> = self.le.streams.iter().filter(|(_, s)| takes(s)).map(|(&h, _)| h).collect();
        for handle in handles {
            self.sdu_to_host(handle, frame);
        }
    }
}
