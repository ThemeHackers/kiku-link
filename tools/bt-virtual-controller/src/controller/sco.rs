//! Synchronous connections, SCO and eSCO: their setup (7.1.26 to 7.1.28,
//! 7.1.45, 7.1.46), and voice data at the pace of the air (5.4.3, 7.3.36,
//! 7.7.35, 7.7.36).
//!
//! A radio sends in reserved slots, whether the host has data or not. Here
//! each interval carries as many bytes as fit into it, whole packets as the
//! host cut them, and always. Without data from one host, the other one hears
//! nothing. The controllers do not convert between formats: both hosts use
//! the same one.

use std::collections::{BTreeMap, VecDeque};

use super::{Controller, Role, SLOT, Timer};
use crate::codes::{error, event, h4};
use crate::commands as cmd;
use crate::message::{SyncParameters, SyncTerms};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Lmp, Message, Time, What};

/// What voice takes on the air, in bytes a second each way
const VOICE_BANDWIDTH: u32 = 8000;
/// The longest interval of an eSCO connection, in slots
const LONGEST_INTERVAL: u32 = 254;
/// Packet types 6 to 9 say what must not be used, the others what may be
const EXCLUDING: u16 = 0x03C0;
/// A caller this much behind does not catch up in a burst
const STALLED: Time = Time::from_millis(100);

/// The coding on the air, as the events tell it
mod air {
    pub const MU_LAW: u8 = 0;
    pub const A_LAW: u8 = 1;
    pub const CVSD: u8 = 2;
    pub const TRANSPARENT: u8 = 3;
}

/// Coding formats of the enhanced commands (Assigned Numbers, 2.11)
mod coding {
    pub const CVSD: u8 = 2;
    pub const TRANSPARENT: u8 = 3;
    pub const LINEAR_PCM: u8 = 4;
}

struct PacketType {
    /// Its bit in the packet types of the commands
    bit: u16,
    esco: bool,
    /// The most bytes in one
    length: u32,
    /// Slots of one packet each way
    slots: u16,
    /// The LMP features it needs
    features: &'static [u8],
}

const fn packet(bit: u16, esco: bool, length: u32, slots: u16, features: &'static [u8]) -> PacketType {
    PacketType { bit: 1 << bit, esco, length, slots, features }
}

/// The best first: 2-EV3 is what hands-free units use most (HFP 5.7)
const PACKET_TYPES: [PacketType; 10] = [
    packet(6, true, 60, 2, &[45]),
    packet(3, true, 30, 2, &[31]),
    packet(7, true, 90, 2, &[45, 46]),
    packet(5, true, 180, 6, &[33]),
    packet(4, true, 120, 6, &[32]),
    packet(8, true, 360, 6, &[45, 47]),
    packet(9, true, 540, 6, &[45, 46, 47]),
    // HV3, HV2, HV1
    packet(2, false, 30, 2, &[11, 13]),
    packet(1, false, 20, 2, &[11, 12]),
    packet(0, false, 10, 2, &[11]),
];

/// The synchronous connections of a controller: one to a peer at most
#[derive(Default)]
pub struct Sync {
    links: BTreeMap<BdAddr, SyncLink>,
    /// This host asked for one, and what it said of its data
    asked: BTreeMap<BdAddr, Asked>,
    /// A peer asked, and the host has not answered
    requests: BTreeMap<BdAddr, Request>,
}

#[derive(Clone, Copy)]
struct Asked {
    esco: bool,
    air_mode: u8,
    samples: Samples,
}

struct Request {
    id: u64,
    esco: bool,
    air_mode: u8,
    terms: SyncTerms,
}

/// Bytes from the host for each byte on the air: 2 with 16-bit samples
type Samples = u32;

struct SyncLink {
    handle: u16,
    esco: bool,
    air_mode: u8,
    samples: Samples,
    parameters: SyncParameters,
    /// What the host sent, and what waits for its interval
    waiting: VecDeque<Vec<u8>>,
    /// Bytes that fit into the current interval
    credit: usize,
}

impl SyncLink {
    /// Bytes of the host in an interval
    fn budget(&self) -> usize {
        (u32::from(self.parameters.length) * self.samples) as usize
    }
}

/// What a synchronous connection looks like from outside
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncLinkState {
    pub peer: BdAddr,
    pub handle: u16,
    /// eSCO, not SCO
    pub extended: bool,
    /// As in the events: 2 CVSD, 3 transparent
    pub air_mode: u8,
    /// In slots
    pub interval: u16,
    /// Buffers its packets take up
    pub buffers_used: usize,
}

