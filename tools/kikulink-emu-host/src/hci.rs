//! Numbers of HCI (Core Vol 4 Part E).

pub mod h4 {
    pub const COMMAND: u8 = 1;
    pub const ACL: u8 = 2;
    pub const SCO: u8 = 3;
    pub const EVENT: u8 = 4;
    pub const ISO: u8 = 5;
}

pub mod command {
    pub const INQUIRY: u16 = 0x0401;
    pub const INQUIRY_CANCEL: u16 = 0x0402;
    pub const CREATE_CONNECTION: u16 = 0x0405;
    pub const DISCONNECT: u16 = 0x0406;
    pub const CREATE_CONNECTION_CANCEL: u16 = 0x0408;
    pub const ACCEPT_CONNECTION: u16 = 0x0409;
    pub const REJECT_CONNECTION: u16 = 0x040A;
    pub const LINK_KEY_REPLY: u16 = 0x040B;
    pub const LINK_KEY_NEGATIVE_REPLY: u16 = 0x040C;
    pub const PIN_CODE_NEGATIVE_REPLY: u16 = 0x040E;
    pub const AUTHENTICATE: u16 = 0x0411;
    pub const SET_ENCRYPTION: u16 = 0x0413;
    pub const REMOTE_NAME: u16 = 0x0419;
    pub const SETUP_SYNCHRONOUS_CONNECTION: u16 = 0x0428;
    pub const ACCEPT_SYNCHRONOUS_CONNECTION: u16 = 0x0429;
    pub const REJECT_SYNCHRONOUS_CONNECTION: u16 = 0x042A;
    pub const IO_CAPABILITY_REPLY: u16 = 0x042B;
    pub const CONFIRMATION_REPLY: u16 = 0x042C;
    pub const PASSKEY_REPLY: u16 = 0x042E;
    pub const PASSKEY_NEGATIVE_REPLY: u16 = 0x042F;
    pub const WRITE_DEFAULT_LINK_POLICY: u16 = 0x080F;
    pub const SET_EVENT_MASK: u16 = 0x0C01;
    pub const RESET: u16 = 0x0C03;
    pub const WRITE_LOCAL_NAME: u16 = 0x0C13;
    pub const WRITE_PAGE_TIMEOUT: u16 = 0x0C18;
    pub const WRITE_SCAN_ENABLE: u16 = 0x0C1A;
    pub const WRITE_CLASS_OF_DEVICE: u16 = 0x0C24;
    pub const WRITE_SYNCHRONOUS_FLOW_CONTROL: u16 = 0x0C2F;
    pub const WRITE_INQUIRY_SCAN_TYPE: u16 = 0x0C43;
    pub const WRITE_INQUIRY_MODE: u16 = 0x0C45;
    pub const WRITE_EXTENDED_INQUIRY_RESPONSE: u16 = 0x0C52;
    pub const WRITE_SIMPLE_PAIRING_MODE: u16 = 0x0C56;
    pub const WRITE_LE_HOST_SUPPORT: u16 = 0x0C6D;
    pub const WRITE_SECURE_CONNECTIONS_SUPPORT: u16 = 0x0C7A;
    pub const READ_LOCAL_COMMANDS: u16 = 0x1002;
    pub const READ_BUFFER_SIZE: u16 = 0x1005;
    pub const READ_BD_ADDR: u16 = 0x1009;
    pub const LE_SET_EVENT_MASK: u16 = 0x2001;
    pub const LE_READ_BUFFER_SIZE: u16 = 0x2002;
    pub const LE_SET_RANDOM_ADDRESS: u16 = 0x2005;
    pub const LE_SET_ADVERTISING_PARAMETERS: u16 = 0x2006;
    pub const LE_SET_ADVERTISING_DATA: u16 = 0x2008;
    pub const LE_SET_SCAN_RESPONSE_DATA: u16 = 0x2009;
    pub const LE_SET_ADVERTISING_ENABLE: u16 = 0x200A;
    pub const LE_SET_SCAN_PARAMETERS: u16 = 0x200B;
    pub const LE_SET_SCAN_ENABLE: u16 = 0x200C;
    pub const LE_CREATE_CONNECTION: u16 = 0x200D;
    pub const LE_CREATE_CONNECTION_CANCEL: u16 = 0x200E;
    pub const LE_CLEAR_ACCEPT_LIST: u16 = 0x2010;
    pub const LE_ADD_TO_ACCEPT_LIST: u16 = 0x2011;
    pub const LE_CONNECTION_UPDATE: u16 = 0x2013;
    pub const LE_ENABLE_ENCRYPTION: u16 = 0x2019;
    pub const LE_LONG_TERM_KEY_REPLY: u16 = 0x201A;
    pub const LE_LONG_TERM_KEY_NEGATIVE_REPLY: u16 = 0x201B;
    pub const LE_CONNECTION_PARAMETER_REPLY: u16 = 0x2020;
    pub const LE_ADD_TO_RESOLVING_LIST: u16 = 0x2027;
    pub const LE_CLEAR_RESOLVING_LIST: u16 = 0x2029;
    pub const LE_SET_ADDRESS_RESOLUTION_ENABLE: u16 = 0x202D;
    pub const LE_SET_EXTENDED_ADVERTISING_PARAMETERS: u16 = 0x2036;
    pub const LE_SET_EXTENDED_ADVERTISING_DATA: u16 = 0x2037;
    pub const LE_SET_EXTENDED_SCAN_RESPONSE_DATA: u16 = 0x2038;
    pub const LE_SET_EXTENDED_ADVERTISING_ENABLE: u16 = 0x2039;
    pub const LE_SET_EXTENDED_SCAN_PARAMETERS: u16 = 0x2041;
    pub const LE_SET_EXTENDED_SCAN_ENABLE: u16 = 0x2042;
    pub const LE_EXTENDED_CREATE_CONNECTION: u16 = 0x2043;
    pub const LE_PERIODIC_ADVERTISING_CREATE_SYNC: u16 = 0x2044;
    pub const LE_PERIODIC_ADVERTISING_CREATE_SYNC_CANCEL: u16 = 0x2045;
    pub const LE_PERIODIC_ADVERTISING_TERMINATE_SYNC: u16 = 0x2046;
    pub const LE_ACCEPT_CIS_REQUEST: u16 = 0x2066;
    pub const LE_REJECT_CIS_REQUEST: u16 = 0x2067;
    pub const LE_BIG_CREATE_SYNC: u16 = 0x206B;
    pub const LE_BIG_TERMINATE_SYNC: u16 = 0x206C;
    pub const LE_SETUP_ISO_DATA_PATH: u16 = 0x206E;
    pub const LE_REMOVE_ISO_DATA_PATH: u16 = 0x206F;
    pub const LE_SET_HOST_FEATURE: u16 = 0x2074;
}

