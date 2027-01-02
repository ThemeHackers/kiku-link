//! The PC's GATT server: what a headset reads from the audio source. GAP and
//! GATT are here, the modules add theirs (GMCS, GTBS, TMAS, GMAS) with a
//! [`Builder`] before [`GattServer::start`].
//!
//! [`answer`] makes the answer to a device's request out of the attributes
//! and an [`Access`], which reads and writes the values that are not fixed.
//! The CCC descriptor of a characteristic that notifies or indicates is at
//! its value's handle + 1 and is kept here; [`super::core`] keeps what bonded
//! devices wrote there with their bonds. A database whose hash differs from
//! the stored one drops those, and devices that asked for it are told with
//! Service Changed. The handles up to the CCC of Service Changed must stay as
//! they are in every version.
//!
//! No thread, no clock and no stack in here.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub use le_audio::db_hash::AttUuid;
use le_audio::db_hash::{HashAttr, database_hash, hash_input};
use le_audio::defs::{
    UUID_CHR_APPEARANCE, UUID_CHR_DATABASE_HASH, UUID_CHR_DEVICE_NAME, UUID_CHR_SERVER_SUPPORTED_FEATURES,
    UUID_CHR_SERVICE_CHANGED, UUID_SERVICE_GAP, UUID_SERVICE_GATT,
};

/// Properties of [`Builder::add_characteristic`]
pub const ATT_PROPERTY_READ: u16 = 0x02;
pub const ATT_PROPERTY_WRITE_WITHOUT_RESPONSE: u16 = 0x04;
pub const ATT_PROPERTY_WRITE: u16 = 0x08;
pub const ATT_PROPERTY_NOTIFY: u16 = 0x10;
pub const ATT_PROPERTY_INDICATE: u16 = 0x20;

/// What a link must have for a read or a write
pub const ATT_SECURITY_NONE: u8 = 0;
pub const ATT_SECURITY_ENCRYPTED: u8 = 1;

/// Bits of a CCC
pub const CCC_NOTIFY: u16 = 1;
pub const CCC_INDICATE: u16 = 2;

pub const ATT_DEFAULT_MTU: u16 = 23;

/// GAP Appearance: Generic Computer
pub const APPEARANCE_COMPUTER: u16 = 0x0080;

/// ATT error codes
pub mod error {
    pub const INVALID_HANDLE: u8 = 0x01;
    pub const READ_NOT_PERMITTED: u8 = 0x02;
    pub const WRITE_NOT_PERMITTED: u8 = 0x03;
    pub const INVALID_PDU: u8 = 0x04;
    pub const INSUFFICIENT_AUTHENTICATION: u8 = 0x05;
    pub const REQUEST_NOT_SUPPORTED: u8 = 0x06;
    pub const INVALID_OFFSET: u8 = 0x07;
    pub const PREPARE_QUEUE_FULL: u8 = 0x09;
    pub const ATTRIBUTE_NOT_FOUND: u8 = 0x0A;
    pub const INVALID_LENGTH: u8 = 0x0D;
    pub const UNLIKELY: u8 = 0x0E;
    pub const UNSUPPORTED_GROUP_TYPE: u8 = 0x10;
}

const PRIMARY_SERVICE: u16 = 0x2800;
const SECONDARY_SERVICE: u16 = 0x2801;
const CHARACTERISTIC: u16 = 0x2803;
const CCC: u16 = 0x2902;

/// The longest value there is, and so of a prepared write
const MAX_VALUE: usize = 512;
/// Parts of prepared writes a link may have waiting
const MAX_PREPARED: usize = 64;
/// An indication not confirmed by then never will be
const CONFIRM_MS: u32 = 30_000;

/// A read of a module's characteristic
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttRead {
    pub con: u16,
    /// Of the value
    pub handle: u16,
    /// Above 0: the rest of a long read
    pub offset: u16,
}

/// A write of a module's characteristic: the whole value
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttWrite<'a> {
    pub con: u16,
    /// Of the value
    pub handle: u16,
    pub value: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Fixed(Vec<u8>),
    /// A characteristic's value; of no module: Service Changed, Appearance
    Value {
        owner: Option<usize>,
    },
    /// Of this value
    Ccc(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Attr {
    handle: u16,
    uuid: AttUuid,
    kind: Kind,
    properties: u16,
    read_encrypted: bool,
    write_encrypted: bool,
}

fn uuid_bytes(uuid: &AttUuid) -> Vec<u8> {
    match uuid {
        AttUuid::Uuid16(u) => u.to_le_bytes().to_vec(),
        AttUuid::Uuid128(u) => u.to_vec(),
    }
}

/// The attributes, in the order of their handles: 1 and up without a gap
#[derive(Debug, Default)]
pub struct Database(Vec<Attr>);

impl Database {
    fn at(&self, handle: u16) -> Option<&Attr> {
        self.0.get(usize::from(handle).checked_sub(1)?)
    }

    fn range(&self, start: u16, end: u16) -> impl Iterator<Item = &Attr> {
        self.0.iter().filter(move |a| (start..=end).contains(&a.handle))
    }

    /// The last attribute of the service that starts at `start`
    fn service_end(&self, start: u16) -> u16 {
        let next = self.0.iter().find(|a| a.handle > start && is_service(&a.uuid)).map(|a| a.handle - 1);
        next.unwrap_or(self.0.len() as u16)
    }

    pub fn owner(&self, handle: u16) -> Option<usize> {
        match self.at(handle)?.kind {
            Kind::Value { owner } => owner,
            _ => None,
        }
    }

    fn hash(&self) -> [u8; 16] {
        let all: Vec<HashAttr> = self
            .0
            .iter()
            .map(|a| {
                let value = if let Kind::Fixed(v) = &a.kind { v.clone() } else { Vec::new() };
                HashAttr { handle: a.handle, uuid: a.uuid, value }
            })
            .collect();
        database_hash(&hash_input(&all))
    }
}

fn is_service(uuid: &AttUuid) -> bool {
    matches!(uuid, AttUuid::Uuid16(PRIMARY_SERVICE | SECONDARY_SERVICE))
}

/// Adds a module's services: what is added here is that module's
pub struct Builder<'a> {
    server: &'a mut GattServer,
    owner: usize,
}

