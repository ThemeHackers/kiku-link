//! LE: advertising, scanning and connections (Core Vol 4 Part E, 7.8).

use std::collections::BTreeMap;

use crate::hci::{command as cmd, error::REMOTE_USER_TERMINATED, le_event};
use crate::host::Then;
use crate::wire::{Reader, reversed};
use crate::{Address, Event, Extended, Failure, Host, LeChannelLimits, Link, Reply, Ticket, crypto};

#[derive(Default)]
pub(crate) struct Le {
    /// The address this host advertises with
    own: Option<Address>,
    /// In slots of 0.625 ms. None: [`ADVERTISING_INTERVAL`]
    advertising_interval: Option<u16>,
    pub(crate) connecting: Option<Ticket>,
    /// A pairing makes link keys, too, with h7 if both sides can
    pub(crate) link_keys: Option<bool>,
    /// What becomes of the next request for a key
    refusal: Option<KeyRefusal>,
    /// Who may open channels to which PSM
    pub(crate) psms: BTreeMap<u16, LeChannelLimits>,
    /// The controller recognizes paired devices by their private addresses
    pub(crate) resolving: bool,
    /// Advertises with the commands of Bluetooth 5
    pub(crate) extended: bool,
    /// The data of an extended advertisement whose rest is still to come
    partial: Vec<u8>,
}

/// How often the devices of an LE link meet
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeParameters {
    /// In 1.25 ms
    pub interval: u16,
    /// Events the peripheral may skip
    pub latency: u16,
    /// Until the link is given up, in 10 ms
    pub timeout: u16,
}

/// How a peripheral keeps a link from being encrypted
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRefusal {
    /// It says that it has no key
    NoKey,
    /// It ends the link
    EndsLink,
}

/// The address a device advertises with
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnAddress {
    Public,
    /// The random address of [`crate::Identity`]
    Identity,
    /// A new private address, made with the identity key
    Private,
    /// This random one, for a caller that has to know it before
    Chosen(Address),
}

#[derive(Debug, Clone)]
pub struct Advertising {
    pub own: OwnAddress,
    /// At most 31 bytes, as is the scan response
    pub data: Vec<u8>,
    pub scan_response: Vec<u8>,
}

/// 30 ms in slots of 0.625 ms
const ADVERTISING_INTERVAL: [u8; 2] = [0x30, 0];
/// Connection interval 7.5 ms, no latency, timeout 3 s: what Windows asks for
const CONNECTION: [u8; 12] = [6, 0, 6, 0, 0, 0, 0x2C, 0x01, 0, 0, 0, 0];
/// Scan interval 60 ms, window 30 ms
const SCAN: [u8; 4] = [0x60, 0, 0x30, 0];

impl Host {
    /// How often it advertises from the next start on, in slots of 0.625 ms
    /// from 0x20 to 0x4000. By default, every 30 ms
    pub fn set_advertising_interval(&mut self, slots: u16) {
        self.le.advertising_interval = Some(slots);
    }

    fn advertising_interval(&self) -> [u8; 2] {
        self.le.advertising_interval.map_or(ADVERTISING_INTERVAL, u16::to_le_bytes)
    }

    /// Advertises until a device connects. Returns the address others see.
    pub fn start_advertising(&mut self, advertising: &Advertising) -> Address {
        let own = match advertising.own {
            OwnAddress::Public => self.address,
            OwnAddress::Identity => self.config.identity.address.unwrap_or(self.address),
            OwnAddress::Private => crypto::private_address(&self.config.identity.key),
            OwnAddress::Chosen(address) => address,
        };
        if own.random {
            self.command(cmd::LE_SET_RANDOM_ADDRESS, &own.to_wire(), Then::Nothing);
        }
        self.le.own = Some(own);
        if self.le.extended {
            self.start_extended_advertising(own, advertising);
            return own;
        }
        let [low, high] = self.advertising_interval();
        // Connectable and scannable, on all three channels, for everybody
        let mut parameters = vec![low, high, low, high, 0, own.random.into(), 0];
        parameters.extend([0; 6]);
        parameters.extend([7, 0]);
        self.command(cmd::LE_SET_ADVERTISING_PARAMETERS, &parameters, Then::Nothing);
        for (opcode, data) in [
            (cmd::LE_SET_ADVERTISING_DATA, &advertising.data),
            (cmd::LE_SET_SCAN_RESPONSE_DATA, &advertising.scan_response),
        ] {
            let mut padded = [&[data.len() as u8], data.as_slice()].concat();
            padded.resize(32, 0);
            self.command(opcode, &padded, Then::Nothing);
        }
        self.command(cmd::LE_SET_ADVERTISING_ENABLE, &[1], Then::Nothing);
        own
    }

