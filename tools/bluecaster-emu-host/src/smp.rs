//! LE pairing with Secure Connections (Core Vol 3 Part H). Legacy pairing is
//! refused: nothing BlueCaster is tested with needs it.

use crate::crypto;
use crate::host::Then;
use crate::wire::reversed;
use crate::{Address, Event, Failure, Host, Ticket};

/// What the user of a device can see and do (the values of HCI and SMP)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoCapability {
    DisplayOnly = 0,
    DisplayYesNo = 1,
    KeyboardOnly = 2,
    NoInputNoOutput = 3,
}

/// How a host pairs, over BR/EDR and LE
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairingRules {
    pub io: IoCapability,
    /// Asks for protection against somebody in between: a passkey or a
    /// number to compare
    pub protected: bool,
    pub bonding: bool,
}

pub(crate) mod code {
    pub const REQUEST: u8 = 0x01;
    pub const RESPONSE: u8 = 0x02;
    pub const CONFIRM: u8 = 0x03;
    pub const RANDOM: u8 = 0x04;
    pub const FAILED: u8 = 0x05;
    pub const IDENTITY_KEY: u8 = 0x08;
    pub const IDENTITY_ADDRESS: u8 = 0x09;
    pub const SECURITY_REQUEST: u8 = 0x0B;
    pub const PUBLIC_KEY: u8 = 0x0C;
    pub const CHECK: u8 = 0x0D;
}

pub(crate) mod reason {
    pub const PASSKEY_ENTRY_FAILED: u8 = 0x01;
    pub const AUTHENTICATION_REQUIREMENTS: u8 = 0x03;
    pub const CONFIRM_VALUE_FAILED: u8 = 0x04;
    pub const PAIRING_NOT_SUPPORTED: u8 = 0x05;
    pub const COMMAND_NOT_SUPPORTED: u8 = 0x07;
    pub const UNSPECIFIED: u8 = 0x08;
    pub const INVALID_PARAMETERS: u8 = 0x0A;
    pub const CHECK_FAILED: u8 = 0x0B;
    pub const KEY_DERIVATION_NOT_ALLOWED: u8 = 0x0E;
}

const BONDING: u8 = 0x01;
const MITM: u8 = 0x04;
const SECURE_CONNECTIONS: u8 = 0x08;
/// Key distribution: identity key and address. The encryption key is not
/// sent with Secure Connections.
pub(crate) const IDENTITY: u8 = 0x02;
/// Key distribution: both sides make a link key for BR/EDR (3.6.1)
const LINK_KEY: u8 = 0x08;
/// The requirement that a key for the other transport is made with h7
pub(crate) const CT2: u8 = 0x20;
/// One round for each bit of a passkey
const PASSKEY_BITS: u8 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    JustWorks,
    CompareNumbers,
    /// This side types, or shows, the passkey
    TypePasskey,
    ShowPasskey,
}

/// The feature exchange as one side sent it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Features {
    pub io: u8,
    pub oob: u8,
    pub requirements: u8,
    pub key_size: u8,
    pub initiator_keys: u8,
    pub responder_keys: u8,
}

impl Features {
    pub fn read(data: &[u8]) -> Option<Features> {
        let &[io, oob, requirements, key_size, initiator_keys, responder_keys] = data else { return None };
        Some(Features { io, oob, requirements, key_size, initiator_keys, responder_keys })
    }

    pub fn write(self, code: u8) -> [u8; 7] {
        [code, self.io, self.oob, self.requirements, self.key_size, self.initiator_keys, self.responder_keys]
    }

    /// As the check covers them: highest byte first
    fn covered(self) -> [u8; 3] {
        [self.requirements, self.oob, self.io]
    }
}

pub(crate) struct Pairing {
    /// This host started it, as the central does
    initiator: bool,
    pub ticket: Option<Ticket>,
    ours: Features,
    theirs: Option<Features>,
    method: Method,
    their_public: Option<[u8; 64]>,
    secret: [u8; 32],
    our_nonce: [u8; 16],
    their_nonce: [u8; 16],
    their_confirm: Option<[u8; 16]>,
    passkey: Option<u32>,
    round: u8,
    /// Our confirm value of this round is sent
    confirmed: bool,
    mac_key: [u8; 16],
    long_term_key: Option<[u8; 16]>,
    /// The other side's check, if it came before ours could be made
    their_check: Option<[u8; 16]>,
    /// The link is encrypted with the new key: identities are exchanged
    encrypted: bool,
    identity_key: Option<[u8; 16]>,
    identity: Option<Address>,
}

