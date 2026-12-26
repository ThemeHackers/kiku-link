//! os-api's roles on Linux, as far as std, the files in /proc and linux-sys
//! reach. Each call is one of:
//!
//! - answered (names, uptime, the process's cost, secrets, ...);
//! - nothing to do or to report, as only Windows has such a thing (the
//!   registry, the services' session): `unix`, shared with other systems;
//! - not there yet: an error, None or an empty list, never a made-up answer.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use driver_info::usb::{UsbDevice, UsbNode};
use linux_sys::thread_priority::{Level, PriorityGuard};
use os_api::OsError;
use os_api::adapters::{AdapterCallback, AdapterWatch, SystemController};
use os_api::power::{PlanUsb, PowerSource, SleepCallback, SleepSetup, SleepWatch};
use os_api::process::ProAudio;
use os_api::radios::WindowsRadio;
use os_api::secrets::Scope;
use os_api::system::{Hive, RegValue, SecurityProduct, WindowsVersion};
use os_api::wifi::{AccessPoint, ScanError, WifiSurvey};

use crate::linux_hci;
use crate::linux_keystore::SecretService;
use crate::linux_text;
use crate::linux_usb;
use crate::linux_usb_events;
use crate::secret_store::{SecretStore, WithoutKeystore};
use crate::unix::{self, MACHINE_ARM64, MACHINE_X64, NOT_IMPLEMENTED, not_yet};

/// Linux, for the core
#[derive(Debug, Clone, Copy, Default)]
pub struct LinuxOs;

/// This process's cost so far. The file is made up in memory as it is read,
/// so this is quick enough while audio plays.
fn own_cost() -> Option<linux_text::Cost> {
    linux_text::cost(&fs::read_to_string("/proc/self/stat").ok()?)
}

impl os_api::Adapters for LinuxOs {
    /// From sysfs. No device is opened, so an adapter is always probed.
    fn usb_devices(&self, _probe_winusb: bool) -> Result<Vec<UsbDevice>, OsError> {
        Ok(linux_usb::devices(Path::new(linux_usb::DEVICES)))
    }

    /// Not there: it would take the adapter from the system's Bluetooth. No
    /// listed device has the path that is asked for here.
    fn read_bd_addr(&self, _device_path: &str, _timeout: Duration) -> Result<[u8; 6], String> {
        Err(not_yet("reading an adapter's address").text)
    }

    fn usb_nodes(&self) -> Vec<UsbNode> {
        linux_usb::nodes(Path::new(linux_usb::DEVICES))
    }

    /// These are values of Windows' registry
    fn device_power(&self, _instance_id: &str) -> Vec<(&'static str, u32)> {
        Vec::new()
    }

    fn system_controllers(&self) -> Vec<SystemController> {
        linux_hci::controllers(Path::new(linux_hci::CONTROLLERS), Path::new(linux_hci::SWITCHES))
    }

    fn may_open(&self, instance_id: &str) -> Option<bool> {
        linux_usb::may_open(Path::new(linux_usb::DEVICES), Path::new(linux_usb::NODES), instance_id)
    }

    fn watch_adapters(&self, callback: AdapterCallback) -> Result<Option<Box<dyn AdapterWatch>>, OsError> {
        linux_usb_events::watch(callback).map(|w| Some(Box::new(w) as Box<dyn AdapterWatch>)).map_err(|e| {
            let code = e.raw_os_error().unwrap_or_default().unsigned_abs();
            OsError { code, text: format!("the kernel's messages on USB devices: {e}") }
        })
    }
}

impl os_api::Input for LinuxOs {
    /// BlueCaster sends no volume key here
    fn volume_keys_in_flight(&self) -> bool {
        false
    }

    fn software_sas_policy(&self) -> Option<u32> {
        unix::software_sas_policy()
    }

    fn send_sas_as_service(&self) -> io::Result<()> {
        unix::send_sas_as_service()
    }
}

impl os_api::Names for LinuxOs {
    fn computer_name(&self) -> Option<String> {
        unix::one_line(&fs::read_to_string("/proc/sys/kernel/hostname").ok()?)
    }

    /// No installer asks for one
    fn setup_language(&self) -> Option<String> {
        None
    }

    fn preferred_ui_languages(&self) -> Vec<String> {
        linux_text::languages(|name| std::env::var(name).ok())
    }
}

impl os_api::Power for LinuxOs {
    /// Not there yet: systemd-logind tells of sleep, over D-Bus
    fn watch_sleep(&self, _callback: SleepCallback) -> Result<Box<dyn SleepWatch>, OsError> {
        Err(not_yet("sleep and resume notifications"))
    }

    /// Not known yet
    fn power_source(&self) -> PowerSource {
        PowerSource::default()
    }

    fn plan_usb(&self) -> PlanUsb {
        unix::plan_usb()
    }

    fn sleep_setup(&self) -> SleepSetup {
        unix::sleep_setup()
    }

    /// Zero if Linux does not say it
    fn uptime(&self) -> Duration {
        fs::read_to_string("/proc/uptime").ok().and_then(|t| linux_text::uptime(&t)).unwrap_or_default()
    }

    /// Not known yet
    fn since_last_wake(&self) -> Option<Duration> {
        None
    }
}

impl os_api::Process for LinuxOs {
    fn steady_moment(&self) -> (Instant, u64) {
        unix::steady_moment()
    }

