//! LE: what the host sets and reads, and the way to the modules of the rest
//! (Core Vol 4 Part E, 7.8; Vol 6 Part B).
//!
//! Between two controllers there is at most one LE connection. It is apart
//! from their BR/EDR connection, but handles are of one row.

mod addresses;
mod advertising;
mod broadcast;
mod connecting;
mod encryption;
mod iso;
mod link;
mod pacing;
mod periodic;
mod scanning;

use std::collections::BTreeMap;

use super::Controller;
use crate::codes::{error, event, le_event};
use crate::commands as cmd;
use crate::message::{Advertising, Envelope, Outgoing, StreamName};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Message, Role, Time, aes};

use link::LeLink;
pub use link::{LeLinkState, LeParameters};

/// Connection Complete, reports, Update Complete, Remote Features, Long Term
/// Key Request (7.8.1)
const DEFAULT_EVENT_MASK: u64 = 0x1F;
/// The features the controllers have (Vol 6 Part B, 4.6): encryption,
/// parameter requests, feature exchange from the peripheral, data length,
/// privacy, 2M PHY
const FEATURES: [u8; 6] = [0, 1, 3, 5, 6, 8];
/// Extended and periodic advertising
const EXTENDED_ADVERTISING: [u8; 2] = [12, 13];
/// Isochronous streams: connected ones as the central and as the peripheral,
/// broadcast ones as the broadcaster and as a receiver
const STREAMS: [u8; 4] = [28, 29, 30, 31];
/// Whether the host does connected ones, which it says with LE Set Host
/// Feature
const STREAMS_HOST: u8 = 32;
/// Every combination of roles without ISO (bits 0 to 41)
const SUPPORTED_STATES: u64 = (1 << 42) - 1;
/// PHYs, a bit each: 1M and 2M
const PHYS: u8 = 3;
/// Bytes in a packet on air: without the data length extension, and at most
const SHORTEST: u16 = 27;
const LONGEST: u16 = 251;

pub struct Le {
    event_mask: u64,
    /// Bit 0: the host does LE; bit 1: at the same time as BR/EDR
    host_support: u8,
    /// The host used extended advertising commands since the reset, or the
    /// older ones
    extended: Option<bool>,
    addresses: addresses::Addresses,
    sets: BTreeMap<u8, advertising::Set>,
    scan: scanning::Scan,
    initiating: Option<connecting::Initiating>,
    links: BTreeMap<BdAddr, LeLink>,
    /// The periodic advertising to synchronize to
    wanted: Option<periodic::Wanted>,
    syncs: BTreeMap<u16, periodic::Sync>,
    /// Broadcast isochronous groups: sent ones, and those listened to
    bigs: BTreeMap<u8, broadcast::Big>,
    big_syncs: BTreeMap<u8, broadcast::BigSync>,
    /// Isochronous streams by their handles
    streams: BTreeMap<u16, iso::Stream>,
    /// When the first SDU interval of all began, while there are streams
    anchor: Option<Time>,
    /// The host does connected isochronous streams
    streams_hosted: bool,
    /// Bytes and time in µs of the longest packet of new connections
    suggested_length: (u16, u16),
    /// PHYs to send and receive on that a peer can have
    default_phys: (u8, u8),
    channels: [u8; 5],
}

impl Default for Le {
    fn default() -> Le {
        Le {
            event_mask: DEFAULT_EVENT_MASK,
            host_support: 0,
            extended: None,
            addresses: addresses::Addresses::default(),
            sets: BTreeMap::new(),
            scan: scanning::Scan::default(),
            initiating: None,
            links: BTreeMap::new(),
            wanted: None,
            syncs: BTreeMap::new(),
            bigs: BTreeMap::new(),
            big_syncs: BTreeMap::new(),
            streams: BTreeMap::new(),
            anchor: None,
            streams_hosted: false,
            suggested_length: (SHORTEST, link::air_time(SHORTEST)),
            default_phys: (PHYS, PHYS),
            // 37 channels
            channels: [0xFF, 0xFF, 0xFF, 0xFF, 0x1F],
        }
    }
}

impl Le {
    pub fn host_support(&self) -> u8 {
        self.host_support
    }