/// Where a command is in the answer of Read Local Supported Commands (6.27)
pub(crate) const COMMAND_BITS: &[(u16, (usize, u8))] = &[
    (command::WRITE_SYNCHRONOUS_FLOW_CONTROL, (10, 4)),
    (command::WRITE_INQUIRY_SCAN_TYPE, (12, 5)),
    (command::WRITE_LE_HOST_SUPPORT, (24, 6)),
    (command::LE_SET_EVENT_MASK, (25, 0)),
    (command::WRITE_SECURE_CONNECTIONS_SUPPORT, (32, 3)),
    (command::LE_SET_EXTENDED_SCAN_PARAMETERS, (37, 5)),
];

pub mod event {
    pub const INQUIRY_COMPLETE: u8 = 0x01;
    pub const INQUIRY_RESULT: u8 = 0x02;
    pub const CONNECTION_COMPLETE: u8 = 0x03;
    pub const CONNECTION_REQUEST: u8 = 0x04;
    pub const DISCONNECTION_COMPLETE: u8 = 0x05;
    pub const AUTHENTICATION_COMPLETE: u8 = 0x06;
    pub const REMOTE_NAME_COMPLETE: u8 = 0x07;
    pub const ENCRYPTION_CHANGE: u8 = 0x08;
    pub const COMMAND_COMPLETE: u8 = 0x0E;
    pub const COMMAND_STATUS: u8 = 0x0F;
    pub const COMPLETED_PACKETS: u8 = 0x13;
    pub const PIN_CODE_REQUEST: u8 = 0x16;
    pub const LINK_KEY_REQUEST: u8 = 0x17;
    pub const LINK_KEY_NOTIFICATION: u8 = 0x18;
    pub const INQUIRY_RESULT_WITH_RSSI: u8 = 0x22;
    pub const SYNCHRONOUS_CONNECTION_COMPLETE: u8 = 0x2C;
    pub const EXTENDED_INQUIRY_RESULT: u8 = 0x2F;
    pub const ENCRYPTION_KEY_REFRESH: u8 = 0x30;
    pub const IO_CAPABILITY_REQUEST: u8 = 0x31;
    pub const CONFIRMATION_REQUEST: u8 = 0x33;
    pub const PASSKEY_REQUEST: u8 = 0x34;
    pub const SIMPLE_PAIRING_COMPLETE: u8 = 0x36;
    pub const PASSKEY_NOTIFICATION: u8 = 0x3B;
    pub const LE_META: u8 = 0x3E;
}

