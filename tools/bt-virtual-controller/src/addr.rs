use std::fmt;
use std::str::FromStr;

/// A Bluetooth device address, in the order it is written (`00:A2:...`);
/// HCI has it the other way round
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BdAddr(pub [u8; 6]);

impl BdAddr {
    pub fn from_wire(mut bytes: [u8; 6]) -> BdAddr {
        bytes.reverse();
        BdAddr(bytes)
    }

    pub fn to_wire(self) -> [u8; 6] {
        let mut bytes = self.0;
        bytes.reverse();
        bytes
    }
}

/// An address of LE: `random` tells the two kinds apart, the same number can
/// be both
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LeAddr {
    pub addr: BdAddr,
    pub random: bool,
}

impl LeAddr {
    /// A private address that who has the key can resolve (Core Vol 6 Part
    /// B, 1.3.2.2)
    pub fn is_resolvable(&self) -> bool {
        self.random && self.addr.0[0] >> 6 == 1
    }
}

impl fmt::Display for BdAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{g:02X}")
    }
}

impl fmt::Debug for BdAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for BdAddr {
    type Err = String;

    fn from_str(text: &str) -> Result<BdAddr, String> {
        let wrong = || format!("{text}: not an address (00:A2:D0:00:00:01)");
        let mut bytes = [0; 6];
        let mut parts = text.split(':');
        for byte in &mut bytes {
            let part = parts.next().filter(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()));
            *byte = u8::from_str_radix(part.ok_or_else(wrong)?, 16).map_err(|_| wrong())?;
        }
        if parts.next().is_some() { Err(wrong()) } else { Ok(BdAddr(bytes)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_and_written() {
        let addr: BdAddr = "00:a2:D0:00:00:04".parse().unwrap();
        assert_eq!(addr.to_string(), "00:A2:D0:00:00:04");
        assert_eq!(addr.to_wire(), [4, 0, 0, 0xD0, 0xA2, 0]);
        assert_eq!(BdAddr::from_wire(addr.to_wire()), addr);
        for wrong in ["", "00:A2:D0:00:00", "00:A2:D0:00:00:01:02", "00:A2:D0:00:00:+1", "0:A2:D0:00:00:01"] {
            assert!(wrong.parse::<BdAddr>().is_err(), "{wrong}");
        }
    }
}
