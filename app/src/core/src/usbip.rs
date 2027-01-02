//! usbip-win2 installed when the user asks for it: the driver that shows
//! Windows the shared adapter and input devices as USB devices. Its own
//! signed setup, fetched from its release on GitHub at that moment and run
//! silently as administrator, with only the parts BlueCaster uses (the
//! drivers and usbip.exe, no GUI or SDK).
//!
//! The setup adds a filter to the USB 3 hubs, which restarts them: every
//! USB device is gone for a few seconds, so nothing may play meanwhile. It
//! asks for a restart of the PC every time (exit code 3010 here); Windows is
//! never restarted from here.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ipc::{ErrorInfo, Msg};
use session_host::elevation::ElevatedError;

use crate::setup_package::{self, Package, Refused};

const VERSION: &str = "0.9.8.1";
const X64: Package = Package {
    name: "usbip-win2",
    url: "https://github.com/vadimgrn/usbip-win2/releases/download/v.0.9.8.1/USBip-0.9.8.1-x64.exe",
    file: "USBip-0.9.8.1-x64.exe",
    sha256: "38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a",
    max_bytes: 64 << 20,
    timeout: Duration::from_secs(240),
};
const ARM64: Package = Package {
    url: "https://github.com/vadimgrn/usbip-win2/releases/download/v.0.9.8.1/USBip-0.9.8.1-arm64.exe",
    file: "USBip-0.9.8.1-arm64.exe",
    sha256: "cab7ff97f79275eeb5c5b8bb2eb3111ff6b6c4eead07d9bec9be5bd1e3a35800",
    ..X64
};
/// IMAGE_FILE_MACHINE_ARM64
const MACHINE_ARM64: u16 = 0xaa64;

/// No window or question, no restart; "restart needed" as an exit code
const ARGS: [&str; 6] =
    ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/SP-", "/NORESTART", "/RESTARTEXITCODE=3010", "/COMPONENTS=main,client"];
const EXIT_RESTART: u32 = 3010;

fn err(code: &str, key: &str) -> ErrorInfo {
    ErrorInfo { code: code.into(), message: Msg::new(key) }
}

fn install_failed() -> ErrorInfo {
    err("usbip.install_failed", "error.usbip_install_failed")
}

/// The setup for this PC's processor
fn package(machine: Option<u16>) -> &'static Package {
    if machine == Some(MACHINE_ARM64) { &ARM64 } else { &X64 }
}

/// Whether usbip-win2 is installed; None where it cannot be (not Windows)
pub fn installed() -> Option<bool> {
    Some(hci_transport::usbip_client_installed())
}

/// Fetches the setup and runs it as administrator. Ok(true): Windows wants
/// a restart to finish.
pub fn install() -> Result<bool, ErrorInfo> {
    let package = package(win_sys::environment::native_machine());
    let data = setup_package::fetch(package).map_err(|e| match e {
        Refused::Download => err("usbip.download_failed", "error.usbip_download_failed"),
        Refused::Changed => err("usbip.package_changed", "error.usbip_package_changed"),
    })?;
    let setup = write_setup(&std::env::temp_dir(), package.file, &data, bluecaster_core::paths::service_mode())
        .map_err(|e| {
            tracing::warn!("usbip-win2: setup not written ({})", e.kind());
            install_failed()
        })?;
    let result = run(&setup);
    if let Some(dir) = setup.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
    let code = result?;
    let found = hci_transport::usbip_client_installed();
    tracing::info!("usbip-win2 {VERSION} setup -> exit {code}, installed {found}");
    outcome(code, found)
}

/// The setup in a new folder of its own
fn write_setup(temp: &Path, name: &str, data: &[u8], service: bool) -> std::io::Result<PathBuf> {
    let dir = setup_package::new_folder(temp, "bluecaster-usbip", service)?;
    let setup = dir.join(name);
    std::fs::write(&setup, data).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&dir);
    })?;
    Ok(setup)
}

/// The setup as administrator, through the session host (in the agent when
/// it does the session's work: a service shows no UAC prompt)
fn run(setup: &Path) -> Result<u32, ErrorInfo> {
    session_host::elevation::run_setup(setup, &ARGS.map(String::from)).map_err(|e| match e {
        ElevatedError::Cancelled => err("usbip.uac_cancelled", "error.usbip_uac_cancelled"),
        e => {
            tracing::error!("usbip-win2 setup: {e}");
            install_failed()
        }
    })
}

/// The setup's exit code, and whether its client is there after it
fn outcome(code: u32, found: bool) -> Result<bool, ErrorInfo> {
    match code {
        0 | EXIT_RESTART if found => Ok(code == EXIT_RESTART),
        _ => Err(install_failed()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setup_of_this_processor() {
        assert_eq!(package(Some(MACHINE_ARM64)).file, "USBip-0.9.8.1-arm64.exe");
        assert_eq!(package(Some(0x8664)).file, "USBip-0.9.8.1-x64.exe");
        assert_eq!(package(None).file, X64.file);
        for p in [&X64, &ARM64] {
            assert!(p.url.ends_with(p.file) && p.url.contains(VERSION), "{}", p.url);
            assert_eq!(p.sha256.len(), 64);
        }
        assert_ne!(X64.sha256, ARM64.sha256);
    }

    #[test]
    fn installed_only_with_its_client_there() {
        assert!(outcome(EXIT_RESTART, true).unwrap());
        assert!(!outcome(0, true).unwrap());
        assert!(outcome(0, false).is_err());
        // The setup's own failures (1: it could not start, 5: cancelled)
        assert!(outcome(1, true).is_err());
        assert!(outcome(5, false).is_err());
    }

    #[test]
    fn the_setup_gets_a_folder_of_its_own() {
        let temp = std::env::temp_dir().join(format!("bc-usbip-{}", std::process::id()));
        std::fs::create_dir_all(&temp).unwrap();
        let a = write_setup(&temp, "s.exe", b"x", false).unwrap();
        let b = write_setup(&temp, "s.exe", b"x", true).unwrap();
        assert_ne!(a.parent(), b.parent());
        assert_eq!(std::fs::read(&b).unwrap(), b"x");
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// Network: GitHub still serves the pinned setup (it is not run)
    #[test]
    #[ignore]
    fn fetches_the_setup() {
        for p in [&X64, &ARM64] {
            assert!(setup_package::fetch(p).unwrap().starts_with(b"MZ"));
        }
    }
}
