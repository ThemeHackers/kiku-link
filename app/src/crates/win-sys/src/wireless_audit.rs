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

use std::ffi::c_void;
use std::sync::Arc;

use windows::Win32::Devices::Bluetooth::GUID_BTHPORT_DEVICE_INTERFACE;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_IDW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CM_NOTIFY_ACTION,
    CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA,
    CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
    CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
};
use windows::Win32::Devices::Usb::{GUID_DEVINTERFACE_USB_DEVICE, GUID_DEVINTERFACE_USB_HUB};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::core::{GUID, HSTRING};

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

struct WatchCallback {
    on_change: Arc<dyn Fn() + Send + Sync>,
}

/// Real-time Windows PnP device arrival/removal watcher for USB devices, USB
/// hubs, and Bluetooth radios (`CM_Register_Notification`).
///
/// Fires without polling, administrator rights, or Windows Location access.
/// Unregisters cleanly on drop (blocking until in-flight callbacks finish).
pub struct WirelessDeviceWatch {
    handles: Vec<HCMNOTIFICATION>,
    callback: *mut WatchCallback,
}

// SAFETY: `handles` are only unregistered in Drop (CM_Unregister_Notification is
// thread-safe) and `callback` wraps an `Arc<dyn Fn() + Send + Sync>`.
unsafe impl Send for WirelessDeviceWatch {}
unsafe impl Sync for WirelessDeviceWatch {}

impl WirelessDeviceWatch {
    /// Registers PnP notifications for USB devices, USB hubs, and Windows
    /// Bluetooth radios. `on_change` runs on a Windows thread-pool thread and
    /// must return quickly (e.g. send on a channel).
    pub fn new(on_change: impl Fn() + Send + Sync + 'static) -> Result<WirelessDeviceWatch, String> {
        let classes: [GUID; 3] = [
            GUID_DEVINTERFACE_USB_DEVICE,
            GUID_DEVINTERFACE_USB_HUB,
            GUID_BTHPORT_DEVICE_INTERFACE,
        ];
        let callback = Box::into_raw(Box::new(WatchCallback { on_change: Arc::new(on_change) }));
        let mut handles = Vec::with_capacity(classes.len());
        for class_guid in classes {
            let filter = CM_NOTIFY_FILTER {
                cbSize: std::mem::size_of::<CM_NOTIFY_FILTER>() as u32,
                Flags: 0,
                FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
                Reserved: 0,
                u: CM_NOTIFY_FILTER_0 { DeviceInterface: CM_NOTIFY_FILTER_0_0 { ClassGuid: class_guid } },
            };
            let mut handle = HCMNOTIFICATION::default();
            // SAFETY: `filter` is fully initialized with its exact byte size,
            // `callback` remains valid until after `CM_Unregister_Notification`,
            // and `handle` is a valid out pointer.
            let cr = unsafe {
                CM_Register_Notification(&filter, Some(callback.cast::<c_void>()), Some(pnp_callback), &mut handle)
            };
            if cr != CR_SUCCESS {
                for h in handles {
                    // SAFETY: each handle in `handles` came from a successful
                    // `CM_Register_Notification` above.
                    unsafe {
                        let _ = CM_Unregister_Notification(h);
                    }
                }
                // SAFETY: all handles unregistered; `callback` is uniquely owned.
                unsafe {
                    drop(Box::from_raw(callback));
                }
                return Err(format!("CM_Register_Notification failed (CONFIGRET 0x{:08x})", cr.0));
            }
            handles.push(handle);
        }
        Ok(WirelessDeviceWatch { handles, callback })
    }
}

impl Drop for WirelessDeviceWatch {
    fn drop(&mut self) {
        for handle in self.handles.drain(..) {
            // SAFETY: `CM_Unregister_Notification` waits for any running
            // callbacks on `handle` before returning, so freeing `callback`
            // afterwards is race-free.
            unsafe {
                let _ = CM_Unregister_Notification(handle);
            }
        }
        if !self.callback.is_null() {
            // SAFETY: all notifications using `callback` are unregistered above.
            unsafe {
                drop(Box::from_raw(self.callback));
            }
            self.callback = std::ptr::null_mut();
        }
    }
}

