//! Service discovery over BR/EDR: the server's answers and what a client
//! asks (Core Vol 3 Part B).

use std::collections::BTreeMap;

use crate::l2cap::ChannelId;
use crate::wire::Reader;
use crate::{Failure, Host, Reply, Ticket};

/// A value in a record (3.3)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Element {
    U8(u8),
    U16(u16),
    U32(u32),
    Uuid(u16),
    /// One that is not short, highest byte first
    LongUuid([u8; 16]),
    Bool(bool),
    Text(Vec<u8>),
    Sequence(Vec<Element>),
    /// A type this host has no use for: its descriptor and bytes
    Other(u8, Vec<u8>),
}

/// The attributes of a service, by their IDs
pub type Record = BTreeMap<u16, Element>;

#[derive(Default)]
pub(crate) struct Records(BTreeMap<u32, Record>);

pub mod attribute {
    pub const RECORD_HANDLE: u16 = 0x0000;
    pub const SERVICE_CLASSES: u16 = 0x0001;
    pub const PROTOCOLS: u16 = 0x0004;
    pub const BROWSE_GROUPS: u16 = 0x0005;
    pub const LANGUAGES: u16 = 0x0006;
    pub const PROFILES: u16 = 0x0009;
    pub const MORE_PROTOCOLS: u16 = 0x000D;
    pub const NAME: u16 = 0x0100;
}

pub mod uuid {
    pub const RFCOMM: u16 = 0x0003;
    pub const OBEX: u16 = 0x0008;
    pub const HIDP: u16 = 0x0011;
    pub const L2CAP: u16 = 0x0100;
    pub const PUBLIC_BROWSE_ROOT: u16 = 0x1002;
    pub const OBJECT_PUSH: u16 = 0x1105;
    pub const HUMAN_INTERFACE_DEVICE: u16 = 0x1124;
}

/// The last twelve bytes of a UUID of 128 bits that stands for a short one
const BASE_UUID: [u8; 12] = [0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0x80, 0x5F, 0x9B, 0x34, 0xFB];

impl Element {
    pub fn text(text: &str) -> Element {
        Element::Text(text.as_bytes().to_vec())
    }

    pub fn write(&self) -> Vec<u8> {
        let with_length = |kind: u8, bytes: &[u8]| match (u8::try_from(bytes.len()), u16::try_from(bytes.len())) {
            (Ok(n), _) => [&[kind | 5, n], bytes].concat(),
            (_, Ok(n)) => [&[kind | 6][..], &n.to_be_bytes(), bytes].concat(),
            _ => [&[kind | 7][..], &(bytes.len() as u32).to_be_bytes(), bytes].concat(),
        };
        match self {
            Element::U8(n) => vec![0x08, *n],
            Element::U16(n) => [&[0x09][..], &n.to_be_bytes()].concat(),
            Element::U32(n) => [&[0x0A][..], &n.to_be_bytes()].concat(),
            Element::Uuid(n) => [&[0x19][..], &n.to_be_bytes()].concat(),
            Element::LongUuid(bytes) => [&[0x1C][..], bytes].concat(),
            Element::Bool(on) => vec![0x28, (*on).into()],
            Element::Text(text) => with_length(0x20, text),
            Element::Sequence(elements) => {
                with_length(0x30, &elements.iter().flat_map(Element::write).collect::<Vec<u8>>())
            }
            Element::Other(descriptor, bytes) => [&[*descriptor], bytes.as_slice()].concat(),
        }
    }

    fn read(r: &mut Reader<'_>) -> Option<Element> {
        let descriptor = r.u8()?;
        let length = match descriptor & 7 {
            _ if descriptor == 0 => 0,
            size @ 0..=4 => 1 << size,
            5 => r.u8()?.into(),
            6 => r.u16_be()?.into(),
            _ => r.u32_be()? as usize,
        };
        let bytes = r.bytes(length)?;
        Some(match (descriptor >> 3, bytes) {
            (1, [n]) => Element::U8(*n),
            (1, [a, b]) => Element::U16(u16::from_be_bytes([*a, *b])),
            (1, [a, b, c, d]) => Element::U32(u32::from_be_bytes([*a, *b, *c, *d])),
            (3, [a, b] | [0, 0, a, b]) => Element::Uuid(u16::from_be_bytes([*a, *b])),
            (3, [0, 0, a, b, rest @ ..]) if rest == BASE_UUID => Element::Uuid(u16::from_be_bytes([*a, *b])),
            (3, bytes) if bytes.len() == 16 => Element::LongUuid(bytes.try_into().ok()?),
            (4, text) => Element::Text(text.to_vec()),
            (5, [on]) => Element::Bool(*on != 0),
            // An alternative is a sequence to choose from
            (6 | 7, mut inside) => {
                let mut elements = Vec::new();
                while !inside.is_empty() {
                    let mut r = Reader(inside);
                    elements.push(Element::read(&mut r)?);
                    inside = r.rest();
                }
                Element::Sequence(elements)
            }
            // Written back with the same length bytes
            _ if descriptor & 7 < 5 => Element::Other(descriptor, bytes.to_vec()),
            _ => return None,
        })
    }

