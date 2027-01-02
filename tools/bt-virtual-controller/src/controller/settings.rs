//! What the host writes and reads back (Core Vol 4 Part E, 7.3).

use std::collections::BTreeMap;

use super::Controller;
use crate::codes::error;
use crate::commands as cmd;
use crate::wire::{Params, Reader};

/// Values with a command that writes them and one that reads them, by the
/// one that reads: (read, write, value after a reset)
const VALUES: &[(u16, u16, &[u8])] = &[
    (cmd::READ_LOCAL_NAME, cmd::WRITE_LOCAL_NAME, &[0; 248]),
    // 5.06 s and 5.12 s
    (cmd::READ_CONNECTION_ACCEPT_TIMEOUT, cmd::WRITE_CONNECTION_ACCEPT_TIMEOUT, &[0xA0, 0x1F]),
    (cmd::READ_PAGE_TIMEOUT, cmd::WRITE_PAGE_TIMEOUT, &[0x00, 0x20]),
    (cmd::READ_SCAN_ENABLE, cmd::WRITE_SCAN_ENABLE, &[0]),
    (cmd::READ_PAGE_SCAN_ACTIVITY, cmd::WRITE_PAGE_SCAN_ACTIVITY, &[0x00, 0x08, 0x12, 0x00]),
    (cmd::READ_INQUIRY_SCAN_ACTIVITY, cmd::WRITE_INQUIRY_SCAN_ACTIVITY, &[0x00, 0x10, 0x12, 0x00]),
    (cmd::READ_CLASS_OF_DEVICE, cmd::WRITE_CLASS_OF_DEVICE, &[0; 3]),
    (cmd::READ_VOICE_SETTING, cmd::WRITE_VOICE_SETTING, &[0x60, 0x00]),
    (cmd::READ_INQUIRY_SCAN_TYPE, cmd::WRITE_INQUIRY_SCAN_TYPE, &[0]),
    (cmd::READ_INQUIRY_MODE, cmd::WRITE_INQUIRY_MODE, &[0]),
    (cmd::READ_PAGE_SCAN_TYPE, cmd::WRITE_PAGE_SCAN_TYPE, &[0]),
    // Whether FEC is asked for, then the data
    (cmd::READ_EXTENDED_INQUIRY_RESPONSE, cmd::WRITE_EXTENDED_INQUIRY_RESPONSE, &[0; 241]),
    (cmd::READ_SIMPLE_PAIRING_MODE, cmd::WRITE_SIMPLE_PAIRING_MODE, &[0]),
    (cmd::READ_SECURE_CONNECTIONS_HOST_SUPPORT, cmd::WRITE_SECURE_CONNECTIONS_HOST_SUPPORT, &[0]),
    (cmd::READ_SYNCHRONOUS_FLOW_CONTROL_ENABLE, cmd::WRITE_SYNCHRONOUS_FLOW_CONTROL_ENABLE, &[0]),
    // On. There is no other traffic to find: the maps stay as they are.
    (cmd::READ_AFH_CHANNEL_ASSESSMENT_MODE, cmd::WRITE_AFH_CHANNEL_ASSESSMENT_MODE, &[1]),
    (cmd::READ_DEFAULT_LINK_POLICY, cmd::WRITE_DEFAULT_LINK_POLICY, &[0, 0]),
];

/// The general inquiry access code
const GIAC: u32 = 0x9E_8B33;
/// The general and the limited one
const ACCESS_CODES: u8 = 2;
/// Bits 0 to 44 (7.3.1)
const DEFAULT_EVENT_MASK: u64 = 0x0000_1FFF_FFFF_FFFF;

pub struct Settings {
    values: BTreeMap<u16, Vec<u8>>,
    event_mask: u64,
    access_codes: Vec<u32>,
    /// The channels the host lets AFH use, a bit each
    pub channels: [u8; 10],
}

impl Default for Settings {
    fn default() -> Settings {
        let mut channels = [0xFF; 10];
        // 79 channels
        channels[9] = 0x7F;
        Settings {
            values: VALUES.iter().map(|&(read, _, v)| (read, v.to_vec())).collect(),
            event_mask: DEFAULT_EVENT_MASK,
            access_codes: vec![GIAC],
            channels,
        }
    }
}

impl Settings {
    /// The value a command reads
    fn value(&self, read: u16) -> &[u8] {
        &self.values[&read]
    }