impl Builder<'_> {
    /// Its handle
    pub fn begin_service(&mut self, uuid: AttUuid, primary: bool) -> u16 {
        self.server.add_service(uuid, primary)
    }

    /// The handle of its value. `properties`: `ATT_PROPERTY_*`, the other
    /// two: `ATT_SECURITY_*`.
    pub fn add_characteristic(&mut self, uuid: AttUuid, properties: u16, read: u8, write: u8) -> u16 {
        self.server.add_char(uuid, properties, read, write, Kind::Value { owner: Some(self.owner) })
    }

    /// These values stay out of captures: what plays, who calls
    pub fn keep_out_of_captures(&mut self, value_handles: impl IntoIterator<Item = u16>) {
        self.server.private_values.extend(value_handles);
    }

    /// The service's last handle
    pub fn end_service(&mut self) -> u16 {
        self.server.building.len() as u16
    }
}

/// Something for a device
#[derive(Debug, Clone, PartialEq, Eq)]
struct Told {
    con: u16,
    handle: u16,
    value: Vec<u8>,
    indication: bool,
}

/// The server's state: who wants to be told what, and what is on its way
#[derive(Default)]
pub struct GattServer {
    building: Vec<Attr>,
    db: Arc<Database>,
    pub private_values: Vec<u16>,
    /// (con, value handle)
    ccc: BTreeMap<(u16, u16), u16>,
    /// Links whose CCCs changed since [`GattServer::take_changed`]
    changed: Vec<u16>,
    /// Parts of writes: handle, offset, data
    prepared: HashMap<u16, Vec<(u16, u16, Vec<u8>)>>,
    mtus: HashMap<u16, u16>,
    outbox: Vec<Told>,
    /// Links with an indication not confirmed yet, and since when
    indicating: HashMap<u16, u32>,
    started: bool,
    service_changed: u16,
    appearance: u16,
    appearance_value: u16,
}

impl GattServer {
    /// Tells `con` if it asked for notifications of this value. False: it
    /// did not.
    pub fn notify(&mut self, con: u16, value_handle: u16, value: &[u8]) -> bool {
        self.tell(con, value_handle, value, false)
    }

    fn tell(&mut self, con: u16, handle: u16, value: &[u8], indication: bool) -> bool {
        let bit = if indication { CCC_INDICATE } else { CCC_NOTIFY };
        let wanted = self.started && self.client_config(con, handle) & bit != 0;
        if wanted {
            self.outbox.push(Told { con, handle, value: value.to_vec(), indication });
        }
        wanted
    }

    /// What `con` wrote to the CCC of this value
    pub fn client_config(&self, con: u16, value_handle: u16) -> u16 {
        self.ccc.get(&(con, value_handle)).copied().unwrap_or(0)
    }

    /// Links that wrote any
    pub fn clients(&self) -> Vec<u16> {
        let mut all: Vec<u16> = self.ccc.keys().map(|k| k.0).collect();
        all.dedup();
        all
    }

    pub fn mtu(&self, con: u16) -> u16 {
        self.mtus.get(&con).copied().unwrap_or(ATT_DEFAULT_MTU)
    }

    /// GAP and GATT
    pub fn build_base(&mut self, device_name: &str) {
        let fixed = |v: &[u8]| Kind::Fixed(v.to_vec());
        self.add_service(AttUuid::Uuid16(UUID_SERVICE_GAP), true);
        let name = fixed(device_name.as_bytes());
        self.add_char(AttUuid::Uuid16(UUID_CHR_DEVICE_NAME), ATT_PROPERTY_READ, 0, 0, name);
        self.set_appearance(APPEARANCE_COMPUTER);
        let owned = Kind::Value { owner: None };
        self.appearance = self.add_char(AttUuid::Uuid16(UUID_CHR_APPEARANCE), ATT_PROPERTY_READ, 0, 0, owned);
        self.add_service(AttUuid::Uuid16(UUID_SERVICE_GATT), true);
        let of_ours = Kind::Value { owner: None };
        self.service_changed =
            self.add_char(AttUuid::Uuid16(UUID_CHR_SERVICE_CHANGED), ATT_PROPERTY_INDICATE, 0, 0, of_ours);
        self.add_char(AttUuid::Uuid16(UUID_CHR_DATABASE_HASH), ATT_PROPERTY_READ, 0, 0, fixed(&[0; 16]));
        // No feature (no EATT). Phones read it while they check what they
        // know of this server; without it, the service discovery of some
        // never goes on.
        self.add_char(AttUuid::Uuid16(UUID_CHR_SERVER_SUPPORTED_FEATURES), ATT_PROPERTY_READ, 0, 0, fixed(&[0]));
    }

