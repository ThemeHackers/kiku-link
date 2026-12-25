//! Authentication, Secure Simple Pairing and encryption (7.1.10, 7.1.15,
//! 7.1.16, 7.1.29 to 7.1.36; Core Vol 2 Part C, 4.2).
//!
//! The procedures and what the hosts are asked are real, the cryptography is
//! not: nobody listens on this link. The side that starts a pairing makes up
//! the number, the passkey and the link key and tells the other; encryption
//! is a state both sides agree on.

use super::{Controller, Timer};
use crate::codes::{error, event};
use crate::commands as cmd;
use crate::message::{IoCapability, PairingValues};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Fault, Lmp, Time, What};

/// What a Link Manager waits for the other (Core Vol 2 Part C, 2.6)
const RESPONSE_TIMEOUT: Time = Time::from_secs(30);

/// IO capabilities (7.7.40)
const DISPLAY_YES_NO: u8 = 1;
const KEYBOARD_ONLY: u8 = 2;
const NO_INPUT_NO_OUTPUT: u8 = 3;
/// Authentication requirements: protection against a man in the middle
const MITM: u8 = 1;

/// Link key types (7.7.24)
const UNAUTHENTICATED: u8 = 0x04;
const AUTHENTICATED: u8 = 0x05;
/// Added for a key of Secure Connections
const P256: u8 = 0x03;

#[derive(Default)]
pub struct Security {
    /// The key both sides proved to have
    link_key: Option<[u8; 16]>,
    encryption: Option<Encryption>,
    procedure: Option<Procedure>,
    /// Tells a procedure from a later one
    procedure_id: u64,
}

#[derive(Clone, Copy)]
struct Encryption {
    key_size: u8,
    aes: bool,
}

impl Security {
    pub fn key_size(&self) -> Option<u8> {
        self.encryption.map(|e| e.key_size)
    }
}

/// An authentication under way
#[derive(Clone, Copy)]
struct Procedure {
    /// This host asked for it
    ours: bool,
    step: Step,
}

#[derive(Clone, Copy)]
enum Step {
    /// The host looks for the link key; the peer's, if it asked
    LinkKey {
        theirs: Option<[u8; 16]>,
    },
    /// The peer checks our key
    Proof {
        key: [u8; 16],
    },
    Pairing(Pairing),
}

#[derive(Clone, Copy, Default)]
struct Pairing {
    own: Option<IoCapability>,
    peer: Option<IoCapability>,
    values: Option<PairingValues>,
    /// What this user agreed to: the passkey, 0 if there is none
    confirmed: Option<u32>,
    peer_confirmed: Option<u32>,
}

/// How the users make sure of each other (Core Vol 3 Part C, 5.2.2.6)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    /// Both see a number, or nobody does (Just Works)
    Number,
    /// This side shows the passkey
    ShowPasskey,
    TypePasskey,
}

impl Pairing {
    /// The method for this side, and whether its key counts as authenticated
    fn method(own: IoCapability, peer: IoCapability) -> (Method, bool) {
        let just_works = (own.requirements | peer.requirements) & MITM == 0
            || own.capability == NO_INPUT_NO_OUTPUT
            || peer.capability == NO_INPUT_NO_OUTPUT;
        match (own.capability, peer.capability) {
            _ if just_works => (Method::Number, false),
            (KEYBOARD_ONLY, _) => (Method::TypePasskey, true),
            (_, KEYBOARD_ONLY) => (Method::ShowPasskey, true),
            // One that can only show the number confirms nothing
            (a, b) => (Method::Number, a == DISPLAY_YES_NO && b == DISPLAY_YES_NO),
        }
    }
}