impl Host {
    /// Pairs as the central. The link is encrypted afterwards.
    pub fn pair_le(&mut self, handle: u16) -> Ticket {
        let ticket = self.tickets.new_ticket();
        let ours = self.features();
        match self.links.get_mut(&handle).filter(|l| l.link.le) {
            None => self.fail(ticket, Failure::LinkDown),
            Some(link) if !link.link.outgoing => {
                self.fail(ticket, Failure::Other("only the central starts a pairing here".into()));
            }
            Some(link) if link.pairing.is_some() => {
                self.fail(ticket, Failure::Other("already pairing".into()));
            }
            Some(link) => {
                link.pairing = Some(Pairing::new(true, Some(ticket), ours));
                self.send_smp(handle, &ours.write(code::REQUEST));
            }
        }
        ticket
    }

    fn features(&self) -> Features {
        let rules = self.config.pairing;
        let mut requirements = SECURE_CONNECTIONS;
        if rules.bonding {
            requirements |= BONDING;
        }
        if rules.protected {
            requirements |= MITM;
        }
        let mut keys = if rules.bonding { IDENTITY } else { 0 };
        if let Some(h7) = self.le.link_keys {
            keys |= LINK_KEY;
            requirements |= if h7 { CT2 } else { 0 };
        }
        let io = rules.io as u8;
        Features { io, oob: 0, requirements, key_size: 16, initiator_keys: keys, responder_keys: keys }
    }

    /// Whether a pairing over LE, from the next one on, also leaves a link
    /// key for BR/EDR, if the other side agrees. `h7`: this side can make it
    /// that way, which older devices cannot.
    pub fn set_link_keys_over_le(&mut self, on: bool, h7: bool) {
        self.le.link_keys = on.then_some(h7);
    }

    /// The long term key of an LE link, highest byte first
    pub fn long_term_key(&self, handle: u16) -> Option<[u8; 16]> {
        let link = self.links.get(&handle)?;
        let new = link.pairing.as_ref().and_then(|p| p.long_term_key);
        new.or_else(|| self.keys.get(link.identity)?.long_term_key)
    }

    pub(crate) fn on_smp(&mut self, handle: u16, pdu: &[u8]) {
        let Some((&code, data)) = pdu.split_first() else { return };
        if let Err(reason) = self.on_smp_command(handle, code, data) {
            self.send_smp(handle, &[code::FAILED, reason]);
            self.pairing_ended(handle, Some(format!("failed here, reason 0x{reason:02x}")));
        }
    }

