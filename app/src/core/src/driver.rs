//! WinUSB assignment and restore through the elevated helper
//! kikulink-driver.exe (the core itself never runs as administrator).
//!
//! The helper writes its JSON result to a file we name (an elevated process
//! started with ShellExecuteEx gives no stdout). The "previous driver"
//! record of an assignment is kept in the settings folder's
//! `adapters\driver\`, per adapter, for the restore (and the uninstaller).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ipc::{ErrorInfo, Msg};
use serde_json::Value;
use session_host::elevation::ElevatedError;
use win_sys::bt_radios::WindowsRadio;

use crate::state::CoreState;

fn err(code: &str, key: &str) -> ErrorInfo {
    ErrorInfo { code: code.into(), message: Msg::new(key) }
}

/// The helper's exit code: done, but the result is not what was asked for
/// (the adapter on another driver, or not readable yet)
const UNVERIFIED: u32 = 5;

/// A helper result that names the driver it replaced although it could not
/// verify the new one: WinUSB is installed (a replug or a restart loads it),
/// so its record must be kept — without it the restore could not give the
/// previous driver back. The adapter not being back yet (its state unreadable,
/// `kind` "none") or a restart still pending is that case; an adapter read
/// back on a present other driver is not (Windows chose it over WinUSB:
/// `assign_error` names why).
fn unverified_with_record(code: u32, result: &Value) -> bool {
    code == UNVERIFIED
        && result.get("previous").is_some_and(Value::is_object)
        && (result.pointer("/state/kind").and_then(Value::as_str) == Some("none")
            || result.pointer("/state/present").and_then(Value::as_bool) == Some(false)
            || result.get("reboot_required").and_then(Value::as_bool) == Some(true))
}

/// File of the assignment record of an adapter
fn record_path(state: &CoreState, instance_id: &str) -> PathBuf {
    kikulink_core::paths::driver_record_file(&state.config_dir(), instance_id)
}

/// Where the helper reports the step it is at (removed after the run)
fn progress_path(state: &CoreState) -> PathBuf {
    kikulink_core::paths::driver_progress_file(&state.config_dir())
}

/// How often the helper's progress file is looked at while it runs
const STAGE_POLL: Duration = Duration::from_millis(150);

/// The step in the helper's progress file; None while it wrote none (yet)
fn read_stage(path: &Path) -> Option<ipc::DriverStage> {
    let text = std::fs::read_to_string(path).ok()?;
    let file = serde_json::from_str::<Value>(&text).ok()?;
    serde_json::from_value(file.get("stage")?.clone()).ok()
}

/// While the helper runs: the step in its progress file, published as the
/// adapter's driver stage (the window's dialog shows it). Stopped on drop.
struct StageWatch {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl StageWatch {
    fn start(state: Arc<CoreState>, path: PathBuf) -> StageWatch {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("driver-stage".into())
            .spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    state.publish_driver_stage(read_stage(&path));
                    std::thread::sleep(STAGE_POLL);
                }
            })
            .ok();
        StageWatch { stop, thread }
    }
}

impl Drop for StageWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) fn run(config: &Path, args: &[&str]) -> Result<(u32, Value), ErrorInfo> {
    run_with(config, args, |e| match e {
        ElevatedError::Cancelled => err("adapter.uac_cancelled", "error.uac_cancelled"),
        _ => {
            tracing::error!("driver helper: {e}");
            err("adapter.driver_failed", "error.driver_failed")
        }
    })
}

/// The runs of the helper under way
static RUNS: AtomicUsize = AtomicUsize::new(0);

/// The helper runs: it may be changing an adapter's driver, which nothing
/// may open meanwhile
pub(crate) fn helper_running() -> bool {
    RUNS.load(Ordering::Acquire) > 0
}

/// One run, until it is dropped
struct Run;