/// What a host wants, from either form of the commands
struct Wish {
    air_mode: u8,
    samples: Samples,
    terms: SyncTerms,
}

/// None: too few parameters
fn wish(r: &mut Reader<'_>) -> Option<Wish> {
    let bandwidth = [r.u32()?, r.u32()?];
    let (latency, voice, effort, types) = (r.u16()?, r.u16()?, r.u8()?, r.u16()?);
    // The voice setting (6.12)
    let air_mode = [air::CVSD, air::MU_LAW, air::A_LAW, air::TRANSPARENT][usize::from(voice & 3)];
    let linear_16_bit = voice & 0x0300 == 0 && voice & 0x0020 != 0;
    let samples = if linear_16_bit && air_mode != air::TRANSPARENT { 2 } else { 1 };
    Some(Wish { air_mode, samples, terms: terms(bandwidth, latency, effort, types) })
}

/// None: too few parameters. An error: what the controller cannot do
fn enhanced_wish(r: &mut Reader<'_>) -> Option<Result<Wish, u8>> {
    let bandwidth = [r.u32()?, r.u32()?];
    let mut format = || r.bytes(5).map(|f| f[0]);
    let on_air = [format()?, format()?];
    let _frame_sizes = [r.u16()?, r.u16()?];
    let _host_bandwidth = [r.u32()?, r.u32()?];
    let mut format = || r.bytes(5).map(|f| f[0]);
    let of_host = [format()?, format()?];
    let sample_bits = [r.u16()?, r.u16()?];
    let _pcm_formats_and_padding = r.bytes(4)?;
    let data_paths = [r.u8()?, r.u8()?];
    let _transport_units = [r.u8()?, r.u8()?];
    let (latency, types, effort) = (r.u16()?, r.u16()?, r.u8()?);
    let (air_mode, samples) = match (on_air, of_host, sample_bits) {
        ([coding::CVSD, coding::CVSD], [coding::LINEAR_PCM, coding::LINEAR_PCM], [16, 16]) => (air::CVSD, 2),
        ([coding::CVSD, coding::CVSD], [coding::CVSD, coding::CVSD], _) => (air::CVSD, 1),
        ([coding::TRANSPARENT, coding::TRANSPARENT], [coding::TRANSPARENT, coding::TRANSPARENT], _) => {
            (air::TRANSPARENT, 1)
        }
        _ => return Some(Err(error::UNSUPPORTED_PARAMETER)),
    };
    // 0: over HCI. There is no other way to its data
    if data_paths != [0, 0] {
        return Some(Err(error::UNSUPPORTED_PARAMETER));
    }
    Some(Ok(Wish { air_mode, samples, terms: terms(bandwidth, latency, effort, types) }))
}

fn terms(bandwidth: [u32; 2], latency_ms: u16, effort: u8, types: u16) -> SyncTerms {
    SyncTerms {
        bandwidth: bandwidth.map(|b| Some(b).filter(|&b| b != u32::MAX)),
        // 8 slots are 5 ms
        latency: Some(latency_ms).filter(|&l| l != u16::MAX).map(|l| (u32::from(l) * 8 / 5) as u16),
        effort: Some(effort).filter(|&e| e != u8::MAX),
        types: types ^ EXCLUDING,
    }
}

impl SyncTerms {
    /// What both agree to
    fn and(&self, other: &SyncTerms) -> SyncTerms {
        let less = |a: Option<u16>, b: Option<u16>| a.into_iter().chain(b).min();
        let bandwidth = [0, 1].map(|i| self.bandwidth[i].or(other.bandwidth[i]));
        SyncTerms {
            bandwidth,
            latency: less(self.latency, other.latency),
            effort: self.effort.into_iter().chain(other.effort).min(),
            types: self.types & other.types,
        }
    }

