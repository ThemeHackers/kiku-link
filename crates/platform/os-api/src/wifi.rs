//! The Wi-Fi of this PC: which channels its Bluetooth should avoid

use std::time::Duration;

use crate::OsError;

/// This PC's Wi-Fi
pub trait Wifi: Send + Sync {
    /// This PC's Wi-Fi interfaces and their channels; empty on a PC without
    /// Wi-Fi. Asks for nothing that needs the location permission.
    fn wifi_survey(&self) -> Result<WifiSurvey, OsError>;
    /// Asks every Wi-Fi interface for a fresh scan, waits `wait` for it and
    /// returns the 2.4 GHz access points heard, loudest first. Needs the
    /// location permission on Windows 11 24H2 and later; run it only when
    /// the user asks.
    fn wifi_scan_24ghz(&self, wait: Duration) -> Result<Vec<AccessPoint>, ScanError>;
}

/// One Wi-Fi interface of this PC
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiInterface {
    pub description: String,
    pub connected: bool,
    /// The 2.4 GHz channel (1-14) it is connected on; None when it is
    /// disconnected or on 5 GHz
    pub channel_24ghz: Option<u8>,
    /// The channel number it is connected on, any band (no band: see
    /// `connected_channel_24ghz`); None when disconnected
    pub channel: Option<u32>,
}

/// What `survey` found; empty on a PC without Wi-Fi
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WifiSurvey {
    pub interfaces: Vec<WifiInterface>,
}

impl WifiSurvey {
    /// 2.4 GHz channels this PC's interfaces are connected on (what AFH
    /// "auto" avoids); empty when no interface is on 2.4 GHz
    pub fn connected_channels_24ghz(&self) -> Vec<u8> {
        let mut channels: Vec<u8> =
            self.interfaces.iter().filter(|i| i.connected).filter_map(|i| i.channel_24ghz).collect();
        channels.sort_unstable();
        channels.dedup();
        channels
    }
}

/// An access point a scan heard
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessPoint {
    /// Empty for a hidden network
    pub ssid: String,
    /// The channel number on its band (1-14 on 2.4 GHz)
    pub channel: u8,
    /// Center frequency
    pub mhz: u32,
    /// dBm
    pub rssi: i32,
}

impl AccessPoint {
    pub fn is_24ghz(&self) -> bool {
        self.mhz < 2500
    }
}

/// Why `scan_24ghz` found nothing to list
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanError {
    /// No Wi-Fi interface (or the WLAN AutoConfig service is stopped)
    NoWifi,
    /// Windows' location setting keeps the list from apps
    LocationDenied,
    /// Wi-Fi is turned off (airplane mode or the Wi-Fi switch)
    RadioOff,
    /// Another WLAN API error
    Failed(u32),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connected_channels_come_from_connected_interfaces_only() {
        let interface = |connected, channel_24ghz: Option<u8>| WifiInterface {
            description: String::new(),
            connected,
            channel_24ghz,
            channel: channel_24ghz.map(u32::from),
        };
        // Disconnected (2026-10-17 case), or connected on 5 GHz: nothing
        for intf in [interface(false, None), interface(true, None)] {
            let s = WifiSurvey { interfaces: vec![intf] };
            assert!(s.connected_channels_24ghz().is_empty());
        }
        // Connected on 6; two interfaces on the same channel count once
        let s = WifiSurvey {
            interfaces: vec![interface(true, Some(6)), interface(true, Some(6)), interface(false, Some(1))],
        };
        assert_eq!(s.connected_channels_24ghz(), [6]);
    }
}
