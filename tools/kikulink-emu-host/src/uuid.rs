//! UUIDs of 16 and of 128 bits, which a GATT server mixes (Core Vol 3 Part B,
//! 2.5.1).

/// The UUID that the short ones are part of
const BASE: u128 = 0x0000_0000_0000_1000_8000_0080_5F9B_34FB;
const PLACE: u32 = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uuid(u128);

impl From<u16> for Uuid {
    fn from(short: u16) -> Uuid {
        Uuid(BASE | u128::from(short) << PLACE)
    }
}

impl From<u128> for Uuid {
    fn from(long: u128) -> Uuid {
        Uuid(long)
    }
}

impl Uuid {
    /// None: only the long form names it
    pub fn short(self) -> Option<u16> {
        let short = (self.0 >> PLACE) as u16;
        (Uuid::from(short) == self).then_some(short)
    }

    /// As it is sent, in the short form if it has one
    pub(crate) fn to_wire(self) -> Vec<u8> {
        self.short().map_or_else(|| self.0.to_le_bytes().to_vec(), |short| short.to_le_bytes().to_vec())
    }

    pub(crate) fn from_wire(bytes: &[u8]) -> Option<Uuid> {
        match bytes.len() {
            2 => bytes.try_into().ok().map(|b| u16::from_le_bytes(b).into()),
            _ => bytes.try_into().ok().map(|b| u128::from_le_bytes(b).into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_name_the_same() {
        let short = Uuid::from(0x2902_u16);
        assert_eq!(Uuid::from(0x00002902_0000_1000_8000_00805F9B34FB_u128), short);
        assert_eq!((short.short(), short.to_wire()), (Some(0x2902), vec![0x02, 0x29]));
        let long = Uuid::from(0x6333651E_C481_4A3E_9169_7C902AAD37BB_u128);
        assert_eq!((long.short(), long.to_wire().len()), (None, 16));
        for uuid in [short, long] {
            assert_eq!(Uuid::from_wire(&uuid.to_wire()), Some(uuid));
        }
        assert_eq!(Uuid::from_wire(&[1, 2, 3]), None);
    }
}
