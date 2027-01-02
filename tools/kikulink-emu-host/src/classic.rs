//! BR/EDR: being found, inquiry, connections, names, and Secure Simple
//! Pairing (Core Vol 4 Part E, 7.1).

use std::collections::BTreeMap;

use crate::classic_smp::LeKeys;
use crate::hci::{command as cmd, error, event as ev};
use crate::host::Then;
use crate::keys::PeerKeys;
use crate::wire::Reader;
use crate::{Address, Event, Failure, Host, Link, Reply, Ticket, data};

#[derive(Default)]
pub(crate) struct Classic {
    pub(crate) connecting: BTreeMap<Address, Ticket>,
    pub(crate) names: BTreeMap<Address, Ticket>,
    connectable: bool,
    pub(crate) le_keys: LeKeys,
}

/// General inquiry (Assigned Numbers, 2.2)
const GENERAL_INQUIRY: [u8; 3] = [0x33, 0x8B, 0x9E];
/// Every BR/EDR packet type (7.1.5)
const PACKET_TYPES: u16 = 0xCC18;
const LINK_TYPE_ACL: u8 = 1;

impl Host {
    /// Whether others find this device and can connect to it
    pub fn set_visible(&mut self, on: bool) {
        self.set_scan(on, on);
    }

    /// The same, one by one
    pub fn set_scan(&mut self, connectable: bool, discoverable: bool) {
        self.write_scan(connectable, discoverable, Then::Nothing);
    }

    /// The same. The result comes once the controller has done it
    pub fn set_scan_and_tell(&mut self, connectable: bool, discoverable: bool) -> Ticket {
        let ticket = self.tickets.new_ticket();
        self.write_scan(connectable, discoverable, Then::Finish(ticket));
        ticket
    }

    fn write_scan(&mut self, connectable: bool, discoverable: bool, then: Then) {
        self.classic.connectable = connectable;
        let scans = u8::from(connectable) << 1 | u8::from(discoverable);
        self.command(cmd::WRITE_SCAN_ENABLE, &[scans], then);
    }

    /// What an inquiry finds: the name, and these services (16-bit UUIDs)
    pub fn set_inquiry_response(&mut self, services: &[u16]) {
        let mut response = data::field(data::NAME, self.config.name.as_bytes());
        if !services.is_empty() {
            let uuids: Vec<u8> = services.iter().flat_map(|uuid| uuid.to_le_bytes()).collect();
            response.extend(data::field(data::ALL_16_BIT_SERVICES, &uuids));
        }
        self.set_inquiry_data(&response);
    }

    /// Lets others switch roles and use sniff mode on the links from now on
    pub fn allow_switch_and_sniff(&mut self) {
        const SWITCH_AND_SNIFF: u16 = 0x0005;
        self.command(cmd::WRITE_DEFAULT_LINK_POLICY, &SWITCH_AND_SNIFF.to_le_bytes(), Then::Nothing);
    }

    /// How long a page lasts without an answer
    pub fn set_page_timeout(&mut self, timeout: std::time::Duration) {
        let slots = (timeout.as_micros() / 625).clamp(1, 0xFFFF) as u16;
        self.command(cmd::WRITE_PAGE_TIMEOUT, &slots.to_le_bytes(), Then::Nothing);
    }

    /// Looks for devices nearby, for 1.28 s times `length`. They come as
    /// events, [`Event::InquiryEnded`] at the end.
    pub fn inquire(&mut self, length: u8) {
        let [a, b, c] = GENERAL_INQUIRY;
        self.command(cmd::INQUIRY, &[a, b, c, length, 0], Then::Nothing);
    }

    /// Fails if no inquiry runs
    pub fn stop_inquiry(&mut self) -> Ticket {
        let ticket = self.tickets.new_ticket();
        self.command(cmd::INQUIRY_CANCEL, &[], Then::Finish(ticket));
        ticket
    }

    /// Connects over BR/EDR; the result is the link's handle
    pub fn connect(&mut self, address: Address) -> Ticket {
        let ticket = self.tickets.new_ticket();
        if self.classic.connecting.contains_key(&address) {
            self.fail(ticket, Failure::Other("already connecting to this device".into()));
            return ticket;
        }
        self.classic.connecting.insert(address, ticket);
        let types = PACKET_TYPES.to_le_bytes();
        // Page scan repetition mode R2, no clock offset, a role switch is fine
        let parameters = [&address.to_wire()[..], &types, &[2, 0, 0, 0, 1]].concat();
        self.command(cmd::CREATE_CONNECTION, &parameters, Then::UnlessRefused(ticket));
        ticket
    }

