//! The NTSTATUS a request completes with: only the values of
//! `driver_proto::status`, so the app sees the Win32 codes it reads as
//! WinUSB's. Pure: no WDK types beyond the integer NTSTATUS.

use driver_proto::check::Invalid;
use driver_proto::status as s;

/// NTSTATUS as the WDK has it (a signed 32-bit integer)
pub type NtStatus = i32;

/// A contract status as NTSTATUS
pub const fn nt(v: u32) -> NtStatus {
    v as i32
}

pub const SUCCESS: NtStatus = nt(s::SUCCESS);
pub const UNSUCCESSFUL: NtStatus = nt(s::UNSUCCESSFUL);
pub const CANCELLED: NtStatus = nt(s::CANCELLED);
pub const IO_TIMEOUT: NtStatus = nt(s::IO_TIMEOUT);
pub const DEVICE_NOT_CONNECTED: NtStatus = nt(s::DEVICE_NOT_CONNECTED);
pub const INVALID_PARAMETER: NtStatus = nt(s::INVALID_PARAMETER);
pub const INVALID_DEVICE_REQUEST: NtStatus = nt(s::INVALID_DEVICE_REQUEST);
pub const BUFFER_TOO_SMALL: NtStatus = nt(s::BUFFER_TOO_SMALL);
pub const DEVICE_BUSY: NtStatus = nt(s::DEVICE_BUSY);
pub const ADAPTER_HARDWARE_ERROR: NtStatus = nt(s::ADAPTER_HARDWARE_ERROR);
pub const INSUFFICIENT_RESOURCES: NtStatus = nt(s::INSUFFICIENT_RESOURCES);
pub const ACCESS_DENIED: NtStatus = nt(s::ACCESS_DENIED);

/// NTSTATUS values the USB stack and WDF complete with, which are not in
/// the contract and get mapped (ntstatus.h)
const STATUS_NO_SUCH_DEVICE: NtStatus = nt(0xC000_000E);
const STATUS_DEVICE_REMOVED: NtStatus = nt(0xC000_02B6);
const STATUS_INVALID_DEVICE_STATE: NtStatus = nt(0xC000_0184);
const STATUS_DEVICE_DOES_NOT_EXIST: NtStatus = nt(0xC000_00C0);

/// USBD_STATUS values, as usb.h (10.0.26100) defines them. bindgen has no
/// constants for them (each is a cast macro), so they cannot be asserted
/// against wdk-sys.
pub mod usbd {
    pub const SUCCESS: i32 = 0;
    pub const STALL_PID: i32 = 0xC000_0004_u32 as i32;
    pub const ENDPOINT_HALTED: i32 = 0xC000_0030_u32 as i32;
    pub const CANCELED: i32 = 0xC001_0000_u32 as i32;
    pub const TIMEOUT: i32 = 0xC000_6000_u32 as i32;
    pub const DEVICE_GONE: i32 = 0xC000_7000_u32 as i32;
}

/// Whether an NTSTATUS is a success (NT_SUCCESS)
pub const fn succeeded(status: NtStatus) -> bool {
    status >= 0
}

/// A refused request's status
pub const fn invalid(why: Invalid) -> NtStatus {
    nt(why.status())
}

/// The contract status of a transfer the USB stack completed with `nt`
/// (the IRP's status) and `usbd` (the URB's status). `gone`: the driver
/// already knows the adapter left (surprise removal, D0 exit).
pub fn transfer(nt_status: NtStatus, usbd_status: i32, gone: bool) -> NtStatus {
    if succeeded(nt_status) && usbd_status >= 0 {
        return SUCCESS;
    }
    if usbd_status == usbd::DEVICE_GONE
        || matches!(
            nt_status,
            DEVICE_NOT_CONNECTED | STATUS_NO_SUCH_DEVICE | STATUS_DEVICE_REMOVED | STATUS_DEVICE_DOES_NOT_EXIST
        )
    {
        return DEVICE_NOT_CONNECTED;
    }
    if nt_status == CANCELLED || usbd_status == usbd::CANCELED {
        // A cancel caused by the removal is a removal for the app
        return if gone { DEVICE_NOT_CONNECTED } else { CANCELLED };
    }
    if nt_status == IO_TIMEOUT || usbd_status == usbd::TIMEOUT {
        return IO_TIMEOUT;
    }
    if usbd_status == usbd::STALL_PID || usbd_status == usbd::ENDPOINT_HALTED {
        return UNSUCCESSFUL;
    }
    if gone || nt_status == STATUS_INVALID_DEVICE_STATE {
        // A stopped I/O target (D0 exit) refuses with INVALID_DEVICE_STATE
        return DEVICE_NOT_CONNECTED;
    }
    if nt_status == INSUFFICIENT_RESOURCES {
        return INSUFFICIENT_RESOURCES;
    }
    ADAPTER_HARDWARE_ERROR
}

/// A synchronous WDF call's status (select setting, reset, abort, cycle)
pub fn sync_call(nt_status: NtStatus, gone: bool) -> NtStatus {
    transfer(nt_status, if succeeded(nt_status) { usbd::SUCCESS } else { -1 }, gone)
}

/// The status of a request that could not be formatted or sent. A purged
/// pipe (setting change or release in progress) refuses with
/// INVALID_DEVICE_STATE: for the app the transfer was cancelled by the
/// change, as WinUSB cancels transfers on a setting change.
pub fn not_sent(nt_status: NtStatus, gone: bool) -> NtStatus {
    if !gone && nt_status == STATUS_INVALID_DEVICE_STATE {
        return CANCELLED;
    }
    sync_call(nt_status, gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_errors_map_to_the_contract() {
        assert_eq!(transfer(0, 0, false), SUCCESS);
        assert_eq!(transfer(UNSUCCESSFUL, usbd::STALL_PID, false), UNSUCCESSFUL);
        assert_eq!(transfer(UNSUCCESSFUL, usbd::ENDPOINT_HALTED, false), UNSUCCESSFUL);
        assert_eq!(transfer(CANCELLED, usbd::CANCELED, false), CANCELLED);
        assert_eq!(transfer(CANCELLED, usbd::CANCELED, true), DEVICE_NOT_CONNECTED);
        assert_eq!(transfer(IO_TIMEOUT, 0, false), IO_TIMEOUT);
        assert_eq!(transfer(UNSUCCESSFUL, usbd::DEVICE_GONE, false), DEVICE_NOT_CONNECTED);
        assert_eq!(transfer(STATUS_NO_SUCH_DEVICE, 0, false), DEVICE_NOT_CONNECTED);
        assert_eq!(transfer(UNSUCCESSFUL, 0xC000_0001_u32 as i32, false), ADAPTER_HARDWARE_ERROR);
        assert_eq!(transfer(STATUS_INVALID_DEVICE_STATE, 0, false), DEVICE_NOT_CONNECTED);
    }

    #[test]
    fn refused_sends_map_to_the_contract() {
        assert_eq!(not_sent(STATUS_INVALID_DEVICE_STATE, false), CANCELLED);
        assert_eq!(not_sent(STATUS_INVALID_DEVICE_STATE, true), DEVICE_NOT_CONNECTED);
        assert_eq!(not_sent(INSUFFICIENT_RESOURCES, false), INSUFFICIENT_RESOURCES);
    }
}
