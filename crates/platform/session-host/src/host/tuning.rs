//! Group `tuning`: OS scheduling priority and power throttling (EcoQoS) for
//! the session agent process. In service mode the agent captures the user's
//! session audio via WASAPI, so core tuning updates reach it here.

use ipc::{PowerQosMode, ProcessPriority};
use serde::{Deserialize, Serialize};

use crate::{LocalHost, RemoteHost};

pub const GROUP: &str = "tuning";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Reply: `()`
    Apply { priority: ProcessPriority, qos: PowerQosMode },
}

pub fn to_win_priority(priority: ProcessPriority) -> win_sys::process::PriorityClass {
    match priority {
        ProcessPriority::BelowNormal => win_sys::process::PriorityClass::BelowNormal,
        ProcessPriority::Normal => win_sys::process::PriorityClass::Normal,
        ProcessPriority::AboveNormal => win_sys::process::PriorityClass::AboveNormal,
        ProcessPriority::High | ProcessPriority::Realtime => win_sys::process::PriorityClass::High,
    }
}

/// Applies `priority` and `qos` to the calling process directly.
pub fn apply_current(priority: ProcessPriority, qos: PowerQosMode) -> Result<(), String> {
    let mut errs = Vec::new();
    if let Err(e) = win_sys::process::set_current_priority(to_win_priority(priority)) {
        errs.push(format!("priority: {e}"));
    }
    let qos_res = match qos {
        PowerQosMode::FullSpeed => win_sys::qos::run_at_full_speed(),
        PowerQosMode::Default => win_sys::qos::restore_default_throttling(),
        PowerQosMode::EcoQos => win_sys::qos::enable_eco_qos(),
    };
    if let Err(e) = qos_res {
        errs.push(format!("qos: {e}"));
    }
    if errs.is_empty() { Ok(()) } else { Err(errs.join("; ")) }
}

/// Facade methods for tuning the process that executes session-bound audio capture.
pub trait TuningHost {
    fn tuning_apply(&self, priority: ProcessPriority, qos: PowerQosMode) -> Result<(), String>;
}

impl TuningHost for LocalHost {
    fn tuning_apply(&self, priority: ProcessPriority, qos: PowerQosMode) -> Result<(), String> {
        apply_current(priority, qos)
    }
}

fn text(e: crate::HostError) -> String {
    match &e {
        crate::HostError::Remote(w) => w.detail_as::<String>().unwrap_or_else(|| e.to_string()),
        _ => e.to_string(),
    }
}

impl TuningHost for RemoteHost {
    fn tuning_apply(&self, priority: ProcessPriority, qos: PowerQosMode) -> Result<(), String> {
        self.call(GROUP, &Request::Apply { priority, qos }).map_err(text)
    }
}

/// Applies `priority` and `qos` to the active session host (local process or remote agent).
pub fn apply(priority: ProcessPriority, qos: PowerQosMode) -> Result<(), String> {
    crate::host().tuning_apply(priority, qos)
}
