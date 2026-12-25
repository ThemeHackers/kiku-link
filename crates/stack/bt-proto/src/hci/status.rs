//! HCI error codes (Core Vol 1 Part F)

pub const SUCCESS: u8 = 0x00;
pub const UNKNOWN_COMMAND: u8 = 0x01;
pub const UNKNOWN_CONNECTION: u8 = 0x02;
pub const PAGE_TIMEOUT: u8 = 0x04;
pub const AUTHENTICATION_FAILURE: u8 = 0x05;
pub const PIN_OR_KEY_MISSING: u8 = 0x06;
pub const CONNECTION_TIMEOUT: u8 = 0x08;
pub const CONNECTION_ALREADY_EXISTS: u8 = 0x0B;
pub const COMMAND_DISALLOWED: u8 = 0x0C;
pub const REJECTED_LIMITED_RESOURCES: u8 = 0x0D;
pub const REJECTED_UNACCEPTABLE_ADDRESS: u8 = 0x0F;
pub const CONNECTION_ACCEPT_TIMEOUT: u8 = 0x10;
pub const UNSUPPORTED_PARAMETER: u8 = 0x11;
pub const REMOTE_USER_TERMINATED: u8 = 0x13;
pub const REMOTE_LOW_RESOURCES: u8 = 0x14;
pub const REMOTE_POWER_OFF: u8 = 0x15;
pub const LOCAL_HOST_TERMINATED: u8 = 0x16;
pub const PAIRING_NOT_ALLOWED: u8 = 0x18;
pub const UNSUPPORTED_REMOTE_FEATURE: u8 = 0x1A;
pub const UNSPECIFIED_ERROR: u8 = 0x1F;
pub const LMP_RESPONSE_TIMEOUT: u8 = 0x22;
pub const LMP_TRANSACTION_COLLISION: u8 = 0x23;
pub const DIFFERENT_TRANSACTION_COLLISION: u8 = 0x2A;
pub const INSUFFICIENT_SECURITY: u8 = 0x2F;
pub const MIC_FAILURE: u8 = 0x3D;
pub const FAILED_TO_BE_ESTABLISHED: u8 = 0x3E;

/// The code in words, for a log line
pub fn name(status: u8) -> &'static str {
    match status {
        SUCCESS => "success",
        UNKNOWN_COMMAND => "unknown HCI command",
        UNKNOWN_CONNECTION => "unknown connection",
        PAGE_TIMEOUT => "page timeout",
        AUTHENTICATION_FAILURE => "authentication failure",
        PIN_OR_KEY_MISSING => "PIN or key missing",
        CONNECTION_TIMEOUT => "connection timeout",
        CONNECTION_ALREADY_EXISTS => "connection already exists",
        COMMAND_DISALLOWED => "command disallowed",
        REJECTED_LIMITED_RESOURCES => "rejected: limited resources",
        REJECTED_UNACCEPTABLE_ADDRESS => "rejected: unacceptable address",
        CONNECTION_ACCEPT_TIMEOUT => "connection accept timeout",
        UNSUPPORTED_PARAMETER => "unsupported feature or parameter",
        REMOTE_USER_TERMINATED => "ended by the device",
        REMOTE_LOW_RESOURCES => "ended by the device: low resources",
        REMOTE_POWER_OFF => "ended by the device: power off",
        LOCAL_HOST_TERMINATED => "ended by this side",
        PAIRING_NOT_ALLOWED => "pairing not allowed",
        LMP_RESPONSE_TIMEOUT => "LMP response timeout",
        LMP_TRANSACTION_COLLISION => "LMP transaction collision",
        DIFFERENT_TRANSACTION_COLLISION => "different transaction collision",
        INSUFFICIENT_SECURITY => "insufficient security",
        MIC_FAILURE => "wrong encryption key",
        FAILED_TO_BE_ESTABLISHED => "the link failed to be established",
        _ => "other error",
    }
}
