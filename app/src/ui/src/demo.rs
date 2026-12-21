//! A core that only shows a saved state, for looking at the screens without
//! a core: `KIKULINK_UI_DEMO=<file.json>`. The file is a snapshot (the
//! "state" of a snapshot message), or `{"state": <snapshot>, "answers":
//! {"<method>": <result>, ...}}` with the answers of other requests; a
//! request without one fails, but `shared_radio.scan`, which finds three
//! sample peripherals in developer mode. `KIKULINK_UI_ROUTE=<route>` opens that screen
//! ("codecs", "adapter/afh", "setup", or "flyout" for the tray flyout); the
//! window then opens without taking the focus, and
//! `KIKULINK_UI_SIZE=<width>x<height>` sets its size. With a route set,
//! four more open one part of a screen: `KIKULINK_UI_SETUP_STEP=<n>` the
//! setup's step n (0 is the first), `KIKULINK_UI_DIAG_TAB=<tab>` that tab
//! of Diagnostics ("radio", "sharing", "capture", "mic", "flow", "log"),
//! `KIKULINK_UI_DEV_TAB=<tab>` that tab of Developer ("auracast", "tws",
//! "measure", ...), `KIKULINK_UI_SETTINGS_TAB=<tab>` that tab of Settings
//! ("general", "shortcuts", "updates", "advanced"), and
//! `KIKULINK_UI_DIAG_SCAN=1` starts the Wi-Fi scan of Diagnostics > Radio.
//! `KIKULINK_UI_DEMO_CALLS=<file>` writes every request to that file.
//! A build with the `ui-shot` feature also takes a picture of the screen
//! without showing the window (shot.rs).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ipc::{ErrorInfo, Event, Msg, Profile, ServerMessage, Settings, Snapshot};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use ui_host::HostEvent;

use crate::core::{ConnStatus, Transport};

pub struct Demo {
    snapshot: Mutex<Value>,
    answers: serde_json::Map<String, Value>,
    events: Option<mpsc::UnboundedSender<HostEvent>>,
    rev: AtomicU64,
}

/// The screen to open and the window's size, for looking at one screen.
/// The whole demo surface (this module's env switches) exists only in a
/// `ui-demo` build: a release binary ignores KIKULINK_UI_DEMO and
/// friends entirely, like ui-shot beside it
pub fn route() -> Option<String> {
    if !cfg!(feature = "ui-demo") {
        return None;
    }
    std::env::var("KIKULINK_UI_ROUTE").ok()
}

