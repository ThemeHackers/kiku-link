//! The ACL links: paging, links devices open, authentication and encryption
//! with Secure Simple Pairing "Just Works", roles and the end of a link.
//!
//! Controllers page one device at a time, so further connects wait. A link
//! that is going down is waited for before its device is paged again: a
//! controller refuses the page, or loses it.
//!
//! Link keys are secrets of the layer above: [`Output::KeyNeeded`] asks for
//! one, [`Links::link_key_reply`] gives it, [`Output::KeyCreated`] hands a
//! new one over to be stored.
//!
//! One device at a time may pair with a number that the user reads here and
//! types there ([`Links::set_display`]): a keyboard being added.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::hci::{Command, Event, LinkType, Role, status};

use crate::Time;
use crate::note::Note;
use crate::smp::{Passkey, Random};

/// Beyond the controller's own page timeout: it lost the page
const PAGE_GRACE: Duration = Duration::from_secs(3);
/// A cancelled page ends at once
const CANCEL_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the link a device opens itself may take to come up after the
/// controller refused our page for it
const CROSSED_TIMEOUT: Duration = Duration::from_secs(5);
/// Pairing included (LMP gives up after 30 s)
const SECURITY_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a device may take to encrypt the link itself after its
/// authentication or encryption collided with ours (MOMENTUM True Wireless
/// 5: 3 s, #671)
const DEVICE_SECURITY_TIMEOUT: Duration = Duration::from_secs(6);
/// The controller waits longer for the answer to a key request
const KEY_REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// A link whose device stopped answering ends at its supervision timeout
/// (20 s by default)
const CLOSE_TIMEOUT: Duration = Duration::from_secs(25);

/// All packet types with 1, 3 and 5 slots, EDR included (its bits forbid)
pub(crate) const PACKET_TYPES: u16 = 0xCC18;
/// A shorter encryption key can be guessed: a device in between may have
/// talked both ends into it (KNOB). The least the Security Manager accepts
/// as well.
const MIN_KEY_SIZE: u8 = 7;
const IO_NO_INPUT_NO_OUTPUT: u8 = 0x03;
const IO_DISPLAY_ONLY: u8 = 0x00;
/// General bonding, no protection against a man in the middle: "Just Works"
const AUTH_GENERAL_BONDING: u8 = 0x04;
/// The PIN of headphones from before Secure Simple Pairing
const LEGACY_PIN: &[u8] = b"0000";

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Command(Command),
    /// A link is up, or was already when it was asked for (`reused`)
    Up {
        handle: u16,
        addr: BdAddr,
        incoming: bool,
        reused: bool,
    },
    /// No link to the device, with the HCI status
    PageFailed {
        addr: BdAddr,
        status: u8,
    },
    Down {
        handle: u16,
        addr: BdAddr,
        reason: u8,
    },
    /// The link is encrypted, or could not be secured (HCI status)
    Security {
        handle: u16,
        result: Result<(), u8>,
    },
    /// Encryption is on, with a key of so many bytes (None: the controller
    /// cannot tell)
    Encrypted {
        handle: u16,
        key_size: Option<u8>,
        aes_ccm: bool,
    },
    RoleChanged {
        addr: BdAddr,
        role: Role,
    },
    KeyNeeded {
        addr: BdAddr,
    },
    KeyCreated {
        addr: BdAddr,
        key: [u8; 16],
        key_type: u8,
    },
    /// The user is to type this number on the device; `legacy`: as its PIN
    Passkey {
        addr: BdAddr,
        passkey: Passkey,
        legacy: bool,
    },
    /// The pairing with the device of [`Links::set_display`] ended, well or
    /// not: it shows no number any more
    DisplayEnded {
        addr: BdAddr,
    },
    Note(BdAddr, Note),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Security {
    None,
    /// Ours runs
    Running {
        deadline: Time,
    },
    /// Ours collided with the device's own, which goes on
    Device {
        deadline: Time,
        /// It was the encryption, not the authentication
        encryption: bool,
        status: u8,
    },
}

struct Link {
    handle: u16,
    addr: BdAddr,
    /// The device paged this side
    by_device: bool,
    role: Role,
    /// Encryption is on and its key is long enough
    encrypted: bool,
    /// ... with AES-CCM, the cipher of Secure Connections
    aes_ccm: bool,
    /// The link key in use
    key: Option<[u8; 16]>,
    /// Encryption is on, the size of its key was asked for
    checking: bool,
    security: Security,
    /// Disconnect was sent; until when its end is waited for
    closing: Option<Time>,
}

/// Without its key
impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Link(0x{:04X}, encrypted {}, {:?})", self.handle, self.encrypted, self.security)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageState {
    Paging,
    Cancelled,
    /// The device was paging us
    Crossed,
}

#[derive(Debug)]
struct Page {
    addr: BdAddr,
    state: PageState,
    deadline: Time,
}

#[derive(Debug)]
pub struct Links {
    page_timeout: Duration,
    /// Devices that pair without being asked to may do so
    pair_incoming: bool,
    /// The controller can tell the size of an encryption key
    key_sizes: bool,
    links: Vec<Link>,
    page: Option<Page>,
    /// Connects that wait for their turn or for the old link's end
    wanted: VecDeque<BdAddr>,
    key_requests: Vec<(BdAddr, Time)>,
    /// A role change told before its link: a device takes the central's role
    /// while the link is being made
    early_role: Option<(BdAddr, Role)>,
    /// [`Links::set_display`]
    display: Option<(BdAddr, Random)>,
    out: VecDeque<Output>,
}