impl Controller {
    pub(super) fn security_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        match opcode {
            cmd::AUTHENTICATION_REQUESTED => {
                let handle = r.handle()?;
                if let Some(peer) = self.peer_or_refuse(opcode, handle) {
                    self.authenticate(opcode, peer, handle);
                }
                return Some(());
            }
            cmd::SET_CONNECTION_ENCRYPTION => {
                let (handle, on) = (r.handle()?, r.u8()? != 0);
                if let Some(peer) = self.peer_or_refuse(opcode, handle) {
                    self.status(opcode, error::SUCCESS);
                    self.start_encryption(peer, handle, on);
                }
                return Some(());
            }
            cmd::READ_ENCRYPTION_KEY_SIZE => {
                let handle = r.handle()?;
                if let Some(peer) = self.peer_or_refuse(opcode, handle) {
                    let result = match self.links[&peer].security.key_size() {
                        Some(size) => Params::new().u8(error::SUCCESS).u16(handle).u8(size),
                        None => Params::new().u8(error::INSUFFICIENT_SECURITY).u16(handle).u8(0),
                    };
                    self.complete(opcode, result);
                }
                return Some(());
            }
            _ => {}
        }

        // The others answer a request for an address
        let peer = r.addr()?;
        let answer = match opcode {
            cmd::LINK_KEY_REQUEST_REPLY => Answer::Key(Some(r.array()?)),
            cmd::LINK_KEY_REQUEST_NEGATIVE_REPLY => Answer::Key(None),
            cmd::IO_CAPABILITY_REQUEST_REPLY => {
                let (capability, oob, requirements) = (r.u8()?, r.u8()?, r.u8()?);
                Answer::Capability(capability, oob, requirements)
            }
            cmd::IO_CAPABILITY_REQUEST_NEGATIVE_REPLY => Answer::Refused(r.u8()?),
            cmd::USER_CONFIRMATION_REQUEST_REPLY => Answer::Confirmed(None),
            cmd::USER_PASSKEY_REQUEST_REPLY => Answer::Confirmed(Some(r.u32()?)),
            cmd::SEND_KEYPRESS_NOTIFICATION => Answer::Keypress(r.u8()?),
            _ => Answer::Refused(error::AUTHENTICATION_FAILURE),
        };
        let status = if self.links.contains_key(&peer) { error::SUCCESS } else { error::UNKNOWN_CONNECTION };
        self.complete(opcode, Params::new().u8(status).addr(peer));
        if status == error::SUCCESS {
            self.on_answer(peer, answer);
        }
        Some(())
    }

    fn security(&mut self, peer: BdAddr) -> &mut Security {
        &mut self.links.get_mut(&peer).expect("the caller has the link").security
    }

    fn begin(&mut self, peer: BdAddr, ours: bool, step: Step) {
        let id = self.next_count();
        let security = self.security(peer);
        security.procedure = Some(Procedure { ours, step });
        security.procedure_id = id;
        self.start_timer(RESPONSE_TIMEOUT, Timer::SecurityTimeout(peer, id));
    }

    fn set_step(&mut self, peer: BdAddr, step: Step) {
        if let Some(procedure) = &mut self.security(peer).procedure {
            procedure.step = step;
        }
    }

    // --- Authentication

    fn authenticate(&mut self, opcode: u16, peer: BdAddr, handle: u16) {
        if self.links[&peer].security.procedure.is_some() {
            self.status(opcode, error::COMMAND_DISALLOWED);
            return;
        }
        self.status(opcode, error::SUCCESS);
        let collides =
            |f: &Fault| matches!(f, Fault::AuthenticationCollision { peer: p } if p.is_none_or(|p| p == peer));
        if self.take_fault(collides).is_some() {
            self.authentication_complete(peer, handle, error::DIFFERENT_TRANSACTION_COLLISION);
            return;
        }
        self.begin(peer, true, Step::LinkKey { theirs: None });
        self.event(event::LINK_KEY_REQUEST, Params::new().addr(peer));
    }

    fn authentication_complete(&mut self, peer: BdAddr, handle: u16, status: u8) {
        self.note(What::Authenticated { peer, status });
        self.event(event::AUTHENTICATION_COMPLETE, Params::new().u8(status).u16(handle));
    }

    /// The procedure is over on this side
    fn ended(&mut self, peer: BdAddr, status: u8) {
        let Some(procedure) = self.security(peer).procedure.take() else { return };
        if let Step::Pairing(pairing) = procedure.step
            && pairing.own.is_some()
        {
            self.event(event::SIMPLE_PAIRING_COMPLETE, Params::new().u8(status).addr(peer));
            if let (error::SUCCESS, Some(own), Some(other), Some(values)) =
                (status, pairing.own, pairing.peer, pairing.values)
            {
                let kind = if Pairing::method(own, other).1 { AUTHENTICATED } else { UNAUTHENTICATED }
                    + if own.secure_connections && other.secure_connections { P256 } else { 0 };
                self.note(What::Paired { peer });
                let params = Params::new().addr(peer).bytes(&values.link_key).u8(kind);
                self.event(event::LINK_KEY_NOTIFICATION, params);
            }
        }
        if procedure.ours {
            let handle = self.links[&peer].handle;
            self.authentication_complete(peer, handle, status);
        }
    }

    pub(super) fn security_timeout(&mut self, peer: BdAddr, id: u64) {
        if self.links.get(&peer).is_some_and(|l| l.security.procedure_id == id) {
            self.ended(peer, error::LMP_RESPONSE_TIMEOUT);
        }
    }

    fn on_answer(&mut self, peer: BdAddr, answer: Answer) {
        if let Answer::Keypress(kind) = answer {
            self.send(peer, Lmp::Keypress(kind));
            return;
        }
        let Some(Procedure { ours, step }) = self.security(peer).procedure else { return };
        match (step, answer) {
            // Our key, for the peer to check
            (Step::LinkKey { theirs: None }, Answer::Key(Some(key))) => {
                self.set_step(peer, Step::Proof { key });
                self.send(peer, Lmp::Authenticate { key });
            }
            (Step::LinkKey { theirs: None }, Answer::Key(None)) => {
                if self.settings.simple_pairing() {
                    self.set_step(peer, Step::Pairing(Pairing::default()));
                    self.event(event::IO_CAPABILITY_REQUEST, Params::new().addr(peer));
                } else {
                    self.ended(peer, error::PAIRING_NOT_ALLOWED);
                }
            }
            (Step::LinkKey { theirs: Some(theirs) }, Answer::Key(key)) => {
                let status = match key {
                    Some(key) if key == theirs => error::SUCCESS,
                    Some(_) => error::AUTHENTICATION_FAILURE,
                    None => error::PIN_OR_KEY_MISSING,
                };
                self.security(peer).procedure = None;
                self.security(peer).link_key = key.filter(|_| status == error::SUCCESS);
                self.send(peer, Lmp::Authenticated { status });
            }
            (Step::Pairing(mut pairing), Answer::Capability(capability, oob, requirements))
                if pairing.own.is_none() =>
            {
                let secure_connections = self.config.secure_connections && self.settings.secure_connections();
                let own = IoCapability { capability, oob, requirements, secure_connections };
                pairing.own = Some(own);
                self.set_step(peer, Step::Pairing(pairing));
                self.send(peer, if ours { Lmp::IoCapabilityRequest(own) } else { Lmp::IoCapabilityAnswer(own) });
            }
            (Step::Pairing(mut pairing), Answer::Confirmed(passkey)) if pairing.values.is_some() => {
                pairing.confirmed = Some(passkey.unwrap_or(0));
                self.set_step(peer, Step::Pairing(pairing));
                self.send(peer, Lmp::PairingConfirmed { passkey });
                self.finish_pairing(peer);
            }
            (Step::Pairing(_), Answer::Refused(reason)) => {
                self.send(peer, Lmp::PairingFailed { reason });
                self.ended(peer, reason);
            }
            _ => {}
        }
    }

    /// Whether a procedure of the peer's may start. If this host started one
    /// too, the central's goes on (Core Vol 2 Part C, 2.5.1).
    fn gives_way(&mut self, peer: BdAddr) -> bool {
        let link = &self.links[&peer];
        if link.security.procedure.is_none_or(|p| !p.ours) {
            return true;
        }
        if link.role == super::Role::Central {
            self.send(peer, Lmp::Authenticated { status: error::LMP_COLLISION });
            return false;
        }
        self.ended(peer, error::LMP_COLLISION);
        true
    }

    pub(super) fn on_security_message(&mut self, from: BdAddr, lmp: Lmp) {
        match lmp {
            Lmp::EncryptionRequest { .. } | Lmp::EncryptionAnswer { .. } => {
                self.on_encryption_message(from, &lmp);
                return;
            }
            Lmp::Keypress(kind) => {
                self.event(event::KEYPRESS_NOTIFICATION, Params::new().addr(from).u8(kind));
                return;
            }
            Lmp::Authenticate { key } => {
                if self.gives_way(from) {
                    self.begin(from, false, Step::LinkKey { theirs: Some(key) });
                    self.event(event::LINK_KEY_REQUEST, Params::new().addr(from));
                }
                return;
            }
            Lmp::IoCapabilityRequest(capability) => {
                if !self.settings.simple_pairing() {
                    self.send(from, Lmp::PairingFailed { reason: error::PAIRING_NOT_ALLOWED });
                } else if self.gives_way(from) {
                    let pairing = Pairing { peer: Some(capability), ..Pairing::default() };
                    self.begin(from, false, Step::Pairing(pairing));
                    self.capability_event(from, capability);
                    self.event(event::IO_CAPABILITY_REQUEST, Params::new().addr(from));
                }
                return;
            }
            _ => {}
        }
        let Some(Procedure { ours, step }) = self.security(from).procedure else { return };
        match (step, lmp) {
            (Step::Proof { key }, Lmp::Authenticated { status }) => {
                if status == error::SUCCESS {
                    self.security(from).link_key = Some(key);
                }
                self.ended(from, status);
            }
            // Refused: both sides started one
            (_, Lmp::Authenticated { status }) if ours && status != error::SUCCESS => self.ended(from, status),
            (Step::Pairing(mut pairing), Lmp::IoCapabilityAnswer(capability)) if ours => {
                self.capability_event(from, capability);
                let values = self.make_up_values();
                (pairing.peer, pairing.values) = (Some(capability), Some(values));
                self.set_step(from, Step::Pairing(pairing));
                self.send(from, Lmp::PairingValues(values));
                self.ask_user(from);
            }
            (Step::Pairing(mut pairing), Lmp::PairingValues(values)) => {
                pairing.values = Some(values);
                self.set_step(from, Step::Pairing(pairing));
                self.ask_user(from);
            }
            (Step::Pairing(mut pairing), Lmp::PairingConfirmed { passkey }) => {
                pairing.peer_confirmed = Some(passkey.unwrap_or(0));
                self.set_step(from, Step::Pairing(pairing));
                self.finish_pairing(from);
            }
            (Step::Pairing(_), Lmp::PairingFailed { reason }) => {
                self.ended(from, reason);
            }
            _ => {}
        }
    }

    fn capability_event(&mut self, peer: BdAddr, capability: IoCapability) {
        let IoCapability { capability, oob, requirements, .. } = capability;
        self.event(event::IO_CAPABILITY_RESPONSE, Params::new().addr(peer).u8(capability).u8(oob).u8(requirements));
    }

    fn make_up_values(&mut self) -> PairingValues {
        let mut link_key = [0; 16];
        for half in link_key.as_chunks_mut::<8>().0 {
            *half = self.next_random().to_le_bytes();
        }
        let mut six_digits = || (self.next_random() % 1_000_000) as u32;
        PairingValues { number: six_digits(), passkey: six_digits(), link_key }
    }

    /// Both sides know each other's capabilities: the users' part
    fn ask_user(&mut self, peer: BdAddr) {
        let Some(Procedure { step: Step::Pairing(mut pairing), .. }) = self.security(peer).procedure else { return };
        let (Some(own), Some(other), Some(values)) = (pairing.own, pairing.peer, pairing.values) else { return };
        let params = Params::new().addr(peer);
        match Pairing::method(own, other).0 {
            Method::Number => self.event(event::USER_CONFIRMATION_REQUEST, params.u32(values.number)),
            Method::TypePasskey => self.event(event::USER_PASSKEY_REQUEST, params),
            Method::ShowPasskey => {
                self.event(event::USER_PASSKEY_NOTIFICATION, params.u32(values.passkey));
                // Nothing to answer on this side
                pairing.confirmed = Some(values.passkey);
                self.set_step(peer, Step::Pairing(pairing));
                self.send(peer, Lmp::PairingConfirmed { passkey: Some(values.passkey) });
            }
        }
    }

    /// Once both users agreed: to the same passkey, if there is one
    fn finish_pairing(&mut self, peer: BdAddr) {
        let Some(Procedure { step: Step::Pairing(pairing), .. }) = self.security(peer).procedure else { return };
        let (Some(own), Some(other), Some(values)) = (pairing.confirmed, pairing.peer_confirmed, pairing.values) else {
            return;
        };
        if own == other {
            self.security(peer).link_key = Some(values.link_key);
            self.ended(peer, error::SUCCESS);
        } else {
            self.ended(peer, error::AUTHENTICATION_FAILURE);
        }
    }

    // --- Encryption

    fn start_encryption(&mut self, peer: BdAddr, handle: u16, on: bool) {
        let collides =
            |f: &Fault| matches!(f, Fault::EncryptionCollision { peer: p, .. } if p.is_none_or(|p| p == peer));
        if on && let Some(Fault::EncryptionCollision { peer_encrypts_after, .. }) = self.take_fault(collides) {
            if let Some(after) = peer_encrypts_after {
                self.start_timer(after, Timer::PeerEncrypts(peer, handle));
            }
            self.encryption_event(handle, error::DIFFERENT_TRANSACTION_COLLISION, None);
            return;
        }
        if on && self.security(peer).link_key.is_none() {
            self.encryption_event(handle, error::PIN_OR_KEY_MISSING, None);
            return;
        }
        let encryption = self.security(peer).encryption;
        if on == encryption.is_some() {
            // Nothing to agree on
            self.encryption_event(handle, error::SUCCESS, encryption);
        } else {
            self.request_encryption(peer, on);
        }
    }

    fn request_encryption(&mut self, peer: BdAddr, on: bool) {
        let (key_size, aes) = (self.config.key_size, self.aes());
        self.send(peer, Lmp::EncryptionRequest { on, key_size, aes });
    }

    /// The link both hosts see encrypted then is the same, whoever began
    pub(super) fn peer_encrypts(&mut self, peer: BdAddr, handle: u16) {
        if self.peer_of(handle) == Some(peer) {
            self.request_encryption(peer, true);
        }
    }

    fn aes(&self) -> bool {
        self.config.secure_connections && self.settings.secure_connections()
    }

    fn on_encryption_message(&mut self, from: BdAddr, lmp: &Lmp) {
        match *lmp {
            Lmp::EncryptionRequest { on, key_size, aes } => {
                let (own_size, own_aes) = (self.config.key_size, self.aes());
                self.send(from, Lmp::EncryptionAnswer { on, key_size: own_size, aes: own_aes });
                self.set_encryption(from, on, key_size.min(own_size), aes && own_aes);
            }
            Lmp::EncryptionAnswer { on, key_size, aes } => {
                let (key_size, aes) = (key_size.min(self.config.key_size), aes && self.aes());
                self.set_encryption(from, on, key_size, aes);
            }
            _ => {}
        }
    }

    fn set_encryption(&mut self, peer: BdAddr, on: bool, key_size: u8, aes: bool) {
        let encryption = on.then_some(Encryption { key_size, aes });
        self.security(peer).encryption = encryption;
        self.note(What::Encryption { peer, on });
        let handle = self.links[&peer].handle;
        self.encryption_event(handle, error::SUCCESS, encryption);
    }

    fn encryption_event(&mut self, handle: u16, status: u8, encryption: Option<Encryption>) {
        // 1: E0, 2: AES-CCM
        let enabled = encryption.map_or(0, |e| 1 + u8::from(e.aes));
        self.event(event::ENCRYPTION_CHANGE, Params::new().u8(status).u16(handle).u8(enabled));
    }
}

/// What the host said to a request
enum Answer {
    Key(Option<[u8; 16]>),
    Capability(u8, u8, u8),
    /// The passkey, if one was typed
    Confirmed(Option<u32>),
    Refused(u8),
    Keypress(u8),
}
