//! The parts of the macOS link ([`super::iokit`]) that need no Mac: how an
//! adapter is named and what IOKit's refusals mean. Tested on every OS.

use crate::usb::OpenRefusal;

/// The adapter's identity on macOS, in the form of a Windows instance ID
/// (`USB\VID_0BDA&PID_8771\14200000`): the selector, the settings and the
/// core's VID:PID lookups read it as it is. The last part is IOKit's
/// location ID (bus and port chain), so the same port keeps its ID over a
/// replug, a restart and a changed interface. The registry entry ID is new
/// at every plug, and a serial number would end up in the log.
pub(super) fn instance_id(vid: u16, pid: u16, location_id: u32) -> String {
    format!(r"USB\VID_{vid:04X}&PID_{pid:04X}\{location_id:08X}")
}

/// kIOReturnNoDevice
const NO_DEVICE: u32 = 0xE000_02C0;
/// kIOReturnNotPrivileged
const NOT_PRIVILEGED: u32 = 0xE000_02C1;
/// kIOReturnExclusiveAccess: someone else has it open. IOKit does not say
/// who (macOS' own Bluetooth or another program).
const EXCLUSIVE_ACCESS: u32 = 0xE000_02C5;
/// kIOReturnNotPermitted
const NOT_PERMITTED: u32 = 0xE000_02E2;

/// The refusal an IOReturn stands for: nusb reports several of these as
/// "other", depending on the call. None: nusb's own kind stays.
pub(super) fn refusal(code: u32) -> Option<OpenRefusal> {
    match code {
        NO_DEVICE => Some(OpenRefusal::Disconnected),
        EXCLUSIVE_ACCESS => Some(OpenRefusal::Busy),
        NOT_PRIVILEGED | NOT_PERMITTED => Some(OpenRefusal::PermissionDenied),
        _ => None,
    }
}

/// Whether nusb's isochronous transfers work on an endpoint with this
/// bInterval. At high speed Apple documents what a transfer's packets are
/// only for an endpoint served in every microframe.
pub(super) fn isoch_interval(high_speed: bool, interval: u8) -> bool {
    !high_speed || interval <= 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::UsbSelector;

    #[test]
    fn the_identity_works_as_a_selector() {
        let id = instance_id(0x0BDA, 0x8771, 0x0142_0000);
        assert_eq!(id, r"USB\VID_0BDA&PID_8771\01420000");
        assert_eq!(UsbSelector::from_arg(&id).unwrap().instance_id, Some(id));
    }

    #[test]
    fn an_adapter_someone_else_has_open_is_busy() {
        assert_eq!(refusal(0xE000_02C5), Some(OpenRefusal::Busy));
        assert_eq!(refusal(0xE000_02C0), Some(OpenRefusal::Disconnected));
        assert_eq!(refusal(0xE000_02E2), Some(OpenRefusal::PermissionDenied));
        // kIOReturnError
        assert_eq!(refusal(0xE000_02BC), None);
    }

    #[test]
    fn voice_needs_an_interval_apple_documents() {
        assert!(isoch_interval(false, 1) && isoch_interval(true, 1));
        assert!(!isoch_interval(true, 4));
    }
}
