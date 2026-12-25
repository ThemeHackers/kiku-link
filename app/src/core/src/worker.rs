//! Multi-Adapter Secondary Streams via isolated `kikulink-core --stream-worker`
//! child processes. Each worker owns one secondary WinUSB Bluetooth adapter and
//! runs an independent `btstack` instance at full bitrate.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::time::Duration;

use bt_hci::capture::HciCapture;
use ipc::{ErrorInfo, Event, Msg, SecondaryStream};
use kikulink_core::{Service, ServiceEvent, ServiceOptions, StreamState, VolumeSync};
use serde::{Deserialize, Serialize};

use crate::state::CoreState;

pub const STREAM_WORKER_ARG: &str = "--stream-worker";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum WorkerCmd {
    Volume { volume: u8 },
    Tune { priority: ipc::ProcessPriority, qos: ipc::PowerQosMode },
    Stop,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WorkerStatus {
    state: String,
    codec: String,
    bitrate_kbps: Option<u32>,
    volume: u8,
    error: Option<String>,
}

struct WorkerEntry {
    info: SecondaryStream,
    req: SecondaryStartRequest,
    tx: mpsc::Sender<WorkerCmd>,
    child: Child,
}

#[derive(Default)]
pub struct WorkerManager {
    next_id: AtomicU64,
    workers: Mutex<HashMap<String, WorkerEntry>>,
    /// Adapters still owned by a worker process that was removed from `workers`
    /// while shutting down; prevents overlapping starts on the same WinUSB device.
    stopping_adapters: Arc<Mutex<Vec<String>>>,
}

impl Drop for WorkerManager {
    fn drop(&mut self) {
        self.shutdown_all_inner();
    }
}

impl WorkerManager {
    pub fn list(&self) -> Vec<SecondaryStream> {
        let mut list: Vec<SecondaryStream> =
            self.workers.lock().unwrap_or_else(|e| e.into_inner()).values().map(|e| e.info.clone()).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }

    pub fn shutdown_all(&self) {
        self.shutdown_all_inner();
    }

    /// Map of active OS worker PIDs to `(stream_id, adapter_id)`.
    pub fn process_map(&self) -> HashMap<u32, (String, String)> {
        self.workers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(id, entry)| (entry.child.id(), (id.clone(), entry.info.adapter_id.clone())))
            .collect()
    }

    /// Adapter instance IDs currently held by non-error or still-exiting secondary workers.
    pub fn active_adapter_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .workers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|e| e.info.state != "error")
            .map(|e| e.info.adapter_id.clone())
            .collect();
        ids.extend(self.stopping_adapters.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned());
        ids
    }

    /// Sends OS priority and QoS power throttling updates to all active workers.
    pub fn tune_all(&self, priority: ipc::ProcessPriority, qos: ipc::PowerQosMode) {
        let guard = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        for entry in guard.values() {
            let _ = entry.tx.send(WorkerCmd::Tune { priority, qos });
        }
    }

    fn shutdown_all_inner(&self) {
        let entries: Vec<WorkerEntry> = {
            let mut guard = self.workers.lock().unwrap_or_else(|e| e.into_inner());
            guard.drain().map(|(_, entry)| entry).collect()
        };
        for entry in &entries {
            let _ = entry.tx.send(WorkerCmd::Stop);
        }
        let deadline = std::time::Instant::now() + Duration::from_millis(300);
        for mut entry in entries {
            let mut exited = false;
            while std::time::Instant::now() < deadline {
                if let Ok(Some(_)) = entry.child.try_wait() {
                    exited = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if !exited {
                let _ = entry.child.kill();
                let _ = entry.child.wait();
            }
        }
    }
}

#[derive(Clone)]
pub struct SecondaryStartRequest {
    pub adapter_id: String,
    pub adapter_name: String,
    pub profile_name: String,
    pub device_address: String,
    pub device_name: String,
    pub codec: String,
    pub match_source: bool,
    pub developer_codecs: bool,
}

impl WorkerManager {
    pub fn start(&self, state: &Arc<CoreState>, req: SecondaryStartRequest) -> Result<SecondaryStream, ErrorInfo> {
        let saved_req = req.clone();
        let SecondaryStartRequest {
            adapter_id,
            adapter_name,
            profile_name,
            device_address,
            device_name,
            codec,
            match_source,
            developer_codecs,
        } = req;
        {
            let mut guard = self.workers.lock().unwrap_or_else(|e| e.into_inner());
            guard.retain(|_, w| !(w.info.adapter_id.eq_ignore_ascii_case(&adapter_id) && w.info.state == "error"));
            let stopping_busy = self
                .stopping_adapters
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&adapter_id));
            if stopping_busy || guard.values().any(|w| w.info.adapter_id.eq_ignore_ascii_case(&adapter_id)) {
                return Err(ErrorInfo {
                    code: "secondary.busy_adapter".into(),
                    message: Msg::new("error.secondary_busy_adapter"),
                });
            }
        }
        let exe = std::env::current_exe().map_err(|e| ErrorInfo {
            code: "secondary.spawn_failed".into(),
            message: Msg { key: "error.secondary_spawn_failed".into(), args: vec![e.to_string()] },
        })?;
        let config_dir = state.config_dir();
        let mut cmd = Command::new(exe);
        cmd.arg(STREAM_WORKER_ARG)
            .arg("--config-dir")
            .arg(&config_dir)
            .arg("--adapter-id")
            .arg(&adapter_id)
            .arg("--profile")
            .arg(&profile_name);
        if kikulink_core::paths::service_mode() {
            cmd.arg(crate::headless::SERVICE_DATA_ARG).arg(&config_dir);
        }
        if match_source {
            cmd.arg("--match-source");
        }
        if developer_codecs {
            cmd.arg("--dev-codecs");
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
        let mut child = cmd.spawn().map_err(|e| ErrorInfo {
            code: "secondary.spawn_failed".into(),
            message: Msg { key: "error.secondary_spawn_failed".into(), args: vec![e.to_string()] },
        })?;
        let proc_settings = state.service.settings();
        let (worker_prio, worker_qos) = crate::processes::effective_audio_tuning(
            proc_settings.process_priority,
            proc_settings.disable_power_throttling,
            proc_settings.dynamic_streaming_boost,
            proc_settings.battery_eco_mode,
            true,
            win_sys::process::on_battery_power(),
        );
        if worker_prio != ipc::ProcessPriority::Normal {
            let _ = win_sys::process::set_priority(child.id(), crate::processes::to_win_priority(worker_prio));
        }
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let id = format!("sec-{}", self.next_id.fetch_add(1, Ordering::Relaxed) + 1);
        let info = SecondaryStream {
            id: id.clone(),
            adapter_id,
            adapter_name,
            profile_name,
            device_address,
            device_name,
            codec,
            state: "connecting".into(),
            volume: 100,
            bitrate_kbps: None,
            error: None,
        };
        let (tx, rx) = mpsc::channel::<WorkerCmd>();
        // Push the active effective tuning immediately instead of relying on
        // the child reading a potentially stale settings.json from disk.
        let _ = tx.send(WorkerCmd::Tune { priority: worker_prio, qos: worker_qos });
        if let Some(mut pipe) = stdin {
            std::thread::Builder::new()
                .name(format!("sec-in-{id}"))
                .spawn(move || {
                    while let Ok(c) = rx.recv() {
                        if let Ok(line) = serde_json::to_string(&c)
                            && (writeln!(pipe, "{line}").is_err() || pipe.flush().is_err())
                        {
                            break;
                        }
                        if matches!(c, WorkerCmd::Stop) {
                            break;
                        }
                    }
                })
                .ok();
        }
        {
            self.workers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id.clone(), WorkerEntry { info: info.clone(), req: saved_req, tx, child });
        }
        let snapshot = self.list();
        state.publish(Event::SecondaryStreams(snapshot));

        if let Some(out) = stdout {
            let weak: Weak<CoreState> = Arc::downgrade(state);
            let id_r = id.clone();
            std::thread::Builder::new()
                .name(format!("sec-out-{id}"))
                .spawn(move || {
                    let reader = BufReader::new(out);
                    for line in reader.lines().map_while(Result::ok) {
                        let Ok(status) = serde_json::from_str::<WorkerStatus>(&line) else { continue };
                        let Some(st) = weak.upgrade() else { break };
                        st.update_secondary_status(
                            &id_r,
                            status.state,
                            status.codec,
                            status.bitrate_kbps,
                            status.volume,
                            status.error,
                        );
                    }
                    if let Some(st) = weak.upgrade() {
                        st.remove_secondary_worker(&id_r);
                    }
                })
                .ok();
        }
        Ok(info)
    }

    pub fn update_status(
        &self,
        id: &str,
        state: String,
        codec: String,
        bitrate_kbps: Option<u32>,
        volume: u8,
        error: Option<String>,
    ) -> Option<Vec<SecondaryStream>> {
        let mut guard = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.get_mut(id)?;
        entry.info.state = state;
        if !codec.is_empty() {
            entry.info.codec = codec;
        }
        entry.info.bitrate_kbps = bitrate_kbps;
        entry.info.volume = volume;
        entry.info.error = error;
        let mut list: Vec<SecondaryStream> = guard.values().map(|e| e.info.clone()).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        Some(list)
    }

    pub fn set_volume(&self, state: &CoreState, id: &str, volume: u8) -> bool {
        let vol = volume.min(100);
        let list = {
            let mut guard = self.workers.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = guard.get_mut(id) else { return false };
            entry.info.volume = vol;
            let _ = entry.tx.send(WorkerCmd::Volume { volume: vol });
            let mut list: Vec<SecondaryStream> = guard.values().map(|e| e.info.clone()).collect();
            list.sort_by(|a, b| a.id.cmp(&b.id));
            list
        };
        state.publish(Event::SecondaryStreams(list));
        true
    }

    pub fn stop(&self, state: &CoreState, id: &str) -> bool {
        let removed = {
            let mut guard = self.workers.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(id)
        };
        let Some(mut entry) = removed else { return false };
        let adapter_id = entry.info.adapter_id.clone();
        self.stopping_adapters.lock().unwrap_or_else(|e| e.into_inner()).push(adapter_id.clone());
        let stopping = Arc::clone(&self.stopping_adapters);
        let _ = entry.tx.send(WorkerCmd::Stop);
        std::thread::spawn(move || {
            let mut exited = false;
            for _ in 0..30 {
                if let Ok(Some(_)) = entry.child.try_wait() {
                    exited = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if !exited {
                let _ = entry.child.kill();
                let _ = entry.child.wait();
            }
            let mut g = stopping.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) = g.iter().position(|a| a.eq_ignore_ascii_case(&adapter_id)) {
                g.remove(pos);
            }
        });
        state.publish(Event::SecondaryStreams(self.list()));
        true
    }

    /// Stops a secondary worker and waits synchronously for its process to exit so the
    /// adapter can be reopened cleanly.
    pub fn stop_and_wait(&self, state: &CoreState, id: &str, timeout: Duration) -> bool {
        let removed = {
            let mut guard = self.workers.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(id)
        };
        let Some(mut entry) = removed else { return false };
        let _ = entry.tx.send(WorkerCmd::Stop);
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if let Ok(Some(_)) = entry.child.try_wait() {
                state.publish(Event::SecondaryStreams(self.list()));
                return true;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = entry.child.kill();
        let _ = entry.child.wait();
        state.publish(Event::SecondaryStreams(self.list()));
        true
    }

    /// Restarts an active secondary worker with its configured adapter and profile.
    pub fn restart(&self, state: &Arc<CoreState>, id: &str) -> Result<SecondaryStream, ErrorInfo> {
        let (req, prev_volume) = {
            let guard = self.workers.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = guard.get(id) else {
                return Err(ErrorInfo {
                    code: "secondary.not_found".into(),
                    message: Msg::new("error.secondary_not_found"),
                });
            };
            (entry.req.clone(), entry.info.volume)
        };
        let _ = self.stop_and_wait(state, id, Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(50));
        let mut started = self.start(state, req)?;
        if prev_volume < 100 {
            let _ = self.set_volume(state, &started.id, prev_volume);
            started.volume = prev_volume;
        }
        Ok(started)
    }

    pub fn remove_finished(&self) -> Vec<SecondaryStream> {
        let mut guard = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        let mut finished = Vec::new();
        for (id, entry) in guard.iter_mut() {
            if let Ok(Some(status)) = entry.child.try_wait() {
                if entry.info.state == "error" {
                    continue;
                }
                if !status.success() {
                    entry.info.state = "error".into();
                    entry.info.error = Some(format!("exited with {status}"));
                } else {
                    finished.push(id.clone());
                }
            }
        }
        for id in finished {
            guard.remove(&id);
        }
        let mut list: Vec<SecondaryStream> = guard.values().map(|e| e.info.clone()).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }
}

fn emit(status: &WorkerStatus) {
    if let Ok(line) = serde_json::to_string(status) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

#[derive(Debug, PartialEq, Eq)]
struct WorkerArgs {
    config_dir: PathBuf,
    adapter_id: String,
    profile_name: String,
    service_data: Option<PathBuf>,
    match_source: bool,
    dev_codecs: bool,
}

fn parse_worker_args(args: &[String]) -> Option<WorkerArgs> {
    let mut config_dir = None;
    let mut adapter_id = None;
    let mut profile_name = None;
    let mut service_data = None;
    let mut match_source = false;
    let mut dev_codecs = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config-dir" => {
                config_dir = args.get(i + 1).map(PathBuf::from);
                i += 2;
            }
            "--adapter-id" => {
                adapter_id = args.get(i + 1).cloned();
                i += 2;
            }
            "--profile" => {
                profile_name = args.get(i + 1).cloned();
                i += 2;
            }
            a if a == crate::headless::SERVICE_DATA_ARG => {
                service_data = args.get(i + 1).map(PathBuf::from);
                i += 2;
            }
            "--match-source" => {
                match_source = true;
                i += 1;
            }
            "--dev-codecs" => {
                dev_codecs = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    Some(WorkerArgs {
        config_dir: config_dir?,
        adapter_id: adapter_id?,
        profile_name: profile_name?,
        service_data,
        match_source,
        dev_codecs,
    })
}

/// Entry point for `kikulink-core.exe --stream-worker`.
pub fn run_worker(args: &[String]) -> i32 {
    let Some(parsed) = parse_worker_args(args) else { return 2 };
    if let Some(svc_dir) = parsed.service_data {
        kikulink_core::paths::set_service_data(svc_dir);
        win_sys::dpapi::use_service_scope();
    }
    let WorkerArgs { config_dir, adapter_id, profile_name, match_source, dev_codecs, .. } = parsed;
    let mut settings = kikulink_core::settings::Settings::load(&config_dir);
    let (init_prio, init_qos) = crate::processes::effective_audio_tuning(
        settings.process_priority,
        settings.disable_power_throttling,
        settings.dynamic_streaming_boost,
        settings.battery_eco_mode,
        true,
        win_sys::process::on_battery_power(),
    );
    crate::processes::apply_self_tuning(init_prio, init_qos);
    let legacy = settings.legacy_max_media_payload();
    let Some(profile) = kikulink_core::profiles::load(&config_dir).into_iter().find(|p| p.name == profile_name) else {
        emit(&WorkerStatus {
            state: "error".into(),
            codec: String::new(),
            bitrate_kbps: None,
            volume: 100,
            error: Some("Profile not found".into()),
        });
        return 1;
    };
    let Ok(mut req) = profile.to_request(legacy) else {
        emit(&WorkerStatus {
            state: "error".into(),
            codec: String::new(),
            bitrate_kbps: None,
            volume: 100,
            error: Some("Invalid Bluetooth address".into()),
        });
        return 1;
    };
    // Secondary streams must not hijack global Windows defaults, mute the
    // speaker, or fight the primary stream's headset mic cable.
    req.mute_output = false;
    req.volume_sync = VolumeSync::Off;
    req.headset_mic = kikulink_core::HeadsetMic::Off;
    req.mic_output = None;
    req.developer_codecs = dev_codecs;
    if let kikulink_core::SourceRequest::VirtualDevice { ref mut auto_switch, .. }
    | kikulink_core::SourceRequest::OutputDevice { ref mut auto_switch, .. } = req.source
    {
        *auto_switch = false;
    }

    settings.hid_host = false;
    settings.shared_radio_enabled = false;
    settings.match_source = match_source;

    let (ev_tx, ev_rx) = mpsc::channel();
    let service = Arc::new(Service::new(
        ServiceOptions { config_dir, hci_tcp: None, capture: HciCapture::new(), afh: None, usb: Default::default() },
        ev_tx,
    ));
    service.set_settings(settings);
    service.set_adapter_override(Some(adapter_id));
    kikulink_core::media_eq::apply(profile.media_eq.enabled.then_some(&profile.media_eq));
    kikulink_core::balance::apply(Some(&profile.channel_balance));
    kikulink_core::volume_ramp::apply(Some(&profile.volume_ramp));
    kikulink_core::volume_ramp::arm_for_connect();
    kikulink_core::ducking::configure(false, 100);

    let stop = Arc::new(AtomicBool::new(false));
    let stop_in = Arc::clone(&stop);
    let volume_state = Arc::new(std::sync::atomic::AtomicU8::new(100));
    let vol_in = Arc::clone(&volume_state);
    let svc_in = Arc::clone(&service);
    std::thread::Builder::new()
        .name("worker-stdin".into())
        .spawn(move || {
            let stdin = std::io::stdin().lock();
            for line in BufReader::new(stdin).lines().map_while(Result::ok) {
                if let Ok(cmd) = serde_json::from_str::<WorkerCmd>(&line) {
                    match cmd {
                        WorkerCmd::Volume { volume } => {
                            let v = volume.min(100);
                            vol_in.store(v, Ordering::Release);
                            kikulink_core::ducking::configure(v < 100, v);
                            kikulink_core::ducking::set_mic_active(v < 100);
                            let avrcp = ((u16::from(v) * 127) / 100) as u8;
                            if let Some(h) = svc_in.host()
                                && (svc_in.le_stream().is_none() || !h.le_request_volume(avrcp))
                            {
                                h.request_volume(avrcp);
                            }
                        }
                        WorkerCmd::Tune { priority, qos } => {
                            crate::processes::apply_self_tuning(priority, qos);
                        }
                        WorkerCmd::Stop => break,
                    }
                }
            }
            stop_in.store(true, Ordering::Release);
        })
        .ok();

    let svc_run = Arc::clone(&service);
    let ticket = service.ticket();
    std::thread::Builder::new()
        .name("worker-stream".into())
        .spawn(move || svc_run.start_streaming_for(req, ticket))
        .ok();

    let mut cur = WorkerStatus {
        state: "connecting".into(),
        codec: profile.codec.clone(),
        bitrate_kbps: None,
        volume: 100,
        error: None,
    };
    emit(&cur);

    let mut started_streaming = false;
    while !stop.load(Ordering::Acquire) {
        match ev_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(ServiceEvent::State(st, msg)) => {
                cur.state = match st {
                    StreamState::Connecting => "connecting".into(),
                    StreamState::Streaming => {
                        started_streaming = true;
                        "streaming".into()
                    }
                    StreamState::Reconnecting => "connecting".into(),
                    StreamState::Idle => {
                        if started_streaming {
                            break;
                        }
                        "connecting".into()
                    }
                    StreamState::Error => {
                        cur.error = Some(msg.key.to_string());
                        "error".into()
                    }
                };
                cur.volume = volume_state.load(Ordering::Acquire);
                emit(&cur);
                if cur.state == "error" {
                    break;
                }
            }
            Ok(ServiceEvent::StreamInfo(info)) => {
                cur.codec = info.codec;
                cur.bitrate_kbps = (info.bitrate_kbps > 0).then_some(info.bitrate_kbps);
                cur.volume = volume_state.load(Ordering::Acquire);
                emit(&cur);
            }
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let v = volume_state.load(Ordering::Acquire);
                if v != cur.volume {
                    cur.volume = v;
                    emit(&cur);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    service.disconnect();
    service.shutdown();
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_protocol_round_trips() {
        let v = WorkerCmd::Volume { volume: 65 };
        let s = serde_json::to_string(&v).unwrap();
        assert_eq!(s, r#"{"cmd":"volume","volume":65}"#);
        let back: WorkerCmd = serde_json::from_str(&s).unwrap();
        assert!(matches!(back, WorkerCmd::Volume { volume: 65 }));
    }

    #[test]
    fn worker_manager_tracks_updates_and_clean_exit() {
        let mgr = WorkerManager::default();
        assert!(mgr.list().is_empty());

        let spawn_exit = |code: &str| -> Child {
            Command::new("cmd")
                .args(["/C", "exit", code])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .unwrap()
        };

        let mk_info = |id: &str| SecondaryStream {
            id: id.into(),
            adapter_id: format!("usb-{id}"),
            adapter_name: "Adapter".into(),
            profile_name: "Headphones".into(),
            device_address: "AA:BB:CC:DD:EE:FF".into(),
            device_name: "Buds".into(),
            codec: "LDAC".into(),
            state: "connecting".into(),
            volume: 100,
            bitrate_kbps: None,
            error: None,
        };

        let mk_req = |id: &str| SecondaryStartRequest {
            adapter_id: format!("usb-{id}"),
            adapter_name: "Adapter".into(),
            profile_name: "Headphones".into(),
            device_address: "AA:BB:CC:DD:EE:FF".into(),
            device_name: "Buds".into(),
            codec: "LDAC".into(),
            match_source: false,
            developer_codecs: false,
        };

        let (tx1, _rx1) = mpsc::channel();
        let (tx2, _rx2) = mpsc::channel();
        {
            let mut g = mgr.workers.lock().unwrap();
            g.insert(
                "sec-2".into(),
                WorkerEntry { info: mk_info("sec-2"), req: mk_req("sec-2"), tx: tx2, child: spawn_exit("1") },
            );
            g.insert(
                "sec-1".into(),
                WorkerEntry { info: mk_info("sec-1"), req: mk_req("sec-1"), tx: tx1, child: spawn_exit("0") },
            );
        }

        // list() stays sorted by id and active_adapter_ids() tracks both workers.
        let listed = mgr.list();
        assert_eq!(listed.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["sec-1", "sec-2"]);
        let mut active = mgr.active_adapter_ids();
        active.sort();
        assert_eq!(active, vec!["usb-sec-1", "usb-sec-2"]);

        // update_status() keeps existing codec when new codec string is empty.
        let updated = mgr.update_status("sec-1", "streaming".into(), String::new(), Some(990), 80, None).unwrap();
        let sec1 = updated.iter().find(|s| s.id == "sec-1").unwrap();
        assert_eq!(sec1.codec, "LDAC");
        assert_eq!(sec1.bitrate_kbps, Some(990));
        assert_eq!(sec1.volume, 80);

        // Wait briefly for both trivial cmd processes to finish before remove_finished().
        for _ in 0..40 {
            let done = {
                let mut g = mgr.workers.lock().unwrap();
                g.values_mut().all(|e| matches!(e.child.try_wait(), Ok(Some(_))))
            };
            if done {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        let after = mgr.remove_finished();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].id, "sec-2");
        assert_eq!(after[0].state, "error");
        assert!(after[0].error.as_deref().is_some_and(|e| e.starts_with("exited with ")));
        // Error workers no longer hold an active adapter slot.
        assert!(mgr.active_adapter_ids().is_empty());
    }

    #[test]
    fn parse_worker_args_handles_service_data_and_flag_shaped_values() {
        let args: Vec<String> = [
            "--config-dir",
            r"C:\ProgramData\KikuLink",
            "--adapter-id",
            "--match-source",
            "--profile",
            "--dev-codecs",
            "--service-data",
            r"C:\ProgramData\KikuLink",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed = parse_worker_args(&args).unwrap();
        assert_eq!(parsed.adapter_id, "--match-source");
        assert_eq!(parsed.profile_name, "--dev-codecs");
        assert_eq!(parsed.service_data, Some(PathBuf::from(r"C:\ProgramData\KikuLink")));
        assert!(!parsed.match_source);
        assert!(!parsed.dev_codecs);
    }
}
