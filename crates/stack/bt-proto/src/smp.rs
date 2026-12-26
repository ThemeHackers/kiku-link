//! The Security Manager Protocol (Core Vol 3 Part H, 3): pairing messages.
//! Keys and numbers are most significant octet first here, as in the
//! specification's formulas; on the wire they are the other way round.

use crate::wire::{Put, Reader};
use crate::{BdAddr, ParseError};

/// Its channel on an LE link, and on a BR/EDR link
pub const CID: u16 = 0x0006;
pub const CID_BR_EDR: u16 = 0x0007;
/// The bit of [`CID_BR_EDR`] in the mask of fixed channels
pub const BR_EDR_CHANNEL_BIT: u8 = 0x80;

/// AuthReq
pub mod auth {
    pub const BONDING: u8 = 0x01;
    /// Nobody in between: with a number, if one end shows and the other
    /// types it
    pub const MITM: u8 = 0x04;
    pub const SECURE_CONNECTIONS: u8 = 0x08;
    /// Keys of the other transport are derived with the function h7
    pub const CT2: u8 = 0x20;
}

/// Key distribution
pub mod dist {
    pub const ENCRYPTION: u8 = 0x01;
    pub const IDENTITY: u8 = 0x02;
    pub const SIGNING: u8 = 0x04;
    /// The BR/EDR link key is derived
    pub const LINK_KEY: u8 = 0x08;
}

/// IO capabilities
pub const IO_DISPLAY_ONLY: u8 = 0x00;
pub const IO_KEYBOARD_ONLY: u8 = 0x02;
pub const IO_NO_INPUT_NO_OUTPUT: u8 = 0x03;
pub const IO_KEYBOARD_DISPLAY: u8 = 0x04;

/// Pairing Keypress Notification: the user types the number
pub const KEYPRESS_NOTIFICATION: u8 = 0x0E;

/// Why a pairing fails
pub mod reason {
    pub const AUTHENTICATION_REQUIREMENTS: u8 = 0x03;
    pub const CONFIRM_VALUE_FAILED: u8 = 0x04;
    pub const PAIRING_NOT_SUPPORTED: u8 = 0x05;
    pub const ENCRYPTION_KEY_SIZE: u8 = 0x06;
    pub const COMMAND_NOT_SUPPORTED: u8 = 0x07;
    pub const UNSPECIFIED: u8 = 0x08;
    pub const INVALID_PARAMETERS: u8 = 0x0A;
    pub const DHKEY_CHECK_FAILED: u8 = 0x0B;
    pub const CROSS_TRANSPORT_NOT_ALLOWED: u8 = 0x0E;
}

/// Pairing Request and Pairing Response
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    pub io: u8,
    pub oob: u8,
    pub auth: u8,
    pub key_size: u8,
    /// The keys the initiator gives, and the responder
    pub initiator_keys: u8,
    pub responder_keys: u8,
}

impl Features {
    fn parse(r: &mut Reader) -> Result<Features, ParseError> {
        let [io, oob, auth, key_size, initiator_keys, responder_keys] = r.array()?;
        Ok(Features { io, oob, auth, key_size, initiator_keys, responder_keys })
    }

    pub fn to_bytes(self) -> [u8; 6] {
        [self.io, self.oob, self.auth, self.key_size, self.initiator_keys, self.responder_keys]
    }
}

/// A message. `Debug` shows its code only: the rest is keys.
#[derive(Clone, PartialEq, Eq)]
pub enum Message {
    Request(Features),
    Response(Features),
    Confirm([u8; 16]),
    Random([u8; 16]),
    Failed(u8),
    EncryptionInformation([u8; 16]),
    CentralIdentification {
        ediv: u16,
        rand: [u8; 8],
    },
    IdentityInformation([u8; 16]),
    IdentityAddress {
        random: bool,
        addr: BdAddr,
    },
    SigningInformation([u8; 16]),
    SecurityRequest {
        auth: u8,
    },
    /// X and Y
    PublicKey([u8; 32], [u8; 32]),
    DhKeyCheck([u8; 16]),
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Smp(0x{:02X})", self.code())
    }
}

fn swapped<const N: usize>(r: &mut Reader) -> Result<[u8; N], ParseError> {
    r.array().map(|mut b: [u8; N]| {
        b.reverse();
        b
    })
}

fn put_swapped(p: &mut Vec<u8>, b: &[u8]) {
    p.extend(b.iter().rev());
}