    fn list(&self) -> &[Element] {
        if let Element::Sequence(elements) = self { elements } else { &[] }
    }

    /// Whether a UUID is this element or somewhere in it
    fn contains(&self, uuid: &Element) -> bool {
        self == uuid || self.list().iter().any(|e| e.contains(uuid))
    }
}

impl Host {
    /// Offers a service, in place of an earlier one with this handle
    pub fn add_record(&mut self, handle: u32, mut record: Record) {
        record.insert(attribute::RECORD_HANDLE, Element::U32(handle));
        self.records.0.insert(handle, record);
    }

    pub fn remove_record(&mut self, handle: u32) {
        self.records.0.remove(&handle);
    }

    /// Looks for the services of the other device with a UUID; the result is
    /// a [`Reply::Records`]
    pub fn find_services(&mut self, link: u16, uuid: u16) -> Ticket {
        let ticket = self.tickets.new_ticket();
        match self.open_search_channel(link) {
            None => self.fail(ticket, Failure::LinkDown),
            Some(channel) => {
                let search = Search { ticket, uuid, transaction: 0, lists: Vec::new(), continuation: Vec::new() };
                self.searches.insert(channel, search);
            }
        }
        ticket
    }

    /// Asks for the next part
    pub(crate) fn search(&mut self, channel: ChannelId) {
        if let Some(search) = self.searches.get_mut(&channel) {
            search.transaction = search.transaction.wrapping_add(1);
            let request = search_attributes(search.transaction, search.uuid, &search.continuation);
            self.send(channel, &request);
        }
    }

    pub(crate) fn on_search_answer(&mut self, channel: ChannelId, answer: &[u8]) {
        let Some(search) = self.searches.get_mut(&channel) else { return };
        let mut records = None;
        if let Some((part, continuation)) = read_answer(answer) {
            search.lists.extend_from_slice(part);
            search.continuation = continuation.to_vec();
            if !continuation.is_empty() {
                self.search(channel);
                return;
            }
            records = read_records(&search.lists);
        }
        let ticket = search.ticket;
        self.searches.remove(&channel);
        let result = records.map(Reply::Records).ok_or_else(|| Failure::Other("a wrong answer to the search".into()));
        self.tickets.finish(ticket, result);
        let closed = self.close_channel(channel);
        self.forget(closed);
    }

    pub(crate) fn search_failed(&mut self, channel: ChannelId, why: Failure) {
        if let Some(search) = self.searches.remove(&channel) {
            self.fail(search.ticket, why);
        }
    }
}

/// A search for services under way
pub(crate) struct Search {
    ticket: Ticket,
    uuid: u16,
    transaction: u16,
    lists: Vec<u8>,
    continuation: Vec<u8>,
}

mod pdu {
    pub const ERROR: u8 = 1;
    pub const SEARCH_REQUEST: u8 = 2;
    pub const ATTRIBUTES_REQUEST: u8 = 4;
    pub const SEARCH_ATTRIBUTES_REQUEST: u8 = 6;
    pub const SEARCH_ATTRIBUTES_RESPONSE: u8 = 7;
}

mod error {
    pub const INVALID_RECORD: u16 = 2;
    pub const INVALID_SYNTAX: u16 = 3;
    pub const INVALID_CONTINUATION: u16 = 5;
}

fn write_pdu(kind: u8, transaction: u16, parameters: &[u8]) -> Vec<u8> {
    let length = (parameters.len() as u16).to_be_bytes();
    [&[kind][..], &transaction.to_be_bytes(), &length, parameters].concat()
}

/// The answer to a request. Nothing is kept between requests: how to go on
/// with a long answer is in the request, as the bytes sent so far.
pub(crate) fn answer(records: &Records, mtu: usize, request: &[u8]) -> Vec<u8> {
    let mut r = Reader(request);
    let (Some(kind), Some(transaction), Some(_length)) = (r.u8(), r.u16_be(), r.u16_be()) else {
        return write_pdu(pdu::ERROR, 0, &error::INVALID_SYNTAX.to_be_bytes());
    };
    match answer_parameters(records, mtu, kind, r) {
        Ok(parameters) => write_pdu(kind + 1, transaction, &parameters),
        Err(error) => write_pdu(pdu::ERROR, transaction, &error.to_be_bytes()),
    }
}