    pub fn builder(&mut self, owner: usize) -> Builder<'_> {
        Builder { server: self, owner }
    }

    fn add(&mut self, uuid: AttUuid, kind: Kind, properties: u16, read: u8, write: u8) -> u16 {
        let handle = self.building.len() as u16 + 1;
        let (read_encrypted, write_encrypted) = (read != ATT_SECURITY_NONE, write != ATT_SECURITY_NONE);
        self.building.push(Attr { handle, uuid, kind, properties, read_encrypted, write_encrypted });
        handle
    }

    fn add_service(&mut self, uuid: AttUuid, primary: bool) -> u16 {
        let declared = if primary { PRIMARY_SERVICE } else { SECONDARY_SERVICE };
        self.add(AttUuid::Uuid16(declared), Kind::Fixed(uuid_bytes(&uuid)), ATT_PROPERTY_READ, 0, 0)
    }

    fn add_char(&mut self, uuid: AttUuid, properties: u16, read: u8, write: u8, kind: Kind) -> u16 {
        let value = self.building.len() as u16 + 2;
        let mut declared = vec![properties as u8];
        declared.extend(value.to_le_bytes());
        declared.extend(uuid_bytes(&uuid));
        self.add(AttUuid::Uuid16(CHARACTERISTIC), Kind::Fixed(declared), ATT_PROPERTY_READ, 0, 0);
        self.add(uuid, kind, properties, read, write);
        if properties & (ATT_PROPERTY_NOTIFY | ATT_PROPERTY_INDICATE) != 0 {
            let both = ATT_PROPERTY_READ | ATT_PROPERTY_WRITE;
            self.add(AttUuid::Uuid16(CCC), Kind::Ccc(value), both, ATT_SECURITY_NONE, write);
        }
        value
    }

    /// The database is complete: its hash
    pub fn start(&mut self) -> [u8; 16] {
        let mut db = Database(std::mem::take(&mut self.building));
        let hash = db.hash();
        if let Some(a) = db.0.iter_mut().find(|a| a.uuid == AttUuid::Uuid16(UUID_CHR_DATABASE_HASH)) {
            a.kind = Kind::Fixed(hash.to_vec());
        }
        tracing::info!("LE Audio: GATT server started ({} attributes)", db.0.len());
        self.db = Arc::new(db);
        self.started = true;
        hash
    }

    pub fn database(&self) -> Arc<Database> {
        self.db.clone()
    }

    /// GAP's Appearance: what kind of device this side is
    pub fn set_appearance(&mut self, value: u16) {
        self.appearance_value = value;
    }

    // ---- links ----

    pub fn on_mtu(&mut self, con: u16, mtu: u16) {
        self.mtus.insert(con, mtu);
    }

    /// A device's CCCs of an earlier link, under those it wrote on this one
    /// already. `changed`: the database is another one than it knows.
    pub fn restore(&mut self, con: u16, configs: &[(u16, u16)], changed: bool) {
        for &(handle, value) in configs {
            if matches!(self.db.at(handle).map(|a| a.uuid), Some(uuid) if !is_service(&uuid)) {
                self.ccc.entry((con, handle)).or_insert(value);
            }
        }
        if changed {
            let sc = self.service_changed;
            *self.ccc.entry((con, sc)).or_default() |= CCC_INDICATE;
            self.tell(con, sc, &[0x01, 0x00, 0xFF, 0xFF], true);
        }
    }

    /// Of a stored set of CCCs, those another database leaves; and whether
    /// the device is to be told
    pub fn after_change(&self, configs: &[(u16, u16)]) -> (Vec<(u16, u16)>, bool) {
        let kept: Vec<_> =
            configs.iter().copied().filter(|c| c.0 == self.service_changed && c.1 & CCC_INDICATE != 0).collect();
        let tell = !kept.is_empty();
        (kept, tell)
    }

    pub fn configs(&self, con: u16) -> Vec<(u16, u16)> {
        self.ccc.range((con, 0)..=(con, u16::MAX)).filter(|c| *c.1 != 0).map(|(k, v)| (k.1, *v)).collect()
    }

    /// Links whose CCCs are to be stored
    pub fn take_changed(&mut self) -> Vec<u16> {
        std::mem::take(&mut self.changed)
    }

    pub fn on_disconnected(&mut self, con: u16) {
        self.ccc.retain(|k, _| k.0 != con);
        self.changed.retain(|c| *c != con);
        self.prepared.remove(&con);
        self.outbox.retain(|t| t.con != con);
        self.indicating.remove(&con);
        self.mtus.remove(&con);
    }

    pub fn on_confirmed(&mut self, con: u16) {
        self.indicating.remove(&con);
    }

    /// The PDUs to send now: an indication waits until the one before it was
    /// confirmed
    pub fn take_outbox(&mut self, now_ms: u32) -> Vec<(u16, Vec<u8>)> {
        let mut out = Vec::new();
        let mut waits = Vec::new();
        for t in std::mem::take(&mut self.outbox) {
            if t.indication {
                let since = self.indicating.get(&t.con);
                if since.is_some_and(|s| now_ms.wrapping_sub(*s) < CONFIRM_MS) {
                    waits.push(t);
                    continue;
                }
                self.indicating.insert(t.con, now_ms);
            }
            let mut pdu = vec![if t.indication { 0x1D } else { 0x1B }];
            pdu.extend(t.handle.to_le_bytes());
            pdu.extend(&t.value[..t.value.len().min(usize::from(self.mtu(t.con)) - 3)]);
            out.push((t.con, pdu));
        }
        self.outbox = waits;
        out
    }

    // ---- for an [`Access`] ----

    /// The value of a CCC, of the Appearance, or of Service Changed
    /// (nothing). None: a module's.
    pub fn read_own(&self, con: u16, handle: u16) -> Option<Vec<u8>> {
        match self.db.at(handle)?.kind {
            Kind::Ccc(value) => Some(self.client_config(con, value).to_le_bytes().to_vec()),
            Kind::Value { owner: Some(_) } => None,
            _ if handle == self.appearance => Some(self.appearance_value.to_le_bytes().to_vec()),
            _ => Some(Vec::new()),
        }
    }

    /// Writes a CCC. None: a module's value.
    pub fn write_own(&mut self, con: u16, handle: u16, value: &[u8]) -> Option<Result<(), u8>> {
        match self.db.at(handle)?.kind {
            Kind::Ccc(of) => {
                let Ok(config) = <[u8; 2]>::try_from(value) else { return Some(Err(error::INVALID_LENGTH)) };
                let config = u16::from_le_bytes(config);
                if self.ccc.insert((con, of), config) != Some(config) && !self.changed.contains(&con) {
                    self.changed.push(con);
                }
                Some(Ok(()))
            }
            Kind::Value { owner: Some(_) } => None,
            _ => Some(Err(error::WRITE_NOT_PERMITTED)),
        }
    }

    /// Keeps a part of a long write. False: no more room.
    pub fn prepare(&mut self, con: u16, handle: u16, offset: u16, part: &[u8]) -> bool {
        let parts = self.prepared.entry(con).or_default();
        let room = parts.len() < MAX_PREPARED;
        if room {
            parts.push((handle, offset, part.to_vec()));
        }
        room
    }

    /// The values written in parts, in the order they were begun; else the
    /// handle whose parts do not fit and the error
    pub fn take_prepared(&mut self, con: u16) -> Result<Written, (u16, u8)> {
        let mut values = Written::new();
        for (handle, offset, part) in self.prepared.remove(&con).unwrap_or_default() {
            let i = values.iter().position(|v| v.0 == handle).unwrap_or_else(|| {
                values.push((handle, Vec::new()));
                values.len() - 1
            });
            let v = &mut values[i].1;
            if usize::from(offset) != v.len() {
                return Err((handle, error::INVALID_OFFSET));
            }
            if v.len() + part.len() > MAX_VALUE {
                return Err((handle, error::INVALID_LENGTH));
            }
            v.extend(part);
        }
        Ok(values)
    }
}