    fn u16(&self, read: u16) -> u16 {
        let v = self.value(read);
        u16::from_le_bytes([v[0], v[1]])
    }

    pub fn event_mask(&self) -> u64 {
        self.event_mask
    }

    pub fn name(&self) -> &[u8] {
        self.value(cmd::READ_LOCAL_NAME)
    }

    pub fn extended_inquiry_response(&self) -> &[u8] {
        &self.value(cmd::READ_EXTENDED_INQUIRY_RESPONSE)[1..]
    }

    pub fn class_of_device(&self) -> u32 {
        let v = self.value(cmd::READ_CLASS_OF_DEVICE);
        u32::from_le_bytes([v[0], v[1], v[2], 0])
    }

    pub fn inquiry_scan(&self) -> bool {
        self.value(cmd::READ_SCAN_ENABLE)[0] & 1 != 0
    }

    pub fn page_scan(&self) -> bool {
        self.value(cmd::READ_SCAN_ENABLE)[0] & 2 != 0
    }

    pub fn hears_access_code(&self, code: u32) -> bool {
        self.access_codes.contains(&code)
    }

    pub fn inquiry_mode(&self) -> u8 {
        self.value(cmd::READ_INQUIRY_MODE)[0]
    }

    /// In slots
    pub fn page_timeout(&self) -> u16 {
        self.u16(cmd::READ_PAGE_TIMEOUT)
    }

    /// In slots
    pub fn accept_timeout(&self) -> u16 {
        self.u16(cmd::READ_CONNECTION_ACCEPT_TIMEOUT)
    }

    pub fn link_policy(&self) -> u16 {
        self.u16(cmd::READ_DEFAULT_LINK_POLICY)
    }

    /// The host hears of SCO packets that left the buffers
    pub fn sco_flow_control(&self) -> bool {
        self.value(cmd::READ_SYNCHRONOUS_FLOW_CONTROL_ENABLE)[0] != 0
    }

    pub fn simple_pairing(&self) -> bool {
        self.value(cmd::READ_SIMPLE_PAIRING_MODE)[0] != 0
    }

    pub fn secure_connections(&self) -> bool {
        self.value(cmd::READ_SECURE_CONNECTIONS_HOST_SUPPORT)[0] != 0
    }
}

impl Controller {
    /// None: the parameters are wrong
    pub(super) fn settings_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let ok = || Params::new().u8(error::SUCCESS);
        if let Some(value) = self.settings.values.get(&opcode) {
            let result = ok().bytes(value);
            self.complete(opcode, result);
            return Some(());
        }
        if let Some(&(read, _, default)) = VALUES.iter().find(|v| v.1 == opcode) {
            let value = r.bytes(default.len())?;
            self.settings.values.insert(read, value.to_vec());
            self.complete(opcode, ok());
            return Some(());
        }
        match opcode {
            cmd::SET_EVENT_MASK => self.settings.event_mask = r.array().map(u64::from_le_bytes)?,
            // Page 2 is for events the controllers do not have
            cmd::SET_EVENT_MASK_PAGE_2 => _ = r.bytes(8)?,
            // Only "no filter"
            cmd::SET_EVENT_FILTER => {
                if r.u8()? != 0 {
                    self.complete(opcode, Params::new().u8(error::INVALID_PARAMETERS));
                    return Some(());
                }
            }
            cmd::WRITE_INQUIRY_TX_POWER => _ = r.u8()?,
            cmd::SET_AFH_HOST_CHANNEL_CLASSIFICATION => self.settings.channels = r.array()?,
            cmd::WRITE_CURRENT_IAC_LAP => {
                let count = r.u8().filter(|&n| n > 0)?;
                self.settings.access_codes = (0..count).map(|_| r.u24()).collect::<Option<_>>()?;
            }
            cmd::READ_NUMBER_OF_SUPPORTED_IAC => {
                self.complete(opcode, ok().u8(ACCESS_CODES));
                return Some(());
            }
            cmd::READ_CURRENT_IAC_LAP => {
                let codes = &self.settings.access_codes;
                let result = codes.iter().fold(ok().u8(codes.len() as u8), |p, &c| p.u24(c));
                self.complete(opcode, result);
                return Some(());
            }
            _ => unreachable!("command 0x{opcode:04X} is in the table and nobody carries it out"),
        }
        self.complete(opcode, ok());
        Some(())
    }
}
