//! The services a device lists in SDP, and the maker its Device ID record
//! gives.

pub use media_queue::stats::{DeviceId, ID_SOURCE_BLUETOOTH, ID_SOURCE_USB};

/// One SDP record: its service class UUIDs (the 128-bit form, lowercase),
/// its name and its RFCOMM channel, if it has them; the Device ID record
/// also its ids
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SdpRecord {
    pub classes: Vec<String>,
    pub name: Option<String>,
    /// The RFCOMM channel of its protocol descriptor list (1 to 30)
    pub rfcomm_channel: Option<u8>,
    pub device_id: Option<DeviceId>,
}

/// The Device ID of the records a device lists, if it has one
pub fn device_id(records: &[SdpRecord]) -> Option<DeviceId> {
    records.iter().find_map(|r| r.device_id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServicesError {
    /// No link to the device (or the stack is not running)
    NotConnected,
    /// Another query runs
    Busy,
    /// No answer in time, or the link went down meanwhile
    NoAnswer,
    /// The stack or the device refused (the stack's status: BTstack's
    /// today)
    Failed(u8),
}