impl Run {
    fn begin() -> Run {
        RUNS.fetch_add(1, Ordering::AcqRel);
        Run
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        RUNS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// `run` with the caller's errors for a failed start (UAC cancelled, ...).
/// The session host runs the helper (in the agent when it does the
/// session's work: a service shows no UAC prompt) and adds its `--out`.
pub(crate) fn run_with(
    config: &Path,
    args: &[&str],
    start_failed: impl FnOnce(ElevatedError) -> ErrorInfo,
) -> Result<(u32, Value), ErrorInfo> {
    let mut all: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    // The elevated run's log next to the core's (the helper appends to it,
    // in a folder that must exist)
    let log = kikulink_core::paths::driver_log_file(config, &kikulink_core::paths::today());
    if let Some(dir) = log.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    all.extend(["--log".to_string(), log.to_string_lossy().into_owned()]);
    if crate::logging::verbose_now().is_some() {
        all.push("--verbose".into());
    }
    let run = {
        let _running = Run::begin();
        session_host::elevation::driver_helper(&all).map_err(start_failed)?
    };
    let (code, json) = (run.code, run.result);
    // windows-keys and restore give link keys back: not for the log
    let shown = json.as_ref().map(without_keys);
    tracing::info!("driver helper {} -> exit {code}: {shown:?}", shown_args(args));
    Ok((code, json.unwrap_or(Value::Null)))
}

/// A helper's command line as the log may show it: the command and the
/// option names, no address, instance ID or path
fn shown_args(args: &[&str]) -> String {
    args.iter()
        .enumerate()
        .filter(|(i, a)| *i == 0 || a.starts_with("--"))
        .map(|(_, a)| *a)
        .collect::<Vec<_>>()
        .join(" ")
}

/// A helper's result as the log may show it: lists of keys by their number
fn without_keys(result: &Value) -> Value {
    let mut shown = result.clone();
    for field in
        ["keys", "le_keys", "replaced_keys", "replaced_le_keys", "keys_written", "keys_same", "le_written", "le_same"]
    {
        if let Some(list) = result.get(field).and_then(Value::as_array) {
            shown[field] = Value::from(list.len());
        }
    }
    // The adapter's instance ID ends in its USB serial number, often its
    // Bluetooth address
    for pointer in ["/instance_id", "/state/instance_id"] {
        if let Some(id) = shown.pointer_mut(pointer).filter(|id| id.is_string()) {
            *id = Value::from("<adapter>");
        }
    }
    shown
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// KikuLink's LE bonds as Windows keeps LE keys (`windows-keys`'
/// format): LTK and IRK least significant octet first, ERand as a number
fn le_keys_for_windows(bonds: &[bt_store::le_bond_file::StoredLeBond]) -> Vec<Value> {
    bonds
        .iter()
        .map(|b| {
            let wire = |key: [u8; 16]| {
                let mut key = key;
                key.reverse();
                hex(&key)
            };
            serde_json::json!({
                "address": bt_api::addr_str(&b.addr),
                "address_type": b.addr_type,
                "ltk": wire(b.ltk),
                "key_length": b.key_size,
                "ediv": b.ediv,
                "erand": format!("{:016x}", u64::from_be_bytes(b.rand)),
                "irk": (b.irk != [0; 16]).then(|| wire(b.irk)),
            })
        })
        .collect()
}

/// Developer > Debug: the restore hands Windows the LE keys too (issue #86)
fn le_keys_to_windows(state: &CoreState) -> bool {
    let s = state.service.settings();
    s.debug_mode && s.dev_debug.le_keys_to_windows
}

/// KikuLink's LE bonds for the adapter with the address `radio`, from
/// that adapter's bond file (a device has other keys for another adapter);
/// None when it cannot be read
fn stored_le_bonds(config: &Path, radio: &str) -> Option<Vec<bt_store::le_bond_file::StoredLeBond>> {
    let shared = kikulink_core::paths::le_bonds_file(config);
    match bt_store::le_bond_file::read_for_adapter(&shared, bt_api::parse_addr(radio).as_ref()) {
        Ok(bonds) => Some(bonds),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Vec::new()),
        Err(e) => {
            tracing::warn!("LE bonds not readable: {}", e.kind());
            None
        }
    }
}

/// For `restore --keys`: the adapter's address and KikuLink's link keys
/// (and its LE keys while developer mode asks for them), written to the
/// pairing folder (never in a bundle); None without any. Plain text: the
/// elevated helper may run as another administrator, whom the current
/// user's DPAPI key does not open; the file is there only while it runs.
fn keys_for_windows(state: &CoreState, instance_id: &str) -> Option<PathBuf> {
    let (_, s) = state.snapshot();
    let radio = s.adapter.adapters.iter().find(|a| a.instance_id == instance_id)?.address.clone()?;
    let config = state.config_dir();
    // That adapter's own keys (bt_store::link_keys)
    let entries = bt_store::link_keys::entries_for_adapter(
        &kikulink_core::paths::link_keys_file(&config),
        bt_api::parse_addr(&radio).as_ref(),
    );
    let keys: Vec<Value> = entries
        .iter()
        .map(|e| serde_json::json!({ "address": bt_api::addr_str(&e.addr), "key": hex(&e.key) }))
        .collect();
    let le = if le_keys_to_windows(state) {
        let bonds = stored_le_bonds(&config, &radio).unwrap_or_default();
        tracing::info!("driver: developer mode hands Windows {} LE bond(s) as well", bonds.len());
        le_keys_for_windows(&bonds)
    } else {
        Vec::new()
    };
    if keys.is_empty() && le.is_empty() {
        return None;
    }
    let path = kikulink_core::paths::keys_for_windows_file(&config);
    let text = serde_json::to_vec(&serde_json::json!({ "radio": radio, "keys": keys, "le_keys": le })).ok()?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match std::fs::write(&path, text) {
        Ok(()) => Some(path),
        Err(e) => {
            tracing::warn!("the keys for Windows could not be written ({}); Windows keeps its own", e.kind());
            None
        }
    }
}

/// Windows' keys that KikuLink's replaced, added to the backup in the
/// pairing folder (per device and kind the one replaced last), encrypted
/// for the Windows user: Windows kept them readable by SYSTEM only. The
/// log gets numbers only; the LE line only when LE keys were asked for.
fn keep_replaced_keys(config: &Path, instance_id: &str, result: &Value, le_asked: bool) {
    if let Some(e) = result.get("keys_error").and_then(Value::as_str) {
        tracing::warn!("driver: keys not written to Windows: {e}");
    }
    let count = |field: &str| result.get(field).and_then(Value::as_array).map(Vec::len).unwrap_or(0);
    let number = |field: &str| result.get(field).and_then(Value::as_u64).unwrap_or(0);
    if result.get("keys_written").is_some() {
        tracing::info!(
            "driver: link keys to Windows: {} written ({} read back as written), {} the same already",
            count("keys_written"),
            number("keys_verified"),
            count("keys_same")
        );
    }
    if le_asked && result.get("le_written").is_some() {
        tracing::info!(
            "driver: LE keys to Windows: {} written ({} read back as written), {} the same already",
            count("le_written"),
            number("le_verified"),
            count("le_same")
        );
    }
    let entries: Vec<(&str, &Value)> = [("link", "replaced_keys"), ("le", "replaced_le_keys")]
        .into_iter()
        .flat_map(|(kind, field)| {
            result.get(field).and_then(Value::as_array).into_iter().flatten().map(move |k| (kind, k))
        })
        .collect();
    if entries.is_empty() {
        return;
    }
    let path = kikulink_core::paths::replaced_windows_keys_file(config);
    let mut backup: Vec<Value> =
        win_sys::dpapi::read_secret(&path).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
    let date = kikulink_core::paths::today();
    let kind_of = |b: &Value| b.get("kind").and_then(Value::as_str).unwrap_or("link").to_string();
    for (kind, k) in entries {
        let address = k.get("address").and_then(Value::as_str).unwrap_or_default();
        backup.retain(|b| !(b.get("address").and_then(Value::as_str) == Some(address) && kind_of(b) == kind));
        let mut entry = k.clone();
        entry["kind"] = Value::String(kind.to_string());
        entry["adapter"] = Value::String(instance_id.to_string());
        entry["date"] = Value::String(date.clone());
        backup.push(entry);
    }
    if let Err(e) = win_sys::dpapi::write_secret(&path, &serde_json::to_vec_pretty(&backup).unwrap_or_default()) {
        tracing::warn!("Windows' replaced keys could not be kept ({})", e.kind());
    }
}

/// What a repair of an adapter left for the user (in this run of the core;
/// a restart of Windows starts anew)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairMemo {
    /// The helper's repair steps ran and the adapter still does not work:
    /// no repair is offered again, the user must replug it
    Failed,
    /// WinUSB is installed, but the helper's steps did not bring it into
    /// effect: the user must replug the adapter (or restart Windows)
    Replug,
    /// Installing WinUSB never finished: Windows must restart
    Reboot,
}

static REPAIR_MEMO: Mutex<BTreeMap<String, RepairMemo>> = Mutex::new(BTreeMap::new());

/// What a repair left for the adapter, if anything
pub fn repair_memo(instance_id: &str) -> Option<RepairMemo> {
    REPAIR_MEMO.lock().unwrap_or_else(|e| e.into_inner()).get(&instance_id.to_ascii_uppercase()).copied()
}

fn set_repair_memo(instance_id: &str, memo: Option<RepairMemo>) {
    let mut map = REPAIR_MEMO.lock().unwrap_or_else(|e| e.into_inner());
    let key = instance_id.to_ascii_uppercase();
    match memo {
        Some(m) => map.insert(key, m),
        None => map.remove(&key),
    };
}

/// The adapter works (or is gone): what a repair left is over
pub fn forget_repair(instance_id: &str) {
    set_repair_memo(instance_id, None);
}

/// Adapters a restore left on WinUSB because of a driver package another
/// tool generated for them (in this run of the core): their health line
/// offers to remove it (adapter_health::Facts::generated_left)
static RESTORE_LEFT: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

pub fn restore_left(instance_id: &str) -> bool {
    RESTORE_LEFT.lock().unwrap_or_else(|e| e.into_inner()).contains(&instance_id.to_ascii_uppercase())
}

pub fn set_restore_left(instance_id: &str, left: bool) {
    let mut set = RESTORE_LEFT.lock().unwrap_or_else(|e| e.into_inner());
    if left {
        set.insert(instance_id.to_ascii_uppercase());
    } else {
        set.remove(&instance_id.to_ascii_uppercase());
    }
}

/// An INF name %SystemRoot%\INF has (a name only, never a path)
fn inf_installed(name: &str) -> bool {
    if name.is_empty() || name.contains(['\\', '/', ':']) {
        return false;
    }
    std::env::var_os("SystemRoot").is_some_and(|w| PathBuf::from(w).join("INF").join(name).is_file())
}

/// The adapter's assignment record as the restore prediction needs it
fn record_facts(config: &Path, instance_id: &str) -> Option<kikulink_core::driver_packages::RecordFacts> {
    let path = kikulink_core::paths::driver_record_file(config, instance_id);
    let text = std::fs::read_to_string(path).ok()?;
    let json: Value = serde_json::from_str(text.trim_start_matches('\u{FEFF}')).ok()?;
    kikulink_core::driver_packages::RecordFacts::from_json(&json, inf_installed)
}

/// AdapterInfo::driver_packages of a listed device: None until the driver
/// packages are read (bt_chips::driver_package::this_pc_if_ready, which
/// never waits)
pub fn driver_packages(config: &Path, d: &win_sys::usb_adapters::UsbDevice) -> Option<ipc::AdapterDriverPackages> {
    let index = bt_chips::driver_package::this_pc_if_ready()?;
    let on_winusb = d.driver_kind.is_kikulink();
    let record = on_winusb.then(|| record_facts(config, &d.instance_id)).flatten();
    // Who runs on the generated packages: one pass over the present
    // devices, and only when there are such packages
    let names: Vec<String> = index.generated(d.vid, d.pid).into_iter().map(|g| g.published).collect();
    let users = win_sys::driver::inf_users_of(&names, &d.instance_id);
    Some(kikulink_core::driver_packages::driver_packages(
        &index,
        d.vid,
        d.pid,
        &d.driver,
        on_winusb,
        record.as_ref(),
        |name| users.iter().find(|(n, _)| n == name).map(|(_, u)| u.clone()).unwrap_or_default(),
    ))
}

/// The generated packages of `vid`:`pid` still installed, read anew after a
/// change to the driver store (waits a moment for the read)
fn generated_left(vid: u16, pid: u16) -> Vec<String> {
    bt_chips::driver_package::recheck_soon();
    let _ = bt_chips::driver_package::this_pc_if_ready();
    bt_chips::driver_package::this_pc_within(std::time::Duration::from_secs(10))
        .map(|index| index.generated(vid, pid).into_iter().map(|g| g.published).collect())
        .unwrap_or_default()
}

/// A failed driver change's message, naming a third-party filter driver on
/// the adapter or its class where the message alone is generic; the log
/// gets the filters either way
fn with_filters(e: ErrorInfo, adapter: Option<&ipc::AdapterInfo>) -> ErrorInfo {
    let Some(p) = adapter.and_then(|a| a.driver_packages.as_ref()) else { return e };
    let third: Vec<&str> =
        p.filters.iter().filter(|f| f.kind == ipc::FilterKind::ThirdParty).map(|f| f.service.as_str()).collect();
    if !third.is_empty() {
        tracing::warn!("driver: third-party filter drivers on the adapter or its class: {}", third.join(", "));
    }
    match kikulink_core::driver_packages::filter_problem(&e.message.key, &p.filters) {
        Some(message) => ErrorInfo { message, ..e },
        None => e,
    }
}

/// The listed adapter with this instance ID
fn listed(state: &CoreState, instance_id: &str) -> Option<ipc::AdapterInfo> {
    state.snapshot().1.adapter.adapters.into_iter().find(|a| a.instance_id == instance_id)
}

/// "--remove-package" for each of the confirmed packages
fn package_args(packages: &[String]) -> Vec<String> {
    packages.iter().flat_map(|p| ["--remove-package".to_string(), p.clone()]).collect()
}

/// "0xE0000248" for a SetupAPI or HRESULT code, "5" for a Win32 error
fn error_number(code: u64) -> String {
    if code > 0xFFFF { format!("0x{code:08X}") } else { code.to_string() }
}

/// SetupAPI's ERROR_DEVICE_INSTALLATION_NOT_ALLOWED, as GetLastError and as
/// an HRESULT: a Group Policy forbids installing drivers for the device
const INSTALL_NOT_ALLOWED: [u64; 2] = [0xE000_0248, 0x800F_0248];

/// The message for a failed assignment (also of a move), from the helper's
/// exit code and result: what went wrong and whether the adapter is back
/// on its driver. Zadig's package is advised only where Windows' own
/// winusb.inf cannot be used (docs/setup.md#zadig).
fn assign_error(code: u32, result: &Value) -> ErrorInfo {
    let error = result.get("error").cloned().unwrap_or(Value::Null);
    let text = |k: &str| error.get(k).and_then(Value::as_str).map(str::to_owned);
    let rolled_back_failed = text("rollback").as_deref() == Some("failed");
    let fail = |key: &str| err("adapter.driver_failed", key);
    match code {
        // Unplugged, or not a USB device any more
        4 => err("adapter.device_gone", "error.adapter_gone"),
        // Installed, but Windows chose another driver over WinUSB: a
        // package matching the adapter's hardware ID (Zadig's) outranks it
        5 => fail("error.driver_assign_unverified"),
        1 if rolled_back_failed => fail("error.driver_rollback_failed"),
        1 => match text("kind").as_deref() {
            Some("winusb_inf_missing") => fail("error.driver_winusb_missing"),
            Some("winusb_model_not_found") => fail("error.driver_no_winusb_model"),
            // The own driver (developer mode): no package beside the helper
            // yet, or the adapter is bound by WinUSB already
            Some("driver_package_missing") => err("adapter.driver_package_missing", "error.driver_package_missing"),
            Some("other_method") => fail("error.driver_other_method"),
            Some("win32") => match error.get("win32").and_then(Value::as_u64) {
                Some(c) if INSTALL_NOT_ALLOWED.contains(&c) => fail("error.driver_policy_blocked"),
                c => ErrorInfo {
                    code: "adapter.driver_failed".into(),
                    message: Msg {
                        key: "error.driver_assign_refused".into(),
                        args: vec![c.map(error_number).unwrap_or_else(|| "?".into())],
                    },
                },
            },
            _ => fail("error.driver_failed"),
        },
        _ => fail("error.driver_failed"),
    }
}

/// Keeps an assignment's result as the adapter's record (for the restore
/// and the uninstaller), and the adapter list after it
fn assigned(state: &Arc<CoreState>, instance_id: &str, result: &Value, unverified: bool) -> Result<Value, ErrorInfo> {
    let path = record_path(state, instance_id);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, serde_json::to_vec_pretty(result).unwrap_or_default()) {
        tracing::warn!("cannot keep the driver record ({})", e.kind());
    }
    let reboot = unverified || result.get("reboot_required").and_then(Value::as_bool) == Some(true);
    let timed_out = result.get("timed_out").and_then(Value::as_bool) == Some(true);
    // The helper already restarted the device, had Windows retry and reset
    // its port: what is left is the user's (a replug, or a restart of
    // Windows when the install never finished)
    set_repair_memo(
        instance_id,
        match (reboot, timed_out) {
            (false, _) => None,
            (true, false) => Some(RepairMemo::Replug),
            (true, true) => Some(RepairMemo::Reboot),
        },
    );
    let mut adapters = state.refresh_adapters();
    state.driver_changed();
    // Even after the helper restarted the device, Windows may load WinUSB
    // only after a replug or a restart (issue #81: until then opening the
    // adapter fails with "failed to initialize WinUSB (error 50)")
    if reboot {
        tracing::warn!(
            "driver: WinUSB takes effect after the adapter is replugged or Windows restarts (install timed out: {timed_out})"
        );
        for a in adapters.iter_mut().filter(|a| a.instance_id == instance_id) {
            a.restart_needed = true;
        }
    }
    Ok(serde_json::to_value(adapters).unwrap_or(Value::Null))
}

