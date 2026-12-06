//! Clean, single-action uninstallation triggered from Settings:
//! stops the core (or Windows service), restores WinUSB Bluetooth adapters
//! back to Windows' original drivers, removes service data and per-user
//! settings/pairings/registry/autostart entries, optionally removes VB-Audio
//! virtual cables, and invokes `unins000.exe` silently with `/CLEAN`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::oneshot;
use win_sys::driver::DriverKind;
use win_sys::usb_adapters::{self, UsbClass};

use crate::HostEvent;
use crate::connection::Host;
use crate::logging::paths;

const UNINSTALLER_EXE: &str = "unins000.exe";
const UNINSTALL_CLEAN_ARG: &str = "--uninstall-clean";
const UNINSTALLER_ARGS: &str = "/VERYSILENT /NORESTART /SUPPRESSMSGBOXES /CLEAN";
const CORE_EXIT_TIMEOUT: Duration = Duration::from_secs(15);
const OLD_WEBVIEW_V2_IDENTIFIER: &str = "io.github.seiyafunaokajp.a2dpwb";

/// What clean uninstallation will remove on this PC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct UninstallPlan {
    /// True when `unins000.exe` is beside `kikulink.exe` (installed build).
    pub installed: bool,
    /// True when the KikuLink Windows service is registered.
    pub service_installed: bool,
    /// True when driver assignment records or WinUSB Bluetooth adapters exist.
    pub drivers_to_restore: bool,
    /// True when VB-CABLE and/or Hi-Fi Cable uninstaller is present.
    pub has_cables: bool,
}

impl UninstallPlan {
    /// True if at least one step needs administrator rights (one UAC prompt).
    pub fn needs_elevation(self, remove_cables: bool) -> bool {
        self.service_installed || self.drivers_to_restore || (remove_cables && self.has_cables)
    }
}

/// How [`Host::clean_uninstall`] finished (on success the UI exits cleanly).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum UninstallOutcome {
    Done {
        portable: bool,
    },
    /// User declined the UAC prompt: nothing destructive was run.
    Declined,
    Failed {
        code: u32,
    },
    NotStarted {
        detail: String,
    },
}

fn uninstaller_in_folder(folder: &str) -> Option<PathBuf> {
    let ui = ipc::service_state::ui_in_install_folder(folder)?;
    let unins = ui.with_file_name(UNINSTALLER_EXE);
    let plain = win_sys::service_files::is_reparse_point(&unins).is_ok_and(|reparse| !reparse);
    (plain && unins.is_file()).then_some(unins)
}

fn registered_uninstaller_with(read_value: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    ipc::service_state::INSTALL_LOCATION_VALUES
        .iter()
        .filter_map(|v| read_value(v))
        .find_map(|folder| uninstaller_in_folder(&folder))
}

fn uninstaller_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        let beside = exe.with_file_name(UNINSTALLER_EXE);
        if win_sys::service_files::is_reparse_point(&beside).is_ok_and(|r| !r) && beside.is_file() {
            return Some(beside);
        }
    }
    registered_uninstaller_with(|v| win_sys::service_files::hkcu_string(ipc::service_state::UNINSTALL_KEY, v))
}

fn dir_has_json(dir: &Path) -> bool {
    std::fs::read_dir(dir).ok().is_some_and(|entries| {
        entries.flatten().any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
    })
}

fn user_records_dirs(appdata: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !dirs.iter().any(|existing: &PathBuf| win_sys::service_files::same_path(existing, &p)) {
            dirs.push(p);
        }
    };
    if let Some(a) = appdata {
        push_unique(a.join(paths::FOLDER_NAME).join("adapters").join("driver"));
        push_unique(a.join(paths::FOLDER_NAME).join("driver"));
        push_unique(a.join(paths::OLD_FOLDER_NAME).join("driver"));
    }
    if let Some(custom) = paths::user_config_location() {
        push_unique(custom.join("adapters").join("driver"));
    }
    dirs
}

fn winusb_bluetooth_present() -> bool {
    usb_adapters::enumerate(false).is_ok_and(|list| {
        list.iter().any(|d| {
            d.is_winusb_bluetooth()
                || (d.driver_kind == DriverKind::WinUsb && d.usb_class == Some(UsbClass::VENDOR_BLUETOOTH))
        })
    })
}

