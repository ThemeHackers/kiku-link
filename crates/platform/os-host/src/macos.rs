//! os-api's roles on macOS, as far as std, the tools macOS comes with and
//! mac-sys reach. Each call is one of:
//!
//! - answered (names, USB devices, sleep, the process's cost, ...);
//! - nothing to do or to report, as only Windows has such a thing (the
//!   registry, the services' session): `unix`, shared with other systems;
//! - not there yet, because it needs a system framework and with it unsafe
//!   code: an error, None or an empty list, never a made-up answer.

use std::io;
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use driver_info::usb::{UsbDevice, UsbNode};
use mac_sys::thread_priority::RealTimeGuard;
use os_api::OsError;
use os_api::adapters::{AdapterCallback, AdapterWatch};
use os_api::power::{PlanUsb, PowerSource, SleepCallback, SleepSetup, SleepWatch};
use os_api::process::ProAudio;
use os_api::radios::WindowsRadio;
use os_api::secrets::Scope;
use os_api::system::{Hive, RegValue, SecurityProduct, WindowsVersion};
use os_api::wifi::{AccessPoint, ScanError, WifiSurvey};

use crate::macos_keystore::Keychain;
use crate::macos_power;
use crate::macos_text;
use crate::macos_usb;
use crate::macos_usb_events;
use crate::macos_wifi;
use crate::secret_store::{Keystore, SecretStore, WithoutKeystore};
use crate::unix::{self, MACHINE_ARM64, MACHINE_X64, NOT_IMPLEMENTED, ask, not_yet};

/// macOS, for the core
#[derive(Debug, Clone, Copy, Default)]
pub struct MacOs;

/// Tells the names in the system's settings
const SCUTIL: &str = "/usr/sbin/scutil";

/// How long ago the kernel's time `name` was, by the clock that shows the
/// date (macOS moves these times along when that clock is set)
fn since_kernel_time(name: &str) -> Option<Duration> {
    let at = macos_text::sysctl_time(&ask("/usr/sbin/sysctl", &["-n", name])?)?;
    SystemTime::now().duration_since(UNIX_EPOCH + at).ok()
}

fn mac_error(e: mac_sys::Error) -> OsError {
    OsError { code: e.code.cast_unsigned(), text: e.to_string() }
}

/// E_FAIL, for an error without a code
const FAILED: u32 = 0x8000_4005;

fn usb_error(e: nusb::Error) -> OsError {
    OsError { code: e.os_error().unwrap_or(FAILED), text: e.to_string() }
}

impl os_api::Adapters for MacOs {
    /// No device is opened, so none is probed
    fn usb_devices(&self, _probe_winusb: bool) -> Result<Vec<UsbDevice>, OsError> {
        macos_usb::list().map(macos_usb::devices).map_err(usb_error)
    }

    /// Not there: the adapter itself can only be asked by opening it, which
    /// takes it from macOS' Bluetooth. IOBluetooth, the public framework, tells
    /// the address of the one controller macOS uses, but not which USB device
    /// that is, and macOS asks the user before it answers. So an adapter tells
    /// its address once BlueCaster's Bluetooth has run on it. No listed device
    /// has the path that is asked for here.
    fn read_bd_addr(&self, _device_path: &str, _timeout: Duration) -> Result<[u8; 6], String> {
        Err(not_yet("reading an adapter's address").text)
    }

    fn usb_nodes(&self) -> Vec<UsbNode> {
        macos_usb::list().map(macos_usb::nodes).unwrap_or_default()
    }

    /// macOS keeps no such values for a device
    fn device_power(&self, _instance_id: &str) -> Vec<(&'static str, u32)> {
        Vec::new()
    }

    fn usb_serials(&self) -> Vec<(String, String)> {
        macos_usb::serials().unwrap_or_default()
    }

    fn watch_adapters(&self, callback: AdapterCallback) -> Result<Option<Box<dyn AdapterWatch>>, OsError> {
        macos_usb_events::watch(callback)
            .map(|w| Some(Box::new(w) as Box<dyn AdapterWatch>))
            .map_err(|e| OsError { code: FAILED, text: format!("IOKit's notifications of USB devices: {e}") })
    }
}

impl os_api::Input for MacOs {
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

impl os_api::Names for MacOs {
    fn computer_name(&self) -> Option<String> {
        unix::one_line(&ask(SCUTIL, &["--get", "ComputerName"])?)
    }