/// Handles, and what goes there
type Written = Vec<(u16, Vec<u8>)>;

/// The values that are not fixed, and the writes
pub trait Access {
    /// The whole value; `offset` tells the rest of a long read
    fn read(&mut self, handle: u16, offset: u16) -> Result<Vec<u8>, u8>;
    fn write(&mut self, handle: u16, value: &[u8]) -> Result<(), u8>;
    fn prepare(&mut self, handle: u16, offset: u16, part: &[u8]) -> Result<(), u8>;
    /// The parts prepared are written, or dropped; the handle a refusal is
    /// about, and the error
    fn execute(&mut self, write: bool) -> Result<(), (u16, u8)>;
}

type Refused = (u16, u8);

fn u16_at(p: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*p.get(at)?, *p.get(at + 1)?]))
}

struct Request<'a> {
    db: &'a Database,
    encrypted: bool,
    mtu: usize,
    access: &'a mut dyn Access,
}

impl Request<'_> {
    fn attr(&self, handle: u16) -> Result<&Attr, Refused> {
        self.db.at(handle).ok_or((handle, error::INVALID_HANDLE))
    }

    fn read(&mut self, handle: u16, offset: u16) -> Result<Vec<u8>, Refused> {
        let a = self.attr(handle)?;
        if a.properties & ATT_PROPERTY_READ == 0 {
            return Err((handle, error::READ_NOT_PERMITTED));
        }
        if a.read_encrypted && !self.encrypted {
            return Err((handle, error::INSUFFICIENT_AUTHENTICATION));
        }
        let value = match &a.kind {
            Kind::Fixed(v) => v.clone(),
            _ => self.access.read(handle, offset).map_err(|e| (handle, e))?,
        };
        match value.get(usize::from(offset)..) {
            Some(rest) => Ok(rest.to_vec()),
            None => Err((handle, error::INVALID_OFFSET)),
        }
    }

    fn may_write(&self, handle: u16, command: bool) -> Result<(), Refused> {
        let a = self.attr(handle)?;
        let needs = if command { ATT_PROPERTY_WRITE_WITHOUT_RESPONSE } else { ATT_PROPERTY_WRITE };
        if a.properties & needs == 0 || matches!(a.kind, Kind::Fixed(_)) {
            return Err((handle, error::WRITE_NOT_PERMITTED));
        }
        if a.write_encrypted && !self.encrypted {
            return Err((handle, error::INSUFFICIENT_AUTHENTICATION));
        }
        Ok(())
    }

    fn range(p: &[u8]) -> Result<(u16, u16), Refused> {
        let (Some(start), Some(end)) = (u16_at(p, 1), u16_at(p, 3)) else { return Err((0, error::INVALID_PDU)) };
        if start == 0 || start > end { Err((start, error::INVALID_HANDLE)) } else { Ok((start, end)) }
    }

    fn uuid(p: &[u8]) -> Result<AttUuid, Refused> {
        /// 0000xxxx-0000-1000-8000-00805F9B34FB, the way it is sent
        const BASE: [u8; 12] = [0xFB, 0x34, 0x9B, 0x5F, 0x80, 0, 0, 0x80, 0, 0x10, 0, 0];
        match p.len() {
            2 => Ok(AttUuid::Uuid16(u16::from_le_bytes([p[0], p[1]]))),
            16 if p[..12] == BASE && p[14..] == [0, 0] => Ok(AttUuid::Uuid16(u16::from_le_bytes([p[12], p[13]]))),
            16 => Ok(AttUuid::Uuid128(p.try_into().unwrap_or_default())),
            _ => Err((0, error::INVALID_PDU)),
        }
    }

    fn answer(&mut self, p: &[u8]) -> Result<Vec<u8>, Refused> {
        let mtu = self.mtu;
        let handle = || u16_at(p, 1).ok_or((0, error::INVALID_PDU));
        match p[0] {
            // Find Information
            0x04 => {
                let (start, end) = Self::range(p)?;
                let mut out = vec![0x05, 0];
                for a in self.db.range(start, end) {
                    let uuid = uuid_bytes(&a.uuid);
                    let format = if uuid.len() == 2 { 1 } else { 2 };
                    if (out[1] != 0 && out[1] != format) || out.len() + 2 + uuid.len() > mtu {
                        break;
                    }
                    out[1] = format;
                    out.extend(a.handle.to_le_bytes());
                    out.extend(uuid);
                }
                found(out, 2, start)
            }
            // Find By Type Value
            0x06 => {
                let (start, end) = Self::range(p)?;
                let (Some(kind), value) = (u16_at(p, 5), p.get(7..).unwrap_or_default()) else {
                    return Err((0, error::INVALID_PDU));
                };
                let mut out = vec![0x07];
                for a in self.db.range(start, end).filter(|a| a.uuid == AttUuid::Uuid16(kind)) {
                    let same = matches!(&a.kind, Kind::Fixed(v) if v == value);
                    if same && out.len() + 4 <= mtu {
                        let last = if is_service(&a.uuid) { self.db.service_end(a.handle) } else { a.handle };
                        out.extend(a.handle.to_le_bytes());
                        out.extend(last.to_le_bytes());
                    }
                }
                found(out, 1, start)
            }
            // Read By Type
            0x08 => {
                let (start, end) = Self::range(p)?;
                let uuid = Self::uuid(&p[5..])?;
                let of_type: Vec<u16> =
                    self.db.range(start, end).filter(|a| a.uuid == uuid).map(|a| a.handle).collect();
                let mut out = vec![0x09, 0];
                for h in of_type {
                    let value = match self.read(h, 0) {
                        Ok(v) => v,
                        Err(e) if out.len() == 2 => return Err(e),
                        Err(_) => break,
                    };
                    let len = value.len().min(mtu - 4).min(253) + 2;
                    if (out[1] != 0 && usize::from(out[1]) != len) || out.len() + len > mtu {
                        break;
                    }
                    out[1] = len as u8;
                    out.extend(h.to_le_bytes());
                    out.extend(&value[..len - 2]);
                }
                found(out, 2, start)
            }
            // Read
            0x0A => {
                let value = self.read(handle()?, 0)?;
                Ok([&[0x0B], &value[..value.len().min(mtu - 1)]].concat())
            }
            // Read Blob
            0x0C => {
                let offset = u16_at(p, 3).ok_or((0, error::INVALID_PDU))?;
                let value = self.read(handle()?, offset)?;
                Ok([&[0x0D], &value[..value.len().min(mtu - 1)]].concat())
            }
            // Read Multiple, and with lengths
            code @ (0x0E | 0x20) => {
                if p.len() < 5 || p.len().is_multiple_of(2) {
                    return Err((0, error::INVALID_PDU));
                }
                let mut out = vec![code + 1];
                for h in p[1..].as_chunks().0 {
                    let value = self.read(u16::from_le_bytes(*h), 0)?;
                    if code == 0x20 {
                        out.extend((value.len() as u16).to_le_bytes());
                    }
                    out.extend(value);
                }
                out.truncate(mtu);
                Ok(out)
            }
            // Read By Group Type
            0x10 => {
                let (start, end) = Self::range(p)?;
                let uuid = Self::uuid(&p[5..])?;
                if !is_service(&uuid) {
                    return Err((start, error::UNSUPPORTED_GROUP_TYPE));
                }
                let mut out = vec![0x11, 0];
                for a in self.db.range(start, end).filter(|a| a.uuid == uuid) {
                    let Kind::Fixed(value) = &a.kind else { continue };
                    let len = value.len() + 4;
                    if (out[1] != 0 && usize::from(out[1]) != len) || out.len() + len > mtu {
                        break;
                    }
                    out[1] = len as u8;
                    out.extend(a.handle.to_le_bytes());
                    out.extend(self.db.service_end(a.handle).to_le_bytes());
                    out.extend(value);
                }
                found(out, 2, start)
            }
            // Write Request, Write Command
            code @ (0x12 | 0x52) => {
                let h = handle()?;
                self.may_write(h, code == 0x52)?;
                self.access.write(h, &p[3..]).map_err(|e| (h, e))?;
                Ok(vec![0x13])
            }
            // Prepare Write
            0x16 => {
                let (h, Some(offset)) = (handle()?, u16_at(p, 3)) else { return Err((0, error::INVALID_PDU)) };
                self.may_write(h, false)?;
                self.access.prepare(h, offset, &p[5..]).map_err(|e| (h, e))?;
                Ok([&[0x17], &p[1..]].concat())
            }
            // Execute Write
            0x18 => {
                let &[_, flag @ 0..=1] = p else { return Err((0, error::INVALID_PDU)) };
                self.access.execute(flag == 1)?;
                Ok(vec![0x19])
            }
            _ => Err((0, error::REQUEST_NOT_SUPPORTED)),
        }
    }
}

