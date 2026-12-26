//! LE connections: data, parameters, packet lengths and PHYs, and what the
//! other end is (7.8.18 to 7.8.21, 7.8.31 to 7.8.34, 7.8.47 to 7.8.49).

use super::encryption::Encrypting;
use super::{Controller, LONGEST, LeTimer, PHYS, SHORTEST};
use crate::codes::{error, event, le_event};
use crate::commands as cmd;
use crate::controller::Timer;
use crate::message::{AclFrame, Ll, Outgoing};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Fault, LeAddr, Message, Role, Time, What};

/// How long a procedure can take (Vol 6 Part B, 5.2)
pub const PROCEDURE_TIMEOUT: Time = Time::from_secs(40);

/// What the two ends agreed on
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeParameters {
    /// In units of 1.25 ms
    pub interval: u16,
    /// Connection events the peripheral may skip
    pub latency: u16,
    /// In units of 10 ms
    pub timeout: u16,
}

impl LeParameters {
    pub fn supervision(&self) -> Time {
        Time::from_millis(10) * u32::from(self.timeout)
    }

    /// The shortest interval, and the parameters with the longest one, as
    /// commands have them; the connection event lengths follow. None: out of
    /// range.
    pub(super) fn read(r: &mut Reader<'_>) -> Option<(u16, LeParameters)> {
        let (shortest, interval, latency, timeout) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?);
        let _event_lengths = (r.u16()?, r.u16()?);
        let in_range = 6 <= shortest && shortest <= interval && interval <= 0x0C80;
        let in_range = in_range && latency <= 0x01F3 && (0x0A..=0x0C80).contains(&timeout);
        // The timeout is longer than twice the time between two events
        let longest_silence = Time::from_micros(1250) * u32::from(interval) * (1 + u32::from(latency)) * 2;
        let parameters = LeParameters { interval, latency, timeout };
        (in_range && parameters.supervision() > longest_silence).then_some((shortest, parameters))
    }

    pub(super) fn params(&self, params: Params) -> Params {
        params.u16(self.interval).u16(self.latency).u16(self.timeout)
    }
}

/// µs a packet with so many bytes takes on the 1M PHY
pub fn air_time(octets: u16) -> u16 {
    (octets + 14) * 8
}

/// The bytes and the time of the longest packet, as commands have them
pub fn data_length(r: &mut Reader<'_>) -> Option<(u16, u16)> {
    let octets = r.u16().filter(|o| (SHORTEST..=LONGEST).contains(o))?;
    let time = r.u16().filter(|t| (air_time(SHORTEST)..=0x4290).contains(t))?;
    Some((octets, time))
}

/// The PHYs a host wants to send and receive on
pub fn phys(r: &mut Reader<'_>) -> Option<Result<(u8, u8), u8>> {
    let (any, tx, rx) = (r.u8()?, r.u8()?, r.u8()?);
    // Bits 0 and 1: no preference for the one or the other
    let tx = if any & 1 != 0 { PHYS } else { tx };
    let rx = if any & 2 != 0 { PHYS } else { rx };
    if tx == 0 || rx == 0 {
        return None;
    }
    Some(if (tx | rx) & !PHYS != 0 { Err(error::UNSUPPORTED_PARAMETER) } else { Ok((tx, rx)) })
}

/// An LE connection as it looks from outside
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeLinkState {
    /// The controller at the other end
    pub peer: BdAddr,
    /// The address its host is known by
    pub address: LeAddr,
    pub handle: u16,
    pub role: Role,
    pub parameters: LeParameters,
    pub encrypted: bool,
    /// Buffers its packets take up
    pub buffers_used: usize,
}

pub struct LeLink {
    /// Tells it from a later one with the same peer
    pub id: u64,
    pub handle: u16,
    pub role: Role,
    pub peer: LeAddr,
    parameters: LeParameters,
    /// Frames that take up a buffer
    waiting: Vec<u64>,
    /// The key in force
    pub key: Option<[u8; 16]>,
    pub encrypting: Option<Encrypting>,
    /// The peripheral asked for other parameters
    asking: Option<u64>,
    /// Bytes in the longest packet sent and received
    octets: (u16, u16),
    /// 1 or 2: the PHY it sends and receives on
    phys: (u8, u8),
}

