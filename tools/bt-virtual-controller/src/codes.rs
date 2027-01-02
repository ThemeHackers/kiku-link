//! Packet types, event codes and error codes of HCI.

/// H4 packet types (Core Vol 4 Part A)
pub mod h4 {
    pub const COMMAND: u8 = 1;
    pub const ACL: u8 = 2;
    pub const SCO: u8 = 3;
    pub const EVENT: u8 = 4;
    pub const ISO: u8 = 5;
}

/// Event codes (Core Vol 4 Part E, 7.7)
pub mod event {
    pub const INQUIRY_COMPLETE: u8 = 0x01;
    pub const INQUIRY_RESULT: u8 = 0x02;
    pub const CONNECTION_COMPLETE: u8 = 0x03;
    pub const CONNECTION_REQUEST: u8 = 0x04;
    pub const DISCONNECTION_COMPLETE: u8 = 0x05;
    pub const AUTHENTICATION_COMPLETE: u8 = 0x06;
    pub const REMOTE_NAME_REQUEST_COMPLETE: u8 = 0x07;
    pub const ENCRYPTION_CHANGE: u8 = 0x08;
    pub const READ_REMOTE_SUPPORTED_FEATURES_COMPLETE: u8 = 0x0B;
    pub const READ_REMOTE_VERSION_COMPLETE: u8 = 0x0C;
    pub const QOS_SETUP_COMPLETE: u8 = 0x0D;
    pub const COMMAND_COMPLETE: u8 = 0x0E;
    pub const COMMAND_STATUS: u8 = 0x0F;
    pub const FLUSH_OCCURRED: u8 = 0x11;
    pub const ROLE_CHANGE: u8 = 0x12;
    pub const NUMBER_OF_COMPLETED_PACKETS: u8 = 0x13;
    pub const MODE_CHANGE: u8 = 0x14;
    pub const LINK_KEY_REQUEST: u8 = 0x17;
    pub const LINK_KEY_NOTIFICATION: u8 = 0x18;
    pub const DATA_BUFFER_OVERFLOW: u8 = 0x1A;
    pub const READ_CLOCK_OFFSET_COMPLETE: u8 = 0x1C;
    pub const CONNECTION_PACKET_TYPE_CHANGED: u8 = 0x1D;
    pub const INQUIRY_RESULT_WITH_RSSI: u8 = 0x22;
    pub const READ_REMOTE_EXTENDED_FEATURES_COMPLETE: u8 = 0x23;
    pub const SYNCHRONOUS_CONNECTION_COMPLETE: u8 = 0x2C;
    pub const SYNCHRONOUS_CONNECTION_CHANGED: u8 = 0x2D;
    pub const EXTENDED_INQUIRY_RESULT: u8 = 0x2F;
    pub const ENCRYPTION_KEY_REFRESH_COMPLETE: u8 = 0x30;
    pub const IO_CAPABILITY_REQUEST: u8 = 0x31;
    pub const IO_CAPABILITY_RESPONSE: u8 = 0x32;
    pub const USER_CONFIRMATION_REQUEST: u8 = 0x33;
    pub const USER_PASSKEY_REQUEST: u8 = 0x34;
    pub const SIMPLE_PAIRING_COMPLETE: u8 = 0x36;
    pub const LINK_SUPERVISION_TIMEOUT_CHANGED: u8 = 0x38;
    pub const USER_PASSKEY_NOTIFICATION: u8 = 0x3B;
    pub const KEYPRESS_NOTIFICATION: u8 = 0x3C;
    /// An event of LE: its own code is the first parameter ([`super::le_event`])
    pub const LE_META: u8 = 0x3E;
}

