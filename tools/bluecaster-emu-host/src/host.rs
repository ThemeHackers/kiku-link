//! The middle of the host: commands and events, links, data and the
//! controller's buffers (Core Vol 4 Part E).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::broadcast::{Broadcasts, GroupInfo};
use crate::classic::Classic;
use crate::classic_smp::Deriving;
use crate::gatt_server::Database;
use crate::hci::{COMMAND_BITS, command as cmd, event as ev, h4};
use crate::iso::{Iso, Sdu};
use crate::keys::{KeyStore, PeerKeys};
use crate::l2cap::{Channel, ChannelId, ChannelRequest, CloseRequest};
use crate::le::{Le, LeParameters};
use crate::le_channels::LeChannel;
use crate::rfcomm::Multiplexer;
use crate::sco::Sco;
use crate::sdp::{Records, Search};
use crate::smp::{Pairing, PairingRules};
use crate::ticket::Tickets;
use crate::wire::Reader;
use crate::{Address, Failure, Reply, Ticket, crypto};

/// Names a stream over RFCOMM for as long as the host lives
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct StreamId(pub(crate) u32);

/// What a host is to others
#[derive(Debug, Clone)]
pub struct Config {
    pub name: String,
    pub class_of_device: u32,
    pub pairing: PairingRules,
    pub identity: Identity,
}

/// What a paired LE device is told, to know this one again
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Identity {
    /// None: the controller's public address
    pub address: Option<Address>,
    /// Makes the private addresses. All zero: there are none
    pub key: [u8; 16],
}

/// A connection to another device
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    pub handle: u16,
    /// The other device, as it was when the link came up
    pub address: Address,
    pub le: bool,
    /// This host opened it (over LE: is the central)
    pub outgoing: bool,
    pub encrypted: bool,
}