impl LeLink {
    pub fn new(id: u64, handle: u16, role: Role, peer: LeAddr, parameters: LeParameters) -> LeLink {
        LeLink {
            id,
            handle,
            role,
            peer,
            parameters,
            waiting: Vec::new(),
            key: None,
            encrypting: None,
            asking: None,
            octets: (SHORTEST, SHORTEST),
            phys: (1, 1),
        }
    }

    pub fn buffers_used(&self) -> usize {
        self.waiting.len()
    }

    pub fn waits_for(&self, id: u64) -> bool {
        self.asking == Some(id) || self.encrypting.as_ref().is_some_and(|e| e.id == id)
    }
}

/// The faster PHY of those both ends want; with none, it stays as it is
fn choose(wanted: u8, now: u8) -> u8 {
    match wanted & PHYS {
        0 => now,
        1 => 1,
        _ => 2,
    }
}

impl Controller {
    pub fn le_links(&self) -> impl Iterator<Item = LeLinkState> {
        self.le.links.iter().map(|(&peer, l)| LeLinkState {
            peer,
            address: l.peer,
            handle: l.handle,
            role: l.role,
            parameters: l.parameters,
            encrypted: l.key.is_some(),
            buffers_used: l.waiting.len(),
        })
    }

    pub(in crate::controller) fn le_peer_of(&self, handle: u16) -> Option<BdAddr> {
        self.le.links.iter().find(|(_, l)| l.handle == handle).map(|(&peer, _)| peer)
    }

    pub(super) fn le_link(&mut self, peer: BdAddr) -> &mut LeLink {
        self.le.links.get_mut(&peer).expect("the connection was found by its handle or its message")
    }

    /// The peer behind a handle; without one, the command is refused
    pub(super) fn le_peer_or_refuse(&mut self, opcode: u16, handle: u16) -> Option<BdAddr> {
        let peer = self.le_peer_of(handle);
        if peer.is_none() {
            self.unknown_handle(opcode, handle);
        }
        peer
    }

    /// A timer for what waits for the peer; its number
    pub(super) fn start_procedure(&mut self, peer: BdAddr) -> u64 {
        let id = self.next_count();
        self.start_timer(PROCEDURE_TIMEOUT, Timer::Le(LeTimer::Unanswered { peer, id }));
        id
    }

    // --- Data

    pub(in crate::controller) fn on_le_acl_from_host(&mut self, peer: BdAddr, first: bool, data: &[u8]) {
        let sequence = self.next_count();
        self.le_link(peer).waiting.push(sequence);
        self.send(peer, Message::LeAcl(AclFrame { sequence, first, data: data.to_vec() }));
    }

    pub(super) fn on_le_frame(&mut self, from: BdAddr, frame: &AclFrame) {
        self.send(from, Message::LeAclTaken { sequence: frame.sequence });
        let handle = self.le_link(from).handle;
        self.frame_to_host(handle, frame);
    }

    pub(super) fn on_le_frame_taken(&mut self, from: BdAddr, sequence: u64) {
        let link = self.le_link(from);
        let before = link.waiting.len();
        link.waiting.retain(|&w| w != sequence);
        let (handle, count) = (link.handle, before - link.waiting.len());
        self.completed(handle, count);
    }

    // --- The end

    /// Both ends lose the connection, for the same reason
    pub(super) fn break_le_link(&mut self, peer: BdAddr, reason: u8) {
        self.drop_le_link(peer, reason);
        self.send(peer, Ll::Lost { reason });
    }

    pub(crate) fn lose_le_link(&mut self, peer: BdAddr) {
        self.drop_le_link(peer, error::CONNECTION_TIMEOUT);
    }

    fn drop_le_link(&mut self, peer: BdAddr, reason: u8) {
        self.drop_streams_of(peer, reason);
        let Some(link) = self.le.links.remove(&peer) else { return };
        self.outgoing.push_back(Outgoing::ForgetLe { peer });
        self.note(What::LeDisconnected { peer, handle: link.handle, reason });
        self.event(event::DISCONNECTION_COMPLETE, Params::new().u8(error::SUCCESS).u16(link.handle).u8(reason));
    }

    // --- Commands

