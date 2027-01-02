//! One controller: its state, its timers and the way commands take.

mod acl;
mod connect;
mod inquiry;
mod le;
mod policy;
mod reading;
mod sco;
mod security;
mod settings;

use std::collections::{BTreeMap, VecDeque};

use crate::codes::{error, event, h4};
use crate::commands::{self as cmd, Reply};
use crate::fault::Installed;
use crate::message::{Envelope, Outgoing};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Config, ControllerId, Fault, FaultId, Lmp, Message, Note, Rule, Time, What};

use acl::AclLink;
pub use le::{LeActivity, LeLinkState, LeParameters, LeStreamState};
pub use policy::{Mode, Role};
pub use sco::SyncLinkState;

/// One slot of the piconet clock, the unit of HCI's times
const SLOT: Time = Time::from_micros(625);

/// So many stalls of the caller are remembered
const STALLS: usize = 100;

pub struct Controller {
    id: ControllerId,
    config: Config,
    now: Time,
    /// How far the caller's clock was behind when it last came: what a host
    /// did meanwhile comes later than the host sent it
    lag: Time,
    /// When the caller did not run at all, from and to: only the last ones
    stalls: VecDeque<(Time, Time)>,
    has_host: bool,
    settings: settings::Settings,
    links: BTreeMap<BdAddr, AclLink>,
    sync: sco::Sync,
    connecting: connect::Connecting,
    inquiry: Option<inquiry::Inquiry>,
    le: le::Le,
    timers: Vec<(Time, u64, Timer)>,
    /// Numbers timers, frames and attempts
    count: u64,
    random: u64,
    faults: Vec<Installed>,
    /// The outcome of this command comes late: its Command Status was sent
    status_sent: bool,
    /// Commands that wait for the first one's answer; None: it is through
    waiting: Option<Vec<Vec<u8>>>,
    to_host: VecDeque<Vec<u8>>,
    outgoing: VecDeque<Outgoing>,
    notes: Vec<Note>,
    counters: Counters,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    pub commands: u64,
    /// Commands answered as unknown
    pub unknown_commands: u64,
    pub events: u64,
    /// ACL packets from and to the host
    pub acl_from_host: u64,
    pub acl_to_host: u64,
    /// ... of a connection that is gone, or flushed
    pub acl_dropped: u64,
    /// Packets reported in Number Of Completed Packets
    pub acl_completed: u64,
    /// SCO packets from and to the host
    pub sco_from_host: u64,
    pub sco_to_host: u64,
    /// ... of a connection that is gone, or without a buffer for it
    pub sco_dropped: u64,
    /// Packets the host was told of, if it asked for that
    pub sco_completed: u64,
    /// Packets of isochronous data from the host, and SDUs to it
    pub iso_from_host: u64,
    pub iso_to_host: u64,
    /// ... of a stream that is gone or has no data path
    pub iso_dropped: u64,
    pub iso_completed: u64,
    /// SDUs that came after the start of their SDU interval
    pub iso_late: u64,
    /// Pages a rule left unanswered
    pub pages_unanswered: u64,
    /// What the host did against the specification
    pub host_mistakes: u64,
}

/// What a connection looks like from outside
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkState {
    pub peer: BdAddr,
    pub handle: u16,
    pub role: Role,
    pub mode: Mode,
    /// The peer paged this controller
    pub opened_by_peer: bool,
    /// Bytes of the encryption key; None: not encrypted
    pub key_size: Option<u8>,
    /// Buffers its packets take up
    pub buffers_used: usize,
}

#[derive(Debug, Clone)]
enum Timer {
    /// The first command is answered, with those that wait
    FirstAnswer,
    /// A command a rule held back
    Command {
        opcode: u16,
        params: Vec<u8>,
        status_sent: bool,
    },
    /// An event a rule held back
    Event(Vec<u8>),
    Send(BdAddr, Message),
    InquiryRound(u64),
    InquiryEnd(u64),
    PageTimeout(BdAddr, u64),
    AcceptTimeout(BdAddr, u64),
    NameTimeout(BdAddr, u64),
    SyncAcceptTimeout(BdAddr, u64),
    /// The slots of the synchronous connection with this handle
    SyncInterval(u16),
    SecurityTimeout(BdAddr, u64),
    /// The peer encrypts the link after a collision
    PeerEncrypts(BdAddr, u16),
    Le(le::LeTimer),
}