fn answer_parameters(records: &Records, mtu: usize, kind: u8, mut r: Reader<'_>) -> Result<Vec<u8>, u16> {
    const SYNTAX: u16 = error::INVALID_SYNTAX;
    let records = &records.0;
    let matching = |r: &mut Reader<'_>| {
        let wanted = Element::read(r).ok_or(SYNTAX)?;
        let fits = move |record: &Record| {
            let is_uuid = |e: &Element| matches!(e, Element::Uuid(_) | Element::LongUuid(_));
            wanted.list().iter().all(|u| is_uuid(u) && record.values().any(|v| v.contains(u)))
        };
        Ok::<_, u16>(records.iter().filter(move |(_, record)| fits(record)))
    };
    // The header of the PDU, the count and the continuation state
    let room = mtu.saturating_sub(5 + 2 + 3);
    match kind {
        pdu::SEARCH_REQUEST => {
            let found: Vec<u32> = matching(&mut r)?.map(|(handle, _)| *handle).collect();
            let most = usize::from(r.u16_be().ok_or(SYNTAX)?);
            // The few records of this host always fit
            let count = (found.len().min(most) as u16).to_be_bytes();
            let handles = found.iter().take(most).flat_map(|h| h.to_be_bytes()).collect::<Vec<u8>>();
            Ok([&count[..], &count, &handles, &[0]].concat())
        }
        pdu::ATTRIBUTES_REQUEST | pdu::SEARCH_ATTRIBUTES_REQUEST => {
            let found: Vec<&Record> = if kind == pdu::ATTRIBUTES_REQUEST {
                let handle = r.u32_be().ok_or(SYNTAX)?;
                vec![records.get(&handle).ok_or(error::INVALID_RECORD)?]
            } else {
                matching(&mut r)?.map(|(_, record)| record).collect()
            };
            let most = usize::from(r.u16_be().ok_or(SYNTAX)?).min(room);
            let wanted = Element::read(&mut r).ok_or(SYNTAX)?;
            let list = |record: &Record| {
                let chosen = record.iter().filter(|(id, _)| wanted.list().iter().any(|w| covers(w, **id)));
                Element::Sequence(chosen.flat_map(|(id, value)| [Element::U16(*id), value.clone()]).collect())
            };
            let whole = if kind == pdu::ATTRIBUTES_REQUEST {
                list(found[0]).write()
            } else {
                let lists = found.into_iter().map(list).filter(|l| !l.list().is_empty());
                Element::Sequence(lists.collect()).write()
            };
            let sent = match r.u8() {
                Some(0) => 0,
                Some(2) => usize::from(r.u16_be().ok_or(SYNTAX)?),
                _ => return Err(error::INVALID_CONTINUATION),
            };
            let left = whole.get(sent..).filter(|l| !l.is_empty()).ok_or(error::INVALID_CONTINUATION)?;
            let part = &left[..left.len().min(most)];
            let mut answer = [&(part.len() as u16).to_be_bytes(), part].concat();
            if part.len() == left.len() {
                answer.push(0);
            } else {
                answer.push(2);
                answer.extend(((sent + part.len()) as u16).to_be_bytes());
            }
            Ok(answer)
        }
        _ => Err(SYNTAX),
    }
}

/// Whether an attribute ID is the wanted one, or in the wanted range
fn covers(wanted: &Element, id: u16) -> bool {
    match wanted {
        Element::U16(one) => *one == id,
        Element::U32(range) => ((range >> 16) as u16..=*range as u16).contains(&id),
        _ => false,
    }
}

/// A client's request for all attributes of the services with a UUID.
/// `continuation`: from the answer before, empty at first.
pub(crate) fn search_attributes(transaction: u16, uuid: u16, continuation: &[u8]) -> Vec<u8> {
    let parameters = [
        Element::Sequence(vec![Element::Uuid(uuid)]).write(),
        u16::MAX.to_be_bytes().to_vec(),
        Element::Sequence(vec![Element::U32(0x0000_FFFF)]).write(),
        vec![continuation.len() as u8],
        continuation.to_vec(),
    ];
    write_pdu(pdu::SEARCH_ATTRIBUTES_REQUEST, transaction, &parameters.concat())
}

/// The part of the lists in an answer, and its continuation state
pub(crate) fn read_answer(answer: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut r = Reader(answer);
    let (kind, _transaction, _length) = (r.u8()?, r.u16_be()?, r.u16_be()?);
    let count = (kind == pdu::SEARCH_ATTRIBUTES_RESPONSE).then(|| r.u16_be())??;
    let part = r.bytes(count.into())?;
    let length = r.u8()?;
    Some((part, r.bytes(length.into())?))
}

