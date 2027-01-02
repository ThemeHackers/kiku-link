//! os-api's roles on win-sys: only passes calls on

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use driver_info::usb::{UsbDevice, UsbNode};
use os_api::OsError;
use os_api::adapters::{AdapterCallback, AdapterWatch};
use os_api::power::{PlanUsb, PowerSource, SleepCallback, SleepSetup, SleepWatch, WakeKind};
use os_api::process::ProAudio;
use os_api::radios::WindowsRadio;
use os_api::secrets::Scope;
use os_api::system::{Hive, RegValue, SecurityProduct, WindowsVersion};
use os_api::wifi::{AccessPoint, ScanError, WifiSurvey};
use win_sys::mmcss::{MmcssGuard, MmcssTask};

/// Windows, for the core
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsOs;

fn os_error(e: windows_core::Error) -> OsError {
    OsError { code: e.code().0 as u32, text: e.to_string() }
}

/// Unregisters when it is dropped
struct DeviceWatch(#[expect(dead_code, reason = "held for its Drop")] win_sys::device_notify::AdapterNotifier);

impl AdapterWatch for DeviceWatch {}

impl os_api::Adapters for WindowsOs {
    fn usb_devices(&self, probe_winusb: bool) -> Result<Vec<UsbDevice>, OsError> {
        win_sys::usb_adapters::enumerate(probe_winusb).map_err(os_error)
    }

    fn read_bd_addr(&self, device_path: &str, timeout: Duration) -> Result<[u8; 6], String> {
        win_sys::usb_adapters::read_bd_addr(device_path, timeout)
    }

    fn usb_nodes(&self) -> Vec<UsbNode> {
        win_sys::environment::usb_nodes()
    }

    fn device_power(&self, instance_id: &str) -> Vec<(&'static str, u32)> {
        win_sys::environment::device_power(instance_id)
    }

    fn watch_adapters(&self, callback: AdapterCallback) -> Result<Option<Box<dyn AdapterWatch>>, OsError> {
        let notifier = win_sys::device_notify::AdapterNotifier::new(callback).map_err(os_error)?;
        Ok(Some(Box::new(DeviceWatch(notifier))))
    }
}

impl os_api::Input for WindowsOs {
    fn volume_keys_in_flight(&self) -> bool {
        win_sys::volume_indicator::keys_in_flight()
    }

    fn software_sas_policy(&self) -> Option<u32> {
        win_sys::input_desktop::software_sas_policy()
    }

    fn send_sas_as_service(&self) -> io::Result<()> {
        win_sys::input_desktop::send_sas_as_service()
    }
}

impl os_api::Names for WindowsOs {
    fn computer_name(&self) -> Option<String> {
        win_sys::computer::computer_name()
    }

    fn setup_language(&self) -> Option<String> {
        win_sys::locale::setup_language()
    }

    fn preferred_ui_languages(&self) -> Vec<String> {
        win_sys::locale::preferred_ui_languages()
    }
}

/// Unregisters when it is dropped
struct Watch(#[expect(dead_code, reason = "held for its Drop")] win_sys::power::PowerNotifier);

impl SleepWatch for Watch {}

impl os_api::Power for WindowsOs {
    fn watch_sleep(&self, callback: SleepCallback) -> Result<Box<dyn SleepWatch>, OsError> {
        let notifier = win_sys::power::PowerNotifier::new(callback).map_err(os_error)?;
        Ok(Box::new(Watch(notifier)))
    }

    fn power_source(&self) -> PowerSource {
        win_sys::environment::power_source()
    }

    fn plan_usb(&self) -> PlanUsb {
        win_sys::environment::plan_usb()
    }

    fn sleep_setup(&self) -> SleepSetup {
        win_sys::environment::sleep_setup()
    }

    fn uptime(&self) -> Duration {
        win_sys::environment::uptime()
    }

    fn since_last_wake(&self) -> Option<Duration> {
        win_sys::environment::since_last_wake()
    }

    fn last_wake_kind(&self) -> WakeKind {
        win_sys::environment::last_wake_kind()
    }
}

impl os_api::Process for WindowsOs {
    fn steady_moment(&self) -> (Instant, u64) {
        win_sys::perf::steady_moment()
    }

    fn process_cpu_time(&self) -> Option<Duration> {
        win_sys::perf::process_cpu_time()
    }

    fn process_threads(&self) -> Option<u32> {
        win_sys::perf::process_threads()
    }

    fn timer_resolution(&self) -> Option<Duration> {
        win_sys::perf::timer_resolution()
    }

    fn run_at_full_speed(&self) -> Result<(), OsError> {
        win_sys::qos::run_at_full_speed().map_err(os_error)
    }

    fn raise_to_pro_audio(&self) -> Result<ProAudio, OsError> {
        let guard = MmcssGuard::register(MmcssTask::ProAudio).map_err(os_error)?;
        Ok(ProAudio { task: guard.task_index(), how: None, guard: Box::new(guard) })
    }

    fn in_service_session(&self) -> bool {
        win_sys::session_launch::in_service_session()
    }

    fn before_fatal_end(&self, reason: &str) {
        win_sys::crash::before_fatal_end(reason);
    }
}

impl os_api::Radios for WindowsOs {
    fn radios(&self) -> Vec<WindowsRadio> {
        win_sys::bt_radios::radios()
    }

    fn radios_switched_on(&self) -> Option<bool> {
        win_sys::bt_radios::switched_on()
    }
}

impl os_api::Secrets for WindowsOs {
    fn read_secret(&self, path: &Path) -> io::Result<Vec<u8>> {
        win_sys::dpapi::read_secret(path)
    }

    fn write_secret(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        win_sys::dpapi::write_secret(path, data)
    }

    fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        win_sys::dpapi::protect(data)
    }

    fn unprotect(&self, blob: &[u8]) -> io::Result<Vec<u8>> {
        win_sys::dpapi::unprotect(blob)
    }

    fn use_service_scope(&self) {
        win_sys::dpapi::use_service_scope();
    }

    fn secret_scope(&self) -> Scope {
        win_sys::dpapi::scope()
    }
}

impl os_api::System for WindowsOs {
    fn windows_version(&self) -> WindowsVersion {
        win_sys::environment::windows_version()
    }

    fn native_machine(&self) -> Option<u16> {
        win_sys::environment::native_machine()
    }

    fn reg_key_exists(&self, hive: Hive, key: &str) -> bool {
        win_sys::environment::reg_key_exists(hive, key)
    }

    fn reg_string(&self, hive: Hive, key: &str, name: &str) -> RegValue<()> {
        win_sys::environment::reg_string(hive, key, name)
    }

    fn running_programs(&self) -> Vec<String> {
        win_sys::process::processes().unwrap_or_default().into_iter().map(|p| p.exe).collect()
    }

    fn is_reparse_point(&self, path: &Path) -> io::Result<bool> {
        win_sys::service_files::is_reparse_point(path)
    }

    fn security_products(&self) -> Result<Vec<SecurityProduct>, String> {
        win_sys::environment::security_products()
    }

    fn controlled_folder_access(&self) -> RegValue<u32> {
        win_sys::environment::controlled_folder_access()
    }

    fn memory_integrity(&self) -> RegValue<u32> {
        win_sys::environment::memory_integrity()
    }
}

impl os_api::Wifi for WindowsOs {
    fn wifi_survey(&self) -> Result<WifiSurvey, OsError> {
        win_sys::wlan::survey().map_err(os_error)
    }

    fn wifi_scan_24ghz(&self, wait: Duration) -> Result<Vec<AccessPoint>, ScanError> {
        win_sys::wlan::scan_24ghz(wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use os_api::{Os, Process};

    #[test]
    fn it_has_every_role() {
        let os: std::sync::Arc<dyn Os> = std::sync::Arc::new(WindowsOs);
        assert_eq!(os.secret_scope(), Scope::User);
        assert!(os.process_threads().is_some_and(|n| n >= 1));
    }

    /// Only listens: no adapter is opened or changed
    #[test]
    fn this_pc_tells_of_adapters() {
        use os_api::Adapters;
        assert!(WindowsOs.watch_adapters(Box::new(|_| {})).unwrap().is_some());
    }

    /// The core logs the error of a refused call as Windows words it, and
    /// the diagnostics its code
    #[test]
    fn an_error_keeps_its_text_and_code() {
        let e = windows_core::Error::from_hresult(windows_core::HRESULT(0x8007_0005_u32 as i32));
        let o = os_error(e.clone());
        assert_eq!((o.code, o.to_string()), (0x8007_0005, e.to_string()));
    }

    #[test]
    fn a_threads_priority_is_given_back_on_its_thread() {
        std::thread::spawn(|| {
            // A PC without MMCSS refuses it, which is no failure here
            if let Ok(p) = WindowsOs.raise_to_pro_audio() {
                assert!(p.guard.is::<MmcssGuard>());
                drop(p);
            }
        })
        .join()
        .unwrap();
    }
}
