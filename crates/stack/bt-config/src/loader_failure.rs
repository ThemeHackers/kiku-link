//! What a chip loader's error means for the adapter's start

use bt_api::{FirmwareFailure, InitFailure};
use bt_chips::bringup::LoadError;
use bt_chips::driver_files::LoadedFirmware;
use bt_chips::firmware_pick;

/// How a loader's error ends the adapter's start, and what the user is told
/// ([`FirmwareFailure`]):
/// - a file not found: Missing, with the files (Intel's go in the firmware
///   folder; the other vendors' come from their Windows driver, where there
///   can be one), or Invalid when the firmware folder had it but it was not
///   usable (`loaded`'s rejections), so the user deletes or replaces it
/// - a file the loader read but refused (another ROM's): Invalid when it was
///   the firmware folder's, else Missing (the driver's is the wrong one)
/// - the chip stopped answering once the loader had begun (`step`):
///   FirmwareFailed with the step (issue #692)
/// - a chip that never answered anything (`answered` false): NoAnswer, as
///   without a loader (issue #1162)
/// - a replug: NeedsReplug; anything else (a chip the loader does not know):
///   Failed
pub fn loader_failure(
    vendor: &str,
    e: &LoadError,
    missing: Vec<String>,
    loaded: &LoadedFirmware,
    step: &str,
    answered: bool,
) -> (InitFailure, Option<FirmwareFailure>) {
    let vendor_s = vendor.to_owned();
    let in_folder = |file: &str| {
        loaded.folder_files.iter().any(|f| f.eq_ignore_ascii_case(file))
            || loaded.rejected.iter().any(|r| r.folder && r.file.eq_ignore_ascii_case(file))
    };
    match e {
        LoadError::Replug(_) => (InitFailure::NeedsReplug, None),
        LoadError::MissingFile(file) | LoadError::BadFile { file, .. } if in_folder(file) => {
            (InitFailure::FirmwareMissing, Some(FirmwareFailure::Invalid { vendor: vendor_s, file: file.clone() }))
        }
        LoadError::MissingFile(file) | LoadError::BadFile { file, .. } => {
            let files = if missing.is_empty() { vec![file.clone()] } else { missing };
            (
                InitFailure::FirmwareMissing,
                Some(FirmwareFailure::Missing {
                    vendor: vendor_s,
                    files,
                    folder: vendor == "Intel" || !firmware_pick::has_windows_drivers(),
                    driver_installed: None,
                }),
            )
        }
        LoadError::Timeout(_) if !answered => (InitFailure::NoAnswer, None),
        LoadError::Timeout(_) | LoadError::Command { .. } | LoadError::Rejected(_) | LoadError::Host(_)
            if !step.is_empty() =>
        {
            (InitFailure::FirmwareFailed, Some(FirmwareFailure::Download { vendor: vendor_s, step: step.to_owned() }))
        }
        _ => (InitFailure::Failed, None),
    }
}
