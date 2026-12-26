//! SDP (Core Vol 3 Part B): data elements (3) and the PDUs (4)

use crate::ParseError;
use crate::wire::{Put, Reader};

/// A UUID in its full 128 bits
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Uuid(pub [u8; 16]);

/// 00000000-0000-1000-8000-00805F9B34FB, which short UUIDs are added to
const BASE_UUID: [u8; 16] = [0, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0x80, 0x5F, 0x9B, 0x34, 0xFB];

impl Uuid {
    pub const fn short(v: u16) -> Uuid {
        let mut b = BASE_UUID;
        let [hi, lo] = v.to_be_bytes();
        b[2] = hi;
        b[3] = lo;
        Uuid(b)
    }

    fn from_u32(v: u32) -> Uuid {
        let mut b = BASE_UUID;
        b[..4].copy_from_slice(&v.to_be_bytes());
        Uuid(b)
    }

    /// The 16-bit form, if it has one
    pub fn as_short(&self) -> Option<u16> {
        (self.0[..2] == [0, 0] && self.0[4..] == BASE_UUID[4..]).then(|| u16::from_be_bytes([self.0[2], self.0[3]]))
    }
}

pub mod uuid {
    use super::Uuid;

    pub const L2CAP: Uuid = Uuid::short(0x0100);
    pub const RFCOMM: Uuid = Uuid::short(0x0003);
    pub const AVCTP: Uuid = Uuid::short(0x0017);
    pub const AVDTP: Uuid = Uuid::short(0x0019);
    pub const PUBLIC_BROWSE_ROOT: Uuid = Uuid::short(0x1002);
    /// The Device ID record
    pub const PNP_INFORMATION: Uuid = Uuid::short(0x1200);
    pub const AUDIO_SOURCE: Uuid = Uuid::short(0x110A);
    pub const AUDIO_SINK: Uuid = Uuid::short(0x110B);
    pub const AV_REMOTE_CONTROL_TARGET: Uuid = Uuid::short(0x110C);
    pub const ADVANCED_AUDIO: Uuid = Uuid::short(0x110D);
    pub const AV_REMOTE_CONTROL: Uuid = Uuid::short(0x110E);
    pub const AV_REMOTE_CONTROL_CONTROLLER: Uuid = Uuid::short(0x110F);
    /// Keyboards, mice and the like
    pub const HUMAN_INTERFACE_DEVICE: Uuid = Uuid::short(0x1124);
}

pub mod attribute {
    pub const SERVICE_RECORD_HANDLE: u16 = 0x0000;
    pub const SERVICE_CLASS_ID_LIST: u16 = 0x0001;
    pub const PROTOCOL_DESCRIPTOR_LIST: u16 = 0x0004;
    pub const BROWSE_GROUP_LIST: u16 = 0x0005;
    pub const PROFILE_DESCRIPTOR_LIST: u16 = 0x0009;
    /// In the first language of the record, as is usual
    pub const SERVICE_NAME: u16 = 0x0100;
    /// Of the Device ID record only: others have other things there
    pub const VENDOR_ID: u16 = 0x0201;
    pub const PRODUCT_ID: u16 = 0x0202;
    pub const VENDOR_ID_SOURCE: u16 = 0x0205;
    /// Of a keyboard's or mouse's record: its class descriptors
    pub const HID_DESCRIPTOR_LIST: u16 = 0x0206;
    /// Of an audio gateway's record: whether it can reject calls
    pub const NETWORK: u16 = 0x0301;
    pub const SUPPORTED_FEATURES: u16 = 0x0311;
}

/// A data element. Integers keep the width they are written with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Element {
    Nil,
    U8(u8),
    U16(u16),
    U32(u32),
    /// 8 or 16 bytes, unsigned
    BigUint(Vec<u8>),
    /// Signed, as many bytes as it came with
    Int(Vec<u8>),
    Uuid(Uuid),
    Text(Vec<u8>),
    Bool(bool),
    Sequence(Vec<Element>),
    Alternative(Vec<Element>),
    Url(Vec<u8>),
}

