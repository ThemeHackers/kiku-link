//! The chip tables and loaders (crate bt-chips) against BTstack's own Realtek
//! firmware table (btstack-sys): bt-chips links no host stack, so what
//! needs the table is tested here.

use std::path::PathBuf;

use bt_chips::driver_files::{self, file_name};
use bt_chips::realtek_common::table as common;
use bt_host::chips::{self, *};
use bt_host::{broadcom, driver_package, firmware_pick, realtek_btnic};

/// Against BTstack's own table: every PID of a family in the chip table gets
/// the family's name and firmware files
#[test]
fn realtek_pid_resolution_btstack_table() {
    let table = bt_host::realtek_usb_firmware();
    assert!(table.iter().any(|&(v, p, fw)| (v, p, fw) == (0x0BDA, 0x4853, "rtl8852bu_fw")), "{table:?}");
    // Every chip table PID is one BTstack loads the same firmware for
    for c in REALTEK_CHIPS.iter().filter(|c| c.pid != CUSTOM_CHIP_PID) {
        assert!(table.iter().any(|&(_, p, fw)| p == c.pid && fw == c.fw_name), "{} 0x{:04X}", c.chip_name, c.pid);
    }
    // A family PID BTstack knows, with the same firmware: what it is given
    let in_btstack = |c: &RealtekChip| table.iter().any(|&(_, p, fw)| p == c.pid && fw == c.fw_name);
    for &(vid, pid, fw) in table {
        // A PID listed twice (0xC125): BTstack takes the first entry
        if table.iter().find(|&&(_, p, _)| p == pid).is_some_and(|&(_, _, f)| f != fw) {
            continue;
        }
        let resolved = resolve_realtek_pid(vid, pid, table).unwrap();
        match REALTEK_CHIPS.iter().find(|c| c.fw_name == fw).filter(|c| in_btstack(c)) {
            Some(c) => assert_eq!(resolved, c.pid, "0x{pid:04X} ({fw})"),
            None => assert_eq!(resolved, pid, "0x{pid:04X} ({fw})"),
        }
        assert!(table.iter().any(|&(_, p, f)| p == resolved && f == fw), "0x{pid:04X} -> 0x{resolved:04X}");
    }
    let rtl8852be = resolve_realtek_pid(0x0BDA, 0x4853, table).unwrap();
    assert_eq!(realtek_chip_name(rtl8852be), Some("RTL8852BU"));
    assert_eq!(
        firmware_files(rtl8852be, ""),
        Some(("rtl8852bu_fw.bin".to_string(), "rtl8852bu_config.bin".to_string()))
    );
}

/// The OEM table's entries from Realtek's Windows drivers: each ID once, none
/// that BTstack's table already takes (with Realtek's VID) or another
/// vendor's loader lists, each resolving to its chip
#[test]
fn oem_table_entries() {
    let table = bt_host::realtek_usb_firmware();
    for (i, m) in OEM_TABLE.iter().enumerate() {
        let id = format!("{:04X}:{:04X}", m.vid, m.pid);
        assert!(OEM_TABLE[i + 1..].iter().all(|o| (o.vid, o.pid) != (m.vid, m.pid)), "{id} twice");
        assert!(!(m.vid == REALTEK_VID && table.iter().any(|&(_, p, _)| p == m.pid)), "{id} is in BTstack's table");
        assert!(!LOADER_CHIPS.iter().any(|&(_, v, p)| (v, p) == (m.vid, m.pid)), "{id} is another loader's");
        assert_eq!(resolve_realtek_pid(m.vid, m.pid, table), Some(m.realtek_pid), "{id}");
        assert_eq!(vendor_for_usb(m.vid, m.pid, Some(m.realtek_pid)), ChipVendor::Realtek);
    }
    // Laptop modules and dongles of the drivers' tables
    let chip_of = |vid, pid| resolve_realtek_pid(vid, pid, table).and_then(realtek_chip_name);
    assert_eq!(chip_of(0x13D3, 0x3571), Some("RTL8852BU"));
    assert_eq!(chip_of(0x0489, 0xE122), Some("RTL8852CU"));
    assert_eq!(chip_of(0x04CA, 0x4005), Some("RTL8822CU"));
    assert_eq!(chip_of(0x0BDA, 0xB85E), Some("RTL8851BU"));
    assert_eq!(chip_of(0x2357, 0x0607), Some("RTL8761BU"));
    assert_eq!(display_name(0x13D3, 0x3529, Some(0xC821), ChipVendor::Realtek), "RTL8821CU (0x13D3:0x3529)");
    // Newer drivers: RTL8761B dongles (0BDA:A760, issue #208) and combo modules
    assert_eq!(chip_of(0x0BDA, 0xA760), Some("RTL8761BU"));
    assert_eq!(chip_of(0x37AD, 0x0601), Some("RTL8761BU"));
    assert_eq!(chip_of(0x7392, 0xC611), Some("RTL8761BU"));
    assert_eq!(chip_of(0x2357, 0x013C), Some("RTL8821CU"));
    assert_eq!(chip_of(0x3625, 0x010B), Some("RTL8851BU"));
}

