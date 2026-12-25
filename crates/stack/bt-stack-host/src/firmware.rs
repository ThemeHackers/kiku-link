//! Firmware for adapters that start without: which chip loader (bt-chips)
//! runs first, and why the last one failed

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bt_api::{FirmwareFailure, InitFailure};
use bt_chips::bringup::{ChipLoader, LoadError, LoaderHook};
use bt_chips::{
    atheros, broadcom, driver_facts, driver_files, firmware_pick, intel, mediatek, mtk_command, mtk_debug_steps,
    qualcomm, realtek_btnic, realtek_common,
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

/// What the stack is started with. Forgets what an earlier start read.
pub fn setup(firmware: Option<Firmware>) -> Option<LoaderSetup> {
    driver_files::reset_loaded();
    *lock(&FAILURE) = None;
    let Firmware { chip, dir, adapter, progress } = firmware?;
    Some(LoaderSetup { make: Box::new(move || Firmware::loader(chip, dir, adapter)), progress })
}

/// The loader failed (told in the log already)
pub fn failed(f: &LoadFailure, adapter: Option<(u16, u16)>) -> InitFailure {
    let loaded = driver_files::loaded_firmware();
    let (failure, mut why) = bt_config::loader_failure(f.vendor, &f.error, f.missing.clone(), &loaded, f.step);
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
    fn what_a_realtek_loader_failure_is_told_as() {
        let failure = |error: LoadError, missing: &[&str], step| {
            let missing = missing.iter().map(|m| (*m).to_owned()).collect();
            let f = LoadFailure { vendor: "Realtek", error, missing, step };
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
    }
}