    fn on_smp_command(&mut self, handle: u16, code: u8, data: &[u8]) -> Result<(), u8> {
        let ours = self.features();
        let public = self.key_pair.public;
        let Some(link) = self.links.get_mut(&handle) else { return Ok(()) };
        match code {
            code::REQUEST => {
                if link.link.outgoing {
                    return Err(reason::COMMAND_NOT_SUPPORTED);
                }
                let theirs = Features::read(data).ok_or(reason::INVALID_PARAMETERS)?;
                let answer = Features {
                    initiator_keys: ours.initiator_keys & theirs.initiator_keys,
                    responder_keys: ours.responder_keys & theirs.responder_keys,
                    ..ours
                };
                let mut pairing = Pairing::new(false, None, answer);
                pairing.agree(theirs)?;
                link.pairing = Some(pairing);
                self.send_smp(handle, &answer.write(code::RESPONSE));
                return Ok(());
            }
            code::SECURITY_REQUEST => return Ok(()), // the user of this host decides when to pair
            code::FAILED => {
                let reason = data.first().copied().unwrap_or(reason::UNSPECIFIED);
                self.pairing_ended(handle, Some(format!("refused by the other device, reason 0x{reason:02x}")));
                return Ok(());
            }
            _ => {}
        }
        let Some(pairing) = &mut link.pairing else { return Err(reason::UNSPECIFIED) };
        let value = || <[u8; 16]>::try_from(data).map(reversed).map_err(|_| reason::INVALID_PARAMETERS);
        match code {
            code::RESPONSE if pairing.initiator && pairing.theirs.is_none() => {
                pairing.agree(Features::read(data).ok_or(reason::INVALID_PARAMETERS)?)?;
                self.send_public_key(handle);
            }
            code::PUBLIC_KEY if pairing.theirs.is_some() && pairing.their_public.is_none() => {
                let wire: [u8; 64] = data.try_into().map_err(|_| reason::INVALID_PARAMETERS)?;
                let mut theirs = wire;
                theirs[..32].reverse();
                theirs[32..].reverse();
                // Its own key sent back proves nothing (2.3.5.6.1)
                let secret = self.key_pair.shared_secret(&theirs).filter(|_| theirs[..32] != public[..32]);
                pairing.secret = secret.ok_or(reason::INVALID_PARAMETERS)?;
                pairing.their_public = Some(theirs);
                if !pairing.initiator {
                    self.send_public_key(handle);
                }
                self.begin_authentication(handle);
            }
            code::CONFIRM if pairing.their_public.is_some() => {
                pairing.their_confirm = Some(value()?);
                self.on_confirm(handle);
            }
            code::RANDOM if pairing.confirmed => {
                pairing.their_nonce = value()?;
                self.on_nonce(handle)?;
            }
            code::CHECK if pairing.long_term_key.is_some() => {
                pairing.their_check = Some(value()?);
                self.on_check(handle)?;
            }
            code::IDENTITY_KEY if pairing.encrypted => pairing.identity_key = Some(value()?),
            code::IDENTITY_ADDRESS if pairing.encrypted => {
                let [random, address @ ..] = <[u8; 7]>::try_from(data).map_err(|_| reason::INVALID_PARAMETERS)?;
                pairing.identity = Some(Address::from_wire(address, random & 1 != 0));
                if pairing.initiator {
                    self.send_identity(handle);
                }
                self.pairing_ended(handle, None);
            }
            _ if code <= 0x0E => return Err(reason::UNSPECIFIED),
            _ => return Err(reason::COMMAND_NOT_SUPPORTED),
        }
        Ok(())
    }

    fn pairing(&mut self, handle: u16) -> Option<&mut Pairing> {
        self.links.get_mut(&handle)?.pairing.as_mut()
    }

    fn send_public_key(&mut self, handle: u16) {
        let mut wire = self.key_pair.public;
        wire[..32].reverse();
        wire[32..].reverse();
        self.send_smp(handle, &[&[code::PUBLIC_KEY], &wire[..]].concat());
    }

    /// Both public keys are known
    fn begin_authentication(&mut self, handle: u16) {
        let Some(link) = self.links.get_mut(&handle) else { return };
        let Some(pairing) = &mut link.pairing else { return };
        let link = link.link;
        match pairing.method {
            // The responder commits to its number first
            Method::JustWorks | Method::CompareNumbers if !pairing.initiator => self.send_confirm(handle),
            Method::JustWorks | Method::CompareNumbers => pairing.confirmed = true, // nothing to commit to
            Method::TypePasskey => self.tell(Event::PasskeyWanted(link)),
            Method::ShowPasskey => {
                let number = u32::from_le_bytes(crypto::random()) % 1_000_000;
                pairing.passkey = Some(number);
                self.tell(Event::NumberShown { link, number });
                self.begin_round(handle);
            }
        }
    }

    pub(crate) fn enter_le_passkey(&mut self, handle: u16, passkey: Option<u32>) {
        let Some(pairing) = self.pairing(handle).filter(|p| p.method == Method::TypePasskey) else { return };
        if passkey.is_none() {
            self.send_smp(handle, &[code::FAILED, reason::PASSKEY_ENTRY_FAILED]);
            self.pairing_ended(handle, Some("no passkey was typed".into()));
            return;
        }
        pairing.passkey = passkey;
        self.begin_round(handle);
    }

