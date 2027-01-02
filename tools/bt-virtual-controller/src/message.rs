//! What controllers send each other over the virtual link.
//!
//! Not the packets of a radio: a message stands for the exchange that a
//! host can tell apart by its events.

use crate::{BdAddr, LeAddr, LeParameters};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// To every controller: who is there?
    Inquiry {
        access_code: u32,
    },
    InquiryAnswer(InquiryAnswer),
    Paging(Paging),
    Lmp(Lmp),
    Acl(AclFrame),
    /// The frame arrived: its buffer is free
    AclTaken {
        sequence: u64,
    },
    /// To every controller, once in an advertising interval
    Advertisement(Advertisement),
    /// To every controller, once in a periodic advertising interval
    PeriodicAdvertisement(PeriodicAdvertisement),
    /// To every controller: a broadcast isochronous group is over
    BigEnded {
        big: u8,
        reason: u8,
    },
    Advertising(Advertising),
    Ll(Ll),
    /// ACL data of an LE connection
    LeAcl(AclFrame),
    LeAclTaken {
        sequence: u64,
    },
    /// An SDU of an isochronous stream. It is sent once: a controller that
    /// hangs misses it.
    Iso(IsoFrame),
    /// A packet of voice, as the host cut it. Sent once, too.
    Sco(Vec<u8>),
}

impl Message {
    /// Whether it belongs to an LE connection
    pub(crate) fn is_of_le_link(&self) -> bool {
        matches!(self, Message::Ll(_) | Message::LeAcl(_) | Message::LeAclTaken { .. })
    }
}

/// What both ends know an isochronous stream by; handles are each end's own
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamName {
    Cis {
        group: u8,
        stream: u8,
    },
    /// The broadcaster's handle of the group, and the number of the stream
    Bis {
        big: u8,
        index: u8,
    },
}

/// A whole SDU: how a host cut it does not show at the other end
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsoFrame {
    pub stream: StreamName,
    pub sequence: u16,
    /// The start of its SDU interval in µs
    pub stamp: u32,
    pub data: Vec<u8>,
}

/// What the central decided for a connected isochronous stream
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CisParameters {
    /// The ISO interval, in units of 1.25 ms
    pub interval: u16,
    pub sub_events: u8,
    /// µs from its first anchor point to the group's reference point
    pub sync_delay: u32,
    /// To the peripheral, and to the central
    pub directions: [Direction; 2],
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Direction {
    /// In µs
    pub sdu_interval: u32,
    /// The longest an SDU may take, in ms
    pub latency: u16,
    pub max_sdu: u16,
    pub max_pdu: u16,
    /// 1 or 2
    pub phy: u8,
    /// PDUs in an ISO interval; 0: nothing is sent this way
    pub burst: u8,
    /// ISO intervals a PDU is tried in
    pub flush_timeout: u8,
}

impl CisParameters {
    pub fn new(interval: u16, sub_events: u8, directions: [Direction; 2]) -> CisParameters {
        CisParameters { interval, sub_events, sync_delay: u32::from(interval) * 1250 / 2, directions }
    }

    /// In µs, for unframed SDUs (Core Vol 6 Part G, 3.2.1)
    pub fn transport_latency(&self, d: Direction) -> u32 {
        (self.sync_delay + u32::from(d.flush_timeout) * u32::from(self.interval) * 1250).saturating_sub(d.sdu_interval)
    }
}

/// One event of periodic advertising
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodicAdvertisement {
    /// The advertising set it belongs to
    pub set: u8,
    pub advertiser: LeAddr,
    pub sid: u8,
    /// In units of 1.25 ms
    pub interval: u16,
    pub phy: u8,
    pub data: Vec<u8>,
    /// The broadcast isochronous group it tells of
    pub group: Option<BigParameters>,
    pub rssi: i8,
}

/// What the broadcaster decided for a broadcast isochronous group
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigParameters {
    pub big: u8,
    /// Its streams have the numbers 1 to this one
    pub count: u8,
    /// The ISO interval, in units of 1.25 ms
    pub interval: u16,
    pub sub_events: u8,
    /// PDUs of a stream in an ISO interval
    pub burst: u8,
    /// How often each is sent
    pub repetitions: u8,
    pub max_pdu: u16,
    /// In µs
    pub sdu_interval: u32,
    pub max_sdu: u16,
    /// 1 or 2
    pub phy: u8,
    pub framing: u8,
    /// µs from the first packet of an event to its reference point
    pub sync_delay: u32,
    /// The Broadcast_Code of an encrypted group. The real one does not tell
    /// it: it shows when a packet cannot be decrypted. Here the codes are
    /// compared.
    pub code: Option<[u8; 16]>,
}

impl BigParameters {
    /// In µs, without pre-transmissions (Core Vol 6 Part G, 3.2.2)
    pub fn transport_latency(&self) -> u32 {
        (self.sync_delay + u32::from(self.interval) * 1250).saturating_sub(self.sdu_interval)
    }
}

/// What an advertising set sends, or its answer to a scan request
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advertisement {
    /// The set, for what is sent back
    pub handle: u8,
    pub advertiser: LeAddr,
    /// As in the parameters of an extended advertising set: connectable,
    /// scannable, directed, ..., legacy PDUs
    pub properties: u16,
    pub target: Option<LeAddr>,
    pub is_scan_response: bool,
    pub data: Vec<u8>,
    pub secondary_phy: u8,
    pub sid: u8,
    /// If the set tells
    pub tx_power: Option<i8>,
    /// Of the periodic advertising of the set, in units of 1.25 ms
    pub periodic_interval: Option<u16>,
    pub rssi: i8,
}

/// Answers to an advertisement. Like it, they are sent once: a controller
/// that hangs misses them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Advertising {
    ScanRequest {
        handle: u8,
        scanner: LeAddr,
    },
    ScanResponse(Advertisement),
    ConnectRequest {
        handle: u8,
        initiator: LeAddr,
        parameters: LeParameters,
    },
    /// The advertiser has the connection
    Connected {
        advertiser: LeAddr,
        parameters: LeParameters,
    },
}