/// How deep sequences may lie in each other: real records need about 5
const MAX_DEPTH: usize = 12;

impl Element {
    pub fn encode(&self, p: &mut Vec<u8>) {
        /// Types with a size field of their own (size index 5 to 7)
        fn sized(p: &mut Vec<u8>, kind: u8, data: &[u8]) {
            match data.len() {
                n @ 0..=0xFF => p.extend_from_slice(&[kind << 3 | 5, n as u8]),
                n @ 0x100..=0xFFFF => {
                    p.put_u8(kind << 3 | 6);
                    p.put_u16_be(n as u16);
                }
                n => {
                    p.put_u8(kind << 3 | 7);
                    p.put_u32_be(n as u32);
                }
            }
            p.extend_from_slice(data);
        }
        fn list(items: &[Element]) -> Vec<u8> {
            let mut data = Vec::new();
            for e in items {
                e.encode(&mut data);
            }
            data
        }
        /// 1, 2, 4, 8 or 16 bytes: size index 0 to 4
        fn fixed(p: &mut Vec<u8>, kind: u8, data: &[u8]) {
            p.put_u8(kind << 3 | data.len().trailing_zeros().min(4) as u8);
            p.extend_from_slice(data);
        }
        match self {
            Element::Nil => p.put_u8(0),
            Element::U8(v) => fixed(p, 1, &[*v]),
            Element::U16(v) => fixed(p, 1, &v.to_be_bytes()),
            Element::U32(v) => fixed(p, 1, &v.to_be_bytes()),
            Element::BigUint(v) => fixed(p, 1, v),
            Element::Int(v) => fixed(p, 2, v),
            Element::Uuid(u) => match u.as_short() {
                Some(v) => fixed(p, 3, &v.to_be_bytes()),
                None => fixed(p, 3, &u.0),
            },
            Element::Text(v) => sized(p, 4, v),
            Element::Bool(v) => fixed(p, 5, &[u8::from(*v)]),
            Element::Sequence(v) => sized(p, 6, &list(v)),
            Element::Alternative(v) => sized(p, 7, &list(v)),
            Element::Url(v) => sized(p, 8, v),
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut p = Vec::new();
        self.encode(&mut p);
        p
    }

    /// Reads one element from the front of `r`
    pub fn parse(r: &mut Reader) -> Result<Element, ParseError> {
        Element::parse_at(r, 0)
    }

    fn parse_at(r: &mut Reader, depth: usize) -> Result<Element, ParseError> {
        if depth > MAX_DEPTH {
            return Err(ParseError::Invalid("depth of a data element"));
        }
        let header = r.u8()?;
        let (kind, index) = (header >> 3, header & 7);
        if kind == 0 {
            return if index == 0 { Ok(Element::Nil) } else { Err(ParseError::Invalid("nil element")) };
        }
        let len = match index {
            0..=4 => 1usize << index,
            5 => r.u8()?.into(),
            6 => r.u16_be()?.into(),
            _ => usize::try_from(r.u32_be()?).map_err(|_| ParseError::Truncated)?,
        };
        let data = r.take(len)?;
        let list = |data| -> Result<Vec<Element>, ParseError> {
            let mut r = Reader::new(data);
            let mut items = Vec::new();
            while !r.is_empty() {
                items.push(Element::parse_at(&mut r, depth + 1)?);
            }
            Ok(items)
        };
        let mut d = Reader::new(data);
        let bad = Err(ParseError::Invalid("size of a data element"));
        // Only strings and lists have a size field
        if matches!(kind, 4 | 6 | 7 | 8) != (index >= 5) {
            return bad;
        }
        Ok(match (kind, len) {
            (1, 1) => Element::U8(d.u8()?),
            (1, 2) => Element::U16(d.u16_be()?),
            (1, 4) => Element::U32(d.u32_be()?),
            (1, _) => Element::BigUint(data.to_vec()),
            (2, _) => Element::Int(data.to_vec()),
            (3, 2) => Element::Uuid(Uuid::short(d.u16_be()?)),
            (3, 4) => Element::Uuid(Uuid::from_u32(d.u32_be()?)),
            (3, 16) => Element::Uuid(Uuid(d.array()?)),
            (4, _) => Element::Text(data.to_vec()),
            (5, 1) => Element::Bool(d.u8()? != 0),
            (6, _) => Element::Sequence(list(data)?),
            (7, _) => Element::Alternative(list(data)?),
            (8, _) => Element::Url(data.to_vec()),
            (0..=8, _) => return bad,
            _ => return Err(ParseError::Invalid("data element type")),
        })
    }

    pub fn as_list(&self) -> Option<&[Element]> {
        match self {
            Element::Sequence(v) | Element::Alternative(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_uint(&self) -> Option<u32> {
        match self {
            Element::U8(v) => Some((*v).into()),
            Element::U16(v) => Some((*v).into()),
            Element::U32(v) => Some(*v),
            _ => None,
        }
    }

    /// Whether `uuid` is in it, at any depth (how a service search matches)
    pub fn contains(&self, uuid: &Uuid) -> bool {
        match self {
            Element::Uuid(u) => u == uuid,
            Element::Sequence(v) | Element::Alternative(v) => v.iter().any(|e| e.contains(uuid)),
            _ => false,
        }
    }
}

/// A service record: its attributes, by ID in ascending order
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record(pub Vec<(u16, Element)>);

impl Record {
    pub fn get(&self, id: u16) -> Option<&Element> {
        self.0.iter().find(|(i, _)| *i == id).map(|(_, e)| e)
    }

    pub fn handle(&self) -> Option<u32> {
        self.get(attribute::SERVICE_RECORD_HANDLE)?.as_uint()
    }

    /// The parameter of `protocol` in the protocol descriptor list: L2CAP's
    /// PSM, AVDTP's version, RFCOMM's channel
    pub fn protocol_parameter(&self, protocol: &Uuid) -> Option<u32> {
        let find = |stack: &Element| {
            stack.as_list()?.iter().find_map(|p| match p.as_list()? {
                [Element::Uuid(u), value, ..] if u == protocol => value.as_uint(),
                _ => None,
            })
        };
        let list = self.get(attribute::PROTOCOL_DESCRIPTOR_LIST)?;
        match list {
            // More than one way to reach the service
            Element::Alternative(stacks) => stacks.iter().find_map(find),
            stack => find(stack),
        }
    }

    /// The attributes within `ranges`, as an attribute list
    pub fn select(&self, ranges: &[(u16, u16)]) -> Element {
        let mut out = Vec::new();
        for (id, value) in &self.0 {
            if ranges.iter().any(|(from, to)| (from..=to).contains(&id)) {
                out.push(Element::U16(*id));
                out.push(value.clone());
            }
        }
        Element::Sequence(out)
    }

    /// A record from an attribute list. A value without an ID is left out.
    pub fn from_list(list: &Element) -> Option<Record> {
        let pairs = list.as_list()?.as_chunks::<2>().0;
        Some(Record(
            pairs
                .iter()
                .filter_map(|[id, value]| match id {
                    Element::U16(id) => Some((*id, value.clone())),
                    _ => None,
                })
                .collect(),
        ))
    }
}

/// Error Response codes
pub mod error {
    pub const INVALID_RECORD_HANDLE: u16 = 0x0002;
    pub const INVALID_SYNTAX: u16 = 0x0003;
    pub const INVALID_CONTINUATION: u16 = 0x0005;
}

/// A continuation state is at most this long
pub const MAX_CONTINUATION: usize = 16;

/// A PDU, without its transaction ID
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pdu {
    ErrorResponse { code: u16 },
    ServiceSearchRequest { uuids: Vec<Uuid>, max_records: u16, continuation: Vec<u8> },
    ServiceSearchResponse { total: u16, handles: Vec<u32>, continuation: Vec<u8> },
    ServiceAttributeRequest { handle: u32, max_bytes: u16, ranges: Vec<(u16, u16)>, continuation: Vec<u8> },
    ServiceAttributeResponse { part: Vec<u8>, continuation: Vec<u8> },
    ServiceSearchAttributeRequest { uuids: Vec<Uuid>, max_bytes: u16, ranges: Vec<(u16, u16)>, continuation: Vec<u8> },
    ServiceSearchAttributeResponse { part: Vec<u8>, continuation: Vec<u8> },
}

fn uuid_list(uuids: &[Uuid]) -> Element {
    Element::Sequence(uuids.iter().map(|u| Element::Uuid(*u)).collect())
}

fn range_list(ranges: &[(u16, u16)]) -> Element {
    let one = |(from, to): &(u16, u16)| {
        if from == to { Element::U16(*from) } else { Element::U32(u32::from(*from) << 16 | u32::from(*to)) }
    };
    Element::Sequence(ranges.iter().map(one).collect())
}

fn parse_uuids(r: &mut Reader) -> Result<Vec<Uuid>, ParseError> {
    let bad = ParseError::Invalid("service search pattern");
    let Element::Sequence(items) = Element::parse(r)? else { return Err(bad) };
    items.iter().map(|e| if let Element::Uuid(u) = e { Ok(*u) } else { Err(bad) }).collect()
}

fn parse_ranges(r: &mut Reader) -> Result<Vec<(u16, u16)>, ParseError> {
    let bad = ParseError::Invalid("attribute ID list");
    let Element::Sequence(items) = Element::parse(r)? else { return Err(bad) };
    let one = |e: &Element| match e {
        Element::U16(id) => Ok((*id, *id)),
        Element::U32(v) => Ok(((v >> 16) as u16, *v as u16)),
        _ => Err(bad),
    };
    items.iter().map(one).collect()
}

fn parse_continuation(r: &mut Reader) -> Result<Vec<u8>, ParseError> {
    let n = usize::from(r.u8()?);
    if n > MAX_CONTINUATION {
        return Err(ParseError::Invalid("continuation state"));
    }
    r.take(n).map(<[u8]>::to_vec)
}

fn put_continuation(p: &mut Vec<u8>, continuation: &[u8]) {
    let c = &continuation[..continuation.len().min(MAX_CONTINUATION)];
    p.put_u8(c.len() as u8);
    p.extend_from_slice(c);
}

impl Pdu {
    pub fn encode(&self, transaction: u16) -> Vec<u8> {
        let mut p = vec![0u8; 5];
        p[1..3].copy_from_slice(&transaction.to_be_bytes());
        p[0] = match self {
            Pdu::ErrorResponse { code } => {
                p.put_u16_be(*code);
                0x01
            }
            Pdu::ServiceSearchRequest { uuids, max_records, continuation } => {
                uuid_list(uuids).encode(&mut p);
                p.put_u16_be(*max_records);
                put_continuation(&mut p, continuation);
                0x02
            }
            Pdu::ServiceSearchResponse { total, handles, continuation } => {
                p.put_u16_be(*total);
                p.put_u16_be(handles.len() as u16);
                for h in handles {
                    p.put_u32_be(*h);
                }
                put_continuation(&mut p, continuation);
                0x03
            }
            Pdu::ServiceAttributeRequest { handle, max_bytes, ranges, continuation } => {
                p.put_u32_be(*handle);
                p.put_u16_be(*max_bytes);
                range_list(ranges).encode(&mut p);
                put_continuation(&mut p, continuation);
                0x04
            }
            Pdu::ServiceSearchAttributeRequest { uuids, max_bytes, ranges, continuation } => {
                uuid_list(uuids).encode(&mut p);
                p.put_u16_be(*max_bytes);
                range_list(ranges).encode(&mut p);
                put_continuation(&mut p, continuation);
                0x06
            }
            Pdu::ServiceAttributeResponse { part, continuation }
            | Pdu::ServiceSearchAttributeResponse { part, continuation } => {
                p.put_u16_be(part.len() as u16);
                p.extend_from_slice(part);
                put_continuation(&mut p, continuation);
                if matches!(self, Pdu::ServiceAttributeResponse { .. }) { 0x05 } else { 0x07 }
            }
        };
        let len = (p.len() - 5) as u16;
        p[3..5].copy_from_slice(&len.to_be_bytes());
        p
    }

    /// The PDU and its transaction ID
    pub fn parse(packet: &[u8]) -> Result<(u16, Pdu), ParseError> {
        let mut r = Reader::new(packet);
        let kind = r.u8()?;
        let transaction = r.u16_be()?;
        let len = r.u16_be()?;
        let mut p = Reader::new(r.take(len.into())?);
        let p = &mut p;
        let pdu = match kind {
            0x01 => Pdu::ErrorResponse { code: p.u16_be()? },
            0x02 => Pdu::ServiceSearchRequest {
                uuids: parse_uuids(p)?,
                max_records: p.u16_be()?,
                continuation: parse_continuation(p)?,
            },
            0x03 => {
                let total = p.u16_be()?;
                let n = p.u16_be()?;
                let mut handles = Vec::new();
                for _ in 0..n {
                    handles.push(p.u32_be()?);
                }
                Pdu::ServiceSearchResponse { total, handles, continuation: parse_continuation(p)? }
            }
            0x04 => Pdu::ServiceAttributeRequest {
                handle: p.u32_be()?,
                max_bytes: p.u16_be()?,
                ranges: parse_ranges(p)?,
                continuation: parse_continuation(p)?,
            },
            0x06 => Pdu::ServiceSearchAttributeRequest {
                uuids: parse_uuids(p)?,
                max_bytes: p.u16_be()?,
                ranges: parse_ranges(p)?,
                continuation: parse_continuation(p)?,
            },
            0x05 | 0x07 => {
                let n = p.u16_be()?;
                let part = p.take(n.into())?.to_vec();
                let continuation = parse_continuation(p)?;
                if kind == 0x05 {
                    Pdu::ServiceAttributeResponse { part, continuation }
                } else {
                    Pdu::ServiceSearchAttributeResponse { part, continuation }
                }
            }
            _ => return Err(ParseError::Invalid("SDP PDU")),
        };
        Ok((transaction, pdu))
    }
}

/// The transaction ID of a PDU that is no valid one, for the error answer
pub fn transaction_of(packet: &[u8]) -> Option<u16> {
    let mut r = Reader::new(packet);
    r.u8().ok()?;
    r.u16_be().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_long_uuids() {
        assert_eq!(uuid::AUDIO_SINK.as_short(), Some(0x110B));
        assert_eq!(Element::Uuid(uuid::AUDIO_SINK).to_bytes(), [0x19, 0x11, 0x0B]);
        let long = Uuid([0xAA; 16]);
        assert_eq!(long.as_short(), None);
        let bytes = Element::Uuid(long).to_bytes();
        assert_eq!((bytes[0], bytes.len()), (0x1C, 17));
        // The 32-bit form of a short UUID is the same UUID
        let parsed = Element::parse(&mut Reader::new(&[0x1A, 0, 0, 0x11, 0x0B])).unwrap();
        assert_eq!(parsed, Element::Uuid(uuid::AUDIO_SINK));
    }

    #[test]
    fn elements_both_ways() {
        let e = Element::Sequence(vec![
            Element::Nil,
            Element::U8(1),
            Element::U16(0x0203),
            Element::U32(0x0405_0607),
            Element::BigUint(vec![9; 8]),
            Element::Int(vec![0xFF]),
            Element::Text(b"ab".to_vec()),
            Element::Bool(true),
            Element::Alternative(vec![Element::Url(b"u".to_vec())]),
        ]);
        let bytes = e.to_bytes();
        assert_eq!(&bytes[..13], [0x35, 33, 0x00, 0x08, 1, 0x09, 2, 3, 0x0A, 4, 5, 6, 7]);
        assert_eq!(Element::parse(&mut Reader::new(&bytes)).unwrap(), e);
        for n in 0..bytes.len() {
            assert!(Element::parse(&mut Reader::new(&bytes[..n])).is_err());
        }
    }

    #[test]
    fn long_strings_take_a_wider_size_field() {
        let bytes = Element::Text(vec![b'x'; 300]).to_bytes();
        assert_eq!(&bytes[..3], [0x26, 0x01, 0x2C]);
        assert_eq!(Element::parse(&mut Reader::new(&bytes)).unwrap(), Element::Text(vec![b'x'; 300]));
    }

    #[test]
    fn nested_too_deep_is_refused_without_a_stack_overflow() {
        let mut p = Vec::new();
        for _ in 0..60_000 {
            p.extend_from_slice(&[0x37, 0, 0, 0xFF, 0xFF]);
        }
        assert!(Element::parse(&mut Reader::new(&p)).is_err());
        let mut nested = Element::Nil;
        for _ in 0..40 {
            nested = Element::Sequence(vec![nested]);
        }
        assert!(Element::parse(&mut Reader::new(&nested.to_bytes())).is_err());
    }

    #[test]
    fn query_bytes() {
        let q = Pdu::ServiceSearchAttributeRequest {
            uuids: vec![uuid::AUDIO_SINK],
            max_bytes: 0x03F0,
            ranges: vec![(0x0001, 0x0001), (0x0004, 0x0009)],
            continuation: vec![],
        };
        let bytes = [
            0x06, 0x00, 0x01, 0x00, 0x12, // header: 18 bytes follow
            0x35, 0x03, 0x19, 0x11, 0x0B, // the service
            0x03, 0xF0, // at most
            0x35, 0x08, 0x09, 0x00, 0x01, 0x0A, 0x00, 0x04, 0x00, 0x09, // attributes
            0x00,
        ];
        assert_eq!(q.encode(1), bytes);
        assert_eq!(Pdu::parse(&bytes), Ok((1, q)));
    }

    #[test]
    fn every_pdu_both_ways_and_cut_short() {
        let pdus = [
            Pdu::ErrorResponse { code: 3 },
            Pdu::ServiceSearchRequest { uuids: vec![uuid::L2CAP], max_records: 5, continuation: vec![1] },
            Pdu::ServiceSearchResponse { total: 2, handles: vec![0x10000, 0x10001], continuation: vec![] },
            Pdu::ServiceAttributeRequest {
                handle: 0x10000,
                max_bytes: 100,
                ranges: vec![(0, 0xFFFF)],
                continuation: vec![1, 2],
            },
            Pdu::ServiceAttributeResponse { part: vec![0x35, 0], continuation: vec![] },
            Pdu::ServiceSearchAttributeResponse { part: vec![1, 2, 3], continuation: vec![0, 3] },
        ];
        for pdu in pdus {
            let bytes = pdu.encode(0x1234);
            assert_eq!(Pdu::parse(&bytes), Ok((0x1234, pdu)));
            for n in 0..bytes.len() {
                assert!(Pdu::parse(&bytes[..n]).is_err());
            }
        }
        assert_eq!(transaction_of(&[9, 0x12, 0x34]), Some(0x1234));
        assert_eq!(transaction_of(&[9, 0x12]), None);
    }

    #[test]
    fn protocol_parameters_of_a_record() {
        let protocol = |u, v| Element::Sequence(vec![Element::Uuid(u), Element::U16(v)]);
        let stack = Element::Sequence(vec![protocol(uuid::L2CAP, 0x19), protocol(uuid::AVDTP, 0x0103)]);
        for list in [stack.clone(), Element::Alternative(vec![stack])] {
            let r = Record(vec![(attribute::PROTOCOL_DESCRIPTOR_LIST, list)]);
            assert_eq!(r.protocol_parameter(&uuid::L2CAP), Some(0x19));
            assert_eq!(r.protocol_parameter(&uuid::AVDTP), Some(0x0103));
            assert_eq!(r.protocol_parameter(&uuid::AUDIO_SINK), None);
            assert_eq!(Record::from_list(&r.select(&[(0, 0xFFFF)])), Some(r.clone()));
            assert_eq!(r.select(&[(0, 3)]), Element::Sequence(vec![]));
        }
    }
}