    /// Gives up a connection in the making
    pub fn cancel_connect(&mut self, address: Address) {
        if let Some(ticket) = self.classic.connecting.remove(&address) {
            self.fail(ticket, Failure::TimedOut);
            let cancelled = self.tickets.new_ticket();
            // It may just have been made: then nothing is left to cancel
            self.command(cmd::CREATE_CONNECTION_CANCEL, &address.to_wire(), Then::Finish(cancelled));
            self.tickets.forget(cancelled);
        }
    }

    /// Asks for a device's name; the result is its bytes
    pub fn remote_name(&mut self, address: Address) -> Ticket {
        let ticket = self.tickets.new_ticket();
        self.classic.names.insert(address, ticket);
        let parameters = [&address.to_wire()[..], &[2, 0, 0, 0]].concat();
        self.command(cmd::REMOTE_NAME, &parameters, Then::UnlessRefused(ticket));
        ticket
    }

    /// Makes sure of the other device with the stored key, or pairs
    pub fn authenticate(&mut self, handle: u16) -> Ticket {
        let ticket = self.tickets.new_ticket();
        match self.links.get_mut(&handle).filter(|l| !l.link.le) {
            None => self.fail(ticket, Failure::LinkDown),
            Some(link) => {
                link.authenticating = Some(ticket);
                self.command(cmd::AUTHENTICATE, &handle.to_le_bytes(), Then::UnlessRefused(ticket));
            }
        }
        ticket
    }

    pub(crate) fn on_classic_event(&mut self, code: u8, mut r: Reader<'_>) -> Option<()> {
        match code {
            ev::INQUIRY_COMPLETE => self.tell(Event::InquiryEnded),
            ev::INQUIRY_RESULT | ev::INQUIRY_RESULT_WITH_RSSI | ev::EXTENDED_INQUIRY_RESULT => {
                self.on_inquiry_result(code, r)?;
            }
            ev::CONNECTION_REQUEST => {
                let (address, _class, kind) = (r.array()?, r.bytes(3)?, r.u8()?);
                if self.on_voice_asked(Address::from_wire(address, false), kind) {
                    return Some(());
                }
                if kind == LINK_TYPE_ACL && self.classic.connectable {
                    // Stays the peripheral: the PC decides on the roles
                    self.command(cmd::ACCEPT_CONNECTION, &with(address, &[1]), Then::Nothing);
                } else {
                    const LIMITED_RESOURCES: u8 = 0x0D;
                    self.command(cmd::REJECT_CONNECTION, &with(address, &[LIMITED_RESOURCES]), Then::Nothing);
                }
            }
            ev::CONNECTION_COMPLETE => {
                let (status, handle, address, kind) = (r.u8()?, r.handle()?, r.array()?, r.u8()?);
                if kind != LINK_TYPE_ACL {
                    return Some(());
                }
                let address = Address::from_wire(address, false);
                let ticket = self.classic.connecting.remove(&address);
                if status == 0 {
                    let link = Link { handle, address, le: false, outgoing: ticket.is_some(), encrypted: false };
                    self.add_link(link, self.address);
                }
                if let Some(ticket) = ticket {
                    let result = if status == 0 { Ok(Reply::Link(handle)) } else { Err(Failure::Status(status)) };
                    self.tickets.finish(ticket, result);
                }
            }
            ev::SYNCHRONOUS_CONNECTION_COMPLETE => self.on_voice_complete(r)?,
            ev::REMOTE_NAME_COMPLETE => {
                let (status, address) = (r.u8()?, Address::from_wire(r.array()?, false));
                let ticket = self.classic.names.remove(&address)?;
                let name = r.rest().split(|&b| b == 0).next().unwrap_or_default();
                let result = if status == 0 { Ok(Reply::Bytes(name.to_vec())) } else { Err(Failure::Status(status)) };
                self.tickets.finish(ticket, result);
            }
            ev::AUTHENTICATION_COMPLETE => {
                let (status, handle) = (r.u8()?, r.handle()?);
                let ticket = self.links.get_mut(&handle)?.authenticating.take()?;
                let result = if status == 0 { Ok(Reply::Done) } else { Err(Failure::Status(status)) };
                self.tickets.finish(ticket, result);
            }
            _ => self.on_pairing_event(code, r)?,
        }
        Some(())
    }

