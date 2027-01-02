//! What CoreWLAN's numbers for a Wi-Fi interface mean for the core. Plain
//! values: the tests run on every system.

use os_api::wifi::WifiInterface;

/// kCWInterfaceModeNone: it takes part in no network
const MODE_NONE: isize = 0;
/// kCWChannelBand2GHz
const BAND_2_4_GHZ: isize = 1;

/// The interface `name` in the mode `mode` (CWInterfaceMode), its radio on
/// `channel` (number and CWChannelBand)
///
/// The radio is on some channel without a network too, but does not stay
/// there: that channel is not passed on. An interface that shares the Mac's
/// connection counts as connected, as it keeps its channel busy.
pub(crate) fn interface(name: Option<String>, mode: isize, channel: Option<(isize, isize)>) -> WifiInterface {
    let connected = mode != MODE_NONE;
    let channel = channel.filter(|_| connected);
    WifiInterface {
        description: name.unwrap_or_else(|| "Wi-Fi".into()),
        connected,
        channel_24ghz: channel
            .filter(|c| c.1 == BAND_2_4_GHZ)
            .and_then(|c| u8::try_from(c.0).ok())
            .filter(|n| (1..=14).contains(n)),
        channel: channel.and_then(|c| u32::try_from(c.0).ok()).filter(|n| *n != 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATION: isize = 1;
    const HOST_AP: isize = 3;
    const BAND_5_GHZ: isize = 2;
    const BAND_6_GHZ: isize = 3;

    fn channels(mode: isize, channel: Option<(isize, isize)>) -> (bool, Option<u8>, Option<u32>) {
        let i = interface(Some("en0".into()), mode, channel);
        assert_eq!(i.description, "en0");
        (i.connected, i.channel_24ghz, i.channel)
    }

    #[test]
    fn only_2_4_ghz_is_in_the_way_of_bluetooth() {
        assert_eq!(channels(STATION, Some((6, BAND_2_4_GHZ))), (true, Some(6), Some(6)));
        assert_eq!(channels(STATION, Some((36, BAND_5_GHZ))), (true, None, Some(36)));
        // The same number on another band
        assert_eq!(channels(STATION, Some((5, BAND_6_GHZ))), (true, None, Some(5)));
        assert_eq!(channels(HOST_AP, Some((11, BAND_2_4_GHZ))), (true, Some(11), Some(11)));
    }

    #[test]
    fn a_channel_without_a_network_is_not_passed_on() {
        assert_eq!(channels(MODE_NONE, Some((1, BAND_2_4_GHZ))), (false, None, None));
        assert_eq!(channels(MODE_NONE, None), (false, None, None));
    }

    #[test]
    fn what_cannot_be_a_channel_is_none() {
        assert_eq!(channels(STATION, None), (true, None, None));
        assert_eq!(channels(STATION, Some((0, 0))), (true, None, None));
        assert_eq!(channels(STATION, Some((-1, BAND_2_4_GHZ))), (true, None, None));
        assert_eq!(channels(STATION, Some((300, BAND_2_4_GHZ))), (true, None, Some(300)));
        assert_eq!(interface(None, STATION, None).description, "Wi-Fi");
    }
}
