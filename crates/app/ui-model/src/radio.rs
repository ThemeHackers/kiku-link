//! The 2.4 GHz band as the Radio tab draws it: Bluetooth channel n is at
//! 2402 + n MHz (79 channels), a Wi-Fi channel spreads +-11 MHz around its
//! center (the same width bt-host's afh module avoids), plus 37 BLE data
//! channels and combined channel-collision analysis.

use ipc::{InterferenceRisk, LinkSample, WifiAccessPoint, WirelessAudit};

use crate::view::charts::Status;

use std::collections::BTreeSet;

pub const BT_CHANNELS: usize = 79;
pub const BLE_CHANNELS: usize = 37;
pub const BT_FIRST_MHZ: u32 = 2402;
pub const WIFI_HALF_WIDTH_MHZ: u32 = 11;
/// Wi-Fi channels that do not overlap each other
pub const WIFI_CLEAR_CHANNELS: [u32; 3] = [1, 6, 11];

/// Center frequency (MHz) of BLE data channel `ch` (0..37)
pub fn ble_channel_mhz(ch: usize) -> u32 {
    if ch <= 10 { 2404 + 2 * ch as u32 } else { 2428 + 2 * (ch as u32 - 11) }
}

/// Number of BLE data channels (out of 37) usable given a 79-channel BR/EDR map
pub fn ble_usable_count(br_in_use: &[bool]) -> usize {
    (0..BLE_CHANNELS)
        .filter(|&ch| {
            let f = ble_channel_mhz(ch);
            let bad = [-1i32, 0, 1]
                .into_iter()
                .filter(|&df| {
                    let idx = (f as i32 + df - BT_FIRST_MHZ as i32) as usize;
                    idx < br_in_use.len() && !br_in_use[idx]
                })
                .count();
            bad < 2
        })
        .count()
}

/// Center frequency of a 2.4 GHz Wi-Fi channel (1-14)
pub fn wifi_center_mhz(channel: u32) -> u32 {
    if channel == 14 { 2484 } else { 2407 + 5 * channel }
}

/// The link's channel map (10 bytes, bit n = channel n) as 79 flags: true
/// = the link hops over it. None without a reading.
pub fn channels_in_use(map: Option<&[u8]>) -> Option<Vec<bool>> {
    let map = map.filter(|m| m.len() >= 10)?;
    Some((0..BT_CHANNELS).map(|n| map[n >> 3] & (1 << (n & 7)) != 0).collect())
}

/// Bluetooth channels a Wi-Fi channel covers
pub fn wifi_covers(channel: u32) -> Vec<usize> {
    let c = wifi_center_mhz(channel);
    (0..BT_CHANNELS).filter(|&n| (BT_FIRST_MHZ + n as u32).abs_diff(c) <= WIFI_HALF_WIDTH_MHZ).collect()
}

/// "6, 11" -> [6, 11]
pub fn parse_wifi_channels(s: &str) -> Vec<u32> {
    s.split(|c: char| !c.is_ascii_digit())
        .filter(|run| !run.is_empty())
        .filter_map(|run| run.parse::<u32>().ok().or(Some(u32::MAX)))
        .filter(|n| (1..=14).contains(n))
        .collect()
}

/// The non-overlapping Wi-Fi channel (1, 6 or 11) whose Bluetooth channels
/// the link leaves out most, when it leaves out at least half of them:
/// where the interference most likely is. The Bluetooth channels in `avoided`
/// are left out on request and say nothing about interference; a Wi-Fi
/// channel with more than half its width among them is not judged.
pub fn busiest_wifi_channel(in_use: Option<&[bool]>, avoided: &BTreeSet<usize>) -> Option<u32> {
    let in_use = in_use?;
    let mut best = None;
    let mut best_share = 0.5;
    for ch in WIFI_CLEAR_CHANNELS {
        let all = wifi_covers(ch);
        let covered: Vec<usize> = all.iter().copied().filter(|n| !avoided.contains(n)).collect();
        if covered.len() * 2 < all.len() {
            continue;
        }
        let left_out = covered.iter().filter(|&&n| !in_use.get(n).copied().unwrap_or(false)).count();
        let share = left_out as f64 / covered.len() as f64;
        if share >= best_share {
            best = Some(ch);
            best_share = share;
        }
    }
    best
}