impl Controller {
    pub(crate) fn new(id: ControllerId, config: Config) -> Controller {
        let address = config.address.0.iter().fold(0, |n, &b| n << 8 | u64::from(b));
        Controller {
            id,
            random: config.seed ^ address,
            config,
            now: Time::ZERO,
            lag: Time::ZERO,
            stalls: VecDeque::new(),
            has_host: false,
            settings: settings::Settings::default(),
            links: BTreeMap::new(),
            sync: sco::Sync::default(),
            connecting: connect::Connecting::default(),
            inquiry: None,
            le: le::Le::default(),
            timers: Vec::new(),
            count: 0,
            faults: Vec::new(),
            status_sent: false,
            waiting: None,
            to_host: VecDeque::new(),
            outgoing: VecDeque::new(),
            notes: Vec::new(),
            counters: Counters::default(),
        }
    }

    pub fn address(&self) -> BdAddr {
        self.config.address
    }

    pub fn has_host(&self) -> bool {
        self.has_host
    }

    pub fn counters(&self) -> Counters {
        self.counters
    }

    pub fn links(&self) -> impl Iterator<Item = LinkState> {
        self.links.values().map(AclLink::state)
    }

    /// Whether inquiries and pages find it
    pub fn scans(&self) -> (bool, bool) {
        (self.has_host && self.settings.inquiry_scan(), self.has_host && self.settings.page_scan())
    }

    pub fn faults(&self) -> impl Iterator<Item = (FaultId, Rule)> {
        self.faults.iter().filter(|f| f.until.is_none_or(|t| t > self.now)).map(|f| (f.id, f.rule))
    }

    // --- The link's side

    pub(crate) fn set_time(&mut self, now: Time) {
        self.now = now;
    }

    pub(crate) fn set_lag(&mut self, lag: Time) {
        self.lag = lag;
    }

    pub(crate) fn stood_still(&mut self, from: Time, to: Time) {
        if self.stalls.len() == STALLS {
            self.stalls.pop_front();
        }
        self.stalls.push_back((from, to));
    }

    pub(crate) fn install(&mut self, id: FaultId, rule: Rule) {
        self.faults.push(Installed { id, rule, until: rule.lasts.map(|t| self.now + t) });
    }

    pub(crate) fn remove_fault(&mut self, id: FaultId) -> bool {
        let before = self.faults.len();
        self.faults.retain(|f| f.id != id);
        self.faults.len() < before
    }

    pub(crate) fn next_outgoing(&mut self) -> Option<Outgoing> {
        self.outgoing.pop_front()
    }

    pub(crate) fn take_to_host(&mut self) -> impl Iterator<Item = Vec<u8>> {
        self.to_host.drain(..)
    }

    pub(crate) fn take_notes(&mut self) -> impl Iterator<Item = Note> {
        self.notes.drain(..)
    }

    pub(crate) fn next_timeout(&self) -> Option<Time> {
        self.timers.iter().map(|t| t.0).chain(self.links.values().filter_map(AclLink::flush_at)).min()
    }

    /// Runs what is due first at the time set
    pub(crate) fn on_timeout(&mut self) {
        if let Some(i) = (0..self.timers.len()).min_by_key(|&i| (self.timers[i].0, self.timers[i].1))
            && self.timers[i].0 <= self.now
        {
            let timer = self.timers.remove(i).2;
            self.run_timer(timer);
            return;
        }
        self.flush_late_frames();
    }

