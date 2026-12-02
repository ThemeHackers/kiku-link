//! Audit of co-located 2.4 GHz wireless receivers, USB 3.0 hubs, other active
//! Bluetooth radios, and connected 2.4 GHz Wi-Fi channels on this PC.
//!
//! Consumer Bluetooth chips cannot inspect raw 2.4 GHz RF energy of proprietary
//! wireless peripherals (mice, keyboards, gaming headsets). Instead, this module
//! detects co-located transmitters attached to Windows via SetupAPI + ConfigMgr
//! (USB hub topology, USB 3.0 xHCI root hubs, known 2.4 GHz dongle VID/PIDs and
//! HID/audio descriptors) alongside active Windows Bluetooth radios and 2.4 GHz
//! Wi-Fi interfaces, so BlueCaster can warn about physical interference sources
//! and recommend channel-avoidance settings.

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_IDW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows::core::HSTRING;

use crate::usb_adapters::{self, UsbDevice};

/// Category of a co-located wireless interference source detected on this PC
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiverKind {
    /// A proprietary 2.4 GHz USB receiver / dongle (mouse, keyboard, headset, gamepad)
    Dongle24Ghz,
    /// Another active Windows Bluetooth radio running beside BlueCaster's adapter
    BluetoothRadio,
    /// A USB 3.0 SuperSpeed hub/port radiating 2.4 GHz broadband noise near the adapter
    Usb3Interference,
}

/// Estimated interference risk to BlueCaster's 2.4 GHz Bluetooth audio link
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterferenceRisk {
    Low,
    Medium,
    High,
}

/// One detected co-located wireless receiver or interference source
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedReceiver {
    pub name: String,
    pub vendor: String,
    pub vid: u16,
    pub pid: u16,
    pub kind: ReceiverKind,
    /// Plugged into the same USB hub as BlueCaster's Bluetooth adapter
    pub same_hub_as_bt: bool,
    /// Attached to a USB 3.0 SuperSpeed root hub / bus
    pub on_usb3: bool,
    pub risk: InterferenceRisk,
    /// Short machine-readable tag describing why this device was flagged
    pub reason: String,
}

/// Snapshot of local 2.4 GHz wireless coexistence risks on this PC
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WirelessAuditReport {
    pub receivers: Vec<DetectedReceiver>,
    /// Whether BlueCaster's active/preferred Bluetooth adapter sits on a USB 3.0 root hub
    pub bt_adapter_usb3: bool,
    /// Connected 2.4 GHz Wi-Fi channels (1-14) on this PC
    pub wifi_connected_24ghz: Vec<u8>,
    /// Another Windows Bluetooth radio is present and switched on
    pub other_bt_active: bool,
}

