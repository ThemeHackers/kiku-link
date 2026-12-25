//! HCI values a transport needs: the H4 packet types and the events a USB
//! transport reads or produces itself

// ---- HCI packet types (H4) ----
pub const HCI_COMMAND_DATA_PACKET: u8 = 0x01;
pub const HCI_ACL_DATA_PACKET: u8 = 0x02;
pub const HCI_SCO_DATA_PACKET: u8 = 0x03;
pub const HCI_EVENT_PACKET: u8 = 0x04;
pub const HCI_ISO_DATA_PACKET: u8 = 0x05;

// ---- HCI events ----
/// Number Of Completed Packets: the controller's send credits
pub const HCI_EVENT_NUMBER_OF_COMPLETED_PACKETS: u8 = 0x13;
/// An H2 transport's SCO send token ([`crate::HciBackend::is_h2`]): no
/// controller sends it; the transport delivers it as `[0x6F, 0]` whenever
/// the stack may hand it the next SCO packet. Its value is the one BTstack
/// reads for this purpose, and is part of the transport contract.
pub const HCI_EVENT_SCO_CAN_SEND_NOW: u8 = 0x6F;
