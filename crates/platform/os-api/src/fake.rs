//! A stand-in for the core's tests: a PC with nothing on it. No USB device
//! (unless a test plugs one in), no radio, no Wi-Fi, no setting; it never sleeps and refuses nothing. Its
//! secret files are really written, scrambled so that a test can tell them
//! from plain text. That is no encryption: never use it outside tests.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use driver_info::usb::{UsbDevice, UsbNode};

use crate::OsError;
use crate::adapters::{AdapterCallback, AdapterEvent, AdapterWatch, SystemController};
use crate::power::{PlanUsb, PowerSource, SleepCallback, SleepSetup, SleepWatch};
use crate::process::ProAudio;
use crate::radios::WindowsRadio;
use crate::secrets::{MAGIC, Scope};
use crate::system::{Hive, RegValue, SecurityProduct, WindowsVersion};
use crate::wifi::{AccessPoint, ScanError, WifiSurvey};

/// The PC with nothing on it
#[derive(Debug, Default)]
pub struct FakeOs {
    service_scope: AtomicBool,
    adapter_watches: AdapterWatches,
    adapters: Mutex<FakeAdapters>,
    keystore: Option<FakeKeystore>,
}

/// The adapters of the PC ([`FakeOs::set_adapters`])
#[derive(Debug, Clone, Default)]
pub struct FakeAdapters {
    pub usb: Vec<UsbDevice>,
    pub controllers: Vec<SystemController>,
    /// The answer of [`crate::Adapters::may_open`] for each of `usb`
    pub may_open: Option<bool>,
    /// [`crate::Adapters::usb_serials`]
    pub serials: Vec<(String, String)>,
}

type UnlockAnswer = dyn Fn(&Path) -> io::Result<()> + Send + Sync;

/// A keystore that asks the user ([`FakeOs::with_keystore`])
struct FakeKeystore {
    answer: Box<UnlockAnswer>,
    /// The folders unlocked, and whether the user agreed
    folders: Mutex<HashMap<PathBuf, bool>>,
    unasked: AtomicU32,
}

impl std::fmt::Debug for FakeKeystore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FakeKeystore")
    }
}

impl FakeKeystore {
    /// Whether the file `path` can be read or written now
    fn open_for(&self, path: &Path) -> io::Result<()> {
        let folders = self.folders.lock().unwrap_or_else(|e| e.into_inner());
        match path.parent().and_then(|p| folders.get(p)) {
            Some(true) => Ok(()),
            Some(false) => Err(io::ErrorKind::PermissionDenied.into()),
            None => {
                self.unasked.fetch_add(1, Ordering::SeqCst);
                Err(io::ErrorKind::PermissionDenied.into())
            }
        }
    }
}

/// The callbacks of the [`crate::Adapters::watch_adapters`] that run
#[derive(Clone, Default)]
struct AdapterWatches(Arc<Mutex<Vec<Arc<AdapterCallback>>>>);

impl std::fmt::Debug for AdapterWatches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} adapter watch(es)", self.lock().len())
    }
}

impl AdapterWatches {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Arc<AdapterCallback>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct FakeAdapterWatch {
    watches: AdapterWatches,
    callback: Arc<AdapterCallback>,
}

impl AdapterWatch for FakeAdapterWatch {}

impl Drop for FakeAdapterWatch {
    fn drop(&mut self) {
        self.watches.lock().retain(|c| !Arc::ptr_eq(c, &self.callback));
    }
}

impl FakeOs {
    /// One whose secrets need the user first: `answer` is their answer for a
    /// folder, and may take its time
    pub fn with_keystore(answer: impl Fn(&Path) -> io::Result<()> + Send + Sync + 'static) -> FakeOs {
        let keystore = FakeKeystore { answer: Box::new(answer), folders: Mutex::default(), unasked: AtomicU32::new(0) };
        FakeOs { keystore: Some(keystore), ..FakeOs::default() }
    }

    /// How many secret files were read or written before their folder was
    /// unlocked: each would have shown the user a prompt where it was called
    pub fn secrets_used_unasked(&self) -> u32 {
        self.keystore.as_ref().map_or(0, |k| k.unasked.load(Ordering::SeqCst))
    }