/// Inspects USB devices, Windows Bluetooth radios, and connected Wi-Fi channels.
/// `active_bt_instance_id` is the USB instance ID of the adapter BlueCaster uses
/// (if known), used to detect shared USB hubs and USB 3.0 proximity.
pub fn audit(active_bt_instance_id: Option<&str>) -> WirelessAuditReport {
    let bt_topo = active_bt_instance_id.map(usb_topology);
    let bt_hub = bt_topo.as_ref().and_then(|t| t.parent_hub.clone());
    let bt_adapter_usb3 = bt_topo.as_ref().is_some_and(|t| t.on_usb3);

    let mut receivers = Vec::new();

    // 1. Scan present USB devices for 2.4 GHz wireless peripheral dongles
    if let Ok(devices) = usb_adapters::enumerate(false) {
        for dev in &devices {
            if active_bt_instance_id.is_some_and(|id| id.eq_ignore_ascii_case(&dev.instance_id)) {
                continue;
            }
            if let Some((vendor, reason)) = classify_usb_24ghz_receiver(dev) {
                let topo = usb_topology(&dev.instance_id);
                let same_hub =
                    bt_hub.as_deref().zip(topo.parent_hub.as_deref()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
                let risk = if same_hub {
                    InterferenceRisk::High
                } else if topo.on_usb3 {
                    InterferenceRisk::Medium
                } else {
                    InterferenceRisk::Low
                };
                receivers.push(DetectedReceiver {
                    name: dev.display_name().to_owned(),
                    vendor: vendor.to_owned(),
                    vid: dev.vid,
                    pid: dev.pid,
                    kind: ReceiverKind::Dongle24Ghz,
                    same_hub_as_bt: same_hub,
                    on_usb3: topo.on_usb3,
                    risk,
                    reason: reason.to_owned(),
                });
            }
        }
    }

    // 2. Check for another active Bluetooth radio managed by Windows
    let win_radios = crate::bt_radios::radios();
    let switched_on = crate::bt_radios::switched_on().unwrap_or(true);
    let mut other_bt_active = false;
    for r in &win_radios {
        if active_bt_instance_id.is_some_and(|id| r.on_device(id)) {
            continue;
        }
        if switched_on {
            other_bt_active = true;
            receivers.push(DetectedReceiver {
                name: if r.name.is_empty() { "Windows Bluetooth Radio".into() } else { r.name.clone() },
                vendor: "Bluetooth".into(),
                vid: 0,
                pid: 0,
                kind: ReceiverKind::BluetoothRadio,
                same_hub_as_bt: false,
                on_usb3: false,
                risk: InterferenceRisk::High,
                reason: "co_located_bt_radio".into(),
            });
        }
    }

    // 3. Flag if BlueCaster's own Bluetooth adapter sits directly on a USB 3.0 root hub
    if bt_adapter_usb3 {
        receivers.push(DetectedReceiver {
            name: "USB 3.0 Root Hub".into(),
            vendor: "USB 3.0".into(),
            vid: 0,
            pid: 0,
            kind: ReceiverKind::Usb3Interference,
            same_hub_as_bt: true,
            on_usb3: true,
            risk: InterferenceRisk::Medium,
            reason: "usb3_broadband_noise".into(),
        });
    }

    // 4. Connected 2.4 GHz Wi-Fi channels (no location permission needed)
    let wifi_connected_24ghz = crate::wlan::survey().map(|s| s.connected_channels_24ghz()).unwrap_or_default();

    // Sort highest risk first, then shared hub first
    receivers.sort_by_key(|r| {
        let rank = match r.risk {
            InterferenceRisk::High => 0u8,
            InterferenceRisk::Medium => 1,
            InterferenceRisk::Low => 2,
        };
        (rank, !r.same_hub_as_bt, r.name.clone())
    });

    WirelessAuditReport { receivers, bt_adapter_usb3, wifi_connected_24ghz, other_bt_active }
}

/// Parent hub and USB 3.0 root-hub status of a USB device node
#[derive(Debug, Clone, Default)]
struct UsbTopology {
    parent_hub: Option<String>,
    on_usb3: bool,
}

fn usb_topology(instance_id: &str) -> UsbTopology {
    let mut devinst = 0u32;
    // SAFETY: NUL-terminated HSTRING and valid out pointer.
    if unsafe { CM_Locate_DevNodeW(&mut devinst, &HSTRING::from(instance_id), CM_LOCATE_DEVNODE_NORMAL) } != CR_SUCCESS
    {
        return UsbTopology::default();
    }
    let mut parent_hub = None;
    let mut on_usb3 = false;
    let mut cur = devinst;
    for depth in 0..8 {
        let mut parent = 0u32;
        // SAFETY: valid devinst and out pointer.
        if unsafe { CM_Get_Parent(&mut parent, cur, 0) } != CR_SUCCESS {
            break;
        }
        let mut buf = [0u16; 512];
        // SAFETY: valid devinst and writable UTF-16 buffer of known length.
        if unsafe { CM_Get_Device_IDW(parent, &mut buf, 0) } != CR_SUCCESS {
            break;
        }
        let id = crate::autostart::utf16_string(&buf);
        let upper = id.to_ascii_uppercase();
        if depth == 0 && (upper.contains("HUB") || upper.starts_with(r"USB\")) {
            parent_hub = Some(id.clone());
        }
        if upper.contains("ROOT_HUB30") || upper.contains("USB3") || upper.contains("XHCI") {
            on_usb3 = true;
        }
        cur = parent;
    }
    UsbTopology { parent_hub, on_usb3 }
}

/// Identifies a non-Bluetooth USB device that is very likely a 2.4 GHz wireless
/// peripheral receiver/dongle (mouse, keyboard, headset, controller).
pub fn classify_usb_24ghz_receiver(dev: &UsbDevice) -> Option<(&'static str, &'static str)> {
    if dev.looks_like_bluetooth() {
        return None;
    }
    let combined_name = match dev.bus_reported_name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        Some(bus) if !bus.eq_ignore_ascii_case(dev.name.trim()) => format!("{bus} {}", dev.name),
        _ => dev.display_name().to_owned(),
    };
    classify_vid_pid_name(dev.vid, dev.pid, &combined_name, &dev.manufacturer)
}

/// Pure classifier over `(vid, pid, display_name, manufacturer)` -> `(vendor, reason)`.
pub fn classify_vid_pid_name(
    vid: u16,
    pid: u16,
    name: &str,
    manufacturer: &str,
) -> Option<(&'static str, &'static str)> {
    let lower = format!("{} {}", name.to_ascii_lowercase(), manufacturer.to_ascii_lowercase());
    // Never misclassify Bluetooth adapters or Wi-Fi network adapters as 2.4 GHz peripheral dongles
    if lower.contains("bluetooth")
        || lower.contains("802.11")
        || lower.contains("wi-fi")
        || lower.contains("wifi")
        || lower.contains("wlan")
        || lower.contains("ethernet")
        || lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "nic")
    {
        return None;
    }

    // Known proprietary 2.4 GHz wireless peripheral dongle VID/PIDs
    match (vid, pid) {
        // Logitech Unifying / Bolt / Lightspeed / Nano 2.4 GHz receivers
        (0x046D, 0xC52B | 0xC532) => return Some(("Logitech", "logitech_unifying")),
        (0x046D, 0xC548) => return Some(("Logitech", "logitech_bolt")),
        (0x046D, 0xC539 | 0xC53A | 0xC53F | 0xC541 | 0xC545 | 0xC547 | 0xC54D) => {
            return Some(("Logitech", "logitech_lightspeed"));
        }
        (0x046D, p) if (0xC500..=0xC5FF).contains(&p) => return Some(("Logitech", "logitech_24ghz")),
        // Microsoft Xbox Wireless Adapter & 2.4 GHz Transceivers
        (0x045E, 0x02E6 | 0x02FE | 0x02F9) => return Some(("Microsoft", "xbox_wireless")),
        (0x045E, 0x0745 | 0x07A5 | 0x07B2 | 0x0800) => return Some(("Microsoft", "ms_24ghz_transceiver")),
        // Yichip / Royuan 2.4 GHz wireless mouse & keyboard dongles (e.g. M08, Attack Shark, Ajazz, Aula)
        (0x3151, 0x3020) => return Some(("Yichip / 2.4 GHz", "yichip_24ghz")),
        // Compx / Areson 2.4 GHz wireless mouse & keyboard receivers
        (0x25A7, 0xFA23 | 0xFA61 | 0xFA67 | 0xFA70) => return Some(("Compx / 2.4 GHz", "compx_24ghz")),
        // Telink / Maxxter 2.4 GHz wireless receivers
        (0x248A, 0x8367 | 0x8514 | 0xFA02) => return Some(("Telink / 2.4 GHz", "telink_24ghz")),
        // Nordic Semiconductor 2.4 GHz wireless receivers
        (0x1915, 0x1025 | 0x521F) => return Some(("Nordic / 2.4 GHz", "nordic_24ghz")),
        _ => {}
    }

    // Vendor + keyword heuristics for gaming & office 2.4 GHz wireless dongles
    let wireless_keyword = lower.contains("2.4g")
        || lower.contains("2.4 ghz")
        || lower.contains("2.4ghz")
        || lower.contains("wireless receiver")
        || lower.contains("usb receiver")
        || lower.contains("nano receiver")
        || lower.contains("rf receiver")
        || lower.contains("rf dongle")
        || lower.contains("wireless dongle")
        || lower.contains("wireless transceiver")
        || lower.contains("wireless device")
        || lower.contains("wireless mouse")
        || lower.contains("wireless keyboard")
        || lower.contains("wireless gaming")
        || lower.contains("wireless gamepad")
        || lower.contains("wireless controller")
        || lower.contains("unifying")
        || lower.contains("lightspeed")
        || lower.contains("hyperspeed")
        || lower.contains("slipstream")
        || (lower.contains("wireless")
            && (lower.contains("dongle") || lower.contains("receiver") || lower.contains("headset")));

    if !wireless_keyword {
        return None;
    }

    let vendor = match vid {
        0x046D => "Logitech",
        0x1532 => "Razer",
        0x1B1C => "Corsair",
        0x1038 => "SteelSeries",
        0x0951 | 0x03F0 => "HyperX / HP",
        0x0B05 => "ASUS ROG",
        0x045E => "Microsoft",
        0x0461 | 0x17EF => "Lenovo",
        0x413C => "Dell",
        0x3151 => "Yichip / 2.4 GHz",
        0x25A7 | 0x3554 => "Compx / 2.4 GHz",
        0x248A => "Telink / 2.4 GHz",
        0x1915 => "Nordic / 2.4 GHz",
        _ => "2.4 GHz Wireless",
    };
    Some((vendor, "dongle_24ghz"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_known_wireless_dongles_and_ignores_bluetooth() {
        assert_eq!(
            classify_vid_pid_name(0x046D, 0xC52B, "USB Receiver", "Logitech"),
            Some(("Logitech", "logitech_unifying"))
        );
        assert_eq!(
            classify_vid_pid_name(0x046D, 0xC548, "Logi Bolt Receiver", "Logitech"),
            Some(("Logitech", "logitech_bolt"))
        );
        assert_eq!(
            classify_vid_pid_name(0x046D, 0xC547, "USB Receiver", "Logitech"),
            Some(("Logitech", "logitech_lightspeed"))
        );
        assert_eq!(
            classify_vid_pid_name(0x045E, 0x02FE, "Xbox Wireless Adapter", "Microsoft"),
            Some(("Microsoft", "xbox_wireless"))
        );
        assert_eq!(
            classify_vid_pid_name(0x3151, 0x3020, "Wireless Device", "(Standard USB Host Controller)"),
            Some(("Yichip / 2.4 GHz", "yichip_24ghz"))
        );
        assert_eq!(
            classify_vid_pid_name(0x1234, 0x5678, "Wireless Device", ""),
            Some(("2.4 GHz Wireless", "dongle_24ghz"))
        );
        assert_eq!(
            classify_vid_pid_name(0x1532, 0x00AA, "Razer HyperSpeed Wireless Dongle", "Razer"),
            Some(("Razer", "dongle_24ghz"))
        );
        assert_eq!(
            classify_vid_pid_name(0x1234, 0x5678, "Generic 2.4G Wireless Receiver", ""),
            Some(("2.4 GHz Wireless", "dongle_24ghz"))
        );
        // Wired peripherals, Wi-Fi NICs, and Bluetooth adapters must not trigger
        assert_eq!(classify_vid_pid_name(0x046D, 0xC077, "USB Optical Mouse", "Logitech"), None);
        assert_eq!(classify_vid_pid_name(0x275D, 0x0BA6, "USB OPTICAL MOUSE", "(Standard system devices)"), None);
        assert_eq!(classify_vid_pid_name(0x1A2C, 0x4224, "USB Keyboard", "(Standard USB Host Controller)"), None);
        assert_eq!(
            classify_vid_pid_name(
                0x2357,
                0x0111,
                "802.11n NIC TP-Link Wireless USB Adapter",
                "Realtek Semiconductor Corp."
            ),
            None
        );
        assert_eq!(classify_vid_pid_name(0x0BDA, 0x8771, "Realtek Bluetooth 5.3 Adapter", "Realtek"), None);
    }
}
