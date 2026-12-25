//! The Attribute Protocol (Core Vol 3 Part F, 3.4): what a client asks and
//! a server answers

use crate::ParseError;
use crate::wire::{Put, Reader};

/// Its channel on an LE link
pub const CID: u16 = 0x0004;
/// The MTU of an LE link before anything else is agreed
pub const DEFAULT_MTU: u16 = 23;
/// The longest value an attribute can have
pub const MAX_VALUE: usize = 512;

/// Attribute types of GATT (Core Vol 3 Part G, 3)
pub mod uuid {
    pub const PRIMARY_SERVICE: u16 = 0x2800;
    pub const SECONDARY_SERVICE: u16 = 0x2801;
    pub const INCLUDE: u16 = 0x2802;
    pub const CHARACTERISTIC: u16 = 0x2803;
    pub const CLIENT_CONFIGURATION: u16 = 0x2902;
}

/// Error codes
pub mod error {
    pub const INVALID_HANDLE: u8 = 0x01;
    pub const REQUEST_NOT_SUPPORTED: u8 = 0x06;
    pub const ATTRIBUTE_NOT_FOUND: u8 = 0x0A;
    pub const UNLIKELY_ERROR: u8 = 0x0E;
}

/// What a client sends
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    ExchangeMtu(u16),
    /// The types of the attributes in a range
    FindInformation {
        start: u16,
        end: u16,
    },
    ReadByType {
        start: u16,
        end: u16,
        uuid: u16,
    },
    ReadByGroupType {
        start: u16,
        end: u16,
        uuid: u16,
    },
    Read {
        handle: u16,
    },
    ReadBlob {
        handle: u16,
        offset: u16,
    },
    Write {
        handle: u16,
        value: Vec<u8>,
    },
    PrepareWrite {
        handle: u16,
        offset: u16,
        value: Vec<u8>,
    },
    /// Writes what was prepared, or drops it
    ExecuteWrite {
        write: bool,
    },
}

impl Request {
    pub fn opcode(&self) -> u8 {
        match self {
            Request::ExchangeMtu(_) => 0x02,
            Request::FindInformation { .. } => 0x04,
            Request::ReadByType { .. } => 0x08,
            Request::Read { .. } => 0x0A,
            Request::ReadBlob { .. } => 0x0C,
            Request::ReadByGroupType { .. } => 0x10,
            Request::Write { .. } => 0x12,
            Request::PrepareWrite { .. } => 0x16,
            Request::ExecuteWrite { .. } => 0x18,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut p = vec![self.opcode()];
        match self {
            Request::ExchangeMtu(mtu) => p.put_u16_le(*mtu),
            Request::FindInformation { start, end } => {
                p.put_u16_le(*start);
                p.put_u16_le(*end);
            }
            Request::ReadByType { start, end, uuid } | Request::ReadByGroupType { start, end, uuid } => {
                p.put_u16_le(*start);
                p.put_u16_le(*end);
                p.put_u16_le(*uuid);
            }
            Request::Read { handle } => p.put_u16_le(*handle),
            Request::ReadBlob { handle, offset } => {
                p.put_u16_le(*handle);
                p.put_u16_le(*offset);
            }
            Request::Write { handle, value } => {
                p.put_u16_le(*handle);
                p.extend_from_slice(value);
            }
            Request::PrepareWrite { handle, offset, value } => {
                p.put_u16_le(*handle);
                p.put_u16_le(*offset);
                p.extend_from_slice(value);
            }
            Request::ExecuteWrite { write } => p.put_u8(u8::from(*write)),
        }
        p
    }
}

/// Write Command: a write without an answer
pub fn write_command(handle: u16, value: &[u8]) -> Vec<u8> {
    let mut p = vec![0x52];
    p.put_u16_le(handle);
    p.extend_from_slice(value);
    p
}

pub fn confirmation() -> Vec<u8> {
    vec![0x1E]
}

pub fn error_response(request: u8, handle: u16, code: u8) -> Vec<u8> {
    let mut p = vec![0x01, request];
    p.put_u16_le(handle);
    p.put_u8(code);
    p
}

pub fn mtu_response(mtu: u16) -> Vec<u8> {
    let mut p = vec![0x03];
    p.put_u16_le(mtu);
    p
}

/// What arrives from the other end
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pdu {
    Error {
        request: u8,
        handle: u16,
        code: u8,
    },
    Mtu(u16),
    /// Handles with their types; a 128-bit one that is no 16-bit one in
    /// disguise is None
    Information(Vec<(u16, Option<u16>)>),
    /// Handles with their values
    Types(Vec<(u16, Vec<u8>)>),
    /// First and last handle of a group, and its value
    Groups(Vec<(u16, u16, Vec<u8>)>),
    /// Of Read and Read Blob, which this is the opcode of the answer to
    Value {
        request: u8,
        value: Vec<u8>,
    },
    Written,
    Prepared {
        handle: u16,
        offset: u16,
        value: Vec<u8>,
    },
    Executed,
    Notification {
        handle: u16,
        value: Vec<u8>,
    },
    Indication {
        handle: u16,
        value: Vec<u8>,
    },
    /// The other end's client asks this one: opcode, and the handle its
    /// request begins with
    Request {
        opcode: u8,
        handle: u16,
    },
    /// Needs no answer
    Ignored,
}

/// The records of an answer that says how long each one is
fn records<'a>(r: &mut Reader<'a>, least: usize) -> Result<Vec<&'a [u8]>, ParseError> {
    let len = usize::from(r.u8()?);
    let data = r.rest();
    if len < least || data.is_empty() || !data.len().is_multiple_of(len) {
        return Err(ParseError::Invalid("attribute list"));
    }
    Ok(data.chunks_exact(len).collect())
}