/// What happened without being the result of a [`Ticket`], or besides it
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Connected(Link),
    Disconnected {
        link: Link,
        reason: u8,
    },
    EncryptionChanged(Link),
    Paired(Link),
    PairingFailed {
        link: Link,
        reason: String,
    },
    /// The other side wants LE keys made from the link key of BR/EDR; what
    /// comes of it follows from [`Host::set_le_keys`]
    LeKeysAsked(Link),
    /// Both sides have those keys now ([`Host::keys_of`])
    LeKeysMade {
        link: Link,
        /// Who the other side is: the address its keys are kept for
        device: Address,
    },
    LeKeysFailed {
        link: Link,
        /// Of SMP (Core Vol 3 Part H, 3.5.5)
        reason: u8,
    },
    /// A pairing over LE left a link key for BR/EDR
    /// ([`Host::set_link_keys_over_le`]). It is stored already.
    LinkKeyMade {
        link: Link,
        device: Address,
        /// In the order of HCI
        key: [u8; 16],
    },
    /// The user is to type the passkey the other device shows
    /// ([`Host::enter_passkey`])
    PasskeyWanted(Link),
    /// The user of this device sees a passkey, or a number to compare (which
    /// this host always finds right)
    NumberShown {
        link: Link,
        number: u32,
    },
    /// Only after [`Host::ask_about_channels`]
    ChannelRequested(ChannelRequest),
    /// Only after [`Host::hold_next_close`]
    CloseHeld(CloseRequest),
    /// The other side asked for services of this host, and has the answer
    Searched(Link),
    /// The other side opened a channel to a PSM of [`Host::listen`]
    ChannelOpened {
        link: Link,
        channel: ChannelId,
        psm: u16,
    },
    ChannelData {
        channel: ChannelId,
        data: Vec<u8>,
    },
    ChannelClosed {
        channel: ChannelId,
    },
    /// The other side opened a stream to a channel of [`Host::listen_rfcomm`]
    StreamOpened {
        link: Link,
        stream: StreamId,
        channel: u8,
    },
    /// The data of [`Host::send_early`] is on its way
    EarlySent {
        stream: StreamId,
        /// Those given to the other side in the same frame
        credits: u8,
        /// Those the other side had given until then
        had: u32,
    },
    StreamData {
        stream: StreamId,
        data: Vec<u8>,
    },
    StreamClosed {
        stream: StreamId,
    },
    InquiryResult {
        address: Address,
        class_of_device: u32,
        rssi: Option<i8>,
        data: Vec<u8>,
    },
    InquiryEnded,
    Advertisement {
        address: Address,
        connectable: bool,
        rssi: i8,
        data: Vec<u8>,
        /// None: with the packets of Bluetooth 4
        extended: Option<Extended>,
    },
    /// What [`Host::find_train`] looked for: periodic advertising, under the
    /// number `train`
    TrainFound {
        train: u16,
        advertiser: Address,
        sid: u8,
    },
    /// The host gave up, or the controller did
    TrainNotFound {
        reason: u8,
    },
    /// Whole, once in each interval
    TrainData {
        train: u16,
        data: Vec<u8>,
    },
    /// The train tells of a broadcast isochronous group, once in each interval
    GroupTold {
        train: u16,
        info: GroupInfo,
    },
    TrainLost {
        train: u16,
    },
    /// The host hears the streams it asked for in [`Host::join_group`], in
    /// that order; their data is [`Event::IsoData`]
    GroupUp {
        group: u8,
        streams: Vec<u16>,
    },
    /// It ended, or could not be heard
    GroupDown {
        group: u8,
        reason: u8,
    },
    /// A GATT client of this host's server wrote a value
    Written {
        link: Link,
        handle: u16,
        value: Vec<u8>,
    },
    /// It wants to write one of [`Host::ask_before_writing`]:
    /// [`Host::answer_write`]
    WriteAsked {
        link: Link,
        handle: u16,
        value: Vec<u8>,
    },
    /// A GATT client got a value, or its first part
    Read {
        link: Link,
        handle: u16,
    },
    /// A GATT client turned the notifications or indications of a value on or
    /// off
    Subscribed {
        link: Link,
        handle: u16,
        on: bool,
    },
    /// A GATT server told a new value
    Notified {
        link: Link,
        handle: u16,
        value: Vec<u8>,
    },
    /// The other side wants to open a stream: [`Host::accept_stream`] or
    /// [`Host::reject_stream`]
    IsoAsked {
        link: Link,
        stream: u16,
        /// What both sides know it by
        group: u8,
        id: u8,
    },
    IsoUp {
        stream: u16,
    },
    /// It ended or never came up
    IsoDown {
        stream: u16,
        reason: u8,
    },
    /// An SDU, empty if it was lost on air
    IsoData {
        stream: u16,
        sequence: u16,
        data: Vec<u8>,
    },
    /// In place of that after [`Host::tell_all_of_sdus`]
    SduReceived(Sdu),
    /// The other side wants to open a voice connection:
    /// [`Host::accept_voice`] or [`Host::reject_voice`]. Only after
    /// [`Host::take_voice`]
    VoiceAsked {
        link: Link,
        /// eSCO, not SCO
        extended: bool,
    },
    VoiceUp {
        link: Link,
        voice: u16,
        /// Of HCI: 2 is CVSD, 3 is transparent
        air_mode: u8,
    },
    VoiceFailed {
        link: Link,
        reason: u8,
    },
    VoiceDown {
        voice: u16,
        reason: u8,
    },
    VoiceData {
        voice: u16,
        /// Of the packet: 0 is received without errors
        status: u8,
        data: Vec<u8>,
    },
    /// This many of the SDUs given to [`Host::send_iso`] have left the
    /// controller
    IsoSent {
        stream: u16,
        count: u16,
    },
    /// Something went wrong that nobody waits for
    Problem(String),
}

/// What only an extended advertisement has
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extended {
    /// Which of the advertising sets of the device
    pub sid: u8,
    pub scannable: bool,
}

pub struct Host {
    pub(crate) config: Config,
    pub(crate) keys: KeyStore,
    pub(crate) tickets: Tickets,
    events: VecDeque<Event>,
    to_controller: VecDeque<Vec<u8>>,
    commands: VecDeque<Command>,
    /// The command the controller has not answered yet
    under_way: Option<Command>,
    supported_commands: Vec<u8>,
    ready: bool,
    classic_only: bool,
    pub(crate) address: Address,
    pub(crate) links: BTreeMap<u16, LinkState>,
    classic_buffers: Buffers,
    /// None: LE shares the buffers of BR/EDR
    le_buffers: Option<Buffers>,
    last_id: u32,