    pub fn buffers_used(&self) -> usize {
        self.links.values().map(LeLink::buffers_used).sum()
    }

    /// It advertises, scans or connects
    fn uses_radio(&self) -> bool {
        let LeActivity { advertising, scanning, connecting } = self.activity();
        advertising || scanning || connecting
    }

    fn activity(&self) -> LeActivity {
        LeActivity {
            advertising: self.sets.values().any(advertising::Set::runs),
            scanning: self.scan.runs(),
            connecting: self.initiating.is_some(),
        }
    }
}

/// What the LE side does besides its connections
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeActivity {
    pub advertising: bool,
    pub scanning: bool,
    /// It waits for a device to connect to
    pub connecting: bool,
}

/// A connected isochronous stream, or the place of one in the central's
/// group
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeStreamState {
    pub handle: u16,
    /// None: it was not asked for yet
    pub peer: Option<BdAddr>,
    /// The numbers the central gave the group and the stream
    pub group: u8,
    pub stream: u8,
    pub role: Role,
    pub up: bool,
    pub buffers_used: usize,
}

#[derive(Debug, Clone)]
pub enum LeTimer {
    Advertise(u8, u64),
    AdvertisingEnds(u8, u64),
    /// An event of the periodic advertising of a set
    Periodic(u8, u64),
    /// No event was heard for the time the host gave
    SyncLost(u16, u64),
    ScanEnds(u64),
    /// A rule ends the connection
    LinkEnds {
        peer: BdAddr,
        id: u64,
        reason: u8,
    },
    /// The peer did not answer a procedure
    Unanswered {
        peer: BdAddr,
        id: u64,
    },
    /// Nobody answered a request for a stream
    CisUnanswered {
        handle: u16,
        attempt: u64,
    },
    /// A rule kept from the host that a stream is up
    CisTold {
        handle: u16,
        params: Vec<u8>,
    },
    /// The SDU interval of an SDU begins
    Sdu {
        handle: u16,
        id: u64,
    },
    /// The buffer of an SDU is free
    SduReturns {
        handle: u16,
        id: u64,
    },
}

impl Controller {
    /// None: BR/EDR only
    pub fn le_activity(&self) -> Option<LeActivity> {
        self.config.le.is_some().then(|| self.le.activity())
    }

