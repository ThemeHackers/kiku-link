//! What the controller tells of itself, of its links and of their other
//! ends (7.1.21 to 7.1.24, 7.4, 7.5).

use super::Controller;
use crate::codes::{error, event};
use crate::commands as cmd;
use crate::wire::{Params, Reader};
use crate::{BdAddr, Lmp};

/// The last page of the LMP features
const LAST_PAGE: u8 = 2;
/// Two ticks of the native clock are a slot
const CLOCK_TICK_NS: u128 = 312_500;

impl Controller {
    /// LMP features (Core Vol 2 Part C, 3.3): 0 the controller's, 1 what the
    /// host turned on, 2 the controller's newer ones
    fn features_page(&self, page: u8) -> [u8; 8] {
        let mut features = [0; 8];
        let secure = self.config.secure_connections;
        match page {
            0 => {
                features = self.config.features;
                if self.config.le.is_some() {
                    // LE, and at the same time as BR/EDR
                    features[4] |= 1 << 6;
                    features[6] |= 1 << 1;
                }
            }
            1 => {
                features[0] = u8::from(self.settings.simple_pairing())
                    | self.le.host_support() << 1
                    | u8::from(secure && self.settings.secure_connections()) << 3;
            }
            2 => features[1] = u8::from(secure),
            _ => {}
        }
        features
    }

    /// A bit for each command there is
    fn supported_commands(&self) -> [u8; 64] {
        let mut mask = [0; 64];
        for info in cmd::ALL.iter().filter(|i| self.config.has_command(i.opcode)) {
            if let Some((octet, bit)) = info.bit {
                mask[usize::from(octet)] |= 1 << bit;
            }
        }
        if !self.config.secure_connections {
            // Read and Write Secure Connections Host Support
            mask[32] &= !0x0C;
        }
        mask
    }

    pub(super) fn reading_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let ok = Params::new().u8(error::SUCCESS);
        let config = &self.config;
        let result = match opcode {
            cmd::READ_LOCAL_VERSION => {
                ok.u8(config.version).u16(0).u8(config.version).u16(config.company).u16(config.subversion)
            }
            cmd::READ_LOCAL_SUPPORTED_COMMANDS => ok.bytes(&self.supported_commands()),
            cmd::READ_LOCAL_SUPPORTED_FEATURES => ok.bytes(&self.features_page(0)),
            cmd::READ_LOCAL_EXTENDED_FEATURES => {
                let page = r.u8()?;
                let status = if page > LAST_PAGE { error::INVALID_PARAMETERS } else { error::SUCCESS };
                Params::new().u8(status).u8(page).u8(LAST_PAGE).bytes(&self.features_page(page))
            }
            // No SCO
            cmd::READ_BUFFER_SIZE => ok.u16(config.acl_length).u8(0).u16(config.acl_packets).u16(0),
            cmd::READ_BD_ADDR => ok.addr(config.address),
            cmd::READ_INQUIRY_RESPONSE_TX_POWER => ok.u8(0),
            _ => return self.link_reading(opcode, r),
        };
        self.complete(opcode, result);
        Some(())
    }

    fn link_reading(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let handle = r.handle()?;
        let argument = match opcode {
            cmd::READ_CLOCK | cmd::READ_REMOTE_EXTENDED_FEATURES | cmd::READ_TRANSMIT_POWER_LEVEL => r.u8()?,
            _ => 0,
        };
        let ok = Params::new().u8(error::SUCCESS).u16(handle);
        // The controller's own clock needs no connection
        if opcode == cmd::READ_CLOCK && argument == 0 {
            self.complete(opcode, ok.u32(self.clock()).u16(0));
            return Some(());
        }
        if let Some(peer) = self.le_peer_of(handle) {
            self.le_link_reading(opcode, peer);
            return Some(());
        }
        let Some(peer) = self.peer_or_refuse(opcode, handle) else { return Some(()) };
        let request = match opcode {
            cmd::READ_REMOTE_SUPPORTED_FEATURES => Lmp::FeaturesRequest { page: None },
            cmd::READ_REMOTE_EXTENDED_FEATURES => Lmp::FeaturesRequest { page: Some(argument) },
            cmd::READ_REMOTE_VERSION => Lmp::VersionRequest,
            cmd::READ_CLOCK_OFFSET => {
                self.status(opcode, error::SUCCESS);
                self.event(event::READ_CLOCK_OFFSET_COMPLETE, ok.u16(0));
                return Some(());
            }
            _ => {
                let result = match opcode {
                    cmd::READ_FAILED_CONTACT_COUNTER => ok.u16(0),
                    cmd::READ_LINK_QUALITY => ok.u8(self.config.link_quality),
                    cmd::READ_RSSI => ok.u8(self.config.rssi as u8),
                    // AFH on, and the channels the host left it
                    cmd::READ_AFH_CHANNEL_MAP => ok.u8(1).bytes(&self.settings.channels),
                    cmd::READ_CLOCK => ok.u32(self.clock()).u16(0),
                    cmd::READ_TRANSMIT_POWER_LEVEL => ok.u8(0),
                    // Reset Failed Contact Counter
                    _ => ok,
                };
                self.complete(opcode, result);
                return Some(());
            }
        };
        self.status(opcode, error::SUCCESS);
        self.send(peer, request);
        Some(())
    }

    /// All clocks of the link run alike
    fn clock(&self) -> u32 {
        (self.now.as_nanos() / CLOCK_TICK_NS) as u32 & 0x0FFF_FFFF
    }

    pub(super) fn on_reading_message(&mut self, from: BdAddr, lmp: Lmp) {
        let handle = self.links[&from].handle;
        let ok = Params::new().u8(error::SUCCESS).u16(handle);
        match lmp {
            Lmp::FeaturesRequest { page } => {
                let features = self.features_page(page.unwrap_or(0));
                self.send(from, Lmp::Features { page, last_page: LAST_PAGE, features });
            }
            Lmp::Features { page: None, features, .. } => {
                self.event(event::READ_REMOTE_SUPPORTED_FEATURES_COMPLETE, ok.bytes(&features));
            }
            Lmp::Features { page: Some(page), last_page, features } => {
                let params = ok.u8(page).u8(last_page).bytes(&features);
                self.event(event::READ_REMOTE_EXTENDED_FEATURES_COMPLETE, params);
            }
            Lmp::VersionRequest => {
                let (version, company, subversion) = (self.config.version, self.config.company, self.config.subversion);
                self.send(from, Lmp::Version { version, company, subversion });
            }
            Lmp::Version { version, company, subversion } => {
                let params = ok.u8(version).u16(company).u16(subversion);
                self.event(event::READ_REMOTE_VERSION_COMPLETE, params);
            }
            _ => {}
        }
    }
}