/// adapter.repair: what AdapterInfo::health offers for a listed adapter,
/// through the helper (one administrator prompt)
pub fn repair(
    state: &Arc<CoreState>,
    instance_id: &str,
    action: ipc::RepairAction,
    remove_packages: &[String],
) -> Result<Value, ErrorInfo> {
    let Some(adapter) = listed(state, instance_id) else {
        return Err(err("adapter.device_gone", "error.adapter_gone"));
    };
    // Only what the user confirmed and the adapter's list still offers
    let packages = kikulink_core::driver_packages::confirmed(remove_packages, adapter.driver_packages.as_ref());
    if packages.len() != remove_packages.len() {
        tracing::info!(
            "driver: {} of {} driver package(s) to remove are not offered for the adapter (any more)",
            remove_packages.len() - packages.len(),
            remove_packages.len()
        );
    }
    tracing::info!(
        "driver: repair {action:?} of {:04X}:{:04X} ({:?}, problem {:?})",
        adapter.vid,
        adapter.pid,
        adapter.health.as_ref().map(|h| h.issue),
        adapter.problem_code
    );
    // The update may be refused: it takes the adapter from the stack itself
    if action != ipc::RepairAction::UpdateDriver {
        state.service.release_adapter();
    }
    let config = state.config_dir();
    match action {
        ipc::RepairAction::MoveDriver => {
            let function = win_sys::usb_adapters::enumerate(false)
                .ok()
                .and_then(|list| list.into_iter().find(|d| d.instance_id == instance_id))
                .and_then(|d| d.winusb_function().map(|f| (f.instance_id.clone(), f.driver_kind)));
            let Some((function, kind)) = function else {
                // Moved meanwhile (or by hand): the list tells the rest
                state.refresh_adapters();
                return Ok(serde_json::to_value(state.snapshot().1.adapter.adapters).unwrap_or(Value::Null));
            };
            let mut args: Vec<String> =
                vec!["move".into(), instance_id.to_string(), "--function".into(), function.clone()];
            // The device keeps the method its function had: a function on
            // KikuLink's own driver does not move to WinUSB
            if let Some(method) = move_method(kind) {
                args.extend(["--method".into(), method.into()]);
            }
            args.extend(package_args(&packages));
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let (code, result) = run(&config, &args)?;
            if !packages.is_empty() {
                bt_chips::driver_package::recheck_soon();
            }
            tracing::info!(
                "driver: move: exit {code}, function back on Windows' driver {:?}",
                result.get("function_restored").and_then(|v| v.as_bool())
            );
            match result.get("assign").filter(|a| a.is_object()) {
                Some(assign) if code == 0 => assigned(state, instance_id, assign, false),
                _ => {
                    state.refresh_adapters();
                    if let Some((name, reason)) = kikulink_core::driver_packages::refusal_of(&result) {
                        let r = kikulink_core::driver_packages::RestoreResult {
                            refused: Some((name, reason)),
                            ..Default::default()
                        };
                        if let Some(p) = kikulink_core::driver_packages::restore_problem(None, &r) {
                            return Err(ErrorInfo { code: p.code.into(), message: p.message });
                        }
                    }
                    Err(with_filters(assign_error(code, &result), Some(&adapter)))
                }
            }
        }
        ipc::RepairAction::RemovePackages => remove_packages_now(state, &adapter, &packages),
        ipc::RepairAction::UpdateDriver => update(state, &adapter),
        ipc::RepairAction::Enable | ipc::RepairAction::Restart => {
            // The own driver resets the port without administrator rights;
            // where that does not help, the helper's steps run as before
            if resets_port_itself(action, adapter.driver, &state.service.settings()) && port_reset_repairs(instance_id)
            {
                forget_repair(instance_id);
                state.refresh_adapters();
                state.driver_changed();
                return Ok(serde_json::to_value(state.snapshot().1.adapter.adapters).unwrap_or(Value::Null));
            }
            // Its chip hangs while Windows sees nothing wrong: the helper's
            // other steps would find a device that runs
            let silent = adapter.health.as_ref().filter(|h| h.issue == ipc::AdapterIssue::NotResponding);
            let goal = match action {
                ipc::RepairAction::Enable => "enable",
                _ if silent.is_some() => "reset_port",
                _ => "restart",
            };
            let (code, result) = run(&config, &["repair", instance_id, "--action", goal])?;
            tracing::info!(
                "driver: repair: exit {code}, fixed by {:?}",
                result.get("fixed_by").and_then(|v| v.as_str())
            );
            match code {
                0 => {
                    if silent.is_some() {
                        kikulink_core::silent_adapter::was_reset(instance_id);
                    }
                    forget_repair(instance_id);
                    state.refresh_adapters();
                    state.driver_changed();
                    Ok(serde_json::to_value(state.snapshot().1.adapter.adapters).unwrap_or(Value::Null))
                }
                5 if let Some(h) = silent => {
                    kikulink_core::silent_adapter::reset_failed(instance_id);
                    state.refresh_adapters();
                    Err(ErrorInfo { code: "adapter.repair_failed".into(), message: h.message.clone() })
                }
                // Each step ran once: no repair is offered again, the
                // adapter's line says what the user can do
                5 => {
                    set_repair_memo(instance_id, Some(RepairMemo::Failed));
                    let list = state.refresh_adapters();
                    let message = list
                        .iter()
                        .find(|a| a.instance_id == instance_id)
                        .and_then(|a| a.health.as_ref())
                        .map(|h| h.message.clone())
                        .unwrap_or_else(|| Msg::new("error.adapter_replug"));
                    Err(ErrorInfo { code: "adapter.repair_failed".into(), message })
                }
                4 => {
                    state.refresh_adapters();
                    Err(err("adapter.device_gone", "error.adapter_gone"))
                }
                _ => {
                    state.refresh_adapters();
                    Err(err("adapter.driver_failed", "error.driver_failed"))
                }
            }
        }
    }
}

