//! Synchronous connections, which carry a voice link: their parameters and
//! data packets (Core Vol 4 Part E, 5.4.3 and 7.1.26)

use super::HANDLE_MASK;
use crate::ParseError;
use crate::wire::{Put, Reader};

/// Packet types of a synchronous connection: the first six allow one, the
/// EDR ones forbid theirs
pub mod packet_type {
    pub const HV1: u16 = 0x0001;
    pub const HV3: u16 = 0x0004;
    pub const EV3: u16 = 0x0008;
    pub const EV4: u16 = 0x0010;
    pub const EV5: u16 = 0x0020;
    pub const NO_2EV3: u16 = 0x0040;
    pub const NO_3EV3: u16 = 0x0080;
    pub const NO_2EV5: u16 = 0x0100;
    pub const NO_3EV5: u16 = 0x0200;
    pub const NO_EDR: u16 = NO_2EV3 | NO_3EV3 | NO_2EV5 | NO_3EV5;
}

/// 64 kbit/s each way, as every codec of a voice link takes
const BANDWIDTH: u32 = 8000;

/// What a synchronous connection is asked for with
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncParams {
    /// In ms; 0xFFFF: whatever comes
    pub max_latency: u16,
    pub voice_setting: u16,
    /// 0: none, 1: to save power, 2: for quality, 0xFF: whatever comes
    pub retransmission: u8,
    pub packet_types: u16,
}

impl SyncParams {
    pub(super) fn put(&self, p: &mut Vec<u8>) {
        p.extend_from_slice(&BANDWIDTH.to_le_bytes());
        p.extend_from_slice(&BANDWIDTH.to_le_bytes());
        p.put_u16_le(self.max_latency);
        p.put_u16_le(self.voice_setting);
        p.put_u8(self.retransmission);
        p.put_u16_le(self.packet_types);
    }
}

/// The header of an SCO data packet
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScoHeader {
    pub handle: u16,
    /// Of a received packet: 0 correct, 1 may be wrong, 2 nothing received,
    /// 3 partly lost
    pub status: u8,
}

impl ScoHeader {
    pub const SIZE: usize = 3;

    /// The header for `len` bytes of data
    pub fn to_bytes(self, len: u8) -> [u8; 3] {
        let [h0, h1] = (self.handle & HANDLE_MASK).to_le_bytes();
        [h0, h1, len]
    }

    /// The header and the data of a received packet
    pub fn parse(packet: &[u8]) -> Result<(ScoHeader, &[u8]), ParseError> {
        let mut r = Reader::new(packet);
        let flags = r.u16_le()?;
        let len = r.u8()?;
        let data = r.take(len.into())?;
        Ok((ScoHeader { handle: flags & HANDLE_MASK, status: (flags >> 12 & 3) as u8 }, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_both_ways() {
        let h = ScoHeader { handle: 0x0123, status: 0 };
        assert_eq!(h.to_bytes(60), [0x23, 0x01, 60]);
        assert_eq!(ScoHeader::parse(&[0x23, 0x01, 2, 7, 8, 9]), Ok((h, &[7, 8][..])));
        let lost = ScoHeader { handle: 0x0123, status: 2 };
        assert_eq!(ScoHeader::parse(&[0x23, 0x21, 0]), Ok((lost, &[][..])));
    }

    #[test]
    fn a_length_beyond_the_packet_is_refused() {
        assert_eq!(ScoHeader::parse(&[0x23, 0x01, 3, 7, 8]), Err(ParseError::Truncated));
        assert_eq!(ScoHeader::parse(&[0x23, 0x01]), Err(ParseError::Truncated));
        assert_eq!(ScoHeader::parse(&[]), Err(ParseError::Truncated));
    }
}
