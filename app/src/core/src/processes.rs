//! Live inventory and management of KikuLink's own Windows processes and OS
//! scheduling / power-throttling preferences.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ipc::{
    AppProcessInfo, AppProcessesReport, ErrorInfo, Msg, PowerQosMode, ProcessCleanupResult, ProcessPriority,
    ProcessRole, ServiceStatusInfo,
};
use kikulink_core::paths;
use win_sys::process::{PriorityClass, ProcessDetails};
use win_sys::service_query::{ServiceDetail, ServiceRunState};

use crate::state::CoreState;

/// Executables that belong to KikuLink and are safe to inspect or manage.
pub const KIKULINK_EXES: &[&str] = &["kikulink-core.exe", "kikulink.exe", "kikulink-driver.exe", "kikulink-island.exe"];

const TERMINATE_WAIT_MS: u32 = 2000;

/// Converts an IPC [`ProcessPriority`] into the Win32 priority class.
pub fn to_win_priority(priority: ProcessPriority) -> PriorityClass {
    match priority {
        ProcessPriority::BelowNormal => PriorityClass::BelowNormal,
        ProcessPriority::Normal => PriorityClass::Normal,
        ProcessPriority::AboveNormal => PriorityClass::AboveNormal,
        ProcessPriority::High | ProcessPriority::Realtime => PriorityClass::High,
    }
}

/// Converts a Win32 [`PriorityClass`] back into an IPC [`ProcessPriority`].
pub fn from_win_priority(priority: PriorityClass) -> ProcessPriority {
    match priority {
        PriorityClass::BelowNormal => ProcessPriority::BelowNormal,
        PriorityClass::Normal => ProcessPriority::Normal,
        PriorityClass::AboveNormal => ProcessPriority::AboveNormal,
        PriorityClass::High => ProcessPriority::High,
    }
}

/// Effective OS scheduling priority and power-throttling mode for audio processes
/// (`core`, `stream-worker`, `session-agent`).
///
/// Active audio streams never get forced into EcoQoS: battery savings and idle
/// relaxation only apply while no stream is connecting, streaming, or reconnecting.
pub fn effective_audio_tuning(
    process_priority: ProcessPriority,
    disable_power_throttling: bool,
    dynamic_streaming_boost: bool,
    battery_eco_mode: bool,
    streaming_active: bool,
    on_battery: bool,
) -> (ProcessPriority, PowerQosMode) {
    if battery_eco_mode && on_battery && !streaming_active {
        return (ProcessPriority::BelowNormal, PowerQosMode::EcoQos);
    }
    if dynamic_streaming_boost && !streaming_active {
        let idle_prio = match process_priority {
            ProcessPriority::BelowNormal => ProcessPriority::BelowNormal,
            _ => ProcessPriority::Normal,
        };
        return (idle_prio, PowerQosMode::Default);
    }
    let qos = if disable_power_throttling { PowerQosMode::FullSpeed } else { PowerQosMode::Default };
    (process_priority, qos)
}

/// Applies OS scheduling priority and power throttling mode to the current process.
pub fn apply_self_tuning(priority: ProcessPriority, qos: PowerQosMode) {
    if let Err(e) = win_sys::process::set_current_priority(to_win_priority(priority)) {
        tracing::warn!("process priority: {e}");
    }
    let res = match qos {
        PowerQosMode::FullSpeed => win_sys::qos::run_at_full_speed(),
        PowerQosMode::Default => win_sys::qos::restore_default_throttling(),
        PowerQosMode::EcoQos => win_sys::qos::enable_eco_qos(),
    };
    if let Err(e) = res {
        tracing::warn!("power throttling ({qos:?}): {e}");
    }
}

#[derive(Default)]
struct AppliedTuning {
    core: Option<(ProcessPriority, PowerQosMode)>,
    workers: Option<(ProcessPriority, PowerQosMode)>,
    agent: Option<(u32, ProcessPriority, PowerQosMode)>,
}

static APPLIED_TUNING: Mutex<AppliedTuning> = Mutex::new(AppliedTuning { core: None, workers: None, agent: None });

