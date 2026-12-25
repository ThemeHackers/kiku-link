//! How a cable is named: every cable is a device of its own, and its number
//! is the last part of the device's instance ID. Windows keeps that ID across
//! restarts and driver updates, and no two devices can have the same one, so
//! the number needs no other record.
//!
//! The private device is a child of the cable's device. A program that wants
//! one certain cable goes from the interface to the child, asks Windows for
//! the parent's instance ID, and gives it to [`number`]; it opens nothing on
//! the way.

/// What every cable's instance ID starts with, in the case Windows uses
pub const INSTANCE_PREFIX: &str = r"ROOT\BLUECASTERAUDIO\";

/// The value in the device's hardware key (`Device Parameters`) that limits
/// both ends of a cable to one sample rate, in Hz (REG_DWORD). Without the
/// value the cable offers all of [`RATES`]. The driver reads it when the
/// device starts.
pub const SAMPLE_RATE_VALUE: &str = "SampleRate";

/// The value in the same key with the cable's name (REG_SZ). Windows clears a
/// device's own name whenever it installs or updates the driver, so the
/// driver names the device again when it starts.
pub const NAME_VALUE: &str = "CableName";

/// Longest name of a cable, in UTF-16 units: device names in Windows' own
/// lists are cut not far beyond that
pub const MAX_NAME: usize = 64;

/// The rates a cable offers, in Hz; the default first
pub const RATES: [u32; 4] = [48_000, 44_100, 88_200, 96_000];

/// Whether `rate` can be written to [`SAMPLE_RATE_VALUE`]
pub const fn offers(rate: u32) -> bool {
    let mut i = 0;
    while i < RATES.len() {
        if RATES[i] == rate {
            return true;
        }
        i += 1;
    }
    false
}

/// The instance ID of cable `number`, to be shown with `{}`
pub struct InstanceId(pub u32);

impl core::fmt::Display for InstanceId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // Four digits at least, as Windows numbers such devices itself; more
        // where the number needs them
        write!(f, "{INSTANCE_PREFIX}{:04}", self.0)
    }
}

/// The cable's number, from 1. None for a device that is no cable, or was
/// not created by our tools.
pub fn number(instance_id: &str) -> Option<u32> {
    let (prefix, digits) = instance_id.split_at_checked(INSTANCE_PREFIX.len())?;
    // Windows compares instance IDs without regard to case
    if !prefix.eq_ignore_ascii_case(INSTANCE_PREFIX) || digits.len() < 4 || !digits.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    // One spelling per number: "00012" would name a second cable 12
    if digits.len() > 4 && digits.starts_with('0') {
        return None;
    }
    digits.parse().ok().filter(|&n| n != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::ToString;

    #[test]
    fn every_number_comes_back() {
        for n in [1, 2, 42, 9_999, 10_000, 123_456, u32::MAX] {
            assert_eq!(number(&InstanceId(n).to_string()), Some(n));
        }
        assert_eq!(InstanceId(7).to_string(), r"ROOT\BLUECASTERAUDIO\0007");
        assert_eq!(number(r"Root\BlueCasterAudio\0007"), Some(7));
    }

    #[test]
    fn other_devices_have_no_number() {
        for id in [
            r"ROOT\MEDIA\0000",
            r"ROOT\BLUECASTERAUDIO\",
            r"ROOT\BLUECASTERAUDIO\0000",
            r"ROOT\BLUECASTERAUDIO\1",
            r"ROOT\BLUECASTERAUDIO\00012",
            r"ROOT\BLUECASTERAUDIO\+001",
            r"ROOT\BLUECASTERAUDIO\0001\2",
            r"ROOT\BLUECASTERAUDIO\99999999999",
            "",
        ] {
            assert_eq!(number(id), None, "{id}");
        }
    }

    #[test]
    fn rates() {
        assert!(RATES.iter().all(|&r| offers(r)));
        assert!(!offers(0) && !offers(192_000));
    }
}
