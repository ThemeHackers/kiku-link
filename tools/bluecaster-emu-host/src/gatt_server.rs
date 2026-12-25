//! ATT, and a GATT server's attributes (Core Vol 3 Part F and G).

use std::collections::BTreeMap;

use crate::wire::Reader;
use crate::{Event, Failure, Host, Reply, Ticket};

pub(crate) mod code {
    pub const ERROR: u8 = 0x01;
    pub const MTU_REQUEST: u8 = 0x02;
    pub const MTU_RESPONSE: u8 = 0x03;
    pub const FIND_INFORMATION: u8 = 0x04;
    pub const FIND_BY_VALUE: u8 = 0x06;
    pub const READ_BY_TYPE: u8 = 0x08;
    pub const READ: u8 = 0x0A;
    pub const READ_BLOB: u8 = 0x0C;
    pub const READ_BY_GROUP: u8 = 0x10;
    pub const WRITE: u8 = 0x12;
    pub const NOTIFICATION: u8 = 0x1B;
    pub const INDICATION: u8 = 0x1D;
    pub const CONFIRMATION: u8 = 0x1E;
    pub const WRITE_COMMAND: u8 = 0x52;
}

pub(crate) mod error {
    pub const INVALID_HANDLE: u8 = 0x01;
    pub const READ_NOT_PERMITTED: u8 = 0x02;
    pub const WRITE_NOT_PERMITTED: u8 = 0x03;
    pub const INVALID_PDU: u8 = 0x04;
    pub const NOT_SUPPORTED: u8 = 0x06;
    pub const INVALID_OFFSET: u8 = 0x07;
    pub const NOT_FOUND: u8 = 0x0A;
    pub const UNSUPPORTED_GROUP: u8 = 0x10;
    pub const NOT_ENCRYPTED: u8 = 0x0F;
}

pub(crate) const PRIMARY_SERVICE: u16 = 0x2800;
pub(crate) const CHARACTERISTIC: u16 = 0x2803;
pub(crate) const CLIENT_CONFIGURATION: u16 = 0x2902;

/// The longest PDU this host takes
pub(crate) const OWN_MTU: u16 = 247;

/// What can be done with a characteristic (Vol 3 Part G, 3.3.1.1)
pub mod property {
    pub const READ: u8 = 0x02;
    pub const WRITE_WITHOUT_RESPONSE: u8 = 0x04;
    pub const WRITE: u8 = 0x08;
    pub const NOTIFY: u8 = 0x10;
}

/// A service to be offered. All UUIDs here have 16 bits.
pub struct Service {
    pub uuid: u16,
    pub characteristics: Vec<Characteristic>,
}

pub struct Characteristic {
    pub uuid: u16,
    pub properties: u8,
    /// Only over an encrypted link
    pub protected: bool,
    pub value: Vec<u8>,
    /// UUID and value; protected like the characteristic
    pub descriptors: Vec<(u16, Vec<u8>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    ReadOnly,
    /// The value of a characteristic with these properties
    Value(u8),
    /// Each client has its own
    ClientConfiguration,
}

struct Attribute {
    kind: u16,
    value: Vec<u8>,
    access: Access,
    protected: bool,
    /// The last handle of the service that starts here
    group_end: Option<u16>,
}

/// The attributes, their handles counted from 1
#[derive(Default)]
pub(crate) struct Database {
    attributes: Vec<Attribute>,
    /// Link and handle of the configurations that are not 0
    subscriptions: BTreeMap<(u16, u16), u16>,
}

impl Database {
    /// Returns the handles of the characteristics' values
    fn add(&mut self, service: Service) -> Vec<u16> {
        let plain =
            |kind, value| Attribute { kind, value, access: Access::ReadOnly, protected: false, group_end: None };
        let start = self.attributes.len();
        self.attributes.push(plain(PRIMARY_SERVICE, service.uuid.to_le_bytes().into()));
        let mut handles = Vec::new();
        for c in service.characteristics {
            let handle = self.attributes.len() as u16 + 2;
            handles.push(handle);
            let [[a, b], [d, e]] = [handle.to_le_bytes(), c.uuid.to_le_bytes()];
            self.attributes.push(plain(CHARACTERISTIC, vec![c.properties, a, b, d, e]));
            let protected = c.protected;
            let access = Access::Value(c.properties);
            self.attributes.push(Attribute { access, protected, ..plain(c.uuid, c.value) });
            for (kind, value) in c.descriptors {
                self.attributes.push(Attribute { protected, ..plain(kind, value) });
            }
            if c.properties & property::NOTIFY != 0 {
                let access = Access::ClientConfiguration;
                self.attributes.push(Attribute { access, protected, ..plain(CLIENT_CONFIGURATION, Vec::new()) });
            }
        }
        self.attributes[start].group_end = Some(self.attributes.len() as u16);
        handles
    }

    pub fn forget_link(&mut self, link: u16) {
        self.subscriptions.retain(|(l, _), _| *l != link);
    }