fn found(out: Vec<u8>, empty: usize, start: u16) -> Result<Vec<u8>, Refused> {
    if out.len() > empty { Ok(out) } else { Err((start, error::ATTRIBUTE_NOT_FOUND)) }
}

/// The answer to a request of a device; None: it wants none
pub fn answer(db: &Database, pdu: &[u8], mtu: u16, encrypted: bool, access: &mut dyn Access) -> Option<Vec<u8>> {
    let &code = pdu.first()?;
    let mtu = usize::from(mtu.max(ATT_DEFAULT_MTU));
    let result = Request { db, encrypted, mtu, access }.answer(pdu);
    // Commands get no answer
    if code & 0x40 != 0 {
        return None;
    }
    Some(result.unwrap_or_else(|(handle, e)| {
        let h = handle.to_le_bytes();
        vec![0x01, code, h[0], h[1], e]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values by handle, in a real server
    struct Values(GattServer, Vec<(u16, Vec<u8>)>);

    impl Access for Values {
        fn read(&mut self, handle: u16, _offset: u16) -> Result<Vec<u8>, u8> {
            let own = self.0.read_own(0x40, handle);
            own.or_else(|| self.1.iter().find(|v| v.0 == handle).map(|v| v.1.clone())).ok_or(error::UNLIKELY)
        }
        fn write(&mut self, handle: u16, value: &[u8]) -> Result<(), u8> {
            self.0.write_own(0x40, handle, value).unwrap_or_else(|| {
                self.1.retain(|v| v.0 != handle);
                self.1.push((handle, value.to_vec()));
                Ok(())
            })
        }
        fn prepare(&mut self, handle: u16, offset: u16, part: &[u8]) -> Result<(), u8> {
            self.0.prepare(0x40, handle, offset, part).then_some(()).ok_or(error::PREPARE_QUEUE_FULL)
        }
        fn execute(&mut self, write: bool) -> Result<(), (u16, u8)> {
            let values = self.0.take_prepared(0x40)?;
            for (h, v) in values.into_iter().filter(|_| write) {
                self.write(h, &v).map_err(|e| (h, e))?;
            }
            Ok(())
        }
    }

    /// GAP, GATT and a service with a value at 16, one that notifies at 18
    fn server() -> Values {
        let mut s = GattServer::default();
        s.build_base("BlueCaster");
        assert_eq!(s.service_changed, 8);
        let mut b = s.builder(3);
        assert_eq!(b.begin_service(AttUuid::Uuid16(0x1849), true), 14);
        let rw = ATT_PROPERTY_READ | ATT_PROPERTY_WRITE;
        assert_eq!(b.add_characteristic(AttUuid::Uuid16(0x2B93), rw, 1, 1), 16);
        assert_eq!(b.add_characteristic(AttUuid::Uuid128([7; 16]), rw | ATT_PROPERTY_NOTIFY, 1, 1), 18);
        assert_eq!(b.end_service(), 19);
        s.start();
        Values(s, vec![(16, (0..40).collect()), (18, vec![9])])
    }

    fn ask(v: &mut Values, pdu: &[u8]) -> Option<Vec<u8>> {
        let db = v.0.database();
        answer(&db, pdu, 23, true, v)
    }

    #[test]
    fn a_client_finds_the_services_and_characteristics() {
        let v = &mut server();
        assert_eq!(v.0.database().owner(18), Some(3));
        assert_eq!(v.0.database().owner(8), None);
        let all = [0x10, 1, 0, 0xFF, 0xFF, 0x00, 0x28];
        let services = vec![0x11, 6, 1, 0, 5, 0, 0x00, 0x18, 6, 0, 13, 0, 0x01, 0x18, 14, 0, 19, 0, 0x49, 0x18];
        assert_eq!(ask(v, &all), Some(services));
        assert_eq!(ask(v, &[0x10, 15, 0, 0xFF, 0xFF, 0x00, 0x28]), Some(vec![1, 0x10, 15, 0, 0x0A]));
        assert_eq!(ask(v, &[0x06, 1, 0, 0xFF, 0xFF, 0, 0x28, 0x49, 0x18]), Some(vec![7, 14, 0, 19, 0]));
        // Characteristics; the one with a long UUID does not fit beside
        assert_eq!(ask(v, &[0x08, 14, 0, 19, 0, 0x03, 0x28]), Some(vec![9, 7, 15, 0, 0x0A, 16, 0, 0x93, 0x2B]));
        assert_eq!(ask(v, &[0x08, 16, 0, 19, 0, 0x03, 0x28]).map(|a| (a[1], a.len())), Some((21, 23)));
        assert_eq!(ask(v, &[0x04, 19, 0, 19, 0]), Some(vec![5, 1, 19, 0, 0x02, 0x29]));
        assert_eq!(ask(v, &[0x04, 18, 0, 19, 0]).map(|a| a[1]), Some(2));
    }

    #[test]
    fn values_are_read_and_written() {
        let v = &mut server();
        assert_eq!(ask(v, &[0x0A, 3, 0]), Some(b"\x0BBlueCaster".to_vec()));
        let first = ask(v, &[0x0A, 16, 0]).unwrap();
        assert_eq!((first.len(), first[1], first[22]), (23, 0, 21));
        assert_eq!(ask(v, &[0x0C, 16, 0, 22, 0]).unwrap()[1..], (22..40).collect::<Vec<u8>>());
        assert_eq!(ask(v, &[0x0C, 16, 0, 41, 0]), Some(vec![1, 0x0C, 16, 0, 7]));
        assert_eq!(ask(v, &[0x0E, 18, 0, 5, 0]), Some(vec![0x0F, 9, 0x80, 0]));
        assert_eq!(ask(v, &[0x20, 18, 0, 5, 0]), Some(vec![0x21, 1, 0, 9, 2, 0, 0x80, 0]));
        assert_eq!(ask(v, &[0x12, 18, 0, 1, 2]), Some(vec![0x13]));
        assert_eq!(ask(v, &[0x0A, 18, 0]), Some(vec![0x0B, 1, 2]));
        // No optional feature of the server
        assert_eq!(ask(v, &[0x08, 1, 0, 0xFF, 0xFF, 0x3A, 0x2B]), Some(vec![9, 3, 13, 0, 0]));
        v.0.set_appearance(0x0940);
        assert_eq!(ask(v, &[0x0A, 5, 0]), Some(vec![0x0B, 0x40, 0x09]));
        // Read only, not there, no property for a command
        assert_eq!(ask(v, &[0x12, 3, 0, 1]), Some(vec![1, 0x12, 3, 0, 3]));
        assert_eq!(ask(v, &[0x12, 99, 0, 1]), Some(vec![1, 0x12, 99, 0, 1]));
        assert_eq!(ask(v, &[0x52, 18, 0, 5]), None);
        assert_eq!(ask(v, &[0x0A, 18, 0]), Some(vec![0x0B, 1, 2]));
        // Not over a link in the clear
        let db = v.0.database();
        assert_eq!(answer(&db, &[0x0A, 18, 0], 23, false, v), Some(vec![1, 0x0A, 18, 0, 5]));
        assert_eq!(answer(&db, &[0x0A, 3, 0], 23, false, v).unwrap()[0], 0x0B);
    }

    #[test]
    fn a_long_write_comes_in_parts() {
        let v = &mut server();
        assert_eq!(ask(v, &[0x16, 18, 0, 0, 0, 1, 2]), Some(vec![0x17, 18, 0, 0, 0, 1, 2]));
        assert_eq!(ask(v, &[0x16, 18, 0, 2, 0, 3]), Some(vec![0x17, 18, 0, 2, 0, 3]));
        assert_eq!(ask(v, &[0x18, 1]), Some(vec![0x19]));
        assert_eq!(ask(v, &[0x0A, 18, 0]), Some(vec![0x0B, 1, 2, 3]));
        // Cancelled, with a gap, too many
        ask(v, &[0x16, 18, 0, 0, 0, 7]);
        assert_eq!(ask(v, &[0x18, 0]), Some(vec![0x19]));
        ask(v, &[0x16, 18, 0, 5, 0, 7]);
        assert_eq!(ask(v, &[0x18, 1]), Some(vec![1, 0x18, 18, 0, 7]));
        assert_eq!(ask(v, &[0x0A, 18, 0]), Some(vec![0x0B, 1, 2, 3]));
        for _ in 0..MAX_PREPARED {
            assert_eq!(ask(v, &[0x16, 18, 0, 0, 0, 7]).unwrap()[0], 0x17);
        }
        assert_eq!(ask(v, &[0x16, 18, 0, 0, 0, 7]), Some(vec![1, 0x16, 18, 0, 9]));
    }

    #[test]
    fn devices_are_told_what_they_asked_for() {
        let v = &mut server();
        assert!(!v.0.notify(0x40, 18, &[1]));
        assert_eq!(ask(v, &[0x12, 19, 0, 1]), Some(vec![1, 0x12, 19, 0, 0x0D]));
        assert_eq!(ask(v, &[0x12, 19, 0, 1, 0]), Some(vec![0x13]));
        assert_eq!(ask(v, &[0x0A, 19, 0]), Some(vec![0x0B, 1, 0]));
        assert!(v.0.notify(0x40, 18, &[5; 30]));
        let sent = v.0.take_outbox(0);
        assert_eq!((sent[0].0, &sent[0].1[..4], sent[0].1.len()), (0x40, &[0x1B, 18, 0, 5][..], 23));
        assert_eq!((v.0.clients(), v.0.take_changed(), v.0.configs(0x40)), (vec![0x40], vec![0x40], vec![(18, 1)]));
        assert!(v.0.take_changed().is_empty());
        // Another database: only who asked for Service Changed is told
        assert_eq!(v.0.after_change(&[(18, 1)]), (vec![], false));
        assert_eq!(v.0.after_change(&[(18, 1), (8, 2)]), (vec![(8, 2)], true));
        v.0.restore(0x41, &[(18, 1)], true);
        v.0.tell(0x41, 8, &[1, 0, 9, 0], true);
        assert!(v.0.notify(0x41, 18, &[1]));
        let sent: Vec<u8> = v.0.take_outbox(0).iter().map(|s| s.1[0]).collect();
        assert_eq!(sent, [0x1D, 0x1B], "the second indication waits");
        assert!(v.0.take_outbox(10).is_empty());
        v.0.on_confirmed(0x41);
        assert_eq!(v.0.take_outbox(10).len(), 1);
        // Never confirmed: the next one goes all the same
        v.0.tell(0x41, 8, &[1, 0, 9, 0], true);
        assert!(v.0.take_outbox(20).is_empty());
        assert_eq!(v.0.take_outbox(10 + CONFIRM_MS).len(), 1);
        v.0.on_disconnected(0x41);
        assert_eq!((v.0.clients(), v.0.client_config(0x41, 18)), (vec![0x40], 0));
    }

    #[test]
    fn nothing_a_device_sends_breaks_it() {
        let v = &mut server();
        for code in 0..=255u8 {
            for len in 0..24 {
                for fill in [0, 1, 0x28, 0xFF] {
                    let pdu: Vec<u8> = std::iter::once(code).chain(std::iter::repeat_n(fill, len)).collect();
                    if let Some(a) = ask(v, &pdu) {
                        assert!(!a.is_empty() && a.len() <= 24, "0x{code:02X}");
                    }
                }
            }
        }
        assert_eq!(ask(v, &[]), None);
        assert_eq!(ask(v, &[0x7F]), None);
        assert_eq!(ask(v, &[0x3F]), Some(vec![1, 0x3F, 0, 0, 6]));
    }

    mod fuzz {
        use proptest::collection::vec;
        use proptest::prelude::*;
        use proptest::sample::select;

        use super::*;

        /// A request, its handles mostly ones there are
        fn pdu() -> impl Strategy<Value = Vec<u8>> {
            let codes = [0x04u8, 0x06, 0x08, 0x0A, 0x0C, 0x0E, 0x10, 0x12, 0x16, 0x18, 0x20, 0x52];
            let uuid = select(vec![vec![0x00, 0x28], vec![0x03, 0x28], vec![0x93, 0x2B], vec![7; 16]]);
            let handle = || prop_oneof![5 => 0u16..20, 1 => any::<u16>()];
            let ranged = (select(codes.to_vec()), handle(), handle(), uuid)
                .prop_map(|(code, a, b, rest)| [&[code][..], &a.to_le_bytes(), &b.to_le_bytes(), &rest].concat());
            let on_one = (select(codes.to_vec()), select(vec![14u16, 16, 17]), 0u16..45, vec(any::<u8>(), 0..30))
                .prop_map(|(code, h, offset, v)| [&[code][..], &h.to_le_bytes(), &offset.to_le_bytes(), &v].concat());
            prop_oneof![3 => ranged, 3 => on_one, 1 => Just(vec![0x18, 1]), 1 => vec(any::<u8>(), 0..30)]
        }

        proptest! {
            #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

            /// An answer fits, answers this request, and a command has none
            #[test]
            fn any_requests(pdus in vec((pdu(), any::<bool>()), 0..30), mtu in prop_oneof![0u16..100, any::<u16>()]) {
                let v = &mut server();
                let db = v.0.database();
                for (pdu, encrypted) in &pdus {
                    let answered = answer(&db, pdu, mtu, *encrypted, v);
                    let Some(&code) = pdu.first() else {
                        prop_assert_eq!(answered, None);
                        continue;
                    };
                    prop_assert_eq!(answered.is_none(), code & 0x40 != 0);
                    if let Some(a) = answered {
                        prop_assert!(a[0] == code.wrapping_add(1) || a[..2] == [1, code], "{:02X?} {:02X?}", pdu, a);
                        // An answer to a prepared write repeats it
                        let fits = a.len() <= usize::from(mtu.max(ATT_DEFAULT_MTU)) || a.len() == pdu.len();
                        prop_assert!(fits, "{:02X?} {}", pdu, a.len());
                    }
                }
                v.0.take_outbox(0);
                v.0.on_disconnected(0x40);
                prop_assert!(v.0.clients().is_empty());
            }
        }
    }
}