    /// The same packets on air, by the commands of Bluetooth 5. Only with the
    /// public address.
    fn start_extended_advertising(&mut self, own: Address, advertising: &Advertising) {
        debug_assert!(!own.random, "a set has a random address of its own");
        const LEGACY_CONNECTABLE: u8 = 0x13;
        let [low, high] = self.advertising_interval();
        // Set 0, on all three channels, for everybody, no preferred power
        let mut parameters = vec![0, LEGACY_CONNECTABLE, 0, low, high, 0, low, high, 0, 7, 0];
        parameters.extend([0; 7]);
        parameters.extend([0, 0x7F, 1, 0, 1, 0, 0]);
        self.command(cmd::LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &parameters, Then::Nothing);
        for (opcode, data) in [
            (cmd::LE_SET_EXTENDED_ADVERTISING_DATA, &advertising.data),
            (cmd::LE_SET_EXTENDED_SCAN_RESPONSE_DATA, &advertising.scan_response),
        ] {
            // Complete, and not to be cut
            self.command(opcode, &[&[0, 3, 1, data.len() as u8], data.as_slice()].concat(), Then::Nothing);
        }
        // Without an end
        self.command(cmd::LE_SET_EXTENDED_ADVERTISING_ENABLE, &[1, 1, 0, 0, 0, 0], Then::Nothing);
    }

    /// The next central that encrypts a link does not succeed
    pub fn refuse_next_key(&mut self, how: KeyRefusal) {
        self.le.refusal = Some(how);
    }

    /// Nothing happens if it does not advertise
    pub fn stop_advertising(&mut self) {
        if self.le.extended {
            // All sets
            self.command(cmd::LE_SET_EXTENDED_ADVERTISING_ENABLE, &[0, 0], Then::Nothing);
        } else {
            self.command(cmd::LE_SET_ADVERTISING_ENABLE, &[0], Then::Nothing);
        }
    }

    /// Advertises once more as what [`Host::start_advertising`] set up, but
    /// with this random address. Fails while it still advertises.
    pub fn advertise_once(&mut self, address: Address) -> Ticket {
        let ticket = self.tickets.new_ticket();
        self.le.own = Some(address);
        self.command(cmd::LE_SET_RANDOM_ADDRESS, &address.to_wire(), Then::Nothing);
        self.command(cmd::LE_SET_ADVERTISING_ENABLE, &[1], Then::Nothing);
        self.command(cmd::LE_SET_ADVERTISING_ENABLE, &[0], Then::Finish(ticket));
        ticket
    }

    /// Whether the controller itself recognizes paired devices by their
    /// private addresses, and tells their identities instead
    pub fn set_resolving(&mut self, on: bool) -> Ticket {
        let ticket = self.tickets.new_ticket();
        self.le.resolving = on;
        self.command(cmd::LE_SET_ADDRESS_RESOLUTION_ENABLE, &[on.into()], Then::Finish(ticket));
        self.update_resolving_list();
        ticket
    }

    /// Gives the controller the keys of all paired devices, if it is to
    /// recognize them
    pub(crate) fn update_resolving_list(&mut self) {
        if !self.le.resolving {
            return;
        }
        self.command(cmd::LE_CLEAR_RESOLVING_LIST, &[], Then::Nothing);
        let own = self.config.identity.key;
        let entries: Vec<_> = self.keys.identities().collect();
        for (device, key) in entries {
            let entry = [&device.with_type()[..], &reversed(key), &reversed(own)].concat();
            self.command(cmd::LE_ADD_TO_RESOLVING_LIST, &entry, Then::Nothing);
        }
    }