    /// Also the name on the local network (Bonjour's, without ".local") and
    /// the host name, which the network may have given
    fn computer_names(&self) -> Vec<String> {
        let local = ask(SCUTIL, &["--get", "LocalHostName"]);
        let host = ask("/usr/sbin/sysctl", &["-n", "kern.hostname"]);
        let network = [local, host].into_iter().flatten().filter_map(|t| unix::one_line(&t));
        self.computer_name().into_iter().chain(network).collect()
    }

    /// No installer asks for one
    fn setup_language(&self) -> Option<String> {
        None
    }

    fn preferred_ui_languages(&self) -> Vec<String> {
        ask("/usr/bin/defaults", &["read", "-g", "AppleLanguages"])
            .map(|t| macos_text::defaults_array(&t))
            .unwrap_or_default()
    }
}

/// Ends when it is dropped
struct Watch(#[expect(dead_code, reason = "held for its Drop")] mac_sys::power::SleepWatch);

impl SleepWatch for Watch {}

impl os_api::Power for MacOs {
    /// The Mac goes to sleep once the callback has returned from a Suspend
    fn watch_sleep(&self, callback: SleepCallback) -> Result<Box<dyn SleepWatch>, OsError> {
        let on_message = move |message| {
            if let Some(event) = macos_power::sleep_event(message) {
                callback(event);
            }
        };
        Ok(Box::new(Watch(mac_sys::power::SleepWatch::new(on_message).map_err(mac_error)?)))
    }

    fn power_source(&self) -> PowerSource {
        let sources = mac_sys::power::power_sources();
        PowerSource {
            ac: sources.as_ref().and_then(|s| macos_power::on_mains(&s.providing)),
            battery: sources.map(|s| s.internal_battery),
            saver: ask("/usr/bin/pmset", &["-g"]).is_some_and(|t| macos_text::low_power_mode(&t)),
        }
    }

    fn plan_usb(&self) -> PlanUsb {
        unix::plan_usb()
    }

    fn sleep_setup(&self) -> SleepSetup {
        unix::sleep_setup()
    }

    /// Zero if macOS does not say when it started
    fn uptime(&self) -> Duration {
        since_kernel_time("kern.boottime").unwrap_or_default()
    }

    fn since_last_wake(&self) -> Option<Duration> {
        since_kernel_time("kern.waketime")
    }
}

impl os_api::Process for MacOs {
    fn steady_moment(&self) -> (Instant, u64) {
        mac_sys::clock::steady_moment()
    }

    fn process_cpu_time(&self) -> Option<Duration> {
        mac_sys::process::cpu_time()
    }

    fn process_threads(&self) -> Option<u32> {
        mac_sys::process::threads()
    }

    fn timer_resolution(&self) -> Option<Duration> {
        unix::timer_resolution()
    }

    /// Opts out of App Nap and timer coalescing. macOS reports no refusal.
    fn run_at_full_speed(&self) -> Result<(), OsError> {
        mac_sys::process::run_at_full_speed();
        Ok(())
    }

    /// Real-time scheduling. Every thread that asks (encoding, the Bluetooth
    /// stack, the USB transfers) handles each block of audio on its way to
    /// the adapter, with a short piece of work, and a late block is heard.
    /// A quality of service class would not do: its threads still wait for
    /// others on a busy Mac.
    fn raise_to_pro_audio(&self) -> Result<ProAudio, OsError> {
        let guard = RealTimeGuard::for_audio().map_err(mac_error)?;
        Ok(ProAudio { task: 0, how: None, guard: Box::new(guard) })
    }

    fn in_service_session(&self) -> bool {
        unix::in_service_session()
    }

    /// macOS writes a crash report of its own when the process aborts. It
    /// does not name `reason`: that takes a call into the crash reporter.
    fn before_fatal_end(&self, _reason: &str) {}
}

impl os_api::Radios for MacOs {
    /// Not there yet: IOBluetooth knows the Mac's own radio
    fn radios(&self) -> Vec<WindowsRadio> {
        Vec::new()
    }

    /// Not known yet, as [`Self::radios`]
    fn radios_switched_on(&self) -> Option<bool> {
        None
    }
}

/// Where the key of the secret files is kept
fn keystore() -> Box<dyn Keystore> {
    Box::new(Keychain::default())
}

/// Every Mac has a Keychain. If it cannot be used, nothing is saved rather
/// than saved in plain text.
const WITHOUT_KEYSTORE: WithoutKeystore = WithoutKeystore::Refuse;

static SECRETS: LazyLock<SecretStore> = LazyLock::new(|| SecretStore::new(keystore(), WITHOUT_KEYSTORE));

impl os_api::Secrets for MacOs {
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

impl os_api::System for MacOs {
    fn windows_version(&self) -> WindowsVersion {
        unix::windows_version()
    }

    fn os_version(&self) -> Option<String> {
        let build = mac_sys::system::build();
        mac_sys::system::product_version().map(|v| macos_text::version(&v, build.as_deref()))
    }

    fn native_machine(&self) -> Option<u16> {
        if cfg!(target_arch = "aarch64") {
            return Some(MACHINE_ARM64);
        }
        // An Intel build under Rosetta: only a Mac with Apple silicon has
        // the value
        let arm = ask("/usr/sbin/sysctl", &["-n", "hw.optional.arm64"]).is_some_and(|t| t.trim() == "1");
        Some(if arm { MACHINE_ARM64 } else { MACHINE_X64 })
    }

    fn reg_key_exists(&self, hive: Hive, key: &str) -> bool {
        unix::reg_key_exists(hive, key)
    }

    fn reg_string(&self, hive: Hive, key: &str, name: &str) -> RegValue<()> {
        unix::reg_string(hive, key, name)
    }

    fn running_programs(&self) -> Vec<String> {
        // -c: the program's name alone, without the folders it lies in
        ask("/bin/ps", &["-A", "-c", "-o", "comm="]).map(|t| macos_text::program_names(&t)).unwrap_or_default()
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

impl os_api::Wifi for MacOs {
    fn wifi_survey(&self) -> Result<WifiSurvey, OsError> {
        let found = mac_sys::wifi::interfaces().map_err(|e| OsError { code: FAILED, text: e.to_string() })?;
        let interface =
            |i: mac_sys::wifi::Interface| macos_wifi::interface(i.name, i.mode, i.channel.map(|c| (c.number, c.band)));
        Ok(WifiSurvey { interfaces: found.into_iter().map(interface).collect() })
    }

    /// Not there yet: CoreWLAN scans, too
    fn wifi_scan_24ghz(&self, _wait: Duration) -> Result<Vec<AccessPoint>, ScanError> {
        Err(ScanError::Failed(NOT_IMPLEMENTED))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use os_api::{Names as _, Os, Power as _, Process as _, System as _};

    #[test]
    fn it_has_every_role() {
        let os: std::sync::Arc<dyn Os> = std::sync::Arc::new(crate::HostOs {});
        assert_eq!(os.secret_scope(), Scope::User);
    }

    #[test]
    fn a_threads_priority_is_given_back_on_its_thread() {
        std::thread::spawn(|| {
            let raised = MacOs.raise_to_pro_audio().unwrap();
            assert!(raised.guard.is::<RealTimeGuard>());
        })
        .join()
        .unwrap();
    }

    /// The number is a reading of the clock behind `Instant`, whose `Debug`
    /// text shows it. The two are read one after the other, so they differ a
    /// little.
    #[test]
    fn the_moment_is_read_from_the_steady_clock() {
        let (at, us) = MacOs.steady_moment();
        let shown = unix::instant_us(&format!("{at:?}")).unwrap();
        assert!(shown.abs_diff(us) < 1_000, "{shown} us, {us} us");
    }

    /// Whatever this Mac has, maybe nothing: only the counts are compared,
    /// as the devices themselves are the owner's
    #[test]
    fn usb_devices_are_listed_without_an_adapter() {
        use os_api::Adapters as _;
        let devices = MacOs.usb_devices(true).unwrap().len();
        println!("{devices} USB devices, {} nodes", MacOs.usb_nodes().len());
    }

    /// Without a plug: the watch starts, and ends when it is dropped, also
    /// one of two
    #[test]
    fn usb_devices_can_be_watched() {
        use os_api::Adapters as _;
        let watch = || MacOs.watch_adapters(Box::new(|_| {})).unwrap().unwrap();
        let (first, second) = (watch(), watch());
        drop(first);
        drop(second);
        drop(watch());
    }

    /// Without a sleep: the watch starts, and ends when it is dropped
    #[test]
    fn sleep_can_be_watched() {
        drop(MacOs.watch_sleep(Box::new(|_| {})).unwrap());
    }

    #[test]
    fn macos_tools_answer() {
        assert!(MacOs.computer_name().is_some());
        // The host name is always there, if only as "localhost"
        assert!(MacOs.computer_names().len() >= 2);
        assert!(MacOs.uptime() > Duration::ZERO);
        assert!(MacOs.os_version().is_some_and(|v| v.starts_with("macOS ") && v.contains(", build ")));
        assert!(MacOs.running_programs().iter().any(|p| p == "launchd"));
        assert!(MacOs.power_source().ac.is_some());
        assert!(MacOs.process_cpu_time().is_some());
        assert!(MacOs.process_threads().is_some_and(|n| n >= 1));
    }
}
