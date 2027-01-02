//! Which of BlueCaster's firmware loaders an adapter needs, by its USB ID as
//! BlueCaster does, and where the files are: the firmware folder, else the
//! maker's driver on this PC (Windows) or the system's firmware (Linux).
//! Nothing is downloaded.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bt_chips::bringup::ChipLoader;
use bt_chips::chips::{self, ChipVendor};
use bt_chips::realtek_common::table;
use bt_chips::{
    atheros, broadcom, driver_files, driver_package, firmware_pick, intel, mediatek, qualcomm, realtek_btnic,
    realtek_common,
};

use crate::bring_up::Need;

/// How long the list of the drivers on this PC may take
const DRIVERS: Duration = Duration::from_secs(10);

/// Before the first adapter: the loaders do not wait for the drivers' list
pub fn prepare() {
    driver_files::reset_loaded();
    if firmware_pick::has_windows_drivers() {
        let _ = driver_package::this_pc_within(DRIVERS);
    }
}

/// `why` the firmware was not loaded, with the files that were there but not
/// usable
pub fn with_skipped_files(why: &str) -> String {
    let skipped: Vec<String> = driver_files::loaded_firmware().rejected.iter().map(|r| r.line()).collect();
    if skipped.is_empty() { why.into() } else { format!("{why}. Skipped: {}", skipped.join(", ")) }
}

pub fn need(folder: &Path, id: (u16, u16)) -> Need {
    let (vid, pid) = id;
    let files = |source| firmware_pick::reader(folder.to_owned(), Some(id), source);
    let vendor = chips::vendor_for_usb(vid, pid, chips::resolve_realtek_pid(vid, pid, table::USB_FIRMWARE));
    let loader: Box<dyn ChipLoader> = match vendor {
        ChipVendor::Realtek => {
            if let Some(chip) = chips::realtek_other_chip(vid, pid) {
                return if chip.built_in_firmware { Need::Nothing } else { Need::NoLoader(chip.name) };
            }
            if let Some(chip) = table::not_served(vid, pid) {
                return Need::NoLoader(chip);
            }
            match realtek_btnic::adapter_chip(vid, pid, table::USB_FIRMWARE) {
                Some((chip, file)) if firmware_pick::realtek_without_driver(chip).is_none() => {
                    Box::new(realtek_btnic::Loader::new(files(realtek_btnic::SOURCE), chip, file))
                }
                _ => Box::new(realtek_common::Loader::new(files(realtek_common::SOURCE), Default::default())),
            }
        }
        ChipVendor::Intel => {
            let driver = move |request: &_| intel::driver::from_windows_driver_for(request, Some(id));
            Box::new(intel::Loader::new(files(intel::SOURCE)).with_driver(Box::new(driver)))
        }
        ChipVendor::Qualcomm if chips::QUALCOMM_AR30XX.contains(&id) => {
            Box::new(atheros::Loader::new(files(atheros::SOURCE)))
        }
        _ if !chips::chip_supported(vendor, vid, pid) => return Need::NoLoader(vendor.name()),
        ChipVendor::Qualcomm => Box::new(qualcomm::Loader::new(files(qualcomm::SOURCE))),
        ChipVendor::MediaTek => Box::new(mediatek::Loader::new(files(mediatek::SOURCE))),
        ChipVendor::Broadcom if broadcom::patch_files(vid, pid).is_some() => {
            Box::new(broadcom::Loader::new(files(broadcom::SOURCE)))
        }
        // They run from ROM, or nothing is known of them
        ChipVendor::Broadcom
        | ChipVendor::Csr
        | ChipVendor::Barrot
        | ChipVendor::Marvell
        | ChipVendor::Actions
        | ChipVendor::Unknown => return Need::Nothing,
    };
    Need::Loader(loader)
}

/// BlueCaster's own firmware folder: `firmware` in its settings folder. None:
/// the system names no folder for settings.
pub fn default_folder() -> Option<PathBuf> {
    settings_folder(|name| std::env::var_os(name).filter(|v| !v.is_empty())).map(|dir| dir.join("firmware"))
}

/// As `bluecaster_core::paths` has it
fn settings_folder(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let folder = |name| variable(name).map(PathBuf::from);
    if let Some(dir) = folder("BLUECASTER_CONFIG_DIR") {
        return Some(dir);
    }
    if cfg!(windows) {
        Some(folder("APPDATA")?.join("BlueCaster"))
    } else if cfg!(target_os = "macos") {
        Some(folder("HOME")?.join("Library").join("Application Support").join("BlueCaster"))
    } else {
        let settings = folder("XDG_CONFIG_HOME").filter(|dir| dir.is_absolute());
        Some(settings.or_else(|| Some(folder("HOME")?.join(".config")))?.join("bluecaster"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_family_gets_its_loader() {
        let nowhere = Path::new("no-such-folder");
        let of = |vid, pid| match need(nowhere, (vid, pid)) {
            Need::Nothing => "nothing".to_owned(),
            Need::Loader(loader) => loader.vendor().to_owned(),
            Need::NoLoader(chip) => format!("no loader for {chip}"),
        };
        // TP-Link UB500 and Realtek's own ID, one with firmware in its
        // flash, two without a loader
        assert_eq!(of(0x2357, 0x0604), "Realtek");
        assert_eq!(of(0x0BDA, 0x8771), "Realtek");
        assert_eq!(of(0x0B05, 0x1D70), "nothing");
        assert_eq!(of(0x0BDA, 0x892D), "no loader for RTL8922D");
        assert_eq!(of(0x0BDA, 0xE822), "no loader for RTL8822E");
        // RTL8852BD
        assert_eq!(of(0x0BDA, 0xB853), "Realtek");
        // AX210, AX200
        assert_eq!(of(0x8087, 0x0032), "Intel");
        assert_eq!(of(0x8087, 0x0029), "Intel");
        assert_eq!(of(0x0E8D, 0x7925), "MediaTek");
        assert_eq!(of(0x0E8D, 0x7630), "no loader for MediaTek");
        // AR3012, another Qualcomm chip
        assert_eq!(of(0x0CF3, 0x3004), "Qualcomm Atheros");
        assert_eq!(of(0x0CF3, 0xFFFF), "no loader for Qualcomm");
        // ASUS USB-BT400, and a Broadcom adapter without a patch
        assert_eq!(of(0x0B05, 0x17CB), "Broadcom");
        assert_eq!(of(0x03F0, 0x231D), "nothing");
        assert_eq!(of(0x0A12, 0x0001), "nothing");
        assert_eq!(of(0x1209, 0x0001), "nothing");
    }

    #[test]
    fn the_folder_is_bluecasters() {
        let of = |set: &[(&str, &str)]| {
            settings_folder(|name| set.iter().find(|(n, _)| *n == name).map(|(_, value)| value.into()))
        };
        let own = ("BLUECASTER_CONFIG_DIR", "own");
        assert_eq!(of(&[own, ("APPDATA", "a"), ("HOME", "h")]), Some("own".into()));
        assert_eq!(of(&[]), None);
        let usual = of(&[("APPDATA", "a"), ("HOME", "h"), ("XDG_CONFIG_HOME", "not/absolute")]).unwrap();
        let expected: &[&str] = if cfg!(windows) {
            &["a", "BlueCaster"]
        } else if cfg!(target_os = "macos") {
            &["h", "Library", "Application Support", "BlueCaster"]
        } else {
            &["h", ".config", "bluecaster"]
        };
        assert_eq!(usual, expected.iter().collect::<PathBuf>());
    }
}