unsafe extern "system" fn pnp_callback(
    _hnotify: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _event_data: *const CM_NOTIFY_EVENT_DATA,
    _event_data_size: u32,
) -> u32 {
    if context.is_null() {
        return ERROR_SUCCESS.0;
    }
    if action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL || action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL {
        // SAFETY: `context` is a valid `*const WatchCallback` kept alive until
        // after `CM_Unregister_Notification` completes.
        let cb = unsafe { &*context.cast::<WatchCallback>() };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (cb.on_change)()));
    }
    ERROR_SUCCESS.0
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

    // Layer 1: Verified dedicated 2.4 GHz wireless receiver/dongle VID/PIDs
    // (detected even when Windows only reports "USB Composite Device" / "USB Input Device")
    match (vid, pid) {
        // Logitech Unifying / Bolt / Lightspeed / Nano 2.4 GHz receivers & wireless headsets
        (0x046D, 0xC52B | 0xC52E | 0xC52F | 0xC532) => return Some(("Logitech", "logitech_unifying")),
        (0x046D, 0xC548) => return Some(("Logitech", "logitech_bolt")),
        (0x046D, 0xC539 | 0xC53A | 0xC53D | 0xC53F | 0xC541 | 0xC545 | 0xC547 | 0xC54B | 0xC54D | 0xC54E | 0xC54F) => {
            return Some(("Logitech", "logitech_lightspeed"));
        }
        (0x046D, p) if (0xC500..=0xC5FF).contains(&p) => return Some(("Logitech", "logitech_24ghz")),
        (
            0x046D,
            0x0A66 | 0x0A87 | 0x0A89 | 0x0AB5 | 0x0ABA | 0x0AC4 | 0x0AC6 | 0x0AD8 | 0x0AF0 | 0x0AF6 | 0x0AFE | 0x0B15,
        ) => return Some(("Logitech", "logitech_headset_24ghz")),

        // Razer HyperSpeed / HyperPolling 2.4 GHz dongles & wireless headsets
        (
            0x1532,
            0x007B | 0x007D | 0x0083 | 0x0086 | 0x0088 | 0x008A | 0x008F | 0x0090 | 0x0095 | 0x0099 | 0x009E | 0x00A4
            | 0x00A6 | 0x00AA | 0x00AC | 0x00B0 | 0x00B3 | 0x00B6 | 0x00B7 | 0x00B9 | 0x00BC | 0x00C0 | 0x00C2 | 0x00C4,
        ) => return Some(("Razer", "razer_hyperspeed")),
        (0x1532, 0x051A | 0x051C | 0x0528 | 0x0532 | 0x053A | 0x0555 | 0x0558 | 0x0560) => {
            return Some(("Razer", "razer_headset_24ghz"));
        }

        // Corsair SLIPSTREAM 2.4 GHz receivers & wireless headsets (Void / Virtuoso / HS70 / HS80)
        (
            0x1B1C,
            0x1B65 | 0x1B66 | 0x1B6B | 0x1B71 | 0x1B7B | 0x1B81 | 0x1B8F | 0x1B94 | 0x1B9E | 0x1BA6 | 0x1BAC | 0x1BB4
            | 0x1BC0,
        ) => return Some(("Corsair", "corsair_slipstream")),
        (
            0x1B1C,
            0x0A14 | 0x0A3E | 0x0A40 | 0x0A41 | 0x0A42 | 0x0A51 | 0x0A52 | 0x0A55 | 0x0A61 | 0x0A6B | 0x0A73 | 0x0A78
            | 0x0A96,
        ) => return Some(("Corsair", "corsair_headset_24ghz")),

        // SteelSeries Quantum 2.0 / Arctis / Nova 2.4 GHz wireless dongles
        (
            0x1038,
            0x1260 | 0x1290 | 0x1294 | 0x12AD | 0x12B3 | 0x12B6 | 0x12C2 | 0x12CB | 0x12CD | 0x12D5 | 0x12D7 | 0x12E0
            | 0x2202 | 0x2206 | 0x220A | 0x220E | 0x2212 | 0x2232 | 0x224E | 0x2258,
        ) => return Some(("SteelSeries", "steelseries_headset_24ghz")),
        (0x1038, 0x1826 | 0x1830 | 0x1836 | 0x1838 | 0x183C | 0x1840 | 0x1848 | 0x1850 | 0x1854 | 0x1858) => {
            return Some(("SteelSeries", "steelseries_quantum_24ghz"));
        }

        // HyperX (Kingston 0x0951 & HP 0x03F0) 2.4 GHz headsets & wireless mice
        (0x0951, 0x16C4 | 0x16EA | 0x16EB | 0x16ED | 0x1718 | 0x1727 | 0x1743) => {
            return Some(("HyperX", "hyperx_24ghz"));
        }
        (0x03F0, 0x018B | 0x0596 | 0x0696 | 0x098D | 0x0B92 | 0x0D93 | 0x0F8F) => {
            return Some(("HyperX / HP", "hyperx_24ghz"));
        }

        // ASUS ROG Omni / SpeedNova 2.4 GHz receivers
        (0x0B05, 0x18F0 | 0x1958 | 0x197C | 0x1996 | 0x1A18 | 0x1A42 | 0x1A8C | 0x1A91 | 0x1ACE | 0x1B08 | 0x1B2C) => {
            return Some(("ASUS ROG", "asus_rog_24ghz"));
        }

        // Microsoft Xbox Wireless Adapter & 2.4 GHz Transceivers
        (0x045E, 0x02E6 | 0x02FE | 0x02F9) => return Some(("Microsoft", "xbox_wireless")),
        (0x045E, 0x071D | 0x0745 | 0x074F | 0x07A5 | 0x07B2 | 0x0800) => {
            return Some(("Microsoft", "ms_24ghz_transceiver"));
        }

        // Sony / PlayStation Link / Pulse 3D / INZONE 2.4 GHz USB transceivers
        (0x054C, 0x0DF2 | 0x0E05 | 0x0E4F | 0x0E8A | 0x0EE9) => {
            return Some(("Sony / PlayStation", "sony_24ghz"));
        }

        // 8BitDo 2.4 GHz Gamepad Receivers & Wireless Adapters
        (0x2DC8, 0x3012 | 0x3013 | 0x3016 | 0x301A | 0x3105 | 0x3106 | 0x3107 | 0x3109 | 0x310A) => {
            return Some(("8BitDo", "8bitdo_24ghz"));
        }

        // Rapoo 2.4 GHz / 4K Nano receivers
        (0x24AE, 0x2000 | 0x2001 | 0x2002 | 0x2003 | 0x2010 | 0x2012 | 0x2013 | 0x2015 | 0x4005 | 0x4120) => {
            return Some(("Rapoo", "rapoo_24ghz"));
        }

        // Keychron Link 2.4 GHz dongles
        (0x3434, 0xD028 | 0xD030) => return Some(("Keychron", "keychron_24ghz")),

        // Pulsar 2.4 GHz / 4K / 8K dongles
        (0x3710, 0x5401 | 0x5402 | 0x5406 | 0x5408) => return Some(("Pulsar", "pulsar_24ghz")),

        // Lamzu 1K / 4K / 8K 2.4 GHz dongles
        (0x373E, 0x001E | 0x001F | 0x0024 | 0x0028) => return Some(("Lamzu", "lamzu_24ghz")),

        // Jabra Link 370 / 380 / 390, Poly/Plantronics BT600 / BT700 / D200 & EPOS BTD/GSA dongles
        (0x0B0E, 0x245E | 0x245F | 0x24C8 | 0x24C9 | 0x24CA | 0x24CB | 0x24D1 | 0x24D2) => {
            return Some(("Jabra", "jabra_link_24ghz"));
        }
        (0x047F, 0x02F6 | 0x02F7 | 0x02FA | 0x02FB | 0x0425 | 0x4254) => {
            return Some(("Poly / Plantronics", "poly_24ghz"));
        }
        (0x1395, 0x0074 | 0x008A | 0x0134 | 0x0300 | 0x0311) => {
            return Some(("EPOS / Sennheiser", "epos_24ghz"));
        }

        // Yichip / Royuan 2.4 GHz wireless mouse & keyboard dongles (M08, Attack Shark, Ajazz, Aula, Royal Kludge)
        (0x3151, 0x3020 | 0x4011 | 0x4015 | 0x5020) => return Some(("Yichip / 2.4 GHz", "yichip_24ghz")),

        // Compx / Areson / CX52850 2.4 GHz receivers (VGN, VXE, Attack Shark X3/R1, MCHOSE, Darmoshark, Zaopin, UGREEN, Fantech)
        (0x25A7, 0xFA23 | 0xFA61 | 0xFA67 | 0xFA68 | 0xFA70 | 0xFA7B | 0xFA7C) => {
            return Some(("Compx / 2.4 GHz", "compx_24ghz"));
        }
        (0x3554, 0xF58A | 0xF58E | 0xF58F | 0xF595 | 0xF5B5 | 0xF5F6 | 0xF5F7 | 0xFA09) => {
            return Some(("Compx / 2.4 GHz", "compx_24ghz"));
        }

        // Telink / Maxxter TLSR825x 2.4 GHz wireless receivers
        (0x248A, 0x8366 | 0x8367 | 0x8514 | 0xFA02) => return Some(("Telink / 2.4 GHz", "telink_24ghz")),

        // Nordic Semiconductor nRF24 / nRF52840 2.4 GHz wireless receivers
        (0x1915, 0x1025 | 0x520F | 0x521A | 0x521F | 0xEEEE) => return Some(("Nordic / 2.4 GHz", "nordic_24ghz")),
        _ => {}
    }

    // Layer 2: Keyword heuristics for unlisted / newly released 2.4 GHz dongles, mice, keyboards, headsets & mics
    let wireless_keyword = lower.contains("2.4g")
        || lower.contains("2.4 ghz")
        || lower.contains("2.4ghz")
        || lower.contains("wireless receiver")
        || lower.contains("usb receiver")
        || lower.contains("nano receiver")
        || lower.contains("omni receiver")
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
        || lower.contains("wireless headset")
        || lower.contains("wireless audio")
        || lower.contains("wireless mic")
        || lower.contains("4k dongle")
        || lower.contains("8k dongle")
        || lower.contains("4khz dongle")
        || lower.contains("8khz dongle")
        || lower.contains("unifying")
        || lower.contains("lightspeed")
        || lower.contains("hyperspeed")
        || lower.contains("hyperpolling")
        || lower.contains("slipstream")
        || lower.contains("speednova")
        || lower.contains("airstrike")
        || (lower.contains("wireless")
            && (lower.contains("dongle") || lower.contains("receiver") || lower.contains("headset")));

    if !wireless_keyword {
        return None;
    }

    Some((vendor_name_for_vid(vid), "dongle_24ghz"))
}

