//! The data of advertisements and extended inquiry responses: a list of
//! (length, type, value) (Core Vol 3 Part C, 11).

pub const FLAGS: u8 = 0x01;
pub const SOME_16_BIT_SERVICES: u8 = 0x02;
pub const ALL_16_BIT_SERVICES: u8 = 0x03;
pub const SHORT_NAME: u8 = 0x08;
pub const NAME: u8 = 0x09;
pub const APPEARANCE: u8 = 0x19;

pub fn field(kind: u8, value: &[u8]) -> Vec<u8> {
    [&[value.len() as u8 + 1, kind][..], value].concat()
}

/// Type and value of each field, up to one that is cut short
fn fields(mut data: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let (&length, rest) = data.split_first()?;
        let (field, after) = rest.split_at_checked(length.into())?;
        data = after;
        let (&kind, value) = field.split_first()?;
        Some((kind, value))
    })
}

/// The value of the first field of a type; None also if a field before it is
/// cut short
pub fn find(data: &[u8], kind: u8) -> Option<&[u8]> {
    fields(data).find(|(k, _)| *k == kind).map(|(_, value)| value)
}

/// The services with a 16-bit UUID, those of an incomplete list first
pub fn services(data: &[u8]) -> Vec<u16> {
    let of = |kind| fields(data).filter(move |(k, _)| *k == kind).flat_map(|(_, value)| value.as_chunks::<2>().0);
    of(SOME_16_BIT_SERVICES).chain(of(ALL_16_BIT_SERVICES)).map(|uuid| u16::from_le_bytes(*uuid)).collect()
}

/// The complete name, or else the shortened one
pub fn name(data: &[u8]) -> Option<String> {
    let name = find(data, NAME).or_else(|| find(data, SHORT_NAME))?;
    Some(String::from_utf8_lossy(name).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_found() {
        let data = [field(FLAGS, &[6]), field(SHORT_NAME, b"BC"), field(NAME, b"BC Peer"), vec![0, 0]].concat();
        assert_eq!(find(&data, FLAGS), Some(&[6][..]));
        assert_eq!(name(&data).as_deref(), Some("BC Peer"));
        assert_eq!(name(&data[..7]).as_deref(), Some("BC"));
        assert_eq!(find(&data, APPEARANCE), None);
        assert_eq!(name(&[9, NAME, b'x']), None, "cut short");
    }

    #[test]
    fn services_are_listed() {
        let all = field(ALL_16_BIT_SERVICES, &[0x24, 0x11, 0x05, 0x11]);
        let data = [field(NAME, b"BC"), all, field(SOME_16_BIT_SERVICES, &[0x12, 0x18]), vec![0; 9]].concat();
        assert_eq!(services(&data), [0x1812, 0x1124, 0x1105]);
        assert!(services(&field(NAME, b"BC")).is_empty());
    }
}