/// The records in a complete answer
pub(crate) fn read_records(lists: &[u8]) -> Option<Vec<Record>> {
    let lists = Element::read(&mut Reader(lists))?;
    let record = |list: &Element| {
        let (pairs, _) = list.list().as_chunks::<2>();
        let ids = pairs
            .iter()
            .filter_map(|[id, value]| if let Element::U16(id) = id { Some((*id, value.clone())) } else { None });
        ids.collect()
    };
    Some(lists.list().iter().map(record).collect())
}

/// The RFCOMM channel in a service's protocol list
pub fn rfcomm_channel(record: &Record) -> Option<u8> {
    record.get(&attribute::PROTOCOLS)?.list().iter().find_map(|protocol| match protocol.list() {
        [Element::Uuid(uuid::RFCOMM), Element::U8(channel), ..] => Some(*channel),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records() -> Records {
        let protocols = Element::Sequence(vec![
            Element::Sequence(vec![Element::Uuid(uuid::L2CAP)]),
            Element::Sequence(vec![Element::Uuid(uuid::RFCOMM), Element::U8(7)]),
        ]);
        let record = Record::from([
            (attribute::SERVICE_CLASSES, Element::Sequence(vec![Element::Uuid(uuid::OBJECT_PUSH)])),
            (attribute::PROTOCOLS, protocols),
            (attribute::NAME, Element::Text(vec![b'x'; 300])),
        ]);
        Records(BTreeMap::from([(0x10001, record)]))
    }

    /// As a client asks, until the answer is complete
    fn ask(records: &Records, mtu: usize, uuid: u16) -> (Vec<Record>, usize) {
        let (mut lists, mut continuation, mut requests) = (Vec::new(), Vec::new(), 0);
        loop {
            requests += 1;
            let answer = answer(records, mtu, &search_attributes(requests, uuid, &continuation));
            assert!(answer.len() <= mtu);
            let (part, next) = read_answer(&answer).unwrap();
            lists.extend_from_slice(part);
            continuation = next.to_vec();
            if continuation.is_empty() {
                return (read_records(&lists).unwrap(), requests.into());
            }
        }
    }

    #[test]
    fn long_answers_come_in_parts() {
        let records = records();
        let (found, requests) = ask(&records, 1000, uuid::OBJECT_PUSH);
        assert_eq!((found.len(), requests), (1, 1));
        assert_eq!(found[0], records.0[&0x10001]);
        assert_eq!(rfcomm_channel(&found[0]), Some(7));
        let (in_parts, requests) = ask(&records, 64, uuid::OBJECT_PUSH);
        assert_eq!(in_parts, found);
        assert!(requests > 5);
        assert_eq!(ask(&records, 64, uuid::HUMAN_INTERFACE_DEVICE).0, []);
    }

    #[test]
    fn wrong_requests_are_refused() {
        assert_eq!(answer(&records(), 100, &[2]), [1, 0, 0, 0, 2, 0, 3]);
        let mut request = search_attributes(1, uuid::OBJECT_PUSH, &[]);
        request.truncate(9);
        assert_eq!(answer(&records(), 100, &request), [1, 0, 1, 0, 2, 0, 3]);
        let beyond = search_attributes(1, uuid::OBJECT_PUSH, &[0xFF, 0xFF]);
        assert_eq!(answer(&records(), 100, &beyond), [1, 0, 1, 0, 2, 0, 5]);
    }

    #[test]
    fn uuids_of_any_length_are_understood() {
        let long = [&[0x1C, 0, 0, 0x11, 0x05][..], &BASE_UUID].concat();
        assert_eq!(Element::read(&mut Reader(&long)), Some(Element::Uuid(0x1105)));
        assert_eq!(Element::read(&mut Reader(&[0x1A, 0, 0, 0x11, 0x05])), Some(Element::Uuid(0x1105)));
        assert_eq!(Element::read(&mut Reader(&[0x35, 9, 0])), None);
    }

    #[test]
    fn a_service_is_found_by_a_long_uuid() {
        let own = Element::LongUuid(*b"a maker's own ID");
        let mut records = records();
        let record = Record::from([(attribute::SERVICE_CLASSES, Element::Sequence(vec![own.clone()]))]);
        records.0.insert(0x10002, record.clone());
        let search = |uuid: Element| {
            let wanted = Element::Sequence(vec![uuid]).write();
            let all = Element::Sequence(vec![Element::U32(0x0000_FFFF)]).write();
            let parameters = [&wanted[..], &[0xFF, 0xFF], &all, &[0]].concat();
            let answer = answer(&records, 1000, &write_pdu(pdu::SEARCH_ATTRIBUTES_REQUEST, 1, &parameters));
            read_records(read_answer(&answer).unwrap().0).unwrap()
        };
        assert_eq!(search(own), [record]);
        assert_eq!(search(Element::LongUuid([1; 16])), []);
    }
}
