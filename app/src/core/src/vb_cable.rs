//! VB-CABLE installed when the user asks for it: VB-Audio's own driver pack,
//! fetched from VB-Audio's server at that moment (pinned by SHA-256, so a
//! pack VB-Audio replaced is refused rather than run), unpacked unmodified
//! into a folder of its own and its setup run silently as administrator.
//! KikuLink itself ships none of it. The UI names VB-CABLE's origin and
//! that it is VB-Audio's donationware beside the Install button.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ipc::{ErrorInfo, Msg};
use session_host::elevation::ElevatedError;

use crate::setup_package::{self, Package, Refused};

/// VB-Audio's pack (1.3 MB)
const PACK: Package = Package {
    name: "VB-CABLE",
    url: "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip",
    file: "VBCABLE_Driver_Pack46.zip",
    sha256: "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90",
    max_bytes: 8 << 20,
    timeout: Duration::from_secs(60),
};
/// 64-bit Windows: x64, and ARM64 through emulation (the pack has the ARM64
/// driver)
use win_sys::vb_cable::{SETUP_EXE as SETUP, hifi_remover, vb_cable_remover};
/// How long the new outputs may take to show up after the setup ends
const APPEAR_WAIT: Duration = Duration::from_secs(10);

fn err(code: &str, key: &str) -> ErrorInfo {
    ErrorInfo { code: code.into(), message: Msg::new(key) }
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn pack() -> Result<Vec<u8>, ErrorInfo> {
    setup_package::fetch(&PACK).map_err(|e| match e {
        Refused::Download => err("vb_cable.download_failed", "error.vb_cable_download_failed"),
        // The UI offers VB-Audio's page
        Refused::Changed => err("vb_cable.pack_changed", "error.vb_cable_pack_changed"),
    })
}

/// Unpacks the pack, as it is, into a new folder of its own; returns the
/// setup's path and its expected SHA-256 digest so it can be re-checked
/// immediately before elevated execution.
fn unpack(data: &[u8]) -> Result<(PathBuf, String), ErrorInfo> {
    let failed = || err("vb_cable.install_failed", "error.vb_cable_install_failed");
    let files = crate::zip::read_within(data, MAX_PACK).ok_or_else(|| {
        tracing::warn!("VB-CABLE: the pack could not be read");
        failed()
    })?;
    let dir =
        setup_package::new_folder(&std::env::temp_dir(), "kikulink-vbcable", kikulink_core::paths::service_mode())
            .map_err(|e| {
                tracing::warn!("VB-CABLE: folder not made ({})", e.kind());
                failed()
            })?;
    let setup = write_pack(&dir, &files);
    if setup.is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    setup.ok_or_else(failed)
}

/// The pack's files written into `dir`: the setup's path and SHA-256 digest
fn write_pack(dir: &Path, files: &[(String, Vec<u8>)]) -> Option<(PathBuf, String)> {
    let mut setup_hash = None;
    for (name, contents) in files {
        // The pack is flat: a name with a path in it is not VB-Audio's
        if name.is_empty() || name.contains(['/', '\\', ':']) || name.starts_with('.') {
            tracing::warn!("VB-CABLE: unexpected entry in the pack");
            return None;
        }
        let target = dir.join(name);
        let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(&target) {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!("VB-CABLE: file not written ({})", e.kind());
                return None;
            }
        };
        if let Err(e) = f.write_all(contents) {
            tracing::warn!("VB-CABLE: file not written ({})", e.kind());
            return None;
        }
        if name.eq_ignore_ascii_case(SETUP) {
            setup_hash = Some(sha256_hex(contents));
        }
    }
    let setup = dir.join(SETUP);
    let expected_hash = setup_hash?;
    if !setup.is_file() {
        tracing::warn!("VB-CABLE: no {SETUP} in the pack");
        return None;
    }
    Some((setup, expected_hash))
}

fn vb_cable_listed() -> bool {
    session_host::devices::render_devices()
        .is_ok_and(|list| list.iter().any(|d| kikulink_core::profiles::is_vb_cable(&d.name, d.is_virtual)))
}

