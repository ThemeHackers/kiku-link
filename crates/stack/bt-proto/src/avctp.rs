//! AVCTP (AVCTP 1.4, 6): the transport of AVRCP's control channel. A
//! message is one packet, or several when it is longer than the channel
//! takes.

use crate::ParseError;
use crate::wire::{Put, Reader};

/// The profile identifier of AVRCP: UUID A/V Remote Control
pub const PID_AVRCP: u16 = 0x110E;

/// The largest AV/C frame (AVRCP 1.6, 6.1)
const MAX_MESSAGE: usize = 512;

/// A whole message
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// 0 to 15; a response has its command's
    pub label: u8,
    pub response: bool,
    /// In a response: the profile is not known here
    pub invalid_profile: bool,
    pub profile: u16,
    pub payload: Vec<u8>,
}

impl Message {
    /// As one packet: what this side sends is short
    pub fn encode(&self) -> Vec<u8> {
        let mut p = Vec::with_capacity(3 + self.payload.len());
        p.put_u8((self.label & 0x0F) << 4 | u8::from(self.response) << 1 | u8::from(self.invalid_profile));
        p.put_u16_be(self.profile);
        p.extend_from_slice(&self.payload);
        p
    }
}

/// Puts messages together
#[derive(Debug, Default)]
pub struct Assembler {
    partial: Option<(Message, u8)>,
}

impl Assembler {
    /// A packet from the channel. Gives the message it completes. A new
    /// message takes the place of one that was not finished.
    pub fn push(&mut self, packet: &[u8]) -> Result<Option<Message>, ParseError> {
        let mut r = Reader::new(packet);
        let header = r.u8()?;
        let label = header >> 4;
        let begin = |profile, payload: &[u8]| Message {
            label,
            response: header & 2 != 0,
            invalid_profile: header & 1 != 0,
            profile,
            payload: payload.to_vec(),
        };
        match header >> 2 & 3 {
            0 => {
                self.partial = None;
                let profile = r.u16_be()?;
                Ok(Some(begin(profile, r.rest())))
            }
            1 => {
                self.partial = None;
                let packets = r.u8()?;
                let profile = r.u16_be()?;
                if packets < 2 {
                    return Err(ParseError::Invalid("number of AVCTP packets"));
                }
                self.partial = Some((begin(profile, r.rest()), packets - 1));
                Ok(None)
            }
            kind => {
                let Some((mut message, left)) = self.partial.take() else {
                    return Err(ParseError::Invalid("AVCTP packet without a start"));
                };
                message.payload.extend_from_slice(r.rest());
                let last = left == 1;
                if message.label != label || last != (kind == 3) || message.payload.len() > MAX_MESSAGE {
                    return Err(ParseError::Invalid("AVCTP fragment"));
                }
                if last {
                    return Ok(Some(message));
                }
                self.partial = Some((message, left - 1));
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(payload: &[u8]) -> Message {
        Message { label: 5, response: true, invalid_profile: false, profile: PID_AVRCP, payload: payload.to_vec() }
    }

    #[test]
    fn a_message_in_one_packet() {
        let m = message(&[1, 2, 3]);
        assert_eq!(m.encode(), [0x52, 0x11, 0x0E, 1, 2, 3]);
        assert_eq!(Assembler::default().push(&m.encode()), Ok(Some(m)));
    }

    #[test]
    fn a_message_in_three_packets() {
        let mut a = Assembler::default();
        assert_eq!(a.push(&[0x56, 3, 0x11, 0x0E, 1]), Ok(None));
        assert_eq!(a.push(&[0x5A, 2]), Ok(None));
        assert_eq!(a.push(&[0x5E, 3]), Ok(Some(message(&[1, 2, 3]))));
        // Nothing of it is left
        assert!(a.push(&[0x5E, 3]).is_err());
    }

    #[test]
    fn broken_fragments_are_dropped() {
        for second in [&[0x6E, 3][..], &[0x5E, 3], &[0x5A]] {
            let mut a = Assembler::default();
            assert_eq!(a.push(&[0x56, 3, 0x11, 0x0E, 1]), Ok(None));
            let bad = a.push(second);
            assert_eq!(bad.is_ok(), second == [0x5A], "{second:?}");
        }
        let mut a = Assembler::default();
        assert!(a.push(&[0x56, 1, 0x11, 0x0E]).is_err());
        // It ends before it is longer than any may be
        a.push(&[0x56, 255, 0x11, 0x0E]).unwrap();
        assert!((0..9).any(|_| a.push(&[&[0x5A][..], &[0; 100]].concat()).is_err()));
        for len in 0..4 {
            for header in 0..=255u8 {
                let _ = a.push(&[header, 2, 0x11, 0x0E][..len]);
            }
        }
    }
}
