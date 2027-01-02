//! HCI commands (Core Vol 4 Part E, 7)

use super::{LeCommand, Role, SyncParams};
use crate::BdAddr;
use crate::wire::Put;

/// Opcodes: OGF << 10 | OCF
pub mod opcode {
    pub const CREATE_CONNECTION: u16 = 0x0405;
    pub const DISCONNECT: u16 = 0x0406;
    pub const CREATE_CONNECTION_CANCEL: u16 = 0x0408;
    pub const ACCEPT_CONNECTION_REQUEST: u16 = 0x0409;
    pub const REJECT_CONNECTION_REQUEST: u16 = 0x040A;
    pub const LINK_KEY_REQUEST_REPLY: u16 = 0x040B;
    pub const LINK_KEY_REQUEST_NEGATIVE_REPLY: u16 = 0x040C;
    pub const PIN_CODE_REQUEST_REPLY: u16 = 0x040D;
    pub const PIN_CODE_REQUEST_NEGATIVE_REPLY: u16 = 0x040E;
    pub const AUTHENTICATION_REQUESTED: u16 = 0x0411;
    pub const SET_CONNECTION_ENCRYPTION: u16 = 0x0413;
    pub const SETUP_SYNCHRONOUS_CONNECTION: u16 = 0x0428;
    pub const ACCEPT_SYNCHRONOUS_CONNECTION: u16 = 0x0429;
    pub const REJECT_SYNCHRONOUS_CONNECTION: u16 = 0x042A;
    pub const IO_CAPABILITY_REQUEST_REPLY: u16 = 0x042B;
    pub const USER_CONFIRMATION_REQUEST_REPLY: u16 = 0x042C;
    pub const USER_CONFIRMATION_REQUEST_NEGATIVE_REPLY: u16 = 0x042D;
    pub const USER_PASSKEY_REQUEST_NEGATIVE_REPLY: u16 = 0x042F;
    pub const REMOTE_OOB_DATA_REQUEST_NEGATIVE_REPLY: u16 = 0x0433;
    pub const IO_CAPABILITY_REQUEST_NEGATIVE_REPLY: u16 = 0x0434;
    pub const SWITCH_ROLE: u16 = 0x080B;
    pub const WRITE_DEFAULT_LINK_POLICY_SETTINGS: u16 = 0x080F;
    pub const SET_EVENT_MASK: u16 = 0x0C01;
    pub const RESET: u16 = 0x0C03;
    pub const WRITE_LOCAL_NAME: u16 = 0x0C13;
    pub const WRITE_PAGE_TIMEOUT: u16 = 0x0C18;
    pub const WRITE_SCAN_ENABLE: u16 = 0x0C1A;
    pub const WRITE_CLASS_OF_DEVICE: u16 = 0x0C24;
    pub const WRITE_AUTOMATIC_FLUSH_TIMEOUT: u16 = 0x0C28;
    pub const WRITE_SYNCHRONOUS_FLOW_CONTROL_ENABLE: u16 = 0x0C2F;
    pub const SET_AFH_HOST_CHANNEL_CLASSIFICATION: u16 = 0x0C3F;
    pub const WRITE_SIMPLE_PAIRING_MODE: u16 = 0x0C56;
    pub const WRITE_LE_HOST_SUPPORT: u16 = 0x0C6D;
    pub const WRITE_SECURE_CONNECTIONS_HOST_SUPPORT: u16 = 0x0C7A;
    pub const READ_LOCAL_VERSION: u16 = 0x1001;
    pub const READ_LOCAL_SUPPORTED_COMMANDS: u16 = 0x1002;
    pub const READ_LOCAL_SUPPORTED_FEATURES: u16 = 0x1003;
    pub const READ_BUFFER_SIZE: u16 = 0x1005;
    pub const READ_BD_ADDR: u16 = 0x1009;
    pub const READ_ENCRYPTION_KEY_SIZE: u16 = 0x1408;

    pub const INQUIRY: u16 = 0x0401;
    pub const INQUIRY_CANCEL: u16 = 0x0402;
    pub const REMOTE_NAME_REQUEST: u16 = 0x0419;
    pub const REMOTE_NAME_REQUEST_CANCEL: u16 = 0x041A;
    pub const WRITE_INQUIRY_MODE: u16 = 0x0C45;

