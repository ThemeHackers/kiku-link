//! Which side of a Core Audio device is recorded to get what plays on it.
//! Knows no device, so it is tested on every system.

/// The first macOS on which cpal records an output device (its README), and
/// BlueCaster an app
pub(crate) const TAP_MIN_VERSION: (u32, u32) = (14, 6);

/// The side of a device that is recorded
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    /// What it plays, through a process tap that cpal makes
    Output,
    /// What it plays, through a process tap of BlueCaster's own: cpal would
    /// record its input
    OwnTap,
    /// Its input
    Input,
}

/// What is known of an output device to be captured
#[derive(Clone, Copy, Debug)]
pub(crate) struct Playing {
    /// It also has an input
    pub has_input: bool,
    /// It is a driver without hardware, by the way Core Audio says it is
    /// connected. An aggregate device is not one: its inputs are those of
    /// the devices in it, microphones among them.
    pub is_virtual: bool,
}

impl Playing {
    /// The side that holds what is played to the device, or what macOS
    /// (`version`, None if unknown) cannot do
    pub fn side(self, version: Option<(u32, u32)>) -> Result<Side, &'static str> {
        match self {
            // A loopback driver: its input is what is played to it. That
            // takes no tap, so every macOS can record it.
            Playing { has_input: true, is_virtual: true } => Ok(Side::Input),
            _ if version.is_some_and(|v| v < TAP_MIN_VERSION) => Err("capturing an output device before macOS 14.6"),
            Playing { has_input: true, is_virtual: false } => Ok(Side::OwnTap),
            Playing { has_input: false, .. } => Ok(Side::Output),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: Option<(u32, u32)> = Some((14, 5));
    const NEW: Option<(u32, u32)> = Some((14, 6));

    #[test]
    fn a_loopback_driver_is_recorded_through_its_input() {
        let driver = Playing { has_input: true, is_virtual: true };
        for version in [OLD, NEW, None] {
            assert_eq!(driver.side(version), Ok(Side::Input));
        }
    }

    #[test]
    fn a_headsets_microphone_is_not_recorded() {
        let headset = Playing { has_input: true, is_virtual: false };
        assert!(headset.side(OLD).is_err());
        for version in [NEW, None] {
            assert_eq!(headset.side(version), Ok(Side::OwnTap));
        }
    }

    #[test]
    fn an_output_alone_is_tapped_from_macos_14_6() {
        for is_virtual in [false, true] {
            let output = Playing { has_input: false, is_virtual };
            assert!(output.side(OLD).is_err());
            for version in [NEW, Some((15, 0)), Some((26, 1)), None] {
                assert_eq!(output.side(version), Ok(Side::Output));
            }
        }
    }
}