    /// The best connection of this kind, for a controller with these
    /// features; None: there is none
    fn choose(&self, esco: bool, features: [u8; 8]) -> Option<SyncParameters> {
        let bandwidth = self.bandwidth.map(|b| b.unwrap_or(VOICE_BANDWIDTH));
        // One each way of the same size: nothing here needs another
        if bandwidth[0] != bandwidth[1] || bandwidth[0] == 0 || !esco && bandwidth[0] != VOICE_BANDWIDTH {
            return None;
        }
        let has = |bit: &u8| features[usize::from(bit / 8)] >> (bit % 8) & 1 != 0;
        let usable = |t: &&PacketType| t.esco == esco && self.types & t.bit != 0 && t.features.iter().all(has);
        PACKET_TYPES.iter().filter(usable).find_map(|t| {
            let mut interval = (t.length * 1600 / bandwidth[0]).min(LONGEST_INTERVAL) as u16;
            let window = if esco { t.slots * u16::from(self.effort.unwrap_or(1).min(2)) } else { 0 };
            // The interval and the window it ends with
            if let Some(latency) = self.latency.filter(|_| esco) {
                interval = interval.min(latency.saturating_sub(t.slots + window));
            }
            interval &= !1;
            let length = (u32::from(interval) * bandwidth[0]).div_ceil(1600) as u16;
            (interval >= t.slots + window).then_some(SyncParameters { interval, window, length })
        })
    }
}

fn link_type(esco: bool) -> u8 {
    if esco { 2 } else { 0 }
}

impl Controller {
    pub fn sync_links(&self) -> impl Iterator<Item = SyncLinkState> {
        self.sync.links.iter().map(|(&peer, link)| SyncLinkState {
            peer,
            handle: link.handle,
            extended: link.esco,
            air_mode: link.air_mode,
            interval: link.parameters.interval,
            buffers_used: link.waiting.len(),
        })
    }

    pub(super) fn sync_peer_of(&self, handle: u16) -> Option<BdAddr> {
        self.sync.links.iter().find(|(_, l)| l.handle == handle).map(|(&peer, _)| peer)
    }

    pub(super) fn carries_voice(&self) -> bool {
        !self.sync.links.is_empty()
    }

    pub(super) fn clear_sync(&mut self) {
        self.sync = Sync::default();
    }

    // --- Commands