pub fn size() -> Option<(f32, f32)> {
    if !cfg!(feature = "ui-demo") {
        return None;
    }
    let text = std::env::var("KIKULINK_UI_SIZE").ok()?;
    let (w, h) = text.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

/// The windows stay off the screen: a picture is being taken (shot.rs)
pub fn hidden() -> bool {
    cfg!(feature = "ui-shot") && std::env::var_os("KIKULINK_UI_SHOT").is_some()
}

/// A variable that only counts together with `KIKULINK_UI_ROUTE`
fn with_route(name: &str) -> Option<String> {
    route().and_then(|_| std::env::var(name).ok())
}

/// The setup's step to open on
pub fn setup_step() -> Option<usize> {
    with_route("KIKULINK_UI_SETUP_STEP")?.parse().ok()
}

/// The Diagnostics tab to open on
pub fn diag_tab() -> Option<String> {
    with_route("KIKULINK_UI_DIAG_TAB")
}

/// The Developer tab to open on
pub fn dev_tab() -> Option<String> {
    with_route("KIKULINK_UI_DEV_TAB")
}

/// The Settings tab to open on
pub fn settings_tab() -> Option<String> {
    with_route("KIKULINK_UI_SETTINGS_TAB")
}

/// Diagnostics > Radio scans for Wi-Fi at once
pub fn diag_scan() -> bool {
    with_route("KIKULINK_UI_DIAG_SCAN").is_some()
}

/// The demo core of the file `KIKULINK_UI_DEMO` names, if set and readable
pub fn from_env() -> Option<(Arc<dyn Transport>, mpsc::UnboundedReceiver<HostEvent>)> {
    if !cfg!(feature = "ui-demo") {
        return None;
    }
    let path = std::env::var_os("KIKULINK_UI_DEMO")?;
    let text = std::fs::read_to_string(&path).map_err(|e| tracing::error!("the demo state does not open: {e}")).ok()?;
    let mut file: Value = serde_json::from_str(&text).map_err(|e| tracing::error!("the demo state: {e}")).ok()?;
    let answers = match file.get_mut("answers").map(Value::take) {
        Some(Value::Object(a)) => a,
        _ => Default::default(),
    };
    let snapshot = file.get_mut("state").map(Value::take).unwrap_or(file);
    if let Err(e) = serde_json::from_value::<Snapshot>(snapshot.clone()) {
        tracing::error!("the demo state is no snapshot: {e}");
        return None;
    }
    let (tx, rx) = mpsc::unbounded_channel();
    Some((Arc::new(Demo { snapshot: Mutex::new(snapshot), answers, events: Some(tx), rev: AtomicU64::new(0) }), rx))
}

/// What `shared_radio.scan` finds without an answer in the file: three
/// sample peripherals (a controller, a keyboard with a static random
/// address, an unnamed one whose address changes), in developer mode only,
/// as the core
fn shared_radio_scan(snapshot: &Value) -> Result<Value, ErrorInfo> {
    if snapshot["settings"]["developer_mode"] != Value::Bool(true) {
        return Err(ErrorInfo {
            code: "shared_radio.developer".into(),
            message: Msg::new("error.shared_scan_developer"),
        });
    }
    Ok(json!([
        {"address": "AC:8E:BD:28:83:A3", "name": "Xbox Wireless Controller", "rssi": -52, "appearance": 0x03c4,
         "random": false, "connectable": true},
        {"address": "F3:11:22:33:44:55", "name": "MX Keys", "rssi": -61, "appearance": 0x03c1, "random": true,
         "connectable": true},
        {"address": "5A:01:02:03:04:05", "name": "", "rssi": -80, "appearance": 0, "random": true,
         "connectable": true}
    ]))
}

/// Appends each request as one JSON line to the file
/// `KIKULINK_UI_DEMO_CALLS` names, so a test can see what a press sent
fn record_call(method: &str, params: Option<&Value>) {
    use std::io::Write;
    let Some(path) = std::env::var_os("KIKULINK_UI_DEMO_CALLS") else { return };
    let line = serde_json::json!({ "method": method, "params": params });
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

impl Demo {
    fn emit(&self, event: Event) {
        let Some(tx) = &self.events else { return };
        let rev = self.rev.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(value) = serde_json::to_value(ServerMessage::Event { rev, event: Box::new(event) }) {
            let _ = tx.send(HostEvent::Message(value));
        }
    }

    fn apply_settings_set(&self, params: Option<&Value>) -> Result<Value, ErrorInfo> {
        let Some(next) = params.and_then(|p| p.get("settings")).cloned() else {
            return Err(ErrorInfo { code: "demo.bad_params".into(), message: Msg::new("") });
        };
        let parsed: Settings = serde_json::from_value(next.clone())
            .map_err(|_| ErrorInfo { code: "demo.bad_params".into(), message: Msg::new("") })?;
        if let Ok(mut snap) = self.snapshot.lock() {
            snap["settings"] = next;
        }
        self.emit(Event::Settings(Box::new(parsed)));
        Ok(json!({ "le_audio_deferred": false }))
    }

    fn apply_profile_save(&self, params: Option<&Value>) -> Result<Value, ErrorInfo> {
        let Some(next) = params.and_then(|p| p.get("profile")).cloned() else {
            return Err(ErrorInfo { code: "demo.bad_params".into(), message: Msg::new("") });
        };
        let parsed: Profile = serde_json::from_value(next.clone())
            .map_err(|_| ErrorInfo { code: "demo.bad_params".into(), message: Msg::new("") })?;
        let mut emitted = None;
        if let Ok(mut snap) = self.snapshot.lock() {
            let arr = snap["profiles"].as_array_mut();
            if let Some(list) = arr {
                if let Some(pos) = list.iter().position(|x| x.get("name").and_then(Value::as_str) == Some(&parsed.name))
                {
                    list[pos] = next;
                } else {
                    list.push(next);
                }
            }
            if let Ok(profiles) = serde_json::from_value::<Vec<Profile>>(snap["profiles"].clone()) {
                let active_profile = snap["active_profile"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                emitted = Some(Event::Profiles { profiles, active_profile });
            }
        }
        if let Some(ev) = emitted {
            self.emit(ev);
        }
        Ok(Value::Null)
    }

    fn apply_profile_active(&self, params: Option<&Value>) -> Result<Value, ErrorInfo> {
        let name = params.and_then(|p| p.get("name")).and_then(Value::as_str).unwrap_or_default().to_owned();
        let mut emitted = None;
        if let Ok(mut snap) = self.snapshot.lock() {
            snap["active_profile"] = Value::String(name.clone());
            if let Ok(profiles) = serde_json::from_value::<Vec<Profile>>(snap["profiles"].clone()) {
                let active_profile = (!name.is_empty()).then_some(name);
                emitted = Some(Event::Profiles { profiles, active_profile });
            }
        }
        if let Some(ev) = emitted {
            self.emit(ev);
        }
        Ok(Value::Null)
    }
}

impl Transport for Demo {
    fn status(&self) -> ConnStatus {
        ConnStatus::Connected { server: "demo".into() }
    }

    fn call(&self, method: String, params: Option<Value>) -> oneshot::Receiver<Result<Value, ErrorInfo>> {
        record_call(&method, params.as_ref());
        let (tx, rx) = oneshot::channel();
        let answer = match method.as_str() {
            "state.snapshot" => Ok(self.snapshot.lock().map(|s| s.clone()).unwrap_or(Value::Null)),
            "app.ping" => Ok(Value::Null),
            "diag.subscribe" => Ok(Value::Null),
            // No lines unless the file gives some
            "diag.recent_logs" => Ok(self.answers.get("diag.recent_logs").cloned().unwrap_or(Value::Array(Vec::new()))),
            other => match self.answers.get(other) {
                Some(answer) => Ok(answer.clone()),
                None if other == "settings.set" => self.apply_settings_set(params.as_ref()),
                None if other == "profile.save" => self.apply_profile_save(params.as_ref()),
                None if other == "profile.set_active" => self.apply_profile_active(params.as_ref()),
                None if other == "shared_radio.scan" => {
                    let snap = self.snapshot.lock().map(|s| s.clone()).unwrap_or(Value::Null);
                    shared_radio_scan(&snap)
                }
                None if other == "diag.wireless_audit" => Ok(json!({
                    "receivers": [
                        {
                            "name": "Logitech Unifying Receiver",
                            "vendor": "Logitech",
                            "vid": 0x046D,
                            "pid": 0xC52B,
                            "kind": "dongle24ghz",
                            "same_hub_as_bt": true,
                            "on_usb3": true,
                            "risk": "high",
                            "reason": "logitech_unifying"
                        }
                    ],
                    "bt_adapter_usb3": true,
                    "wifi_connected_24ghz": [6],
                    "other_bt_active": false
                })),
                None if other == "diag.bt_survey" => Ok(json!([
                    {"address": "AC:8E:BD:28:83:A3", "name": "Sony WH-1000XM5", "rssi": -49, "rssi_min": -52, "rssi_max": -47, "samples": 6, "tx_power": 0, "company_id": 0x012D, "appearance": 0x0942, "random": false, "connectable": true},
                    {"address": "F3:11:22:33:44:55", "name": "MX Keys", "rssi": -63, "rssi_min": -66, "rssi_max": -60, "samples": 4, "tx_power": -4, "company_id": 0x01DA, "appearance": 0x03C1, "random": true, "connectable": true},
                    {"address": "5A:01:02:03:04:05", "name": "", "rssi": -78, "rssi_min": -82, "rssi_max": -75, "samples": 2, "tx_power": null, "company_id": 0x004C, "appearance": 0, "random": true, "connectable": false}
                ])),
                None if other == "app.processes" => {
                    let snap = self.snapshot.lock().map(|s| s.clone()).unwrap_or(Value::Null);
                    Ok(demo_processes(&snap))
                }
                None if other == "app.cleanup_orphans" => Ok(json!({
                    "terminated_pids": [24088],
                    "failed_pids": []
                })),
                None if other == "app.terminate_process" => {
                    let pid = params.as_ref().and_then(|p| p.get("pid")).and_then(Value::as_u64).unwrap_or(0);
                    Ok(json!({
                        "terminated_pids": [pid],
                        "failed_pids": []
                    }))
                }
                None if other == "app.restart_core" => Ok(Value::Null),
                None if other == "secondary.restart" => {
                    let id = params.as_ref().and_then(|p| p.get("id")).and_then(Value::as_str).unwrap_or("sec-1");
                    Ok(json!({
                        "id": id,
                        "adapter_id": "USB\\VID_0A12&PID_0001\\2",
                        "adapter_name": "CSR8510 A10 #2",
                        "profile_name": "WH-1000XM5 (LDAC)",
                        "device_address": "11:22:33:44:55:66",
                        "device_name": "WH-1000XM5",
                        "codec": "LDAC",
                        "state": "streaming",
                        "volume": 100,
                        "bitrate_kbps": 990,
                        "error": null
                    }))
                }
                None => Err(ErrorInfo { code: "demo".into(), message: Msg::new("") }),
            },
        };
        let _ = tx.send(answer);
        rx
    }
}

fn demo_processes(snapshot: &Value) -> Value {
    let prio = snapshot.pointer("/settings/process_priority").and_then(Value::as_str).unwrap_or("normal");
    let throttling_off =
        snapshot.pointer("/settings/disable_power_throttling").and_then(Value::as_bool).unwrap_or(true);
    json!({
        "timestamp_ms": 1700000000000u64,
        "core_pid": 14200,
        "service_mode": false,
        "service": {
            "installed": false,
            "state": "not_installed",
            "pid": null,
            "start_type": "none",
            "service_name": "KikuLink",
            "binary_path": null,
            "running_as_service": false
        },
        "processes": [
            {
                "pid": 14200,
                "parent_pid": 1200,
                "exe_name": "kikulink-core.exe",
                "role": "core",
                "is_primary": true,
                "is_orphan": false,
                "can_terminate": false,
                "can_restart": true,
                "session_id": 1,
                "threads": 14,
                "working_set_bytes": 46 * 1024 * 1024,
                "private_bytes": 28 * 1024 * 1024,
                "cpu_percent": 1.4,
                "cpu_time_ms": 18240,
                "uptime_secs": 3720,
                "priority": prio,
                "power_throttling_disabled": throttling_off,
                "image_path": r"C:\Program Files\KikuLink\kikulink-core.exe",
                "args_summary": "--background"
            },
            {
                "pid": 15812,
                "parent_pid": 14200,
                "exe_name": "kikulink.exe",
                "role": "ui",
                "is_primary": true,
                "is_orphan": false,
                "can_terminate": false,
                "can_restart": true,
                "session_id": 1,
                "threads": 11,
                "working_set_bytes": 92 * 1024 * 1024,
                "private_bytes": 68 * 1024 * 1024,
                "cpu_percent": 0.6,
                "cpu_time_ms": 5110,
                "uptime_secs": 410,
                "priority": "normal",
                "power_throttling_disabled": false,
                "image_path": r"C:\Program Files\KikuLink\kikulink.exe",
                "args_summary": null
            },
            {
                "pid": 24088,
                "parent_pid": 99999,
                "exe_name": "kikulink-core.exe",
                "role": "orphan",
                "is_primary": false,
                "is_orphan": true,
                "can_terminate": true,
                "can_restart": false,
                "session_id": 1,
                "threads": 4,
                "working_set_bytes": 14 * 1024 * 1024,
                "private_bytes": 9 * 1024 * 1024,
                "cpu_percent": 0.0,
                "cpu_time_ms": 120,
                "uptime_secs": 860,
                "priority": "normal",
                "power_throttling_disabled": false,
                "image_path": r"C:\Program Files\KikuLink\kikulink-core.exe",
                "args_summary": "--stream-worker --adapter-id USB\\OLD --profile OldProfile"
            }
        ],
        "total_working_set_bytes": 152 * 1024 * 1024,
        "total_cpu_percent": 2.0,
        "orphan_count": 1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_scan_finds_three_peripherals_in_developer_mode() {
        let mut snapshot = crate::testing::snapshot();
        assert_eq!(shared_radio_scan(&snapshot).unwrap_err().code, "shared_radio.developer");
        snapshot["settings"]["developer_mode"] = json!(true);
        let found: Vec<ipc::NearbyLeDevice> = serde_json::from_value(shared_radio_scan(&snapshot).unwrap()).unwrap();
        assert_eq!(found.len(), 3);
        let demo =
            Demo { snapshot: Mutex::new(snapshot), answers: Default::default(), events: None, rev: AtomicU64::new(0) };
        let mut rx = demo.call("shared_radio.scan".into(), Some(json!({"seconds": 8})));
        assert!(matches!(rx.try_recv(), Ok(Ok(Value::Array(list))) if list.len() == 3));
    }

    #[test]
    fn demo_settings_set_updates_snapshot_and_emits_event() {
        let snapshot = crate::testing::snapshot();
        let (tx, mut events) = mpsc::unbounded_channel();
        let demo = Demo {
            snapshot: Mutex::new(snapshot.clone()),
            answers: Default::default(),
            events: Some(tx),
            rev: AtomicU64::new(0),
        };
        let mut next = serde_json::from_value::<Snapshot>(snapshot).unwrap().settings;
        next.ui_style = "glass".into();
        next.glass_tone = "cyan".into();
        let mut rx = demo.call("settings.set".into(), Some(json!({ "settings": next })));
        assert!(rx.try_recv().unwrap().is_ok());
        assert_eq!(demo.snapshot.lock().unwrap()["settings"]["glass_tone"], "cyan");
        let HostEvent::Message(msg) = events.try_recv().unwrap() else { panic!("expected event") };
        let ServerMessage::Event { event, .. } = serde_json::from_value(msg).unwrap() else {
            panic!("expected ServerMessage::Event")
        };
        let Event::Settings(s) = *event else { panic!("expected Settings event") };
        assert_eq!(s.glass_tone, "cyan");
    }

    #[test]
    fn dev_snapshot_fixture_is_valid_snapshot() {
        let raw = include_str!("../../../../tools/dev-snapshot.json");
        let parsed: Snapshot = serde_json::from_str(raw).expect("tools/dev-snapshot.json parses as Snapshot");
        assert_eq!(parsed.settings.ui_style, "glass");
        assert_eq!(parsed.settings.glass_backdrop, "acrylic");
        assert_eq!(parsed.settings.glass_tone, "neutral");
    }
}
