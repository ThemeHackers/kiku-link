//! The Wi-Fi interfaces and the channels they are on, from CoreWLAN.
//!
//! Only what CoreWLAN tells every program is read. The network's name, its
//! BSSID and the country code need the location permission: never read them
//! here. Nothing in this module makes macOS ask the user.
//!
//! Not run on a Mac yet.

use objc2::rc::autoreleasepool;
use objc2_core_wlan::CWWiFiClient;

use crate::Error;

/// A Wi-Fi interface as CoreWLAN describes it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    /// The BSD name ("en0")
    pub name: Option<String>,
    /// CWInterfaceMode: 0 while it takes part in no network
    pub mode: isize,
    /// The channel the radio is on; it has one without a network, too
    pub channel: Option<Channel>,
}

/// A Wi-Fi channel
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Channel {
    pub number: isize,
    /// CWChannelBand
    pub band: isize,
}

/// Every Wi-Fi interface; empty on a Mac without Wi-Fi
pub fn interfaces() -> Result<Vec<Interface>, Error> {
    autoreleasepool(|_| {
        // SAFETY: takes nothing. The client is one object for the whole
        // process, and only getters are called on it.
        let client = unsafe { CWWiFiClient::sharedWiFiClient() };
        // SAFETY: a getter, and the client is alive
        let list = unsafe { client.interfaces() }.ok_or(Error { call: "CWWiFiClient interfaces", code: 0 })?;
        Ok(list
            .iter()
            .map(|interface| {
                // SAFETY: getters of a live object, which take nothing
                let (name, mode, channel) =
                    unsafe { (interface.interfaceName(), interface.interfaceMode(), interface.wlanChannel()) };
                Interface {
                    name: name.map(|n| n.to_string()),
                    mode: mode.0,
                    channel: channel.map(|c| {
                        // SAFETY: as above
                        let (number, band) = unsafe { (c.channelNumber(), c.channelBand()) };
                        Channel { number, band: band.0 }
                    }),
                }
            })
            .collect())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Mac in a data center may have no Wi-Fi, and then no answer either:
    /// only that asking works, more than once
    #[test]
    fn the_interfaces_can_be_asked_for() {
        for _ in 0..2 {
            println!("{:?} Wi-Fi interfaces", interfaces().map(|i| i.len()));
        }
    }
}