    /// The initiator starts each round of a passkey; the responder answers,
    /// at once if the initiator was faster than the user
    fn begin_round(&mut self, handle: u16) {
        let Some(pairing) = self.pairing(handle) else { return };
        if pairing.initiator {
            self.send_confirm(handle);
        } else if pairing.their_confirm.is_some() {
            self.on_confirm(handle);
        }
    }

    fn send_confirm(&mut self, handle: u16) {
        let public = self.key_pair.public;
        let Some(pairing) = self.pairing(handle) else { return };
        let Some(theirs) = pairing.their_public else { return };
        pairing.our_nonce = crypto::random();
        pairing.confirmed = true;
        let value = crypto::confirm(&public[..32], &theirs[..32], &pairing.our_nonce, pairing.passkey_bit());
        self.send_value(handle, code::CONFIRM, value);
    }

    pub(crate) fn send_value(&mut self, handle: u16, code: u8, value: [u8; 16]) {
        self.send_smp(handle, &[&[code], &reversed(value)[..]].concat());
    }

    fn on_confirm(&mut self, handle: u16) {
        let Some(pairing) = self.pairing(handle) else { return };
        if pairing.initiator {
            if pairing.by_number() {
                pairing.our_nonce = crypto::random();
            }
            let nonce = pairing.our_nonce;
            self.send_value(handle, code::RANDOM, nonce);
        } else if pairing.passkey.is_some() {
            self.send_confirm(handle);
        }
        // Otherwise the user still types
    }

    fn on_nonce(&mut self, handle: u16) -> Result<(), u8> {
        let public = self.key_pair.public;
        let Some(link) = self.links.get_mut(&handle) else { return Ok(()) };
        let Some(pairing) = &mut link.pairing else { return Ok(()) };
        let link = link.link;
        let theirs = pairing.their_public.ok_or(reason::UNSPECIFIED)?;
        let (initiator, by_number) = (pairing.initiator, pairing.by_number());
        // Without a passkey only the responder committed to its number
        if initiator || !by_number {
            let expected = pairing.their_confirm.take().ok_or(reason::UNSPECIFIED)?;
            let bit = pairing.passkey_bit();
            if crypto::confirm(&theirs[..32], &public[..32], &pairing.their_nonce, bit) != expected {
                return Err(reason::CONFIRM_VALUE_FAILED);
            }
        }
        let (ours, their_nonce, method) = (pairing.our_nonce, pairing.their_nonce, pairing.method);
        pairing.confirmed = false;
        pairing.round += 1;
        let more = !by_number && pairing.round < PASSKEY_BITS;
        if !initiator {
            self.send_value(handle, code::RANDOM, ours);
        }
        if method == Method::CompareNumbers {
            let number = if initiator {
                crypto::comparison_number(&public[..32], &theirs[..32], &ours, &their_nonce)
            } else {
                crypto::comparison_number(&theirs[..32], &public[..32], &their_nonce, &ours)
            };
            self.tell(Event::NumberShown { link, number });
        }
        if more {
            self.begin_round(handle);
        } else {
            self.begin_check(handle);
        }
        Ok(())
    }

    /// Both sides know the numbers: they derive the keys and prove it
    fn begin_check(&mut self, handle: u16) {
        let Some(link) = self.links.get_mut(&handle) else { return };
        let (own, other) = (type_first(link.own_address), type_first(link.link.address));
        let Some(p) = &mut link.pairing else { return };
        let (mac_key, long_term_key) = if p.initiator {
            crypto::derive_keys(&p.secret, &p.our_nonce, &p.their_nonce, own, other)
        } else {
            crypto::derive_keys(&p.secret, &p.their_nonce, &p.our_nonce, other, own)
        };
        p.mac_key = mac_key;
        p.long_term_key = Some(long_term_key);
        if p.initiator {
            self.send_check(handle);
        }
    }

    fn send_check(&mut self, handle: u16) {
        let Some(link) = self.links.get_mut(&handle) else { return };
        let (own, other) = (type_first(link.own_address), type_first(link.link.address));
        let Some(p) = &link.pairing else { return };
        let r = p.passkey_number();
        let value = crypto::check(&p.mac_key, &p.our_nonce, &p.their_nonce, &r, p.ours.covered(), own, other);
        self.send_value(handle, code::CHECK, value);
    }

