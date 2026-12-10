//! Display formatting and action state rules for the App Processes screen.

use ipc::{AppProcessesReport, ProcessPriority, ProcessRole, ServiceStatusInfo};

/// Formats a byte count into megabytes (`"12.4 MB"`) or `"—"` when unavailable.
pub fn format_bytes_mb(bytes: Option<u64>) -> String {
    match bytes {
        Some(b) => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
        None => "—".into(),
    }
}

/// Formats a total memory footprint in gigabytes when >= 1 GiB, else megabytes.
pub fn format_total_memory(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 { format!("{:.2} GB", mb / 1024.0) } else { format!("{mb:.1} MB") }
}

/// Formats CPU utilization percentage (`"1.8%"`) or `"—"` when waiting for two samples.
pub fn format_cpu_percent(cpu: Option<f64>) -> String {
    match cpu {
        Some(v) => format!("{v:.1}%"),
        None => "—".into(),
    }
}

/// Formats uptime seconds into a compact human-readable duration (`"45s"`, `"12m 04s"`, `"2h 15m"`, `"1d 3h"`).
pub fn format_uptime(secs: Option<u64>) -> String {
    let Some(s) = secs else { return "—".into() };
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else if s < 86_400 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else {
        format!("{}d {}h", s / 86_400, (s % 86_400) / 3600)
    }
}

/// i18n key describing a process role badge.
pub fn role_key(role: ProcessRole) -> &'static str {
    match role {
        ProcessRole::Core => "ui.processes.role_core",
        ProcessRole::CoreService => "ui.processes.role_core_service",
        ProcessRole::Ui => "ui.processes.role_ui",
        ProcessRole::Island => "ui.processes.role_island",
        ProcessRole::StreamWorker => "ui.processes.role_stream_worker",
        ProcessRole::SessionAgent => "ui.processes.role_session_agent",
        ProcessRole::HidGuard => "ui.processes.role_hid_guard",
        ProcessRole::InputHelper => "ui.processes.role_input_helper",
        ProcessRole::RequestHelper => "ui.processes.role_request_helper",
        ProcessRole::ServiceSetup => "ui.processes.role_service_setup",
        ProcessRole::Orphan => "ui.processes.role_orphan",
    }
}

/// i18n key describing an OS priority class.
pub fn priority_key(priority: ProcessPriority) -> &'static str {
    match priority {
        ProcessPriority::BelowNormal => "ui.processes.priority_below_normal",
        ProcessPriority::Normal => "ui.processes.priority_normal",
        ProcessPriority::AboveNormal => "ui.processes.priority_above_normal",
        ProcessPriority::High => "ui.processes.priority_high",
    }
}

/// i18n key describing a Windows Service state string.
pub fn service_state_key(state: &str) -> &'static str {
    match state {
        "running" => "ui.processes.svc_running",
        "stopped" => "ui.processes.svc_stopped",
        "start_pending" => "ui.processes.svc_start_pending",
        "stop_pending" => "ui.processes.svc_stop_pending",
        "continue_pending" | "pause_pending" | "paused" => "ui.processes.svc_transition",
        "not_installed" => "ui.processes.svc_not_installed",
        _ => "ui.processes.svc_unknown",
    }
}

/// i18n key describing the UI idle auto-exit interval in minutes.
pub fn idle_exit_label_key(minutes: u32) -> &'static str {
    match minutes {
        0 => "ui.processes.idle_never",
        1 => "ui.processes.idle_1m",
        3 => "ui.processes.idle_3m",
        10 => "ui.processes.idle_10m",
        _ => "ui.processes.idle_30m",
    }
}

/// Button enablement for Windows Service controls on the App Processes screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceControls {
    pub can_install: bool,
    pub can_update: bool,
    pub can_remove: bool,
    pub can_start: bool,
    pub can_stop: bool,
    pub can_restart: bool,
}

impl ServiceControls {
    /// Computes which service lifecycle controls are available given current status.
    pub fn from_status(service: &ServiceStatusInfo, needs_update: bool, busy: bool) -> Self {
        if busy {
            return Self {
                can_install: false,
                can_update: false,
                can_remove: false,
                can_start: false,
                can_stop: false,
                can_restart: false,
            };
        }
        let installed = service.installed;
        let running = service.state == "running";
        let stopped = service.state == "stopped";
        Self {
            can_install: !installed,
            can_update: installed && (needs_update || running || stopped),
            can_remove: installed,
            can_start: installed && (stopped || needs_update),
            can_stop: installed && (running || needs_update),
            can_restart: installed && (running || stopped || needs_update),
        }
    }
}

/// High-level counts extracted from [`AppProcessesReport`] for KPI summary cards.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessSummary {
    pub process_count: usize,
    pub orphan_count: u32,
    pub total_cpu_percent: f64,
    pub total_memory_bytes: u64,
    pub worker_count: usize,
}

impl ProcessSummary {
    pub fn from_report(report: &AppProcessesReport) -> Self {
        let worker_count = report.processes.iter().filter(|p| p.role == ProcessRole::StreamWorker).count();
        Self {
            process_count: report.processes.len(),
            orphan_count: report.orphan_count,
            total_cpu_percent: report.total_cpu_percent,
            total_memory_bytes: report.total_working_set_bytes,
            worker_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_memory_cpu_and_uptime() {
        assert_eq!(format_bytes_mb(None), "—");
        assert_eq!(format_bytes_mb(Some(10 * 1024 * 1024)), "10.0 MB");
        assert_eq!(format_total_memory(512 * 1024 * 1024), "512.0 MB");
        assert_eq!(format_total_memory(2 * 1024 * 1024 * 1024), "2.00 GB");
        assert_eq!(format_cpu_percent(None), "—");
        assert_eq!(format_cpu_percent(Some(2.35)), "2.4%");
        assert_eq!(format_uptime(None), "—");
        assert_eq!(format_uptime(Some(45)), "45s");
        assert_eq!(format_uptime(Some(185)), "3m 05s");
        assert_eq!(format_uptime(Some(7500)), "2h 05m");
        assert_eq!(format_uptime(Some(93_600)), "1d 2h");
    }

    #[test]
    fn service_controls_reflect_state_and_busy_lock() {
        let not_installed = ServiceStatusInfo { installed: false, state: "not_installed".into(), ..Default::default() };
        assert_eq!(
            ServiceControls::from_status(&not_installed, false, false),
            ServiceControls {
                can_install: true,
                can_update: false,
                can_remove: false,
                can_start: false,
                can_stop: false,
                can_restart: false,
            }
        );

        let running = ServiceStatusInfo { installed: true, state: "running".into(), ..Default::default() };
        assert_eq!(
            ServiceControls::from_status(&running, false, false),
            ServiceControls {
                can_install: false,
                can_update: true,
                can_remove: true,
                can_start: false,
                can_stop: true,
                can_restart: true,
            }
        );

        let stopped = ServiceStatusInfo { installed: true, state: "stopped".into(), ..Default::default() };
        assert_eq!(
            ServiceControls::from_status(&stopped, false, false),
            ServiceControls {
                can_install: false,
                can_update: true,
                can_remove: true,
                can_start: true,
                can_stop: false,
                can_restart: true,
            }
        );

        // Busy setup disables all actions.
        let busy = ServiceControls::from_status(&running, true, true);
        assert!(!busy.can_install && !busy.can_stop && !busy.can_restart && !busy.can_remove);
    }
}
