//! The driver changes of driver.rs, for the other systems: they go through
//! the driver helper, which exists on Windows only. Here an adapter keeps its
//! driver, and the requests to change it are refused.

use std::path::Path;
use std::sync::Arc;

use ipc::ErrorInfo;
use serde_json::Value;

use crate::state::{CoreState, bad_request};
use crate::system::usb_adapters::UsbDevice;

fn refused(method: &str) -> ErrorInfo {
    bad_request("adapter.driver_failed", method, "only available on Windows".into())
}

/// What a repair of an adapter left for the user: none is made here
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code, reason = "the state's rules know every kind")]
pub enum RepairMemo {
    Failed,
    Replug,
    Reboot,
}

pub fn repair_memo(_instance_id: &str) -> Option<RepairMemo> {
    None
}

pub fn forget_repair(_instance_id: &str) {}

pub fn restore_left(_instance_id: &str) -> bool {
    false
}

pub fn set_restore_left(_instance_id: &str, _left: bool) {}

/// Windows' driver store
pub fn driver_packages(_config: &Path, _d: &UsbDevice) -> Option<ipc::AdapterDriverPackages> {
    None
}

/// The driver helper, which reads the keys of Windows' own pairings
/// (crate::pairing)
pub(crate) fn run(_config: &Path, _args: &[&str]) -> Result<(u32, Value), ErrorInfo> {
    Err(refused("device.import_windows_pairings"))
}

/// Whether that helper runs: never here
pub(crate) fn helper_running() -> bool {
    false
}

pub fn assign(_state: &Arc<CoreState>, _instance_id: &str, _method: ipc::BindingMethod) -> Result<Value, ErrorInfo> {
    Err(refused("adapter.assign"))
}

pub fn restore(_state: &Arc<CoreState>, _instance_id: &str, _remove_packages: &[String]) -> Result<Value, ErrorInfo> {
    Err(refused("adapter.restore_driver"))
}

pub fn repair(
    _state: &Arc<CoreState>,
    _instance_id: &str,
    _action: ipc::RepairAction,
    _remove_packages: &[String],
) -> Result<Value, ErrorInfo> {
    Err(refused("adapter.repair"))
}

pub fn compare_windows_keys(_state: &Arc<CoreState>, _adapter: &str) -> Result<Value, ErrorInfo> {
    Err(refused("dev.compare_windows_keys"))
}