    // About one link: the handle comes first
    pub const CHANGE_CONNECTION_PACKET_TYPE: u16 = 0x040F;
    pub const READ_REMOTE_SUPPORTED_FEATURES: u16 = 0x041B;
    pub const READ_REMOTE_VERSION: u16 = 0x041D;
    pub const QOS_SETUP: u16 = 0x0807;
    pub const WRITE_LINK_POLICY_SETTINGS: u16 = 0x080D;
    pub const READ_LINK_SUPERVISION_TIMEOUT: u16 = 0x0C36;
    pub const READ_FAILED_CONTACT_COUNTER: u16 = 0x1401;
    pub const READ_LINK_QUALITY: u16 = 0x1403;
    pub const READ_RSSI: u16 = 0x1405;
    pub const READ_AFH_CHANNEL_MAP: u16 = 0x1406;
    pub const READ_CLOCK: u16 = 0x1407;
}

/// The general inquiry's access code
const GENERAL_INQUIRY: [u8; 3] = [0x33, 0x8B, 0x9E];

/// A command, with what it takes. Keys are secrets: `Debug` hides them.
#[derive(Clone, PartialEq, Eq)]
pub enum Command {
    CreateConnection {
        addr: BdAddr,
        packet_types: u16,
        allow_role_switch: bool,
    },
    CreateConnectionCancel {
        addr: BdAddr,
    },
    Disconnect {
        handle: u16,
        reason: u8,
    },
    AcceptConnectionRequest {
        addr: BdAddr,
        role: Role,
    },
    RejectConnectionRequest {
        addr: BdAddr,
        reason: u8,
    },
    /// A voice link on the ACL link `handle`
    SetupSynchronousConnection {
        handle: u16,
        params: SyncParams,
    },
    AcceptSynchronousConnection {
        addr: BdAddr,
        params: SyncParams,
    },
    RejectSynchronousConnection {
        addr: BdAddr,
        reason: u8,
    },
    /// Number Of Completed Packets counts SCO data as well
    WriteSynchronousFlowControlEnable {
        on: bool,
    },
    LinkKeyRequestReply {
        addr: BdAddr,
        key: [u8; 16],
    },
    LinkKeyRequestNegativeReply {
        addr: BdAddr,
    },
    /// At most 16 digits
    PinCodeRequestReply {
        addr: BdAddr,
        pin: Vec<u8>,
    },
    PinCodeRequestNegativeReply {
        addr: BdAddr,
    },
    AuthenticationRequested {
        handle: u16,
    },
    SetConnectionEncryption {
        handle: u16,
        on: bool,
    },
    IoCapabilityRequestReply {
        addr: BdAddr,
        io_capability: u8,
        oob_present: u8,
        auth_requirements: u8,
    },
    IoCapabilityRequestNegativeReply {
        addr: BdAddr,
        reason: u8,
    },
    UserConfirmationRequestReply {
        addr: BdAddr,
    },
    UserConfirmationRequestNegativeReply {
        addr: BdAddr,
    },
    UserPasskeyRequestNegativeReply {
        addr: BdAddr,
    },
    RemoteOobDataRequestNegativeReply {
        addr: BdAddr,
    },
    SwitchRole {
        addr: BdAddr,
        role: Role,
    },
    WriteDefaultLinkPolicySettings {
        settings: u16,
    },
    SetEventMask {
        mask: u64,
    },
    Reset,
    /// Cut to 248 bytes
    WriteLocalName {
        name: String,
    },
    /// In slots of 0.625 ms
    WritePageTimeout {
        slots: u16,
    },
    /// Bit 0: inquiry scan, bit 1: page scan
    WriteScanEnable {
        scans: u8,
    },
    WriteClassOfDevice {
        class: u32,
    },
    /// In slots of 0.625 ms, 0: never
    WriteAutomaticFlushTimeout {
        handle: u16,
        slots: u16,
    },
    /// Bit n: channel n may be used (or nothing is known of it)
    SetAfhHostChannelClassification {
        map: [u8; 10],
    },
    WriteSimplePairingMode {
        on: bool,
    },
    /// This side has Bluetooth LE as well
    WriteLeHostSupport,
    /// Links are authenticated and encrypted with P-256 and AES-CCM where
    /// both ends can
    WriteSecureConnectionsHostSupport,
    ReadLocalVersion,
    ReadLocalSupportedCommands,
    ReadLocalSupportedFeatures,
    ReadBufferSize,
    ReadBdAddr,
    ReadEncryptionKeySize {
        handle: u16,
    },
    /// Looks for devices for `units` x 1.28 s
    Inquiry {
        units: u8,
    },
    InquiryCancel,
    /// Page scan repetition mode and clock offset as an inquiry gave them
    RemoteNameRequest {
        addr: BdAddr,
        repetition: u8,
        clock_offset: u16,
    },
    RemoteNameRequestCancel {
        addr: BdAddr,
    },
    /// 0: plain results, 1: with signal strength, 2: extended ones as well
    WriteInquiryMode {
        mode: u8,
    },
    Le(LeCommand),
    /// Any other command
    Raw {
        opcode: u16,
        params: Vec<u8>,
    },
}