/// Whether a repair starts with a reset of the USB port through
/// KikuLink's own driver: only a restart, of an adapter on that driver,
/// while the driver may be used
fn resets_port_itself(
    action: ipc::RepairAction,
    driver: ipc::DriverKind,
    settings: &kikulink_core::settings::Settings,
) -> bool {
    action == ipc::RepairAction::Restart && driver == ipc::DriverKind::OwnDriver && settings.own_driver()
}

/// Resets the port of an adapter that no stack has open; whether the adapter
/// is back and works. An adapter whose driver does not run cannot be opened,
/// so the driver refuses at once.
fn port_reset_repairs(instance_id: &str) -> bool {
    use kikulink_core::port_cycle::{Outcome, recover};
    // As while the helper runs: arrivals are reported once it is over
    let _running = Run::begin();
    let outcome = recover(instance_id, &|| false);
    let runs = outcome == Outcome::Back && win_sys::driver::driver_state(instance_id).is_ok_and(|s| runs_on_own(&s));
    tracing::info!(
        "driver: repair: USB port reset through KikuLink's own driver: {outcome:?}{}",
        if runs { "" } else { ", the helper's steps follow" }
    );
    runs
}

/// The adapter runs on KikuLink's own driver, with nothing left to do
fn runs_on_own(s: &win_sys::driver::DriverState) -> bool {
    s.present
        && s.kind == win_sys::driver::DriverKind::OwnDriver
        && s.problem_code.is_none()
        && s.status.started
        && !s.status.need_restart
}

/// Whether adapter.repair may update the own driver of an adapter on
/// `driver`: what an assignment by it needs, an adapter that is on it, and
/// a package to update to (`shipped`)
fn update_allowed(
    settings: &kikulink_core::settings::Settings,
    driver: ipc::DriverKind,
    shipped: Option<win_sys::driver::DriverVer>,
) -> Result<win_sys::driver::DriverVer, ErrorInfo> {
    method_allowed(settings, ipc::BindingMethod::Driver)?;
    if driver != ipc::DriverKind::OwnDriver {
        return Err(err("adapter.driver_failed", "error.driver_failed"));
    }
    shipped.ok_or_else(|| err("adapter.driver_package_missing", "error.driver_package_missing"))
}

/// The message for a failed update of the own driver, from the helper's
/// exit code and result. Not [`assign_error`]'s: those advise on WinUSB
/// and Zadig.
fn update_error(code: u32, result: &Value) -> ErrorInfo {
    let text = |k: &str| result.pointer(&format!("/error/{k}")).and_then(Value::as_str);
    let policy =
        result.pointer("/error/win32").and_then(Value::as_u64).is_some_and(|c| INSTALL_NOT_ALLOWED.contains(&c));
    match code {
        4 => err("adapter.device_gone", "error.adapter_gone"),
        5 if result.get("reboot_required").and_then(Value::as_bool) == Some(true) => {
            err("adapter.repair_failed", "error.adapter_replug")
        }
        1 if text("kind") == Some("driver_package_missing") => {
            err("adapter.driver_package_missing", "error.driver_package_missing")
        }
        1 if text("rollback") == Some("failed") => err("adapter.driver_failed", "error.driver_rollback_failed"),
        1 if policy => err("adapter.driver_failed", "error.driver_policy_blocked"),
        _ => err("adapter.driver_failed", "error.driver_failed"),
    }
}

/// adapter.repair's update_driver: the package this KikuLink ships onto
/// an adapter with an older one. The adapter's assignment record stays: it
/// names the driver to restore.
fn update(state: &Arc<CoreState>, adapter: &ipc::AdapterInfo) -> Result<Value, ErrorInfo> {
    let shipped = kikulink_core::driver_packages::shipped_own_driver();
    let shipped = update_allowed(&state.service.settings(), adapter.driver, shipped)?;
    let installed = win_sys::driver::driver_state(&adapter.instance_id)
        .ok()
        .and_then(|s| win_sys::driver::DriverVer::of_device(&s.driver));
    let list = |state: &Arc<CoreState>| serde_json::to_value(state.refresh_adapters()).unwrap_or(Value::Null);
    if !win_sys::driver::is_update(Some(shipped), installed) {
        // Updated meanwhile: the list tells the rest
        return Ok(list(state));
    }
    state.service.release_adapter();
    let (code, result) = run(&state.config_dir(), &["update", &adapter.instance_id])?;
    if code == 0 {
        forget_repair(&adapter.instance_id);
        let adapters = list(state);
        state.driver_changed();
        return Ok(adapters);
    }
    let e = update_error(code, &result);
    tracing::warn!("driver: the update failed (exit {code}): {}", e.message.key);
    if e.message.key == "error.adapter_replug" {
        set_repair_memo(&adapter.instance_id, Some(RepairMemo::Replug));
    }
    state.refresh_adapters();
    state.driver_changed();
    Err(with_filters(e, Some(adapter)))
}

/// adapter.repair's remove_packages: the confirmed generated packages out
/// of the driver store, which gives the adapter back to Windows' driver
fn remove_packages_now(
    state: &Arc<CoreState>,
    adapter: &ipc::AdapterInfo,
    packages: &[String],
) -> Result<Value, ErrorInfo> {
    if packages.is_empty() {
        state.refresh_adapters();
        return Ok(serde_json::to_value(state.snapshot().1.adapter.adapters).unwrap_or(Value::Null));
    }
    let mut args: Vec<String> = vec!["remove-packages".into(), adapter.instance_id.clone()];
    args.extend(package_args(packages));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, result) = run(&state.config_dir(), &args)?;
    let left = generated_left(adapter.vid, adapter.pid);
    let r = kikulink_core::driver_packages::RestoreResult {
        exit: code,
        kind: result.pointer("/state/kind").and_then(Value::as_str).map(str::to_owned),
        refused: kikulink_core::driver_packages::refusal_of(&result),
        generated_left: left,
    };
    let removed = result
        .get("packages")
        .and_then(|v| v.as_array())
        .map_or(0, |l| l.iter().filter(|p| p.get("removed").and_then(|v| v.as_bool()) == Some(true)).count());
    tracing::info!(
        "driver: driver packages of {:04X}:{:04X}: exit {code}, {removed} removed, {} left, adapter now {:?}",
        adapter.vid,
        adapter.pid,
        r.generated_left.len(),
        r.kind
    );
    if r.kind.as_deref() != Some("winusb") {
        set_restore_left(&adapter.instance_id, false);
        forget_repair(&adapter.instance_id);
    }
    state.refresh_adapters();
    state.driver_changed();
    match kikulink_core::driver_packages::restore_problem(None, &r) {
        // The removal went, yet the adapter is still on WinUSB: as a
        // restore's
        None if r.kind.as_deref() == Some("winusb") => {
            Err(err("adapter.restore_unverified", "error.driver_restore_unverified"))
        }
        None => Ok(serde_json::to_value(state.snapshot().1.adapter.adapters).unwrap_or(Value::Null)),
        Some(p) => Err(ErrorInfo { code: p.code.into(), message: p.message }),
    }
}

/// Whether adapter.assign may bind by `method`: WinUSB always; the own
/// driver only in developer mode once its risks were confirmed
/// (adapter.own_driver_enable), whatever client asks
pub(crate) fn method_allowed(
    settings: &kikulink_core::settings::Settings,
    method: ipc::BindingMethod,
) -> Result<(), ErrorInfo> {
    match method {
        ipc::BindingMethod::Winusb => Ok(()),
        ipc::BindingMethod::Driver if !settings.debug_mode => Err(err("developer.off", "ipc.error.developer_only")),
        ipc::BindingMethod::Driver if !settings.own_driver() => {
            Err(err("adapter.own_driver_off", "error.own_driver_off"))
        }
        ipc::BindingMethod::Driver => Ok(()),
    }
}

/// The helper's `--method` for `method`
fn method_arg(method: ipc::BindingMethod) -> &'static str {
    match method {
        ipc::BindingMethod::Winusb => "winusb",
        ipc::BindingMethod::Driver => "driver",
    }
}

/// The helper's `--method` for a move of a function on `kind`: None for
/// WinUSB (the command line as it always was)
fn move_method(kind: win_sys::driver::DriverKind) -> Option<&'static str> {
    match kind.method() {
        Some(win_sys::driver::BindingMethod::OwnDriver) => Some("driver"),
        _ => None,
    }
}

/// Whether a failed `--progress` helper call should be retried without the
/// flag: older helpers reject `--progress` with exit code 2 and error kind
/// `"usage"`, and pre-fix helpers omitted `--out` on parse errors (yielding
/// `Value::Null`).
fn retry_without_progress(ran: &Result<(u32, Value), ErrorInfo>) -> bool {
    matches!(ran, Ok((2, v)) if v.is_null() || v.pointer("/error/kind").and_then(Value::as_str) == Some("usage"))
}