/// Inspects current system state without requiring elevation.
pub fn current_plan() -> UninstallPlan {
    if !ipc::instance_suffix().is_empty() {
        return UninstallPlan::default();
    }
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let user_records = user_records_dirs(appdata.as_deref());
    let drivers_to_restore = user_records.iter().any(|d| dir_has_json(d)) || winusb_bluetooth_present();
    let service_installed = crate::service::current() != crate::service::Route::NotAdded;
    UninstallPlan {
        installed: uninstaller_path().is_some(),
        service_installed,
        drivers_to_restore,
        has_cables: win_sys::vb_cable::installed_cables().any(),
    }
}

fn elevated_args(plan: UninstallPlan, remove_cables: bool, records_dirs: &[PathBuf]) -> Vec<String> {
    let mut args = vec![UNINSTALL_CLEAN_ARG.to_owned()];
    if plan.service_installed {
        args.push("--remove-service".to_owned());
    }
    if plan.drivers_to_restore || plan.service_installed {
        args.push("--restore-drivers".to_owned());
        for dir in records_dirs.iter().filter(|d| dir_has_json(d)) {
            args.push("--records".to_owned());
            args.push(dir.to_string_lossy().into_owned());
        }
    }
    if remove_cables && plan.has_cables {
        args.push("--remove-cables".to_owned());
    }
    args
}

fn is_our_old_run_command(cmd: &str) -> bool {
    let Some(exe) = win_sys::autostart::program_of(cmd) else { return false };
    let Some(name) = exe.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()) else { return false };
    matches!(name.as_str(), "a2dpwb.exe" | "a2dpwb-core.exe" | "kikulink.exe" | "kikulink-core.exe")
}

fn cleanup_user_registry() {
    use win_sys::autostart::{self, OLD_VALUE_NAME, VALUE_NAME};
    use win_sys::locale::{OLD_REGISTRY_KEY, REGISTRY_KEY};

    let _ = autostart::remove(VALUE_NAME);
    let _ = autostart::remove_startup_approved(VALUE_NAME);
    if let Ok(Some(old_cmd)) = autostart::get(OLD_VALUE_NAME)
        && is_our_old_run_command(&old_cmd)
    {
        let _ = autostart::remove(OLD_VALUE_NAME);
        let _ = autostart::remove_startup_approved(OLD_VALUE_NAME);
    }
    let _ = autostart::hkcu_delete_tree(REGISTRY_KEY);
    let _ = autostart::hkcu_delete_tree(OLD_REGISTRY_KEY);
}