/// Computes and applies effective tuning across the core, live stream workers,
/// and the connected session agent. When `force` is false, unchanged targets
/// are skipped so periodic battery polling costs essentially nothing.
pub fn apply_effective_tuning(state: &CoreState, force: bool) {
    let settings = state.service.settings();
    let streaming_active = state.with_snapshot(|s| {
        matches!(
            s.stream.state,
            ipc::StreamState::Connecting | ipc::StreamState::Streaming | ipc::StreamState::Reconnecting
        )
    });
    let on_battery = win_sys::process::on_battery_power();
    let (core_prio, core_qos) = effective_audio_tuning(
        settings.process_priority,
        settings.disable_power_throttling,
        settings.dynamic_streaming_boost,
        settings.battery_eco_mode,
        streaming_active,
        on_battery,
    );
    // Stream workers only exist while actively streaming audio.
    let (worker_prio, worker_qos) = effective_audio_tuning(
        settings.process_priority,
        settings.disable_power_throttling,
        settings.dynamic_streaming_boost,
        settings.battery_eco_mode,
        true,
        on_battery,
    );
    let agent_pid = session_host::hub().and_then(|h| h.agent()).map(|a| a.pid);

    let (need_core, need_workers, need_agent) = {
        let mut last = APPLIED_TUNING.lock().unwrap_or_else(|e| e.into_inner());
        let core_target = (core_prio, core_qos);
        let worker_target = (worker_prio, worker_qos);
        let need_core = force || last.core != Some(core_target);
        let need_workers = force || last.workers != Some(worker_target);
        let need_agent = agent_pid.map(|pid| force || last.agent != Some((pid, core_prio, core_qos))).unwrap_or(false);
        if need_core {
            last.core = Some(core_target);
        }
        if need_workers {
            last.workers = Some(worker_target);
        }
        if agent_pid.is_none() {
            last.agent = None;
        }
        (need_core, need_workers, need_agent)
    };

    if need_core {
        tracing::debug!(
            "tuning: core -> priority={core_prio:?} qos={core_qos:?} (streaming={streaming_active}, battery={on_battery})"
        );
        apply_self_tuning(core_prio, core_qos);
    }
    if need_workers {
        state.workers.tune_all(worker_prio, worker_qos);
        let win_prio = to_win_priority(worker_prio);
        for pid in state.workers.process_map().keys().copied() {
            if let Err(e) = win_sys::process::set_priority(pid, win_prio) {
                tracing::debug!("worker {pid} priority update skipped: {e}");
            }
        }
    }
    if need_agent && let Some(pid) = agent_pid {
        // Off the caller's thread so settings.set, stream transitions, and the
        // hub's connect callback never block waiting for the agent pipe.
        let _ =
            std::thread::Builder::new().name("agent-tuning".into()).spawn(move || {
                match session_host::tuning::apply(core_prio, core_qos) {
                    Ok(()) => {
                        let mut last = APPLIED_TUNING.lock().unwrap_or_else(|e| e.into_inner());
                        last.agent = Some((pid, core_prio, core_qos));
                        tracing::debug!("tuning: agent {pid} -> priority={core_prio:?} qos={core_qos:?}");
                    }
                    Err(e) => tracing::debug!("tuning: agent {pid} skipped: {e}"),
                }
            });
    }
}

/// Applies effective tuning when the caller knows settings just changed or a
/// worker/agent target needs a fresh push.
pub fn apply_process_tuning(state: &CoreState) {
    apply_effective_tuning(state, true);
}

/// Reads the current Windows Service state of `KikuLink`.
pub fn service_status_info() -> ServiceStatusInfo {
    let running_as_service = paths::service_mode();
    let name = ipc::access::SERVICE_NAME.to_string();
    match win_sys::service_query::query_detail(ipc::access::SERVICE_NAME) {
        Ok(ServiceDetail::Found { command_line, state, pid }) => {
            detail_to_status(command_line, state, pid, running_as_service, name)
        }
        Ok(ServiceDetail::NotInstalled) => ServiceStatusInfo {
            installed: false,
            state: "not_installed".into(),
            pid: None,
            start_type: "none".into(),
            service_name: name,
            binary_path: None,
            running_as_service,
        },
        Ok(ServiceDetail::Denied) => ServiceStatusInfo {
            installed: true,
            state: "unknown".into(),
            pid: None,
            start_type: "unknown".into(),
            service_name: name,
            binary_path: None,
            running_as_service,
        },
        Err(e) => {
            tracing::debug!("service query_detail failed: {e}");
            ServiceStatusInfo {
                installed: false,
                state: "unknown".into(),
                pid: None,
                start_type: "unknown".into(),
                service_name: name,
                binary_path: None,
                running_as_service,
            }
        }
    }
}

fn detail_to_status(
    command_line: String,
    run_state: ServiceRunState,
    pid: Option<u32>,
    running_as_service: bool,
    service_name: String,
) -> ServiceStatusInfo {
    let state = match run_state {
        ServiceRunState::Stopped => "stopped",
        ServiceRunState::StartPending => "start_pending",
        ServiceRunState::StopPending => "stop_pending",
        ServiceRunState::Running => "running",
        ServiceRunState::Other => "unknown",
    };
    ServiceStatusInfo {
        installed: true,
        state: state.into(),
        pid,
        start_type: "auto".into(),
        service_name,
        binary_path: (!command_line.is_empty()).then_some(command_line),
        running_as_service,
    }
}

/// Stateful sampler computing per-process CPU % across successive snapshots.
#[derive(Default)]
pub struct ProcessTracker {
    prev: Mutex<Option<CpuSample>>,
}

struct CpuSample {
    at: Instant,
    cpu_ns_by_key: HashMap<(u32, Option<u64>), u64>,
}

/// Context needed to classify raw OS process snapshots into KikuLink roles.
pub(crate) struct ClassifyCtx {
    pub core_pid: u32,
    pub service_mode: bool,
    pub service: ServiceStatusInfo,
    pub agent_pid: Option<u32>,
    pub workers: HashMap<u32, (String, String)>,
    pub instance_suffix: String,
}

/// The window processes (kikulink.exe) in one raw snapshot: whether one is
/// live, and its executable directories and logon sessions. Distinguishes an
/// adopted island (see `classify_process`) from a leftover pill.
struct UiPresence {
    live: bool,
    dirs: Vec<String>,
    sessions: Vec<u32>,
}

impl UiPresence {
    fn from_snapshot(raw: &[ProcessDetails]) -> UiPresence {
        let mut presence = UiPresence { live: false, dirs: Vec::new(), sessions: Vec::new() };
        for p in raw.iter().filter(|p| p.exe.eq_ignore_ascii_case("kikulink.exe")) {
            presence.live = true;
            if let Some(dir) = p.image_path.as_deref().and_then(|path| std::path::Path::new(path).parent()) {
                presence.dirs.push(dir.to_string_lossy().into_owned());
            }
            if let Some(session) = p.session_id {
                presence.sessions.push(session);
            }
        }
        presence
    }
}

