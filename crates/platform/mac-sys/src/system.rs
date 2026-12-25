//! Which macOS this is.

use std::ptr;

/// The running macOS version (major, minor); None if it cannot be read
pub fn version() -> Option<(u32, u32)> {
    // Far longer than a version
    let mut text = [0u8; 64];
    let mut size = text.len();
    // SAFETY: the name is a C string. The kernel writes at most `size` bytes,
    // the length of `text`, and then their number to `size`; nothing is set.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            text.as_mut_ptr().cast(),
            &raw mut size,
            ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return None;
    }
    // The text ends with a zero byte
    parse(text.get(..size)?.split(|&b| b == 0).next()?)
}

/// From "14.6.1" or "15"
fn parse(version: &[u8]) -> Option<(u32, u32)> {
    let mut parts = std::str::from_utf8(version).ok()?.split('.');
    let major = parts.next()?.parse().ok()?;
    Some((major, parts.next().map_or(Some(0), |minor| minor.parse().ok())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_two_numbers_count() {
        assert_eq!(parse(b"14.5"), Some((14, 5)));
        assert_eq!(parse(b"14.6.1"), Some((14, 6)));
        assert_eq!(parse(b"15"), Some((15, 0)));
        assert_eq!(parse(b"x"), None);
        assert_eq!(parse(b""), None);
    }

    #[test]
    fn this_mac_tells_its_version() {
        assert!(version().is_some_and(|(major, _)| major >= 11));
    }
}