    pub(crate) classic: Classic,
    /// Listened on, each with the longest payload this side takes there
    pub(crate) psms: BTreeMap<u16, u16>,
    pub(crate) asks_about_channels: bool,
    pub(crate) held_closes: BTreeSet<u16>,
    pub(crate) channels: BTreeMap<ChannelId, Channel>,
    pub(crate) le_channels: BTreeMap<ChannelId, LeChannel>,
    pub(crate) records: Records,
    pub(crate) searches: BTreeMap<ChannelId, Search>,
    pub(crate) rfcomm_channels: BTreeSet<u8>,
    pub(crate) early_data: BTreeMap<u8, Vec<u8>>,
    pub(crate) multiplexers: BTreeMap<ChannelId, Multiplexer>,
    pub(crate) sco: Sco,

    pub(crate) le: Le,
    pub(crate) iso: Iso,
    pub(crate) broadcasts: Broadcasts,
    pub(crate) database: Database,
    pub(crate) key_pair: crypto::KeyPair,
}

struct Command {
    opcode: u16,
    parameters: Vec<u8>,
    then: Then,
}

/// What to do with the answer to a command
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Then {
    Nothing,
    SupportedCommands,
    ClassicBuffers,
    LeBuffers,
    OwnAddress,
    Ready,
    /// The return parameters are the result
    Finish(Ticket),
    /// The result comes with an event, unless the command is refused
    UnlessRefused(Ticket),
    /// The answering event, whatever it says
    Raw(Ticket),
}

/// The controller's buffers for data
#[derive(Default)]
struct Buffers {
    length: usize,
    packets: usize,
}

pub(crate) struct LinkState {
    pub link: Link,
    /// This host's address on the link
    pub own_address: Address,
    /// Who the other device is, if its address on the link is a private one
    pub identity: Address,
    /// Packets that wait for a buffer of the controller
    waiting: VecDeque<Vec<u8>>,
    in_controller: usize,
    /// The start of an L2CAP frame whose rest is still to come
    partial: Vec<u8>,
    deaf: bool,
    pub next_identifier: u8,
    pub next_cid: u16,
    pub disconnecting: Option<Ticket>,
    pub authenticating: Option<Ticket>,
    pub encrypting: Option<Ticket>,
    pub pairing: Option<Pairing>,
    /// BR/EDR: encrypted with AES, as only Secure Connections has it
    pub aes: bool,
    /// LE keys are being made from the link key
    pub deriving: Option<Deriving>,
    pub att: AttState,
    pub le_parameters: Option<LeParameters>,
}

pub(crate) struct AttState {
    pub mtu: usize,
    /// The request the other side has not answered yet
    pub open: Option<Ticket>,
    pub waiting: VecDeque<(Ticket, Vec<u8>)>,
}

const FIRST_DYNAMIC_CID: u16 = 0x0040;
/// The MTU of ATT before an exchange (Core Vol 3 Part G, 5.2.1)
const ATT_MTU: usize = 23;

impl LinkState {
    fn new(link: Link, own_address: Address, identity: Address) -> LinkState {
        LinkState {
            link,
            own_address,
            identity,
            waiting: VecDeque::new(),
            in_controller: 0,
            partial: Vec::new(),
            deaf: false,
            next_identifier: 1,
            next_cid: FIRST_DYNAMIC_CID,
            disconnecting: None,
            authenticating: None,
            encrypting: None,
            pairing: None,
            aes: false,
            deriving: None,
            att: AttState { mtu: ATT_MTU, open: None, waiting: VecDeque::new() },
            le_parameters: None,
        }
    }
}

