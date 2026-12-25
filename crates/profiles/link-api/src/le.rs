//! LE devices: addresses, what a scan finds, the GATT services of a
//! connected device, and the LE keys of a classic device.

use std::fmt;

/// An LE address as printed (most significant octet first, like
/// [`crate::parse_addr`]) plus its address type (public 0, random 1, as
/// HCI and BTstack number them)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LeAddr {
    pub addr: [u8; 6],
    pub addr_type: u8,
}

impl LeAddr {
    pub const PUBLIC: u8 = 0;
    pub const RANDOM: u8 = 1;

    /// A resolvable private address (random, top bits 0b01): it changes
    /// every few minutes; the identity behind it is found with the IRK
    pub fn is_rpa(&self) -> bool {
        self.addr_type == LeAddr::RANDOM && self.addr[0] & 0xC0 == 0x40
    }
}

impl fmt::Display for LeAddr {
    /// "XX:XX:XX:XX:XX:XX" (the type is not shown, as in v1's log lines)
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::addr_str(&self.addr))
    }
}

/// A device of the LE core: stable while the stack runs (from 0 at each
/// start, v1's `int` id). A device using resolvable private addresses keeps
/// its id across RPAs once its identity is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LeDeviceId(pub u32);

impl fmt::Display for LeDeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What a hearing aid says in its advertising (the ASHA service data)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HearingAidAdvert {
    /// The right side (else the left)
    pub right: bool,
    /// One of a pair
    pub binaural: bool,
    /// The first four bytes of the HiSyncId, the same on both sides of a pair
    pub set: [u8; 4],
}

/// How an advertiser advertises: its latest advertising report
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LeAdvertType {
    /// An extended advertising report (`event_type` is its 16-bit one)
    pub extended: bool,
    pub event_type: u16,
    /// Extended: 1 = 1M, 2 = 2M, 3 = Coded; 0 = none
    pub primary_phy: u8,
    pub secondary_phy: u8,
}

impl LeScanResult {
    /// The advertising type for the log, e.g. "legacy 0 (ADV_IND,
    /// connectable)" or "extended 0x0001 (connectable), PHY 1M / 2M"
    pub fn advert_kind(&self) -> String {
        let Some(a) = self.advert else { return "unknown (scan response only)".into() };
        let phy = |p: u8| match p {
            1 => "1M",
            2 => "2M",
            3 => "Coded",
            _ => "none",
        };
        if a.extended {
            let bits = [(0x01, "connectable"), (0x02, "scannable"), (0x04, "directed"), (0x10, "legacy PDU")];
            let set: Vec<&str> =
                bits.iter().filter(|(bit, _)| a.event_type & bit != 0).map(|(_, name)| *name).collect();
            let set = if set.is_empty() { "not connectable".to_string() } else { set.join(", ") };
            format!("extended 0x{:04X} ({set}), PHY {} / {}", a.event_type, phy(a.primary_phy), phy(a.secondary_phy))
        } else {
            let name = match a.event_type {
                0 => "ADV_IND, connectable",
                1 => "ADV_DIRECT_IND, directed",
                2 => "ADV_SCAN_IND, not connectable",
                3 => "ADV_NONCONN_IND, not connectable",
                _ => "unknown",
            };
            format!("legacy {} ({name})", a.event_type)
        }
    }

    /// The device asks a central it knows to connect: connectable, with
    /// an ASCS / CAS targeted announcement or advertising directed at the
    /// PC (legacy ADV_DIRECT_IND, or an extended report's directed bit)
    pub fn asks_to_connect(&self) -> bool {
        let directed =
            self.advert.is_some_and(|a| if a.extended { a.event_type & 0x04 != 0 } else { a.event_type == 1 });
        self.connectable && (self.targeted || directed)
    }
}

