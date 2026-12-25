//! The RTP header of a media packet (AVDTP 1.3, 7.2.1; RFC 3550, 5.1)

/// Without contributing sources
pub const HEADER_SIZE: usize = 12;
/// The dynamic payload type A2DP sources use
pub const PAYLOAD_TYPE: u8 = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub marker: bool,
    pub payload_type: u8,
    pub sequence: u16,
    pub timestamp: u32,
    pub ssrc: u32,
}

impl Header {
    pub fn to_bytes(self) -> [u8; HEADER_SIZE] {
        let mut h = [0u8; HEADER_SIZE];
        h[0] = 0x80; // version 2, no padding, no extension, no CSRC
        h[1] = u8::from(self.marker) << 7 | (self.payload_type & 0x7F);
        h[2..4].copy_from_slice(&self.sequence.to_be_bytes());
        h[4..8].copy_from_slice(&self.timestamp.to_be_bytes());
        h[8..12].copy_from_slice(&self.ssrc.to_be_bytes());
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_bytes() {
        let h = Header { marker: false, payload_type: PAYLOAD_TYPE, sequence: 0x0102, timestamp: 0x0A0B0C0D, ssrc: 1 };
        assert_eq!(h.to_bytes(), [0x80, 0x60, 0x01, 0x02, 0x0A, 0x0B, 0x0C, 0x0D, 0, 0, 0, 1]);
        assert_eq!(Header { marker: true, ..h }.to_bytes()[1], 0xE0);
    }
}
