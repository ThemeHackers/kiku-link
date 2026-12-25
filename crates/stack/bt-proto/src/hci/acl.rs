//! ACL data packets (Core Vol 4 Part E, 5.4.2)

use super::HANDLE_MASK;
use crate::ParseError;
use crate::wire::Reader;

/// The Packet_Boundary_Flag: where in an L2CAP frame a packet lies
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    /// The first packet of a frame the controller never gives up on
    FirstNonFlushable,
    /// A later packet of a frame
    Continuing,
    /// The first packet of a frame; dropped after the link's flush timeout
    FirstFlushable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AclHeader {
    pub handle: u16,
    pub boundary: Boundary,
}

impl AclHeader {
    pub const SIZE: usize = 4;

    /// The header for `len` bytes of data
    pub fn to_bytes(self, len: u16) -> [u8; 4] {
        let pb = match self.boundary {
            Boundary::FirstNonFlushable => 0u16,
            Boundary::Continuing => 1,
            Boundary::FirstFlushable => 2,
        };
        let [h0, h1] = (self.handle & HANDLE_MASK | pb << 12).to_le_bytes();
        let [l0, l1] = len.to_le_bytes();
        [h0, h1, l0, l1]
    }

    /// The header and the data of a received packet
    pub fn parse(packet: &[u8]) -> Result<(AclHeader, &[u8]), ParseError> {
        let mut r = Reader::new(packet);
        let flags = r.u16_le()?;
        let len = r.u16_le()?;
        let data = r.take(len.into())?;
        let boundary = match flags >> 12 & 3 {
            0 => Boundary::FirstNonFlushable,
            1 => Boundary::Continuing,
            2 => Boundary::FirstFlushable,
            // A complete frame, on AMP controllers only
            _ => return Err(ParseError::Invalid("packet boundary flag")),
        };
        Ok((AclHeader { handle: flags & HANDLE_MASK, boundary }, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_both_ways() {
        let h = AclHeader { handle: 0x0123, boundary: Boundary::FirstFlushable };
        assert_eq!(h.to_bytes(3), [0x23, 0x21, 3, 0]);
        assert_eq!(AclHeader::parse(&[0x23, 0x21, 3, 0, 7, 8, 9]), Ok((h, &[7, 8, 9][..])));
        let c = AclHeader { handle: 0x0EFF, boundary: Boundary::Continuing };
        assert_eq!(c.to_bytes(0x0201), [0xFF, 0x1E, 0x01, 0x02]);
        assert_eq!(AclHeader { handle: 1, boundary: Boundary::FirstNonFlushable }.to_bytes(0), [1, 0, 0, 0]);
    }

    #[test]
    fn a_length_beyond_the_packet_is_refused() {
        assert_eq!(AclHeader::parse(&[0x23, 0x20, 3, 0, 7, 8]), Err(ParseError::Truncated));
        assert_eq!(AclHeader::parse(&[0x23]), Err(ParseError::Truncated));
        assert!(AclHeader::parse(&[0x23, 0x30, 0, 0]).is_err());
    }
}