impl Host {
    /// Starts with a reset of the controller. The host is usable once
    /// [`Host::is_ready`].
    pub fn new(config: Config, keys: KeyStore) -> Host {
        let mut host = Host {
            config,
            keys,
            tickets: Tickets::default(),
            events: VecDeque::new(),
            to_controller: VecDeque::new(),
            commands: VecDeque::new(),
            under_way: None,
            supported_commands: Vec::new(),
            ready: false,
            classic_only: false,
            address: Address::NONE,
            links: BTreeMap::new(),
            classic_buffers: Buffers::default(),
            le_buffers: None,
            last_id: 0,
            classic: Classic::default(),
            psms: BTreeMap::new(),
            asks_about_channels: false,
            held_closes: BTreeSet::new(),
            channels: BTreeMap::new(),
            le_channels: BTreeMap::new(),
            records: Records::default(),
            searches: BTreeMap::new(),
            rfcomm_channels: BTreeSet::new(),
            early_data: BTreeMap::new(),
            multiplexers: BTreeMap::new(),
            sco: Sco::default(),
            le: Le::default(),
            iso: Iso::default(),
            broadcasts: Broadcasts::default(),
            database: Database::default(),
            key_pair: crypto::KeyPair::generate(),
        };
        host.command(cmd::RESET, &[], Then::Nothing);
        host.command(cmd::READ_LOCAL_COMMANDS, &[], Then::SupportedCommands);
        host
    }

    /// Leaves LE off. Only before the host's first packet goes out
    pub fn without_le(mut self) -> Host {
        self.classic_only = true;
        self
    }

    /// Whether the controller is set up
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// The controller's public address
    pub fn address(&self) -> Address {
        self.address
    }

    /// Changes who this device is over LE, for pairings from now on
    pub fn identity(&self) -> &Identity {
        &self.config.identity
    }

    pub fn set_identity(&mut self, identity: Identity) {
        self.config.identity = identity;
    }

    pub fn set_class_of_device(&mut self, class: u32) {
        self.config.class_of_device = class;
        self.command(cmd::WRITE_CLASS_OF_DEVICE, &class.to_le_bytes()[..3], Then::Nothing);
    }

    /// What inquiries are told beside the class of device: by default the name
    pub fn set_inquiry_data(&mut self, data: &[u8]) {
        let mut response = data.to_vec();
        response.resize(240, 0);
        // The first byte: no error correction needed
        response.insert(0, 0);
        self.command(cmd::WRITE_EXTENDED_INQUIRY_RESPONSE, &response, Then::Nothing);
    }

    pub fn links(&self) -> impl Iterator<Item = &Link> {
        self.links.values().map(|l| &l.link)
    }

    pub fn link(&self, handle: u16) -> Option<Link> {
        self.links.get(&handle).map(|l| l.link)
    }

    /// The identity of the device on a link: its address, unless that is a
    /// private one of a paired device
    pub fn identity_of(&self, handle: u16) -> Option<Address> {
        self.links.get(&handle).map(|l| l.identity)
    }

    /// The keys of a paired device, by its identity address
    pub fn keys_of(&self, device: Address) -> Option<&PeerKeys> {
        self.keys.get(device)
    }

    /// Changes the link key kept for a device; None: there is none any more
    pub fn set_link_key(&mut self, device: Address, key: Option<[u8; 16]>) {
        self.store_keys(device, |k| k.link_key = key);
    }

    /// The parameters of an LE link as they are now
    pub fn le_parameters(&self, handle: u16) -> Option<LeParameters> {
        self.links.get(&handle)?.le_parameters
    }

    // --- What the owner of the host moves

    /// Takes a packet of the controller, H4 type first
    pub fn from_controller(&mut self, packet: &[u8]) {
        match packet.split_first() {
            Some((&h4::EVENT, rest)) if rest.len() >= 2 => self.on_event(rest[0], &rest[2..], rest),
            Some((&h4::ACL, rest)) => {
                self.on_acl(rest);
            }
            Some((&h4::SCO, rest)) => {
                self.on_sco(rest);
            }
            Some((&h4::ISO, rest)) => {
                self.on_iso(rest);
            }
            _ => {}
        }
        self.send_data();
    }

    pub(crate) fn send_packet(&mut self, packet: Vec<u8>) {
        self.to_controller.push_back(packet);
    }

