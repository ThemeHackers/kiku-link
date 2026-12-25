//! The data of advertisements and extended inquiry responses: a list of
//! (length, type, value) (Core Vol 3 Part C, 11).

pub const FLAGS: u8 = 0x01;
pub const SOME_16_BIT_SERVICES: u8 = 0x02;
pub const SHORT_NAME: u8 = 0x08;
pub const NAME: u8 = 0x09;
pub const APPEARANCE: u8 = 0x19;

pub fn field(kind: u8, value: &[u8]) -> Vec<u8> {
    [&[value.len() as u8 + 1, kind][..], value].concat()
}

/// The value of the first field of a type; None also if a field before it is
/// cut short
pub fn find(mut data: &[u8], kind: u8) -> Option<&[u8]> {
    loop {
        let (&length, rest) = data.split_first().filter(|(n, _)| **n != 0)?;
        let (field, after) = rest.split_at_checked(length.into())?;
        if field[0] == kind {
            return Some(&field[1..]);
        }
        data = after;
    }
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
}