    fn on_inquiry_result(&mut self, code: u8, mut r: Reader<'_>) -> Option<()> {
        let count = usize::from(r.u8()?);
        // One field after the other, each for all devices (7.7.2); in
        // practice an event has one device
        let addresses: Vec<[u8; 6]> = (0..count).map(|_| r.array()).collect::<Option<_>>()?;
        r.bytes(count)?; // page scan repetition mode
        r.bytes(if code == ev::INQUIRY_RESULT { 2 * count } else { count })?; // reserved
        let classes: Vec<[u8; 3]> = (0..count).map(|_| r.array()).collect::<Option<_>>()?;
        r.bytes(2 * count)?; // clock offset
        let levels = if code == ev::INQUIRY_RESULT { None } else { Some(r.bytes(count)?) };
        let data = r.rest();
        for (i, (address, [a, b, c])) in addresses.into_iter().zip(classes).enumerate() {
            self.tell(Event::InquiryResult {
                address: Address::from_wire(address, false),
                class_of_device: u32::from_le_bytes([a, b, c, 0]),
                rssi: levels.map(|l| l[i] as i8),
                data: data.to_vec(),
            });
        }
        Some(())
    }

    // --- Pairing

    pub(crate) fn classic_link(&self, address: Address) -> Option<Link> {
        self.links.values().map(|l| l.link).find(|l| !l.le && l.address == address)
    }

    fn on_pairing_event(&mut self, code: u8, mut r: Reader<'_>) -> Option<()> {
        // The others are of no interest
        let asks = matches!(
            code,
            ev::PIN_CODE_REQUEST
                | ev::LINK_KEY_REQUEST
                | ev::LINK_KEY_NOTIFICATION
                | ev::IO_CAPABILITY_REQUEST
                | ev::CONFIRMATION_REQUEST
                | ev::PASSKEY_REQUEST
                | ev::PASSKEY_NOTIFICATION
        );
        if !asks && code != ev::SIMPLE_PAIRING_COMPLETE {
            return Some(());
        }
        let status = if asks { 0 } else { r.u8()? };
        let wire: [u8; 6] = r.array()?;
        let address = Address::from_wire(wire, false);
        let link = self.classic_link(address);
        match code {
            // Only for devices older than 2.1
            ev::PIN_CODE_REQUEST => self.command(cmd::PIN_CODE_NEGATIVE_REPLY, &wire, Then::Nothing),
            ev::LINK_KEY_REQUEST => match self.keys.get(address).and_then(|k| k.link_key) {
                Some(key) => self.command(cmd::LINK_KEY_REPLY, &with(wire, &key), Then::Nothing),
                None => self.command(cmd::LINK_KEY_NEGATIVE_REPLY, &wire, Then::Nothing),
            },
            ev::LINK_KEY_NOTIFICATION => {
                let key = r.array()?;
                self.store_keys(address, |k| k.link_key = Some(key));
                self.tell(Event::Paired(link?));
            }
            ev::IO_CAPABILITY_REQUEST => {
                let rules = self.config.pairing;
                // General bonding, with or without protection (7.1.29)
                let requirements = if rules.bonding { 4 } else { 0 } | u8::from(rules.protected);
                let reply = with(wire, &[rules.io as u8, 0, requirements]);
                self.command(cmd::IO_CAPABILITY_REPLY, &reply, Then::Nothing);
            }
            ev::CONFIRMATION_REQUEST => {
                let number = r.u32()?;
                self.tell(Event::NumberShown { link: link?, number });
                self.command(cmd::CONFIRMATION_REPLY, &wire, Then::Nothing);
            }
            ev::PASSKEY_REQUEST => self.tell(Event::PasskeyWanted(link?)),
            ev::PASSKEY_NOTIFICATION => {
                let number = r.u32()?;
                self.tell(Event::NumberShown { link: link?, number });
            }
            _ if status != 0 => {
                let reason = crate::hci::error_name(status).to_string();
                self.tell(Event::PairingFailed { link: link?, reason });
            }
            _ => {}
        }
        Some(())
    }

    /// What the user typed after [`Event::PasskeyWanted`]; None: nothing, the
    /// pairing fails
    pub fn enter_passkey(&mut self, handle: u16, passkey: Option<u32>) {
        let Some(link) = self.link(handle) else { return };
        if link.le {
            self.enter_le_passkey(handle, passkey);
            return;
        }
        let wire = link.address.to_wire();
        match passkey {
            Some(number) => self.command(cmd::PASSKEY_REPLY, &with(wire, &number.to_le_bytes()), Then::Nothing),
            None => self.command(cmd::PASSKEY_NEGATIVE_REPLY, &wire, Then::Nothing),
        }
    }

    pub(crate) fn store_keys(&mut self, identity: Address, change: impl FnOnce(&mut PeerKeys)) {
        if let Err(e) = self.keys.update(identity, change) {
            self.tell(Event::Problem(format!("the pairing keys were not saved: {e}")));
        }
    }

    /// Ends a link the usual way
    pub fn close_link(&mut self, handle: u16) -> Ticket {
        self.disconnect(handle, error::REMOTE_USER_TERMINATED)
    }
}

fn with(address: [u8; 6], rest: &[u8]) -> Vec<u8> {
    [&address, rest].concat()
}
