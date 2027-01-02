//! Firmware for adapters that start without: which chip loader (bt-chips)
//! runs first, and why the last one failed

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bt_api::{FirmwareFailure, InitFailure};
use bt_chips::bringup::{ChipLoader, LoadError, LoaderHook};
use bt_chips::chips::company_name;
use bt_chips::{
    atheros, broadcom, broadcom_hcd, driver_facts, driver_files, firmware_pick, intel, mediatek, mtk_command,
    mtk_debug_steps, qualcomm, realtek_btnic, realtek_common,
};
use bt_stack::{LoadFailure, LoaderSetup};

use crate::state::lock;

/// The loader an adapter's chip needs
#[derive(Clone)]
pub enum ChipFirmware {
    Intel,
    MediaTek,
    Qualcomm,
    /// Qualcomm Atheros AR30xx
    Atheros,
    /// A Realtek chip whose firmware is a file of Realtek's Windows driver
    /// (`realtek_btnic::adapter_chip`)
    RealtekDriver {
        chip: &'static str,
        file: &'static str,
    },
    /// Every other Realtek chip: the loader asks the chip which it is
    Realtek(realtek_common::Files),
    /// The patch of Broadcom's Windows driver; `marks` remembers one that
    /// failed
    Broadcom {
        marks: Option<Arc<dyn broadcom::PatchMarks>>,
    },
    /// The user's own patch for a Broadcom adapter
    /// ([`broadcom_hcd::find`])
    BroadcomHcd(PathBuf),
}

/// The firmware an adapter gets before it is set up
pub struct Firmware {
    pub chip: ChipFirmware,
    /// The app's firmware folder
    pub dir: PathBuf,
    /// VID:PID of the adapter: its own driver packages' files come first
    pub adapter: Option<(u16, u16)>,
    /// Told of each step
    pub progress: Option<LoaderHook>,
}

/// The warning for an adapter of a vendor whose chips need a firmware
/// download (MediaTek, Qualcomm, Atheros) and that got none from here: a chip
/// no loader covers
pub(crate) fn missing_loader_warning(company: u16) -> Option<String> {
    if !matches!(company, 0x0046 | 0x001D | 0x0045) {
        return None;
    }
    let name = company_name(company).unwrap_or("unknown");
    Some(format!(
        "no firmware loader ran for this {name} controller; it runs the firmware it has (ROM only, unless the system loaded one)"
    ))
}

static FAILURE: Mutex<Option<FirmwareFailure>> = Mutex::new(None);

/// Why the last loader failed, after [`InitFailure::FirmwareMissing`] or
/// [`InitFailure::FirmwareFailed`]
pub fn firmware_failure() -> Option<FirmwareFailure> {
    lock(&FAILURE).clone()
}

impl Firmware {
    /// The loader, made on the stack's thread
    fn loader(chip: ChipFirmware, dir: PathBuf, adapter: Option<(u16, u16)>) -> Box<dyn ChipLoader> {
        let files = |source| firmware_pick::reader(dir, adapter, source);
        match chip {
            ChipFirmware::Intel => Box::new(
                intel::Loader::new(files(intel::SOURCE))
                    .with_driver(Box::new(move |req| intel::driver::from_windows_driver_for(req, adapter))),
            ),
            ChipFirmware::MediaTek => {
                let command = mtk_command::get().filter(|_| mtk_command::before_reset());
                let loader = Box::new(mediatek::Loader::new(files(mediatek::SOURCE)));
                mtk_debug_steps::DebugSteps::wrap(loader, mtk_command::register(), command)
            }
            ChipFirmware::Qualcomm => Box::new(qualcomm::Loader::new(files(qualcomm::SOURCE))),
            ChipFirmware::Atheros => Box::new(atheros::Loader::new(files(atheros::SOURCE))),
            ChipFirmware::RealtekDriver { chip, file } => {
                Box::new(realtek_btnic::Loader::new(files(realtek_btnic::SOURCE), chip, file))
            }
            ChipFirmware::Realtek(chosen) => {
                Box::new(realtek_common::Loader::new(files(realtek_common::SOURCE), chosen))
            }
            ChipFirmware::BroadcomHcd(file) => Box::new(broadcom_hcd::Loader::new(file)),
            ChipFirmware::Broadcom { marks } => {
                let loader = broadcom::Loader::new(files(broadcom::SOURCE));
                Box::new(match marks {
                    Some(marks) => loader.with_marks(marks, env!("CARGO_PKG_VERSION")),
                    None => loader,
                })
            }
        }
    }
}