    /// Looks for devices, which come as events. `legacy`: with the commands
    /// of Bluetooth 4 even if the controller has those of Bluetooth 5.
    pub fn set_scanning(&mut self, on: bool, legacy: bool) -> Ticket {
        let ticket = self.tickets.new_ticket();
        // Active, with the public address, for everybody
        if !legacy && self.supports(cmd::LE_SET_EXTENDED_SCAN_PARAMETERS) {
            if on {
                let parameters = [&[0, 0, 1, 1][..], &SCAN].concat();
                self.command(cmd::LE_SET_EXTENDED_SCAN_PARAMETERS, &parameters, Then::Nothing);
            }
            self.command(cmd::LE_SET_EXTENDED_SCAN_ENABLE, &[on.into(), 0, 0, 0, 0, 0], Then::Finish(ticket));
        } else {
            if on {
                let parameters = [&[1][..], &SCAN, &[0, 0]].concat();
                self.command(cmd::LE_SET_SCAN_PARAMETERS, &parameters, Then::Nothing);
            }
            self.command(cmd::LE_SET_SCAN_ENABLE, &[on.into(), 0], Then::Finish(ticket));
        }
        ticket
    }

    /// Connects as the central; the result is the link's handle.
    /// `accept_list`: through the controller's list, as a PC waits for a
    /// paired device.
    pub fn connect_le(&mut self, address: Address, accept_list: bool) -> Ticket {
        let ticket = self.tickets.new_ticket();
        if self.le.connecting.is_some() {
            self.fail(ticket, Failure::Other("another connection is being made".into()));
            return ticket;
        }
        self.le.connecting = Some(ticket);
        let then = Then::UnlessRefused(ticket);
        if accept_list {
            self.command(cmd::LE_CLEAR_ACCEPT_LIST, &[], Then::Nothing);
            self.command(cmd::LE_ADD_TO_ACCEPT_LIST, &address.with_type(), Then::Nothing);
            let parameters = [&SCAN[..], &[1], &[0; 7], &[0], &CONNECTION].concat();
            self.command(cmd::LE_CREATE_CONNECTION, &parameters, then);
        } else if self.supports(cmd::LE_SET_EXTENDED_SCAN_PARAMETERS) {
            // On the 1M PHY
            let parameters = [&[0, 0][..], &address.with_type(), &[1], &SCAN, &CONNECTION].concat();
            self.command(cmd::LE_EXTENDED_CREATE_CONNECTION, &parameters, then);
        } else {
            let parameters = [&SCAN[..], &[0], &address.with_type(), &[0], &CONNECTION].concat();
            self.command(cmd::LE_CREATE_CONNECTION, &parameters, then);
        }
        ticket
    }

    /// Gives up the connection in the making
    pub fn cancel_connect_le(&mut self) {
        if let Some(ticket) = self.le.connecting.take() {
            self.fail(ticket, Failure::TimedOut);
            let cancelled = self.tickets.new_ticket();
            // It may just have been made: then nothing is left to cancel
            self.command(cmd::LE_CREATE_CONNECTION_CANCEL, &[], Then::Finish(cancelled));
            self.tickets.forget(cancelled);
        }
    }

    pub(crate) fn start_le_encryption(&mut self, handle: u16, key: [u8; 16], then: Then) {
        // Random number and diversifier are 0 for a key of Secure Connections
        let parameters = [&handle.to_le_bytes()[..], &[0; 10], &reversed(key)].concat();
        self.command(cmd::LE_ENABLE_ENCRYPTION, &parameters, then);
    }

