//! One pairing with one device (Core Vol 3 Part H, 2.3 and 2.4), from
//! either end: "Just Works", as this side has neither a display nor keys,
//! with LE Secure Connections where the device can and LE legacy pairing
//! where it cannot. A keyboard being added may ask for a number instead,
//! which this side shows and the user types ("Passkey Entry"). Over a BR/EDR
//! link only keys change hands: its link key gives the LE one.
//!
//! The controller encrypts: [`Output::Encrypt`] asks for it (this side is
//! the initiator then), [`Pairing::on_encrypted`] tells the result.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::hci::le::LeAddr;
use bt_proto::smp::{
    Features, IO_DISPLAY_ONLY, IO_KEYBOARD_DISPLAY, IO_KEYBOARD_ONLY, IO_NO_INPUT_NO_OUTPUT, KEYPRESS_NOTIFICATION,
    Message, auth, dist, reason,
};

use super::Passkey;
use super::crypto::{self, Exchange, Key, KeyPair, Random, random};
use crate::Time;

/// A pairing without a word from the device for so long has failed (3.4)
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// The least the specification allows, and all there is
const MIN_KEY_SIZE: u8 = 7;
const MAX_KEY_SIZE: u8 = 16;
/// Keys that arrive before the controller says that the link is encrypted
const MAX_EARLY: usize = 8;
/// Secure Connections proves the number bit by bit (2.3.5.6.3)
const PASSKEY_BITS: u8 = 20;

/// What the link is that the pairing runs on
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// `cross`: a BR/EDR link key is wanted as well
    Le { cross: bool },
    /// Encrypted with Secure Connections, with this link key (in the order
    /// of HCI)
    BrEdr { link_key: Key },
}

/// What a device gave
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Bond {
    /// Its identity address, and its key for resolvable addresses
    pub identity: Option<LeAddr>,
    pub irk: Option<Key>,
    /// None: a pairing over BR/EDR that gave none
    pub ltk: Option<Key>,
    /// Both zero with Secure Connections
    pub ediv: u16,
    pub rand: [u8; 8],
    pub key_size: u8,
    pub secure_connections: bool,
    /// The user typed the number shown
    pub authenticated: bool,
    /// For the device's BR/EDR side, unauthenticated, in the order of HCI
    pub link_key: Option<Key>,
    /// The link key was derived with h7 (both sides know CT2), not h6
    pub link_key_h7: bool,
}

/// Keys are secrets
impl std::fmt::Debug for Bond {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Bond(identity {}, irk {}, ltk {}, secure connections {}, link key {})",
            self.identity.is_some(),
            self.irk.is_some(),
            self.ltk.is_some(),
            self.secure_connections,
            self.link_key.is_some()
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The device ended it (reason of Pairing Failed)
    Refused(u8),
    /// This side did, for what the device sent
    Rejected(u8),
    /// The device said nothing for [`TIMEOUT`]
    Timeout,
    /// The link could not be encrypted (HCI status)
    Encryption(u8),
    /// The link went down (HCI reason)
    LinkDown(u8),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Send(Message),
    /// Encrypt the link with this key
    Encrypt {
        key: Key,
        ediv: u16,
        rand: [u8; 8],
    },
    /// The user is to type this number on the device
    Passkey(Passkey),
    /// The last output
    Done(Result<Bond, Failure>),
}

/// What is waited for
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The Pairing Response
    Response,
    PublicKey,
    Confirm,
    Random,
    DhKeyCheck,
    Encryption,
    /// The device's keys
    Keys,
    Ended,
}

pub struct Pairing {
    initiator: bool,
    transport: Transport,
    local: LeAddr,
    peer: LeAddr,
    fill: Random,
    state: State,
    deadline: Time,
    /// As sent, code first
    request: Features,
    response: Features,
    secure_connections: bool,
    /// The number both ends know; None: "Just Works"
    passkey: Option<Passkey>,
    /// The bit of it that is proved
    round: u8,
    pair: Option<KeyPair>,
    peer_x: [u8; 32],
    dhkey: [u8; 32],
    nonce: Key,
    peer_nonce: Key,
    peer_confirm: Key,
    /// What the device's DHKey check must be
    peer_check: Key,
    /// The link's key while pairing: the long or the short term one
    key: Key,
    bond: Bond,
    /// Messages with keys that are still to come
    awaited: Vec<u8>,
    early: Vec<Message>,
    out: VecDeque<Output>,
}

/// Neither keys nor numbers
impl std::fmt::Debug for Pairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pairing({:?})", self.state)
    }
}