    fn process_cpu_time(&self) -> Option<Duration> {
        own_cost().map(|c| c.cpu)
    }

    fn process_threads(&self) -> Option<u32> {
        own_cost().map(|c| c.threads)
    }

    fn timer_resolution(&self) -> Option<Duration> {
        unix::timer_resolution()
    }

    /// Nothing to opt out of: Linux does not slow a program down for having
    /// no window
    fn run_at_full_speed(&self) -> Result<(), OsError> {
        Ok(())
    }

    /// A real-time priority, or a nice level where the system grants no more.
    /// The error says what was tried.
    fn raise_to_pro_audio(&self) -> Result<ProAudio, OsError> {
        let guard = PriorityGuard::raise(Level::ProAudio).map_err(|e| OsError { code: 0, text: e.to_string() })?;
        Ok(ProAudio { task: 0, how: Some(guard.granted().to_string()), guard: Box::new(guard) })
    }

    fn in_service_session(&self) -> bool {
        unix::in_service_session()
    }

    /// Whether an abort leaves a crash report is up to the distribution. It
    /// does not name `reason`.
    fn before_fatal_end(&self, _reason: &str) {}
}

impl os_api::Radios for LinuxOs {
    /// Not there yet: BlueZ knows them
    fn radios(&self) -> Vec<WindowsRadio> {
        Vec::new()
    }

    /// Not known yet, as [`Self::radios`]
    fn radios_switched_on(&self) -> Option<bool> {
        None
    }
}

/// Files encrypted with a key in the desktop's keyring. A system without one
/// (a server, WSL) saves them as plain files only the user can read.
static SECRETS: LazyLock<SecretStore> =
    LazyLock::new(|| SecretStore::new(Box::new(SecretService::default()), WithoutKeystore::PlainFiles));

impl os_api::Secrets for LinuxOs {
    fn read_secret(&self, path: &Path) -> io::Result<Vec<u8>> {
        SECRETS.read_secret(path)
    }

    fn write_secret(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        SECRETS.write_secret(path, data)
    }

    fn unprotect(&self, blob: &[u8]) -> io::Result<Vec<u8>> {
        SECRETS.unprotect(blob)
    }

    /// There is no service, so no scope of its own
    fn use_service_scope(&self) {}

    fn secret_scope(&self) -> Scope {
        Scope::User
    }

    fn may_ask_user(&self) -> bool {
        true
    }

    fn unlock(&self, folder: &Path) -> io::Result<()> {
        SECRETS.unlock(folder)
    }
}

impl os_api::System for LinuxOs {
    fn windows_version(&self) -> WindowsVersion {
        unix::windows_version()
    }

    /// What this program was built for: Linux runs no other kind by itself
    fn native_machine(&self) -> Option<u16> {
        if cfg!(target_arch = "aarch64") {
            Some(MACHINE_ARM64)
        } else if cfg!(target_arch = "x86_64") {
            Some(MACHINE_X64)
        } else {
            None
        }
    }

    fn reg_key_exists(&self, hive: Hive, key: &str) -> bool {
        unix::reg_key_exists(hive, key)
    }

    fn reg_string(&self, hive: Hive, key: &str, name: &str) -> RegValue<()> {
        unix::reg_string(hive, key, name)
    }

    /// Not listed: the core only looks for older versions, which ran on
    /// Windows alone
    fn running_programs(&self) -> Vec<String> {
        Vec::new()
    }

    fn security_products(&self) -> Result<Vec<SecurityProduct>, String> {
        unix::security_products()
    }

    fn controlled_folder_access(&self) -> RegValue<u32> {
        unix::controlled_folder_access()
    }

    fn memory_integrity(&self) -> RegValue<u32> {
        unix::memory_integrity()
    }
}

/// Not there yet. An error, as an empty answer would say that the PC has no
/// Wi-Fi.
impl os_api::Wifi for LinuxOs {
    fn wifi_survey(&self) -> Result<WifiSurvey, OsError> {
        Err(not_yet("reading the Wi-Fi channels"))
    }

    fn wifi_scan_24ghz(&self, _wait: Duration) -> Result<Vec<AccessPoint>, ScanError> {
        Err(ScanError::Failed(NOT_IMPLEMENTED))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use os_api::{Names as _, Os, Power as _, Process as _};

    #[test]
    fn it_has_every_role() {
        let os: std::sync::Arc<dyn Os> = std::sync::Arc::new(crate::HostOs {});
        assert_eq!(os.secret_scope(), Scope::User);
    }

    #[test]
    fn linux_answers() {
        assert!(LinuxOs.computer_name().is_some());
        assert!(LinuxOs.uptime() > Duration::ZERO);
        assert!(LinuxOs.process_threads().is_some_and(|n| n >= 1));
        assert!(LinuxOs.process_cpu_time().is_some());
    }

    #[test]
    fn the_unit_of_cpu_times() {
        let out = std::process::Command::new("getconf").arg("CLK_TCK").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), linux_text::TICKS_PER_SECOND.to_string());
    }

    #[test]
    fn the_steady_clock_runs_forward() {
        let (at, us) = LinuxOs.steady_moment();
        std::thread::sleep(Duration::from_millis(5));
        let (later_at, later_us) = LinuxOs.steady_moment();
        // The number and the Instant are the same clock
        let passed = u64::try_from((later_at - at).as_micros()).unwrap();
        assert!(passed >= 5_000);
        assert!((later_us - us).abs_diff(passed) <= 1);
    }
}
