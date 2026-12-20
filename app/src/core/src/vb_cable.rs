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
use sha2::{Digest, Sha256};

const PACK_URL: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip";
const PACK_NAME: &str = "VBCABLE_Driver_Pack46.zip";
const PACK_SHA256: &str = "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90";
/// The pack is 1.3 MB
const MAX_PACK: u64 = 8 << 20;
const TIMEOUT: Duration = Duration::from_secs(60);
/// 64-bit Windows: x64, and ARM64 through emulation (the pack has the ARM64
/// driver)
use win_sys::vb_cable::{SETUP_EXE as SETUP, hifi_remover, vb_cable_remover};
/// How long the new outputs may take to show up after the setup ends
const APPEAR_WAIT: Duration = Duration::from_secs(10);

fn err(code: &str, key: &str) -> ErrorInfo {
    ErrorInfo { code: code.into(), message: Msg::new(key) }
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn read_cached_pack(path: &Path) -> Option<Vec<u8>> {
    if win_sys::service_files::is_reparse_point(path).ok() == Some(true) {
        return None;
    }
    let f = std::fs::File::open(path).ok()?;
    if f.metadata().ok()?.len() > MAX_PACK {
        return None;
    }
    let mut data = Vec::new();
    f.take(MAX_PACK + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= MAX_PACK && sha256_hex(&data) == PACK_SHA256).then_some(data)
}

fn save_cached_pack(cache: &Path, data: &[u8]) {
    let Some(dir) = cache.parent() else { return };
    if win_sys::service_files::is_reparse_point(dir).ok() == Some(true) {
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    if win_sys::service_files::is_reparse_point(dir).ok() == Some(true)
        || win_sys::service_files::is_reparse_point(cache).ok() == Some(true)
    {
        return;
    }
    let Ok(hex) = win_sys::pipe_peer::random_hex(12) else { return };
    let tmp = dir.join(format!("{PACK_NAME}.{hex}.tmp"));
    let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) else { return };
    if f.write_all(data).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    drop(f);
    if std::fs::rename(&tmp, cache).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The pack: from the download cache when it is the pinned one there (a
/// second try needs no download), else from VB-Audio
fn pack() -> Result<Vec<u8>, ErrorInfo> {
    let cache = kikulink_core::firmware::cache_dir().join(PACK_NAME);
    if let Some(data) = read_cached_pack(&cache) {
        tracing::debug!("VB-CABLE: pack from the cache");
        return Ok(data);
    }
    let failed = || err("vb_cable.download_failed", "error.vb_cable_download_failed");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(TIMEOUT))
        .user_agent(concat!("KikuLink/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let started = Instant::now();
    let mut response = agent.get(PACK_URL).call().map_err(|e| {
        tracing::warn!("VB-CABLE: download failed: {e}");
        failed()
    })?;
    let data = response.body_mut().with_config().limit(MAX_PACK).read_to_vec().map_err(|e| {
        tracing::warn!("VB-CABLE: download failed: {e}");
        failed()
    })?;
    let hash = sha256_hex(&data);
    tracing::info!("VB-CABLE: pack downloaded, {} bytes in {} ms", data.len(), started.elapsed().as_millis());
    if hash != PACK_SHA256 {
        // VB-Audio changed the file: not run; the UI offers VB-Audio's page
        tracing::warn!("VB-CABLE: the pack is not the expected one (SHA-256 {hash})");
        return Err(err("vb_cable.pack_changed", "error.vb_cable_pack_changed"));
    }
    save_cached_pack(&cache, &data);
    Ok(data)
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
    let mut dir = PathBuf::new();
    let mut made = false;
    for _ in 0..16u32 {
        let Ok(hex) = win_sys::pipe_peer::random_hex(16) else { break };
        dir = std::env::temp_dir().join(format!("kikulink-vbcable-{hex}"));
        match std::fs::create_dir(&dir) {
            Ok(()) => {
                made = true;
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                tracing::warn!("VB-CABLE: folder not made: {e}");
                return Err(failed());
            }
        }
    }
    if !made {
        tracing::warn!("VB-CABLE: folder not made after retries");
        return Err(failed());
    }
    struct CleanupDir(Option<PathBuf>);
    impl Drop for CleanupDir {
        fn drop(&mut self) {
            if let Some(d) = self.0.take() {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }
    let mut guard = CleanupDir(Some(dir.clone()));
    let mut setup_hash = None;
    for (name, contents) in &files {
        // The pack is flat: a name with a path in it is not VB-Audio's
        if name.is_empty() || name.contains(['/', '\\', ':']) || name.starts_with('.') {
            tracing::warn!("VB-CABLE: unexpected entry in the pack");
            return Err(failed());
        }
        let target = dir.join(name);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|e| {
            tracing::warn!("VB-CABLE: file not written: {e}");
            failed()
        })?;
        f.write_all(contents).map_err(|e| {
            tracing::warn!("VB-CABLE: file not written: {e}");
            failed()
        })?;
        if name.eq_ignore_ascii_case(SETUP) {
            setup_hash = Some(sha256_hex(contents));
        }
    }
    let setup = dir.join(SETUP);
    let Some(expected_hash) = setup_hash else {
        tracing::warn!("VB-CABLE: no {SETUP} in the pack");
        return Err(failed());
    };
    if !setup.is_file() {
        tracing::warn!("VB-CABLE: no {SETUP} in the pack");
        return Err(failed());
    }
    guard.0 = None;
    Ok((setup, expected_hash))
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