impl ProcessTracker {
    /// Captures a live [`AppProcessesReport`] across all KikuLink processes.
    pub fn inspect(&self, state: &CoreState) -> AppProcessesReport {
        let now = Instant::now();
        let now_unix_ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let raw = match win_sys::process::inspect_processes(KIKULINK_EXES) {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!("process snapshot failed: {e}");
                Vec::new()
            }
        };
        let ctx = current_ctx(state);
        self.build_report(now, now_unix_ms, raw, &ctx)
    }

    pub(crate) fn build_report(
        &self,
        now: Instant,
        now_unix_ms: u64,
        raw: Vec<ProcessDetails>,
        ctx: &ClassifyCtx,
    ) -> AppProcessesReport {
        let logical_cpus = std::thread::available_parallelism().map(NonZeroUsize::get).unwrap_or(1) as f64;
        let live_pids: HashSet<u32> = raw.iter().map(|p| p.pid).collect();

        let mut next_cpu = HashMap::with_capacity(raw.len());
        for p in &raw {
            if let Some(ns) = p.cpu_time_ns {
                next_cpu.insert((p.pid, p.created_unix_ms), ns);
            }
        }

        let mut guard = self.prev.lock().unwrap_or_else(|e| e.into_inner());
        let prev = guard.take();
        *guard = Some(CpuSample { at: now, cpu_ns_by_key: next_cpu });
        drop(guard);

        let elapsed_ns = prev
            .as_ref()
            .map(|s| now.saturating_duration_since(s.at).as_nanos() as f64)
            .filter(|dt| *dt >= 100_000_000.0);

        let mut total_ws = 0u64;
        let mut total_cpu = 0.0f64;
        let mut orphan_count = 0u32;

        // The window process' presence in this snapshot, for telling an
        // adopted island from a leftover pill (see UiPresence)
        let ui = UiPresence::from_snapshot(&raw);

        let mut processes: Vec<AppProcessInfo> = raw
            .into_iter()
            .map(|p| {
                let cpu_percent = match (elapsed_ns, p.cpu_time_ns, prev.as_ref()) {
                    (Some(dt), Some(cur), Some(sample)) => {
                        sample.cpu_ns_by_key.get(&(p.pid, p.created_unix_ms)).map(|prev_ns| {
                            let pct = (cur.saturating_sub(*prev_ns) as f64 / (dt * logical_cpus)) * 100.0;
                            (pct.clamp(0.0, 100.0) * 10.0).round() / 10.0
                        })
                    }
                    _ => None,
                };
                if let Some(ws) = p.working_set_bytes {
                    total_ws = total_ws.saturating_add(ws);
                }
                if let Some(cpu) = cpu_percent {
                    total_cpu += cpu;
                }
                let info = to_app_process_info(p, cpu_percent, now_unix_ms, &live_pids, ctx, &ui);
                if info.is_orphan {
                    orphan_count = orphan_count.saturating_add(1);
                }
                info
            })
            .collect();

        processes.sort_by_key(|p| (role_sort_key(p.role), p.pid));

        AppProcessesReport {
            timestamp_ms: now_unix_ms,
            core_pid: ctx.core_pid,
            service_mode: ctx.service_mode,
            service: ctx.service.clone(),
            processes,
            total_working_set_bytes: total_ws,
            total_cpu_percent: (total_cpu * 10.0).round() / 10.0,
            orphan_count,
        }
    }
}

fn current_ctx(state: &CoreState) -> ClassifyCtx {
    ClassifyCtx {
        core_pid: std::process::id(),
        service_mode: paths::service_mode(),
        service: service_status_info(),
        agent_pid: session_host::hub().and_then(|h| h.agent()).map(|a| a.pid),
        workers: state.workers.process_map(),
        instance_suffix: ipc::instance_suffix(),
    }
}

/// Terminates `pid` through a pinned process handle only after verifying its
/// executable filename still matches `expected_exe` (closing the PID-reuse window).
fn terminate_verified_process(pid: u32, expected_exe: &str, wait_ms: u32) -> std::io::Result<()> {
    let Some(watch) = win_sys::process::ProcessWatch::open_terminable(pid) else {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "process no longer accessible"));
    };
    let Some(image) = watch.image_path() else {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "cannot verify image path"));
    };
    let actual_exe = std::path::Path::new(&image).file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !actual_exe.eq_ignore_ascii_case(expected_exe) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "PID reused by a different executable"));
    }
    watch.terminate(wait_ms)
}

/// Terminates all currently orphaned KikuLink processes (never primary core/service/UI).
pub fn cleanup_orphans(state: &CoreState) -> ProcessCleanupResult {
    let report = state.processes.inspect(state);
    let mut terminated_pids = Vec::new();
    let mut failed_pids = Vec::new();
    for proc_info in report.processes {
        if !proc_info.is_orphan || !proc_info.can_terminate {
            continue;
        }
        match terminate_verified_process(proc_info.pid, &proc_info.exe_name, TERMINATE_WAIT_MS) {
            Ok(()) => {
                tracing::info!("process manager: terminated orphan {} (pid {})", proc_info.exe_name, proc_info.pid);
                terminated_pids.push(proc_info.pid);
            }
            Err(e) => {
                tracing::warn!(
                    "process manager: failed to terminate orphan {} (pid {}): {e}",
                    proc_info.exe_name,
                    proc_info.pid
                );
                failed_pids.push(proc_info.pid);
            }
        }
    }
    ProcessCleanupResult { terminated_pids, failed_pids }
}