    fn at(&self, handle: u16) -> Option<&Attribute> {
        self.attributes.get(usize::from(handle).checked_sub(1)?)
    }

    fn within(&self, first: u16, last: u16) -> impl Iterator<Item = (u16, &Attribute)> {
        let all = self.attributes.iter().enumerate().map(|(i, a)| (i as u16 + 1, a));
        all.filter(move |(handle, _)| (first..=last).contains(handle))
    }

    fn read(&self, link: u16, encrypted: bool, handle: u16) -> Result<Vec<u8>, u8> {
        let attribute = self.at(handle).ok_or(error::INVALID_HANDLE)?;
        if matches!(attribute.access, Access::Value(p) if p & property::READ == 0) {
            return Err(error::READ_NOT_PERMITTED);
        }
        if attribute.protected && !encrypted {
            return Err(error::NOT_ENCRYPTED);
        }
        Ok(match attribute.access {
            Access::ClientConfiguration => {
                self.subscriptions.get(&(link, handle)).copied().unwrap_or(0).to_le_bytes().into()
            }
            _ => attribute.value.clone(),
        })
    }
}

fn uuid(bytes: &[u8]) -> Option<u16> {
    // One of 128 bits is none of this server's
    bytes.try_into().ok().map(u16::from_le_bytes)
}

impl Host {
    /// Offers a service to GATT clients. Returns the handles of its
    /// characteristics' values.
    pub fn add_service(&mut self, service: Service) -> Vec<u16> {
        self.database.add(service)
    }

    /// Sends a new value, whether or not the client asked for it
    pub fn notify(&mut self, link: u16, handle: u16, value: &[u8]) {
        let [low, high] = handle.to_le_bytes();
        self.send_att(link, &[&[code::NOTIFICATION, low, high], value].concat());
    }

    /// Sends a request to the GATT server on the other side, after those
    /// before it. The result is the whole answer, which may be an error.
    pub fn att_request(&mut self, link: u16, request: &[u8]) -> Ticket {
        let ticket = self.tickets.new_ticket();
        match self.links.get_mut(&link).filter(|l| l.link.le) {
            None => self.fail(ticket, Failure::LinkDown),
            Some(state) => {
                state.att.waiting.push_back((ticket, request.to_vec()));
                self.next_att_request(link);
            }
        }
        ticket
    }

    fn next_att_request(&mut self, link: u16) {
        let Some(state) = self.links.get_mut(&link).filter(|l| l.att.open.is_none()) else { return };
        if let Some((ticket, request)) = state.att.waiting.pop_front() {
            state.att.open = Some(ticket);
            self.send_att(link, &request);
        }
    }

    /// The longest PDU both sides take
    pub fn att_mtu(&self, link: u16) -> usize {
        self.links.get(&link).map_or(0, |l| l.att.mtu)
    }

    pub(crate) fn on_att(&mut self, handle: u16, pdu: &[u8]) {
        let (Some(&code), Some(link)) = (pdu.first(), self.link(handle)) else { return };
        match code {
            code::NOTIFICATION | code::INDICATION => {
                let mut r = Reader(&pdu[1..]);
                if let Some(attribute) = r.u16() {
                    self.tell(Event::Notified { link, handle: attribute, value: r.rest().to_vec() });
                }
                if code == code::INDICATION {
                    self.send_att(handle, &[code::CONFIRMATION]);
                }
            }
            code::CONFIRMATION => {}
            // Responses are odd, requests and commands even
            _ if code & 1 != 0 => {
                let Some(state) = self.links.get_mut(&handle) else { return };
                if let (code::MTU_RESPONSE, [_, low, high]) = (code, pdu) {
                    state.att.mtu = u16::from_le_bytes([*low, *high]).clamp(23, OWN_MTU).into();
                }
                if let Some(ticket) = state.att.open.take() {
                    self.tickets.finish(ticket, Ok(Reply::Bytes(pdu.to_vec())));
                }
                self.next_att_request(handle);
            }
            _ => {
                let answer = self.att_answer(link, code, &pdu[1..]);
                // A command gets no answer, not even an error
                if code & 0x40 == 0 {
                    let answer = answer.unwrap_or_else(|(at, error)| {
                        let [low, high] = at.to_le_bytes();
                        vec![code::ERROR, code, low, high, error]
                    });
                    self.send_att(handle, &answer);
                }
            }
        }
    }