/// adapter.assign (and adapter.assign_winusb, with WinUSB): the adapter
/// bound to KikuLink by `method` through the helper. Only a listed one: the
/// helper would give any USB device's driver away.
pub fn assign(state: &Arc<CoreState>, instance_id: &str, method: ipc::BindingMethod) -> Result<Value, ErrorInfo> {
    method_allowed(&state.service.settings(), method)?;
    let Some(adapter) = listed(state, instance_id) else {
        return Err(err("adapter.device_gone", "error.adapter_gone"));
    };
    // The stack must let go of the adapter (it may be ours already)
    state.service.release_adapter();
    // The helper writes which step it is at, and the window shows them: a
    // switch can take a minute when Windows will not stop its own driver
    // (issue #86), and a spinner alone looks like a hang
    let progress = progress_path(state);
    // The helper writes the file itself: its folder must be there first (a
    // fresh install has none until adapter_caps.json is written)
    if let Some(dir) = progress.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&progress);
    let watch = StageWatch::start(Arc::clone(state), progress.clone());
    let progress_arg = progress.to_string_lossy().into_owned();
    // WinUSB as it always ran: without --method
    let args: Vec<&str> = match method {
        ipc::BindingMethod::Winusb => vec!["assign", instance_id],
        ipc::BindingMethod::Driver => vec!["assign", instance_id, "--method", method_arg(method)],
    };
    let mut with_progress: Vec<&str> = args.clone();
    with_progress.push("--progress");
    with_progress.push(progress_arg.as_str());
    let mut ran = run(&state.config_dir(), &with_progress);
    if retry_without_progress(&ran) {
        tracing::info!("driver: the helper does not take --progress; assigning without the steps");
        ran = run(&state.config_dir(), &args);
    }
    drop(watch);
    state.publish_driver_stage(None);
    let _ = std::fs::remove_file(&progress);
    let (code, result) = ran?;
    // Installed but not verified (exit 5, the adapter not back yet or a
    // restart pending): only a replug or a restart is missing, and the
    // helper names the driver it replaced, so the record is kept (the
    // window says what to do). Any other failure names its cause.
    let unverified = unverified_with_record(code, &result);
    if code != 0 && !unverified {
        state.refresh_adapters();
        let e = with_filters(assign_error(code, &result), Some(&adapter));
        tracing::warn!("driver: assignment failed (exit {code}): {}", e.message.key);
        return Err(e);
    }
    if unverified {
        tracing::warn!(
            "driver: WinUSB on {instance_id} could not be verified (exit {code}); the previous driver's record is kept, a replug or restart loads it"
        );
    }
    assigned(state, instance_id, &result, unverified)
}

/// Devices (upper-case address) and what to compare of their keys
type KeyList = Vec<(String, String)>;

/// How `ours` and `windows` agree, device by device
fn count_keys(ours: &KeyList, windows: &KeyList) -> ipc::KeyCounts {
    let mut c = ipc::KeyCounts::default();
    for (address, key) in ours {
        match windows.iter().find(|(a, _)| a == address) {
            Some((_, k)) if k == key => c.same += 1,
            Some(_) => c.differ += 1,
            None => c.only_kikulink += 1,
        }
    }
    c.only_windows = windows.iter().filter(|(a, _)| !ours.iter().any(|(o, _)| o == a)).count() as u32;
    c
}

/// An LE device's keys as compared: LTK, EDIV and ERand in Windows' form
fn le_entry(v: &Value) -> Option<(String, String)> {
    let address = v.get("address")?.as_str()?.to_uppercase();
    let text = |name: &str| v.get(name).and_then(Value::as_str).unwrap_or_default().to_lowercase();
    let ediv = v.get("ediv").and_then(Value::as_u64).unwrap_or(0);
    let erand = match text("erand") {
        e if e.is_empty() => "0000000000000000".to_string(),
        e => e,
    };
    Some((address, format!("{} {ediv} {erand}", text("ltk"))))
}

/// dev.compare_windows_keys: KikuLink's keys against Windows' for the
/// adapter `adapter` (the helper reads Windows', one administrator
/// prompt). Numbers only, in the answer and in the log.
pub fn compare_windows_keys(state: &Arc<CoreState>, adapter: &str) -> Result<Value, ErrorInfo> {
    if !state.service.settings().debug_mode {
        return Err(err("developer.off", "ipc.error.developer_only"));
    }
    let radio = bt_api::parse_addr(adapter)
        .map(|a| bt_api::addr_str(&a))
        .ok_or_else(|| err("device.invalid_address", "error.invalid_address_format"))?;
    let (code, result) = run(&state.config_dir(), &["windows-keys", &radio])?;
    if code != 0 || result.get("ok").and_then(Value::as_bool) != Some(true) {
        tracing::warn!("keys compared with Windows: helper exit {code}");
        return Err(err("adapter.import_failed", "ipc.error.import_failed"));
    }
    let list = |field: &str| result.get(field).and_then(Value::as_array).cloned().unwrap_or_default();
    let windows_classic: KeyList = list("keys")
        .iter()
        .filter_map(|k| Some((k.get("address")?.as_str()?.to_uppercase(), k.get("key")?.as_str()?.to_lowercase())))
        .collect();
    let windows_le: KeyList = list("le_keys").iter().filter_map(le_entry).collect();
    let config = state.config_dir();
    let entries = bt_store::link_keys::entries_for_adapter(
        &kikulink_core::paths::link_keys_file(&config),
        bt_api::parse_addr(&radio).as_ref(),
    );
    let ours_classic: KeyList =
        entries.iter().map(|e| (bt_api::addr_str(&e.addr).to_uppercase(), hex(&e.key))).collect();
    let le = stored_le_bonds(&config, &radio).map(|bonds| {
        let ours: KeyList = le_keys_for_windows(&bonds).iter().filter_map(le_entry).collect();
        count_keys(&ours, &windows_le)
    });
    let names = |field: &str| -> Vec<ipc::WindowsValueName> {
        list(field).iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect()
    };
    let comparison = ipc::KeysComparison {
        adapter_found: result.get("radio_found").and_then(Value::as_bool) == Some(true),
        classic: count_keys(&ours_classic, &windows_classic),
        le,
        radio_values: names("radio_values"),
        le_values: names("le_values"),
    };
    tracing::info!("keys compared with Windows: {comparison:?}");
    Ok(serde_json::to_value(comparison).unwrap_or(Value::Null))
}

/// adapter.restore_driver; `remove_packages`: the generated packages the
/// user agreed to remove with it (only those the adapter's list offers go
/// to the helper, which checks them again)
pub fn restore(state: &Arc<CoreState>, instance_id: &str, remove_packages: &[String]) -> Result<Value, ErrorInfo> {
    let adapter = listed(state, instance_id);
    let facts = adapter.as_ref().and_then(|a| a.driver_packages.clone());
    let packages = kikulink_core::driver_packages::confirmed(remove_packages, facts.as_ref());
    let outlook = facts.as_ref().and_then(|p| p.restore_outlook);
    if let Some(a) = &adapter {
        tracing::info!(
            "driver: restoring {:04X}:{:04X}: predicted {outlook:?}, {} generated package(s), {} to remove",
            a.vid,
            a.pid,
            facts.as_ref().map_or(0, |p| p.generated.len()),
            packages.len()
        );
    }
    // A previous restore killed mid-run leaves its plain-text keys file
    // behind: clear it before this run writes a fresh one
    let stale_keys = kikulink_core::paths::keys_for_windows_file(&state.config_dir());
    let _ = std::fs::remove_file(&stale_keys);
    state.service.release_adapter();
    // The stage is not cleared here: an assignment clears its own (also when
    // it fails), so clearing it would only blank a dialog that is running
    let path = record_path(state, instance_id);
    let previous = path.exists().then(|| format!("@{}", path.display()));
    let mut args = vec!["restore", instance_id];
    if let Some(p) = previous.as_deref() {
        args.extend(["--previous", p]);
    }
    let package_args = package_args(&packages);
    args.extend(package_args.iter().map(String::as_str));
    // KikuLink's pairings go to Windows too: the devices it paired since
    // gave up Windows' older keys (issue #86)
    let keys = keys_for_windows(state, instance_id);
    let keys_arg = keys.as_ref().map(|p| p.to_string_lossy().into_owned());
    if let Some(k) = keys_arg.as_deref() {
        args.extend(["--keys", k]);
    }
    let ran = run(&state.config_dir(), &args);
    if let Some(k) = &keys {
        let _ = std::fs::remove_file(k);
    }
    let (code, result) = ran?;
    keep_replaced_keys(&state.config_dir(), instance_id, &result, le_keys_to_windows(state));
    // What the restore left, against the prediction
    let kind = result.pointer("/state/kind").and_then(Value::as_str).map(str::to_owned);
    let left = match (&adapter, kind.as_deref()) {
        (Some(a), Some("winusb")) => generated_left(a.vid, a.pid),
        _ => Vec::new(),
    };
    let r = kikulink_core::driver_packages::RestoreResult {
        exit: code,
        kind,
        refused: kikulink_core::driver_packages::refusal_of(&result),
        generated_left: left,
    };
    let problem = kikulink_core::driver_packages::restore_problem(outlook, &r);
    if code != 0 || !packages.is_empty() {
        tracing::info!(
            "driver: restore ended on {:?} (exit {code}), predicted {outlook:?}; {} generated package(s) left, {:?}",
            r.kind,
            r.generated_left.len(),
            problem.as_ref().map(|p| p.message.key.as_str())
        );
    }
    set_restore_left(instance_id, problem.as_ref().is_some_and(|p| p.code == "adapter.restore_generated"));
    if !packages.is_empty() {
        bt_chips::driver_package::recheck_soon();
    }
    state.refresh_adapters();
    match code {
        0 => {
            let _ = std::fs::remove_file(&path);
            forget_repair(instance_id);
            state.driver_changed();
            if let Some(other) = other_radio_in_use(instance_id) {
                return Err(ErrorInfo {
                    code: "adapter.restore_other_radio".into(),
                    message: Msg { key: "error.driver_restore_other_radio".into(), args: vec![other] },
                });
            }
            Ok(serde_json::to_value(state.snapshot().1.adapter.adapters).unwrap_or(Value::Null))
        }
        // Not as asked: why, as far as the prediction and the packages
        // left tell (Zadig's WinUSB package outranks Windows' driver, the
        // recorded package had gone, a package was refused)
        _ => {
            let e = match problem {
                Some(p) => ErrorInfo { code: p.code.into(), message: p.message },
                None => err("adapter.driver_failed", "error.driver_failed"),
            };
            Err(with_filters(e, adapter.as_ref()))
        }
    }
}