/// Forgets what an earlier start read, and why it failed
pub fn forget() {
    driver_files::reset_loaded();
    *lock(&FAILURE) = None;
}

/// What the stack is started with. Forgets what an earlier start read.
pub fn setup(firmware: Option<Firmware>) -> Option<LoaderSetup> {
    forget();
    let Firmware { chip, dir, adapter, progress } = firmware?;
    Some(LoaderSetup::new(Box::new(move || Firmware::loader(chip, dir, adapter)), progress))
}

/// The loader failed (told in the log already)
pub fn failed(f: &LoadFailure, adapter: Option<(u16, u16)>) -> InitFailure {
    let loaded = driver_files::loaded_firmware();
    let (failure, mut why) =
        bt_config::loader_failure(f.vendor, &f.error, f.missing.clone(), &loaded, f.step, f.answered);
    // Whether the vendor's driver is there: "install it" or "its version has
    // no firmware for this adapter"
    if let Some(FirmwareFailure::Missing { folder: false, driver_installed, .. }) = &mut why {
        *driver_installed = adapter.and_then(|(vid, pid)| driver_facts::vendor_driver_installed(vid, pid));
    }
    *lock(&FAILURE) = why;
    // A Realtek chip without a loader
    if f.vendor == "Realtek" && matches!(f.error, LoadError::Unsupported(_)) {
        return InitFailure::NotSupported;
    }
    failure
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makers_whose_chips_need_a_loader_are_warned_about() {
        let warning = missing_loader_warning(0x0046).unwrap();
        assert!(warning.contains("no firmware loader ran for this MediaTek controller"), "{warning}");
        assert!(missing_loader_warning(0x001D).is_some());
        assert!(missing_loader_warning(0x0045).is_some());
        assert_eq!(missing_loader_warning(0x005D), None);
        assert_eq!(missing_loader_warning(0x000A), None);
    }

    #[test]
    fn what_a_realtek_loader_failure_is_told_as() {
        let failure = |error: LoadError, missing: &[&str], step| {
            let missing = missing.iter().map(|m| (*m).to_owned()).collect();
            let f = LoadFailure { vendor: "Realtek", error, missing, step, answered: true };
            (failed(&f, None), firmware_failure())
        };
        let unknown = LoadError::Unsupported("a Realtek chip BlueCaster does not know");
        assert_eq!(failure(unknown, &[], "version"), (InitFailure::NotSupported, None));
        let files = ["rtl8822b_fw.bin", "rtl8822b_config.bin"];
        let (init, why) = failure(LoadError::MissingFile(files[0].into()), &files, "version");
        assert_eq!(init, InitFailure::FirmwareMissing);
        assert!(matches!(why, Some(FirmwareFailure::Missing { files: f, .. }) if f == files));
        let (init, why) = failure(LoadError::Timeout("firmware download"), &[], "download");
        assert_eq!(init, InitFailure::FirmwareFailed);
        assert!(matches!(why, Some(FirmwareFailure::Download { step, .. }) if step == "download"));
        // Not one answer: no firmware failure
        let silent = LoadFailure {
            vendor: "Intel",
            error: LoadError::Timeout("Read Version"),
            missing: vec![],
            step: "Read Version",
            answered: false,
        };
        assert_eq!((failed(&silent, None), firmware_failure()), (InitFailure::NoAnswer, None));
    }
}