    pub(super) fn le_link_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let handle = r.handle()?;
        // All parameters first: a wrong one comes before a wrong handle
        match opcode {
            cmd::LE_CONNECTION_UPDATE | cmd::LE_CONNECTION_PARAMETER_REPLY => {
                let (shortest, parameters) = LeParameters::read(&mut r)?;
                if let Some(peer) = self.le_peer_or_refuse(opcode, handle) {
                    self.update_command(opcode, peer, shortest, parameters);
                }
            }
            cmd::LE_CONNECTION_PARAMETER_NEGATIVE_REPLY => {
                let reason = r.u8()?;
                if let Some(peer) = self.le_peer_or_refuse(opcode, handle)
                    && self.answers_request(opcode, peer)
                {
                    self.send(peer, Ll::UpdateRejected { reason });
                }
            }
            cmd::LE_SET_DATA_LENGTH => {
                let (octets, _time) = data_length(&mut r)?;
                if let Some(peer) = self.le_peer_or_refuse(opcode, handle) {
                    self.complete(opcode, Params::new().u8(error::SUCCESS).u16(handle));
                    self.send(peer, Ll::Length { octets });
                }
            }
            cmd::LE_SET_PHY => {
                let wanted = phys(&mut r)?;
                let _coding = r.u16()?;
                if let Some(peer) = self.le_peer_or_refuse(opcode, handle) {
                    self.status(opcode, wanted.err().unwrap_or(error::SUCCESS));
                    if let Ok((tx, rx)) = wanted {
                        self.send(peer, Ll::PhyRequest { tx, rx });
                    }
                }
            }
            _ => {
                let Some(peer) = self.le_peer_or_refuse(opcode, handle) else { return Some(()) };
                let (phys, channels) = (self.le_link(peer).phys, self.le.channels);
                let ok = Params::new().u8(error::SUCCESS).u16(handle);
                match opcode {
                    cmd::LE_READ_PHY => self.complete(opcode, ok.u8(phys.0).u8(phys.1)),
                    cmd::LE_READ_CHANNEL_MAP => self.complete(opcode, ok.bytes(&channels)),
                    // Read Remote Features
                    _ => {
                        self.status(opcode, error::SUCCESS);
                        self.send(peer, Ll::FeaturesRequest);
                    }
                }
            }
        }
        Some(())
    }

    fn update_command(&mut self, opcode: u16, peer: BdAddr, interval_min: u16, parameters: LeParameters) {
        if opcode == cmd::LE_CONNECTION_PARAMETER_REPLY {
            if self.answers_request(opcode, peer) {
                self.update(peer, parameters);
            }
            return;
        }
        let link = self.le_link(peer);
        let (role, asking) = (link.role, link.asking.is_some());
        self.status(opcode, if asking { error::COMMAND_DISALLOWED } else { error::SUCCESS });
        if asking {
            return;
        }
        if let Some(Fault::LeUpdateRefused { status }) = self.take_fault(|f| matches!(f, Fault::LeUpdateRefused { .. }))
        {
            self.update_complete(peer, status);
        } else if role == Role::Central {
            self.update(peer, parameters);
        } else {
            let id = self.start_procedure(peer);
            self.le_link(peer).asking = Some(id);
            self.send(peer, Ll::UpdateRequest { interval_min, parameters });
        }
    }

    /// Whether the peripheral waits for this answer; if not, it is refused
    fn answers_request(&mut self, opcode: u16, peer: BdAddr) -> bool {
        let link = self.le_link(peer);
        let asked = link.role == Role::Central && link.asking.take().is_some();
        let handle = link.handle;
        let status = if asked { error::SUCCESS } else { error::COMMAND_DISALLOWED };
        self.complete(opcode, Params::new().u8(status).u16(handle));
        asked
    }

    /// The central puts parameters in force
    fn update(&mut self, peer: BdAddr, parameters: LeParameters) {
        self.send(peer, Ll::Update(parameters));
        self.set_parameters(peer, parameters);
        self.update_complete(peer, error::SUCCESS);
    }

    fn set_parameters(&mut self, peer: BdAddr, parameters: LeParameters) {
        self.le_link(peer).parameters = parameters;
        self.note(What::LeParameters { peer, parameters });
    }

    fn update_complete(&mut self, peer: BdAddr, status: u8) {
        let link = self.le_link(peer);
        let params = link.parameters.params(Params::new().u8(status).u16(link.handle));
        self.le_event(le_event::CONNECTION_UPDATE_COMPLETE, params);
    }

    /// Reading commands that both transports have
    pub(in crate::controller) fn le_link_reading(&mut self, opcode: u16, peer: BdAddr) {
        let ok = Params::new().u8(error::SUCCESS).u16(self.le_link(peer).handle);
        match opcode {
            cmd::READ_REMOTE_VERSION => {
                self.status(opcode, error::SUCCESS);
                self.send(peer, Ll::VersionRequest);
            }
            cmd::READ_RSSI => {
                let rssi = self.config.le.as_ref().map_or(0, |c| c.rssi);
                self.complete(opcode, ok.u8(rssi as u8));
            }
            cmd::READ_TRANSMIT_POWER_LEVEL => self.complete(opcode, ok.u8(0)),
            // The rest is of BR/EDR
            _ => {
                let handle = self.le_link(peer).handle;
                self.unknown_handle(opcode, handle);
            }
        }
    }

    // --- Messages

    pub(super) fn on_ll(&mut self, from: BdAddr, ll: Ll) {
        let handle = self.le_link(from).handle;
        let ok = Params::new().u8(error::SUCCESS).u16(handle);
        match ll {
            Ll::Terminate { reason } => {
                self.flush_streams_of(from);
                self.send(from, Ll::TerminateTaken);
                self.drop_le_link(from, reason);
            }
            Ll::TerminateTaken => self.drop_le_link(from, error::LOCAL_HOST_TERMINATED),
            Ll::Lost { reason } => self.drop_le_link(from, reason),
            Ll::FeaturesRequest => self.send(from, Ll::Features(self.le_features())),
            Ll::Features(features) => {
                self.le_event(le_event::READ_REMOTE_FEATURES_COMPLETE, ok.bytes(&features));
            }
            Ll::VersionRequest => {
                let (version, company, subversion) = (self.config.version, self.config.company, self.config.subversion);
                self.send(from, Ll::Version { version, company, subversion });
            }
            Ll::Version { version, company, subversion } => {
                let params = ok.u8(version).u16(company).u16(subversion);
                self.event(event::READ_REMOTE_VERSION_COMPLETE, params);
            }
            Ll::Update(parameters) => {
                let link = self.le_link(from);
                let news = link.asking.take().is_some() || link.parameters != parameters;
                self.set_parameters(from, parameters);
                if news {
                    self.update_complete(from, error::SUCCESS);
                }
            }
            Ll::UpdateRequest { interval_min, parameters } => {
                let request = le_event::REMOTE_CONNECTION_PARAMETER_REQUEST;
                if self.hears_le_event(request) {
                    let id = self.start_procedure(from);
                    self.le_link(from).asking = Some(id);
                    self.le_event(request, parameters.params(Params::new().u16(handle).u16(interval_min)));
                } else {
                    self.send(from, Ll::UpdateRejected { reason: error::UNSUPPORTED_REMOTE_FEATURE });
                }
            }
            Ll::UpdateRejected { reason } => {
                self.le_link(from).asking = None;
                self.update_complete(from, reason);
            }
            Ll::Length { octets } => {
                self.send(from, Ll::LengthTaken { octets });
                let sent = self.le_link(from).octets.0;
                self.set_octets(from, (sent, octets));
            }
            Ll::LengthTaken { octets } => {
                let received = self.le_link(from).octets.1;
                self.set_octets(from, (octets, received));
            }
            Ll::PhyRequest { tx, rx } => {
                let (can_send, can_receive) = self.le.default_phys;
                let link = self.le_link(from);
                let before = link.phys;
                link.phys = (choose(can_send & rx, before.0), choose(can_receive & tx, before.1));
                let now = link.phys;
                self.send(from, Ll::Phy { tx: now.1, rx: now.0 });
                if now != before {
                    self.le_event(le_event::PHY_UPDATE_COMPLETE, ok.u8(now.0).u8(now.1));
                }
            }
            Ll::Phy { tx, rx } => {
                self.le_link(from).phys = (tx, rx);
                self.le_event(le_event::PHY_UPDATE_COMPLETE, ok.u8(tx).u8(rx));
            }
            Ll::EncryptionRequest { .. } | Ll::EncryptionStarted | Ll::EncryptionRejected { .. } => {
                self.on_le_encryption_message(from, ll);
            }
            _ => self.on_cis_message(from, ll),
        }
    }

    fn set_octets(&mut self, peer: BdAddr, octets: (u16, u16)) {
        let link = self.le_link(peer);
        let (before, handle) = (std::mem::replace(&mut link.octets, octets), link.handle);
        if before != octets {
            let (tx, rx) = octets;
            let params = Params::new().u16(handle).u16(tx).u16(air_time(tx)).u16(rx).u16(air_time(rx));
            self.le_event(le_event::DATA_LENGTH_CHANGE, params);
        }
    }
}