pub mod le_event {
    pub const CONNECTION_COMPLETE: u8 = 0x01;
    pub const ADVERTISING_REPORT: u8 = 0x02;
    pub const CONNECTION_UPDATE_COMPLETE: u8 = 0x03;
    pub const LONG_TERM_KEY_REQUEST: u8 = 0x05;
    pub const CONNECTION_PARAMETER_REQUEST: u8 = 0x06;
    pub const ENHANCED_CONNECTION_COMPLETE: u8 = 0x0A;
    pub const EXTENDED_ADVERTISING_REPORT: u8 = 0x0D;
    pub const PERIODIC_ADVERTISING_SYNC_ESTABLISHED: u8 = 0x0E;
    pub const PERIODIC_ADVERTISING_REPORT: u8 = 0x0F;
    pub const PERIODIC_ADVERTISING_SYNC_LOST: u8 = 0x10;
    pub const CIS_ESTABLISHED: u8 = 0x19;
    pub const CIS_REQUEST: u8 = 0x1A;
    pub const BIG_SYNC_ESTABLISHED: u8 = 0x1D;
    pub const BIG_SYNC_LOST: u8 = 0x1E;
    pub const BIGINFO_ADVERTISING_REPORT: u8 = 0x22;
}

pub mod error {
    pub const PAGE_TIMEOUT: u8 = 0x04;
    pub const REMOTE_USER_TERMINATED: u8 = 0x13;
    pub const REMOTE_POWER_OFF: u8 = 0x15;
}