/// The two host stacks know the same adapters: what BlueCaster's own table
/// has, BTstack's has with the same chip, and each PID of BTstack's is in
/// one of BlueCaster's tables or listed here
#[test]
fn both_stacks_know_the_same_adapters() {
    let btstack = bt_host::realtek_usb_firmware();
    // BTstack names four variants of the RTL8761A's file
    let family = |fw: &str| if fw.starts_with("rtl8761a") { "rtl8761a_fw".to_owned() } else { fw.to_owned() };
    let firmware_of = |table: &[(u16, u16, &str)], pid: u16| {
        table.iter().find(|&&(v, p, _)| (v, p) == (REALTEK_VID, pid)).map(|&(_, _, fw)| family(fw))
    };
    for &(vid, pid, fw) in common::USB_FIRMWARE {
        assert_eq!(firmware_of(btstack, pid).as_deref(), Some(fw), "{vid:04X}:{pid:04X}");
    }
    // An adapter under another maker's VID is the same chip on both
    for m in OEM_TABLE {
        let id = format!("{:04X}:{:04X}", m.vid, m.pid);
        assert_eq!(resolve_realtek_pid(m.vid, m.pid, btstack), Some(m.realtek_pid), "{id}");
        assert_eq!(resolve_realtek_pid(m.vid, m.pid, common::USB_FIRMWARE), Some(m.realtek_pid), "{id}");
        let fw = firmware_of(btstack, m.realtek_pid);
        assert!(fw.is_some() && fw == firmware_of(common::USB_FIRMWARE, m.realtek_pid), "{id}: {fw:?}");
    }
    // BTstack's table has PIDs only, with Realtek's VID put before each:
    // these belong to other makers, and nothing here says to which
    const MAKER_UNKNOWN: &[u16] = &[0x3053, 0x3527, 0x3540];
    let mut unknown: Vec<u16> = Vec::new();
    for &(_, pid, fw) in btstack {
        let own = common::USB_FIRMWARE.iter().any(|c| c.1 == pid);
        let oem = OEM_TABLE.iter().any(|m| m.pid == pid && firmware_of(btstack, m.realtek_pid) == Some(family(fw)));
        // Recognised, and refused before the start: AzureWave's under its VID
        let refused = [REALTEK_VID, 0x13D3].iter().any(|&vid| common::not_served(vid, pid).is_some());
        if !(own || oem || refused) {
            unknown.push(pid);
        }
    }
    unknown.sort_unstable();
    assert_eq!(unknown, MAKER_UNKNOWN, "{unknown:04X?}");
}