/// The opcode only: parameters hold keys and addresses
impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Command(0x{:04X})", self.opcode())
    }
}

impl Command {
    pub fn opcode(&self) -> u16 {
        match self {
            Command::CreateConnection { .. } => opcode::CREATE_CONNECTION,
            Command::CreateConnectionCancel { .. } => opcode::CREATE_CONNECTION_CANCEL,
            Command::Disconnect { .. } => opcode::DISCONNECT,
            Command::AcceptConnectionRequest { .. } => opcode::ACCEPT_CONNECTION_REQUEST,
            Command::RejectConnectionRequest { .. } => opcode::REJECT_CONNECTION_REQUEST,
            Command::SetupSynchronousConnection { .. } => opcode::SETUP_SYNCHRONOUS_CONNECTION,
            Command::AcceptSynchronousConnection { .. } => opcode::ACCEPT_SYNCHRONOUS_CONNECTION,
            Command::RejectSynchronousConnection { .. } => opcode::REJECT_SYNCHRONOUS_CONNECTION,
            Command::WriteSynchronousFlowControlEnable { .. } => opcode::WRITE_SYNCHRONOUS_FLOW_CONTROL_ENABLE,
            Command::LinkKeyRequestReply { .. } => opcode::LINK_KEY_REQUEST_REPLY,
            Command::LinkKeyRequestNegativeReply { .. } => opcode::LINK_KEY_REQUEST_NEGATIVE_REPLY,
            Command::PinCodeRequestReply { .. } => opcode::PIN_CODE_REQUEST_REPLY,
            Command::PinCodeRequestNegativeReply { .. } => opcode::PIN_CODE_REQUEST_NEGATIVE_REPLY,
            Command::AuthenticationRequested { .. } => opcode::AUTHENTICATION_REQUESTED,
            Command::SetConnectionEncryption { .. } => opcode::SET_CONNECTION_ENCRYPTION,
            Command::IoCapabilityRequestReply { .. } => opcode::IO_CAPABILITY_REQUEST_REPLY,
            Command::IoCapabilityRequestNegativeReply { .. } => opcode::IO_CAPABILITY_REQUEST_NEGATIVE_REPLY,
            Command::UserConfirmationRequestReply { .. } => opcode::USER_CONFIRMATION_REQUEST_REPLY,
            Command::UserConfirmationRequestNegativeReply { .. } => opcode::USER_CONFIRMATION_REQUEST_NEGATIVE_REPLY,
            Command::UserPasskeyRequestNegativeReply { .. } => opcode::USER_PASSKEY_REQUEST_NEGATIVE_REPLY,
            Command::RemoteOobDataRequestNegativeReply { .. } => opcode::REMOTE_OOB_DATA_REQUEST_NEGATIVE_REPLY,
            Command::SwitchRole { .. } => opcode::SWITCH_ROLE,
            Command::WriteDefaultLinkPolicySettings { .. } => opcode::WRITE_DEFAULT_LINK_POLICY_SETTINGS,
            Command::SetEventMask { .. } => opcode::SET_EVENT_MASK,
            Command::Reset => opcode::RESET,
            Command::WriteLocalName { .. } => opcode::WRITE_LOCAL_NAME,
            Command::WritePageTimeout { .. } => opcode::WRITE_PAGE_TIMEOUT,
            Command::WriteScanEnable { .. } => opcode::WRITE_SCAN_ENABLE,
            Command::WriteClassOfDevice { .. } => opcode::WRITE_CLASS_OF_DEVICE,
            Command::WriteAutomaticFlushTimeout { .. } => opcode::WRITE_AUTOMATIC_FLUSH_TIMEOUT,
            Command::SetAfhHostChannelClassification { .. } => opcode::SET_AFH_HOST_CHANNEL_CLASSIFICATION,
            Command::WriteSimplePairingMode { .. } => opcode::WRITE_SIMPLE_PAIRING_MODE,
            Command::WriteLeHostSupport => opcode::WRITE_LE_HOST_SUPPORT,
            Command::WriteSecureConnectionsHostSupport => opcode::WRITE_SECURE_CONNECTIONS_HOST_SUPPORT,
            Command::ReadLocalVersion => opcode::READ_LOCAL_VERSION,
            Command::ReadLocalSupportedCommands => opcode::READ_LOCAL_SUPPORTED_COMMANDS,
            Command::ReadLocalSupportedFeatures => opcode::READ_LOCAL_SUPPORTED_FEATURES,
            Command::ReadBufferSize => opcode::READ_BUFFER_SIZE,
            Command::ReadBdAddr => opcode::READ_BD_ADDR,
            Command::ReadEncryptionKeySize { .. } => opcode::READ_ENCRYPTION_KEY_SIZE,
            Command::Inquiry { .. } => opcode::INQUIRY,
            Command::InquiryCancel => opcode::INQUIRY_CANCEL,
            Command::RemoteNameRequest { .. } => opcode::REMOTE_NAME_REQUEST,
            Command::RemoteNameRequestCancel { .. } => opcode::REMOTE_NAME_REQUEST_CANCEL,
            Command::WriteInquiryMode { .. } => opcode::WRITE_INQUIRY_MODE,
            Command::Le(c) => c.opcode(),
            Command::Raw { opcode, .. } => *opcode,
        }
    }

