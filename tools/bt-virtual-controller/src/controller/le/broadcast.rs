//! Broadcast isochronous groups: sending one, and synchronizing to one
//! (7.8.103, 7.8.105 to 7.8.107, 7.7.65.27 to 7.7.65.30, 7.7.65.34; Vol 6
//! Part B, 4.4.6). The data paths of their streams are in `iso.rs`, their
//! data in `pacing.rs`.
//!
//! A broadcaster decides everything alone and sends each SDU to whoever
//! listens. Nothing is lost on air, so repetitions are told and not carried
//! out.

use super::iso::{Broadcast, Stream};
use super::{Controller, link};
use crate::codes::{error, le_event};
use crate::commands as cmd;
use crate::message::BigParameters;
use crate::wire::{Params, Reader};
use crate::{BdAddr, Message, Time, What};

/// Streams in a group (7.8.103)
const MOST_STREAMS: u8 = 0x1F;
const LAST_HANDLE: u8 = 0xEF;
/// In units of 1.25 ms: the shortest ISO interval
const SHORTEST_INTERVAL: u32 = 4;
/// µs between two packets (T_MSS)
const SPACE: u32 = 150;
const LONGEST_PDU: u16 = 251;

/// A group this controller sends
pub struct Big {
    /// The advertising set whose periodic advertising tells of it
    set: u8,
    parameters: BigParameters,
    streams: Vec<u16>,
}

/// A group this controller listens to, or waits for
pub struct BigSync {
    sync: u16,
    code: Option<[u8; 16]>,
    /// The streams asked for, by their numbers
    wanted: Vec<u8>,
    /// Who sends it, and its handle there; None: it was not heard yet
    source: Option<(BdAddr, u8)>,
    streams: Vec<u16>,
}

/// LE Create BIG after both handles
struct Request {
    parameters: BigParameters,
    latency: u16,
    retransmissions: u8,
}

fn read_code(r: &mut Reader<'_>) -> Option<Option<[u8; 16]>> {
    let (encrypted, code) = (r.u8().filter(|&e| e <= 1)? != 0, r.array()?);
    Some(encrypted.then_some(code))
}

fn read_request(big: u8, r: &mut Reader<'_>) -> Option<Request> {
    let count = r.u8().filter(|n| (1..=MOST_STREAMS).contains(n))?;
    let sdu_interval = r.u24().filter(|i| (0xFF..=0x0F_FFFF).contains(i))?;
    let max_sdu = r.u16().filter(|s| (1..=0x0FFF).contains(s))?;
    let latency = r.u16().filter(|l| (5..=0x0FA0).contains(l))?;
    let retransmissions = r.u8().filter(|&n| n <= 0x1E)?;
    let phy = match r.u8()? {
        p if p & 2 != 0 => 2,
        p if p & 1 != 0 => 1,
        _ => return None,
    };
    let (_packing, framing) = (r.u8().filter(|&p| p <= 1)?, r.u8().filter(|&f| f <= 1)?);
    let code = read_code(r)?;
    // One SDU in each ISO interval, in as many PDUs as it takes
    let interval = (sdu_interval / 1250).max(SHORTEST_INTERVAL) as u16;
    let max_pdu = max_sdu.min(LONGEST_PDU);
    let burst = max_sdu.div_ceil(LONGEST_PDU).min(7) as u8;
    let repetitions = (retransmissions + 1).min(15).min(31 / burst);
    let sub_events = repetitions * burst;
    let packet = u32::from(link::air_time(max_pdu)) / u32::from(phy) + SPACE;
    let sync_delay = (u32::from(count) * u32::from(sub_events) * packet).min(u32::from(interval) * 1250);
    let parameters = BigParameters {
        big,
        count,
        interval,
        sub_events,
        burst,
        repetitions,
        max_pdu,
        sdu_interval,
        max_sdu,
        phy,
        framing,
        sync_delay,
        code,
    };
    Some(Request { parameters, latency, retransmissions })
}

impl BigParameters {
    /// How it is made up, in the order of the events
    fn write(&self, params: Params) -> Params {
        let params = params.u8(self.sub_events).u8(self.burst);
        // No pre-transmissions
        params.u8(0).u8(self.repetitions).u16(self.max_pdu).u16(self.interval)
    }
}

fn with_handles(params: Params, handles: &[u16]) -> Params {
    handles.iter().fold(params.u8(handles.len() as u8), |p, &h| p.u16(h))
}