    /// Plugs in these adapters in place of those before
    pub fn set_adapters(&self, adapters: FakeAdapters) {
        *self.adapters.lock().unwrap_or_else(|e| e.into_inner()) = adapters;
    }

    fn plugged(&self) -> FakeAdapters {
        self.adapters.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Tells every running [`crate::Adapters::watch_adapters`] of `event`
    pub fn send_adapter_event(&self, event: &AdapterEvent) {
        let watches = self.adapter_watches.lock().clone();
        for callback in watches {
            callback(event.clone());
        }
    }

    /// How many [`crate::Adapters::watch_adapters`] run
    pub fn adapter_watches(&self) -> usize {
        self.adapter_watches.lock().len()
    }

    /// Starts each blob: one of the other scope, or garbage, does not decrypt
    fn tag(&self) -> &'static [u8] {
        match crate::Secrets::secret_scope(self) {
            Scope::User => b"fake user",
            Scope::Service => b"fake service",
        }
    }
}

fn scrambled(data: &[u8]) -> Vec<u8> {
    data.iter().map(|b| b ^ 0xA5).collect()
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

impl crate::Secrets for FakeOs {
    fn read_secret(&self, path: &Path) -> io::Result<Vec<u8>> {
        let bytes = std::fs::read(path)?;
        self.keystore.as_ref().map_or(Ok(()), |k| k.open_for(path))?;
        let Some(blob) = bytes.strip_prefix(MAGIC.as_slice()) else {
            if !bytes.is_empty() {
                self.write_secret(path, &bytes)?;
            }
            return Ok(bytes);
        };
        self.unprotect(blob).map_err(|_| {
            let _ = std::fs::rename(path, beside(path, ".undecryptable"));
            io::Error::new(io::ErrorKind::NotFound, "secret file not decryptable")
        })
    }

    fn write_secret(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        self.keystore.as_ref().map_or(Ok(()), |k| k.open_for(path))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = beside(path, ".tmp");
        std::fs::write(&tmp, [MAGIC.as_slice(), self.tag(), &scrambled(data)].concat())?;
        std::fs::rename(&tmp, path)
    }

    fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = self.tag().to_vec();
        out.extend(scrambled(data));
        Ok(out)
    }

    fn unprotect(&self, blob: &[u8]) -> io::Result<Vec<u8>> {
        let data = blob.strip_prefix(self.tag()).ok_or(io::ErrorKind::InvalidData)?;
        Ok(scrambled(data))
    }

    fn use_service_scope(&self) {
        self.service_scope.store(true, Ordering::SeqCst);
    }

    fn secret_scope(&self) -> Scope {
        if self.service_scope.load(Ordering::SeqCst) { Scope::Service } else { Scope::User }
    }

    fn may_ask_user(&self) -> bool {
        self.keystore.is_some()
    }

    fn unlock(&self, folder: &Path) -> io::Result<()> {
        let Some(keystore) = &self.keystore else { return Ok(()) };
        let answer = (keystore.answer)(folder);
        keystore.folders.lock().unwrap_or_else(|e| e.into_inner()).insert(folder.to_owned(), answer.is_ok());
        answer
    }
}

impl crate::Adapters for FakeOs {
    fn usb_devices(&self, _probe_winusb: bool) -> Result<Vec<UsbDevice>, OsError> {
        Ok(self.plugged().usb)
    }

    fn system_controllers(&self) -> Vec<SystemController> {
        self.plugged().controllers
    }

    fn may_open(&self, instance_id: &str) -> Option<bool> {
        let plugged = self.plugged();
        plugged.usb.iter().any(|d| d.instance_id == instance_id).then_some(plugged.may_open).flatten()
    }

    fn usb_serials(&self) -> Vec<(String, String)> {
        self.plugged().serials
    }

    fn read_bd_addr(&self, _device_path: &str, _timeout: Duration) -> Result<[u8; 6], String> {
        Err("open failed (error 2)".into())
    }