/// On an LE connection, as the Link Layers do (Core Vol 6 Part B, 2.4.2)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ll {
    Terminate {
        reason: u8,
    },
    TerminateTaken,
    /// The connection went down on both sides
    Lost {
        reason: u8,
    },
    FeaturesRequest,
    Features([u8; 8]),
    VersionRequest,
    Version {
        version: u8,
        company: u16,
        subversion: u16,
    },
    /// The central's word: these are in force
    Update(LeParameters),
    /// The peripheral asks the central for an update
    UpdateRequest {
        interval_min: u16,
        parameters: LeParameters,
    },
    UpdateRejected {
        reason: u8,
    },
    /// The sender's packets have at most so many bytes from now on
    Length {
        octets: u16,
    },
    LengthTaken {
        octets: u16,
    },
    /// PHYs the sender would send and receive on, a bit each
    PhyRequest {
        tx: u8,
        rx: u8,
    },
    /// The PHYs in force, as the one who asked sees them
    Phy {
        tx: u8,
        rx: u8,
    },
    /// The real one sends no key: it shows when the first packet cannot be
    /// decrypted. Here the keys are compared.
    EncryptionRequest {
        random: [u8; 8],
        diversifier: u16,
        key: [u8; 16],
    },
    EncryptionStarted,
    EncryptionRejected {
        reason: u8,
    },
    /// The central wants a connected isochronous stream
    CisRequest {
        group: u8,
        stream: u8,
        parameters: CisParameters,
    },
    CisAccepted {
        group: u8,
        stream: u8,
    },
    CisRejected {
        group: u8,
        stream: u8,
        reason: u8,
    },
    /// The central took the answer: the stream is up on both sides
    CisStarted {
        group: u8,
        stream: u8,
    },
    CisTerminate {
        group: u8,
        stream: u8,
        reason: u8,
    },
    CisTerminateTaken {
        group: u8,
        stream: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InquiryAnswer {
    pub class_of_device: u32,
    /// The extended inquiry response its host wrote
    pub extended: Vec<u8>,
}

/// Before there is a connection
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Paging {
    Request {
        class_of_device: u32,
        may_switch: bool,
    },
    /// The page got through; the paged host decides now
    Reached,
    /// `switch`: the paged device becomes the central
    Accepted {
        switch: bool,
    },
    Rejected {
        reason: u8,
    },
    /// The paging side gave up
    Withdrawn,
    NameRequest,
    Name(Vec<u8>),
}

/// On a connection, as the Link Managers do (Core Vol 2 Part C)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lmp {
    Detach {
        reason: u8,
    },
    DetachTaken,
    /// The link went down without a goodbye
    Lost,
    /// None: the supported features without a page, as before version 2.0
    FeaturesRequest {
        page: Option<u8>,
    },
    Features {
        page: Option<u8>,
        last_page: u8,
        features: [u8; 8],
    },
    VersionRequest,
    Version {
        version: u8,
        company: u16,
        subversion: u16,
    },
    SwitchRequest,
    SwitchAnswer {
        status: u8,
    },
    /// `interval` 0: back to active mode
    SniffRequest {
        interval: u16,
    },
    SniffAnswer {
        interval: u16,
        status: u8,
    },
    SupervisionTimeout {
        slots: u16,
    },
    /// Proof of the link key. The real one is a challenge and a response;
    /// here the key itself is compared.
    Authenticate {
        key: [u8; 16],
    },
    Authenticated {
        status: u8,
    },
    IoCapabilityRequest(IoCapability),
    IoCapabilityAnswer(IoCapability),
    /// What public keys and nonces give both sides
    PairingValues(PairingValues),
    /// This side's user agreed; the passkey, if one was shown or typed
    PairingConfirmed {
        passkey: Option<u32>,
    },
    PairingFailed {
        reason: u8,
    },
    Keypress(u8),
    /// `key_size`: the longest the sender can do; `aes`: it can do AES-CCM
    EncryptionRequest {
        on: bool,
        key_size: u8,
        aes: bool,
    },
    EncryptionAnswer {
        on: bool,
        key_size: u8,
        aes: bool,
    },
    /// The sender wants a synchronous connection: eSCO, or SCO
    SyncRequest {
        esco: bool,
        air_mode: u8,
        class_of_device: u32,
        terms: SyncTerms,
    },
    SyncAccepted(SyncParameters),
    SyncRejected {
        reason: u8,
    },
    /// Other parameters for the eSCO connection
    SyncChange(SyncParameters),
    SyncChangeTaken(SyncParameters),
    SyncRemove {
        reason: u8,
    },
    SyncRemoveTaken,
}