/// Subevent codes of the LE Meta event (Core Vol 4 Part E, 7.7.65)
pub mod le_event {
    pub const CONNECTION_COMPLETE: u8 = 0x01;
    pub const ADVERTISING_REPORT: u8 = 0x02;
    pub const CONNECTION_UPDATE_COMPLETE: u8 = 0x03;
    pub const READ_REMOTE_FEATURES_COMPLETE: u8 = 0x04;
    pub const LONG_TERM_KEY_REQUEST: u8 = 0x05;
    pub const REMOTE_CONNECTION_PARAMETER_REQUEST: u8 = 0x06;
    pub const DATA_LENGTH_CHANGE: u8 = 0x07;
    pub const ENHANCED_CONNECTION_COMPLETE: u8 = 0x0A;
    pub const PHY_UPDATE_COMPLETE: u8 = 0x0C;
    pub const EXTENDED_ADVERTISING_REPORT: u8 = 0x0D;
    pub const PERIODIC_ADVERTISING_SYNC_ESTABLISHED: u8 = 0x0E;
    pub const PERIODIC_ADVERTISING_REPORT: u8 = 0x0F;
    pub const PERIODIC_ADVERTISING_SYNC_LOST: u8 = 0x10;
    pub const SCAN_TIMEOUT: u8 = 0x11;
    pub const ADVERTISING_SET_TERMINATED: u8 = 0x12;
    pub const SCAN_REQUEST_RECEIVED: u8 = 0x13;
    pub const CIS_ESTABLISHED: u8 = 0x19;
    pub const CIS_REQUEST: u8 = 0x1A;
    pub const CREATE_BIG_COMPLETE: u8 = 0x1B;
    pub const TERMINATE_BIG_COMPLETE: u8 = 0x1C;
    pub const BIG_SYNC_ESTABLISHED: u8 = 0x1D;
    pub const BIG_SYNC_LOST: u8 = 0x1E;
    pub const BIGINFO_ADVERTISING_REPORT: u8 = 0x22;
}

/// Error codes (Core Vol 1 Part F)
pub mod error {
    pub const SUCCESS: u8 = 0x00;
    pub const UNKNOWN_COMMAND: u8 = 0x01;
    pub const UNKNOWN_CONNECTION: u8 = 0x02;
    pub const PAGE_TIMEOUT: u8 = 0x04;
    pub const AUTHENTICATION_FAILURE: u8 = 0x05;
    pub const PIN_OR_KEY_MISSING: u8 = 0x06;
    pub const MEMORY_CAPACITY_EXCEEDED: u8 = 0x07;
    pub const CONNECTION_TIMEOUT: u8 = 0x08;
    pub const SYNCHRONOUS_LIMIT_EXCEEDED: u8 = 0x0A;
    pub const CONNECTION_ALREADY_EXISTS: u8 = 0x0B;
    pub const COMMAND_DISALLOWED: u8 = 0x0C;
    pub const REJECTED_LIMITED_RESOURCES: u8 = 0x0D;
    pub const REJECTED_UNACCEPTABLE_ADDRESS: u8 = 0x0F;
    pub const CONNECTION_ACCEPT_TIMEOUT: u8 = 0x10;
    pub const UNSUPPORTED_PARAMETER: u8 = 0x11;
    pub const INVALID_PARAMETERS: u8 = 0x12;
    pub const REMOTE_USER_TERMINATED: u8 = 0x13;
    pub const LOCAL_HOST_TERMINATED: u8 = 0x16;
    pub const PAIRING_NOT_ALLOWED: u8 = 0x18;
    pub const UNSUPPORTED_REMOTE_FEATURE: u8 = 0x1A;
    pub const SCO_INTERVAL_REJECTED: u8 = 0x1C;
    pub const SCO_AIR_MODE_REJECTED: u8 = 0x1D;
    pub const ROLE_CHANGE_NOT_ALLOWED: u8 = 0x21;
    pub const LMP_RESPONSE_TIMEOUT: u8 = 0x22;
    pub const LMP_COLLISION: u8 = 0x23;
    pub const LMP_PDU_NOT_ALLOWED: u8 = 0x24;
    pub const ENCRYPTION_MODE_NOT_ACCEPTABLE: u8 = 0x25;
    pub const DIFFERENT_TRANSACTION_COLLISION: u8 = 0x2A;
    pub const INSUFFICIENT_SECURITY: u8 = 0x2F;
    pub const ADVERTISING_TIMEOUT: u8 = 0x3C;
    pub const MIC_FAILURE: u8 = 0x3D;
    pub const NOT_ESTABLISHED: u8 = 0x3E;
    pub const UNKNOWN_ADVERTISING_SET: u8 = 0x42;
    pub const LIMIT_REACHED: u8 = 0x43;
    pub const CANCELLED_BY_HOST: u8 = 0x44;
}
