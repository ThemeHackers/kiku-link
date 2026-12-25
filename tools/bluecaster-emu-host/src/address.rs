//! Device addresses.

use std::fmt;
use std::str::FromStr;

/// A device address, in the order it is written. The same six bytes can be a
/// public address and a random one: they are two different addresses.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Address {
    pub bytes: [u8; 6],
    pub random: bool,
}

impl Address {
    pub const NONE: Address = Address { bytes: [0; 6], random: false };

    pub fn public(bytes: [u8; 6]) -> Address {
        Address { bytes, random: false }
    }

    pub fn random(bytes: [u8; 6]) -> Address {
        Address { bytes, random: true }
    }

    /// From the order of HCI
    pub fn from_wire(mut bytes: [u8; 6], random: bool) -> Address {
        bytes.reverse();
        Address { bytes, random }
    }

    pub fn to_wire(self) -> [u8; 6] {
        let mut bytes = self.bytes;
        bytes.reverse();
        bytes
    }

    /// The type byte of HCI and SMP, then the address
    pub fn with_type(self) -> [u8; 7] {
        let [a, b, c, d, e, f] = self.to_wire();
        [self.random.into(), a, b, c, d, e, f]
    }

    /// Whether who has the identity key can tell whose address it is (Core
    /// Vol 6 Part B, 1.3.2.2)
    pub fn is_resolvable(self) -> bool {
        self.random && self.bytes[0] >> 6 == 0b01
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.bytes;
        write!(f, "{a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{g:02X}")
    }
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}{}", if self.random { "/random" } else { "" })
    }
}

/// A public address from its text form
impl FromStr for Address {
    type Err = String;

    fn from_str(text: &str) -> Result<Address, String> {
        let byte = |part: &str| {
            let digits = part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit());
            u8::from_str_radix(part, 16).ok().filter(|_| digits)
        };
        let bytes: Option<Vec<u8>> = text.split(':').map(byte).collect();
        let bytes = bytes.and_then(|b| b.try_into().ok());
        bytes.map(Address::public).ok_or_else(|| format!("{text}: not an address (00:A2:D0:00:00:20)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_and_written() {
        let address: Address = "00:a2:D0:00:00:20".parse().unwrap();
        assert_eq!(address.to_string(), "00:A2:D0:00:00:20");
        assert_eq!(address.with_type(), [0, 0x20, 0, 0, 0xD0, 0xA2, 0]);
        assert_eq!(Address::from_wire(address.to_wire(), false), address);
        assert_ne!(Address::random(address.bytes), address);
        for wrong in ["", "00:A2:D0:00:00", "00:A2:D0:00:00:01:02", "00:A2:D0:00:00:+1", "0:A2:D0:00:00:01"] {
            assert!(wrong.parse::<Address>().is_err(), "{wrong}");
        }
    }
}