    /// The packet: opcode, parameter length, parameters
    pub fn encode(&self) -> Vec<u8> {
        let mut p = Vec::with_capacity(32);
        p.put_u16_le(self.opcode());
        p.put_u8(0);
        self.params(&mut p);
        // 255 bytes of parameters at most: only Raw could hold more
        p.truncate(3 + 255);
        p[2] = (p.len() - 3) as u8;
        p
    }

    fn params(&self, p: &mut Vec<u8>) {
        match self {
            Command::CreateConnection { addr, packet_types, allow_role_switch } => {
                p.put_addr(*addr);
                p.put_u16_le(*packet_types);
                p.put_u8(0x01); // page scan repetition mode R1: not known
                p.put_u8(0x00);
                p.put_u16_le(0x0000); // clock offset not known
                p.put_u8(u8::from(*allow_role_switch));
            }
            Command::Disconnect { handle, reason } => {
                p.put_u16_le(*handle);
                p.put_u8(*reason);
            }
            Command::AcceptConnectionRequest { addr, role } | Command::SwitchRole { addr, role } => {
                p.put_addr(*addr);
                p.put_u8(role.to_wire());
            }
            Command::SetupSynchronousConnection { handle, params } => {
                p.put_u16_le(*handle);
                params.put(p);
            }
            Command::AcceptSynchronousConnection { addr, params } => {
                p.put_addr(*addr);
                params.put(p);
            }
            Command::RejectConnectionRequest { addr, reason }
            | Command::RejectSynchronousConnection { addr, reason }
            | Command::IoCapabilityRequestNegativeReply { addr, reason } => {
                p.put_addr(*addr);
                p.put_u8(*reason);
            }
            Command::LinkKeyRequestReply { addr, key } => {
                p.put_addr(*addr);
                p.extend_from_slice(key);
            }
            Command::PinCodeRequestReply { addr, pin } => {
                let digits = &pin[..pin.len().min(16)];
                p.put_addr(*addr);
                p.put_u8(digits.len() as u8);
                p.extend_from_slice(digits);
                p.resize(3 + 6 + 1 + 16, 0);
            }
            Command::Inquiry { units } => {
                p.extend_from_slice(&GENERAL_INQUIRY);
                p.put_u8(*units);
                p.put_u8(0); // as many devices as there are
            }
            Command::RemoteNameRequest { addr, repetition, clock_offset } => {
                p.put_addr(*addr);
                p.put_u8(*repetition);
                p.put_u8(0);
                // The top bit: the offset is valid
                p.put_u16_le(if *clock_offset == 0 { 0 } else { *clock_offset | 0x8000 });
            }
            Command::WriteInquiryMode { mode } => p.put_u8(*mode),
            Command::CreateConnectionCancel { addr }
            | Command::RemoteNameRequestCancel { addr }
            | Command::LinkKeyRequestNegativeReply { addr }
            | Command::PinCodeRequestNegativeReply { addr }
            | Command::UserConfirmationRequestReply { addr }
            | Command::UserConfirmationRequestNegativeReply { addr }
            | Command::UserPasskeyRequestNegativeReply { addr }
            | Command::RemoteOobDataRequestNegativeReply { addr } => p.put_addr(*addr),
            Command::AuthenticationRequested { handle } | Command::ReadEncryptionKeySize { handle } => {
                p.put_u16_le(*handle);
            }
            Command::SetAfhHostChannelClassification { map } => p.extend_from_slice(map),
            Command::SetConnectionEncryption { handle, on } => {
                p.put_u16_le(*handle);
                p.put_u8(u8::from(*on));
            }
            Command::IoCapabilityRequestReply { addr, io_capability, oob_present, auth_requirements } => {
                p.put_addr(*addr);
                p.extend_from_slice(&[*io_capability, *oob_present, *auth_requirements]);
            }
            Command::WriteDefaultLinkPolicySettings { settings } => p.put_u16_le(*settings),
            Command::SetEventMask { mask } => p.extend_from_slice(&mask.to_le_bytes()),
            Command::WriteLocalName { name } => {
                let mut end = name.len().min(248);
                while !name.is_char_boundary(end) {
                    end -= 1;
                }
                p.extend_from_slice(&name.as_bytes()[..end]);
                p.resize(3 + 248, 0);
            }
            Command::WritePageTimeout { slots } => p.put_u16_le(*slots),
            Command::WriteScanEnable { scans } => p.put_u8(*scans),
            Command::WriteClassOfDevice { class } => p.extend_from_slice(&class.to_le_bytes()[..3]),
            Command::WriteAutomaticFlushTimeout { handle, slots } => {
                p.put_u16_le(*handle);
                p.put_u16_le(*slots);
            }
            Command::WriteSimplePairingMode { on } | Command::WriteSynchronousFlowControlEnable { on } => {
                p.put_u8(u8::from(*on));
            }
            // LE, and not both kinds of link to one device at once
            Command::WriteLeHostSupport => p.extend_from_slice(&[1, 0]),
            Command::WriteSecureConnectionsHostSupport => p.put_u8(1),
            Command::Le(c) => c.params(p),
            Command::Reset
            | Command::InquiryCancel
            | Command::ReadLocalVersion
            | Command::ReadLocalSupportedCommands
            | Command::ReadLocalSupportedFeatures
            | Command::ReadBufferSize
            | Command::ReadBdAddr => {}
            Command::Raw { params, .. } => p.extend_from_slice(params),
        }
    }