fn offer(transport: Transport) -> Features {
    let keys = dist::ENCRYPTION | dist::IDENTITY;
    match transport {
        Transport::Le { cross } => {
            let keys = if cross { keys | dist::LINK_KEY } else { keys };
            Features {
                io: IO_NO_INPUT_NO_OUTPUT,
                oob: 0,
                auth: auth::BONDING | auth::SECURE_CONNECTIONS | auth::CT2,
                key_size: MAX_KEY_SIZE,
                initiator_keys: keys,
                responder_keys: keys,
            }
        }
        // Of the first three fields only CT2 has a meaning there
        Transport::BrEdr { .. } => Features {
            io: 0,
            oob: 0,
            auth: auth::CT2,
            key_size: MAX_KEY_SIZE,
            initiator_keys: keys,
            responder_keys: keys,
        },
    }
}

fn coded(code: u8, f: Features) -> [u8; 7] {
    let mut b = [code; 7];
    b[1..].copy_from_slice(&f.to_bytes());
    b
}

impl Pairing {
    fn new(
        now: Time,
        initiator: bool,
        (transport, own): (Transport, Features),
        local: LeAddr,
        peer: LeAddr,
        fill: Random,
    ) -> Pairing {
        Pairing {
            initiator,
            transport,
            local,
            peer,
            fill,
            state: State::Response,
            deadline: now + TIMEOUT,
            request: own,
            response: own,
            secure_connections: false,
            passkey: None,
            round: 0,
            pair: None,
            peer_x: [0; 32],
            dhkey: [0; 32],
            nonce: [0; 16],
            peer_nonce: [0; 16],
            peer_confirm: [0; 16],
            peer_check: [0; 16],
            key: [0; 16],
            bond: Bond::default(),
            awaited: Vec::new(),
            early: Vec::new(),
            out: VecDeque::new(),
        }
    }

    /// Begins a pairing. `local` and `peer` are the addresses the link was
    /// made with. `display`: the user can read a number here, if the device
    /// asks for one.
    pub fn initiate(
        now: Time,
        transport: Transport,
        display: bool,
        local: LeAddr,
        peer: LeAddr,
        fill: Random,
    ) -> Pairing {
        let mut own = offer(transport);
        if display {
            own.io = IO_DISPLAY_ONLY;
        }
        let mut p = Pairing::new(now, true, (transport, own), local, peer, fill);
        p.send(Message::Request(p.request));
        p
    }

    /// Answers the device's Pairing Request
    pub fn respond(
        now: Time,
        transport: Transport,
        local: LeAddr,
        peer: LeAddr,
        fill: Random,
        request: Features,
    ) -> Pairing {
        Pairing::answer(now, (transport, offer(transport)), local, peer, fill, request)
    }