    /// The next packet for the controller, H4 type first
    pub fn to_controller(&mut self) -> Option<Vec<u8>> {
        self.to_controller.pop_front()
    }

    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// The result of what returned the ticket, once
    pub fn result(&mut self, ticket: Ticket) -> Option<Result<Reply, Failure>> {
        self.tickets.take(ticket)
    }

    /// Nobody waits for this any more
    pub fn forget(&mut self, ticket: Ticket) {
        self.tickets.forget(ticket);
        // A raw command may never get an answer; the others go on without
        if self.under_way.as_ref().is_some_and(|c| c.then == Then::Raw(ticket)) {
            self.under_way = None;
            self.send_command();
        }
    }

    // --- Commands

    /// Sends a command as it is: opcode, length, parameters. The result is
    /// the answering event, its code first.
    pub fn raw_command(&mut self, command: &[u8]) -> Ticket {
        let ticket = self.tickets.new_ticket();
        match command {
            [low, high, length, parameters @ ..] if parameters.len() == usize::from(*length) => {
                self.command(u16::from_le_bytes([*low, *high]), parameters, Then::Raw(ticket));
            }
            _ => self.fail(ticket, Failure::Other("expected the opcode, the length and the parameters".into())),
        }
        ticket
    }

    pub(crate) fn command(&mut self, opcode: u16, parameters: &[u8], then: Then) {
        self.commands.push_back(Command { opcode, parameters: parameters.to_vec(), then });
        self.send_command();
    }

    /// One at a time: a controller may take only one
    fn send_command(&mut self) {
        if self.under_way.is_none()
            && let Some(command) = self.commands.pop_front()
        {
            let [low, high] = command.opcode.to_le_bytes();
            let head = [h4::COMMAND, low, high, command.parameters.len() as u8];
            self.to_controller.push_back([&head, command.parameters.as_slice()].concat());
            self.under_way = Some(command);
        }
    }

    /// Whether the controller has a command. Only for those of `COMMAND_BITS`.
    pub(crate) fn supports(&self, opcode: u16) -> bool {
        let place = COMMAND_BITS.iter().find(|(o, _)| *o == opcode).map(|(_, place)| *place);
        let (octet, bit) = place.expect("a command listed in COMMAND_BITS");
        self.supported_commands.get(octet).is_some_and(|b| b >> bit & 1 != 0)
    }