fn is_plain_dir(path: &Path) -> bool {
    win_sys::service_files::is_reparse_point(path).is_ok_and(|reparse| !reparse)
        && std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// Recursively deletes entries inside `dir` (and `dir` itself if empty),
/// never following symlinks or junctions, and tolerating files still held
/// open by this exiting process (such as `ui.log`, which `unins000.exe /CLEAN`
/// removes once the UI exits).
fn remove_dir_best_effort(dir: &Path) {
    if !is_plain_dir(dir) {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            let is_reparse = win_sys::service_files::is_reparse_point(&path).unwrap_or(true);
            if meta.is_dir() && !is_reparse {
                remove_dir_best_effort(&path);
                let _ = std::fs::remove_dir(&path);
            } else if meta.is_dir() {
                let _ = std::fs::remove_dir(&path);
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

fn remove_user_folders(appdata: Option<&Path>, localappdata: Option<&Path>, temp: Option<&Path>) {
    if let Some(a) = appdata {
        remove_dir_best_effort(&a.join(paths::FOLDER_NAME));
        remove_dir_best_effort(&a.join(paths::OLD_FOLDER_NAME));
    }
    if let Some(l) = localappdata {
        remove_dir_best_effort(&l.join(crate::webview_data::LEGACY_IDENTIFIER));
        remove_dir_best_effort(&l.join(OLD_WEBVIEW_V2_IDENTIFIER));
    }
    if let Some(t) = temp {
        remove_dir_best_effort(&t.join("KikuLink-setup"));
    }
}

async fn stop_user_core(host: &Host) -> Result<(), String> {
    if !host.service() {
        match host.call("uninstall", "app.quit", None).await {
            Ok(_) => {}
            Err(e) if e.code == ipc::access::NOT_IN_SERVICE || e.code.starts_with("ipc.") => {}
            Err(e) => return Err(e.code),
        }
    }
    let start = Instant::now();
    while win_sys::single_instance::is_held(&ipc::core_mutex_name()) {
        if start.elapsed() >= CORE_EXIT_TIMEOUT {
            return Err("kikulink-core.exe did not exit".into());
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    Ok(())
}

async fn run_uninstall(host: &Arc<Host>, remove_cables: bool) -> UninstallOutcome {
    if !ipc::instance_suffix().is_empty() {
        return UninstallOutcome::NotStarted { detail: "not from a test instance".into() };
    }
    let plan = tokio::task::spawn_blocking(current_plan).await.unwrap_or_default();
    let core_exe = match std::env::current_exe() {
        Ok(exe) => exe.with_file_name(ipc::service_state::CORE_EXE),
        Err(e) => return UninstallOutcome::NotStarted { detail: e.to_string() },
    };
    if plan.needs_elevation(remove_cables) && !core_exe.is_file() {
        return UninstallOutcome::NotStarted { detail: "kikulink-core.exe not found".into() };
    }

    host.set_updating(true);
    if let Err(detail) = stop_user_core(host).await {
        host.set_updating(false);
        return UninstallOutcome::NotStarted { detail };
    }

    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let localappdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);

    if plan.needs_elevation(remove_cables) {
        let records = user_records_dirs(appdata.as_deref());
        let args = elevated_args(plan, remove_cables, &records);
        let elevated = tokio::task::spawn_blocking(move || win_sys::elevation::run_elevated(&core_exe, &args)).await;
        match elevated {
            Ok(Ok(0)) => {}
            Ok(Ok(code)) => {
                host.set_updating(false);
                return UninstallOutcome::Failed { code };
            }
            Ok(Err(win_sys::elevation::ElevationError::Cancelled)) => {
                host.set_updating(false);
                return UninstallOutcome::Declined;
            }
            Ok(Err(e)) => {
                host.set_updating(false);
                return UninstallOutcome::NotStarted { detail: e.to_string() };
            }
            Err(e) => {
                host.set_updating(false);
                return UninstallOutcome::NotStarted { detail: e.to_string() };
            }
        }
    }

    let _ = tokio::task::spawn_blocking(move || {
        cleanup_user_registry();
        let temp = std::env::temp_dir();
        remove_user_folders(appdata.as_deref(), localappdata.as_deref(), Some(&temp));
    })
    .await;

    if let Some(unins) = uninstaller_path() {
        if let Err(e) = win_sys::shell::run(&unins, UNINSTALLER_ARGS) {
            host.set_updating(false);
            return UninstallOutcome::NotStarted { detail: e.to_string() };
        }
        tracing::info!("clean uninstall: uninstaller launched; UI exiting");
        host.emit(HostEvent::Exit);
        UninstallOutcome::Done { portable: false }
    } else {
        tracing::info!("clean uninstall: portable data removed; UI exiting");
        host.emit(HostEvent::Exit);
        UninstallOutcome::Done { portable: true }
    }
}

impl Host {
    /// Inspects installed components (uninstaller, service, WinUSB adapters,
    /// virtual cables) without requiring elevation.
    pub fn uninstall_plan(&self) -> oneshot::Receiver<UninstallPlan> {
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let plan = tokio::task::spawn_blocking(current_plan).await.unwrap_or_default();
            let _ = tx.send(plan);
        });
        rx
    }

    /// Performs a clean uninstall of KikuLink in one flow.
    pub fn clean_uninstall(self: &Arc<Self>, remove_cables: bool) -> oneshot::Receiver<UninstallOutcome> {
        let (tx, rx) = oneshot::channel();
        let host = self.clone();
        self.runtime.spawn(async move {
            let _ = tx.send(run_uninstall(&host, remove_cables).await);
        });
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_elevation_matches_present_components() {
        let bare = UninstallPlan { installed: true, ..Default::default() };
        assert!(!bare.needs_elevation(false));
        assert!(!bare.needs_elevation(true));

        let cables_only = UninstallPlan { installed: true, has_cables: true, ..Default::default() };
        assert!(!cables_only.needs_elevation(false));
        assert!(cables_only.needs_elevation(true));

        let with_service = UninstallPlan { service_installed: true, ..Default::default() };
        assert!(with_service.needs_elevation(false));

        let with_driver = UninstallPlan { drivers_to_restore: true, ..Default::default() };
        assert!(with_driver.needs_elevation(false));
    }

    #[test]
    fn elevated_args_builds_expected_flags() {
        let dir = tempfile::tempdir().unwrap();
        let rec = dir.path().join("driver");
        std::fs::create_dir_all(&rec).unwrap();
        std::fs::write(rec.join("bt.json"), "{}").unwrap();
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();

        let plan =
            UninstallPlan { installed: true, service_installed: true, drivers_to_restore: true, has_cables: true };
        let args = elevated_args(plan, true, &[rec.clone(), empty]);
        assert_eq!(args[0], "--uninstall-clean");
        assert!(args.contains(&"--remove-service".to_owned()));
        assert!(args.contains(&"--restore-drivers".to_owned()));
        assert!(args.contains(&"--remove-cables".to_owned()));
        assert!(args.contains(&rec.to_string_lossy().into_owned()));
        assert!(!args.iter().any(|a| a.contains("empty")));
    }

    #[test]
    fn uninstaller_runs_silently_with_clean_flag() {
        assert_eq!(UNINSTALLER_ARGS, "/VERYSILENT /NORESTART /SUPPRESSMSGBOXES /CLEAN");
    }

    #[test]
    fn registered_uninstaller_resolves_valid_local_install_folder() {
        let dir = tempfile::tempdir().unwrap();
        let unins = dir.path().join(UNINSTALLER_EXE);
        std::fs::write(&unins, b"mz").unwrap();
        let folder = dir.path().to_string_lossy().into_owned();

        assert_eq!(registered_uninstaller_with(|_| Some(folder.clone())), Some(unins));
        assert_eq!(registered_uninstaller_with(|_| Some(r"\\server\share\KikuLink".into())), None);
        assert_eq!(registered_uninstaller_with(|_| Some(r"C:\a\..\b\KikuLink".into())), None);
    }

    #[test]
    fn old_run_check_protects_unrelated_programs() {
        assert!(is_our_old_run_command(r#""C:\Users\u\AppData\Local\KikuLink\kikulink-core.exe" --background"#));
        assert!(is_our_old_run_command(r#""C:\Program Files\A2DPWB\a2dpwb.exe" --minimized"#));
        assert!(!is_our_old_run_command(r#""C:\Tools\other.exe""#));
        assert!(!is_our_old_run_command(""));
    }

    #[test]
    fn remove_user_folders_cleans_data_and_legacy_dirs() {
        let root = tempfile::tempdir().unwrap();
        let appdata = root.path().join("roaming");
        let localappdata = root.path().join("local");
        let temp = root.path().join("temp");
        for d in [
            appdata.join(paths::FOLDER_NAME).join("logs").join("2026-12-06"),
            appdata.join(paths::OLD_FOLDER_NAME),
            localappdata.join(crate::webview_data::LEGACY_IDENTIFIER).join("EBWebView"),
            localappdata.join(OLD_WEBVIEW_V2_IDENTIFIER),
            temp.join("KikuLink-setup"),
        ] {
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("data.bin"), b"123").unwrap();
        }
        remove_user_folders(Some(&appdata), Some(&localappdata), Some(&temp));
        assert!(!appdata.join(paths::FOLDER_NAME).exists());
        assert!(!appdata.join(paths::OLD_FOLDER_NAME).exists());
        assert!(!localappdata.join(crate::webview_data::LEGACY_IDENTIFIER).exists());
        assert!(!localappdata.join(OLD_WEBVIEW_V2_IDENTIFIER).exists());
        assert!(!temp.join("KikuLink-setup").exists());
    }
}