    /// The connection handle the command is about, if any
    pub fn handle(&self) -> Option<u16> {
        match self {
            Command::Disconnect { handle, .. }
            | Command::AuthenticationRequested { handle }
            | Command::ReadEncryptionKeySize { handle }
            | Command::SetConnectionEncryption { handle, .. }
            | Command::SetupSynchronousConnection { handle, .. }
            | Command::WriteAutomaticFlushTimeout { handle, .. } => Some(*handle),
            Command::Le(c) => c.handle(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDR: BdAddr = BdAddr([0x00, 0xA2, 0xD0, 0x00, 0x00, 0x02]);

    #[test]
    fn plain_commands() {
        assert_eq!(Command::Reset.encode(), [0x03, 0x0C, 0]);
        assert_eq!(Command::ReadBdAddr.encode(), [0x09, 0x10, 0]);
        assert_eq!(Command::WriteScanEnable { scans: 2 }.encode(), [0x1A, 0x0C, 1, 2]);
        assert_eq!(Command::WriteClassOfDevice { class: 0x200428 }.encode(), [0x24, 0x0C, 3, 0x28, 0x04, 0x20]);
        assert_eq!(Command::Disconnect { handle: 0x0123, reason: 0x13 }.encode(), [0x06, 0x04, 3, 0x23, 0x01, 0x13]);
        assert_eq!(
            Command::SetEventMask { mask: 0x3DBF_F807_FFFB_FFFF }.encode(),
            [0x01, 0x0C, 8, 0xFF, 0xFF, 0xFB, 0xFF, 0x07, 0xF8, 0xBF, 0x3D]
        );
        assert_eq!(
            Command::WriteAutomaticFlushTimeout { handle: 1, slots: 160 }.encode(),
            [0x28, 0x0C, 4, 1, 0, 0xA0, 0]
        );
        assert_eq!(Command::ReadEncryptionKeySize { handle: 1 }.encode(), [0x08, 0x14, 2, 1, 0]);
        let map = [1, 2, 3, 4, 5, 6, 7, 8, 9, 0x7F];
        let afh = Command::SetAfhHostChannelClassification { map }.encode();
        assert_eq!((&afh[..3], &afh[3..]), (&[0x3F, 0x0C, 10][..], &map[..]));
    }

    #[test]
    fn create_connection() {
        let c = Command::CreateConnection { addr: ADDR, packet_types: 0xCC18, allow_role_switch: true };
        assert_eq!(c.encode(), [0x05, 0x04, 13, 0x02, 0, 0, 0xD0, 0xA2, 0, 0x18, 0xCC, 1, 0, 0, 0, 1]);
    }

    #[test]
    fn voice_links() {
        let params = SyncParams { max_latency: 13, voice_setting: 0x0063, retransmission: 2, packet_types: 0x0388 };
        let setup = Command::SetupSynchronousConnection { handle: 0x0123, params }.encode();
        let sent = [0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 13, 0, 0x63, 0, 2, 0x88, 0x03];
        assert_eq!((&setup[..5], &setup[5..]), (&[0x28, 0x04, 17, 0x23, 0x01][..], &sent[..]));
        let accept = Command::AcceptSynchronousConnection { addr: ADDR, params }.encode();
        assert_eq!((&accept[..3], &accept[9..]), (&[0x29, 0x04, 21][..], &sent[..]));
        let reject = Command::RejectSynchronousConnection { addr: ADDR, reason: 0x0D };
        assert_eq!(reject.encode(), [0x2A, 0x04, 7, 0x02, 0, 0, 0xD0, 0xA2, 0, 0x0D]);
        assert_eq!(Command::WriteSynchronousFlowControlEnable { on: true }.encode(), [0x2F, 0x0C, 1, 1]);
    }

    #[test]
    fn looking_for_devices() {
        assert_eq!(Command::Inquiry { units: 8 }.encode(), [0x01, 0x04, 5, 0x33, 0x8B, 0x9E, 8, 0]);
        let name = |clock_offset| Command::RemoteNameRequest { addr: ADDR, repetition: 1, clock_offset }.encode();
        assert_eq!(name(0x1234), [0x19, 0x04, 10, 0x02, 0, 0, 0xD0, 0xA2, 0, 1, 0, 0x34, 0x92]);
        assert_eq!(name(0)[11..], [0, 0]);
    }

    #[test]
    fn pairing_commands() {
        let io =
            Command::IoCapabilityRequestReply { addr: ADDR, io_capability: 3, oob_present: 0, auth_requirements: 4 };
        assert_eq!(io.encode(), [0x2B, 0x04, 9, 0x02, 0, 0, 0xD0, 0xA2, 0, 3, 0, 4]);
        let pin = Command::PinCodeRequestReply { addr: ADDR, pin: b"0000".to_vec() }.encode();
        assert_eq!(pin.len(), 3 + 23);
        assert_eq!(&pin[..14], [0x0D, 0x04, 23, 0x02, 0, 0, 0xD0, 0xA2, 0, 4, b'0', b'0', b'0', b'0']);
        let key = Command::LinkKeyRequestReply { addr: ADDR, key: [7; 16] };
        assert_eq!(key.encode()[2], 22);
        assert_eq!(format!("{key:?}"), "Command(0x040B)");
    }

    #[test]
    fn a_name_fills_its_field_and_is_cut_on_a_character() {
        let p = Command::WriteLocalName { name: "PC".into() }.encode();
        assert_eq!((p.len(), p[2], &p[3..6]), (251, 248, &b"PC\0"[..]));
        let long = Command::WriteLocalName { name: format!("{}\u{3042}", "a".repeat(247)) }.encode();
        assert_eq!((long.len(), long[3 + 246], long[3 + 247]), (251, b'a', 0));
    }

    #[test]
    fn raw_parameters_never_exceed_the_length_byte() {
        let p = Command::Raw { opcode: 0xFC01, params: vec![1; 300] }.encode();
        assert_eq!((p.len(), p[2]), (258, 255));
    }
}