/// Safely terminates a non-primary KikuLink process by PID after re-verifying it is
/// a KikuLink process that is allowed to be terminated.
pub fn terminate_process(state: &CoreState, pid: u32) -> Result<ProcessCleanupResult, ErrorInfo> {
    let report = state.processes.inspect(state);
    let Some(target) = report.processes.into_iter().find(|p| p.pid == pid) else {
        return Err(ErrorInfo { code: "process.not_found".into(), message: Msg::new("error.process_not_found") });
    };
    if !target.can_terminate || target.is_primary {
        return Err(ErrorInfo { code: "process.protected".into(), message: Msg::new("error.process_protected") });
    }
    if let Some(worker_id) = target.worker_id.as_deref()
        && state.workers.stop_and_wait(state, worker_id, std::time::Duration::from_millis(1200))
    {
        return Ok(ProcessCleanupResult { terminated_pids: vec![pid], failed_pids: Vec::new() });
    }
    match terminate_verified_process(pid, &target.exe_name, TERMINATE_WAIT_MS) {
        Ok(()) => {
            tracing::info!("process manager: terminated {} (pid {})", target.exe_name, pid);
            Ok(ProcessCleanupResult { terminated_pids: vec![pid], failed_pids: Vec::new() })
        }
        Err(e) => {
            tracing::warn!("process manager: terminate {} (pid {}) failed: {e}", target.exe_name, pid);
            Ok(ProcessCleanupResult { terminated_pids: Vec::new(), failed_pids: vec![pid] })
        }
    }
}

fn role_sort_key(role: ProcessRole) -> u8 {
    match role {
        ProcessRole::CoreService => 0,
        ProcessRole::Core => 1,
        ProcessRole::Ui => 2,
        ProcessRole::Island => 3,
        ProcessRole::StreamWorker => 4,
        ProcessRole::SessionAgent => 5,
        ProcessRole::HidGuard => 6,
        ProcessRole::InputHelper => 7,
        ProcessRole::RequestHelper => 8,
        ProcessRole::ServiceSetup => 9,
        ProcessRole::Orphan => 10,
    }
}

struct Classification {
    role: ProcessRole,
    is_primary: bool,
    is_orphan: bool,
    can_terminate: bool,
    can_restart: bool,
    worker_id: Option<String>,
    adapter_id: Option<String>,
}

fn to_app_process_info(
    raw: ProcessDetails,
    cpu_percent: Option<f64>,
    now_unix_ms: u64,
    live_pids: &HashSet<u32>,
    ctx: &ClassifyCtx,
    ui: &UiPresence,
) -> AppProcessInfo {
    let class = classify_process(&raw, live_pids, ctx, ui);
    let summary = args_summary(&raw.exe, raw.command_line.as_deref());
    let uptime_secs = raw.created_unix_ms.map(|c| now_unix_ms.saturating_sub(c) / 1000);
    let power_throttling_disabled = raw.power_throttling.map(|(c, s)| win_sys::qos::is_throttling_disabled(c, s));
    let power_throttling_eco_qos = raw.power_throttling.map(|(c, s)| win_sys::qos::is_throttling_forced(c, s));
    AppProcessInfo {
        pid: raw.pid,
        parent_pid: raw.parent_pid,
        exe_name: raw.exe,
        role: class.role,
        is_primary: class.is_primary,
        is_orphan: class.is_orphan,
        can_terminate: class.can_terminate,
        can_restart: class.can_restart,
        worker_id: class.worker_id,
        adapter_id: class.adapter_id,
        session_id: raw.session_id,
        threads: raw.threads,
        working_set_bytes: raw.working_set_bytes,
        private_bytes: raw.private_bytes,
        cpu_percent,
        cpu_time_ms: raw.cpu_time_ns.map(|ns| ns / 1_000_000),
        uptime_secs,
        priority: raw.priority.map(from_win_priority),
        power_throttling_disabled,
        power_throttling_eco_qos,
        image_path: raw.image_path,
        args_summary: summary,
    }
}