    fn on_check(&mut self, handle: u16) -> Result<(), u8> {
        let Some(link) = self.links.get_mut(&handle) else { return Ok(()) };
        let (own, other) = (type_first(link.own_address), type_first(link.link.address));
        let Some(p) = &mut link.pairing else { return Ok(()) };
        let (Some(theirs), Some(value)) = (p.theirs, p.their_check.take()) else { return Ok(()) };
        let r = p.passkey_number();
        if crypto::check(&p.mac_key, &p.their_nonce, &p.our_nonce, &r, theirs.covered(), other, own) != value {
            return Err(reason::CHECK_FAILED);
        }
        match (p.initiator, p.long_term_key) {
            (true, Some(key)) => self.start_le_encryption(handle, key, Then::Nothing),
            _ => self.send_check(handle),
        }
        Ok(())
    }

    /// The link got encrypted: with the new key, if a pairing is under way
    pub(crate) fn encrypted_while_pairing(&mut self, handle: u16) {
        let Some(p) = self.pairing(handle).filter(|p| p.long_term_key.is_some()) else { return };
        p.encrypted = true;
        let theirs = p.theirs.map_or(0, |t| if p.initiator { t.responder_keys } else { t.initiator_keys });
        let ours = if p.initiator { p.ours.responder_keys } else { p.ours.initiator_keys };
        let initiator = p.initiator;
        let they_send = theirs & ours & IDENTITY != 0;
        // The responder's keys come first
        if !initiator || !they_send {
            self.send_identity(handle);
        }
        if !they_send {
            self.pairing_ended(handle, None);
        }
    }

    fn send_identity(&mut self, handle: u16) {
        let Some(p) = self.pairing(handle) else { return };
        let theirs = p.theirs.map_or(0, |t| if p.initiator { t.initiator_keys } else { t.responder_keys });
        let ours = if p.initiator { p.ours.initiator_keys } else { p.ours.responder_keys };
        if theirs & ours & IDENTITY == 0 {
            return;
        }
        self.send_own_identity(handle);
    }

    pub(crate) fn send_own_identity(&mut self, handle: u16) {
        let key = self.config.identity.key;
        self.send_value(handle, code::IDENTITY_KEY, key);
        let identity = self.config.identity.address.unwrap_or(self.address);
        self.send_smp(handle, &[&[code::IDENTITY_ADDRESS], &identity.with_type()[..]].concat());
    }

    /// Stores the keys of a pairing that went well; `failure`: why it did not
    pub(crate) fn pairing_ended(&mut self, handle: u16, failure: Option<String>) {
        let Some(link) = self.links.get_mut(&handle) else { return };
        let Some(pairing) = link.pairing.take() else { return };
        if let Some(reason) = failure {
            let link = link.link;
            if let Some(ticket) = pairing.ticket {
                self.fail(ticket, Failure::Other(reason.clone()));
            }
            self.tell(Event::PairingFailed { link, reason });
            return;
        }
        if let Some(identity) = pairing.identity.filter(|i| i.bytes != [0; 6]) {
            link.identity = identity;
        }
        let (link, identity) = (link.link, link.identity);
        let link_key = pairing.link_key();
        self.store_keys(identity, |k| {
            k.long_term_key = pairing.long_term_key;
            k.identity_key = pairing.identity_key.filter(|key| *key != [0; 16]);
            k.link_key = link_key.or(k.link_key);
        });
        self.update_resolving_list();
        if let Some(key) = link_key {
            self.tell(Event::LinkKeyMade { link, device: identity, key });
        }
        self.tell(Event::Paired(link));
        self.done(pairing.ticket);
    }
}

/// An address as the formulas have it: type, then the highest byte first
fn type_first(address: Address) -> [u8; 7] {
    let [a, b, c, d, e, f] = address.bytes;
    [address.random.into(), a, b, c, d, e, f]
}