impl Links {
    pub fn new(page_timeout: Duration, pair_incoming: bool) -> Links {
        Links {
            page_timeout,
            pair_incoming,
            key_sizes: false,
            links: Vec::new(),
            page: None,
            wanted: VecDeque::new(),
            key_requests: Vec::new(),
            early_role: None,
            display: None,
            out: VecDeque::new(),
        }
    }

    /// The one device that may pair with a number shown to the user, with
    /// the random bytes for a PIN; it pairs without one if it can. Ends with
    /// the pairing.
    pub fn set_display(&mut self, display: Option<(BdAddr, Random)>) {
        self.display = display;
    }

    fn is_displayed(&self, addr: BdAddr) -> bool {
        self.display.is_some_and(|d| d.0 == addr)
    }

    fn pairing_ended(&mut self, addr: BdAddr) {
        if self.is_displayed(addr) {
            self.display = None;
            self.out.push_back(Output::DisplayEnded { addr });
        }
    }

    /// Whether the controller has Read Encryption Key Size
    pub fn set_key_sizes(&mut self, known: bool) {
        self.key_sizes = known;
    }

    /// Whether devices may pair that are not asked to
    pub fn set_pair_incoming(&mut self, may: bool) {
        self.pair_incoming = may;
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    /// Nothing waits for its owner
    pub fn is_idle(&self) -> bool {
        self.out.is_empty()
    }

    fn command(&mut self, c: Command) {
        self.out.push_back(Output::Command(c));
    }

    fn link(&mut self, handle: u16) -> Option<&mut Link> {
        self.links.iter_mut().find(|l| l.handle == handle)
    }

    pub fn is_encrypted(&self, handle: u16) -> bool {
        self.links.iter().any(|l| l.handle == handle && l.encrypted)
    }

    pub fn is_up(&self, handle: u16) -> bool {
        self.links.iter().any(|l| l.handle == handle && l.closing.is_none())
    }

    /// The device opened the link, not this side
    pub fn is_by_device(&self, handle: u16) -> bool {
        self.links.iter().any(|l| l.handle == handle && l.by_device)
    }

    pub fn addr(&self, handle: u16) -> Option<BdAddr> {
        self.links.iter().find(|l| l.handle == handle).map(|l| l.addr)
    }

    pub fn handle(&self, addr: BdAddr) -> Option<u16> {
        self.links.iter().find(|l| l.addr == addr).map(|l| l.handle)
    }

    pub fn role(&self, handle: u16) -> Option<Role> {
        self.links.iter().find(|l| l.handle == handle).map(|l| l.role)
    }

    /// Gets a link to the device: the one that is up, or a new one
    pub fn connect(&mut self, now: Time, addr: BdAddr) {
        if let Some(l) = self.links.iter().find(|l| l.addr == addr && l.closing.is_none()) {
            let handle = l.handle;
            self.out.push_back(Output::Up { handle, addr, incoming: false, reused: true });
            return;
        }
        let paging = self.page.as_ref().is_some_and(|p| p.addr == addr && p.state != PageState::Cancelled);
        if !paging && !self.wanted.contains(&addr) {
            self.wanted.push_back(addr);
        }
        self.page_next(now);
    }

    /// Takes a connect back. [`Output::PageFailed`] follows if it was not
    /// too late.
    pub fn cancel_connect(&mut self, now: Time, addr: BdAddr) {
        if let Some(i) = self.wanted.iter().position(|a| *a == addr) {
            self.wanted.remove(i);
            self.out.push_back(Output::PageFailed { addr, status: status::UNKNOWN_CONNECTION });
        }
        if let Some(p) = self.page.as_mut().filter(|p| p.addr == addr) {
            match p.state {
                PageState::Paging => {
                    p.state = PageState::Cancelled;
                    p.deadline = now + CANCEL_TIMEOUT;
                    self.command(Command::CreateConnectionCancel { addr });
                }
                PageState::Crossed => self.page_failed(now, status::UNKNOWN_CONNECTION),
                PageState::Cancelled => {}
            }
        }
    }

    fn page_next(&mut self, now: Time) {
        if self.page.is_some() {
            return;
        }
        let closing = |a: &BdAddr| self.links.iter().any(|l| l.addr == *a);
        let Some(i) = self.wanted.iter().position(|a| !closing(a)) else { return };
        let Some(addr) = self.wanted.remove(i) else { return };
        self.page = Some(Page { addr, state: PageState::Paging, deadline: now + self.page_timeout + PAGE_GRACE });
        self.command(Command::CreateConnection { addr, packet_types: PACKET_TYPES, allow_role_switch: true });
    }

    fn page_failed(&mut self, now: Time, status: u8) {
        if let Some(p) = self.page.take() {
            self.out.push_back(Output::PageFailed { addr: p.addr, status });
        }
        self.page_next(now);
    }

    /// Our page ended without a link
    fn page_ended(&mut self, now: Time, status: u8) {
        let Some(p) = self.page.as_mut() else { return };
        if status == status::CONNECTION_ALREADY_EXISTS && p.state == PageState::Paging {
            // Headphones that were just turned on page the PC they used
            // last. The controller refuses our page then, and their link
            // comes up a moment later.
            p.state = PageState::Crossed;
            p.deadline = now + CROSSED_TIMEOUT;
            self.out.push_back(Output::Note(p.addr, Note::CrossedPage));
            return;
        }
        self.page_failed(now, status);
    }

    pub fn disconnect(&mut self, now: Time, handle: u16, reason: u8) {
        if let Some(l) = self.link(handle).filter(|l| l.closing.is_none()) {
            l.closing = Some(now + CLOSE_TIMEOUT);
            self.command(Command::Disconnect { handle, reason });
        }
    }

    /// Authenticates and encrypts the link; [`Output::Security`] tells how
    /// it went, at once if it is encrypted already
    pub fn secure(&mut self, now: Time, handle: u16) {
        let Some(l) = self.link(handle) else {
            self.out.push_back(Output::Security { handle, result: Err(status::UNKNOWN_CONNECTION) });
            return;
        };
        if l.encrypted {
            self.out.push_back(Output::Security { handle, result: Ok(()) });
        } else if l.security == Security::None && !l.checking {
            l.security = Security::Running { deadline: now + SECURITY_TIMEOUT };
            self.command(Command::AuthenticationRequested { handle });
        }
    }

    /// The stored link key a [`Output::KeyNeeded`] asked for; None: pair
    pub fn link_key_reply(&mut self, addr: BdAddr, key: Option<[u8; 16]>) {
        let Some(i) = self.key_requests.iter().position(|r| r.0 == addr) else { return };
        self.key_requests.remove(i);
        self.use_key(addr, key);
        self.command(match key {
            Some(key) => Command::LinkKeyRequestReply { addr, key },
            None => Command::LinkKeyRequestNegativeReply { addr },
        });
    }

    fn use_key(&mut self, addr: BdAddr, key: Option<[u8; 16]>) {
        if let Some(l) = self.links.iter_mut().find(|l| l.addr == addr) {
            l.key = key;
        }
    }

    /// The link key, if the link is encrypted with Secure Connections: LE
    /// keys may be made from it
    pub fn secure_key(&self, handle: u16) -> Option<[u8; 16]> {
        self.links.iter().find(|l| l.handle == handle && l.encrypted && l.aes_ccm)?.key
    }

    /// Asks to become the central of a link the device opened
    pub fn request_central(&mut self, handle: u16) {
        if let Some(l) = self.link(handle).filter(|l| l.role == Role::Peripheral) {
            let addr = l.addr;
            self.command(Command::SwitchRole { addr, role: Role::Central });
        }
    }

    /// Whether the device may pair now: we asked for it, or all may
    fn may_pair(&self, addr: BdAddr) -> bool {
        self.pair_incoming || self.links.iter().any(|l| l.addr == addr && l.security != Security::None)
    }

    fn security_ended(&mut self, handle: u16, result: Result<(), u8>) {
        if let Some(l) = self.link(handle) {
            let (addr, before) = (l.addr, std::mem::replace(&mut l.security, Security::None));
            if let Security::Device { encryption, .. } = before {
                let note = if result.is_ok() { Note::DeviceSecured } else { Note::DeviceDidNotSecure { encryption } };
                self.out.push_back(Output::Note(addr, note));
            }
            self.out.push_back(Output::Security { handle, result });
        }
    }

    fn encryption_on(&mut self, now: Time, handle: u16, key_size: Option<u8>) {
        let ask = self.key_sizes && key_size.is_none();
        let Some(l) = self.link(handle) else { return };
        if ask {
            l.encrypted = false;
            l.checking = true;
            self.command(Command::ReadEncryptionKeySize { handle });
        } else {
            self.key_checked(now, handle, key_size, status::INSUFFICIENT_SECURITY);
        }
    }

    /// The key's size is known, or cannot be (None)
    fn key_checked(&mut self, now: Time, handle: u16, key_size: Option<u8>, failure: u8) {
        let known = self.key_sizes;
        let Some(l) = self.link(handle) else { return };
        l.checking = false;
        if key_size.map_or(!known, |size| size >= MIN_KEY_SIZE) {
            l.encrypted = true;
            let aes_ccm = l.aes_ccm;
            self.out.push_back(Output::Encrypted { handle, key_size, aes_ccm });
            self.security_ended(handle, Ok(()));
        } else {
            self.security_ended(handle, Err(failure));
            // Nothing may go over it as if it were safe
            self.disconnect(now, handle, status::AUTHENTICATION_FAILURE);
        }
    }

    /// The controller answered a command with these parameters
    pub fn on_answered(&mut self, now: Time, command: &Command, params: &[u8]) {
        if let Command::ReadEncryptionKeySize { handle } = *command
            && self.link(handle).is_some_and(|l| l.checking)
        {
            // The handle again, then the size
            let size = params.get(2).copied();
            self.key_checked(now, handle, size, status::INSUFFICIENT_SECURITY);
        }
    }

    /// Authentication or encryption failed with this status
    fn security_refused(&mut self, now: Time, handle: u16, status: u8, encryption: bool) {
        let Some(l) = self.link(handle) else { return };
        if l.checking {
            // The device was faster; the answer about its key ends this
            return;
        }
        if l.encrypted {
            // The device was faster
            return self.security_ended(handle, Ok(()));
        }
        let ours = matches!(l.security, Security::Running { .. });
        // The key is fine: the device secures the link itself
        if ours && matches!(status, status::LMP_TRANSACTION_COLLISION | status::DIFFERENT_TRANSACTION_COLLISION) {
            l.security = Security::Device { deadline: now + DEVICE_SECURITY_TIMEOUT, encryption, status };
            let addr = l.addr;
            self.out.push_back(Output::Note(addr, Note::Collision { encryption, status }));
        } else if ours {
            self.security_ended(handle, Err(status));
        }
    }

    pub fn on_event(&mut self, now: Time, event: &Event) {
        match *event {
            Event::ConnectionComplete { status, handle, addr, link_type: LinkType::Acl } => {
                self.on_connection_complete(now, status, handle, addr);
            }
            // Voice links are hfp's
            Event::ConnectionRequest { addr, link_type: LinkType::Acl, .. } => {
                let known = self.links.iter().any(|l| l.addr == addr);
                self.command(if !known {
                    Command::AcceptConnectionRequest { addr, role: Role::Peripheral }
                } else {
                    Command::RejectConnectionRequest { addr, reason: status::REJECTED_LIMITED_RESOURCES }
                });
            }
            Event::DisconnectionComplete { status: status::SUCCESS, handle, reason } => {
                self.on_down(now, handle, reason);
            }
            Event::AuthenticationComplete { status: status::SUCCESS, handle } => {
                let Some(l) = self.link(handle) else { return };
                if l.encrypted {
                    self.security_ended(handle, Ok(()));
                } else if l.security != Security::None && !l.checking {
                    self.command(Command::SetConnectionEncryption { handle, on: true });
                }
            }
            Event::AuthenticationComplete { status, handle } => self.security_refused(now, handle, status, false),
            Event::EncryptionChange { status: status::SUCCESS, handle, on: true, aes_ccm, key_size } => {
                if let Some(l) = self.link(handle) {
                    l.aes_ccm = aes_ccm;
                }
                self.encryption_on(now, handle, key_size);
            }
            Event::EncryptionChange { status: status::SUCCESS, handle, .. } => {
                let Some(l) = self.link(handle) else { return };
                l.encrypted = false;
                l.checking = false;
                self.security_ended(handle, Err(status::AUTHENTICATION_FAILURE));
            }
            Event::EncryptionChange { status, handle, .. } => self.security_refused(now, handle, status, true),
            Event::RoleChange { status: status::SUCCESS, addr, role } => {
                match self.links.iter_mut().find(|l| l.addr == addr) {
                    Some(l) => {
                        l.role = role;
                        self.out.push_back(Output::RoleChanged { addr, role });
                    }
                    None => self.early_role = Some((addr, role)),
                }
            }
            Event::LinkKeyRequest { addr } => {
                self.key_requests.retain(|r| r.0 != addr);
                self.key_requests.push((addr, now + KEY_REPLY_TIMEOUT));
                self.out.push_back(Output::KeyNeeded { addr });
            }
            Event::LinkKeyNotification { addr, key, key_type } => {
                self.use_key(addr, Some(key));
                self.out.push_back(Output::KeyCreated { addr, key, key_type });
                self.pairing_ended(addr);
            }
            Event::SimplePairingComplete { addr, .. } => self.pairing_ended(addr),
            Event::UserPasskeyNotification { addr, passkey } => {
                self.out.push_back(Output::Passkey { addr, passkey: Passkey(passkey), legacy: false });
            }
            Event::IoCapabilityRequest { addr } => {
                self.command(if self.may_pair(addr) {
                    Command::IoCapabilityRequestReply {
                        addr,
                        io_capability: if self.is_displayed(addr) { IO_DISPLAY_ONLY } else { IO_NO_INPUT_NO_OUTPUT },
                        oob_present: 0,
                        auth_requirements: AUTH_GENERAL_BONDING,
                    }
                } else {
                    Command::IoCapabilityRequestNegativeReply { addr, reason: status::PAIRING_NOT_ALLOWED }
                });
            }
            Event::UserConfirmationRequest { addr } => self.command(if self.may_pair(addr) {
                Command::UserConfirmationRequestReply { addr }
            } else {
                Command::UserConfirmationRequestNegativeReply { addr }
            }),
            // Nobody to type or to carry them
            Event::UserPasskeyRequest { addr } => self.command(Command::UserPasskeyRequestNegativeReply { addr }),
            Event::RemoteOobDataRequest { addr } => self.command(Command::RemoteOobDataRequestNegativeReply { addr }),
            Event::PinCodeRequest { addr } if !self.may_pair(addr) => {
                self.command(Command::PinCodeRequestNegativeReply { addr });
            }
            Event::PinCodeRequest { addr } => {
                let pin = match self.display.filter(|d| d.0 == addr) {
                    Some((_, random)) => {
                        let passkey = Passkey::random(random);
                        self.out.push_back(Output::Passkey { addr, passkey, legacy: true });
                        passkey.digits().into_bytes()
                    }
                    None => LEGACY_PIN.to_vec(),
                };
                self.command(Command::PinCodeRequestReply { addr, pin });
            }
            _ => {}
        }
    }

    fn on_connection_complete(&mut self, now: Time, status: u8, handle: u16, addr: BdAddr) {
        let ours = self.page.as_ref().is_some_and(|p| p.addr == addr);
        if status != status::SUCCESS {
            if ours && self.page.as_ref().is_some_and(|p| p.state != PageState::Crossed) {
                self.page_ended(now, status);
            }
            return;
        }
        // Of two links with one handle or address, the controller has only
        // the new one
        while let Some(i) = self.links.iter().position(|l| l.handle == handle || l.addr == addr) {
            let old = self.links[i].handle;
            self.on_down(now, old, status::CONNECTION_TIMEOUT);
        }
        let page = if ours { self.page.take() } else { None };
        let incoming = page.as_ref().is_none_or(|p| p.state == PageState::Crossed);
        let usual = if incoming { Role::Peripheral } else { Role::Central };
        let role = self.early_role.take().filter(|r| r.0 == addr).map_or(usual, |r| r.1);
        self.links.push(Link {
            handle,
            addr,
            by_device: incoming,
            role,
            encrypted: false,
            aes_ccm: false,
            key: None,
            checking: false,
            security: Security::None,
            closing: None,
        });
        self.wanted.retain(|a| *a != addr);
        if page.as_ref().is_some_and(|p| p.state == PageState::Cancelled) {
            // Up before the cancel reached it: nobody wants it any more
            self.out.push_back(Output::PageFailed { addr, status: status::UNKNOWN_CONNECTION });
            self.disconnect(now, handle, status::REMOTE_USER_TERMINATED);
        } else {
            if page.is_some_and(|p| p.state == PageState::Crossed) {
                self.out.push_back(Output::Note(addr, Note::CrossedLink));
            }
            self.out.push_back(Output::Up { handle, addr, incoming, reused: false });
        }
        self.page_next(now);
    }

    fn on_down(&mut self, now: Time, handle: u16, reason: u8) {
        if let Some(i) = self.links.iter().position(|l| l.handle == handle) {
            let l = self.links.remove(i);
            self.key_requests.retain(|r| r.0 != l.addr);
            self.out.push_back(Output::Down { handle, addr: l.addr, reason });
            self.page_next(now);
        }
    }

    /// The controller refused a command with this status
    pub fn on_refused(&mut self, now: Time, command: &Command, status: u8) {
        match *command {
            Command::CreateConnection { addr, .. } => {
                if self.page.as_ref().is_some_and(|p| p.addr == addr) {
                    self.page_ended(now, status);
                }
            }
            Command::AuthenticationRequested { handle } => self.security_refused(now, handle, status, false),
            Command::SetConnectionEncryption { handle, .. } => self.security_refused(now, handle, status, true),
            Command::ReadEncryptionKeySize { handle } if self.link(handle).is_some_and(|l| l.checking) => {
                self.key_checked(now, handle, None, status);
            }
            // There is no such link any more
            Command::Disconnect { handle, .. } if status == status::UNKNOWN_CONNECTION => {
                self.on_down(now, handle, status::LOCAL_HOST_TERMINATED);
            }
            _ => {}
        }
    }

    pub fn next_timeout(&self) -> Option<Time> {
        let links = self.links.iter().flat_map(|l| {
            let security = match l.security {
                Security::None => None,
                Security::Running { deadline } | Security::Device { deadline, .. } => Some(deadline),
            };
            [security, l.closing]
        });
        let keys = self.key_requests.iter().map(|r| r.1);
        links.flatten().chain(self.page.as_ref().map(|p| p.deadline)).chain(keys).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        while let Some(&(addr, _)) = self.key_requests.iter().find(|r| r.1 <= now) {
            self.link_key_reply(addr, None);
        }
        if let Some(p) = self.page.as_ref().filter(|p| p.deadline <= now) {
            match p.state {
                PageState::Paging => {
                    let addr = p.addr;
                    self.cancel_connect(now, addr);
                }
                PageState::Cancelled => self.page_failed(now, status::PAGE_TIMEOUT),
                PageState::Crossed => self.page_failed(now, status::CONNECTION_ALREADY_EXISTS),
            }
        }
        let ended = |l: &Link| match l.security {
            Security::Running { deadline } if deadline <= now => Some((l.handle, status::CONNECTION_TIMEOUT)),
            Security::Device { deadline, status, .. } if deadline <= now => Some((l.handle, status)),
            _ => None,
        };
        while let Some((handle, status)) = self.links.iter().find_map(ended) {
            self.security_ended(handle, Err(status));
        }
        while let Some(handle) = self.links.iter().find(|l| l.closing.is_some_and(|t| t <= now)).map(|l| l.handle) {
            self.on_down(now, handle, status::CONNECTION_TIMEOUT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: BdAddr = BdAddr([0, 0, 0, 0, 0, 0xA]);
    const B: BdAddr = BdAddr([0, 0, 0, 0, 0, 0xB]);
    const T0: Time = Time::ZERO;
    const S: Duration = Duration::from_secs(1);

    fn links() -> Links {
        Links::new(20 * S, false)
    }

    /// All but the notes
    fn out(l: &mut Links) -> Vec<Output> {
        std::iter::from_fn(|| l.next_output()).filter(|o| !matches!(o, Output::Note(..))).collect()
    }

    fn notes(l: &mut Links) -> Vec<Note> {
        let note = |o| if let Output::Note(A, note) = o { Some(note) } else { None };
        std::iter::from_fn(|| l.next_output()).filter_map(note).collect()
    }

    fn page(addr: BdAddr) -> Output {
        Output::Command(Command::CreateConnection { addr, packet_types: 0xCC18, allow_role_switch: true })
    }

    fn complete(status: u8, handle: u16, addr: BdAddr) -> Event {
        Event::ConnectionComplete { status, handle, addr, link_type: LinkType::Acl }
    }

    fn up(handle: u16, addr: BdAddr, incoming: bool, reused: bool) -> Output {
        Output::Up { handle, addr, incoming, reused }
    }

    fn connected() -> Links {
        let mut l = links();
        l.connect(T0, A);
        l.on_event(T0, &complete(0, 1, A));
        assert_eq!(out(&mut l), [page(A), up(1, A, false, false)]);
        l
    }

    #[test]
    fn one_page_at_a_time_and_a_link_is_reused() {
        let mut l = links();
        l.connect(T0, A);
        l.connect(T0, B);
        l.connect(T0, A);
        assert_eq!(out(&mut l), [page(A)]);
        l.on_event(T0, &complete(status::PAGE_TIMEOUT, 0, A));
        assert_eq!(out(&mut l), [Output::PageFailed { addr: A, status: 4 }, page(B)]);
        l.on_event(T0, &complete(0, 1, B));
        assert_eq!(out(&mut l), [up(1, B, false, false)]);
        assert_eq!(l.role(1), Some(Role::Central));
        l.connect(T0, B);
        assert_eq!(out(&mut l), [up(1, B, false, true)]);
        assert_eq!(l.next_timeout(), None);
    }

    #[test]
    fn a_link_going_down_is_waited_for() {
        let mut l = connected();
        l.disconnect(T0, 1, 0x13);
        l.disconnect(T0, 1, 0x13);
        l.connect(T0, A);
        assert_eq!(out(&mut l), [Output::Command(Command::Disconnect { handle: 1, reason: 0x13 })]);
        assert!(!l.is_up(1));
        l.on_event(T0, &Event::DisconnectionComplete { status: 0, handle: 1, reason: 0x16 });
        assert_eq!(out(&mut l), [Output::Down { handle: 1, addr: A, reason: 0x16 }, page(A)]);
        // An end that never comes
        l.on_event(T0, &complete(0, 1, A));
        l.disconnect(T0, 1, 0x13);
        out(&mut l);
        l.on_timeout(CLOSE_TIMEOUT);
        assert_eq!(out(&mut l), [Output::Down { handle: 1, addr: A, reason: status::CONNECTION_TIMEOUT }]);
    }

    #[test]
    fn a_page_the_controller_forgot_is_cancelled() {
        let mut l = links();
        l.connect(T0, A);
        out(&mut l);
        let t = l.next_timeout().unwrap();
        assert_eq!(t, 23 * S);
        l.on_timeout(t);
        assert_eq!(out(&mut l), [Output::Command(Command::CreateConnectionCancel { addr: A })]);
        l.on_timeout(l.next_timeout().unwrap());
        assert_eq!(out(&mut l), [Output::PageFailed { addr: A, status: status::PAGE_TIMEOUT }]);
    }

    #[test]
    fn a_cancelled_connect_leaves_no_link() {
        let mut l = links();
        l.connect(T0, A);
        l.connect(T0, B);
        l.cancel_connect(T0, B);
        l.cancel_connect(T0, A);
        out(&mut l);
        // It came up all the same
        l.on_event(T0, &complete(0, 1, A));
        assert_eq!(
            out(&mut l),
            [
                Output::PageFailed { addr: A, status: status::UNKNOWN_CONNECTION },
                Output::Command(Command::Disconnect { handle: 1, reason: 0x13 })
            ]
        );
    }

    #[test]
    fn a_crossed_page_takes_the_devices_link() {
        for by_status in [true, false] {
            let mut l = links();
            l.connect(T0, A);
            out(&mut l);
            if by_status {
                let c = Command::CreateConnection { addr: A, packet_types: 0, allow_role_switch: true };
                l.on_refused(T0, &c, status::CONNECTION_ALREADY_EXISTS);
            } else {
                l.on_event(T0, &complete(status::CONNECTION_ALREADY_EXISTS, 0, A));
            }
            assert_eq!(out(&mut l), []);
            l.on_event(T0, &Event::ConnectionRequest { addr: A, class: 0, link_type: LinkType::Acl });
            l.on_event(T0, &complete(0, 5, A));
            assert_eq!(
                out(&mut l),
                [
                    Output::Command(Command::AcceptConnectionRequest { addr: A, role: Role::Peripheral }),
                    up(5, A, true, false)
                ]
            );
            assert_eq!(l.role(5), Some(Role::Peripheral));
            l.request_central(5);
            assert_eq!(out(&mut l), [Output::Command(Command::SwitchRole { addr: A, role: Role::Central })]);
            l.on_event(T0, &Event::RoleChange { status: 0, addr: A, role: Role::Central });
            assert_eq!(l.role(5), Some(Role::Central));
            assert_eq!(out(&mut l), [Output::RoleChanged { addr: A, role: Role::Central }]);
        }
        let mut l = links();
        l.connect(T0, A);
        l.on_event(T0, &complete(status::CONNECTION_ALREADY_EXISTS, 0, A));
        out(&mut l);
        l.on_timeout(CROSSED_TIMEOUT);
        assert_eq!(out(&mut l), [Output::PageFailed { addr: A, status: status::CONNECTION_ALREADY_EXISTS }]);
    }

    #[test]
    fn pairing_just_works() {
        let mut l = connected();
        l.secure(T0, 1);
        l.secure(T0, 1);
        assert_eq!(out(&mut l), [Output::Command(Command::AuthenticationRequested { handle: 1 })]);
        l.on_event(T0, &Event::LinkKeyRequest { addr: A });
        assert_eq!(out(&mut l), [Output::KeyNeeded { addr: A }]);
        l.link_key_reply(A, None);
        l.link_key_reply(A, Some([1; 16])); // too late
        l.on_event(T0, &Event::IoCapabilityRequest { addr: A });
        l.on_event(T0, &Event::UserConfirmationRequest { addr: A });
        l.on_event(T0, &Event::LinkKeyNotification { addr: A, key: [7; 16], key_type: 4 });
        l.on_event(T0, &Event::AuthenticationComplete { status: 0, handle: 1 });
        assert_eq!(
            out(&mut l),
            [
                Output::Command(Command::LinkKeyRequestNegativeReply { addr: A }),
                Output::Command(Command::IoCapabilityRequestReply {
                    addr: A,
                    io_capability: 3,
                    oob_present: 0,
                    auth_requirements: 4
                }),
                Output::Command(Command::UserConfirmationRequestReply { addr: A }),
                Output::KeyCreated { addr: A, key: [7; 16], key_type: 4 },
                Output::Command(Command::SetConnectionEncryption { handle: 1, on: true }),
            ]
        );
        l.on_event(T0, &encrypted());
        let on = Output::Encrypted { handle: 1, aes_ccm: false, key_size: None };
        assert_eq!(out(&mut l), [on, Output::Security { handle: 1, result: Ok(()) }]);
        assert!(l.is_encrypted(1));
        l.secure(T0, 1);
        assert_eq!(out(&mut l), [Output::Security { handle: 1, result: Ok(()) }]);
        assert_eq!(l.next_timeout(), None);
    }

    #[test]
    fn an_unasked_key_request_is_answered_in_time() {
        let mut l = connected();
        l.on_event(T0, &Event::LinkKeyRequest { addr: A });
        out(&mut l);
        l.on_timeout(l.next_timeout().unwrap());
        assert_eq!(out(&mut l), [Output::Command(Command::LinkKeyRequestNegativeReply { addr: A })]);
    }

    #[test]
    fn a_device_nobody_asked_may_not_pair() {
        let mut l = connected();
        for e in [
            Event::IoCapabilityRequest { addr: A },
            Event::UserConfirmationRequest { addr: A },
            Event::PinCodeRequest { addr: A },
        ] {
            l.on_event(T0, &e);
        }
        assert_eq!(
            out(&mut l),
            [
                Output::Command(Command::IoCapabilityRequestNegativeReply { addr: A, reason: 0x18 }),
                Output::Command(Command::UserConfirmationRequestNegativeReply { addr: A }),
                Output::Command(Command::PinCodeRequestNegativeReply { addr: A }),
            ]
        );
        l.secure(T0, 1);
        out(&mut l);
        l.on_event(T0, &Event::PinCodeRequest { addr: A });
        let pin = Command::PinCodeRequestReply { addr: A, pin: b"0000".to_vec() };
        assert_eq!(out(&mut l), [Output::Command(pin)]);
    }

    #[test]
    fn a_number_is_shown_for_one_device_only() {
        let io = |l: &mut Links| {
            l.on_event(T0, &Event::IoCapabilityRequest { addr: A });
            let Some(Output::Command(Command::IoCapabilityRequestReply { io_capability, .. })) = out(l).pop() else {
                panic!()
            };
            io_capability
        };
        let mut l = connected();
        l.secure(T0, 1);
        l.set_display(Some((BdAddr([9; 6]), |b| b.fill(7))));
        assert_eq!(io(&mut l), 3);
        l.set_display(Some((A, |b| b.fill(7))));
        assert_eq!(io(&mut l), 0);
        l.on_event(T0, &Event::UserPasskeyNotification { addr: A, passkey: 42 });
        let shown = |passkey, legacy| Output::Passkey { addr: A, passkey: Passkey(passkey), legacy };
        assert_eq!(out(&mut l), [shown(42, false)]);
        l.on_event(T0, &Event::LinkKeyNotification { addr: A, key: [7; 16], key_type: 5 });
        assert!(out(&mut l).contains(&Output::DisplayEnded { addr: A }));
        assert_eq!(io(&mut l), 3);
        // An old keyboard: the number is its PIN
        l.set_display(Some((A, |b| b.fill(7))));
        l.on_event(T0, &Event::PinCodeRequest { addr: A });
        let told = out(&mut l);
        let pins = told.iter().filter_map(|o| match o {
            Output::Command(Command::PinCodeRequestReply { pin, .. }) => Some(pin.clone()),
            Output::Passkey { passkey, legacy: true, .. } => Some(passkey.digits().into_bytes()),
            _ => None,
        });
        let pins: Vec<_> = pins.collect();
        assert!(pins.len() == 2 && pins[0] == pins[1] && pins[0].len() == 6, "{}", pins.len());
    }

    #[test]
    fn a_refused_key_fails_and_a_collision_waits_for_the_device() {
        let mut l = connected();
        l.secure(T0, 1);
        out(&mut l);
        l.on_event(T0, &Event::AuthenticationComplete { status: status::AUTHENTICATION_FAILURE, handle: 1 });
        assert_eq!(out(&mut l), [Output::Security { handle: 1, result: Err(5) }]);
        for collision in [
            Event::AuthenticationComplete { status: 0x2A, handle: 1 },
            Event::EncryptionChange { status: 0x23, handle: 1, on: false, aes_ccm: false, key_size: None },
        ] {
            l.secure(T0, 1);
            l.on_event(T0, &collision);
            assert_eq!(out(&mut l), [Output::Command(Command::AuthenticationRequested { handle: 1 })]);
            let t = l.next_timeout().unwrap();
            assert_eq!(t, DEVICE_SECURITY_TIMEOUT);
            l.on_timeout(t);
            assert!(matches!(out(&mut l)[..], [Output::Security { result: Err(0x2A | 0x23), .. }]));
        }
        l.secure(T0, 1);
        l.on_event(T0, &Event::AuthenticationComplete { status: 0x2A, handle: 1 });
        l.on_event(T0, &encrypted());
        assert_eq!(out(&mut l).last(), Some(&Output::Security { handle: 1, result: Ok(()) }));
    }

    #[test]
    fn what_a_collision_and_a_crossed_page_came_to_is_told() {
        let mut l = links();
        l.connect(T0, A);
        l.on_event(T0, &complete(status::CONNECTION_ALREADY_EXISTS, 0, A));
        l.on_event(T0, &complete(0, 1, A));
        assert_eq!(notes(&mut l), [Note::CrossedPage, Note::CrossedLink]);
        for device_goes_on in [true, false] {
            l.secure(T0, 1);
            l.on_event(
                T0,
                &Event::EncryptionChange { status: 0x2A, handle: 1, on: false, aes_ccm: false, key_size: None },
            );
            assert_eq!(notes(&mut l), [Note::Collision { encryption: true, status: 0x2A }]);
            if device_goes_on {
                l.on_event(T0, &encrypted());
                assert_eq!(notes(&mut l), [Note::DeviceSecured]);
                l.on_event(
                    T0,
                    &Event::EncryptionChange { status: 0, handle: 1, on: false, aes_ccm: false, key_size: None },
                );
            } else {
                l.on_timeout(DEVICE_SECURITY_TIMEOUT);
                assert_eq!(notes(&mut l), [Note::DeviceDidNotSecure { encryption: true }]);
            }
        }
    }

    /// Encryption came on; what the controller tells of its key
    fn encrypted() -> Event {
        Event::EncryptionChange { status: 0, handle: 1, on: true, aes_ccm: false, key_size: None }
    }

    #[test]
    fn a_short_encryption_key_ends_the_link() {
        let ask = Command::ReadEncryptionKeySize { handle: 1 };
        // (what the controller answers, good enough)
        let answers = [(Ok(16), true), (Ok(7), true), (Ok(6), false), (Err(0x1F), false)];
        for (answer, good) in answers {
            for asked in [true, false] {
                let mut l = connected();
                l.set_key_sizes(true);
                if asked {
                    l.secure(T0, 1);
                    out(&mut l);
                }
                l.on_event(T0, &encrypted());
                assert_eq!(out(&mut l), [Output::Command(ask.clone())]);
                // Not trusted before the answer, and nothing else is begun
                l.secure(T0, 1);
                l.on_event(T0, &Event::AuthenticationComplete { status: 0, handle: 1 });
                assert!(!l.is_encrypted(1) && out(&mut l).is_empty());
                match answer {
                    Ok(size) => l.on_answered(T0, &ask, &[1, 0, size]),
                    Err(status) => l.on_refused(T0, &ask, status),
                }
                assert_eq!(l.is_encrypted(1), good);
                let status = answer.err().unwrap_or(status::INSUFFICIENT_SECURITY);
                let expected = if good {
                    [
                        Output::Encrypted { handle: 1, aes_ccm: false, key_size: answer.ok() },
                        Output::Security { handle: 1, result: Ok(()) },
                    ]
                } else {
                    [
                        Output::Security { handle: 1, result: Err(status) },
                        Output::Command(Command::Disconnect { handle: 1, reason: 5 }),
                    ]
                };
                assert_eq!(out(&mut l), expected);
            }
        }
        // Version 2 of the event tells it at once
        let mut l = connected();
        l.set_key_sizes(true);
        l.on_event(T0, &Event::EncryptionChange { status: 0, handle: 1, on: true, aes_ccm: false, key_size: Some(1) });
        assert!(!l.is_encrypted(1) && !l.is_up(1));
    }

    #[test]
    fn security_never_waits_for_ever() {
        let mut l = connected();
        l.secure(T0, 1);
        out(&mut l);
        l.on_timeout(l.next_timeout().unwrap());
        assert_eq!(out(&mut l), [Output::Security { handle: 1, result: Err(status::CONNECTION_TIMEOUT) }]);
        l.secure(T0, 9);
        assert_eq!(out(&mut l), [Output::Security { handle: 9, result: Err(status::UNKNOWN_CONNECTION) }]);
        l.secure(T0, 1);
        out(&mut l);
        l.on_refused(T0, &Command::AuthenticationRequested { handle: 1 }, status::COMMAND_DISALLOWED);
        assert_eq!(out(&mut l), [Output::Security { handle: 1, result: Err(0x0C) }]);
    }

    #[test]
    fn a_role_taken_while_the_link_is_made_counts() {
        let mut l = links();
        l.connect(T0, A);
        l.on_event(T0, &Event::RoleChange { status: 0, addr: A, role: Role::Peripheral });
        l.on_event(T0, &complete(0, 1, A));
        assert_eq!(l.role(1), Some(Role::Peripheral));
        // Only for that device and that link
        l.on_event(T0, &Event::RoleChange { status: 0, addr: A, role: Role::Central });
        l.on_event(T0, &complete(0, 2, B));
        assert_eq!((l.role(1), l.role(2)), (Some(Role::Central), Some(Role::Peripheral)));
    }

    #[test]
    fn a_second_link_is_refused() {
        let mut l = connected();
        l.on_event(T0, &Event::ConnectionRequest { addr: A, class: 0, link_type: LinkType::Acl });
        let reject = Command::RejectConnectionRequest { addr: A, reason: status::REJECTED_LIMITED_RESOURCES };
        assert_eq!(out(&mut l), [Output::Command(reject)]);
    }
}