fn classify_process(
    raw: &ProcessDetails,
    live_pids: &HashSet<u32>,
    ctx: &ClassifyCtx,
    ui: &UiPresence,
) -> Classification {
    let cmd = raw.command_line.as_deref();
    if raw.pid == ctx.core_pid {
        return Classification {
            role: if ctx.service_mode { ProcessRole::CoreService } else { ProcessRole::Core },
            is_primary: true,
            is_orphan: false,
            can_terminate: false,
            can_restart: !ctx.service_mode,
            worker_id: None,
            adapter_id: None,
        };
    }
    if ctx.service.pid == Some(raw.pid) {
        return Classification {
            role: ProcessRole::CoreService,
            is_primary: true,
            is_orphan: false,
            can_terminate: false,
            can_restart: false,
            worker_id: None,
            adapter_id: None,
        };
    }
    if raw.exe.eq_ignore_ascii_case("kikulink.exe") {
        return Classification {
            role: ProcessRole::Ui,
            is_primary: true,
            is_orphan: false,
            can_terminate: false,
            can_restart: true,
            worker_id: None,
            adapter_id: None,
        };
    }
    if raw.exe.eq_ignore_ascii_case("kikulink-island.exe") {
        // The island is spawned detached by the window process (no --parent:
        // its life follows its own core connection, and the next window
        // launch adopts the running one beside its executable in its logon
        // session — ui::island_supervisor). Its OS parent is that long-gone
        // first spawner, so a dead parent alone does not make it a leftover:
        // it is managed while this install's window process lives in its
        // session (beside that window's executable), or while no window
        // process is up at all in a user session (left running on exit for
        // the next launch to adopt). Only an island of another session or
        // of another install's folder is a leftover pill to clean up.
        let parent_alive = live_pids.contains(&raw.parent_pid);
        let same_session = raw.session_id.is_some_and(|s| ui.sessions.contains(&s));
        let same_dir = raw.image_path.as_deref().is_some_and(|path| {
            std::path::Path::new(path)
                .parent()
                .is_some_and(|d| ui.dirs.iter().any(|dir| d.to_string_lossy().eq_ignore_ascii_case(dir)))
        });
        let adopted = same_session && (ui.dirs.is_empty() || same_dir);
        let left_running = !ui.live && raw.session_id.is_some_and(|s| s != 0);
        let managed = parent_alive || adopted || left_running;
        return Classification {
            role: if managed { ProcessRole::Island } else { ProcessRole::Orphan },
            is_primary: false,
            is_orphan: !managed,
            can_terminate: !managed,
            // Restarting goes through the window process' supervisor, so it
            // needs a live window process to do it
            can_restart: managed && ui.live,
            worker_id: None,
            adapter_id: None,
        };
    }
    if raw.exe.eq_ignore_ascii_case("kikulink-driver.exe") {
        let has_live_parent = live_pids.contains(&raw.parent_pid);
        return Classification {
            role: if has_live_parent { ProcessRole::RequestHelper } else { ProcessRole::Orphan },
            is_primary: false,
            is_orphan: !has_live_parent,
            can_terminate: !has_live_parent,
            can_restart: false,
            worker_id: None,
            adapter_id: None,
        };
    }

    if let Some((worker_id, adapter_id)) = ctx.workers.get(&raw.pid) {
        return Classification {
            role: ProcessRole::StreamWorker,
            is_primary: false,
            is_orphan: false,
            can_terminate: true,
            can_restart: true,
            worker_id: Some(worker_id.clone()),
            adapter_id: Some(adapter_id.clone()),
        };
    }

    if has_flag(cmd, "--stream-worker") {
        return Classification {
            role: ProcessRole::Orphan,
            is_primary: false,
            is_orphan: true,
            can_terminate: true,
            can_restart: false,
            worker_id: None,
            adapter_id: flag_value(cmd, "--adapter-id"),
        };
    }

    if has_flag(cmd, "--service-setup") {
        return Classification {
            role: ProcessRole::ServiceSetup,
            is_primary: false,
            is_orphan: false,
            can_terminate: false,
            can_restart: false,
            worker_id: None,
            adapter_id: None,
        };
    }

    if has_flag(cmd, "--agent") {
        let active_agent = ctx.agent_pid == Some(raw.pid) || (ctx.service_mode && raw.parent_pid == ctx.core_pid);
        return Classification {
            role: if active_agent { ProcessRole::SessionAgent } else { ProcessRole::Orphan },
            // The service keeps one agent for the signed-in session and starts
            // a new one the moment it goes. It also runs the UAC helper there,
            // so closing it cuts the reply of its own elevated request (the UI
            // saw ipc.admin_failed while the agent was in fact replaced).
            is_primary: active_agent,
            is_orphan: !active_agent,
            can_terminate: !active_agent,
            can_restart: false,
            worker_id: None,
            adapter_id: None,
        };
    }

    if has_flag(cmd, "--hid-guard") {
        let parent_alive = raw.parent_pid == ctx.core_pid || live_pids.contains(&raw.parent_pid);
        return Classification {
            role: if parent_alive { ProcessRole::HidGuard } else { ProcessRole::Orphan },
            is_primary: false,
            is_orphan: !parent_alive,
            can_terminate: true,
            can_restart: false,
            worker_id: None,
            adapter_id: None,
        };
    }

    if has_flag(cmd, "--input-helper") {
        let parent_alive = raw.parent_pid == ctx.core_pid || live_pids.contains(&raw.parent_pid);
        return Classification {
            role: if parent_alive { ProcessRole::InputHelper } else { ProcessRole::Orphan },
            is_primary: false,
            is_orphan: !parent_alive,
            can_terminate: true,
            can_restart: false,
            worker_id: None,
            adapter_id: None,
        };
    }

    if has_flag(cmd, "--request") || has_flag(cmd, "--cli") || has_flag(cmd, "--quit") || has_flag(cmd, "--resync") {
        return Classification {
            role: ProcessRole::RequestHelper,
            is_primary: false,
            is_orphan: false,
            can_terminate: true,
            can_restart: false,
            worker_id: None,
            adapter_id: None,
        };
    }

    if has_flag(cmd, "--service") {
        // Guard against misclassifying a starting/stopping Windows service while SCM hasn't published its PID.
        let orphan = !ctx.service.installed || ctx.service.pid.is_some_and(|sp| sp != raw.pid);
        return Classification {
            role: if orphan { ProcessRole::Orphan } else { ProcessRole::CoreService },
            is_primary: !orphan,
            is_orphan: orphan,
            can_terminate: orphan,
            can_restart: false,
            worker_id: None,
            adapter_id: None,
        };
    }

    // Leave isolated test instances alone so unrelated dev/smoke runs aren't killed as orphans.
    if ctx.instance_suffix.is_empty() && has_flag(cmd, "--test-instance") {
        return Classification {
            role: ProcessRole::Core,
            is_primary: false,
            is_orphan: false,
            can_terminate: false,
            can_restart: false,
            worker_id: None,
            adapter_id: None,
        };
    }

    Classification {
        role: ProcessRole::Orphan,
        is_primary: false,
        is_orphan: true,
        can_terminate: true,
        can_restart: false,
        worker_id: None,
        adapter_id: None,
    }
}