    fn run_timer(&mut self, timer: Timer) {
        match timer {
            Timer::FirstAnswer => self.answer_first(),
            Timer::Command { opcode, params, status_sent } => {
                self.status_sent = status_sent;
                self.run(opcode, &params);
                self.status_sent = false;
            }
            Timer::Event(packet) => self.to_host.push_back(packet),
            Timer::Send(to, message) => self.send(to, message),
            Timer::InquiryRound(id) => self.inquiry_round(id),
            Timer::InquiryEnd(id) => self.inquiry_end(id),
            Timer::PageTimeout(peer, id) => self.page_timeout(peer, id),
            Timer::AcceptTimeout(peer, id) => self.accept_timeout(peer, id),
            Timer::NameTimeout(peer, id) => self.name_timeout(peer, id),
            Timer::SyncAcceptTimeout(peer, id) => self.sync_accept_timeout(peer, id),
            Timer::SyncInterval(handle) => self.sync_interval(handle),
            Timer::SecurityTimeout(peer, id) => self.security_timeout(peer, id),
            Timer::PeerEncrypts(peer, handle) => self.peer_encrypts(peer, handle),
            Timer::Le(timer) => self.run_le_timer(timer),
        }
    }

    pub(crate) fn on_message(&mut self, from: BdAddr, message: Message) {
        // Without a host it is an adapter that is not plugged in
        if !self.has_host {
            return;
        }
        match message {
            Message::Inquiry { access_code } => self.on_inquiry_message(from, access_code),
            Message::InquiryAnswer(answer) => self.on_inquiry_answer(from, &answer),
            Message::Paging(paging) => self.on_paging(from, paging),
            Message::Advertisement(_)
            | Message::PeriodicAdvertisement(_)
            | Message::BigEnded { .. }
            | Message::Advertising(_)
            | Message::Ll(_)
            | Message::LeAcl(_)
            | Message::LeAclTaken { .. }
            | Message::Iso(_) => self.on_le_message(from, message),
            // What belongs to a connection that is gone means nothing
            _ if !self.links.contains_key(&from) => {}
            Message::Lmp(lmp) => self.on_lmp(from, lmp),
            Message::Acl(frame) => self.on_frame(from, frame),
            Message::AclTaken { sequence } => self.on_frame_taken(from, sequence),
            Message::Sco(data) => self.on_sco_data(from, &data),
        }
    }

    fn on_lmp(&mut self, from: BdAddr, lmp: Lmp) {
        match lmp {
            Lmp::Detach { reason } => {
                self.send(from, Lmp::DetachTaken);
                self.drop_link(from, reason);
            }
            Lmp::DetachTaken => self.drop_link(from, error::LOCAL_HOST_TERMINATED),
            Lmp::Lost => self.drop_link(from, error::CONNECTION_TIMEOUT),
            Lmp::FeaturesRequest { .. } | Lmp::Features { .. } | Lmp::VersionRequest | Lmp::Version { .. } => {
                self.on_reading_message(from, lmp);
            }
            Lmp::SwitchRequest
            | Lmp::SwitchAnswer { .. }
            | Lmp::SniffRequest { .. }
            | Lmp::SniffAnswer { .. }
            | Lmp::SupervisionTimeout { .. } => self.on_policy_message(from, lmp),
            Lmp::SyncRequest { .. }
            | Lmp::SyncAccepted(_)
            | Lmp::SyncRejected { .. }
            | Lmp::SyncChange(_)
            | Lmp::SyncChangeTaken(_)
            | Lmp::SyncRemove { .. }
            | Lmp::SyncRemoveTaken => self.on_sync_message(from, lmp),
            _ => self.on_security_message(from, lmp),
        }
    }

    /// Whether data goes through whose time counts
    pub(crate) fn carries_streams(&self) -> bool {
        self.carries_isochronous() || self.carries_voice()
    }

    // --- The host's side

    pub(crate) fn host_arrived(&mut self) {
        self.clear();
        self.has_host = true;
        self.waiting = (!self.config.first_answer_after.is_zero()).then(Vec::new);
    }

    /// The adapter is pulled out: its links are gone
    pub(crate) fn host_left(&mut self) {
        self.clear();
        self.has_host = false;
    }