fn vendor_name_for_vid(vid: u16) -> &'static str {
    match vid {
        0x046D => "Logitech",
        0x1532 => "Razer",
        0x1B1C => "Corsair",
        0x1038 => "SteelSeries",
        0x0951 => "HyperX",
        0x03F0 => "HyperX / HP",
        0x0B05 => "ASUS ROG",
        0x045E => "Microsoft",
        0x054C => "Sony / PlayStation",
        0x0461 | 0x17EF => "Lenovo",
        0x413C | 0x187C => "Dell / Alienware",
        0x3151 => "Yichip / 2.4 GHz",
        0x25A7 | 0x3554 => "Compx / 2.4 GHz",
        0x248A => "Telink / 2.4 GHz",
        0x1915 => "Nordic / 2.4 GHz",
        0x258A => "Sino Wealth / 2.4 GHz",
        0x093A => "PixArt / 2.4 GHz",
        0x24AE => "Rapoo",
        0x3434 => "Keychron",
        0x19F5 => "NuPhy",
        0x3710 => "Pulsar",
        0x373E => "Lamzu",
        0x3367 => "Endgame Gear",
        0x36A7 => "WLMOUSE",
        0x361D => "Finalmouse",
        0x3636 => "G-Wolves",
        0x3057 => "ZOWIE / BenQ",
        0x3537 => "VAXEE",
        0x2DC8 => "8BitDo",
        0x1E7D | 0x10F5 => "Turtle Beach / ROCCAT",
        0x2516 => "Cooler Master",
        0x1462 => "MSI",
        0x1044 => "Gigabyte",
        0x0B0E => "Jabra",
        0x047F => "Poly / Plantronics",
        0x1395 => "EPOS / Sennheiser",
        0x041E => "Creative",
        0x19F7 => "RODE",
        0x2CA3 => "DJI",
        0x3482 => "Hollyland",
        0x2B89 => "UGREEN",
        0x320F => "Akko / MonsGeek",
        0x09DA => "A4Tech / Bloody",
        0x056E => "ELECOM",
        0x0458 => "Genius",
        _ => "2.4 GHz Wireless",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_known_wireless_dongles_and_ignores_bluetooth() {
        // Major gaming & office receivers (exact VID:PID)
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
            classify_vid_pid_name(0x1532, 0x00B3, "USB Composite Device", ""),
            Some(("Razer", "razer_hyperspeed"))
        );
        assert_eq!(
            classify_vid_pid_name(0x1B1C, 0x1B94, "USB Composite Device", ""),
            Some(("Corsair", "corsair_slipstream"))
        );
        assert_eq!(
            classify_vid_pid_name(0x1038, 0x2202, "USB Audio Device", ""),
            Some(("SteelSeries", "steelseries_headset_24ghz"))
        );
        assert_eq!(classify_vid_pid_name(0x0951, 0x1718, "USB Audio Device", ""), Some(("HyperX", "hyperx_24ghz")));
        assert_eq!(
            classify_vid_pid_name(0x0B05, 0x1ACE, "USB Composite Device", ""),
            Some(("ASUS ROG", "asus_rog_24ghz"))
        );
        assert_eq!(
            classify_vid_pid_name(0x045E, 0x02FE, "Xbox Wireless Adapter", "Microsoft"),
            Some(("Microsoft", "xbox_wireless"))
        );
        assert_eq!(
            classify_vid_pid_name(0x054C, 0x0E05, "USB Audio Device", ""),
            Some(("Sony / PlayStation", "sony_24ghz"))
        );
        assert_eq!(classify_vid_pid_name(0x2DC8, 0x3109, "USB Composite Device", ""), Some(("8BitDo", "8bitdo_24ghz")));
        assert_eq!(classify_vid_pid_name(0x3434, 0xD030, "Keychron Link", ""), Some(("Keychron", "keychron_24ghz")));
        assert_eq!(classify_vid_pid_name(0x3710, 0x5402, "USB Composite Device", ""), Some(("Pulsar", "pulsar_24ghz")));
        assert_eq!(classify_vid_pid_name(0x373E, 0x001F, "USB Composite Device", ""), Some(("Lamzu", "lamzu_24ghz")));
        assert_eq!(classify_vid_pid_name(0x24AE, 0x2015, "USB Composite Device", ""), Some(("Rapoo", "rapoo_24ghz")));
        assert_eq!(classify_vid_pid_name(0x0B0E, 0x24C8, "Jabra Link 380", ""), Some(("Jabra", "jabra_link_24ghz")));
        assert_eq!(classify_vid_pid_name(0x1395, 0x0300, "EPOS Dongle", ""), Some(("EPOS / Sennheiser", "epos_24ghz")));
        // OEM 2.4 GHz chipsets (M08 / Yichip, Compx/VXE/Attack Shark, Telink, Nordic)
        assert_eq!(
            classify_vid_pid_name(0x3151, 0x3020, "Wireless Device", "(Standard USB Host Controller)"),
            Some(("Yichip / 2.4 GHz", "yichip_24ghz"))
        );
        assert_eq!(
            classify_vid_pid_name(0x3554, 0xF5F7, "USB Composite Device", ""),
            Some(("Compx / 2.4 GHz", "compx_24ghz"))
        );
        assert_eq!(
            classify_vid_pid_name(0x248A, 0x8367, "USB Composite Device", ""),
            Some(("Telink / 2.4 GHz", "telink_24ghz"))
        );
        assert_eq!(
            classify_vid_pid_name(0x1915, 0x521F, "USB Composite Device", ""),
            Some(("Nordic / 2.4 GHz", "nordic_24ghz"))
        );
        // Keyword heuristics for unlisted PIDs (wireless mics, 4K/8K dongles, generic 2.4G)
        assert_eq!(
            classify_vid_pid_name(0x19F7, 0x9999, "RODE Wireless PRO Receiver", "RODE"),
            Some(("RODE", "dongle_24ghz"))
        );
        assert_eq!(classify_vid_pid_name(0x36A7, 0x0001, "WLMOUSE 8K Dongle", ""), Some(("WLMOUSE", "dongle_24ghz")));
        assert_eq!(
            classify_vid_pid_name(0x1234, 0x5678, "Wireless Device", ""),
            Some(("2.4 GHz Wireless", "dongle_24ghz"))
        );
        assert_eq!(
            classify_vid_pid_name(0x1234, 0x5678, "Generic 2.4G Wireless Receiver", ""),
            Some(("2.4 GHz Wireless", "dongle_24ghz"))
        );
        // Wired peripherals, Wi-Fi NICs, and Bluetooth adapters must not trigger
        assert_eq!(classify_vid_pid_name(0x046D, 0xC077, "USB Optical Mouse", "Logitech"), None);
        assert_eq!(classify_vid_pid_name(0x258A, 0x0049, "Gaming Keyboard", "SINO WEALTH"), None);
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

    #[test]
    fn wireless_device_watch_registers_and_unregisters() {
        let watch = WirelessDeviceWatch::new(|| {}).expect("CM_Register_Notification should succeed on Windows");
        assert_eq!(watch.handles.len(), 3);
        drop(watch);
    }
}