    pub(in crate::controller) fn le_command(&mut self, opcode: u16, r: Reader<'_>) -> Option<()> {
        let extended = if cmd::is_extended_advertising(opcode) {
            // What only reads is of neither kind
            !matches!(opcode, cmd::LE_READ_MAXIMUM_ADVERTISING_DATA_LENGTH | cmd::LE_READ_NUMBER_OF_ADVERTISING_SETS)
        } else {
            false
        };
        if extended || cmd::is_legacy_advertising(opcode) {
            if self.le.extended.is_some_and(|e| e != extended) {
                self.mistake("legacy and extended advertising commands mixed");
                self.answer(opcode, error::COMMAND_DISALLOWED);
                return Some(());
            }
            self.le.extended = Some(extended);
        }
        match opcode {
            cmd::LE_SET_ADVERTISING_PARAMETERS
            | cmd::LE_READ_ADVERTISING_TX_POWER
            | cmd::LE_SET_ADVERTISING_DATA
            | cmd::LE_SET_SCAN_RESPONSE_DATA
            | cmd::LE_SET_ADVERTISING_ENABLE => self.legacy_advertising_command(opcode, r),
            cmd::LE_SET_ADVERTISING_SET_RANDOM_ADDRESS
            | cmd::LE_SET_EXTENDED_ADVERTISING_PARAMETERS
            | cmd::LE_SET_EXTENDED_ADVERTISING_DATA
            | cmd::LE_SET_EXTENDED_SCAN_RESPONSE_DATA
            | cmd::LE_SET_EXTENDED_ADVERTISING_ENABLE
            | cmd::LE_READ_MAXIMUM_ADVERTISING_DATA_LENGTH
            | cmd::LE_READ_NUMBER_OF_ADVERTISING_SETS
            | cmd::LE_REMOVE_ADVERTISING_SET
            | cmd::LE_CLEAR_ADVERTISING_SETS => self.extended_advertising_command(opcode, r),
            cmd::LE_SET_PERIODIC_ADVERTISING_PARAMETERS
            | cmd::LE_SET_PERIODIC_ADVERTISING_DATA
            | cmd::LE_SET_PERIODIC_ADVERTISING_ENABLE
            | cmd::LE_PERIODIC_ADVERTISING_CREATE_SYNC
            | cmd::LE_PERIODIC_ADVERTISING_CREATE_SYNC_CANCEL
            | cmd::LE_PERIODIC_ADVERTISING_TERMINATE_SYNC => self.periodic_command(opcode, r),
            cmd::LE_CREATE_BIG | cmd::LE_TERMINATE_BIG | cmd::LE_BIG_CREATE_SYNC | cmd::LE_BIG_TERMINATE_SYNC => {
                self.broadcast_command(opcode, r)
            }
            cmd::LE_SET_SCAN_PARAMETERS
            | cmd::LE_SET_SCAN_ENABLE
            | cmd::LE_SET_EXTENDED_SCAN_PARAMETERS
            | cmd::LE_SET_EXTENDED_SCAN_ENABLE => self.scan_command(opcode, r),
            cmd::LE_CREATE_CONNECTION | cmd::LE_EXTENDED_CREATE_CONNECTION | cmd::LE_CREATE_CONNECTION_CANCEL => {
                self.le_connect_command(opcode, r)
            }
            cmd::LE_SET_RANDOM_ADDRESS
            | cmd::LE_READ_ACCEPT_LIST_SIZE
            | cmd::LE_CLEAR_ACCEPT_LIST
            | cmd::LE_ADD_TO_ACCEPT_LIST
            | cmd::LE_REMOVE_FROM_ACCEPT_LIST
            | cmd::LE_ADD_TO_RESOLVING_LIST
            | cmd::LE_REMOVE_FROM_RESOLVING_LIST
            | cmd::LE_CLEAR_RESOLVING_LIST
            | cmd::LE_READ_RESOLVING_LIST_SIZE
            | cmd::LE_READ_PEER_RESOLVABLE_ADDRESS
            | cmd::LE_READ_LOCAL_RESOLVABLE_ADDRESS
            | cmd::LE_SET_ADDRESS_RESOLUTION_ENABLE
            | cmd::LE_SET_RESOLVABLE_ADDRESS_TIMEOUT
            | cmd::LE_SET_PRIVACY_MODE => self.address_command(opcode, r),
            cmd::LE_CONNECTION_UPDATE
            | cmd::LE_CONNECTION_PARAMETER_REPLY
            | cmd::LE_CONNECTION_PARAMETER_NEGATIVE_REPLY
            | cmd::LE_READ_REMOTE_FEATURES
            | cmd::LE_READ_CHANNEL_MAP
            | cmd::LE_SET_DATA_LENGTH
            | cmd::LE_READ_PHY
            | cmd::LE_SET_PHY => self.le_link_command(opcode, r),
            cmd::LE_ENABLE_ENCRYPTION | cmd::LE_LONG_TERM_KEY_REPLY | cmd::LE_LONG_TERM_KEY_NEGATIVE_REPLY => {
                self.le_encryption_command(opcode, r)
            }
            cmd::LE_SET_CIG_PARAMETERS
            | cmd::LE_SET_CIG_PARAMETERS_TEST
            | cmd::LE_CREATE_CIS
            | cmd::LE_REMOVE_CIG
            | cmd::LE_ACCEPT_CIS_REQUEST
            | cmd::LE_REJECT_CIS_REQUEST
            | cmd::LE_SETUP_ISO_DATA_PATH
            | cmd::LE_REMOVE_ISO_DATA_PATH
            | cmd::LE_READ_ISO_TX_SYNC
            | cmd::LE_READ_ISO_LINK_QUALITY => self.iso_command(opcode, r),
            _ => self.le_settings_command(opcode, r),
        }
    }