    /// The state after HCI Reset. Peers lose their link at once: a real one
    /// notices at its supervision timeout.
    fn clear(&mut self) {
        for peer in std::mem::take(&mut self.links).into_keys() {
            self.outgoing.push_back(Outgoing::Forget { peer });
            self.send(peer, Lmp::Lost);
        }
        self.clear_sync();
        self.withdraw_pages();
        self.inquiry = None;
        self.clear_le();
        self.timers.clear();
        self.to_host.clear();
        self.settings = settings::Settings::default();
    }

    pub(crate) fn supervision_timeout(&self, peer: BdAddr) -> Option<Time> {
        let slots = self.links.get(&peer)?.supervision;
        (slots != 0).then(|| SLOT * u32::from(slots))
    }

    /// Carries out what waited, in order. The answers given so far stay, also
    /// when an HCI Reset is among the rest: they are on their way
    fn answer_first(&mut self) {
        for packet in self.waiting.take().unwrap_or_default() {
            let mut told = std::mem::take(&mut self.to_host);
            self.on_command(&packet);
            told.append(&mut self.to_host);
            self.to_host = told;
        }
    }

    pub(crate) fn on_command(&mut self, packet: &[u8]) {
        if let Some(waiting) = &mut self.waiting {
            waiting.push(packet.to_vec());
            if waiting.len() == 1 {
                self.start_timer(self.config.first_answer_after, Timer::FirstAnswer);
            }
            return;
        }
        let mut r = Reader(packet);
        let (Some(opcode), Some(length)) = (r.u16(), r.u8()) else { return };
        let Some(params) = r.bytes(length.into()) else { return };
        self.counters.commands += 1;
        match self.take_fault(|f| f.opcode() == Some(opcode)) {
            Some(Fault::NoAnswer { .. }) => {}
            Some(Fault::NoOutcome { .. }) => self.status(opcode, error::SUCCESS),
            Some(Fault::LateAnswer { by, .. }) => {
                self.start_timer(by, Timer::Command { opcode, params: params.to_vec(), status_sent: false });
            }
            Some(Fault::LateOutcome { by, .. }) => {
                self.status(opcode, error::SUCCESS);
                self.start_timer(by, Timer::Command { opcode, params: params.to_vec(), status_sent: true });
            }
            Some(Fault::Refused { status, .. }) => self.answer(opcode, status),
            _ => self.run(opcode, params),
        }
    }