    pub(super) fn sync_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        match opcode {
            cmd::SETUP_SYNCHRONOUS_CONNECTION | cmd::ENHANCED_SETUP_SYNCHRONOUS_CONNECTION => {
                let handle = r.handle()?;
                let wish = if opcode == cmd::SETUP_SYNCHRONOUS_CONNECTION {
                    Ok(wish(&mut r)?)
                } else {
                    enhanced_wish(&mut r)?
                };
                match wish {
                    Ok(wish) => self.set_up_sync(opcode, handle, wish),
                    Err(status) => self.status(opcode, status),
                }
            }
            cmd::ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST | cmd::ENHANCED_ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST => {
                let peer = r.addr()?;
                let legacy = opcode == cmd::ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST;
                match if legacy { Ok(wish(&mut r)?) } else { enhanced_wish(&mut r)? } {
                    Ok(wish) => self.accept_sync(opcode, peer, wish),
                    Err(status) => self.status(opcode, status),
                }
            }
            _ => {
                // Reject Synchronous Connection Request
                let (peer, reason) = (r.addr()?, r.u8()?);
                let limited = error::REJECTED_LIMITED_RESOURCES..=error::REJECTED_UNACCEPTABLE_ADDRESS;
                if !limited.contains(&reason) {
                    return None;
                }
                let Some(request) = self.sync.requests.remove(&peer) else {
                    self.status(opcode, error::UNKNOWN_CONNECTION);
                    return Some(());
                };
                self.status(opcode, error::SUCCESS);
                self.refuse_sync(peer, &request, reason);
            }
        }
        Some(())
    }

    fn set_up_sync(&mut self, opcode: u16, handle: u16, wish: Wish) {
        if let Some(peer) = self.sync_peer_of(handle) {
            self.change_sync(opcode, peer, &wish);
            return;
        }
        let Some(peer) = self.peer_or_refuse(opcode, handle) else { return };
        let features = self.config.lmp_features();
        // eSCO, if there is a way; then SCO
        let esco = [true, false].into_iter().find(|&esco| wish.terms.choose(esco, features).is_some());
        let status = if self.sync.links.contains_key(&peer) {
            error::SYNCHRONOUS_LIMIT_EXCEEDED
        } else if self.sync.asked.contains_key(&peer) || self.sync.requests.contains_key(&peer) {
            error::COMMAND_DISALLOWED
        } else if esco.is_none() || !self.knows_air_mode(wish.air_mode) {
            error::UNSUPPORTED_PARAMETER
        } else {
            error::SUCCESS
        };
        self.status(opcode, status);
        let Some(esco) = esco.filter(|_| status == error::SUCCESS) else { return };
        let Wish { air_mode, samples, terms } = wish;
        self.sync.asked.insert(peer, Asked { esco, air_mode, samples });
        let class_of_device = self.settings.class_of_device();
        self.send(peer, Lmp::SyncRequest { esco, air_mode, class_of_device, terms });
    }

    fn knows_air_mode(&self, air_mode: u8) -> bool {
        let bit = [14, 15, 16, 19][usize::from(air_mode)];
        self.config.lmp_features()[bit / 8] >> (bit % 8) & 1 != 0
    }

    /// New parameters for a connection that is up: only eSCO has them, and
    /// its data stays as it is
    fn change_sync(&mut self, opcode: u16, peer: BdAddr, wish: &Wish) {
        let features = self.config.lmp_features();
        let link = self.sync.links.get_mut(&peer).expect("found by its handle");
        let same = link.air_mode == wish.air_mode && link.samples == wish.samples;
        let Some(parameters) = wish.terms.choose(true, features).filter(|_| link.esco && same) else {
            self.status(opcode, error::UNSUPPORTED_PARAMETER);
            return;
        };
        self.status(opcode, error::SUCCESS);
        self.send(peer, Lmp::SyncChange(parameters));
    }

    fn accept_sync(&mut self, opcode: u16, peer: BdAddr, wish: Wish) {
        let Some(request) = self.sync.requests.remove(&peer) else {
            self.status(opcode, error::UNKNOWN_CONNECTION);
            return;
        };
        self.status(opcode, error::SUCCESS);
        if wish.air_mode != request.air_mode {
            self.refuse_sync(peer, &request, error::SCO_AIR_MODE_REJECTED);
            return;
        }
        let Some(parameters) = request.terms.and(&wish.terms).choose(request.esco, self.config.lmp_features()) else {
            self.refuse_sync(peer, &request, error::SCO_INTERVAL_REJECTED);
            return;
        };
        self.send(peer, Lmp::SyncAccepted(parameters));
        self.sync_up(peer, Asked { esco: request.esco, air_mode: request.air_mode, samples: wish.samples }, parameters);
    }

    fn refuse_sync(&mut self, peer: BdAddr, request: &Request, reason: u8) {
        self.send(peer, Lmp::SyncRejected { reason });
        self.sync_failed(peer, request.esco, request.air_mode, reason);
    }

    pub(super) fn disconnect_sync(&mut self, opcode: u16, peer: BdAddr, reason: u8) {
        self.status(opcode, error::SUCCESS);
        self.send(peer, Lmp::SyncRemove { reason });
    }

    // --- From the peer

    pub(super) fn on_sync_message(&mut self, from: BdAddr, lmp: Lmp) {
        match lmp {
            Lmp::SyncRequest { esco, air_mode, class_of_device, terms } => {
                self.on_sync_request(from, class_of_device, Request { id: 0, esco, air_mode, terms });
            }
            Lmp::SyncAccepted(parameters) => match self.sync.asked.remove(&from) {
                Some(asked) => self.sync_up(from, asked, parameters),
                None => self.send(from, Lmp::SyncRemove { reason: error::UNKNOWN_CONNECTION }),
            },
            Lmp::SyncRejected { reason } => {
                if let Some(asked) = self.sync.asked.remove(&from) {
                    self.sync_failed(from, asked.esco, asked.air_mode, reason);
                }
            }
            Lmp::SyncChange(parameters) => {
                self.send(from, Lmp::SyncChangeTaken(parameters));
                self.sync_changed(from, parameters);
            }
            Lmp::SyncChangeTaken(parameters) => self.sync_changed(from, parameters),
            Lmp::SyncRemove { reason } => {
                self.send(from, Lmp::SyncRemoveTaken);
                self.drop_sync(from, reason);
            }
            // Sync Remove Taken
            _ => self.drop_sync(from, error::LOCAL_HOST_TERMINATED),
        }
    }

    fn on_sync_request(&mut self, from: BdAddr, class_of_device: u32, mut request: Request) {
        let features = self.config.lmp_features();
        // Both hosts asked: the central's request counts
        let crossed = self.sync.asked.contains_key(&from);
        let refusal = if self.config.sco.is_none() || !self.knows_air_mode(request.air_mode) {
            Some(error::UNSUPPORTED_REMOTE_FEATURE)
        } else if request.terms.choose(request.esco, features).is_none() {
            Some(error::SCO_INTERVAL_REJECTED)
        } else if self.sync.links.contains_key(&from) {
            Some(error::SYNCHRONOUS_LIMIT_EXCEEDED)
        } else if crossed && self.links[&from].role == Role::Central {
            Some(error::LMP_COLLISION)
        } else {
            None
        };
        if let Some(reason) = refusal {
            self.send(from, Lmp::SyncRejected { reason });
            return;
        }
        let id = self.next_count();
        request.id = id;
        let params = Params::new().addr(from).u24(class_of_device).u8(link_type(request.esco));
        self.sync.requests.insert(from, request);
        self.event(event::CONNECTION_REQUEST, params);
        self.start_timer(SLOT * u32::from(self.settings.accept_timeout()), Timer::SyncAcceptTimeout(from, id));
    }

    pub(super) fn sync_accept_timeout(&mut self, peer: BdAddr, id: u64) {
        if self.sync.requests.get(&peer).is_some_and(|r| r.id == id)
            && let Some(request) = self.sync.requests.remove(&peer)
        {
            self.refuse_sync(peer, &request, error::CONNECTION_ACCEPT_TIMEOUT);
        }
    }

    // --- Up and down

    fn sync_complete(&mut self, status: u8, handle: u16, peer: BdAddr, of: (bool, u8), p: SyncParameters) {
        let (esco, air_mode) = of;
        // An SCO connection has none of the numbers
        let SyncParameters { interval, window, length } = if esco { p } else { SyncParameters::default() };
        let params = Params::new().u8(status).u16(handle).addr(peer).u8(link_type(esco));
        let params = params.u8(interval as u8).u8(window as u8).u16(length).u16(length).u8(air_mode);
        self.event(event::SYNCHRONOUS_CONNECTION_COMPLETE, params);
    }

    fn sync_failed(&mut self, peer: BdAddr, esco: bool, air_mode: u8, status: u8) {
        self.sync_complete(status, 0, peer, (esco, air_mode), SyncParameters::default());
    }

    fn sync_up(&mut self, peer: BdAddr, asked: Asked, parameters: SyncParameters) {
        let handle = self.free_handle();
        let Asked { esco, air_mode, samples } = asked;
        let link = SyncLink { handle, esco, air_mode, samples, parameters, waiting: VecDeque::new(), credit: 0 };
        self.sync.links.insert(peer, link);
        self.note(What::SyncUp { peer, handle, extended: esco, air_mode });
        self.sync_complete(error::SUCCESS, handle, peer, (esco, air_mode), parameters);
        self.start_timer(self.sync_slots(parameters.interval), Timer::SyncInterval(handle));
    }

    fn sync_changed(&mut self, peer: BdAddr, parameters: SyncParameters) {
        let Some(link) = self.sync.links.get_mut(&peer) else { return };
        link.parameters = parameters;
        let SyncParameters { interval, window, length } = parameters;
        let params = Params::new().u8(error::SUCCESS).u16(link.handle).u8(interval as u8).u8(window as u8);
        self.event(event::SYNCHRONOUS_CONNECTION_CHANGED, params.u16(length).u16(length));
    }

    fn drop_sync(&mut self, peer: BdAddr, reason: u8) {
        let Some(SyncLink { handle, waiting, .. }) = self.sync.links.remove(&peer) else { return };
        self.counters.sco_dropped += waiting.len() as u64;
        self.timers.retain(|t| !matches!(t.2, Timer::SyncInterval(h) if h == handle));
        self.note(What::SyncDown { peer, handle, reason });
        self.event(event::DISCONNECTION_COMPLETE, Params::new().u8(error::SUCCESS).u16(handle).u8(reason));
    }

    /// The ACL connection goes down, and this one with it
    pub(super) fn drop_sync_of(&mut self, peer: BdAddr, reason: u8) {
        self.sync.requests.remove(&peer);
        if let Some(asked) = self.sync.asked.remove(&peer) {
            self.sync_failed(peer, asked.esco, asked.air_mode, reason);
        }
        self.drop_sync(peer, reason);
    }

    // --- Data

    pub(crate) fn has_sco(&self) -> bool {
        self.config.sco.is_some()
    }

    pub(crate) fn on_sco_from_host(&mut self, packet: &[u8]) {
        let mut r = Reader(packet);
        let (Some(handle), Some(length)) = (r.handle(), r.u8()) else { return };
        let Some(data) = r.bytes(length.into()) else { return };
        let Some((longest, packets)) = self.config.sco else { return };
        self.counters.sco_from_host += 1;
        let Some(peer) = self.sync_peer_of(handle) else {
            // Sent before the host heard of the disconnection
            self.counters.sco_dropped += 1;
            return;
        };
        let waiting = self.sync.links.values().flat_map(|l| &l.waiting);
        let (count, bytes) = waiting.fold((0, 0), |(n, bytes), data| (n + 1, bytes + data.len()));
        let counted = self.settings.sco_flow_control();
        if length > longest || counted && count >= usize::from(packets) {
            self.counters.sco_dropped += 1;
            self.mistake("more voice data than the controller has buffers for");
            // Link type SCO
            self.event(event::DATA_BUFFER_OVERFLOW, Params::new().u8(0));
            return;
        }
        let link = self.sync.links.get_mut(&peer).expect("found above");
        link.waiting.push_back(data.to_vec());
        // A host that is told nothing of the buffers paces itself. By bytes:
        // over USB the packets are shorter
        if !counted && bytes + data.len() > usize::from(longest) * usize::from(packets) {
            link.waiting.pop_front();
            self.counters.sco_dropped += 1;
        }
    }

    /// How long so many slots take by the clock of the voice connections
    fn sync_slots(&self, slots: u16) -> Time {
        (SLOT * u32::from(slots)).div_f64(1.0 + f64::from(self.config.sco_clock_ppm) * 1e-6)
    }

    /// The slots of a connection: what fits goes out
    pub(super) fn sync_interval(&mut self, handle: u16) {
        let Some(peer) = self.sync_peer_of(handle) else { return };
        let link = self.sync.links.get_mut(&peer).expect("found above");
        // A longer packet than fits waits for the next slots, too
        let budget = link.budget();
        link.credit = (link.credit + budget).min((2 * budget).max(link.waiting.front().map_or(0, Vec::len)));
        let mut sent = Vec::new();
        while let Some(data) = link.waiting.pop_front_if(|data| data.len() <= link.credit) {
            link.credit -= data.len();
            sent.push(data);
        }
        if link.waiting.is_empty() {
            // The slots pass without data
            link.credit = 0;
        }
        let slots = link.parameters.interval;
        let interval = self.sync_slots(slots);
        let count = sent.len();
        for data in sent {
            self.send(peer, Message::Sco(data));
        }
        if count > 0 && self.settings.sco_flow_control() {
            self.counters.sco_completed += count as u64;
            let params = Params::new().u8(1).u16(handle).u16(count as u16);
            self.event(event::NUMBER_OF_COMPLETED_PACKETS, params);
        }
        let missed = if self.lag > STALLED { (self.lag.as_nanos() / interval.as_nanos()) as u32 } else { 1 };
        self.start_timer(interval * missed, Timer::SyncInterval(handle));
    }

    pub(super) fn on_sco_data(&mut self, from: BdAddr, data: &[u8]) {
        let Some(link) = self.sync.links.get(&from) else { return };
        self.counters.sco_to_host += 1;
        // Packet status 0: received correctly
        let packet = Params::new().u8(h4::SCO).u16(link.handle).u8(data.len() as u8).bytes(data);
        self.to_host.push_back(packet.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    fn choose(latency: u16, effort: u8, types: u16) -> Option<(bool, u16, u16, u16)> {
        let mut config = Config::new(BdAddr([0; 6]));
        config.sco = Some((60, 8));
        let terms = terms([8000; 2], latency, effort, types);
        let of = |esco| terms.choose(esco, config.lmp_features()).map(|p| (esco, p.interval, p.window, p.length));
        of(true).or(of(false))
    }

    /// The parameter sets of HFP 1.9, 5.7: the interval and the window they
    /// are made for
    #[test]
    fn the_sets_of_the_hands_free_profile_give_their_connections() {
        assert_eq!(choose(12, 2, 0x0388), Some((true, 12, 4, 60)), "S4 and T2: 2-EV3 every 7.5 ms");
        assert_eq!(choose(13, 2, 0x0388), Some((true, 12, 4, 60)), "T2");
        assert_eq!(choose(10, 1, 0x0388), Some((true, 12, 2, 60)), "S3");
        assert_eq!(choose(7, 1, 0x03C8), Some((true, 6, 2, 30)), "S1: EV3 every 3.75 ms");
        assert_eq!(choose(8, 2, 0x03C8), Some((true, 6, 4, 30)), "T1");
        assert_eq!(choose(0xFFFF, 0xFF, 0x03C5), Some((false, 6, 0, 30)), "D1: HV3");
        assert_eq!(choose(0xFFFF, 0xFF, 0x03C1), Some((false, 2, 0, 10)), "D0: HV1");
        assert_eq!(choose(4, 2, 0x03C8), None, "no interval is short enough");
        assert_eq!(choose(12, 2, 0x03C0), None, "every packet type excluded");
    }
}