/// Tokenizes a Windows command line respecting double-quoted arguments.
fn split_cmd_args(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    for ch in cmd.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    out.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            c => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        out.push(cur);
    }
    out
}

fn has_flag(cmd: Option<&str>, flag: &str) -> bool {
    let Some(cmd) = cmd else { return false };
    split_cmd_args(cmd).into_iter().skip(1).any(|a| a == flag)
}

fn flag_value(cmd: Option<&str>, flag: &str) -> Option<String> {
    let cmd = cmd?;
    let args = split_cmd_args(cmd);
    let idx = args.iter().skip(1).position(|a| a == flag)? + 1;
    args.get(idx + 1).cloned()
}

/// Builds a compact, readable summary of process arguments without the binary path.
pub fn args_summary(_exe_name: &str, cmd: Option<&str>) -> Option<String> {
    let cmd = cmd?;
    let args = split_cmd_args(cmd);
    if args.len() <= 1 {
        return None;
    }
    let mut parts = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if matches!(a.as_str(), "--config-dir" | "--service-data") {
            parts.push(format!("{a} <dir>"));
            i += 2;
            continue;
        }
        if matches!(a.as_str(), "--request" | "--ticket") {
            parts.push(format!("{a} <redacted>"));
            i += 2;
            continue;
        }
        parts.push(a.clone());
        i += 1;
    }
    let joined = parts.join(" ");
    if joined.is_empty() {
        return None;
    }
    let max = 140;
    if joined.chars().count() <= max {
        Some(joined)
    } else {
        let truncated: String = joined.chars().take(max - 3).collect();
        Some(format!("{truncated}..."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_proc(pid: u32, parent_pid: u32, exe: &str, cmd: Option<&str>) -> ProcessDetails {
        ProcessDetails {
            pid,
            parent_pid,
            exe: exe.into(),
            threads: 4,
            session_id: Some(1),
            image_path: Some(format!(r"C:\Program Files\KikuLink\{exe}")),
            command_line: cmd.map(str::to_string),
            working_set_bytes: Some(20 * 1024 * 1024),
            private_bytes: Some(12 * 1024 * 1024),
            cpu_time_ns: Some(500_000_000),
            created_unix_ms: Some(1_700_000_000_000),
            priority: Some(PriorityClass::Normal),
            power_throttling: Some((1, 0)),
            elevated: Some(false),
        }
    }

    fn base_ctx() -> ClassifyCtx {
        ClassifyCtx {
            core_pid: 100,
            service_mode: false,
            service: ServiceStatusInfo::default(),
            agent_pid: None,
            workers: HashMap::from([(200, ("sec-1".into(), "USB\\VID_0A12".into()))]),
            instance_suffix: String::new(),
        }
    }

    #[test]
    fn classifies_primary_workers_helpers_and_orphans() {
        let ctx = base_ctx();
        let raw = vec![
            raw_proc(100, 10, "kikulink-core.exe", Some(r#""C:\KikuLink\kikulink-core.exe" --background"#)),
            raw_proc(101, 100, "kikulink.exe", Some(r#""C:\KikuLink\kikulink.exe""#)),
            raw_proc(
                200,
                100,
                "kikulink-core.exe",
                Some(r#""C:\KikuLink\kikulink-core.exe" --stream-worker --adapter-id USB\1 --profile XM5"#),
            ),
            raw_proc(
                201,
                9999,
                "kikulink-core.exe",
                Some(r#""C:\KikuLink\kikulink-core.exe" --stream-worker --adapter-id USB\2 --profile PX8"#),
            ),
            raw_proc(202, 100, "kikulink-core.exe", Some(r#""C:\KikuLink\kikulink-core.exe" --hid-guard"#)),
            raw_proc(203, 1, "kikulink-core.exe", Some(r#""C:\KikuLink\kikulink-core.exe" --agent"#)),
            raw_proc(204, 1, "kikulink-core.exe", Some(r#""C:\KikuLink\kikulink-core.exe" --service-setup update"#)),
            raw_proc(205, 1, "kikulink-core.exe", Some(r#""C:\KikuLink\kikulink-core.exe" --background"#)),
            raw_proc(206, 101, "kikulink-island.exe", Some(r#""C:\KikuLink\kikulink-island.exe" --parent 101"#)),
            raw_proc(207, 9999, "kikulink-island.exe", Some(r#""C:\KikuLink\kikulink-island.exe" --parent 9999"#)),
        ];
        let tracker = ProcessTracker::default();
        let report = tracker.build_report(Instant::now(), 1_700_000_060_000, raw, &ctx);

        assert_eq!(report.orphan_count, 3);
        let by_pid: HashMap<u32, AppProcessInfo> = report.processes.into_iter().map(|p| (p.pid, p)).collect();

        assert_eq!(by_pid[&100].role, ProcessRole::Core);
        assert!(by_pid[&100].is_primary && !by_pid[&100].can_terminate && by_pid[&100].can_restart);
        // The fixture's (control, state) = (1, 0): throttling opted out of,
        // EcoQoS not forced
        assert_eq!(by_pid[&100].power_throttling_disabled, Some(true));
        assert_eq!(by_pid[&100].power_throttling_eco_qos, Some(false));
        assert_eq!(by_pid[&101].role, ProcessRole::Ui);
        assert!(by_pid[&101].can_restart && !by_pid[&101].can_terminate);

        assert_eq!(by_pid[&200].role, ProcessRole::StreamWorker);
        assert!(!by_pid[&200].is_orphan && by_pid[&200].can_restart && by_pid[&200].can_terminate);
        assert_eq!(by_pid[&200].worker_id.as_deref(), Some("sec-1"));

        // Untracked stream worker, unparented agent, and extra background core are flagged as orphans.
        assert_eq!(by_pid[&201].role, ProcessRole::Orphan);
        assert!(by_pid[&201].is_orphan && by_pid[&201].can_terminate);
        assert_eq!(by_pid[&202].role, ProcessRole::HidGuard);
        assert!(!by_pid[&202].is_orphan);
        assert_eq!(by_pid[&203].role, ProcessRole::Orphan);
        assert_eq!(by_pid[&204].role, ProcessRole::ServiceSetup);
        assert!(!by_pid[&204].can_terminate);
        assert_eq!(by_pid[&205].role, ProcessRole::Orphan);

        // The island with its window process alive is managed (restarted,
        // not terminated). So is the adopted one (207): spawned detached by
        // an earlier window process, its OS parent is long gone, but the
        // live window (101, same session and folder) adopted it.
        assert_eq!(by_pid[&206].role, ProcessRole::Island);
        assert!(!by_pid[&206].is_orphan && by_pid[&206].can_restart && !by_pid[&206].can_terminate);
        assert_eq!(by_pid[&207].role, ProcessRole::Island);
        assert!(!by_pid[&207].is_orphan && by_pid[&207].can_restart && !by_pid[&207].can_terminate);
    }

    #[test]
    fn an_adopted_island_is_managed_but_a_foreign_one_is_a_leftover() {
        let ctx = base_ctx();
        let mut raw = vec![
            raw_proc(101, 100, "kikulink.exe", Some(r#""C:\Program Files\KikuLink\kikulink.exe""#)),
            // Adopted: dead OS parent, this install's folder, window's session
            raw_proc(300, 9999, "kikulink-island.exe", None),
            // Another folder (a dev build's island): not this install's to adopt
            raw_proc(301, 9999, "kikulink-island.exe", None),
            // Another logon session: not this window's to adopt either
            raw_proc(302, 9999, "kikulink-island.exe", None),
        ];
        raw[2].image_path = Some(r"C:\Dev\kikulink-island.exe".into());
        raw[3].session_id = Some(2);
        let tracker = ProcessTracker::default();
        let report = tracker.build_report(Instant::now(), 1_700_000_060_000, raw, &ctx);
        let by_pid: HashMap<u32, AppProcessInfo> = report.processes.into_iter().map(|p| (p.pid, p)).collect();

        assert_eq!(by_pid[&300].role, ProcessRole::Island);
        assert!(!by_pid[&300].is_orphan && by_pid[&300].can_restart && !by_pid[&300].can_terminate);
        assert_eq!(by_pid[&301].role, ProcessRole::Orphan);
        assert!(by_pid[&301].is_orphan && by_pid[&301].can_terminate && !by_pid[&301].can_restart);
        assert_eq!(by_pid[&302].role, ProcessRole::Orphan);
        assert!(by_pid[&302].is_orphan && by_pid[&302].can_terminate);

        // No window process up (it quit and left the island running for the
        // next launch): still managed in a user session, but restartable
        // only through a window process, so not restartable from here. An
        // island in session 0 is never ours.
        let mut left = raw_proc(300, 9999, "kikulink-island.exe", None);
        left.power_throttling = Some((1, 1));
        let mut foreign = raw_proc(301, 9999, "kikulink-island.exe", None);
        foreign.session_id = Some(0);
        let tracker = ProcessTracker::default();
        let report = tracker.build_report(Instant::now(), 1_700_000_060_000, vec![left, foreign], &ctx);
        let by_pid: HashMap<u32, AppProcessInfo> = report.processes.into_iter().map(|p| (p.pid, p)).collect();

        assert_eq!(by_pid[&300].role, ProcessRole::Island);
        assert!(!by_pid[&300].is_orphan && !by_pid[&300].can_restart && !by_pid[&300].can_terminate);
        // (1, 1): EcoQoS forced, not opted out — the third QoS state the
        // Processes screen now shows as EcoQoS instead of Default
        assert_eq!(by_pid[&300].power_throttling_disabled, Some(false));
        assert_eq!(by_pid[&300].power_throttling_eco_qos, Some(true));
        assert_eq!(by_pid[&301].role, ProcessRole::Orphan);
        assert!(by_pid[&301].is_orphan && by_pid[&301].can_terminate);
    }

    #[test]
    fn the_session_agent_the_service_runs_is_protected_but_a_stray_one_is_not() {
        let mut ctx = base_ctx();
        ctx.service_mode = true;
        ctx.agent_pid = Some(300);
        let agent = r#""C:\Program Files\KikuLink Service\kikulink-core.exe" --agent --child --service-pipe"#;
        let raw = vec![
            raw_proc(300, 100, "kikulink-core.exe", Some(agent)),
            raw_proc(301, 4242, "kikulink-core.exe", Some(agent)),
        ];
        let tracker = ProcessTracker::default();
        let report = tracker.build_report(Instant::now(), 1_700_000_060_000, raw, &ctx);
        let by_pid: HashMap<u32, AppProcessInfo> = report.processes.into_iter().map(|p| (p.pid, p)).collect();

        assert_eq!(by_pid[&300].role, ProcessRole::SessionAgent);
        assert!(by_pid[&300].is_primary && !by_pid[&300].is_orphan && !by_pid[&300].can_terminate);
        assert_eq!(by_pid[&301].role, ProcessRole::Orphan);
        assert!(by_pid[&301].is_orphan && by_pid[&301].can_terminate);
    }

    #[test]
    fn service_startup_is_not_flagged_as_orphan() {
        let mut ctx = base_ctx();
        ctx.service = ServiceStatusInfo {
            installed: true,
            state: "start_pending".into(),
            pid: None,
            start_type: "auto".into(),
            service_name: "KikuLink".into(),
            binary_path: None,
            running_as_service: false,
        };
        let raw = vec![raw_proc(
            300,
            500,
            "kikulink-core.exe",
            Some(r#""C:\Program Files\KikuLink Service\kikulink-core.exe" --service"#),
        )];
        let tracker = ProcessTracker::default();
        let report = tracker.build_report(Instant::now(), 1_700_000_010_000, raw, &ctx);
        assert_eq!(report.orphan_count, 0);
        assert_eq!(report.processes[0].role, ProcessRole::CoreService);
        assert!(!report.processes[0].can_terminate);
    }

    #[test]
    fn computes_cpu_percent_across_samples_and_resets_on_pid_reuse() {
        let ctx = base_ctx();
        let tracker = ProcessTracker::default();
        let t0 = Instant::now();
        let r1 = tracker.build_report(t0, 1_700_000_010_000, vec![raw_proc(100, 10, "kikulink-core.exe", None)], &ctx);
        assert!(r1.processes[0].cpu_percent.is_none());

        let t1 = t0 + std::time::Duration::from_secs(2);
        let mut p2 = raw_proc(100, 10, "kikulink-core.exe", None);
        p2.cpu_time_ns = Some(700_000_000);
        let r2 = tracker.build_report(t1, 1_700_000_012_000, vec![p2], &ctx);
        assert!(r2.processes[0].cpu_percent.is_some_and(|c| c > 0.0 && c <= 100.0));

        // Different created_unix_ms simulates PID reuse -> no bogus CPU spike.
        let t2 = t1 + std::time::Duration::from_secs(2);
        let mut reused = raw_proc(100, 10, "kikulink-core.exe", None);
        reused.created_unix_ms = Some(1_700_000_011_000);
        reused.cpu_time_ns = Some(9_000_000_000);
        let r3 = tracker.build_report(t2, 1_700_000_014_000, vec![reused], &ctx);
        assert!(r3.processes[0].cpu_percent.is_none());
    }

    #[test]
    fn args_summary_redacts_config_dir_and_elevated_secrets() {
        let sum = args_summary(
            "kikulink-core.exe",
            Some(r#""C:\KikuLink\kikulink-core.exe" --stream-worker --config-dir "C:\Users\Alice\AppData\Roaming\KikuLink" --profile "XM5""#),
        )
        .unwrap();
        assert!(!sum.contains("Alice"));
        assert!(sum.contains("--stream-worker"));
        assert!(sum.contains("--config-dir <dir>"));

        let req = args_summary(
            "kikulink-core.exe",
            Some(r#""C:\KikuLink\kikulink-core.exe" --request "{\"api_key\":\"sk-secret\"}" --ticket deadbeef0123"#),
        )
        .unwrap();
        assert!(!req.contains("sk-secret"));
        assert!(!req.contains("deadbeef0123"));
        assert!(req.contains("--request <redacted>"));
        assert!(req.contains("--ticket <redacted>"));
    }

    #[test]
    fn effective_audio_tuning_respects_streaming_dynamic_and_battery() {
        // Without dynamic or battery modes, configured tuning applies in both idle and active states.
        assert_eq!(
            effective_audio_tuning(ProcessPriority::High, true, false, false, false, false),
            (ProcessPriority::High, PowerQosMode::FullSpeed)
        );
        assert_eq!(
            effective_audio_tuning(ProcessPriority::High, false, false, false, true, false),
            (ProcessPriority::High, PowerQosMode::Default)
        );

        // Dynamic boost relaxes idle core to Normal/Default, then ramps up while streaming.
        assert_eq!(
            effective_audio_tuning(ProcessPriority::High, true, true, false, false, false),
            (ProcessPriority::Normal, PowerQosMode::Default)
        );
        assert_eq!(
            effective_audio_tuning(ProcessPriority::BelowNormal, true, true, false, false, false),
            (ProcessPriority::BelowNormal, PowerQosMode::Default)
        );
        assert_eq!(
            effective_audio_tuning(ProcessPriority::High, true, true, false, true, false),
            (ProcessPriority::High, PowerQosMode::FullSpeed)
        );

        // Battery eco puts idle core into BelowNormal/EcoQoS, never throttling active streaming.
        assert_eq!(
            effective_audio_tuning(ProcessPriority::AboveNormal, true, false, true, false, true),
            (ProcessPriority::BelowNormal, PowerQosMode::EcoQos)
        );
        assert_eq!(
            effective_audio_tuning(ProcessPriority::AboveNormal, true, false, true, true, true),
            (ProcessPriority::AboveNormal, PowerQosMode::FullSpeed)
        );
        assert_eq!(
            effective_audio_tuning(ProcessPriority::AboveNormal, true, true, true, false, false),
            (ProcessPriority::Normal, PowerQosMode::Default)
        );
    }
}