    fn run(&mut self, opcode: u16, params: &[u8]) {
        if !self.config.has_command(opcode) {
            // Always an answer: a host with one command slot waits for it
            self.counters.unknown_commands += 1;
            self.complete(opcode, Params::new().u8(error::UNKNOWN_COMMAND));
            return;
        }
        let r = Reader(params);
        let done = match opcode {
            cmd::RESET => {
                self.clear();
                self.note(What::Reset);
                self.complete(opcode, Params::new().u8(error::SUCCESS));
                Some(())
            }
            cmd::INQUIRY | cmd::INQUIRY_CANCEL => self.inquiry_command(opcode, r),
            cmd::CREATE_CONNECTION
            | cmd::DISCONNECT
            | cmd::CREATE_CONNECTION_CANCEL
            | cmd::ACCEPT_CONNECTION_REQUEST
            | cmd::REJECT_CONNECTION_REQUEST
            | cmd::REMOTE_NAME_REQUEST
            | cmd::REMOTE_NAME_REQUEST_CANCEL => self.connect_command(opcode, r),
            cmd::LINK_KEY_REQUEST_REPLY
            | cmd::LINK_KEY_REQUEST_NEGATIVE_REPLY
            | cmd::AUTHENTICATION_REQUESTED
            | cmd::SET_CONNECTION_ENCRYPTION
            | cmd::IO_CAPABILITY_REQUEST_REPLY
            | cmd::IO_CAPABILITY_REQUEST_NEGATIVE_REPLY
            | cmd::USER_CONFIRMATION_REQUEST_REPLY
            | cmd::USER_CONFIRMATION_REQUEST_NEGATIVE_REPLY
            | cmd::USER_PASSKEY_REQUEST_REPLY
            | cmd::USER_PASSKEY_REQUEST_NEGATIVE_REPLY
            | cmd::SEND_KEYPRESS_NOTIFICATION
            | cmd::READ_ENCRYPTION_KEY_SIZE => self.security_command(opcode, r),
            cmd::SNIFF_MODE
            | cmd::EXIT_SNIFF_MODE
            | cmd::SNIFF_SUBRATING
            | cmd::QOS_SETUP
            | cmd::CHANGE_CONNECTION_PACKET_TYPE
            | cmd::ROLE_DISCOVERY
            | cmd::SWITCH_ROLE
            | cmd::READ_LINK_POLICY
            | cmd::WRITE_LINK_POLICY
            | cmd::READ_LINK_SUPERVISION_TIMEOUT
            | cmd::WRITE_LINK_SUPERVISION_TIMEOUT => self.policy_command(opcode, r),
            cmd::FLUSH | cmd::READ_AUTOMATIC_FLUSH_TIMEOUT | cmd::WRITE_AUTOMATIC_FLUSH_TIMEOUT => {
                self.flush_command(opcode, r)
            }
            cmd::READ_REMOTE_SUPPORTED_FEATURES
            | cmd::READ_REMOTE_EXTENDED_FEATURES
            | cmd::READ_REMOTE_VERSION
            | cmd::READ_CLOCK_OFFSET
            | cmd::READ_LOCAL_VERSION
            | cmd::READ_LOCAL_SUPPORTED_COMMANDS
            | cmd::READ_LOCAL_SUPPORTED_FEATURES
            | cmd::READ_LOCAL_EXTENDED_FEATURES
            | cmd::READ_BUFFER_SIZE
            | cmd::READ_BD_ADDR
            | cmd::READ_TRANSMIT_POWER_LEVEL
            | cmd::READ_INQUIRY_RESPONSE_TX_POWER
            | cmd::READ_FAILED_CONTACT_COUNTER
            | cmd::RESET_FAILED_CONTACT_COUNTER
            | cmd::READ_LINK_QUALITY
            | cmd::READ_RSSI
            | cmd::READ_AFH_CHANNEL_MAP
            | cmd::READ_CLOCK => self.reading_command(opcode, r),
            cmd::SETUP_SYNCHRONOUS_CONNECTION
            | cmd::ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST
            | cmd::REJECT_SYNCHRONOUS_CONNECTION_REQUEST
            | cmd::ENHANCED_SETUP_SYNCHRONOUS_CONNECTION
            | cmd::ENHANCED_ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST => self.sync_command(opcode, r),
            _ if cmd::is_le(opcode) => self.le_command(opcode, r),
            _ => self.settings_command(opcode, r),
        };
        if done.is_none() {
            self.mistake("a command with too few or wrong parameters");
            self.answer(opcode, error::INVALID_PARAMETERS);
        }
    }

    // --- Answers and events

    fn complete(&mut self, opcode: u16, result: Params) {
        self.event(event::COMMAND_COMPLETE, Params::new().u8(1).u16(opcode).bytes(&result.0));
    }

    fn status(&mut self, opcode: u16, status: u8) {
        if !self.status_sent {
            self.event(event::COMMAND_STATUS, Params::new().u8(status).u8(1).u16(opcode));
        }
    }

    /// An answer with nothing but a status, in the event the command has
    fn answer(&mut self, opcode: u16, status: u8) {
        match cmd::info(opcode).map(|i| i.reply) {
            Some(Reply::Status) => self.status(opcode, status),
            _ => self.complete(opcode, Params::new().u8(status)),
        }
    }

