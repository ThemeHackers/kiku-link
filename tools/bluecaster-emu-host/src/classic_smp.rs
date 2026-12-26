//! LE keys from a pairing over BR/EDR: both sides make the long term key from
//! the link key, and tell each other who they are over LE (Core Vol 3 Part H,
//! 2.4.2.5, 3.6.1 and Part C, 14.1).

use crate::smp::{CT2, Features, IDENTITY, code, reason};
use crate::wire::reversed;
use crate::{Address, Event, Host, crypto};

/// What this device does when the other side asks for LE keys over BR/EDR
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LeKeys {
    /// It does not list the channel for it
    #[default]
    NotListed,
    Made,
    /// It lists the channel and refuses the request
    Refused,
    /// It lists the channel and never answers
    Ignored,
}

/// Bits of the key distribution: the long term key is made on both sides
const LONG_TERM_KEY: u8 = 0x01;

pub(crate) struct Deriving {
    /// This host asked for it
    initiator: bool,
    /// None: the other side has not answered yet
    long_term_key: Option<[u8; 16]>,
    identity_key: Option<[u8; 16]>,
}

impl Host {
    /// What happens from now on when a device asks for LE keys
    pub fn set_le_keys(&mut self, rule: LeKeys) {
        self.classic.le_keys = rule;
    }

    pub(crate) fn lists_classic_smp(&self) -> bool {
        self.classic.le_keys != LeKeys::NotListed
    }

    /// Asks the other side of an encrypted BR/EDR link, as the central, for LE
    /// keys. How it ends comes as an event.
    pub fn ask_le_keys(&mut self, handle: u16) {
        let Some(link) = self.links.get_mut(&handle).filter(|l| !l.link.le) else { return };
        link.deriving = Some(Deriving { initiator: true, long_term_key: None, identity_key: None });
        self.send_smp(handle, &OURS.write(code::REQUEST));
    }

    pub(crate) fn on_classic_smp(&mut self, handle: u16, pdu: &[u8]) {
        let (Some((&code, data)), Some(link)) = (pdu.split_first(), self.link(handle)) else { return };
        if code == code::REQUEST {
            match self.classic.le_keys {
                LeKeys::NotListed => return,
                rule => {
                    self.tell(Event::LeKeysAsked(link));
                    if rule == LeKeys::Ignored {
                        return;
                    }
                }
            }
        }
        if let Err(reason) = self.on_classic_smp_command(handle, code, data) {
            self.send_smp(handle, &[code::FAILED, reason]);
            self.le_keys_failed(handle, reason);
        }
    }

    fn le_keys_failed(&mut self, handle: u16, reason: u8) {
        if let Some(state) = self.links.get_mut(&handle) {
            state.deriving = None;
            let link = state.link;
            self.tell(Event::LeKeysFailed { link, reason });
        }
    }

    fn on_classic_smp_command(&mut self, handle: u16, code: u8, data: &[u8]) -> Result<(), u8> {
        let refused = self.classic.le_keys == LeKeys::Refused;
        let Some(link) = self.links.get_mut(&handle) else { return Ok(()) };
        match code {
            code::REQUEST if refused => return Err(reason::PAIRING_NOT_SUPPORTED),
            code::REQUEST | code::RESPONSE => {
                let theirs = Features::read(data).ok_or(reason::INVALID_PARAMETERS)?;
                let answers = code == code::RESPONSE;
                if answers != link.deriving.as_ref().is_some_and(|d| d.initiator) {
                    return Err(reason::UNSPECIFIED);
                }
                let known = self.keys.get(link.link.address).and_then(|k| k.link_key);
                // Only a key of Secure Connections may become one of LE
                let Some(link_key) = known.filter(|_| link.aes) else {
                    return Err(reason::KEY_DERIVATION_NOT_ALLOWED);
                };
                let both = theirs.initiator_keys & theirs.responder_keys;
                if both & LONG_TERM_KEY == 0 {
                    return Err(reason::KEY_DERIVATION_NOT_ALLOWED);
                }
                let key = crypto::long_term_key_from(&reversed(link_key), theirs.requirements & CT2 != 0);
                link.deriving = Some(Deriving { initiator: answers, long_term_key: Some(key), identity_key: None });
                let answer = Features {
                    initiator_keys: OURS.initiator_keys & theirs.initiator_keys,
                    responder_keys: OURS.responder_keys & theirs.responder_keys,
                    ..OURS
                };
                if !answers {
                    self.send_smp(handle, &answer.write(code::RESPONSE));
                }
                // The responder tells its identity first
                if !answers && answer.responder_keys & IDENTITY != 0 {
                    self.send_own_identity(handle);
                }
                let they_send = if answers { answer.responder_keys } else { answer.initiator_keys } & IDENTITY != 0;
                if !they_send {
                    if answers && answer.initiator_keys & IDENTITY != 0 {
                        self.send_own_identity(handle);
                    }
                    self.le_keys_made(handle, None);
                }
            }
            code::IDENTITY_KEY => {
                let deriving = link.deriving.as_mut().ok_or(reason::UNSPECIFIED)?;
                let key = <[u8; 16]>::try_from(data).map_err(|_| reason::INVALID_PARAMETERS)?;
                deriving.identity_key = Some(reversed(key));
            }
            code::IDENTITY_ADDRESS => {
                let deriving = link.deriving.as_ref().ok_or(reason::UNSPECIFIED)?;
                let [random, address @ ..] = <[u8; 7]>::try_from(data).map_err(|_| reason::INVALID_PARAMETERS)?;
                if deriving.initiator {
                    self.send_own_identity(handle);
                }
                self.le_keys_made(handle, Some(Address::from_wire(address, random & 1 != 0)));
            }
            code::FAILED => self.le_keys_failed(handle, data.first().copied().unwrap_or(reason::UNSPECIFIED)),
            _ => return Err(reason::COMMAND_NOT_SUPPORTED),
        }
        Ok(())
    }

    fn le_keys_made(&mut self, handle: u16, identity: Option<Address>) {
        let Some(state) = self.links.get_mut(&handle) else { return };
        let (link, Some(made)) = (state.link, state.deriving.take()) else { return };
        let identity = identity.filter(|i| i.bytes != [0; 6]).unwrap_or(link.address);
        self.store_keys(identity, |k| {
            k.long_term_key = made.long_term_key;
            k.identity_key = made.identity_key.filter(|key| *key != [0; 16]);
        });
        self.tell(Event::LeKeysMade { link, device: identity });
    }
}

/// Over BR/EDR only CT2, the key size and the keys mean something
const OURS: Features = Features {
    io: 0,
    oob: 0,
    requirements: CT2,
    key_size: 16,
    initiator_keys: LONG_TERM_KEY | IDENTITY,
    responder_keys: LONG_TERM_KEY | IDENTITY,
};