/// Fetches the pack, runs its setup ("-i -h": install, no window) as
/// administrator and waits for VB-CABLE's output to appear. Ok(false): it
/// did not appear (yet); VB-Audio's setup may want Windows restarted first.
pub fn install() -> Result<bool, ErrorInfo> {
    let (setup, expected_hash) = unpack(&pack()?)?;
    // Re-verify the unpacked setup file is still not a link and matches the
    // pinned archive bytes right before requesting elevation.
    let verified = win_sys::service_files::is_reparse_point(&setup).ok() == Some(false)
        && std::fs::read(&setup).ok().is_some_and(|b| sha256_hex(&b) == expected_hash);
    let result = if verified {
        run(&setup)
    } else {
        tracing::warn!("VB-CABLE: unpacked setup changed before execution");
        Err(err("vb_cable.install_failed", "error.vb_cable_install_failed"))
    };
    if let Some(dir) = setup.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
    let code = result?;
    let started = Instant::now();
    loop {
        if vb_cable_listed() {
            return Ok(true);
        }
        if started.elapsed() >= APPEAR_WAIT {
            // The setup did not end normally either: the installation
            // failed, not an output that waits for a Windows restart. A
            // setup that wants a restart first ends with Windows' code
            // saying so (3010: a reboot is required, 1641: one started)
            if code != 0 && code != 3010 && code != 1641 {
                tracing::warn!("VB-CABLE: setup exit {code}, and no output {APPEAR_WAIT:?} later");
                return Err(err("vb_cable.install_failed", "error.vb_cable_install_failed"));
            }
            tracing::info!("VB-CABLE: not among the outputs {APPEAR_WAIT:?} after its setup");
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The setup as administrator, through the session host (in the agent when
/// it does the session's work: a service shows no UAC prompt); its exit code
fn run(setup: &Path) -> Result<u32, ErrorInfo> {
    let args = ["-i".to_string(), "-h".to_string()];
    let code = session_host::elevation::run_setup(setup, &args).map_err(|e| match e {
        ElevatedError::Cancelled => err("vb_cable.uac_cancelled", "error.vb_cable_uac_cancelled"),
        e => {
            tracing::error!("VB-CABLE setup: {e}");
            err("vb_cable.install_failed", "error.vb_cable_install_failed")
        }
    })?;
    tracing::info!("VB-CABLE setup -> exit {code}");
    Ok(code)
}

fn listed(hifi: bool) -> bool {
    session_host::devices::render_devices().is_ok_and(|list| {
        list.iter().any(|d| {
            if hifi {
                kikulink_core::profiles::is_hifi_cable(&d.name)
            } else {
                kikulink_core::profiles::is_vb_cable(&d.name, d.is_virtual)
            }
        })
    })
}

/// Has VB-Audio's own setup remove VB-CABLE or the Hi-Fi Cable (`hifi`),
/// without a window, then Windows scan for hardware changes: both in the
/// elevated helper (kikulink-driver.exe `remove-cable`), as the scan needs
/// administrator rights too, so the user sees one UAC prompt. Without the
/// scan the removed output stayed in Windows' list until a restart (issue
/// #86). Then waits for the output to go. Ok(false): it is still listed;
/// Windows needs a restart.
pub fn uninstall(config: &Path, hifi: bool) -> Result<bool, ErrorInfo> {
    let name = if hifi { "Hi-Fi Cable" } else { "VB-CABLE" };
    let failed = || err("vb_cable.uninstall_failed", "error.vb_cable_uninstall_failed");
    let setup = if hifi { hifi_remover() } else { vb_cable_remover() };
    let Some(setup) = setup else {
        tracing::warn!("{name}: no setup found to remove it");
        return Err(failed());
    };
    let setup = setup.to_string_lossy().into_owned();
    let mut args = vec!["remove-cable", setup.as_str()];
    if hifi {
        args.push("--hifi");
    }
    let (code, result) = crate::driver::run_with(config, &args, |e| match e {
        ElevatedError::Cancelled => err("vb_cable.uac_cancelled", "error.vb_cable_uninstall_uac_cancelled"),
        e => {
            tracing::error!("{name} removal: {e}");
            failed()
        }
    })?;
    if code != 0 {
        tracing::warn!("{name} removal: helper exit {code}");
        return Err(failed());
    }
    wait_until_gone(name, &result, || listed(hifi), APPEAR_WAIT, Duration::from_millis(500))
}

/// After the helper: Ok(true) once `listed` says the output is gone, Ok(false)
/// if it still is after `wait`
fn wait_until_gone(
    name: &str,
    result: &serde_json::Value,
    mut listed: impl FnMut() -> bool,
    wait: Duration,
    every: Duration,
) -> Result<bool, ErrorInfo> {
    let rescanned = result.get("rescanned").and_then(serde_json::Value::as_bool).unwrap_or(false);
    let started = Instant::now();
    loop {
        if !listed() {
            return Ok(true);
        }
        if started.elapsed() >= wait {
            tracing::info!("{name}: still among the outputs {wait:?} after its removal (rescanned {rescanned})");
            return Ok(false);
        }
        std::thread::sleep(every);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each time another new folder, and what the pack may hold in it
    #[test]
    fn the_pack_is_written_into_a_new_folder() {
        let temp = std::env::temp_dir().join(format!("bc-vbcable-{}", std::process::id()));
        std::fs::create_dir_all(&temp).unwrap();
        let pack = |name: &str| vec![(name.to_string(), b"x".to_vec())];
        let mut made = Vec::new();
        for service in [false, true, true] {
            let dir = setup_package::new_folder(&temp, "kikulink-vbcable", service).unwrap();
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
            assert_eq!(write_pack(&dir, &pack(SETUP)), Some(dir.join(SETUP)));
            assert!(write_pack(&dir, &pack("..\\up.exe")).is_none());
            assert!(!made.contains(&dir));
            made.push(dir);
        }
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// Network: VB-Audio still serves the pinned pack, and it unpacks with
    /// its setup (the setup is not run)
    #[test]
    fn gone_once_no_longer_listed() {
        let result = serde_json::json!({ "ok": true, "rescanned": true });
        let mut calls = 0;
        let gone = wait_until_gone(
            "X",
            &result,
            || {
                calls += 1;
                calls < 3
            },
            Duration::from_secs(5),
            Duration::ZERO,
        );
        assert!(gone.unwrap());
        assert_eq!(calls, 3);
        // Still listed: a restart is needed
        let gone = wait_until_gone("X", &serde_json::Value::Null, || true, Duration::ZERO, Duration::ZERO);
        assert!(!gone.unwrap());
    }

    #[test]
    #[ignore]
    fn fetches_and_unpacks_the_pack() {
        let (setup, sha) = unpack(&pack().unwrap()).unwrap();
        assert_eq!(sha.len(), 64);
        let dir = setup.parent().unwrap().to_path_buf();
        assert!(std::fs::read_dir(&dir).unwrap().count() > 20);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