fn sync_established(status: u8, big: u8, outcome: Option<(&BigParameters, &[u16])>) -> Params {
    let params = Params::new().u8(status).u8(big);
    match outcome {
        Some((p, handles)) => with_handles(p.write(params.u24(p.transport_latency())), handles),
        None => params.bytes(&[0; 12]),
    }
}

impl Controller {
    pub(super) fn broadcast_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let big = r.u8().filter(|&h| h <= LAST_HANDLE)?;
        match opcode {
            cmd::LE_CREATE_BIG => {
                let set = r.u8()?;
                let request = read_request(big, &mut r)?;
                self.create_group(opcode, set, request);
            }
            cmd::LE_TERMINATE_BIG => {
                let reason = r.u8()?;
                if self.le.bigs.contains_key(&big) {
                    self.status(opcode, error::SUCCESS);
                    self.end_group(big, reason);
                    let params = Params::new().u8(big).u8(error::LOCAL_HOST_TERMINATED);
                    self.le_event(le_event::TERMINATE_BIG_COMPLETE, params);
                } else {
                    self.status(opcode, error::UNKNOWN_ADVERTISING_SET);
                }
            }
            cmd::LE_BIG_CREATE_SYNC => {
                let (sync, code) = (r.u16()?, read_code(&mut r)?);
                let _most_sub_events = r.u8().filter(|&n| n <= 0x1F)?;
                let _timeout = r.u16().filter(|t| (0x000A..=0x4000).contains(t))?;
                let count = r.u8().filter(|n| (1..=MOST_STREAMS).contains(n))?;
                let wanted = r.bytes(count.into())?.to_vec();
                if (1..wanted.len()).any(|i| wanted[..i].contains(&wanted[i])) {
                    return None;
                }
                let status = if self.has_group(big) {
                    error::COMMAND_DISALLOWED
                } else if !self.le.syncs.contains_key(&sync) {
                    error::UNKNOWN_ADVERTISING_SET
                } else {
                    // With the next event of the train that tells of a group
                    self.le.big_syncs.insert(big, BigSync { sync, code, wanted, source: None, streams: Vec::new() });
                    error::SUCCESS
                };
                self.status(opcode, status);
            }
            _ => {
                let known = self.stop_listening(big);
                let status = if known.is_some() { error::SUCCESS } else { error::UNKNOWN_ADVERTISING_SET };
                self.complete(opcode, Params::new().u8(status).u8(big));
                if known.is_some_and(|sync| sync.source.is_none()) {
                    self.join_failed(big, error::CANCELLED_BY_HOST);
                }
            }
        }
        Some(())
    }

    /// Both kinds of groups have handles of one row
    fn has_group(&self, big: u8) -> bool {
        self.le.bigs.contains_key(&big) || self.le.big_syncs.contains_key(&big)
    }

    // --- The broadcaster

    fn create_group(&mut self, opcode: u16, set: u8, request: Request) {
        let Request { parameters: p, latency, retransmissions } = request;
        let status = if !self.le.sets.get(&set).is_some_and(|s| s.train.is_some()) {
            error::UNKNOWN_ADVERTISING_SET
        } else if self.has_group(p.big) || self.le.bigs.values().any(|b| b.set == set) {
            error::COMMAND_DISALLOWED
        } else {
            error::SUCCESS
        };
        self.status(opcode, status);
        if status != error::SUCCESS {
            return;
        }
        let returns = self.config.le.as_ref().map(|c| c.iso_completes_after).unwrap_or_default();
        let mut handles = Vec::new();
        for index in 1..=p.count {
            let handle = self.free_handle();
            let stream = Broadcast { big: p.big, index, from: None };
            let mut stream = Stream::broadcast(stream, p.sdu_interval, latency, p.max_sdu);
            stream.sending.returns = returns.into();
            self.le.streams.insert(handle, stream);
            handles.push(handle);
        }
        self.note(What::BigCreated {
            big: p.big,
            set,
            streams: p.count,
            sdu_interval: Time::from_micros(p.sdu_interval.into()),
            max_sdu: p.max_sdu,
            retransmissions,
            encrypted: p.code.is_some(),
        });
        let params = Params::new().u8(error::SUCCESS).u8(p.big).u24(p.sync_delay).u24(p.transport_latency()).u8(p.phy);
        let params = with_handles(p.write(params), &handles);
        self.le.bigs.insert(p.big, Big { set, parameters: p, streams: handles });
        self.le_event(le_event::CREATE_BIG_COMPLETE, params);
    }

    /// What the periodic advertising of a set tells of its group
    pub(super) fn group_of_set(&self, set: u8) -> Option<BigParameters> {
        self.le.bigs.values().find(|b| b.set == set).map(|b| b.parameters.clone())
    }

    fn end_group(&mut self, big: u8, reason: u8) {
        let Some(group) = self.le.bigs.remove(&big) else { return };
        for handle in group.streams {
            self.flush_sending(handle);
            self.le.streams.remove(&handle);
        }
        self.streams_ended();
        self.send_to_all(Message::BigEnded { big, reason });
        self.note(What::BigEnded { big, reason });
    }

    /// The controller is reset: who listens notices. A real one does at its
    /// timeout.
    pub(super) fn clear_groups(&mut self) {
        for big in std::mem::take(&mut self.le.bigs).into_keys() {
            self.send_to_all(Message::BigEnded { big, reason: error::CONNECTION_TIMEOUT });
        }
    }

    // --- Who listens

    /// Periodic advertising told of a group
    pub(super) fn group_heard(&mut self, sync: u16, from: BdAddr, p: &BigParameters) {
        let params = Params::new().u16(sync).u8(p.count).u8(p.sub_events).u16(p.interval);
        let params = params.u8(p.burst).u8(0).u8(p.repetitions).u16(p.max_pdu).u24(p.sdu_interval).u16(p.max_sdu);
        let params = params.u8(p.phy).u8(p.framing).u8(p.code.is_some().into());
        self.le_event(le_event::BIGINFO_ADVERTISING_REPORT, params);
        let waits = |s: &BigSync| s.sync == sync && s.source.is_none();
        let waiting: Vec<u8> = self.le.big_syncs.iter().filter(|(_, s)| waits(s)).map(|(&b, _)| b).collect();
        for big in waiting {
            self.join_group(big, from, p);
        }
    }

    fn join_group(&mut self, big: u8, from: BdAddr, p: &BigParameters) {
        let sync = self.le.big_syncs.get_mut(&big).expect("the caller found it");
        let status = if sync.wanted.iter().any(|i| !(1..=p.count).contains(i)) {
            error::UNSUPPORTED_PARAMETER
        } else if sync.code.is_some() != p.code.is_some() {
            error::ENCRYPTION_MODE_NOT_ACCEPTABLE
        } else if sync.code != p.code {
            // The real one finds out with the first packets
            error::MIC_FAILURE
        } else {
            error::SUCCESS
        };
        if status != error::SUCCESS {
            self.le.big_syncs.remove(&big);
            self.join_failed(big, status);
            return;
        }
        let mut handles = Vec::new();
        for index in sync.wanted.clone() {
            let handle = self.free_handle();
            let stream = Broadcast { big: p.big, index, from: Some(from) };
            self.le.streams.insert(handle, Stream::broadcast(stream, p.sdu_interval, 0, 0));
            handles.push(handle);
        }
        let sync = self.le.big_syncs.get_mut(&big).expect("found above");
        (sync.source, sync.streams) = (Some((from, p.big)), handles.clone());
        self.le_event(le_event::BIG_SYNC_ESTABLISHED, sync_established(error::SUCCESS, big, Some((p, &handles))));
    }

    fn join_failed(&mut self, big: u8, status: u8) {
        self.le_event(le_event::BIG_SYNC_ESTABLISHED, sync_established(status, big, None));
    }

    fn stop_listening(&mut self, big: u8) -> Option<BigSync> {
        let sync = self.le.big_syncs.remove(&big)?;
        self.le.streams.retain(|h, _| !sync.streams.contains(h));
        Some(sync)
    }

    pub(super) fn on_group_ended(&mut self, from: BdAddr, big: u8, reason: u8) {
        let ended = |s: &BigSync| s.source == Some((from, big));
        let syncs: Vec<u8> = self.le.big_syncs.iter().filter(|(_, s)| ended(s)).map(|(&b, _)| b).collect();
        for sync in syncs {
            self.stop_listening(sync);
            self.le_event(le_event::BIG_SYNC_LOST, Params::new().u8(sync).u8(reason));
        }
    }
}