/// One advertiser an LE scan saw ([`crate::GattClient::le_scan`]; v1
/// ScanResult)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LeScanResult {
    /// As advertised (connect with this)
    pub addr: LeAddr,
    /// `addr` is an RPA that SM resolved with the IRK of a bond: the
    /// bonded device's identity address
    pub identity: Option<LeAddr>,
    pub name: String,
    pub rssi: i8,
    pub appearance: u16,
    /// ASCS / PACS / CAS advertised (or a module said so)
    pub le_audio: bool,
    /// `le_audio` only for an audio appearance: no LE Audio service or set
    /// advertised (a classic headset's LE side for its app often looks so)
    pub appearance_only: bool,
    pub connectable: bool,
    /// The latest advertising report (not a scan response), for the log
    pub advert: Option<LeAdvertType>,
    /// Service UUIDs and service data UUIDs
    pub uuids16: Vec<u16>,
    /// ASCS service data: available sink contexts
    pub ascs_sink_contexts: u16,
    /// ASCS / CAS targeted announcement
    pub targeted: bool,
    /// CSIP Resolvable Set Identifier
    pub rsi: Option<[u8; 6]>,
    /// CSIP module: the coordinated set the advertiser belongs to
    pub set_id: Option<u32>,
    /// ASHA module: the advertiser is a hearing aid
    pub hearing_aid: Option<HearingAidAdvert>,
    /// Module annotation for the UI / log
    pub note: String,
    /// Last raw advertising data
    pub adv: Vec<u8>,
    /// Last raw scan response data
    pub scan_rsp: Vec<u8>,
    /// The last extended report of `adv` / `scan_rsp` said more data
    /// follows (the next one is appended)
    pub adv_more: bool,
    pub rsp_more: bool,
}

/// A device as the LE core sees it (a copy; v1 DeviceInfo)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeDeviceInfo {
    pub id: LeDeviceId,
    /// The identity once known, else the address it was connected with
    pub addr: LeAddr,
    pub name: String,
    pub connected: bool,
    pub ready: bool,
    /// HCI reason the link last went down (0 since a connect)
    pub last_error: u8,
    pub sink_locations: u32,
    pub sink_ases: usize,
    /// GATT has the Audio Stream Control Service: an LE Audio device
    /// (`ready`: the services were read)
    pub has_ascs: bool,
    /// Short summary of the sink PAC records
    pub pacs: String,
    pub source_locations: u32,
    /// Source ASEs (a microphone)
    pub source_ases: usize,
    /// Short summary of the source PAC records (empty without any)
    pub source_pacs: String,
    /// TMAP / GMAP roles as read ("TMAP: UMR, GMAP: UGT (...)"); empty
    /// while unknown or without TMAS / GMAS
    pub roles: String,
}

/// A characteristic of a connected device's GATT services
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeGattChar {
    /// 0 for a 128-bit UUID
    pub uuid16: u16,
    /// As printed, most significant octet first (BTstack's order)
    pub uuid128: [u8; 16],
    /// Declaration
    pub start_handle: u16,
    pub value_handle: u16,
    /// Last descriptor
    pub end_handle: u16,
    /// ATT_PROPERTY_* of its declaration
    pub properties: u16,
}

/// A service of a connected device's GATT services
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeGattService {
    /// 0 for a 128-bit UUID
    pub uuid16: u16,
    pub uuid128: [u8; 16],
    pub start_handle: u16,
    pub end_handle: u16,
    /// false: secondary, found as an included service
    pub primary: bool,
    /// Start handle of the including service (secondary)
    pub included_by: u16,
    pub chars: Vec<LeGattChar>,
}

/// A GATT call of a connected device: the device is gone or gave no
/// answer (not an ATT error)
pub const LE_NO_ANSWER: u8 = 0xFF;

/// The LE keys BlueCaster has of a classic device
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeKeys {
    /// The identity address the device gave (public 0 / random 1, as
    /// [`LeAddr::addr_type`]), its classic address when it gave none
    pub identity_addr_type: u8,
    pub identity_addr: [u8; 6],
    /// The device's IRK, most significant octet first; None when it gave
    /// none
    pub irk: Option<[u8; 16]>,
    /// The LTK, most significant octet first; None when there is none
    pub ltk: Option<[u8; 16]>,
    /// The LTK's encryption key size (octets)
    pub key_size: u8,
    /// Which new bond of the device this is: a counter, raised with each
    /// bond its classic pairing or Windows gave (0: from before it was
    /// kept). Nothing of the keys: a new pairing tells apart without them.
    pub generation: u32,
}
