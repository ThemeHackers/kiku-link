use std::fmt;

/// A Bluetooth device address, most significant octet first (as printed and
/// as bt-api has it). HCI carries it the other way round.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BdAddr(pub [u8; 6]);

impl BdAddr {
    /// From HCI's order, least significant octet first
    pub fn from_wire(mut bytes: [u8; 6]) -> BdAddr {
        bytes.reverse();
        BdAddr(bytes)
    }

    /// In HCI's order
    pub fn to_wire(self) -> [u8; 6] {
        let mut bytes = self.0;
        bytes.reverse();
        bytes
    }
}

/// The address itself: only where the user is meant to see it
impl fmt::Display for BdAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{g:02X}")
    }
}

/// Hidden: `{:?}` of an event or a command ends up in logs
impl fmt::Debug for BdAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BdAddr(..)")
    }
}

impl std::str::FromStr for BdAddr {
    type Err = crate::ParseError;

    fn from_str(s: &str) -> Result<BdAddr, crate::ParseError> {
        let bad = crate::ParseError::Invalid("address");
        let mut bytes = [0u8; 6];
        let mut parts = s.split(':');
        for b in &mut bytes {
            let part = parts.next().filter(|p| p.len() == 2).ok_or(bad)?;
            *b = u8::from_str_radix(part, 16).map_err(|_| bad)?;
        }
        if parts.next().is_some() { Err(bad) } else { Ok(BdAddr(bytes)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_wire_order() {
        let a: BdAddr = "00:A2:D0:00:00:02".parse().unwrap();
        assert_eq!(a.0, [0x00, 0xA2, 0xD0, 0x00, 0x00, 0x02]);
        assert_eq!(a.to_wire(), [0x02, 0x00, 0x00, 0xD0, 0xA2, 0x00]);
        assert_eq!(BdAddr::from_wire(a.to_wire()), a);
        assert_eq!(a.to_string(), "00:A2:D0:00:00:02");
        assert_eq!(format!("{a:?}"), "BdAddr(..)");
        for bad in ["", "00:A2:D0:00:00", "00:A2:D0:00:00:02:03", "0:A2:D0:00:00:02", "zz:A2:D0:00:00:02"] {
            assert!(bad.parse::<BdAddr>().is_err(), "{bad}");
        }
    }
}