    fn set_up(&mut self) {
        self.command(cmd::READ_BD_ADDR, &[], Then::OwnAddress);
        self.command(cmd::READ_BUFFER_SIZE, &[], Then::ClassicBuffers);
        self.command(cmd::SET_EVENT_MASK, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x3F], Then::Nothing);
        self.command(cmd::WRITE_SIMPLE_PAIRING_MODE, &[1], Then::Nothing);
        if self.supports(cmd::WRITE_SECURE_CONNECTIONS_SUPPORT) {
            self.command(cmd::WRITE_SECURE_CONNECTIONS_SUPPORT, &[1], Then::Nothing);
        }
        if self.supports(cmd::LE_SET_EVENT_MASK) && self.supports(cmd::WRITE_LE_HOST_SUPPORT) {
            self.command(cmd::WRITE_LE_HOST_SUPPORT, &[u8::from(!self.classic_only), 0], Then::Nothing);
        }
        if self.supports(cmd::LE_SET_EVENT_MASK) && !self.classic_only {
            // Connections, reports, parameter and key requests (7.8.1)
            self.command(cmd::LE_SET_EVENT_MASK, &[0x7F, 0x12, 0, 0, 0, 0, 0, 0], Then::Nothing);
            self.command(cmd::LE_READ_BUFFER_SIZE, &[], Then::LeBuffers);
        }
        let mut name = self.config.name.clone().into_bytes();
        name.resize(248, 0);
        self.command(cmd::WRITE_LOCAL_NAME, &name, Then::Nothing);
        self.set_class_of_device(self.config.class_of_device);
        self.set_inquiry_response(&[]);
        if self.supports(cmd::WRITE_INQUIRY_SCAN_TYPE) {
            // Interlaced: found sooner
            self.command(cmd::WRITE_INQUIRY_SCAN_TYPE, &[1], Then::Nothing);
        }
        self.command(cmd::WRITE_INQUIRY_MODE, &[2], Then::Ready);
    }

    /// An answer to a command. `returned`: the return parameters, the status
    /// first; empty for a Command Status event that is good.
    fn on_answer(&mut self, opcode: u16, status: u8, returned: &[u8], event: &[u8]) {
        // Opcode 0 only says that commands are taken
        if self.under_way.as_ref().is_none_or(|c| c.opcode != opcode) {
            return;
        }
        let Some(command) = self.under_way.take() else { return };
        self.send_command();
        match command.then {
            Then::Raw(ticket) => return self.tickets.finish(ticket, Ok(Reply::Bytes(event.to_vec()))),
            Then::Finish(ticket) => {
                let result =
                    if status == 0 { Ok(Reply::Bytes(returned.to_vec())) } else { Err(Failure::Status(status)) };
                return self.tickets.finish(ticket, result);
            }
            Then::UnlessRefused(ticket) => {
                if status != 0 {
                    // Nothing more comes for it: the next try is a new one
                    self.classic.connecting.retain(|_, t| *t != ticket);
                    self.classic.names.retain(|_, t| *t != ticket);
                    self.sco.opening.retain(|_, t| *t != ticket);
                    self.le.connecting.take_if(|t| *t == ticket);
                    self.fail(ticket, Failure::Status(status));
                }
                return;
            }
            _ => {}
        }
        if status != 0 {
            let name = crate::hci::error_name(status);
            self.tell(Event::Problem(format!("the controller refused the command 0x{opcode:04x}: {name}")));
        }
        match command.then {
            Then::SupportedCommands => {
                self.supported_commands = returned.get(1..).unwrap_or_default().to_vec();
                self.set_up();
            }
            Then::OwnAddress => {
                if let Some(address) = returned.get(1..7).and_then(|a| a.try_into().ok()) {
                    self.address = Address::from_wire(address, false);
                }
            }
            Then::ClassicBuffers => {
                let mut r = Reader(returned.get(1..).unwrap_or_default());
                if let (Some(length), Some(_), Some(packets), Some(voice)) = (r.u16(), r.u8(), r.u16(), r.u16()) {
                    self.classic_buffers = Buffers { length: length.into(), packets: packets.into() };
                    self.set_voice_buffers(voice);
                }
            }
            Then::LeBuffers => {
                let mut r = Reader(returned.get(1..).unwrap_or_default());
                self.le_buffers = match (r.u16(), r.u8()) {
                    (Some(length), Some(packets)) if length != 0 && packets != 0 => {
                        Some(Buffers { length: length.into(), packets: packets.into() })
                    }
                    _ => None,
                };
            }
            Then::Ready => self.ready = true,
            _ => {}
        }
    }

    // --- Events

    fn on_event(&mut self, code: u8, parameters: &[u8], whole: &[u8]) {
        let r = Reader(parameters);
        // An event that is cut short says nothing
        let _ = match code {
            ev::COMMAND_COMPLETE => self.on_command_complete(r, whole),
            ev::COMMAND_STATUS => self.on_command_status(r, whole),
            ev::COMPLETED_PACKETS => self.on_completed_packets(r),
            ev::DISCONNECTION_COMPLETE => self.on_disconnection(r),
            ev::ENCRYPTION_CHANGE => self.on_encryption_change(r),
            ev::ENCRYPTION_KEY_REFRESH => self.on_key_refresh(r),
            ev::LE_META => self.on_le_event(r),
            _ => self.on_classic_event(code, r),
        };
    }

    fn on_command_complete(&mut self, mut r: Reader<'_>, event: &[u8]) -> Option<()> {
        let (_credits, opcode) = (r.u8()?, r.u16()?);
        let returned = r.rest();
        self.on_answer(opcode, returned.first().copied().unwrap_or(0), returned, event);
        Some(())
    }

    fn on_command_status(&mut self, mut r: Reader<'_>, event: &[u8]) -> Option<()> {
        let (status, _credits, opcode) = (r.u8()?, r.u8()?, r.u16()?);
        self.on_answer(opcode, status, &[], event);
        Some(())
    }

    pub(crate) fn tell(&mut self, event: Event) {
        self.events.push_back(event);
    }

    pub(crate) fn done(&mut self, ticket: Option<Ticket>) {
        if let Some(ticket) = ticket {
            self.tickets.finish(ticket, Ok(Reply::Done));
        }
    }

    pub(crate) fn fail(&mut self, ticket: Ticket, why: Failure) {
        self.tickets.finish(ticket, Err(why));
    }

    pub(crate) fn new_id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    // --- Links

    pub(crate) fn add_link(&mut self, link: Link, own_address: Address) {
        let identity = if link.le { self.keys.identity_of(link.address) } else { link.address };
        self.links.insert(link.handle, LinkState::new(link, own_address, identity));
        self.tell(Event::Connected(link));
    }

    /// Ends a link at once; the channels on it are not closed one by one
    pub fn disconnect(&mut self, handle: u16, reason: u8) -> Ticket {
        let ticket = self.tickets.new_ticket();
        match self.links.get_mut(&handle) {
            None => self.fail(ticket, Failure::LinkDown),
            Some(link) => {
                link.disconnecting = Some(ticket);
                let [low, high] = handle.to_le_bytes();
                self.command(cmd::DISCONNECT, &[low, high, reason], Then::UnlessRefused(ticket));
            }
        }
        ticket
    }

    fn on_disconnection(&mut self, mut r: Reader<'_>) -> Option<()> {
        let (status, handle, reason) = (r.u8()?, r.handle()?, r.u8()?);
        if status != 0 {
            if let Some(ticket) = self.links.get_mut(&handle).and_then(|l| l.disconnecting.take()) {
                self.fail(ticket, Failure::Status(status));
            }
            return Some(());
        }
        if self.iso_ended(handle, reason) || self.voice_ended(handle, reason) {
            return Some(());
        }
        let state = self.links.remove(&handle)?;
        self.channels_lost(handle);
        self.le_channels_lost(handle);
        self.voice_link_lost(handle);
        self.database.forget_link(handle);
        let waiting = state.att.waiting.into_iter().map(|(ticket, _)| ticket);
        let tickets = [state.authenticating, state.encrypting, state.att.open, state.pairing.and_then(|p| p.ticket)];
        for ticket in tickets.into_iter().flatten().chain(waiting) {
            self.fail(ticket, Failure::LinkDown);
        }
        self.tell(Event::Disconnected { link: state.link, reason });
        self.done(state.disconnecting);
        Some(())
    }

    /// Encrypts a link with the key both sides have
    pub fn encrypt(&mut self, handle: u16) -> Ticket {
        let ticket = self.tickets.new_ticket();
        let Some(link) = self.links.get_mut(&handle) else {
            self.fail(ticket, Failure::LinkDown);
            return ticket;
        };
        link.encrypting = Some(ticket);
        let identity = link.identity;
        let [low, high] = handle.to_le_bytes();
        if !link.link.le {
            self.command(cmd::SET_ENCRYPTION, &[low, high, 1], Then::UnlessRefused(ticket));
        } else if let Some(key) = self.keys.get(identity).and_then(|k| k.long_term_key) {
            self.start_le_encryption(handle, key, Then::UnlessRefused(ticket));
        } else {
            self.fail(ticket, Failure::Other("not paired with this device".into()));
        }
        ticket
    }

    fn on_encryption_change(&mut self, mut r: Reader<'_>) -> Option<()> {
        let (status, handle, kind) = (r.u8()?, r.handle()?, r.u8()?);
        const AES: u8 = 2;
        let on = kind != 0;
        let link = self.links.get_mut(&handle)?;
        let ticket = link.encrypting.take();
        if status != 0 {
            if let Some(ticket) = ticket {
                self.fail(ticket, Failure::Status(status));
            }
            self.pairing_ended(handle, Some(format!("encryption failed: {}", crate::hci::error_name(status))));
            return Some(());
        }
        link.link.encrypted = on;
        link.aes = kind == AES;
        let link = link.link;
        self.tell(Event::EncryptionChanged(link));
        self.done(ticket);
        if link.le && on {
            self.encrypted_while_pairing(handle);
        }
        Some(())
    }

    /// An encrypted link got a new key
    fn on_key_refresh(&mut self, mut r: Reader<'_>) -> Option<()> {
        let (status, handle) = (r.u8()?, r.handle()?);
        let ticket = self.links.get_mut(&handle)?.encrypting.take();
        if status == 0 {
            self.done(ticket);
            self.encrypted_while_pairing(handle);
        } else if let Some(ticket) = ticket {
            self.fail(ticket, Failure::Status(status));
        }
        Some(())
    }

    // --- Data

    /// Queues an L2CAP frame
    pub(crate) fn send_frame(&mut self, handle: u16, cid: u16, payload: &[u8]) {
        let Some(link) = self.links.get_mut(&handle) else { return };
        let buffers = self.le_buffers.as_ref().filter(|_| link.link.le).unwrap_or(&self.classic_buffers);
        let length = (payload.len() as u16).to_le_bytes();
        let frame = [&length[..], &cid.to_le_bytes(), payload].concat();
        for (i, part) in frame.chunks(buffers.length.max(1)).enumerate() {
            // Packet boundary: the start of a frame that is not flushed, or
            // what follows
            let head = handle | u16::from(i != 0) << 12;
            let length = (part.len() as u16).to_le_bytes();
            link.waiting.push_back([&[h4::ACL][..], &head.to_le_bytes(), &length, part].concat());
        }
        self.send_data();
    }

    /// Fills the controller's free buffers, one packet of each link in turn
    fn send_data(&mut self) {
        for le in [false, true] {
            let shared = self.le_buffers.is_none();
            let buffers = self.le_buffers.as_ref().filter(|_| le).unwrap_or(&self.classic_buffers);
            let same = |l: &&mut LinkState| shared || l.link.le == le;
            let mut free =
                buffers.packets.saturating_sub(self.links.values_mut().filter(same).map(|l| l.in_controller).sum());
            let mut sent = true;
            while free > 0 && sent {
                sent = false;
                for link in self.links.values_mut().filter(same) {
                    if free > 0
                        && let Some(packet) = link.waiting.pop_front()
                    {
                        self.to_controller.push_back(packet);
                        link.in_controller += 1;
                        free -= 1;
                        sent = true;
                    }
                }
            }
        }
    }

    fn on_completed_packets(&mut self, mut r: Reader<'_>) -> Option<()> {
        for _ in 0..r.u8()? {
            let (handle, count) = (r.handle()?, r.u16()?);
            if let Some(link) = self.links.get_mut(&handle) {
                link.in_controller = link.in_controller.saturating_sub(count.into());
            } else if self.is_stream(handle) {
                self.tell(Event::IsoSent { stream: handle, count });
            } else {
                self.voice_sent(handle, count);
            }
        }
        Some(())
    }

    /// Whether everything sent on a link has left the controller
    pub fn all_sent(&self, handle: u16) -> bool {
        self.links.get(&handle).is_none_or(|l| l.waiting.is_empty() && l.in_controller == 0)
    }

    /// From now on, what arrives on a link gets no answer
    pub fn ignore_data(&mut self, handle: u16) {
        if let Some(link) = self.links.get_mut(&handle) {
            link.deaf = true;
        }
    }

    fn on_acl(&mut self, packet: &[u8]) -> Option<()> {
        let mut r = Reader(packet);
        let (head, length) = (r.u16()?, r.u16()?);
        let (handle, continues) = (head & 0x0FFF, head >> 12 & 3 == 1);
        let part = r.bytes(length.into())?;
        let link = self.links.get_mut(&handle).filter(|link| !link.deaf)?;
        if !continues {
            link.partial.clear();
        } else if link.partial.is_empty() {
            return None; // the rest of a frame whose start was missed
        }
        link.partial.extend_from_slice(part);
        let mut r = Reader(&link.partial);
        let (length, cid) = (r.u16()?, r.u16()?);
        let payload = r.bytes(length.into())?.to_vec();
        link.partial.clear();
        self.on_frame(handle, cid, &payload);
        Some(())
    }
}