    fn le_settings_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let ok = Params::new().u8(error::SUCCESS);
        let result = match opcode {
            cmd::READ_LE_HOST_SUPPORT => ok.u8(self.le.host_support & 1).u8(self.le.host_support >> 1),
            cmd::WRITE_LE_HOST_SUPPORT => {
                let (le, simultaneous) = (r.u8()?, r.u8()?);
                self.le.host_support = (le & 1) | (simultaneous & 1) << 1;
                ok
            }
            cmd::LE_SET_EVENT_MASK => {
                self.le.event_mask = r.array().map(u64::from_le_bytes)?;
                ok
            }
            cmd::LE_READ_BUFFER_SIZE => {
                // Zeros: the buffers are those of BR/EDR
                let (length, packets) = self.config.le.as_ref().and_then(|c| c.buffers).unwrap_or_default();
                ok.u16(length).u8(packets)
            }
            cmd::LE_READ_BUFFER_SIZE_V2 => {
                let config = self.config.le.as_ref();
                let (length, packets) = config.and_then(|c| c.buffers).unwrap_or_default();
                let (iso_length, iso_packets) = config.and_then(|c| c.iso_buffers).unwrap_or_default();
                ok.u16(length).u8(packets).u16(iso_length).u8(iso_packets)
            }
            cmd::LE_READ_LOCAL_FEATURES => ok.bytes(&self.le_features()),
            cmd::LE_READ_SUPPORTED_STATES => ok.bytes(&SUPPORTED_STATES.to_le_bytes()),
            cmd::LE_RAND => {
                let random = self.next_random();
                ok.bytes(&random.to_le_bytes())
            }
            cmd::LE_ENCRYPT => {
                let (mut key, mut block) = (r.array()?, r.array()?);
                key.reverse();
                block.reverse();
                let mut encrypted = aes::encrypt(&key, &block);
                encrypted.reverse();
                ok.bytes(&encrypted)
            }
            cmd::LE_SET_HOST_FEATURE => {
                let (bit, on) = (r.u8()?, r.u8().filter(|&v| v <= 1)? != 0);
                let status = if bit != STREAMS_HOST {
                    error::UNSUPPORTED_PARAMETER
                } else if !self.le.links.is_empty() {
                    error::COMMAND_DISALLOWED
                } else {
                    self.le.streams_hosted = on;
                    error::SUCCESS
                };
                Params::new().u8(status)
            }
            cmd::LE_SET_HOST_CHANNEL_CLASSIFICATION => {
                self.le.channels = r.array()?;
                ok
            }
            cmd::LE_READ_MAXIMUM_DATA_LENGTH => {
                let (octets, time) = (LONGEST, link::air_time(LONGEST));
                ok.u16(octets).u16(time).u16(octets).u16(time)
            }
            cmd::LE_READ_SUGGESTED_DATA_LENGTH => ok.u16(self.le.suggested_length.0).u16(self.le.suggested_length.1),
            cmd::LE_WRITE_SUGGESTED_DATA_LENGTH => {
                self.le.suggested_length = link::data_length(&mut r)?;
                ok
            }
            cmd::LE_SET_DEFAULT_PHY => {
                match link::phys(&mut r)? {
                    Ok(phys) => self.le.default_phys = phys,
                    Err(status) => {
                        self.answer(opcode, status);
                        return Some(());
                    }
                }
                ok
            }
            _ => unreachable!("command 0x{opcode:04X} is in the table and nobody carries it out"),
        };
        self.complete(opcode, result);
        Some(())
    }

    /// Features, page 0
    fn le_features(&self) -> [u8; 8] {
        let config = self.config.le.as_ref();
        let extended = config.is_some_and(|c| c.extended_advertising);
        let streams = config.is_some_and(|c| c.iso_buffers.is_some());
        let bits = FEATURES.into_iter().chain(EXTENDED_ADVERTISING.into_iter().filter(|_| extended));
        let bits = bits.chain(STREAMS.into_iter().filter(|_| streams));
        let bits = bits.chain(self.le.streams_hosted.then_some(STREAMS_HOST));
        bits.fold(0u64, |all, bit| all | 1 << bit).to_le_bytes()
    }

    // --- The link's side

    pub(in crate::controller) fn on_le_message(&mut self, from: BdAddr, message: Message) {
        if self.config.le.is_none() {
            return;
        }
        match message {
            Message::Advertisement(advertisement) => self.on_advertisement(from, &advertisement),
            Message::PeriodicAdvertisement(event) => self.on_periodic_advertisement(from, &event),
            Message::BigEnded { big, reason } => self.on_group_ended(from, big, reason),
            Message::Iso(frame) if matches!(frame.stream, StreamName::Bis { .. }) => self.on_broadcast(from, &frame),
            Message::Advertising(Advertising::ScanRequest { handle, scanner }) => {
                self.on_scan_request(from, handle, scanner);
            }
            Message::Advertising(Advertising::ScanResponse(response)) => self.on_advertisement(from, &response),
            Message::Advertising(Advertising::ConnectRequest { handle, initiator, parameters }) => {
                self.on_connect_request(from, handle, initiator, parameters);
            }
            Message::Advertising(Advertising::Connected { advertiser, parameters }) => {
                self.on_le_connected(from, advertiser, parameters);
            }
            // What belongs to a connection that is gone means nothing
            _ if !self.le.links.contains_key(&from) => {}
            Message::Ll(ll) => self.on_ll(from, ll),
            Message::LeAcl(frame) => self.on_le_frame(from, &frame),
            Message::LeAclTaken { sequence } => self.on_le_frame_taken(from, sequence),
            Message::Iso(frame) => self.on_iso_frame(from, &frame),
            _ => {}
        }
    }

    pub(in crate::controller) fn run_le_timer(&mut self, timer: LeTimer) {
        match timer {
            LeTimer::Advertise(handle, id) => self.advertise(handle, id),
            LeTimer::AdvertisingEnds(handle, id) => {
                if self.le.sets.get(&handle).is_some_and(|s| s.is_run(id)) {
                    self.advertising_ended(handle, error::ADVERTISING_TIMEOUT);
                }
            }
            LeTimer::Periodic(handle, id) => self.periodic_event(handle, id),
            LeTimer::SyncLost(handle, id) => self.sync_timeout(handle, id),
            LeTimer::ScanEnds(id) => self.scan_ended(id),
            LeTimer::LinkEnds { peer, id, reason } => {
                if self.le.links.get(&peer).is_some_and(|l| l.id == id) {
                    self.break_le_link(peer, reason);
                }
            }
            LeTimer::Unanswered { peer, id } => {
                if self.le.links.get(&peer).is_some_and(|l| l.waits_for(id)) {
                    self.break_le_link(peer, error::LMP_RESPONSE_TIMEOUT);
                }
            }
            LeTimer::CisUnanswered { handle, attempt } => self.cis_unanswered(handle, attempt),
            LeTimer::CisTold { handle, params } => self.cis_told(handle, params),
            LeTimer::Sdu { handle, id } => self.sdu_due(handle, id),
            LeTimer::SduReturns { handle, id } => self.sdu_returns(handle, id),
        }
    }

    /// The state after HCI Reset
    pub(in crate::controller) fn clear_le(&mut self) {
        self.clear_groups();
        for peer in std::mem::take(&mut self.le).links.into_keys() {
            self.outgoing.push_back(Outgoing::ForgetLe { peer });
            self.send(peer, crate::message::Ll::Lost { reason: error::CONNECTION_TIMEOUT });
        }
    }

    // --- Helpers

    fn hears_le_event(&self, subevent: u8) -> bool {
        self.settings.event_mask() >> (event::LE_META - 1) & 1 != 0 && self.le.event_mask >> (subevent - 1) & 1 != 0
    }

    /// Sends an event of LE, unless the host masked it
    fn le_event(&mut self, subevent: u8, params: Params) {
        if self.hears_le_event(subevent) {
            self.event(event::LE_META, Params::new().u8(subevent).bytes(&params.0));
        }
    }

    fn send_to_all(&mut self, message: Message) {
        self.outgoing.push_back(Outgoing::Send(Envelope { from: self.config.address, to: None, message }));
    }

    /// The end of advertising of an extended set
    fn set_terminated(&mut self, status: u8, set: u8, connection: u16, events: u8) {
        let params = Params::new().u8(status).u8(set).u16(connection).u8(events);
        self.le_event(le_event::ADVERTISING_SET_TERMINATED, params);
    }
}
