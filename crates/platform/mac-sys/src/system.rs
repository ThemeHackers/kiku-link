//! Which macOS this is.

use std::ffi::CStr;
use std::ptr;

/// The running macOS version (major, minor); None if it cannot be read
pub fn version() -> Option<(u32, u32)> {
    parse(&product_version()?)
}

/// The running macOS version as Apple writes it ("14.6.1"); None if it
/// cannot be read
pub fn product_version() -> Option<String> {
    text(c"kern.osproductversion")
}

/// The build of the running macOS ("23G93"); None if it cannot be read
pub fn build() -> Option<String> {
    text(c"kern.osversion")
}

/// A short text the kernel keeps under `name`
fn text(name: &CStr) -> Option<String> {
    // Far longer than a version or a build
    let mut text = [0u8; 64];
    let mut size = text.len();
    // SAFETY: the name is a C string. The kernel writes at most `size` bytes,
    // the length of `text`, and then their number to `size`; nothing is set.
    let status =
        unsafe { libc::sysctlbyname(name.as_ptr(), text.as_mut_ptr().cast(), &raw mut size, ptr::null_mut(), 0) };
    if status != 0 {
        return None;
    }
    // The text ends with a zero byte
    let text = text.get(..size)?.split(|&b| b == 0).next()?;
    std::str::from_utf8(text).ok().filter(|t| !t.is_empty()).map(str::to_owned)
}

/// From "14.6.1" or "15"
fn parse(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    Some((major, parts.next().map_or(Some(0), |minor| minor.parse().ok())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_two_numbers_count() {
        assert_eq!(parse("14.5"), Some((14, 5)));
        assert_eq!(parse("14.6.1"), Some((14, 6)));
        assert_eq!(parse("15"), Some((15, 0)));
        assert_eq!(parse("x"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn this_mac_tells_its_version() {
        assert!(version().is_some_and(|(major, _)| major >= 11));
        assert!(build().is_some());
    }
}