/// Height (0-1) of an access point drawn at `rssi` dBm: -90 dBm and
/// quieter at the floor, -30 dBm at the top
pub fn ap_level(rssi: f64) -> f64 {
    ((rssi + 90.0) / 60.0).clamp(0.0, 1.0)
}

/// Summary of 2.4 GHz channel collision & wireless interference analysis
#[derive(Debug, Clone, PartialEq)]
pub struct CollisionAnalysis {
    /// Per-Bluetooth-channel interference intensity (0.0 clean .. 1.0 severe)
    pub channel_heat: [f32; BT_CHANNELS],
    /// Overall 2.4 GHz congestion percentage (0..100)
    pub congestion_pct: u8,
    pub status: Status,
    /// Usable BR/EDR channels from the latest AFH map (out of 79)
    pub br_usable: Option<usize>,
    /// Derived usable BLE data channels (out of 37)
    pub ble_usable: Option<usize>,
    /// Non-overlapping Wi-Fi channels (1, 6, 11) showing significant interference
    pub hot_wifi_channels: Vec<u8>,
    /// Recommended `Settings.afh` value if a safer setting is advised and differs
    /// from the current policy
    pub recommended_afh: Option<String>,
}

/// Computes per-channel 2.4 GHz interference heat and channel-avoidance advice
/// from recent link AFH maps, scanned Wi-Fi access points, local wireless audit,
/// and the current `afh` setting.
pub fn analyze_collisions(
    samples: &[LinkSample],
    aps: &[WifiAccessPoint],
    audit: Option<&WirelessAudit>,
    current_afh: &str,
) -> CollisionAnalysis {
    let mut heat = [0.0f32; BT_CHANNELS];

    // 1. Controller AFH exclusion rate over recent samples (direct radio evidence)
    let mut map_count = 0usize;
    let mut excluded = [0u32; BT_CHANNELS];
    let mut latest_in_use: Option<Vec<bool>> = None;
    for s in samples.iter().rev().take(60) {
        if let Some(in_use) = channels_in_use(s.afh_map.as_deref()) {
            if latest_in_use.is_none() {
                latest_in_use = Some(in_use.clone());
            }
            map_count += 1;
            for (n, &ok) in in_use.iter().enumerate() {
                if !ok {
                    excluded[n] += 1;
                }
            }
        }
    }
    if map_count > 0 {
        for n in 0..BT_CHANNELS {
            let rate = excluded[n] as f32 / map_count as f32;
            heat[n] = heat[n].max(rate);
        }
    }

    // 2. Scanned 2.4 GHz Wi-Fi AP power summed per Bluetooth channel (-90..-50 dBm)
    let aps_24: Vec<&WifiAccessPoint> = aps.iter().filter(|a| a.mhz < 2500 && (1..=14).contains(&a.channel)).collect();
    if !aps_24.is_empty() {
        for (n, slot) in heat.iter_mut().enumerate() {
            let f = BT_FIRST_MHZ + n as u32;
            let mw: f64 = aps_24
                .iter()
                .filter(|ap| wifi_center_mhz(ap.channel as u32).abs_diff(f) <= WIFI_HALF_WIDTH_MHZ)
                .map(|ap| 10f64.powf(f64::from(ap.rssi) / 10.0))
                .sum();
            if mw > 0.0 {
                let dbm = 10.0 * mw.log10();
                let wifi_heat = ((dbm + 90.0) / 40.0).clamp(0.0, 1.0) as f32;
                // Blend Wi-Fi heat gently when controller has no complaints to avoid false alarms
                let weight = if map_count > 0 { 0.55 } else { 0.85 };
                *slot = slot.max(wifi_heat * weight);
            }
        }
    }

    // 3. Connected 2.4 GHz Wi-Fi channel of this PC (strongest local transmitter)
    let connected_wifi: &[u8] = audit.map_or(&[], |a| a.wifi_connected_24ghz.as_slice());
    for &ch in connected_wifi {
        if (1..=14).contains(&ch) {
            for n in wifi_covers(u32::from(ch)) {
                heat[n] = heat[n].max(0.75);
            }
        }
    }

    // 4. Identify hot non-overlapping Wi-Fi channels (1, 6, 11)
    let mut hot_wifi: Vec<(u8, f32)> = WIFI_CLEAR_CHANNELS
        .iter()
        .filter_map(|&ch| {
            let covered = wifi_covers(ch);
            let mean = covered.iter().map(|&n| heat[n]).sum::<f32>() / covered.len() as f32;
            (mean >= 0.45).then_some((ch as u8, mean))
        })
        .collect();
    hot_wifi.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let hot_wifi_channels: Vec<u8> = hot_wifi.iter().map(|(c, _)| *c).collect();

    // 5. Overall congestion % and status
    let mean_heat = heat.iter().sum::<f32>() / BT_CHANNELS as f32;
    let high_risk_hw = audit.is_some_and(|a| a.receivers.iter().any(|r| r.risk == InterferenceRisk::High));
    let med_risk_hw = audit.is_some_and(|a| a.receivers.iter().any(|r| r.risk == InterferenceRisk::Medium));
    let hw_bonus = if high_risk_hw {
        18.0
    } else if med_risk_hw {
        8.0
    } else {
        0.0
    };
    let congestion_pct = ((mean_heat * 100.0) + hw_bonus).round().clamp(0.0, 100.0) as u8;
    let status = if congestion_pct >= 45 || (high_risk_hw && congestion_pct >= 25) {
        Status::Bad
    } else if congestion_pct >= 20 || high_risk_hw || med_risk_hw {
        Status::Warn
    } else {
        Status::Good
    };

    // 6. Conservative AFH recommendation (never over-blocks; preserves >= 56 usable channels
    //    unless explicitly avoiding PC's own connected 2.4 GHz Wi-Fi)
    let cur = current_afh.trim();
    let recommended_afh = if !connected_wifi.is_empty() && (cur.is_empty() || cur == "off") {
        Some("auto".to_owned())
    } else if connected_wifi.is_empty() && !hot_wifi.is_empty() {
        // Recommend avoiding only the single hottest channel when radio evidence confirms congestion
        let top_ch = hot_wifi[0].0.to_string();
        let already_avoiding = parse_wifi_channels(cur).contains(&u32::from(hot_wifi[0].0));
        if hot_wifi[0].1 >= 0.60 && !already_avoiding && !cur.starts_with("blend-") { Some(top_ch) } else { None }
    } else {
        None
    };

    let br_usable = latest_in_use.as_ref().map(|u| u.iter().filter(|b| **b).count());
    let ble_usable = latest_in_use.as_deref().map(ble_usable_count);

    CollisionAnalysis {
        channel_heat: heat,
        congestion_pct,
        status,
        br_usable,
        ble_usable,
        hot_wifi_channels,
        recommended_afh,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [u8; 10] = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f];

    #[test]
    fn reads_the_channel_map_bit_by_bit() {
        assert_eq!(channels_in_use(None), None);
        assert_eq!(channels_in_use(Some(&[1, 2])), None);
        let all = channels_in_use(Some(&ALL)).unwrap();
        assert_eq!(all.len(), 79);
        assert!(all.iter().all(|&b| b));
        let m = channels_in_use(Some(&[0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x3f])).unwrap();
        assert!(!m[0]);
        assert!(m[1]);
        assert!(!m[78]);
    }

    #[test]
    fn places_wifi_channels_as_bt_hosts_afh_module_does() {
        assert_eq!(wifi_center_mhz(1), 2412);
        assert_eq!(wifi_center_mhz(14), 2484);
        // Channel 6: 2426-2448 MHz = Bluetooth channels 24-46
        let six = wifi_covers(6);
        assert_eq!(six[0], 24);
        assert_eq!(six[six.len() - 1], 46);
        assert_eq!(parse_wifi_channels("6, 11"), [6, 11]);
        assert_eq!(parse_wifi_channels("0;15;3"), [3]);
        assert_eq!(parse_wifi_channels("99999999999999999999, 1"), [1]);
    }

    #[test]
    fn names_the_wifi_channel_the_link_leaves_out_most() {
        let none = BTreeSet::new();
        assert_eq!(busiest_wifi_channel(None, &none), None);
        assert_eq!(busiest_wifi_channel(channels_in_use(Some(&ALL)).as_deref(), &none), None);
        let mut in_use = channels_in_use(Some(&ALL)).unwrap();
        for n in wifi_covers(11) {
            in_use[n] = false;
        }
        assert_eq!(busiest_wifi_channel(Some(&in_use), &none), Some(11));
        // Under half of a channel's width left out is not named
        let mut few = channels_in_use(Some(&ALL)).unwrap();
        for n in wifi_covers(1).into_iter().take(5) {
            few[n] = false;
        }
        assert_eq!(busiest_wifi_channel(Some(&few), &none), None);
    }

    // Issue #1256: Wi-Fi channels 4-9 avoided by hand were reported as
    // interference around channel 6
    #[test]
    fn channels_avoided_on_request_are_not_interference() {
        let avoided: BTreeSet<usize> = (4..=9).flat_map(wifi_covers).collect();
        assert_eq!((avoided.first(), avoided.last()), (Some(&14), Some(&61)));
        let mut in_use = channels_in_use(Some(&ALL)).unwrap();
        for &n in &avoided {
            in_use[n] = false;
        }
        assert_eq!(busiest_wifi_channel(Some(&in_use), &avoided), None);
        // Interference elsewhere is still named
        for n in wifi_covers(1) {
            in_use[n] = false;
        }
        assert_eq!(busiest_wifi_channel(Some(&in_use), &avoided), Some(1));
    }

    #[test]
    fn scales_signal_to_the_drawing() {
        assert_eq!(ap_level(-95.0), 0.0);
        assert!((ap_level(-60.0) - 0.5).abs() < 0.005);
        assert_eq!(ap_level(-20.0), 1.0);
    }

    #[test]
    fn analyzes_collisions_and_ble_usable_channels() {
        // All channels clean -> 37 BLE channels usable, low congestion
        let all = channels_in_use(Some(&ALL)).unwrap();
        assert_eq!(ble_usable_count(&all), BLE_CHANNELS);
        let clean = analyze_collisions(&[], &[], None, "auto");
        assert_eq!(clean.congestion_pct, 0);
        assert_eq!(clean.status, Status::Good);
        assert_eq!(clean.recommended_afh, None);

        // Connected 2.4 GHz Wi-Fi on channel 6 with AFH off -> recommends "auto"
        let audit = WirelessAudit {
            receivers: vec![],
            bt_adapter_usb3: false,
            wifi_connected_24ghz: vec![6],
            other_bt_active: false,
        };
        let on_wifi = analyze_collisions(&[], &[], Some(&audit), "off");
        assert!(on_wifi.hot_wifi_channels.contains(&6));
        assert_eq!(on_wifi.recommended_afh.as_deref(), Some("auto"));

        // Loud AP on ch 11 with no connected Wi-Fi -> recommends avoiding ch 11
        let loud = vec![WifiAccessPoint { ssid: "Busy".into(), channel: 11, mhz: 2462, rssi: -45 }];
        let busy = analyze_collisions(&[], &loud, None, "auto");
        assert!(busy.hot_wifi_channels.contains(&11));
        assert_eq!(busy.recommended_afh.as_deref(), Some("11"));
    }
}
