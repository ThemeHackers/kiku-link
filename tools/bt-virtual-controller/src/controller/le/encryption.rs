//! Encryption of LE connections (7.8.24 to 7.8.26). Pairing is not here:
//! the hosts do it, over L2CAP.

use super::Controller;
use crate::codes::{error, event, le_event};
use crate::commands as cmd;
use crate::message::Ll;
use crate::wire::{Params, Reader};
use crate::{BdAddr, Fault, Role, What};

/// Encryption that is about to start
pub struct Encrypting {
    pub id: u64,
    pub key: [u8; 16],
}

impl Controller {
    pub(super) fn le_encryption_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let handle = r.handle()?;
        if opcode == cmd::LE_ENABLE_ENCRYPTION {
            let (random, diversifier, key) = (r.array()?, r.u16()?, r.array()?);
            if let Some(peer) = self.le_peer_or_refuse(opcode, handle) {
                self.encrypt_le(peer, random, diversifier, key);
            }
            return Some(());
        }
        let key = if opcode == cmd::LE_LONG_TERM_KEY_REPLY { Some(r.array()?) } else { None };
        let Some(peer) = self.le_peer_or_refuse(opcode, handle) else { return Some(()) };
        let link = self.le_link(peer);
        let asked = if link.role == Role::Peripheral { link.encrypting.take() } else { None };
        let again = link.key.is_some();
        let status = if asked.is_some() { error::SUCCESS } else { error::COMMAND_DISALLOWED };
        self.complete(opcode, Params::new().u8(status).u16(handle));
        let Some(asked) = asked else { return Some(()) };
        match key {
            Some(key) if key == asked.key => {
                self.send(peer, Ll::EncryptionStarted);
                self.le_encrypted(peer, key);
            }
            // Neither end can read the other
            Some(_) => self.break_le_link(peer, error::MIC_FAILURE),
            // Data already waits for the new key: there is no way back
            None if again => self.break_le_link(peer, error::PIN_OR_KEY_MISSING),
            None => self.send(peer, Ll::EncryptionRejected { reason: error::PIN_OR_KEY_MISSING }),
        }
        Some(())
    }

    fn encrypt_le(&mut self, peer: BdAddr, random: [u8; 8], diversifier: u16, key: [u8; 16]) {
        let link = self.le_link(peer);
        let possible = link.role == Role::Central && link.encrypting.is_none();
        let status = if possible { error::SUCCESS } else { error::COMMAND_DISALLOWED };
        self.status(cmd::LE_ENABLE_ENCRYPTION, status);
        if !possible {
            return;
        }
        match self.take_fault(|f| matches!(f, Fault::LeEncryptionFails { .. })) {
            Some(Fault::LeEncryptionFails { reason, ends_link: true }) => self.break_le_link(peer, reason),
            Some(Fault::LeEncryptionFails { reason, .. }) => self.le_encryption_failed(peer, reason),
            _ => {
                let id = self.start_procedure(peer);
                self.le_link(peer).encrypting = Some(Encrypting { id, key });
                self.send(peer, Ll::EncryptionRequest { random, diversifier, key });
            }
        }
    }

    pub(super) fn on_le_encryption_message(&mut self, from: BdAddr, ll: Ll) {
        match ll {
            Ll::EncryptionRequest { random, diversifier, key } => {
                if !self.hears_le_event(le_event::LONG_TERM_KEY_REQUEST) {
                    self.send(from, Ll::EncryptionRejected { reason: error::PIN_OR_KEY_MISSING });
                    return;
                }
                let id = self.start_procedure(from);
                let link = self.le_link(from);
                link.encrypting = Some(Encrypting { id, key });
                let params = Params::new().u16(link.handle).bytes(&random).u16(diversifier);
                self.le_event(le_event::LONG_TERM_KEY_REQUEST, params);
            }
            Ll::EncryptionStarted => {
                if let Some(encrypting) = self.le_link(from).encrypting.take() {
                    self.le_encrypted(from, encrypting.key);
                }
            }
            Ll::EncryptionRejected { reason } => {
                self.le_link(from).encrypting = None;
                self.le_encryption_failed(from, reason);
            }
            _ => {}
        }
    }

    fn le_encrypted(&mut self, peer: BdAddr, key: [u8; 16]) {
        let link = self.le_link(peer);
        let again = link.key.replace(key).is_some();
        let params = Params::new().u8(error::SUCCESS).u16(link.handle);
        self.note(What::LeEncryption { peer, on: true });
        if again {
            self.event(event::ENCRYPTION_KEY_REFRESH_COMPLETE, params);
        } else {
            self.event(event::ENCRYPTION_CHANGE, params.u8(1));
        }
    }

    fn le_encryption_failed(&mut self, peer: BdAddr, status: u8) {
        let handle = self.le_link(peer).handle;
        self.event(event::ENCRYPTION_CHANGE, Params::new().u8(status).u16(handle).u8(0));
    }
}