    /// Sends an event, unless the host masked it
    fn event(&mut self, code: u8, params: Params) {
        // Bit n of the mask is event n + 1; these three have none
        let unmasked =
            matches!(code, event::COMMAND_COMPLETE | event::COMMAND_STATUS | event::NUMBER_OF_COMPLETED_PACKETS);
        if !unmasked && self.settings.event_mask() >> (code - 1) & 1 == 0 {
            return;
        }
        self.counters.events += 1;
        let length = u8::try_from(params.0.len()).expect("an event has at most 255 bytes of parameters");
        let packet = [&[h4::EVENT, code, length], params.0.as_slice()].concat();
        let subevent = params.0.first().copied().filter(|_| code == event::LE_META);
        let late = self.take_fault(|f| match *f {
            Fault::LateEvent { event, .. } => event == code,
            Fault::LateLeEvent { subevent: s, .. } => Some(s) == subevent,
            _ => false,
        });
        match late {
            Some(Fault::LateEvent { by, .. } | Fault::LateLeEvent { by, .. }) => {
                self.start_timer(by, Timer::Event(packet));
            }
            _ => self.to_host.push_back(packet),
        }
    }

    // --- Helpers of the modules

    fn send(&mut self, to: BdAddr, message: impl Into<Message>) {
        let envelope = Envelope { from: self.config.address, to: Some(to), message: message.into() };
        self.outgoing.push_back(Outgoing::Send(envelope));
    }

    fn start_timer(&mut self, after: Time, timer: Timer) {
        let id = self.next_count();
        self.timers.push((self.now + after, id, timer));
    }

    fn next_count(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    /// The next of a fixed row of numbers without a pattern (SplitMix64);
    /// nothing here is secret
    fn next_random(&mut self) -> u64 {
        self.random = self.random.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.random;
        z = (z ^ z >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ z >> 31
    }

    fn note(&mut self, what: What) {
        self.notes.push(Note { at: self.now, controller: self.id, what });
    }

    fn mistake(&mut self, what: &'static str) {
        self.counters.host_mistakes += 1;
        self.note(What::HostMistake(what));
    }

    /// The first rule in force that matches; used once more
    fn take_fault(&mut self, matches: impl Fn(&Fault) -> bool) -> Option<Fault> {
        let now = self.now;
        self.faults.retain(|f| f.until.is_none_or(|t| t > now));
        let i = self.faults.iter().position(|f| matches(&f.rule.fault))?;
        let Installed { id, rule, .. } = self.faults[i];
        if let Some(times) = &mut self.faults[i].rule.times {
            *times = times.saturating_sub(1);
            if *times == 0 {
                self.faults.remove(i);
            }
        }
        self.note(What::Fault { id, name: rule.fault.name() });
        Some(rule.fault)
    }

    /// A handle no connection has
    fn free_handle(&self) -> u16 {
        let classic = |h| self.peer_of(h).is_some() || self.sync_peer_of(h).is_some();
        let taken = |h| classic(h) || self.le_peer_of(h).is_some() || self.is_stream(h);
        (1..).find(|&h| !taken(h)).expect("a handle is free")
    }

    fn link_by_handle(&self, handle: u16) -> Option<&AclLink> {
        self.links.values().find(|l| l.handle == handle)
    }

    fn peer_of(&self, handle: u16) -> Option<BdAddr> {
        self.link_by_handle(handle).map(|l| l.peer)
    }

    /// The peer behind a handle; without one, the command is refused
    fn peer_or_refuse(&mut self, opcode: u16, handle: u16) -> Option<BdAddr> {
        let peer = self.peer_of(handle);
        if peer.is_none() {
            self.unknown_handle(opcode, handle);
        }
        peer
    }

    fn unknown_handle(&mut self, opcode: u16, handle: u16) {
        match cmd::info(opcode).map(|i| i.reply) {
            Some(Reply::Status) => self.status(opcode, error::UNKNOWN_CONNECTION),
            _ => self.complete(opcode, Params::new().u8(error::UNKNOWN_CONNECTION).u16(handle)),
        }
    }
}

impl From<Lmp> for Message {
    fn from(lmp: Lmp) -> Message {
        Message::Lmp(lmp)
    }
}

impl From<crate::Paging> for Message {
    fn from(paging: crate::Paging) -> Message {
        Message::Paging(paging)
    }
}

impl From<crate::message::Advertising> for Message {
    fn from(advertising: crate::message::Advertising) -> Message {
        Message::Advertising(advertising)
    }
}

impl From<crate::message::Ll> for Message {
    fn from(ll: crate::message::Ll) -> Message {
        Message::Ll(ll)
    }
}