impl Pdu {
    pub fn parse(pdu: &[u8]) -> Result<Pdu, ParseError> {
        let mut r = Reader::new(pdu);
        let opcode = r.u8()?;
        Ok(match opcode {
            0x01 => Pdu::Error { request: r.u8()?, handle: r.u16_le()?, code: r.u8()? },
            0x03 => Pdu::Mtu(r.u16_le()?),
            0x05 => {
                let size = match r.u8()? {
                    1 => 2,
                    2 => 16,
                    _ => return Err(ParseError::Invalid("information format")),
                };
                let mut found = Vec::new();
                while !r.is_empty() {
                    found.push((r.u16_le()?, Uuid::parse(r.take(size)?)?.short()));
                }
                Pdu::Information(found)
            }
            0x09 => {
                let list = records(&mut r, 2)?;
                Pdu::Types(list.iter().map(|v| (u16::from_le_bytes([v[0], v[1]]), v[2..].to_vec())).collect())
            }
            0x0B | 0x0D => Pdu::Value { request: opcode - 1, value: r.rest().to_vec() },
            0x11 => {
                let group =
                    |v: &&[u8]| (u16::from_le_bytes([v[0], v[1]]), u16::from_le_bytes([v[2], v[3]]), v[4..].to_vec());
                Pdu::Groups(records(&mut r, 4)?.iter().map(group).collect())
            }
            0x13 => Pdu::Written,
            0x17 => Pdu::Prepared { handle: r.u16_le()?, offset: r.u16_le()?, value: r.rest().to_vec() },
            0x19 => Pdu::Executed,
            0x1B => Pdu::Notification { handle: r.u16_le()?, value: r.rest().to_vec() },
            0x1D => Pdu::Indication { handle: r.u16_le()?, value: r.rest().to_vec() },
            0x02 => Pdu::Request { opcode, handle: 0 },
            // Commands (bit 6) and a confirmation are not answered
            _ if opcode & 0x40 != 0 || opcode == 0x1E || opcode & 1 != 0 => Pdu::Ignored,
            _ => Pdu::Request { opcode, handle: r.u16_le().unwrap_or(0) },
        })
    }
}

/// The type of a service or characteristic, most significant octet first
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uuid(pub [u8; 16]);

const BASE: [u8; 16] = [0, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0x80, 0x5F, 0x9B, 0x34, 0xFB];

impl Uuid {
    pub fn from_short(v: u16) -> Uuid {
        let mut u = BASE;
        u[2..4].copy_from_slice(&v.to_be_bytes());
        Uuid(u)
    }

    /// From its 2 or 16 bytes on the wire
    pub fn parse(wire: &[u8]) -> Result<Uuid, ParseError> {
        if let Ok(short) = <[u8; 2]>::try_from(wire) {
            return Ok(Uuid::from_short(u16::from_le_bytes(short)));
        }
        let mut long = <[u8; 16]>::try_from(wire).map_err(|_| ParseError::Invalid("UUID length"))?;
        long.reverse();
        Ok(Uuid(long))
    }