fn read_recorded_file(path: &Path) -> Option<(String, Value)> {
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let v = serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}')).ok()?;
    let id = v.get("instance_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
    Some((id.to_owned(), v))
}

fn recorded_instance_ids(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.flatten().filter_map(|e| read_recorded_file(&e.path()).map(|(id, _)| id)).collect()
}

/// Number of WinUSB driver backup records currently stored in `<config>/adapters/driver/`.
pub fn recorded_count(config: &Path) -> u32 {
    recorded_instance_ids(&kikulink_core::paths::driver_records_dir(config)).len() as u32
}

/// Restores every adapter recorded in `adapters/driver` back to its previous Windows driver.
/// When exactly one plugged-in recorded adapter is present, delegates to [`restore`] so KikuLink's
/// link keys are also synced back to Windows; otherwise runs `restore --records` in a single prompt.
pub fn restore_recorded(state: &Arc<CoreState>) -> Result<Value, ErrorInfo> {
    let dir = kikulink_core::paths::driver_records_dir(&state.config_dir());
    let ids = recorded_instance_ids(&dir);
    if ids.is_empty() {
        return Ok(serde_json::to_value(state.snapshot().1.adapter.adapters).unwrap_or(Value::Null));
    }
    if ids.len() == 1 && state.snapshot().1.adapter.adapters.iter().any(|a| a.instance_id.eq_ignore_ascii_case(&ids[0]))
    {
        return restore(state, &ids[0], &[]);
    }
    state.service.release_adapter();
    let dir_arg = dir.to_string_lossy().into_owned();
    let (code, _result) = run(&state.config_dir(), &["restore", "--records", &dir_arg])?;
    let adapters = state.refresh_adapters();
    state.driver_changed();
    // Exit 4 means an unplugged adapter kept its record while present ones succeeded.
    if code != 0 && code != 4 {
        return Err(err("adapter.driver_failed", "error.driver_failed"));
    }
    Ok(serde_json::to_value(adapters).unwrap_or(Value::Null))
}

/// Every saved driver backup, plugged in or not, with the adapter's name
/// while it is in the list and what the record puts back
pub fn recorded_list(state: &Arc<CoreState>) -> Vec<ipc::RecordedDriver> {
    let dir = kikulink_core::paths::driver_records_dir(&state.config_dir());
    let adapters = state.snapshot().1.adapter.adapters;
    recorded_list_in(&dir, &adapters)
}

fn recorded_list_in(dir: &Path, adapters: &[ipc::AdapterInfo]) -> Vec<ipc::RecordedDriver> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let Some((instance_id, v)) = read_recorded_file(&entry.path()) else { continue };
        let previous = v.get("previous").filter(|p| p.is_object()).unwrap_or(&v);
        let field = |k: &str| previous.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let (description, service, version) = (field("description"), field("service"), field("version"));
        let saved_unix = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs().min(u64::from(u32::MAX)) as u32);
        let found = adapters.iter().find(|a| a.instance_id.eq_ignore_ascii_case(&instance_id));
        let name = found
            .map(|a| {
                a.windows_name
                    .as_deref()
                    .filter(|n| !n.is_empty())
                    .map_or_else(|| a.display_name.clone(), str::to_owned)
            })
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| {
                if !description.is_empty() {
                    description
                } else {
                    instance_id.rsplit('\\').next().unwrap_or(&instance_id).to_owned()
                }
            });
        out.push(ipc::RecordedDriver {
            instance_id,
            name,
            driver_service: service,
            driver_version: version,
            saved_unix,
            present: found.is_some(),
        });
    }
    out.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
    out
}

fn forget_recorded_in(config: &Path, instance_id: &str) -> Result<(), ErrorInfo> {
    let id = instance_id.trim();
    if id.is_empty() {
        return Ok(());
    }
    let file = kikulink_core::paths::driver_record_file(config, id);
    match std::fs::remove_file(&file) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(err("adapter.driver_failed", "error.driver_failed")),
    }
    // Fallback if a saved file's name differs from driver_record_file (e.g. legacy naming)
    let dir = kikulink_core::paths::driver_records_dir(config);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if read_recorded_file(&path).is_some_and(|(rec_id, _)| rec_id.eq_ignore_ascii_case(id)) {
                match std::fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err(err("adapter.driver_failed", "error.driver_failed")),
                }
            }
        }
    }
    Ok(())
}

/// Deletes one saved driver backup only (the adapter keeps its current driver)
pub fn forget_recorded(state: &Arc<CoreState>, instance_id: &str) -> Result<Value, ErrorInfo> {
    forget_recorded_in(&state.config_dir(), instance_id)?;
    state.refresh_adapters();
    state.driver_changed();
    Ok(Value::Null)
}
/// After a restore that left the adapter on its driver but not working:
/// the name of another radio Windows' Bluetooth runs. Windows runs one
/// radio at a time (BTHUSB event 6, the adapter fails with Code 31), so
/// the restored one stays off until that one is disabled.
fn other_radio_in_use(instance_id: &str) -> Option<String> {
    let state = win_sys::driver::driver_state(instance_id).ok()?;
    let name = blocking_radio(instance_id, state.problem_code, &win_sys::bt_radios::radios())?;
    tracing::warn!(
        "driver: {instance_id} is back on {} but has problem code {:?}; Windows runs {name:?}",
        state.driver.service,
        state.problem_code
    );
    Some(name)
}