    fn usb_nodes(&self) -> Vec<UsbNode> {
        Vec::new()
    }

    fn device_power(&self, _instance_id: &str) -> Vec<(&'static str, u32)> {
        Vec::new()
    }

    fn watch_adapters(&self, callback: AdapterCallback) -> Result<Option<Box<dyn AdapterWatch>>, OsError> {
        let callback = Arc::new(callback);
        self.adapter_watches.lock().push(callback.clone());
        Ok(Some(Box::new(FakeAdapterWatch { watches: self.adapter_watches.clone(), callback })))
    }
}

impl crate::Input for FakeOs {
    fn volume_keys_in_flight(&self) -> bool {
        false
    }

    fn software_sas_policy(&self) -> Option<u32> {
        None
    }

    fn send_sas_as_service(&self) -> io::Result<()> {
        Ok(())
    }
}

impl crate::Names for FakeOs {
    fn computer_name(&self) -> Option<String> {
        Some("TEST-PC".into())
    }

    fn setup_language(&self) -> Option<String> {
        None
    }

    fn preferred_ui_languages(&self) -> Vec<String> {
        vec!["en-US".into()]
    }
}

struct Awake;

impl SleepWatch for Awake {}

impl crate::Power for FakeOs {
    fn watch_sleep(&self, _callback: SleepCallback) -> Result<Box<dyn SleepWatch>, OsError> {
        Ok(Box::new(Awake))
    }

    fn power_source(&self) -> PowerSource {
        PowerSource::default()
    }

    fn plan_usb(&self) -> PlanUsb {
        PlanUsb::default()
    }

    fn sleep_setup(&self) -> SleepSetup {
        SleepSetup::default()
    }

    fn uptime(&self) -> Duration {
        Duration::from_secs(3600)
    }

    fn since_last_wake(&self) -> Option<Duration> {
        None
    }
}

impl crate::Process for FakeOs {
    fn steady_moment(&self) -> (Instant, u64) {
        (Instant::now(), 3_600_000_000)
    }

    fn process_cpu_time(&self) -> Option<Duration> {
        None
    }

    fn process_threads(&self) -> Option<u32> {
        None
    }

    fn timer_resolution(&self) -> Option<Duration> {
        None
    }

    fn run_at_full_speed(&self) -> Result<(), OsError> {
        Ok(())
    }

    fn raise_to_pro_audio(&self) -> Result<ProAudio, OsError> {
        Ok(ProAudio { task: 1, how: None, guard: Box::new(()) })
    }

    fn in_service_session(&self) -> bool {
        false
    }

    fn before_fatal_end(&self, _reason: &str) {}
}

impl crate::Radios for FakeOs {
    fn radios(&self) -> Vec<WindowsRadio> {
        Vec::new()
    }

    fn radios_switched_on(&self) -> Option<bool> {
        None
    }
}

impl crate::System for FakeOs {
    fn windows_version(&self) -> WindowsVersion {
        WindowsVersion::default()
    }

    fn native_machine(&self) -> Option<u16> {
        None
    }

    fn reg_key_exists(&self, _hive: Hive, _key: &str) -> bool {
        false
    }

    fn reg_string(&self, _hive: Hive, _key: &str, _name: &str) -> RegValue<()> {
        RegValue::Missing
    }

    fn running_programs(&self) -> Vec<String> {
        Vec::new()
    }

    fn security_products(&self) -> Result<Vec<SecurityProduct>, String> {
        Ok(Vec::new())
    }

    fn controlled_folder_access(&self) -> RegValue<u32> {
        RegValue::Missing
    }

    fn memory_integrity(&self) -> RegValue<u32> {
        RegValue::Missing
    }
}

impl crate::Wifi for FakeOs {
    fn wifi_survey(&self) -> Result<WifiSurvey, OsError> {
        Ok(WifiSurvey::default())
    }

    fn wifi_scan_24ghz(&self, _wait: Duration) -> Result<Vec<AccessPoint>, ScanError> {
        Err(ScanError::NoWifi)
    }
}