    pub(crate) fn on_le_event(&mut self, mut r: Reader<'_>) -> Option<()> {
        match r.u8()? {
            code @ (le_event::CONNECTION_COMPLETE | le_event::ENHANCED_CONNECTION_COMPLETE) => {
                let (status, handle, role) = (r.u8()?, r.handle()?, r.u8()?);
                let kind = r.u8()?;
                let mut address = Address::from_wire(r.array()?, kind & 1 != 0);
                let mut own_private = Address::NONE;
                if code == le_event::ENHANCED_CONNECTION_COMPLETE {
                    own_private = Address::from_wire(r.array()?, true);
                    // Set if the controller itself told who a private address is
                    let private = Address::from_wire(r.array()?, true);
                    if private.bytes != [0; 6] {
                        address = private;
                    }
                }
                self.on_le_connection(status, handle, role == 0, address, own_private, parameters(&mut r));
            }
            le_event::CONNECTION_UPDATE_COMPLETE => {
                let (status, handle) = (r.u8()?, r.handle()?);
                if let Some(state) = self.links.get_mut(&handle).filter(|_| status == 0) {
                    state.le_parameters = parameters(&mut r);
                }
            }
            le_event::ADVERTISING_REPORT => {
                for _ in 0..r.u8()? {
                    let (kind, random) = (r.u8()?, r.u8()? & 1 != 0);
                    let address = Address::from_wire(r.array()?, random);
                    let length = r.u8()?;
                    let (data, rssi) = (r.bytes(length.into())?.to_vec(), r.u8()? as i8);
                    // Connectable: undirected or directed
                    self.tell(Event::Advertisement { address, connectable: kind <= 1, rssi, data, extended: None });
                }
            }
            le_event::EXTENDED_ADVERTISING_REPORT => {
                for _ in 0..r.u8()? {
                    let (kind, random) = (r.u16()?, r.u8()? & 1 != 0);
                    let address = Address::from_wire(r.array()?, random);
                    let (_phys, sid, _power) = (r.u16()?, r.u8()?, r.u8()?);
                    let rssi = r.u8()? as i8;
                    let (_interval, _direct_to) = (r.u16()?, r.bytes(7)?);
                    let length = r.u8()?;
                    self.le.partial.extend_from_slice(r.bytes(length.into())?);
                    const MORE: u16 = 1;
                    if kind >> 5 & 3 == MORE {
                        continue;
                    }
                    let data = std::mem::take(&mut self.le.partial);
                    let legacy = kind & 1 << 4 != 0;
                    let extended = (!legacy).then_some(Extended { sid, scannable: kind & 2 != 0 });
                    self.tell(Event::Advertisement { address, connectable: kind & 1 != 0, rssi, data, extended });
                }
            }
            le_event::LONG_TERM_KEY_REQUEST => {
                let (handle, number) = (r.handle()?, r.bytes(10)?);
                let refusal = self.le.refusal.take();
                if refusal == Some(KeyRefusal::EndsLink) {
                    let ticket = self.disconnect(handle, REMOTE_USER_TERMINATED);
                    self.forget(ticket);
                    return Some(());
                }
                // Only Secure Connections, whose keys have no number
                let key = self.long_term_key(handle).filter(|_| refusal.is_none() && number.iter().all(|&b| b == 0));
                let handle = handle.to_le_bytes();
                match key {
                    Some(key) => {
                        let parameters = [&handle[..], &reversed(key)].concat();
                        self.command(cmd::LE_LONG_TERM_KEY_REPLY, &parameters, Then::Nothing);
                    }
                    None => self.command(cmd::LE_LONG_TERM_KEY_NEGATIVE_REPLY, &handle, Then::Nothing),
                }
            }
            code @ (le_event::PERIODIC_ADVERTISING_SYNC_ESTABLISHED
            | le_event::PERIODIC_ADVERTISING_REPORT
            | le_event::PERIODIC_ADVERTISING_SYNC_LOST
            | le_event::BIGINFO_ADVERTISING_REPORT
            | le_event::BIG_SYNC_ESTABLISHED
            | le_event::BIG_SYNC_LOST) => return self.on_broadcast_event(code, r),
            le_event::CIS_REQUEST => return self.on_stream_asked(r),
            le_event::CIS_ESTABLISHED => return self.on_stream_up(r),
            le_event::CONNECTION_PARAMETER_REQUEST => {
                let wanted = r.bytes(10)?;
                self.command(cmd::LE_CONNECTION_PARAMETER_REPLY, &[wanted, &[0; 4]].concat(), Then::Nothing);
            }
            _ => {}
        }
        Some(())
    }

    fn on_le_connection(
        &mut self,
        status: u8,
        handle: u16,
        central: bool,
        address: Address,
        own_private: Address,
        parameters: Option<LeParameters>,
    ) {
        let ticket = if central || status != 0 { self.le.connecting.take() } else { None };
        if status == 0 {
            let own = match self.le.own {
                _ if own_private.bytes != [0; 6] => own_private,
                Some(own) if !central => own,
                _ => self.address,
            };
            self.add_link(Link { handle, address, le: true, outgoing: central, encrypted: false }, own);
            if let Some(state) = self.links.get_mut(&handle) {
                state.le_parameters = parameters;
            }
        }
        if let Some(ticket) = ticket {
            let result = if status == 0 { Ok(Reply::Link(handle)) } else { Err(Failure::Status(status)) };
            self.tickets.finish(ticket, result);
        }
    }
}

fn parameters(r: &mut Reader<'_>) -> Option<LeParameters> {
    Some(LeParameters { interval: r.u16()?, latency: r.u16()?, timeout: r.u16()? })
}