/// An error code by name (Core Vol 1 Part F). Scenarios look for parts of
/// these names.
pub fn error_name(status: u8) -> &'static str {
    match status {
        0x00 => "SUCCESS",
        0x01 => "UNKNOWN_HCI_COMMAND_ERROR",
        0x02 => "UNKNOWN_CONNECTION_IDENTIFIER_ERROR",
        0x03 => "HARDWARE_FAILURE_ERROR",
        0x04 => "PAGE_TIMEOUT_ERROR",
        0x05 => "AUTHENTICATION_FAILURE_ERROR",
        0x06 => "PIN_OR_KEY_MISSING_ERROR",
        0x07 => "MEMORY_CAPACITY_EXCEEDED_ERROR",
        0x08 => "CONNECTION_TIMEOUT_ERROR",
        0x09 => "CONNECTION_LIMIT_EXCEEDED_ERROR",
        0x0B => "CONNECTION_ALREADY_EXISTS_ERROR",
        0x0C => "COMMAND_DISALLOWED_ERROR",
        0x0D => "CONNECTION_REJECTED_DUE_TO_LIMITED_RESOURCES_ERROR",
        0x0E => "CONNECTION_REJECTED_DUE_TO_SECURITY_REASONS_ERROR",
        0x0F => "CONNECTION_REJECTED_DUE_TO_UNACCEPTABLE_BD_ADDR_ERROR",
        0x10 => "CONNECTION_ACCEPT_TIMEOUT_ERROR",
        0x11 => "UNSUPPORTED_FEATURE_OR_PARAMETER_VALUE_ERROR",
        0x12 => "INVALID_COMMAND_PARAMETERS_ERROR",
        0x13 => "REMOTE_USER_TERMINATED_CONNECTION_ERROR",
        0x14 => "REMOTE_DEVICE_TERMINATED_CONNECTION_DUE_TO_LOW_RESOURCES_ERROR",
        0x15 => "REMOTE_DEVICE_TERMINATED_CONNECTION_DUE_TO_POWER_OFF_ERROR",
        0x16 => "CONNECTION_TERMINATED_BY_LOCAL_HOST_ERROR",
        0x18 => "PAIRING_NOT_ALLOWED_ERROR",
        0x1A => "UNSUPPORTED_REMOTE_FEATURE_ERROR",
        0x1F => "UNSPECIFIED_ERROR",
        0x22 => "LINK_LAYER_RESPONSE_TIMEOUT_ERROR",
        0x23 => "LINK_LAYER_PROCEDURE_COLLISION_ERROR",
        0x25 => "ENCRYPTION_MODE_NOT_ACCEPTABLE_ERROR",
        0x29 => "PAIRING_WITH_UNIT_KEY_NOT_SUPPORTED_ERROR",
        0x2A => "DIFFERENT_TRANSACTION_COLLISION_ERROR",
        0x2F => "INSUFFICIENT_SECURITY_ERROR",
        0x3A => "CONTROLLER_BUSY_ERROR",
        0x3B => "UNACCEPTABLE_CONNECTION_PARAMETERS_ERROR",
        0x3C => "ADVERTISING_TIMEOUT_ERROR",
        0x3D => "CONNECTION_TERMINATED_DUE_TO_MIC_FAILURE_ERROR",
        0x3E => "CONNECTION_FAILED_TO_BE_ESTABLISHED_ERROR",
        _ => "HCI error",
    }
}

/// The length of the packet that `bytes` starts with, its H4 type byte left
/// out, for what a controller sends. None: more bytes are needed
pub fn length_from_controller(packet_type: u8, bytes: &[u8]) -> Result<Option<usize>, String> {
    let at = |i: usize| bytes.get(i).copied().map(usize::from);
    let two = |i: usize| Some(at(i)? | at(i + 1)? << 8);
    Ok(match packet_type {
        h4::EVENT => at(1).map(|n| 2 + n),
        h4::ACL => two(2).map(|n| 4 + n),
        h4::SCO => at(2).map(|n| 3 + n),
        h4::ISO => two(2).map(|n| 4 + (n & 0x3FFF)),
        other => return Err(format!("the controller sent a packet of the unknown type 0x{other:02X}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_are_measured_from_their_start() {
        let event = [0x0E, 4, 1, 3, 12, 0];
        assert_eq!(length_from_controller(h4::EVENT, &event[..1]), Ok(None));
        assert_eq!(length_from_controller(h4::EVENT, &event), Ok(Some(event.len())));
        assert_eq!(length_from_controller(h4::ACL, &[1, 0x20, 2]), Ok(None));
        assert_eq!(length_from_controller(h4::ACL, &[1, 0x20, 2, 1, 9]), Ok(Some(4 + 0x102)));
        assert!(length_from_controller(9, &event).is_err());
    }
}