impl Message {
    pub fn code(&self) -> u8 {
        match self {
            Message::Request(_) => 0x01,
            Message::Response(_) => 0x02,
            Message::Confirm(_) => 0x03,
            Message::Random(_) => 0x04,
            Message::Failed(_) => 0x05,
            Message::EncryptionInformation(_) => 0x06,
            Message::CentralIdentification { .. } => 0x07,
            Message::IdentityInformation(_) => 0x08,
            Message::IdentityAddress { .. } => 0x09,
            Message::SigningInformation(_) => 0x0A,
            Message::SecurityRequest { .. } => 0x0B,
            Message::PublicKey(..) => 0x0C,
            Message::DhKeyCheck(_) => 0x0D,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut p = vec![self.code()];
        match self {
            Message::Request(f) | Message::Response(f) => p.extend_from_slice(&f.to_bytes()),
            Message::Confirm(v)
            | Message::Random(v)
            | Message::EncryptionInformation(v)
            | Message::IdentityInformation(v)
            | Message::SigningInformation(v)
            | Message::DhKeyCheck(v) => put_swapped(&mut p, v),
            Message::Failed(v) | Message::SecurityRequest { auth: v } => p.put_u8(*v),
            Message::CentralIdentification { ediv, rand } => {
                p.put_u16_le(*ediv);
                put_swapped(&mut p, rand);
            }
            Message::IdentityAddress { random, addr } => {
                p.put_u8(u8::from(*random));
                p.put_addr(*addr);
            }
            Message::PublicKey(x, y) => {
                put_swapped(&mut p, x);
                put_swapped(&mut p, y);
            }
        }
        p
    }

    /// None: a code this version of the protocol does not have
    pub fn parse(pdu: &[u8]) -> Result<Option<Message>, ParseError> {
        let mut r = Reader::new(pdu);
        let m = match r.u8()? {
            0x01 => Message::Request(Features::parse(&mut r)?),
            0x02 => Message::Response(Features::parse(&mut r)?),
            0x03 => Message::Confirm(swapped(&mut r)?),
            0x04 => Message::Random(swapped(&mut r)?),
            0x05 => Message::Failed(r.u8()?),
            0x06 => Message::EncryptionInformation(swapped(&mut r)?),
            0x07 => Message::CentralIdentification { ediv: r.u16_le()?, rand: swapped(&mut r)? },
            0x08 => Message::IdentityInformation(swapped(&mut r)?),
            0x09 => Message::IdentityAddress { random: r.u8()? & 1 != 0, addr: r.addr()? },
            0x0A => Message::SigningInformation(swapped(&mut r)?),
            0x0B => Message::SecurityRequest { auth: r.u8()? },
            0x0C => Message::PublicKey(swapped(&mut r)?, swapped(&mut r)?),
            0x0D => Message::DhKeyCheck(swapped(&mut r)?),
            _ => return Ok(None),
        };
        if r.is_empty() { Ok(Some(m)) } else { Err(ParseError::Invalid("pairing message length")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_both_ways() {
        let f = Features { io: 3, oob: 0, auth: 9, key_size: 16, initiator_keys: 0xB, responder_keys: 3 };
        let key: [u8; 16] = std::array::from_fn(|i| i as u8);
        let all = [
            Message::Request(f),
            Message::Response(f),
            Message::Confirm(key),
            Message::Random(key),
            Message::Failed(5),
            Message::EncryptionInformation(key),
            Message::CentralIdentification { ediv: 0x1234, rand: [1, 2, 3, 4, 5, 6, 7, 8] },
            Message::IdentityInformation(key),
            Message::IdentityAddress { random: true, addr: BdAddr([0xC3, 1, 2, 3, 4, 5]) },
            Message::SigningInformation(key),
            Message::SecurityRequest { auth: 1 },
            Message::PublicKey([1; 32], [2; 32]),
            Message::DhKeyCheck(key),
        ];
        for (i, m) in all.iter().enumerate() {
            let p = m.encode();
            assert_eq!(usize::from(p[0]), i + 1);
            assert_eq!(Message::parse(&p), Ok(Some(m.clone())));
            // Too short, too long
            assert!(Message::parse(&p[..p.len() - 1]).is_err());
            assert!(Message::parse(&[&p[..], &[0]].concat()).is_err());
        }
        assert_eq!(all[2].encode()[1], 15);
        assert_eq!(format!("{:?}", all[5]), "Smp(0x06)");
    }

    #[test]
    fn unknown_codes() {
        assert_eq!(Message::parse(&[0x0E, 1]), Ok(None));
        assert!(Message::parse(&[]).is_err());
    }
}
