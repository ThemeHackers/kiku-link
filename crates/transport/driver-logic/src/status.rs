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

/// USBD_STATUS values a transfer can end with, as usb.h (10.0.26100) defines
/// them. bindgen has no constants for them (each is a cast macro), so they
/// cannot be asserted against wdk-sys.
pub mod usbd {
    macro_rules! values {
        ($($name:ident = $value:literal,)*) => {
            $(pub const $name: i32 = $value as u32 as i32;)*
            /// Each of them, for the tests
            #[cfg(test)]
            pub const ALL: &[i32] = &[$($name),*];
        };
    }

    values! {
        SUCCESS = 0,
        CRC = 0xC000_0001_u32,
        BTSTUFF = 0xC000_0002_u32,
        DATA_TOGGLE_MISMATCH = 0xC000_0003_u32,
        STALL_PID = 0xC000_0004_u32,
        DEV_NOT_RESPONDING = 0xC000_0005_u32,
        PID_CHECK_FAILURE = 0xC000_0006_u32,
        UNEXPECTED_PID = 0xC000_0007_u32,
        DATA_OVERRUN = 0xC000_0008_u32,
        DATA_UNDERRUN = 0xC000_0009_u32,
        BUFFER_OVERRUN = 0xC000_000C_u32,
        BUFFER_UNDERRUN = 0xC000_000D_u32,
        NOT_ACCESSED = 0xC000_000F_u32,
        FIFO = 0xC000_0010_u32,
        XACT_ERROR = 0xC000_0011_u32,
        BABBLE_DETECTED = 0xC000_0012_u32,
        DATA_BUFFER_ERROR = 0xC000_0013_u32,
        NO_PING_RESPONSE = 0xC000_0014_u32,
        ENDPOINT_HALTED = 0xC000_0030_u32,
        INVALID_URB_FUNCTION = 0x8000_0200_u32,
        INVALID_PARAMETER = 0x8000_0300_u32,
        ERROR_BUSY = 0x8000_0400_u32,
        INVALID_PIPE_HANDLE = 0x8000_0600_u32,
        NO_BANDWIDTH = 0x8000_0700_u32,
        INTERNAL_HC_ERROR = 0x8000_0800_u32,
        ERROR_SHORT_TRANSFER = 0x8000_0900_u32,
        BAD_START_FRAME = 0xC000_0A00_u32,
        ISOCH_REQUEST_FAILED = 0xC000_0B00_u32,
        NOT_SUPPORTED = 0xC000_0E00_u32,
        INSUFFICIENT_RESOURCES = 0xC000_1000_u32,
        BUFFER_TOO_SMALL = 0xC000_3000_u32,
        INVALID_PIPE_FLAGS = 0xC000_5000_u32,
        TIMEOUT = 0xC000_6000_u32,
        DEVICE_GONE = 0xC000_7000_u32,
        STATUS_NOT_MAPPED = 0xC000_8000_u32,
        HUB_INTERNAL_ERROR = 0xC000_9000_u32,
        CANCELED = 0xC001_0000_u32,
        ISO_NOT_ACCESSED_BY_HW = 0xC002_0000_u32,
        ISO_TD_ERROR = 0xC003_0000_u32,
        ISO_NA_LATE_USBPORT = 0xC004_0000_u32,
        ISO_NOT_ACCESSED_LATE = 0xC005_0000_u32,
    }
}

/// What a USBD status says about a transfer
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// USBD_SUCCESS: not negative
    Done,
    /// The endpoint is halted
    Stalled,
    Cancelled,
    TimedOut,
    /// The adapter is gone
    Gone,
    /// No memory in the USB stack
    NoMemory,
    /// Isochronous: not one packet of the transfer got through
    NoPacket,
    /// An error on the bus or in the host controller
    Bus,
    /// The USB stack did not take the request
    Refused,
    /// Not a status usb.h lists for a transfer
    Unknown,
}