/// Older chips under a maker's VID, which only BlueCaster's own stack knew:
/// BTstack loads the same firmware for them
#[test]
fn older_oem_adapters_get_btstacks_download() {
    let table = bt_host::realtek_usb_firmware();
    for (vid, pid, fw) in [
        (0x7392, 0xA611, "rtl8723b_fw"),
        (0x0489, 0xE085, "rtl8723b_fw"),
        (0x0489, 0xE09E, "rtl8723b_fw"),
        (0x0B05, 0x17DC, "rtl8821a_fw"),
        (0x13D3, 0x3581, "rtl8821cu_fw"),
    ] {
        let resolved = resolve_realtek_pid(vid, pid, table);
        let got = table.iter().find(|t| Some(t.1) == resolved).map(|t| t.2);
        assert_eq!(got, Some(fw), "{vid:04X}:{pid:04X}");
        assert_eq!(vendor_for_usb(vid, pid, resolved), ChipVendor::Realtek);
    }
}

/// The Realtek chips nothing of BlueCaster loads: each ID once, in no other
/// table (BTstack's, the OEM table, the driver chips', another vendor's
/// loader), a Realtek adapter by its ID alone, named in the list
#[test]
fn realtek_other_chips() {
    let table = bt_host::realtek_usb_firmware();
    for (i, &(vid, pid, chip)) in REALTEK_OTHER_CHIPS.iter().enumerate() {
        let id = format!("{vid:04X}:{pid:04X}");
        assert!(REALTEK_OTHER_CHIPS[i + 1..].iter().all(|o| (o.0, o.1) != (vid, pid)), "{id} twice");
        assert_eq!(resolve_realtek_pid(vid, pid, table), None, "{id} goes to BTstack's download");
        assert!(realtek_btnic::chip(vid, pid).is_none(), "{id} has a loader");
        assert!(!LOADER_CHIPS.iter().any(|&(_, v, p)| (v, p) == (vid, pid)), "{id} is another loader's");
        assert!(!QUALCOMM_AR30XX.contains(&(vid, pid)), "{id}");
        assert_eq!(vendor_for_usb(vid, pid, None), ChipVendor::Realtek, "{id}");
        assert_eq!(chip_supported(ChipVendor::Realtek, vid, pid), chip.built_in_firmware, "{id}");
    }
    // RTL8761C: firmware in flash, runs as it is (ASUS USB-BT600, Edimax)
    assert_eq!(realtek_other_chip(0x0B05, 0x1D70).map(|c| c.name), Some("RTL8761C"));
    assert_eq!(display_name(0x7392, 0xF611, None, ChipVendor::Realtek), "RTL8761C (0x7392:0xF611)");
    assert_eq!(chip_support_tag(ChipVendor::Realtek, 0x0B05, 0x1BEF), None);
    // RTL8922D: no loader yet
    assert_eq!(display_name(0x0BDA, 0x88F1, None, ChipVendor::Realtek), "RTL8922D (0x0BDA:0x88F1) [unsupported]");
    assert_eq!(chip_support_tag(ChipVendor::Realtek, 0x13D3, 0x3645), Some("unsupported"));
    // Other Realtek IDs are unchanged
    assert!(chip_supported(ChipVendor::Realtek, 0x0BDA, 0x8771));
    assert_eq!(realtek_other_chip(0x0BDA, 0x8771), None);
}

#[test]
fn rom_dongles_are_not_in_btstacks_realtek_table() {
    // None of them is taken as Realtek
    let table = bt_host::realtek_usb_firmware();
    for (vid, pid) in [(0x33FA, 0x0010), (0x33FA, 0x0012), (0x1286, 0x204C), (0x1286, 0x204E)] {
        assert_eq!(resolve_realtek_pid(vid, pid, table), None);
    }
}

#[test]
fn the_rtl8852bd_is_outside_btstacks_table() {
    // No BTstack Realtek init for it: that would look for rtl8852bu_fw
    assert_eq!(resolve_realtek_pid(0x0BDA, 0xB853, bt_host::realtek_usb_firmware()), None);
}

