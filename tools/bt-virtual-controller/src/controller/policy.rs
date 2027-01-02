//! Roles, sniff mode, link policy, quality of service and the supervision
//! timeout (7.2, 7.3.41, 7.3.42).

use super::Controller;
use crate::codes::{error, event};
use crate::commands as cmd;
use crate::wire::{Params, Reader};
use crate::{BdAddr, Lmp, What};

/// Link policy settings
const ALLOW_SWITCH: u16 = 1;
const ALLOW_SNIFF: u16 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Role {
    Central = 0,
    Peripheral = 1,
}

impl Role {
    pub fn other(self) -> Role {
        match self {
            Role::Central => Role::Peripheral,
            Role::Peripheral => Role::Central,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Active,
    /// The interval in slots
    Sniff(u16),
}

impl Controller {
    pub(super) fn policy_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        if opcode == cmd::SWITCH_ROLE {
            let (peer, role) = (r.addr()?, r.u8()?);
            self.switch_role(opcode, peer, role);
            return Some(());
        }
        let handle = r.handle()?;
        // Any values are granted; packets go at once, whatever they say
        if opcode == cmd::QOS_SETUP {
            let (_unused, service) = (r.u8()?, r.u8()?);
            let [rate, peak, latency, variation] = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
            if self.peer_or_refuse(opcode, handle).is_some() {
                self.status(opcode, error::SUCCESS);
                let granted = Params::new().u8(error::SUCCESS).u16(handle).u8(0).u8(service);
                self.event(event::QOS_SETUP_COMPLETE, granted.u32(rate).u32(peak).u32(latency).u32(variation));
            }
            return Some(());
        }
        if opcode == cmd::CHANGE_CONNECTION_PACKET_TYPE {
            let types = r.u16()?;
            if self.peer_or_refuse(opcode, handle).is_some() {
                self.status(opcode, error::SUCCESS);
                let granted = Params::new().u8(error::SUCCESS).u16(handle).u16(types);
                self.event(event::CONNECTION_PACKET_TYPE_CHANGED, granted);
            }
            return Some(());
        }
        // Sniff Mode: the longest interval is taken
        let value = match opcode {
            cmd::WRITE_LINK_POLICY | cmd::WRITE_LINK_SUPERVISION_TIMEOUT | cmd::SNIFF_MODE => r.u16()?,
            _ => 0,
        };
        let Some(peer) = self.peer_or_refuse(opcode, handle) else { return Some(()) };
        let link = self.links.get_mut(&peer).expect("found above");
        let mut result = Params::new().u8(error::SUCCESS).u16(handle);
        match opcode {
            cmd::ROLE_DISCOVERY => result = result.u8(link.role as u8),
            cmd::READ_LINK_POLICY => result = result.u16(link.policy),
            cmd::WRITE_LINK_POLICY => link.policy = value,
            cmd::READ_LINK_SUPERVISION_TIMEOUT => result = result.u16(link.supervision),
            cmd::WRITE_LINK_SUPERVISION_TIMEOUT => {
                if link.role == Role::Central {
                    link.supervision = value;
                    self.send(peer, Lmp::SupervisionTimeout { slots: value });
                } else {
                    result = Params::new().u8(error::COMMAND_DISALLOWED).u16(handle);
                }
            }
            // Taken; the link has no radio that could sleep
            cmd::SNIFF_SUBRATING => {}
            _ => {
                // Into sniff mode or out of it
                let allowed = match opcode {
                    cmd::SNIFF_MODE => link.policy & ALLOW_SNIFF != 0 && link.mode == Mode::Active && value != 0,
                    _ => link.mode != Mode::Active,
                };
                self.status(opcode, if allowed { error::SUCCESS } else { error::COMMAND_DISALLOWED });
                if allowed {
                    self.send(peer, Lmp::SniffRequest { interval: value });
                }
                return Some(());
            }
        }
        self.complete(opcode, result);
        Some(())
    }

    fn switch_role(&mut self, opcode: u16, peer: BdAddr, role: u8) {
        let Some(link) = self.links.get(&peer) else {
            self.status(opcode, error::UNKNOWN_CONNECTION);
            return;
        };
        let (own, allowed) = (link.role, link.policy & ALLOW_SWITCH != 0);
        if own as u8 == role {
            self.status(opcode, error::SUCCESS);
            self.role_event(peer, error::SUCCESS, own);
        } else if allowed {
            self.status(opcode, error::SUCCESS);
            self.send(peer, Lmp::SwitchRequest);
        } else {
            self.status(opcode, error::COMMAND_DISALLOWED);
        }
    }

    fn role_event(&mut self, peer: BdAddr, status: u8, role: Role) {
        self.event(event::ROLE_CHANGE, Params::new().u8(status).addr(peer).u8(role as u8));
    }

    /// The other role from now on
    fn switched(&mut self, peer: BdAddr) {
        let Some(link) = self.links.get_mut(&peer) else { return };
        link.role = link.role.other();
        let role = link.role;
        self.note(What::RoleChanged { peer, role });
        self.role_event(peer, error::SUCCESS, role);
    }

    fn changed_mode(&mut self, peer: BdAddr, interval: u16, status: u8) {
        let Some(link) = self.links.get_mut(&peer) else { return };
        if status == error::SUCCESS {
            link.mode = if interval == 0 { Mode::Active } else { Mode::Sniff(interval) };
        }
        let (mode, interval) = match link.mode {
            Mode::Active => (0, 0),
            Mode::Sniff(interval) => (2, interval),
        };
        let params = Params::new().u8(status).u16(link.handle).u8(mode).u16(interval);
        self.event(event::MODE_CHANGE, params);
    }

    pub(super) fn on_policy_message(&mut self, from: BdAddr, lmp: Lmp) {
        let Some(link) = self.links.get_mut(&from) else { return };
        match lmp {
            Lmp::SwitchRequest if link.policy & ALLOW_SWITCH == 0 => {
                self.send(from, Lmp::SwitchAnswer { status: error::ROLE_CHANGE_NOT_ALLOWED });
            }
            Lmp::SwitchRequest => {
                self.send(from, Lmp::SwitchAnswer { status: error::SUCCESS });
                self.switched(from);
            }
            Lmp::SwitchAnswer { status: error::SUCCESS } => self.switched(from),
            Lmp::SwitchAnswer { status } => {
                let role = link.role;
                self.role_event(from, status, role);
            }
            Lmp::SniffRequest { interval } => {
                if interval != 0 && link.policy & ALLOW_SNIFF == 0 {
                    self.send(from, Lmp::SniffAnswer { interval, status: error::LMP_PDU_NOT_ALLOWED });
                } else {
                    self.send(from, Lmp::SniffAnswer { interval, status: error::SUCCESS });
                    self.changed_mode(from, interval, error::SUCCESS);
                }
            }
            Lmp::SniffAnswer { interval, status } => self.changed_mode(from, interval, status),
            Lmp::SupervisionTimeout { slots } => {
                link.supervision = slots;
                let params = Params::new().u16(link.handle).u16(slots);
                self.event(event::LINK_SUPERVISION_TIMEOUT_CHANGED, params);
            }
            _ => {}
        }
    }
}