    /// Its 16-bit form, if it has one
    pub fn short(self) -> Option<u16> {
        let [a, b, c, d, rest @ ..] = self.0;
        (a == 0 && b == 0 && rest == BASE[4..]).then_some(u16::from_be_bytes([c, d]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests() {
        assert_eq!(Request::ExchangeMtu(517).encode(), [0x02, 5, 2]);
        assert_eq!(
            Request::ReadByGroupType { start: 1, end: 0xFFFF, uuid: uuid::PRIMARY_SERVICE }.encode(),
            [0x10, 1, 0, 0xFF, 0xFF, 0, 0x28]
        );
        assert_eq!(Request::ReadBlob { handle: 3, offset: 22 }.encode(), [0x0C, 3, 0, 22, 0]);
        assert_eq!(Request::Write { handle: 3, value: vec![1, 0] }.encode(), [0x12, 3, 0, 1, 0]);
        assert_eq!(Request::ExecuteWrite { write: true }.encode(), [0x18, 1]);
        assert_eq!(write_command(3, &[9]), [0x52, 3, 0, 9]);
        assert_eq!(error_response(0x10, 1, error::ATTRIBUTE_NOT_FOUND), [0x01, 0x10, 1, 0, 0x0A]);
    }

    #[test]
    fn answers() {
        assert_eq!(Pdu::parse(&[0x01, 0x0A, 3, 0, 5]), Ok(Pdu::Error { request: 0x0A, handle: 3, code: 5 }));
        assert_eq!(Pdu::parse(&[0x05, 1, 4, 0, 2, 0x29]), Ok(Pdu::Information(vec![(4, Some(0x2902))])));
        assert_eq!(Pdu::parse(&[0x09, 3, 4, 0, 7, 5, 0, 8]), Ok(Pdu::Types(vec![(4, vec![7]), (5, vec![8])])));
        assert_eq!(Pdu::parse(&[0x11, 6, 1, 0, 9, 0, 0x4E, 0x18]), Ok(Pdu::Groups(vec![(1, 9, vec![0x4E, 0x18])])));
        assert_eq!(Pdu::parse(&[0x0D, 7]), Ok(Pdu::Value { request: 0x0C, value: vec![7] }));
        assert_eq!(Pdu::parse(&[0x1B, 3, 0]), Ok(Pdu::Notification { handle: 3, value: vec![] }));
    }

    #[test]
    fn lists_that_do_not_add_up_are_refused() {
        for bad in [&[0x09, 0][..], &[0x09, 0, 1], &[0x09, 3, 4, 0], &[0x09, 1, 4], &[0x11, 3, 1, 0, 9], &[0x05, 3, 1]]
        {
            assert!(Pdu::parse(bad).is_err(), "{bad:?}");
        }
        assert!(Pdu::parse(&[]).is_err());
        assert!(Pdu::parse(&[0x05, 1, 4, 0, 2]).is_err());
    }

    #[test]
    fn only_requests_are_to_be_answered() {
        assert_eq!(Pdu::parse(&[0x10, 1, 0, 0xFF, 0xFF, 0, 0x28]), Ok(Pdu::Request { opcode: 0x10, handle: 1 }));
        assert_eq!(Pdu::parse(&[0x02, 23, 0]), Ok(Pdu::Request { opcode: 0x02, handle: 0 }));
        for quiet in [0x52, 0xD2, 0x1E, 0x7F] {
            assert_eq!(Pdu::parse(&[quiet, 1, 0]), Ok(Pdu::Ignored));
        }
        for opcode in 0..=0xFF {
            for len in 0..24 {
                let _ = Pdu::parse(&[&[opcode][..], &vec![opcode ^ 1; len]].concat());
            }
        }
    }

    #[test]
    fn uuids() {
        let hid = Uuid::parse(&[0x12, 0x18]).unwrap();
        assert_eq!((hid, hid.short()), (Uuid::from_short(0x1812), Some(0x1812)));
        let mut wire = hid.0;
        wire.reverse();
        assert_eq!(Uuid::parse(&wire), Ok(hid));
        wire[0] = 0;
        assert_eq!(Uuid::parse(&wire).unwrap().short(), None);
        assert!(Uuid::parse(&[1, 2, 3, 4]).is_err());
    }
}