/// The chips of Realtek's driver loader: none in BTstack's Realtek table
/// (it would take them to BTstack's download)
#[test]
fn the_driver_chips_are_outside_btstacks_table() {
    let btstack = bt_host::realtek_usb_firmware();
    for &(vid, pid, _) in realtek_btnic::CHIPS {
        assert_eq!(resolve_realtek_pid(vid, pid, btstack), None, "{vid:04X}:{pid:04X}");
    }
}

/// Every adapter of Broadcom's driver INFs: none in BTstack's Realtek table
#[test]
fn the_broadcom_drivers_adapters_are_outside_btstacks_table() {
    let realtek = bt_host::realtek_usb_firmware();
    for &(vid, pid, _) in broadcom::ADAPTERS {
        assert_eq!(resolve_realtek_pid(vid, pid, realtek), None, "{vid:04X}:{pid:04X}");
    }
}

/// Which firmware each adapter ID would get on this PC, and from which
/// package: read only, file and INF names only. The IDs come from
/// BLUECASTER_FW_IDS ("2357:0604,8087:0033"), the firmware folder from
/// BLUECASTER_FW_DIR (none: an empty folder).
/// `cargo test -p bt-host this_pcs_firmware_choice -- --ignored --nocapture`
#[test]
#[ignore = "reads this PC's driver store"]
fn this_pcs_firmware_choice() {
    let ids = std::env::var("BLUECASTER_FW_IDS").unwrap_or_default();
    let dir = std::env::var_os("BLUECASTER_FW_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("bc-no-firmware-folder"));
    let index = driver_package::this_pc().expect("the driver store");
    let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    for id in ids.split(',').filter(|s| !s.trim().is_empty()) {
        let (v, p) = id.trim().split_once(':').unwrap();
        let (vid, pid) = (u16::from_str_radix(v, 16).unwrap(), u16::from_str_radix(p, 16).unwrap());
        let packages = index.packages(vid, pid);
        let mut vendor = chips::vendor_for_usb(vid, pid, None);
        if vendor == ChipVendor::Unknown
            && let Some(found) = driver_package::identify(&packages)
        {
            vendor = found.vendor;
        }
        println!("{vid:04X}:{pid:04X} {}", vendor.name());
        for p in &packages {
            println!("  package {}", p.summary(6));
        }
        let realtek = chips::resolve_realtek_pid(vid, pid, bt_host::realtek_usb_firmware());
        if let Some((fw, _)) = realtek.and_then(|chip| chips::firmware_files(chip, "")) {
            let stem = fw.strip_suffix(".bin").unwrap_or(&fw).to_owned();
            let own = realtek_btnic::own_driver_firmware(&stem, vid, pid);
            let generic = realtek_btnic::driver_firmware(&stem);
            let by_content = realtek_btnic::own_package_patch_by_content(&packages, &stem);
            let show = |p: &Option<PathBuf>| {
                p.as_ref().map_or("none".to_owned(), |p| {
                    format!(
                        "{} ({} {})",
                        file_name(p),
                        driver_files::package_inf(p).unwrap_or_else(|| "outside the driver store".into()),
                        driver_files::package_version(p).unwrap_or_default()
                    )
                })
            };
            println!(
                "  Realtek {stem}: own package {}, newest driver copy {}, own package by content {}",
                show(&own),
                show(&generic),
                show(&by_content)
            );
            let chosen = own.or(generic).or(by_content);
            println!("  -> BTstack download: {}", show(&chosen));
        }
        match firmware_pick::family(vendor, vid, pid, bt_host::realtek_usb_firmware()) {
            Some(f) => {
                let p = firmware_pick::preflight_in(&f, &dir, Some(&windows), Some(&index), (vid, pid));
                println!("  -> loader firmware: {}", p.summary());
            }
            None if realtek.is_none() => println!("  -> no firmware loader for it"),
            None => {}
        }
    }
}