    /// The answer to a request, or the handle and the reason of an error
    fn att_answer(&mut self, link: crate::Link, code: u8, data: &[u8]) -> Result<Vec<u8>, (u16, u8)> {
        const CUT_SHORT: (u16, u8) = (0, error::INVALID_PDU);
        let mtu = self.att_mtu(link.handle);
        let mut r = Reader(data);
        let first = r.u16().ok_or(CUT_SHORT)?;
        let read = |handle| self.database.read(link.handle, link.encrypted, handle);
        match code {
            code::MTU_REQUEST => {
                let state = self.links.get_mut(&link.handle).ok_or(CUT_SHORT)?;
                state.att.mtu = first.clamp(23, OWN_MTU).into();
                let [low, high] = OWN_MTU.to_le_bytes();
                Ok(vec![code::MTU_RESPONSE, low, high])
            }
            code::READ | code::READ_BLOB => {
                let offset = if code == code::READ { 0 } else { r.u16().ok_or(CUT_SHORT)? };
                let value = read(first).map_err(|e| (first, e))?;
                let part = value.get(offset.into()..).ok_or((first, error::INVALID_OFFSET))?;
                Ok([&[code + 1], &part[..part.len().min(mtu - 1)]].concat())
            }
            code::WRITE | code::WRITE_COMMAND => {
                self.write_attribute(link, first, code == code::WRITE, r.rest()).map_err(|e| (first, e))?;
                Ok(vec![code::WRITE + 1])
            }
            code::FIND_INFORMATION | code::FIND_BY_VALUE | code::READ_BY_TYPE | code::READ_BY_GROUP => {
                let last = r.u16().ok_or(CUT_SHORT)?;
                if first == 0 || first > last {
                    return Err((first, error::INVALID_HANDLE));
                }
                let wanted = r.rest();
                let mut answer = vec![code + 1];
                match code {
                    code::FIND_INFORMATION => {
                        answer.push(1); // UUIDs of 16 bits
                        let entries = self.database.within(first, last);
                        let entries = entries.map(|(handle, a)| [handle.to_le_bytes(), a.kind.to_le_bytes()].concat());
                        answer.extend(entries.take((mtu - 2) / 4).flatten());
                    }
                    code::FIND_BY_VALUE => {
                        let (kind, value) = wanted.split_at_checked(2).ok_or(CUT_SHORT)?;
                        let found = self.database.within(first, last);
                        let found = found.filter(|(_, a)| uuid(kind) == Some(a.kind) && a.value == value);
                        let entries =
                            found.map(|(h, a)| [h.to_le_bytes(), a.group_end.unwrap_or(h).to_le_bytes()].concat());
                        answer.extend(entries.take((mtu - 1) / 4).flatten());
                    }
                    _ => {
                        let groups = code == code::READ_BY_GROUP;
                        if groups && uuid(wanted) != Some(PRIMARY_SERVICE) {
                            return Err((first, error::UNSUPPORTED_GROUP));
                        }
                        // The length of an entry goes first
                        let mut entries: Vec<u8> = Vec::new();
                        let mut length = 0;
                        for (handle, a) in self.database.within(first, last) {
                            if uuid(wanted) != Some(a.kind) {
                                continue;
                            }
                            let value = match read(handle) {
                                Ok(value) => value,
                                Err(e) if entries.is_empty() => return Err((handle, e)),
                                Err(_) => break,
                            };
                            let mut entry = handle.to_le_bytes().to_vec();
                            if groups {
                                entry.extend(a.group_end.unwrap_or(handle).to_le_bytes());
                            }
                            entry.extend(value);
                            entry.truncate((mtu - 2).min(255));
                            if entries.is_empty() {
                                length = entry.len();
                            } else if entry.len() != length || 2 + entries.len() + length > mtu {
                                break;
                            }
                            entries.extend(entry);
                        }
                        if !entries.is_empty() {
                            answer.push(length as u8);
                            answer.extend(entries);
                        }
                    }
                }
                if answer.len() <= 2 { Err((first, error::NOT_FOUND)) } else { Ok(answer) }
            }
            _ => Err((first, error::NOT_SUPPORTED)),
        }
    }

    fn write_attribute(&mut self, link: crate::Link, handle: u16, answered: bool, value: &[u8]) -> Result<(), u8> {
        let attribute = self.database.at(handle).ok_or(error::INVALID_HANDLE)?;
        let allowed = match attribute.access {
            Access::ReadOnly => false,
            Access::Value(p) if answered => p & property::WRITE != 0,
            Access::Value(p) => p & property::WRITE_WITHOUT_RESPONSE != 0,
            Access::ClientConfiguration => true,
        };
        if !allowed {
            return Err(error::WRITE_NOT_PERMITTED);
        }
        if attribute.protected && !link.encrypted {
            return Err(error::NOT_ENCRYPTED);
        }
        if attribute.access == Access::ClientConfiguration {
            let bits = value.try_into().map(u16::from_le_bytes).map_err(|_| error::INVALID_PDU)?;
            self.database.subscriptions.insert((link.handle, handle), bits);
            // Told with the handle of the value it belongs to
            let value =
                (1..handle).rev().find(|h| self.database.at(*h).is_some_and(|a| matches!(a.access, Access::Value(_))));
            if let Some(handle) = value {
                self.tell(Event::Subscribed { link, handle, on: bits & 1 != 0 });
            }
        } else {
            self.tell(Event::Written { link, handle, value: value.to_vec() });
        }
        Ok(())
    }
}