/// The radio that keeps a failed adapter off: one not on that adapter
fn blocking_radio(instance_id: &str, problem: Option<u32>, radios: &[WindowsRadio]) -> Option<String> {
    problem?;
    let other = radios.iter().find(|r| !r.on_device(instance_id))?;
    Some(if other.name.is_empty() {
        other.instance_ids.first().cloned().unwrap_or_default()
    } else {
        other.name.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn radio(name: &str, ids: &[&str]) -> WindowsRadio {
        WindowsRadio {
            instance_ids: ids.iter().map(|s| s.to_string()).collect(),
            name: name.into(),
            address: None,
            hci_version: None,
            lmp_version: None,
            manufacturer: None,
        }
    }

    const TPLINK: &str = r"USB\VID_2357&PID_0604\E848B8C82000";
    const INTEL: &str = r"USB\VID_8087&PID_0033\5&3B72E4CF&0&14";

    /// Without a prompt: both end before the adapter is released and the
    /// helper starts
    #[test]
    fn a_device_that_is_not_listed_is_neither_assigned_nor_repaired() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-not-listed-{}", std::process::id()));
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let service = Arc::new(kikulink_core::Service::new(options, tx));
        let state = CoreState::new(service, Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        // No device has this ID, whatever is plugged into this PC
        let id = r"USB\VID_0000&PID_0000\NOT_LISTED";
        let assigned = assign(&state, id, ipc::BindingMethod::Winusb).unwrap_err();
        let repaired = repair(&state, id, ipc::RepairAction::Restart, &[]).unwrap_err();
        for e in [assigned, repaired] {
            assert_eq!((e.code.as_str(), e.message.key.as_str()), ("adapter.device_gone", "error.adapter_gone"));
        }
        assert!(!helper_running());
        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_stage_file_is_read_as_the_window_shows_it() {
        let dir = std::env::temp_dir().join(format!("kikulink-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("driver-progress.json");
        // Before the helper writes it
        assert_eq!(read_stage(&path), None);
        for (text, stage) in [
            (r#"{"stage":"disconnecting"}"#, ipc::DriverStage::Disconnecting),
            (r#"{"stage":"installing"}"#, ipc::DriverStage::Installing),
            (r#"{"stage":"resetting_port"}"#, ipc::DriverStage::ResettingPort),
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(read_stage(&path), Some(stage), "{text}");
        }
        // Half a file: no step yet, not a wrong one
        std::fs::write(&path, r#"{"sta"#).unwrap();
        assert_eq!(read_stage(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unverified_install_keeps_its_record() {
        // Exit 5 with the driver it replaced named: WinUSB is installed, only
        // a replug or a restart is missing, so the record is kept
        let record = serde_json::json!({
            "instance_id": TPLINK,
            "already_winusb": false,
            "previous": { "service": "BTHUSB" },
            "state": { "present": false, "kind": "none" },
        });
        assert!(unverified_with_record(UNVERIFIED, &record));
        // Success, and failures that name no driver: as before
        assert!(!unverified_with_record(0, &record));
        assert!(!unverified_with_record(1, &record));
        assert!(!unverified_with_record(UNVERIFIED, &serde_json::json!({ "ok": false, "error": { "kind": "win32" } })));
        assert!(!unverified_with_record(UNVERIFIED, &Value::Null));
    }

    #[test]
    fn replaced_windows_keys_are_kept_but_never_logged() {
        let config = std::env::temp_dir().join(format!("kikulink-replaced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&config);
        std::fs::create_dir_all(kikulink_core::paths::pairing_dir(&config)).unwrap();
        let result = |key: &str| {
            serde_json::json!({
                "ok": true,
                "keys_written": ["AA:BB:CC:DD:EE:FF"],
                "keys_same": [],
                "replaced_keys": [{ "address": "AA:BB:CC:DD:EE:FF", "key": key }],
            })
        };
        let shown = without_keys(&result("11").clone()).to_string();
        assert!(!shown.contains("\"11\"") && !shown.contains("AA:BB"), "{shown}");
        keep_replaced_keys(&config, TPLINK, &result("11"), false);
        // Replaced again: the one replaced last is kept
        keep_replaced_keys(&config, TPLINK, &result("22"), false);
        // Nothing replaced: the backup stays
        keep_replaced_keys(&config, TPLINK, &serde_json::json!({ "keys_written": [] }), false);
        let path = kikulink_core::paths::replaced_windows_keys_file(&config);
        let on_disk = std::fs::read(&path).unwrap();
        let backup: Vec<Value> = serde_json::from_slice(&win_sys::dpapi::read_secret(&path).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(&config);
        assert!(win_sys::dpapi::is_encrypted(&on_disk));
        assert!(!String::from_utf8_lossy(&on_disk).contains("AA:BB"));
        assert_eq!(backup.len(), 1);
        assert_eq!(backup[0]["key"], "22");
        assert_eq!(backup[0]["adapter"], TPLINK);
        assert_eq!(backup[0]["kind"], "link");
    }

    #[test]
    fn keys_are_counted_without_naming_them() {
        let list = |v: &[(&str, &str)]| v.iter().map(|(a, k)| (a.to_string(), k.to_string())).collect::<KeyList>();
        let ours = list(&[("A", "1"), ("B", "2"), ("C", "3")]);
        let windows = list(&[("A", "1"), ("B", "9"), ("D", "4")]);
        assert_eq!(
            count_keys(&ours, &windows),
            ipc::KeyCounts { same: 1, differ: 1, only_kikulink: 1, only_windows: 1 }
        );
        // An LE device: LTK, EDIV and ERand; a missing ERand is 0
        let w = serde_json::json!({ "address": "c0:11:22:33:44:55", "ltk": "AB", "ediv": 0 });
        let o =
            serde_json::json!({ "address": "C0:11:22:33:44:55", "ltk": "ab", "ediv": 0, "erand": "0000000000000000" });
        assert_eq!(le_entry(&w), le_entry(&o));
        let other = serde_json::json!({ "address": "C0:11:22:33:44:55", "ltk": "ab", "ediv": 1 });
        assert_ne!(le_entry(&other), le_entry(&o));
    }

    #[test]
    fn le_bonds_go_to_windows_in_its_order() {
        let mut ltk = [0u8; 16];
        ltk[0] = 0xAB; // most significant, as BTstack keeps it
        let bond = bt_store::le_bond_file::StoredLeBond {
            addr_type: 1,
            addr: [0xC0, 0x11, 0x22, 0x33, 0x44, 0x55],
            irk: [0; 16],
            ltk,
            ediv: 0x1234,
            rand: [1, 2, 3, 4, 5, 6, 7, 8],
            key_size: 16,
            authenticated: false,
            secure_connection: false,
        };
        let v = &le_keys_for_windows(&[bond])[0];
        assert_eq!(v["address"], "C0:11:22:33:44:55");
        assert_eq!(v["ltk"], "000000000000000000000000000000ab");
        assert_eq!(v["erand"], "0102030405060708");
        assert_eq!(
            (v["ediv"].as_u64(), v["key_length"].as_u64(), v["address_type"].as_u64()),
            (Some(0x1234), Some(16), Some(1))
        );
        // No IRK
        assert!(v["irk"].is_null());
    }

    fn failure(kind: &str, extra: Value) -> Value {
        let mut error = serde_json::json!({ "kind": kind, "message": "x" });
        if let (Some(e), Some(x)) = (error.as_object_mut(), extra.as_object()) {
            e.extend(x.clone());
        }
        serde_json::json!({ "ok": false, "error": error })
    }

    #[test]
    fn a_failed_assignment_names_its_cause() {
        let key = |code: u32, result: Value| assign_error(code, &result).message.key;
        // Zadig only where Windows' WinUSB cannot be used
        assert_eq!(key(1, failure("winusb_inf_missing", Value::Null)), "error.driver_winusb_missing");
        assert_eq!(
            key(1, failure("winusb_model_not_found", serde_json::json!({ "rollback": "restored" }))),
            "error.driver_no_winusb_model"
        );
        assert_eq!(key(5, serde_json::json!({ "ok": false })), "error.driver_assign_unverified");
        // Not put back: the user must replug it, whatever failed
        for kind in ["winusb_model_not_found", "win32"] {
            assert_eq!(
                key(1, failure(kind, serde_json::json!({ "rollback": "failed" }))),
                "error.driver_rollback_failed"
            );
        }
        // A policy forbids driver installs: Zadig would not help either
        for code in [0xE000_0248_u64, 0x800F_0248] {
            assert_eq!(
                key(1, failure("win32", serde_json::json!({ "win32": code, "rollback": "not_needed" }))),
                "error.driver_policy_blocked"
            );
        }
        // Any other refusal: its number
        let e = assign_error(1, &failure("win32", serde_json::json!({ "win32": 5, "step": "DiInstallDevice" })));
        assert_eq!((e.message.key.as_str(), e.message.args.clone()), ("error.driver_assign_refused", vec!["5".into()]));
        let e = assign_error(1, &failure("win32", serde_json::json!({ "win32": 0xE000_0203_u64 })));
        assert_eq!(e.message.args, ["0xE0000203"]);
        // Unplugged meanwhile
        let gone = assign_error(4, &failure("device_not_found", Value::Null));
        assert_eq!((gone.code.as_str(), gone.message.key.as_str()), ("adapter.device_gone", "error.adapter_gone"));
        // Anything else: the log has the rest
        assert_eq!(key(2, failure("usage", Value::Null)), "error.driver_failed");
        assert_eq!(key(3, failure("not_elevated", Value::Null)), "error.driver_failed");
        assert_eq!(key(1, failure("enumeration", Value::Null)), "error.driver_failed");
    }

    #[test]
    fn the_own_driver_needs_developer_mode_and_the_confirmation() {
        crate::os::install();
        use kikulink_core::settings::Settings;
        let code = |s: &Settings, m| method_allowed(s, m).err().map(|e| e.code);
        let off = Settings::default();
        // WinUSB needs neither
        assert_eq!(code(&off, ipc::BindingMethod::Winusb), None);
        assert_eq!(code(&off, ipc::BindingMethod::Driver).as_deref(), Some("developer.off"));
        let dev = Settings { debug_mode: true, ..Settings::default() };
        assert_eq!(code(&dev, ipc::BindingMethod::Driver).as_deref(), Some("adapter.own_driver_off"));
        let accepted = Settings { debug_mode: true, own_driver: true, ..Settings::default() };
        assert_eq!(code(&accepted, ipc::BindingMethod::Driver), None);
        // Accepted once, but developer mode is off now
        let later = Settings { debug_mode: false, own_driver: true, ..Settings::default() };
        assert_eq!(code(&later, ipc::BindingMethod::Driver).as_deref(), Some("developer.off"));
        assert_eq!(
            (method_arg(ipc::BindingMethod::Winusb), method_arg(ipc::BindingMethod::Driver)),
            ("winusb", "driver")
        );
    }

    #[test]
    fn an_update_needs_what_an_assignment_needs() {
        crate::os::install();
        use kikulink_core::settings::Settings;
        let shipped = win_sys::driver::DriverVer::parse("12/22/2026,0.2.0.0");
        let code = |s: &Settings, kind, shipped| update_allowed(s, kind, shipped).err().map(|e| e.code);
        let own = ipc::DriverKind::OwnDriver;
        let on = Settings { debug_mode: true, own_driver: true, ..Settings::default() };
        assert_eq!(code(&on, own, shipped), None);
        assert_eq!(code(&Settings::default(), own, shipped).as_deref(), Some("developer.off"));
        let no_developer = Settings { debug_mode: false, ..on.clone() };
        assert_eq!(code(&no_developer, own, shipped).as_deref(), Some("developer.off"));
        let switch_off = Settings { own_driver: false, ..on.clone() };
        assert_eq!(code(&switch_off, own, shipped).as_deref(), Some("adapter.own_driver_off"));
        assert_eq!(code(&on, own, None).as_deref(), Some("adapter.driver_package_missing"));
        // Only an adapter on the own driver
        for kind in [ipc::DriverKind::Winusb, ipc::DriverKind::Bluetooth, ipc::DriverKind::None] {
            assert_eq!(code(&on, kind, shipped).as_deref(), Some("adapter.driver_failed"));
        }
    }

    #[test]
    fn only_a_restart_on_the_own_driver_resets_the_port_without_the_helper() {
        crate::os::install();
        use ipc::RepairAction;
        use kikulink_core::settings::Settings;
        let on = Settings { debug_mode: true, own_driver: true, ..Settings::default() };
        let own = ipc::DriverKind::OwnDriver;
        assert!(resets_port_itself(RepairAction::Restart, own, &on));
        // WinUSB keeps the helper's steps alone
        assert!(!resets_port_itself(RepairAction::Restart, ipc::DriverKind::Winusb, &on));
        // A disabled adapter's driver does not run
        assert!(!resets_port_itself(RepairAction::Enable, own, &on));
        // The driver may not be used
        assert!(!resets_port_itself(RepairAction::Restart, own, &Settings::default()));
        assert!(!resets_port_itself(RepairAction::Restart, own, &Settings { debug_mode: false, ..on }));
    }

    #[test]
    fn a_port_reset_that_leaves_something_to_do_is_no_repair() {
        use win_sys::device_health::DevNodeStatus;
        use win_sys::driver::{DriverInfo, DriverKind, DriverState};
        let status = DevNodeStatus { present: true, started: true, driver_loaded: true, ..Default::default() };
        let works = DriverState {
            instance_id: "X".into(),
            present: true,
            kind: DriverKind::OwnDriver,
            driver: DriverInfo::default(),
            problem_code: None,
            interface_guids: Vec::new(),
            status,
        };
        assert!(runs_on_own(&works));
        assert!(!runs_on_own(&DriverState { kind: DriverKind::WinUsb, ..works.clone() }));
        assert!(!runs_on_own(&DriverState { problem_code: Some(10), ..works.clone() }));
        let restart = DevNodeStatus { need_restart: true, ..status };
        assert!(!runs_on_own(&DriverState { status: restart, ..works.clone() }));
        let stopped = DevNodeStatus { started: false, ..status };
        assert!(!runs_on_own(&DriverState { status: stopped, ..works }));
    }

    #[test]
    fn a_failed_update_names_its_cause() {
        let key = |code: u32, result: Value| update_error(code, &result).message.key;
        assert_eq!(key(4, failure("device_not_found", Value::Null)), "error.adapter_gone");
        assert_eq!(key(5, serde_json::json!({ "reboot_required": true })), "error.adapter_replug");
        assert_eq!(key(5, serde_json::json!({ "reboot_required": false })), "error.driver_failed");
        assert_eq!(key(1, failure("driver_package_missing", Value::Null)), "error.driver_package_missing");
        let win32 =
            |win32: u64, rollback: &str| failure("win32", serde_json::json!({ "win32": win32, "rollback": rollback }));
        assert_eq!(key(1, win32(5, "failed")), "error.driver_rollback_failed");
        assert_eq!(key(1, win32(0xE000_0248, "not_needed")), "error.driver_policy_blocked");
        // Never Zadig's advice: it is about WinUSB
        assert_eq!(key(1, win32(5, "restored")), "error.driver_failed");
        assert_eq!(key(1, failure("not_own_driver", Value::Null)), "error.driver_failed");
    }

    #[test]
    fn a_move_keeps_the_functions_method() {
        use win_sys::driver::DriverKind;
        assert_eq!(move_method(DriverKind::WinUsb), None);
        assert_eq!(move_method(DriverKind::OwnDriver), Some("driver"));
    }

    #[test]
    fn a_missing_driver_package_is_told_apart() {
        let e = assign_error(1, &failure("driver_package_missing", Value::Null));
        assert_eq!(
            (e.code.as_str(), e.message.key.as_str()),
            ("adapter.driver_package_missing", "error.driver_package_missing")
        );
        assert_eq!(assign_error(1, &failure("other_method", Value::Null)).message.key, "error.driver_other_method");
    }

    #[test]
    fn a_repair_that_did_not_help_is_remembered_until_it_works() {
        let id = r"USB\VID_0BDA&PID_8771\REPAIR_MEMO_TEST";
        assert_eq!(repair_memo(id), None);
        set_repair_memo(id, Some(RepairMemo::Failed));
        assert_eq!(repair_memo(&id.to_lowercase()), Some(RepairMemo::Failed));
        forget_repair(id);
        assert_eq!(repair_memo(id), None);
    }

    #[test]
    fn progress_fallback_handles_usage_and_empty_exit_2() {
        assert!(retry_without_progress(&Ok((2, failure("usage", Value::Null)))));
        assert!(retry_without_progress(&Ok((2, Value::Null))));
        assert!(!retry_without_progress(&Ok((0, Value::Null))));
        assert!(!retry_without_progress(&Ok((1, failure("usage", Value::Null)))));
        assert!(!retry_without_progress(&Ok((2, failure("win32", Value::Null)))));
        assert!(!retry_without_progress(&Ok((5, Value::Null))));
        assert!(!retry_without_progress(&Err(err("adapter.uac_cancelled", "error.uac_cancelled"))));
    }

    #[test]
    fn another_radio_keeps_the_restored_adapter_off() {
        let intel = [radio("Intel Wireless Bluetooth", &[INTEL, r"USB\ROOT_HUB30\4&1"])];
        assert_eq!(blocking_radio(TPLINK, Some(31), &intel).as_deref(), Some("Intel Wireless Bluetooth"));
        // Working after the restore: nothing to say
        assert_eq!(blocking_radio(TPLINK, None, &intel), None);
        // Failed, but Windows runs no other radio: not this cause
        assert_eq!(blocking_radio(TPLINK, Some(31), &[radio("TP-Link", &[TPLINK])]), None);
        assert_eq!(blocking_radio(TPLINK, Some(31), &[]), None);
        // A radio without a name is named by its device
        assert_eq!(blocking_radio(TPLINK, Some(31), &[radio("", &[INTEL])]).as_deref(), Some(INTEL));
    }

    #[test]
    fn recorded_list_and_forget_handle_valid_bom_and_invalid_files() {
        let config = std::env::temp_dir().join(format!("kikulink-recorded-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&config);
        let dir = kikulink_core::paths::driver_records_dir(&config);
        std::fs::create_dir_all(&dir).unwrap();
        // Valid record with BOM and previous object (plugged in)
        let rec1 = format!(
            "\u{FEFF}{}",
            serde_json::json!({
                "instance_id": TPLINK,
                "previous": { "description": "TP-Link Bluetooth", "service": "BTHUSB", "version": "1.2.3.4" }
            })
        );
        std::fs::write(kikulink_core::paths::driver_record_file(&config, TPLINK), rec1).unwrap();
        // Valid record saved under a non-canonical filename (unplugged, no description)
        let rec2 = serde_json::json!({ "instance_id": INTEL, "service": "ibtusb" }).to_string();
        std::fs::write(dir.join("legacy-intel.json"), rec2).unwrap();
        // Corrupt / empty JSON must be ignored by both recorded_count and recorded_list
        std::fs::write(dir.join("empty.json"), "{}").unwrap();
        std::fs::write(dir.join("broken.json"), "not json").unwrap();

        assert_eq!(recorded_count(&config), 2);
        let plugged: [ipc::AdapterInfo; 1] = [serde_json::from_value(serde_json::json!({
            "instance_id": TPLINK.to_lowercase(),
            "vid": 0x2357,
            "pid": 0x0604,
            "display_name": "TP-Link UB500",
            "device_name": "TP-Link UB500",
            "windows_name": "TP-Link UB500 Live",
            "vendor": "Realtek",
            "driver": "winusb",
            "driver_service": "WinUSB",
            "realtek_chip": null,
            "firmware_present": null,
            "firmware_files": []
        }))
        .unwrap()];
        let list = recorded_list_in(&dir, &plugged);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].instance_id, TPLINK);
        assert_eq!(list[0].name, "TP-Link UB500 Live");
        assert_eq!(list[0].driver_service, "BTHUSB");
        assert_eq!(list[0].driver_version, "1.2.3.4");
        assert!(list[0].present);
        assert!(list[0].saved_unix > 0);
        assert_eq!(list[1].instance_id, INTEL);
        assert_eq!(list[1].name, "5&3B72E4CF&0&14");
        assert_eq!(list[1].driver_service, "ibtusb");
        assert!(!list[1].present);

        // Blank id is a no-op
        forget_recorded_in(&config, "   ").unwrap();
        assert_eq!(recorded_count(&config), 2);
        // Forgetting the legacy-named file removes it by instance_id fallback
        forget_recorded_in(&config, &INTEL.to_lowercase()).unwrap();
        assert_eq!(recorded_count(&config), 1);
        // Forgetting the canonical file removes it directly
        forget_recorded_in(&config, TPLINK).unwrap();
        assert_eq!(recorded_count(&config), 0);
        let _ = std::fs::remove_dir_all(&config);
    }
}
