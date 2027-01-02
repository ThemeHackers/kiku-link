//! What Linux says of the Wi-Fi: whether the computer has any, from the files
//! in /sys, and what a frequency means for the core.

use std::path::Path;

use os_api::wifi::WifiInterface;

use crate::linux_usb::folders;

/// One folder per network interface
pub(crate) const INTERFACES: &str = "/sys/class/net";

/// Whether an interface in `root` ([`INTERFACES`]) is a Wi-Fi one: the kernel
/// links those to their radio
pub(crate) fn there(root: &Path) -> bool {
    folders(root).iter().any(|name| root.join(name).join("phy80211").exists())
}

/// The channel number of a frequency in MHz (IEEE 802.11, annex E), and
/// whether it is one of 2.4 GHz. None: no channel of 2.4, 5 or 6 GHz.
fn channel(mhz: u32) -> Option<(u32, bool)> {
    let number = |start: u32| (mhz - start).is_multiple_of(5).then_some((mhz - start) / 5);
    match mhz {
        2484 => Some((14, true)),
        2412..=2472 => number(2407).map(|n| (n, true)),
        5160..=5885 => number(5000).map(|n| (n, false)),
        // The one channel of 6 GHz off its raster
        5935 => Some((2, false)),
        5955..=7115 => number(5950).map(|n| (n, false)),
        _ => None,
    }
}

/// The interface `name`, its radio on `mhz`. Sharing the computer's
/// connection counts as connected, as it keeps the channel busy.
pub(crate) fn interface(name: String, connected: bool, mhz: Option<u32>) -> WifiInterface {
    let channel = mhz.filter(|_| connected).and_then(channel);
    WifiInterface {
        description: name,
        connected,
        channel_24ghz: channel.filter(|c| c.1).and_then(|c| u8::try_from(c.0).ok()),
        channel: channel.map(|c| c.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequencies_become_channels() {
        for (mhz, expected) in [
            (2412, Some((1, true))),
            (2437, Some((6, true))),
            (2472, Some((13, true))),
            (2484, Some((14, true))),
            (5180, Some((36, false))),
            (5885, Some((177, false))),
            (5935, Some((2, false))),
            (5955, Some((1, false))),
            (7115, Some((233, false))),
            (2413, None),
            (0, None),
            (60_480, None),
        ] {
            assert_eq!(channel(mhz), expected, "{mhz} MHz");
        }
    }

    #[test]
    fn only_a_connection_on_2_4_ghz_is_in_the_way_of_bluetooth() {
        let channels = |connected, mhz| {
            let i = interface("wlan0".into(), connected, mhz);
            assert_eq!((i.description.as_str(), i.connected), ("wlan0", connected));
            (i.channel_24ghz, i.channel)
        };
        assert_eq!(channels(true, Some(2462)), (Some(11), Some(11)));
        assert_eq!(channels(true, Some(5955)), (None, Some(1)));
        assert_eq!(channels(true, None), (None, None));
        assert_eq!(channels(false, Some(2412)), (None, None));
    }

    #[test]
    fn a_wifi_interface_has_a_radio() {
        let root = std::env::temp_dir().join(format!("bluecaster-wifi-{}", std::process::id()));
        std::fs::create_dir_all(root.join("eth0")).unwrap();
        assert!(!there(&root) && !there(&root.join("none")));
        std::fs::create_dir_all(root.join("wlan0/phy80211")).unwrap();
        assert!(there(&root));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
