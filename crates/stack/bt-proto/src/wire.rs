//! Reading and writing the fields of a PDU. HCI, L2CAP and ATT are little
//! endian (`le`), SDP, AVDTP, RTP and AVCTP big endian (`be`).

use crate::{BdAddr, ParseError};

/// Reads fields from the front of a PDU
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data }
    }

    pub fn remaining(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Everything not read yet
    pub fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.data)
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8], ParseError> {
        let (head, tail) = self.data.split_at_checked(n).ok_or(ParseError::Truncated)?;
        self.data = tail;
        Ok(head)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], ParseError> {
        let (head, tail) = self.data.split_first_chunk::<N>().ok_or(ParseError::Truncated)?;
        self.data = tail;
        Ok(*head)
    }

    pub fn u8(&mut self) -> Result<u8, ParseError> {
        self.array().map(|[b]| b)
    }

    pub fn u16_le(&mut self) -> Result<u16, ParseError> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u16_be(&mut self) -> Result<u16, ParseError> {
        self.array().map(u16::from_be_bytes)
    }

    pub fn u24_le(&mut self) -> Result<u32, ParseError> {
        self.array().map(|[a, b, c]| u32::from_le_bytes([a, b, c, 0]))
    }

    pub fn u32_le(&mut self) -> Result<u32, ParseError> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn u32_be(&mut self) -> Result<u32, ParseError> {
        self.array().map(u32::from_be_bytes)
    }

    pub fn addr(&mut self) -> Result<BdAddr, ParseError> {
        self.array().map(BdAddr::from_wire)
    }
}

/// Appends fields to a PDU
pub trait Put {
    fn put_u8(&mut self, v: u8);
    fn put_u16_le(&mut self, v: u16);
    fn put_u16_be(&mut self, v: u16);
    /// The lower 24 bits
    fn put_u24_le(&mut self, v: u32);
    fn put_u32_be(&mut self, v: u32);
    fn put_addr(&mut self, v: BdAddr);
}

impl Put for Vec<u8> {
    fn put_u8(&mut self, v: u8) {
        self.push(v);
    }

    fn put_u16_le(&mut self, v: u16) {
        self.extend_from_slice(&v.to_le_bytes());
    }

    fn put_u16_be(&mut self, v: u16) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn put_u24_le(&mut self, v: u32) {
        self.extend_from_slice(&v.to_le_bytes()[..3]);
    }

    fn put_u32_be(&mut self, v: u32) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn put_addr(&mut self, v: BdAddr) {
        self.extend_from_slice(&v.to_wire());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_until_the_end_and_not_beyond() {
        let mut r = Reader::new(&[1, 2, 3, 4, 5]);
        assert_eq!(r.u8(), Ok(1));
        assert_eq!(r.u16_le(), Ok(0x0302));
        assert_eq!(r.u32_be(), Err(ParseError::Truncated));
        // A failed read takes nothing
        assert_eq!(r.u16_be(), Ok(0x0405));
        assert!(r.is_empty());
        assert_eq!(r.take(1), Err(ParseError::Truncated));
        assert_eq!(r.take(0), Ok(&[][..]));
    }
}