/// The [`Outcome`] of a URB's status
pub const fn outcome(usbd_status: i32) -> Outcome {
    match usbd_status {
        0.. => Outcome::Done,
        usbd::STALL_PID | usbd::ENDPOINT_HALTED => Outcome::Stalled,
        usbd::CANCELED => Outcome::Cancelled,
        usbd::TIMEOUT => Outcome::TimedOut,
        usbd::DEVICE_GONE => Outcome::Gone,
        usbd::INSUFFICIENT_RESOURCES => Outcome::NoMemory,
        // _URB_ISOCH_TRANSFER's docs: every packet ended with an error, was
        // too late, or lay outside the frames the stack takes. The other
        // three are packet statuses, taken the same should a URB have them.
        usbd::ISOCH_REQUEST_FAILED
        | usbd::ISO_NOT_ACCESSED_LATE
        | usbd::BAD_START_FRAME
        | usbd::ISO_NA_LATE_USBPORT
        | usbd::ISO_NOT_ACCESSED_BY_HW
        | usbd::ISO_TD_ERROR => Outcome::NoPacket,
        usbd::CRC
        | usbd::BTSTUFF
        | usbd::DATA_TOGGLE_MISMATCH
        | usbd::DEV_NOT_RESPONDING
        | usbd::PID_CHECK_FAILURE
        | usbd::UNEXPECTED_PID
        | usbd::DATA_OVERRUN
        | usbd::DATA_UNDERRUN
        | usbd::BUFFER_OVERRUN
        | usbd::BUFFER_UNDERRUN
        | usbd::NOT_ACCESSED
        | usbd::FIFO
        | usbd::XACT_ERROR
        | usbd::BABBLE_DETECTED
        | usbd::DATA_BUFFER_ERROR
        | usbd::NO_PING_RESPONSE
        | usbd::INTERNAL_HC_ERROR
        | usbd::ERROR_SHORT_TRANSFER
        | usbd::STATUS_NOT_MAPPED
        | usbd::HUB_INTERNAL_ERROR => Outcome::Bus,
        usbd::INVALID_URB_FUNCTION
        | usbd::INVALID_PARAMETER
        | usbd::ERROR_BUSY
        | usbd::INVALID_PIPE_HANDLE
        | usbd::NO_BANDWIDTH
        | usbd::NOT_SUPPORTED
        | usbd::BUFFER_TOO_SMALL
        | usbd::INVALID_PIPE_FLAGS => Outcome::Refused,
        _ => Outcome::Unknown,
    }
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
    let usb = outcome(usbd_status);
    if succeeded(nt_status) && usb == Outcome::Done {
        return SUCCESS;
    }
    if usb == Outcome::Gone
        || matches!(
            nt_status,
            DEVICE_NOT_CONNECTED | STATUS_NO_SUCH_DEVICE | STATUS_DEVICE_REMOVED | STATUS_DEVICE_DOES_NOT_EXIST
        )
    {
        return DEVICE_NOT_CONNECTED;
    }
    if nt_status == CANCELLED || usb == Outcome::Cancelled {
        // A cancel caused by the removal is a removal for the app
        return if gone { DEVICE_NOT_CONNECTED } else { CANCELLED };
    }
    if nt_status == IO_TIMEOUT || usb == Outcome::TimedOut {
        return IO_TIMEOUT;
    }
    if usb == Outcome::Stalled {
        return UNSUCCESSFUL;
    }
    if gone || nt_status == STATUS_INVALID_DEVICE_STATE {
        // A stopped I/O target (D0 exit) refuses with INVALID_DEVICE_STATE
        return DEVICE_NOT_CONNECTED;
    }
    if nt_status == INSUFFICIENT_RESOURCES || usb == Outcome::NoMemory {
        return INSUFFICIENT_RESOURCES;
    }
    // Outcome::Bus, Refused, NoPacket (a read: isoch::read_end goes on from
    // here) and Unknown, and any other NTSTATUS
    ADAPTER_HARDWARE_ERROR
}

