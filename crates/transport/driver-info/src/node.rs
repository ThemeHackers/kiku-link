//! Device Manager's view of a USB device: its status and problem code, and
//! the functions of a composite device

use crate::usb::UsbClass;
use crate::{DriverInfo, DriverKind};

/// Device Manager's problem codes (CM_PROB_*, as Microsoft documents them)
/// that BlueCaster tells apart
pub mod problem {
    /// "This device is not configured correctly"
    pub const NOT_CONFIGURED: u32 = 1;
    /// "This device cannot start"
    pub const FAILED_START: u32 = 10;
    /// "This device cannot work properly until you restart your computer"
    pub const NEED_RESTART: u32 = 14;
    /// "This device is disabled"
    pub const DISABLED: u32 = 22;
    /// "This device is not present, is not working properly, or does not
    /// have all its drivers installed"
    pub const DEVICE_NOT_THERE: u32 = 24;
    /// "The drivers for this device are not installed"
    pub const FAILED_INSTALL: u32 = 28;
    /// "This device is disabled because the firmware of the device did not
    /// give it the required resources"
    pub const HARDWARE_DISABLED: u32 = 29;
    /// "This device is not working properly because Windows cannot load the
    /// drivers required for this device"
    pub const FAILED_ADD: u32 = 31;
    /// "Windows has stopped this device because it has reported problems"
    pub const FAILED_POST_START: u32 = 43;
    /// "Currently, this hardware device is not connected to the computer"
    pub const PHANTOM: u32 = 45;
}

/// Device Manager's view of a device node
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DevNodeStatus {
    /// Plugged in (a device node Windows remembers is not)
    pub present: bool,
    /// DN_STARTED: its driver runs it
    pub started: bool,
    /// DN_DRIVER_LOADED
    pub driver_loaded: bool,
    /// DN_NEED_RESTART: a driver change waits for a restart of the device
    /// (or of Windows), with or without problem code 14
    pub need_restart: bool,
    /// The problem code while DN_HAS_PROBLEM is set
    pub problem: Option<u32>,
    /// DEVPKEY_Device_ProblemStatus: the NTSTATUS behind the problem
    pub problem_status: Option<u32>,
}

impl DevNodeStatus {
    /// Disabled by the user or a program (Device Manager's "Disable device")
    pub fn disabled(&self) -> bool {
        self.problem == Some(problem::DISABLED)
    }

    /// A driver change that has not taken effect yet
    pub fn restart_pending(&self) -> bool {
        self.need_restart || self.problem == Some(problem::NEED_RESTART)
    }

    /// The device runs: started, no problem, nothing pending
    pub fn working(&self) -> bool {
        self.present && self.started && self.problem.is_none() && !self.need_restart
    }
}

/// One function of a composite USB device: the `MI_xx` child device node
/// usbccgp makes for an interface (or a group of interfaces), with its own
/// driver
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbFunction {
    /// `USB\VID_0E8D&PID_0616&MI_00\...`: what the driver module and the
    /// helper take to name it (never logged)
    pub instance_id: String,
    /// The first interface number of the function (`MI_00` -> 0)
    pub interface: Option<u8>,
    /// From its compatible IDs
    pub class: Option<UsbClass>,
    pub driver: DriverInfo,
    pub driver_kind: DriverKind,
    pub status: DevNodeStatus,
}

/// The interface number of a function's instance ID (`&MI_02` -> 2)
pub fn interface_number(instance_id: &str) -> Option<u8> {
    let upper = instance_id.to_ascii_uppercase();
    let at = upper.find("&MI_")? + 4;
    u8::from_str_radix(upper.get(at..at + 2)?, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_rules() {
        let running = DevNodeStatus { present: true, started: true, driver_loaded: true, ..Default::default() };
        assert!(running.working());
        assert!(!running.disabled() && !running.restart_pending());
        let pending = DevNodeStatus { need_restart: true, ..running };
        assert!(pending.restart_pending() && !pending.working());
        let code14 = DevNodeStatus { problem: Some(problem::NEED_RESTART), started: false, ..running };
        assert!(code14.restart_pending());
        let disabled = DevNodeStatus { problem: Some(problem::DISABLED), started: false, ..running };
        assert!(disabled.disabled() && !disabled.working());
        assert!(!DevNodeStatus::default().working());
        // Started but with a problem (Code 43 after start)
        let failed = DevNodeStatus { problem: Some(problem::FAILED_POST_START), ..running };
        assert!(!failed.working());
    }

    #[test]
    fn interface_numbers_of_functions() {
        assert_eq!(interface_number(r"USB\VID_0E8D&PID_0616&MI_00\7&1234&0&0000"), Some(0));
        assert_eq!(interface_number(r"usb\vid_0e8d&pid_0616&mi_0a\7&1"), Some(10));
        assert_eq!(interface_number(r"USB\VID_0E8D&PID_0616\5&1"), None);
        assert_eq!(interface_number(r"USB\VID_0E8D&PID_0616&MI_"), None);
    }
}