    fn answer(
        now: Time,
        own: (Transport, Features),
        local: LeAddr,
        peer: LeAddr,
        fill: Random,
        request: Features,
    ) -> Pairing {
        let transport = own.0;
        let mut p = Pairing::new(now, false, own, local, peer, fill);
        p.request = request;
        p.response.initiator_keys &= request.initiator_keys;
        p.response.responder_keys &= request.responder_keys;
        if p.negotiate(request) {
            p.send(Message::Response(p.response));
            match transport {
                Transport::BrEdr { .. } => p.exchange_keys(),
                Transport::Le { .. } => {
                    p.state = if p.secure_connections { State::PublicKey } else { State::Confirm };
                }
            }
        }
        p
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    pub fn next_timeout(&self) -> Option<Time> {
        (self.state != State::Ended).then_some(self.deadline)
    }

    pub fn on_timeout(&mut self, now: Time) {
        if self.state != State::Ended && self.deadline <= now {
            self.end(Err(Failure::Timeout));
        }
    }

    pub fn on_link_down(&mut self, reason: u8) {
        self.end(Err(Failure::LinkDown(reason)));
    }

    /// The key the link is to be encrypted with, which a peripheral's
    /// controller asks for
    pub fn responder_key(&self) -> Option<Key> {
        (!self.initiator && self.state == State::Encryption).then_some(self.key)
    }

    fn send(&mut self, m: Message) {
        self.out.push_back(Output::Send(m));
    }

    fn end(&mut self, result: Result<Bond, Failure>) {
        if self.state != State::Ended {
            self.state = State::Ended;
            self.out.push_back(Output::Done(result));
        }
    }

    fn reject(&mut self, why: u8) {
        if self.state != State::Ended {
            self.send(Message::Failed(why));
            self.end(Err(Failure::Rejected(why)));
        }
    }

    /// Settles what both offered; false when they do not agree
    fn negotiate(&mut self, theirs: Features) -> bool {
        let size = theirs.key_size.min(MAX_KEY_SIZE);
        if size < MIN_KEY_SIZE {
            self.reject(reason::ENCRYPTION_KEY_SIZE);
            return false;
        }
        self.bond.key_size = size;
        self.secure_connections = match self.transport {
            Transport::Le { .. } => self.request.auth & self.response.auth & auth::SECURE_CONNECTIONS != 0,
            Transport::BrEdr { .. } => true,
        };
        self.bond.secure_connections = self.secure_connections;
        // It says it has data of ours from another channel, which we gave
        // to nobody
        if matches!(self.transport, Transport::Le { .. }) && self.secure_connections && theirs.oob != 0 {
            self.reject(reason::INVALID_PARAMETERS);
            return false;
        }
        let le = matches!(self.transport, Transport::Le { .. });
        let shows = le && self.initiator && self.request.io == IO_DISPLAY_ONLY;
        let types = matches!(theirs.io, IO_KEYBOARD_ONLY | IO_KEYBOARD_DISPLAY);
        // Only a device that wants more than "Just Works" gets it: this
        // side does not ask
        if shows && types && theirs.auth & auth::MITM != 0 {
            let passkey = Passkey::random(self.fill);
            self.passkey = Some(passkey);
            self.bond.authenticated = true;
            self.out.push_back(Output::Passkey(passkey));
        }
        true
    }

    /// The number as the temporary key of legacy pairing and in the check of
    /// the exchange; that of "Just Works" is zero
    fn temporary_key(&self) -> Key {
        self.passkey.map_or([0; 16], Passkey::to_key)
    }

    /// What a confirm value of Secure Connections proves in this round
    fn proof(&self) -> u8 {
        self.passkey.map_or(0, |p| 0x80 | (p.0 >> self.round & 1) as u8)
    }

    /// The keys one end gives, as both agreed
    fn agreed(&self, initiator: bool) -> u8 {
        if initiator {
            self.request.initiator_keys & self.response.initiator_keys
        } else {
            self.request.responder_keys & self.response.responder_keys
        }
    }

    fn both_have(&self, key: u8) -> bool {
        self.agreed(true) & self.agreed(false) & key != 0
    }

    fn ct2(&self) -> bool {
        self.request.auth & self.response.auth & auth::CT2 != 0
    }

    fn sides(&self) -> (LeAddr, LeAddr) {
        if self.initiator { (self.local, self.peer) } else { (self.peer, self.local) }
    }

    fn exchange(&self) -> Exchange {
        let (initiator, responder) = self.sides();
        Exchange { request: coded(0x01, self.request), response: coded(0x02, self.response), initiator, responder }
    }

    pub fn on_message(&mut self, now: Time, pdu: &[u8]) {
        if self.state == State::Ended {
            return;
        }
        if self.passkey.is_some() && pdu.first() == Some(&KEYPRESS_NOTIFICATION) {
            self.deadline = now + TIMEOUT;
            return;
        }
        let m = match Message::parse(pdu) {
            Ok(Some(m)) => m,
            Ok(None) => return self.reject(reason::COMMAND_NOT_SUPPORTED),
            Err(_) => return self.reject(reason::INVALID_PARAMETERS),
        };
        self.deadline = now + TIMEOUT;
        match (self.state, m) {
            (_, Message::Failed(why)) => self.end(Err(Failure::Refused(why))),
            // What it asks for is under way
            (_, Message::SecurityRequest { .. }) => {}
            (State::Response, Message::Response(f)) if self.initiator => self.on_response(f),
            (State::PublicKey, Message::PublicKey(x, y)) => self.on_public_key((x, y)),
            (State::Confirm, Message::Confirm(c)) => self.on_confirm(c),
            (State::Random, Message::Random(r)) => self.on_random(r),
            (State::DhKeyCheck, Message::DhKeyCheck(e)) => self.on_check(e),
            (State::Encryption, m) if m.code() >= 0x06 && m.code() <= 0x0A && self.early.len() < MAX_EARLY => {
                self.early.push(m);
            }
            (State::Keys, m) => self.on_key(m),
            _ => self.reject(reason::UNSPECIFIED),
        }
    }

    fn on_response(&mut self, response: Features) {
        self.response = response;
        if !self.negotiate(response) {
            return;
        }
        if matches!(self.transport, Transport::BrEdr { .. }) {
            self.exchange_keys();
        } else if self.secure_connections {
            self.send_public_key();
            self.state = State::PublicKey;
        } else {
            self.send_legacy_confirm();
            self.state = State::Confirm;
        }
    }

    fn send_public_key(&mut self) {
        let pair = KeyPair::new(self.fill);
        self.send(Message::PublicKey(pair.public.0, pair.public.1));
        self.pair = Some(pair);
    }

    fn own_x(&self) -> [u8; 32] {
        self.pair.as_ref().map_or([0; 32], |p| p.public.0)
    }

    fn on_public_key(&mut self, key: ([u8; 32], [u8; 32])) {
        if !self.initiator {
            self.send_public_key();
        }
        // Our own key come back: whoever sends it learns the number shown
        let theirs = self.pair.as_ref().filter(|p| p.public.0 != key.0);
        let Some(dhkey) = theirs.and_then(|p| p.agree(&key)) else {
            return self.reject(reason::INVALID_PARAMETERS);
        };
        self.dhkey = dhkey;
        self.peer_x = key.0;
        self.nonce = random(self.fill);
        self.state = State::Confirm;
        match (self.initiator, self.passkey) {
            // The device commits first
            (true, None) => {}
            (true, Some(_)) => self.send_confirm(),
            (false, None) => {
                self.send_confirm();
                self.state = State::Random;
            }
            (false, Some(_)) => {}
        }
    }

    /// Secure Connections: commits to a number of this side's
    fn send_confirm(&mut self) {
        self.nonce = random(self.fill);
        let confirm = crypto::f4(&self.own_x(), &self.peer_x, &self.nonce, self.proof());
        self.send(Message::Confirm(confirm));
    }

    fn send_legacy_confirm(&mut self) {
        self.nonce = random(self.fill);
        self.send(Message::Confirm(crypto::c1(&self.temporary_key(), self.nonce, &self.exchange())));
    }

    fn on_confirm(&mut self, confirm: Key) {
        self.peer_confirm = confirm;
        self.state = State::Random;
        if self.initiator {
            self.send(Message::Random(self.nonce));
        } else if self.secure_connections {
            self.send_confirm();
        } else {
            self.send_legacy_confirm();
        }
    }

    fn on_random(&mut self, theirs: Key) {
        self.peer_nonce = theirs;
        let expected = if !self.secure_connections {
            Some(crypto::c1(&self.temporary_key(), theirs, &self.exchange()))
        } else if self.initiator || self.passkey.is_some() {
            Some(crypto::f4(&self.peer_x, &self.own_x(), &theirs, self.proof()))
        } else {
            // The initiator commits to nothing with "Just Works"
            None
        };
        if expected.is_some_and(|c| c != self.peer_confirm) {
            return self.reject(reason::CONFIRM_VALUE_FAILED);
        }
        if !self.initiator {
            self.send(Message::Random(self.nonce));
        }
        if !self.secure_connections {
            self.use_short_term_key();
        } else if self.passkey.is_some() && self.round + 1 < PASSKEY_BITS {
            self.round += 1;
            self.state = State::Confirm;
            if self.initiator {
                self.send_confirm();
            }
        } else {
            self.check_exchange();
        }
    }

    fn use_short_term_key(&mut self) {
        let (initiator, responder) =
            if self.initiator { (self.nonce, self.peer_nonce) } else { (self.peer_nonce, self.nonce) };
        self.key = self.shortened(crypto::s1(&self.temporary_key(), responder, initiator));
        self.encrypt();
    }

    /// A key of the size both agreed on: its most significant part is zero
    fn shortened(&self, mut key: Key) -> Key {
        key[..usize::from(MAX_KEY_SIZE - self.bond.key_size)].fill(0);
        key
    }

    fn check_exchange(&mut self) {
        let (a, b) = self.sides();
        let (na, nb) = if self.initiator { (self.nonce, self.peer_nonce) } else { (self.peer_nonce, self.nonce) };
        let (mac_key, ltk) = crypto::f5(&self.dhkey, &na, &nb, a, b);
        let io = |f: Features| [f.auth, f.oob, f.io];
        let number = self.temporary_key();
        let of_a = crypto::f6(&mac_key, &na, &nb, &number, io(self.request), a, b);
        let of_b = crypto::f6(&mac_key, &nb, &na, &number, io(self.response), b, a);
        self.key = self.shortened(ltk);
        self.bond.ltk = Some(self.key);
        if self.both_have(dist::LINK_KEY) && self.bond.key_size == MAX_KEY_SIZE {
            let mut key = crypto::link_key_from_ltk(&ltk, self.ct2());
            key.reverse();
            self.bond.link_key = Some(key);
            self.bond.link_key_h7 = self.ct2();
        }
        self.state = State::DhKeyCheck;
        if self.initiator {
            self.peer_check = of_b;
            self.send(Message::DhKeyCheck(of_a));
        } else {
            self.peer_check = of_a;
            // Ours, once the initiator's is right
            self.peer_confirm = of_b;
        }
    }

    fn on_check(&mut self, check: Key) {
        if check != self.peer_check {
            return self.reject(reason::DHKEY_CHECK_FAILED);
        }
        if !self.initiator {
            self.send(Message::DhKeyCheck(self.peer_confirm));
        }
        self.encrypt();
    }

    fn encrypt(&mut self) {
        self.state = State::Encryption;
        if self.initiator {
            self.out.push_back(Output::Encrypt { key: self.key, ediv: 0, rand: [0; 8] });
        }
    }

    /// The link's encryption with the key of this pairing is on, or failed
    /// with an HCI status
    pub fn on_encrypted(&mut self, now: Time, result: Result<(), u8>) {
        if self.state != State::Encryption {
            return;
        }
        self.deadline = now + TIMEOUT;
        match result {
            Ok(()) => self.exchange_keys(),
            Err(status) => self.end(Err(Failure::Encryption(status))),
        }
    }

    /// The responder's keys come first, then the initiator's
    fn exchange_keys(&mut self) {
        if let Transport::BrEdr { mut link_key } = self.transport
            && self.both_have(dist::ENCRYPTION)
        {
            link_key.reverse();
            self.bond.ltk = Some(self.shortened(crypto::ltk_from_link_key(&link_key, self.ct2())));
        }
        let theirs = self.agreed(!self.initiator);
        if theirs & dist::ENCRYPTION != 0 && !self.secure_connections {
            self.awaited.extend([0x06, 0x07]);
        }
        if theirs & dist::IDENTITY != 0 {
            self.awaited.extend([0x08, 0x09]);
        }
        self.state = State::Keys;
        if !self.initiator {
            self.give_keys();
        }
        for m in std::mem::take(&mut self.early) {
            if self.state == State::Keys {
                self.on_key(m);
            }
        }
        self.check_complete();
    }

    fn give_keys(&mut self) {
        let ours = self.agreed(self.initiator);
        if ours & dist::ENCRYPTION != 0 && !self.secure_connections {
            let ltk = self.shortened(random(self.fill));
            let [a, b] = random(self.fill);
            let (ediv, rand) = (u16::from_le_bytes([a, b]), random(self.fill));
            self.send(Message::EncryptionInformation(ltk));
            self.send(Message::CentralIdentification { ediv, rand });
            // The peripheral's is used. The central's is for a link on which
            // the roles are the other way round: there is none, so nothing
            // is kept of it.
            if !self.initiator {
                (self.bond.ltk, self.bond.ediv, self.bond.rand) = (Some(ltk), ediv, rand);
            }
        }
        if ours & dist::IDENTITY != 0 {
            // This side never hides behind resolvable addresses: no key
            self.send(Message::IdentityInformation([0; 16]));
            self.send(Message::IdentityAddress { random: self.local.random, addr: self.local.addr });
        }
    }

    fn on_key(&mut self, m: Message) {
        let Some(i) = self.awaited.iter().position(|c| *c == m.code()) else {
            return self.reject(reason::UNSPECIFIED);
        };
        self.awaited.remove(i);
        match m {
            // See Pairing::give_keys
            Message::EncryptionInformation(_) | Message::CentralIdentification { .. } if !self.initiator => {}
            Message::EncryptionInformation(key) => self.bond.ltk = Some(key),
            Message::CentralIdentification { ediv, rand } => (self.bond.ediv, self.bond.rand) = (ediv, rand),
            // All zero: it has none
            Message::IdentityInformation(irk) => self.bond.irk = Some(irk).filter(|k| *k != [0; 16]),
            Message::IdentityAddress { random, addr } => {
                self.bond.identity = Some(LeAddr { random, addr }).filter(|a| a.addr != BdAddr([0; 6]));
            }
            _ => {}
        }
        self.check_complete();
    }

    fn check_complete(&mut self) {
        if self.state == State::Keys && self.awaited.is_empty() {
            if self.initiator {
                self.give_keys();
            }
            let bond = std::mem::take(&mut self.bond);
            self.end(Ok(bond));
        }
    }
}

#[cfg(test)]
mod tests;