/// The status of a finished transfer with a timeout of `timeout_ms` (0:
/// none), `elapsed` (100 ns units) after it was sent: a cancel after its own
/// timeout is a timeout
pub fn timed(status: NtStatus, elapsed: u64, timeout_ms: u32) -> NtStatus {
    if status == CANCELLED && timeout_ms != 0 && elapsed / 10_000 >= u64::from(timeout_ms) {
        return IO_TIMEOUT;
    }
    status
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
    fn every_listed_usbd_status_has_a_known_outcome() {
        for &u in usbd::ALL {
            assert_ne!(outcome(u), Outcome::Unknown, "{u:#x}");
            assert_eq!(outcome(u) == Outcome::Done, u == usbd::SUCCESS, "{u:#x}");
        }
        // USBD_STATUS_PENDING and other values that are not errors
        assert_eq!(outcome(0x4000_0000), Outcome::Done);
        // RESERVED1, and a status that is only in newer headers
        assert_eq!(outcome(nt(0xC000_000A)), Outcome::Unknown);
        assert_eq!(outcome(-1), Outcome::Unknown);
        assert_eq!(transfer(UNSUCCESSFUL, -1, false), ADAPTER_HARDWARE_ERROR);
    }

    #[test]
    fn transfers_without_a_packet_and_refusals() {
        for u in [usbd::ISOCH_REQUEST_FAILED, usbd::ISO_NOT_ACCESSED_LATE, usbd::BAD_START_FRAME] {
            assert_eq!(outcome(u), Outcome::NoPacket);
            assert_eq!(transfer(UNSUCCESSFUL, u, false), ADAPTER_HARDWARE_ERROR);
            assert_eq!(transfer(CANCELLED, u, false), CANCELLED);
            assert_eq!(transfer(UNSUCCESSFUL, u, true), DEVICE_NOT_CONNECTED);
        }
        assert_eq!(transfer(UNSUCCESSFUL, usbd::INSUFFICIENT_RESOURCES, false), INSUFFICIENT_RESOURCES);
        assert_eq!(transfer(INVALID_PARAMETER, usbd::INVALID_PIPE_HANDLE, false), ADAPTER_HARDWARE_ERROR);
    }

    #[test]
    fn a_cancel_after_the_timeout_is_a_timeout() {
        assert_eq!(timed(CANCELLED, 199 * 10_000, 200), CANCELLED);
        assert_eq!(timed(CANCELLED, 200 * 10_000, 200), IO_TIMEOUT);
        // No timeout of its own: cancelled, however long it was pending
        assert_eq!(timed(CANCELLED, u64::MAX, 0), CANCELLED);
        // Only a cancel can be the timeout
        for st in [SUCCESS, UNSUCCESSFUL, DEVICE_NOT_CONNECTED] {
            assert_eq!(timed(st, u64::MAX, 1), st);
        }
    }

    #[test]
    fn synchronous_calls_map_to_the_contract() {
        assert_eq!(sync_call(SUCCESS, false), SUCCESS);
        assert_eq!(sync_call(UNSUCCESSFUL, false), ADAPTER_HARDWARE_ERROR);
        assert_eq!(sync_call(UNSUCCESSFUL, true), DEVICE_NOT_CONNECTED);
        assert_eq!(sync_call(IO_TIMEOUT, false), IO_TIMEOUT);
        assert_eq!(sync_call(STATUS_DEVICE_REMOVED, false), DEVICE_NOT_CONNECTED);
    }

    #[test]
    fn every_result_is_a_status_of_the_contract() {
        let contract = [
            SUCCESS,
            UNSUCCESSFUL,
            CANCELLED,
            IO_TIMEOUT,
            DEVICE_NOT_CONNECTED,
            ADAPTER_HARDWARE_ERROR,
            INSUFFICIENT_RESOURCES,
        ];
        let nts = [
            SUCCESS,
            UNSUCCESSFUL,
            CANCELLED,
            IO_TIMEOUT,
            DEVICE_NOT_CONNECTED,
            INSUFFICIENT_RESOURCES,
            STATUS_NO_SUCH_DEVICE,
            STATUS_DEVICE_REMOVED,
            STATUS_INVALID_DEVICE_STATE,
            STATUS_DEVICE_DOES_NOT_EXIST,
            i32::MIN,
            -1,
        ];
        let usbds = [
            usbd::SUCCESS,
            usbd::STALL_PID,
            usbd::ENDPOINT_HALTED,
            usbd::CANCELED,
            usbd::TIMEOUT,
            usbd::DEVICE_GONE,
            i32::MIN,
            -1,
        ];
        for n in nts {
            for u in usbds {
                for gone in [false, true] {
                    let st = transfer(n, u, gone);
                    assert!(contract.contains(&st), "{n:#x} {u:#x}: {st:#x}");
                    // A failure of either never reads as a success
                    assert_eq!(st == SUCCESS, n >= 0 && u >= 0);
                }
            }
        }
    }

    #[test]
    fn refused_sends_map_to_the_contract() {
        assert_eq!(not_sent(STATUS_INVALID_DEVICE_STATE, false), CANCELLED);
        assert_eq!(not_sent(STATUS_INVALID_DEVICE_STATE, true), DEVICE_NOT_CONNECTED);
        assert_eq!(not_sent(INSUFFICIENT_RESOURCES, false), INSUFFICIENT_RESOURCES);
    }
}