impl Pairing {
    fn new(initiator: bool, ticket: Option<Ticket>, ours: Features) -> Pairing {
        Pairing {
            initiator,
            ticket,
            ours,
            theirs: None,
            method: Method::JustWorks,
            their_public: None,
            secret: [0; 32],
            our_nonce: [0; 16],
            their_nonce: [0; 16],
            their_confirm: None,
            passkey: None,
            round: 0,
            confirmed: false,
            mac_key: [0; 16],
            long_term_key: None,
            their_check: None,
            encrypted: false,
            identity_key: None,
            identity: None,
        }
    }

    /// Settles the method from what both sides can do (2.3.5.1)
    fn agree(&mut self, theirs: Features) -> Result<(), u8> {
        const KEYBOARD_DISPLAY: u8 = 4;
        if theirs.requirements & SECURE_CONNECTIONS == 0 {
            return Err(reason::AUTHENTICATION_REQUIREMENTS);
        }
        if theirs.key_size < 7 || theirs.io > KEYBOARD_DISPLAY {
            return Err(reason::INVALID_PARAMETERS);
        }
        let (display, yes_no, keyboard, none) = (
            IoCapability::DisplayOnly as u8,
            IoCapability::DisplayYesNo as u8,
            IoCapability::KeyboardOnly as u8,
            IoCapability::NoInputNoOutput as u8,
        );
        self.method = match (self.ours.io, theirs.io) {
            _ if (self.ours.requirements | theirs.requirements) & MITM == 0 => Method::JustWorks,
            (a, b) if a == none || b == none => Method::JustWorks,
            (a, _) if a == keyboard => Method::TypePasskey,
            (_, b) if b == keyboard => Method::ShowPasskey,
            (a, b) if a == yes_no && (b == yes_no || b == KEYBOARD_DISPLAY) => Method::CompareNumbers,
            (a, b) if a == display && b == KEYBOARD_DISPLAY => Method::ShowPasskey,
            _ => Method::JustWorks,
        };
        self.theirs = Some(theirs);
        Ok(())
    }

    /// The link key both sides agreed to make, in the order of HCI
    fn link_key(&self) -> Option<[u8; 16]> {
        let theirs = self.theirs?;
        let keys = [self.ours.initiator_keys, self.ours.responder_keys, theirs.initiator_keys, theirs.responder_keys];
        let agreed = keys.iter().all(|k| k & LINK_KEY != 0);
        let h7 = self.ours.requirements & theirs.requirements & CT2 != 0;
        self.long_term_key.filter(|_| agreed).map(|key| reversed(crypto::link_key_from(&key, h7)))
    }

    fn by_number(&self) -> bool {
        matches!(self.method, Method::JustWorks | Method::CompareNumbers)
    }

    /// The bit of the passkey this round is about, as f4 takes it
    fn passkey_bit(&self) -> u8 {
        self.passkey.map_or(0, |p| 0x80 | (p >> self.round.min(31) & 1) as u8)
    }

    /// The passkey as f6 takes it; 0 without one
    fn passkey_number(&self) -> [u8; 16] {
        u128::from(self.passkey.unwrap_or(0)).to_be_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_method_follows_from_what_the_users_can_do() {
        let method = |ours: (u8, u8), theirs: (u8, u8)| {
            let features = |(io, mitm): (u8, u8)| Features {
                io,
                oob: 0,
                requirements: SECURE_CONNECTIONS | mitm,
                key_size: 16,
                initiator_keys: 0,
                responder_keys: 0,
            };
            let mut pairing = Pairing::new(true, None, features(ours));
            pairing.agree(features(theirs)).unwrap();
            pairing.method
        };
        assert_eq!(method((3, 0), (1, MITM)), Method::JustWorks);
        assert_eq!(method((2, 0), (1, 0)), Method::JustWorks);
        assert_eq!(method((2, MITM), (1, 0)), Method::TypePasskey);
        assert_eq!(method((1, 0), (2, MITM)), Method::ShowPasskey);
        assert_eq!(method((1, MITM), (1, 0)), Method::CompareNumbers);
        assert_eq!(method((1, MITM), (4, 0)), Method::CompareNumbers);
        assert_eq!(method((0, MITM), (1, 0)), Method::JustWorks);
    }
}