/// What a host asks of a synchronous connection; None: it does not care
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncTerms {
    /// From and to the central's host, or the acceptor's: in bytes a second
    pub bandwidth: [Option<u32>; 2],
    /// The interval and its window, in slots
    pub latency: Option<u16>,
    /// Retransmissions of a packet
    pub effort: Option<u8>,
    /// The packet types that may be used, a bit each
    pub types: u16,
}

/// What the controllers agreed on
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncParameters {
    /// From one packet to the next, in slots
    pub interval: u16,
    /// Slots for retransmissions
    pub window: u16,
    /// Bytes in a packet, each way
    pub length: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoCapability {
    pub capability: u8,
    pub oob: u8,
    pub requirements: u8,
    /// Host and controller do Secure Connections
    pub secure_connections: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairingValues {
    pub number: u32,
    pub passkey: u32,
    pub link_key: [u8; 16],
}

/// One ACL packet on its way, as the host cut it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclFrame {
    pub sequence: u64,
    /// The first packet of an L2CAP frame
    pub first: bool,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Envelope {
    pub from: BdAddr,
    /// None: every other controller
    pub to: Option<BdAddr>,
    pub message: Message,
}

impl Envelope {
    pub fn is_between(&self, a: BdAddr, b: BdAddr) -> bool {
        (self.from, self.to) == (a, Some(b)) || (self.from, self.to) == (b, Some(a))
    }
}

/// What a controller asks of the link
#[derive(Debug)]
pub(crate) enum Outgoing {
    Send(Envelope),
    /// Takes back frames that did not get through yet
    Discard {
        to: BdAddr,
        sequences: Vec<u64>,
    },
    /// The connection to that controller is gone: nothing of it arrives
    Forget {
        peer: BdAddr,
    },
    /// ... the LE connection
    ForgetLe {
        peer: BdAddr,
    },
}
