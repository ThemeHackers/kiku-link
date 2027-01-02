//! What the peer is and what happens to it: a keyboard and mouse over BR/EDR
//! and LE, a gamepad, a place to send files to, and the PC's side of a
//! keyboard. It is told of everything by the host and never waits; commands
//! that take time are in the other files.

use std::collections::{BTreeMap, BTreeSet};

use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::runtime::Application;
use bluecaster_emu_host::{
    Address, Advertising, ChannelId, Event, Host, Identity, Link, OwnAddress, StreamId, data, private_address,
};
use serde_json::{Value, json};

use crate::central::Central;
use crate::inbox::Inbox;
use crate::keys::InputState;
use crate::obex::{Answers, ObexServer, Output};
use crate::record::{Direction, Record};
use crate::reports::{
    CONTROL_PSM, DEVICE_ID_RECORD, GAMEPAD, GAMEPAD_FEATURE, GAMEPAD_FEATURE_DATA, GAMEPAD_OUTPUT, HID_RECORD,
    INTERRUPT_PSM, KEYBOARD_AND_MOUSE, LE_GAMEPAD_REPORTS, LE_REPORTS, OBJECT_PUSH_RECORD, PNP_ID, device_id_record,
    hid_record, object_push_record,
};
use crate::voice::VoiceLink;

/// The address with `le_address` "static", and the key of the private ones
const STATIC_ADDRESS: Address = Address { bytes: [0xF0, 0xA2, 0xD0, 0, 0, 0x21], random: true };
const PRIVACY_KEY: [u8; 16] = 0x2122_2324_2526_2728_292A_2B2C_2D2E_2F30_u128.to_be_bytes();
const LIGHTS: [&str; 5] = ["num_lock", "caps_lock", "scroll_lock", "compose", "kana"];
/// Service class bit of the class of device: object transfer
const OBJECT_TRANSFER: u32 = 0x10_0000;
const KEYBOARD_CLASS: u32 = 0x25C0 | OBJECT_TRANSFER;
const GAMEPAD_CLASS: u32 = 0x2508 | OBJECT_TRANSFER;
/// The RFCOMM channel files come in on
pub const PUSH_CHANNEL: u8 = 1;
const HID_SERVICE: u16 = 0x1124;
const OBJECT_PUSH_SERVICE: u16 = 0x1105;

pub fn class_of_device() -> u32 {
    KEYBOARD_CLASS
}

/// A role the peer can take
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Keyboard and mouse over BR/EDR
    Hid,
    /// The same over LE (HID over GATT)
    Hogp,
    /// Over BR/EDR, in place of the keyboard
    Gamepad,
    /// Over LE, in place of the keyboard
    LeGamepad,
}

impl Role {
    pub const ALL: [Role; 4] = [Role::Hid, Role::Hogp, Role::Gamepad, Role::LeGamepad];

    pub fn is_le(self) -> bool {
        matches!(self, Role::Hogp | Role::LeGamepad)
    }

    pub fn is_gamepad(self) -> bool {
        matches!(self, Role::Gamepad | Role::LeGamepad)
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::Hid => "hid",
            Role::Hogp => "hogp",
            Role::Gamepad => "gamepad",
            Role::LeGamepad => "le-gamepad",
        }
    }

    pub fn parse(name: &str) -> Result<Role, String> {
        let found = Role::ALL.into_iter().find(|r| r.name() == name);
        found.ok_or_else(|| format!("role must be one of hid, hogp, gamepad, le-gamepad, not {name:?}"))
    }
}

/// How the LE keyboard advertises
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressKind {
    Public,
    Static,
    /// Another one each time, as devices with privacy do
    Private,
}

impl AddressKind {
    pub fn parse(name: &str) -> Result<AddressKind, String> {
        match name {
            "public" => Ok(AddressKind::Public),
            "static" => Ok(AddressKind::Static),
            "private" => Ok(AddressKind::Private),
            _ => Err("le_address must be public, static or private".into()),
        }
    }
}

#[derive(Default)]
pub struct ClassicHid {
    /// Hid or Gamepad
    pub active: Option<Role>,
    pub input: InputState,
    pub link: Option<u16>,
    pub control: Option<ChannelId>,
    pub interrupt: Option<ChannelId>,
}

pub struct LeHid {
    pub active: bool,
    /// Hogp or LeGamepad: once its services are there it stays that
    role: Role,
    pub input: InputState,
    pub address_kind: AddressKind,
    /// The address it advertised with last
    pub address: Option<Address>,
    /// The private address it takes next
    pub next_private: Address,
    /// Report ID and handle of the input reports; empty before the first start
    pub reports: Vec<(u8, u16)>,
    /// The output report: its ID and handle
    output: (u8, u16),
    /// A gamepad's feature report
    feature: Option<u16>,
    pub link: Option<u16>,
    subscribed: BTreeSet<u16>,
    /// Sent as soon as a later link is encrypted, as by a device that knows
    /// the PC listens to it
    pub early_report: Option<Vec<u8>>,
    links: u32,
}

#[derive(Debug, Clone)]
pub struct Serving {
    pub folder: String,
    pub max_size: u64,
    pub max_packet: usize,
}

impl Serving {
    pub fn json(&self) -> Value {
        json!({
            "dir": self.folder, "max_size": self.max_size, "max_packet": self.max_packet, "channel": PUSH_CHANNEL,
        })
    }
}

/// A connection files come in on
struct Receiver {
    server: ObexServer,
    address: String,
}

pub struct Peer {
    /// What LE devices see, and the service record
    le_name: String,
    record_name: String,
    pub record: Record,
    pub classic: ClassicHid,
    pub le: LeHid,
    /// Not to be found or connected to until a role starts again
    pub stay_away: bool,
    /// Whether it can be connected to and found; None: as the roles need it
    pub scans: Option<(bool, bool)>,
    /// It advertises as many devices in turn
    pub crowd: bool,
    pub serving: Option<Serving>,
    pub inbox: Option<Inbox>,
    receivers: BTreeMap<StreamId, Receiver>,
    /// What came on the streams files are sent on
    pub answers: BTreeMap<StreamId, Answers>,
    pub central: Central,
    pub voice: VoiceLink,
}

pub fn transport(link: &Link) -> &'static str {
    if link.le { "le" } else { "classic" }
}

fn about(link: &Link) -> Value {
    json!({"address": link.address.to_string(), "transport": transport(link)})
}

fn with(mut fields: Value, more: Value) -> Value {
    if let (Value::Object(fields), Value::Object(more)) = (&mut fields, more) {
        fields.extend(more);
    }
    fields
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<String>>().join(" ")
}

impl Peer {
    pub fn new(le_name: String, record_name: String) -> Peer {
        Peer {
            le_name,
            record_name,
            record: Record::default(),
            classic: ClassicHid::default(),
            le: LeHid {
                active: false,
                role: Role::Hogp,
                input: InputState::default(),
                address_kind: AddressKind::Public,
                address: None,
                next_private: private_address(&PRIVACY_KEY),
                reports: Vec::new(),
                output: (0, 0),
                feature: None,
                link: None,
                subscribed: BTreeSet::new(),
                early_report: None,
                links: 0,
            },
            stay_away: false,
            scans: None,
            crowd: false,
            serving: None,
            inbox: None,
            receivers: BTreeMap::new(),
            answers: BTreeMap::new(),
            central: Central::default(),
            voice: VoiceLink::default(),
        }
    }

    pub fn event(&mut self, kind: &str, fields: Value) {
        self.record.event(Direction::Event, kind, fields);
    }

    // --- Roles

    pub fn is_active(&self, role: Role) -> bool {
        if role.is_le() { self.le.active && self.le.role == role } else { self.classic.active == Some(role) }
    }

    /// Whether the PC listens to the input reports
    pub fn is_ready(&self, role: Role) -> bool {
        match role {
            _ if role.is_le() => {
                let all = self.le.reports.len();
                self.le.role == role && self.le.link.is_some() && all > 0 && self.le.subscribed.len() == all
            }
            _ => self.is_active(role) && self.classic.interrupt.is_some(),
        }
    }

    pub fn input(&mut self, role: Role) -> &mut InputState {
        if role.is_le() { &mut self.le.input } else { &mut self.classic.input }
    }

    pub fn start(&mut self, host: &mut Host, role: Role, kind: AddressKind) -> Result<Address, String> {
        if role.is_le() && self.crowd {
            return Err("wait for the event crowd_done first".into());
        }
        self.stay_away = false;
        let mut address = host.address();
        if role.is_le() {
            if self.le.role != role && !self.le.reports.is_empty() {
                return Err(format!("this peer is {:?}, and its LE services stay", self.le.role.name()));
            }
            if !self.le.active {
                self.le.role = role;
                self.le.address_kind = kind;
                self.le.active = true;
                if self.le.reports.is_empty() {
                    self.add_le_service(host);
                }
            }
            if self.le.link.is_none() {
                self.advertise(host);
            }
            address = self.le.address.unwrap_or(address);
        } else if self.classic.active != Some(role) {
            if let Some(other) = self.classic.active {
                return Err(format!("stop the role {:?} first", other.name()));
            }
            self.classic.active = Some(role);
            let (class, subclass, descriptor) = match role {
                Role::Gamepad => (GAMEPAD_CLASS, 0x08, GAMEPAD),
                _ => (KEYBOARD_CLASS, 0xC0, KEYBOARD_AND_MOUSE),
            };
            host.set_class_of_device(class);
            host.add_record(HID_RECORD, hid_record(&self.record_name, subclass, descriptor));
            if role == Role::Gamepad {
                host.add_record(DEVICE_ID_RECORD, device_id_record());
            }
            host.listen(CONTROL_PSM);
            host.listen(INTERRUPT_PSM);
        }
        self.update_visibility(host);
        Ok(address)
    }

    /// Takes the role back; its channels or link are closed before
    pub fn stop(&mut self, host: &mut Host, role: Role) {
        if role.is_le() {
            self.le.active = false;
            host.stop_advertising();
        } else {
            self.classic.active = None;
            host.remove_record(HID_RECORD);
            host.remove_record(DEVICE_ID_RECORD);
            if !self.central.takes_keyboards {
                host.stop_listening(CONTROL_PSM);
                host.stop_listening(INTERRUPT_PSM);
            }
        }
        self.update_visibility(host);
    }

    pub fn update_visibility(&mut self, host: &mut Host) {
        let (connectable, discoverable) = self.visibility();
        self.tell_services(host);
        host.set_scan(connectable, discoverable);
    }

    /// Whether it can be connected to, and found
    pub fn visibility(&self) -> (bool, bool) {
        let needed = !self.stay_away && (self.classic.active.is_some() || self.serving.is_some());
        self.scans.unwrap_or((needed, needed))
    }

    /// To those who find it by an inquiry
    pub fn tell_services(&self, host: &mut Host) {
        let input = self.classic.active.map(|_| HID_SERVICE);
        let files = self.serving.as_ref().map(|_| OBJECT_PUSH_SERVICE);
        host.set_inquiry_response(&input.into_iter().chain(files).collect::<Vec<u16>>());
    }

    fn add_le_service(&mut self, host: &mut Host) {
        let gamepad = self.le.role == Role::LeGamepad;
        let (map, inputs, output_id, output_length) = if gamepad {
            (GAMEPAD, &LE_GAMEPAD_REPORTS[..], GAMEPAD_OUTPUT, 2)
        } else {
            (KEYBOARD_AND_MOUSE, &LE_REPORTS[..], 1, 1)
        };
        let characteristic = |uuid, properties, value: &[u8]| Characteristic {
            uuid,
            properties,
            protected: true,
            value: value.to_vec(),
            descriptors: Vec::new(),
        };
        // HID over GATT 1.0, 4: Protocol Mode, HID Information (version 1.11,
        // normally connectable), Report Map, Control Point
        let mut characteristics = vec![
            characteristic(0x2A4E, property::READ | property::WRITE_WITHOUT_RESPONSE, &[1]),
            characteristic(0x2A4A, property::READ, &[0x11, 0x01, 0, 0x02]),
            characteristic(0x2A4B, property::READ, map),
            characteristic(0x2A4C, property::WRITE_WITHOUT_RESPONSE, &[0]),
        ];
        let first = characteristics.len();
        // Report, with a Report Reference: ID and whether it is input (1),
        // output (2) or a feature (3)
        let report = |properties, length, reference: [u8; 2]| Characteristic {
            descriptors: vec![(0x2908, reference.to_vec())],
            ..characteristic(0x2A4D, properties, &vec![0; length])
        };
        for &(id, length) in inputs {
            characteristics.push(report(property::READ | property::NOTIFY, length, [id, 1]));
        }
        let writable = property::READ | property::WRITE | property::WRITE_WITHOUT_RESPONSE;
        characteristics.push(report(writable, output_length, [output_id, 2]));
        if gamepad {
            let feature = report(property::READ | property::WRITE, 0, [GAMEPAD_FEATURE, 3]);
            characteristics.push(Characteristic { value: GAMEPAD_FEATURE_DATA.to_vec(), ..feature });
            // Device Information: the PnP ID
            let id = characteristic(0x2A50, property::READ, &PNP_ID);
            host.add_service(Service { uuid: 0x180A, characteristics: vec![id] });
        }
        let handles = host.add_service(Service { uuid: 0x1812, characteristics });
        self.le.reports = inputs.iter().map(|(id, _)| *id).zip(handles[first..].iter().copied()).collect();
        self.le.output = (output_id, handles[first + inputs.len()]);
        self.le.feature = gamepad.then(|| handles[first + inputs.len() + 1]);
    }

    /// Advertises the LE keyboard, with a new address if they are private
    pub fn advertise(&mut self, host: &mut Host) {
        host.stop_advertising();
        let (own, identity) = match self.le.address_kind {
            AddressKind::Public => (OwnAddress::Public, Identity::default()),
            AddressKind::Static => (OwnAddress::Identity, Identity { address: Some(STATIC_ADDRESS), key: [0; 16] }),
            AddressKind::Private => {
                let next = std::mem::replace(&mut self.le.next_private, private_address(&PRIVACY_KEY));
                (OwnAddress::Chosen(next), Identity { address: None, key: PRIVACY_KEY })
            }
        };
        host.set_identity(identity);
        let appearance: u16 = if self.le.role == Role::LeGamepad { 0x03C4 } else { 0x03C1 };
        let data = [
            // General discoverable, LE only
            data::field(data::FLAGS, &[6]),
            data::field(data::APPEARANCE, &appearance.to_le_bytes()),
            data::field(data::SOME_16_BIT_SERVICES, &0x1812_u16.to_le_bytes()),
            data::field(data::NAME, self.le_name.as_bytes()),
        ]
        .concat();
        let address = host.start_advertising(&Advertising { own, data, scan_response: Vec::new() });
        self.le.address = Some(address);
        self.event("advertising", json!({"address": address.to_string()}));
    }

    /// Sends an input report, ID first
    pub fn send_report(&mut self, host: &mut Host, role: Role, report: &[u8]) -> Result<(), String> {
        if role.is_le() {
            let (id, value) = report.split_first().ok_or("the report is empty")?;
            let handle = self.le.reports.iter().find(|(i, _)| i == id).map(|(_, handle)| *handle);
            let handle = handle.ok_or_else(|| format!("no input report {id}"))?;
            if let Some(link) = self.le.link {
                host.notify(link, handle, value);
            }
        } else if let Some(channel) = self.classic.interrupt {
            // DATA | Input
            host.send(channel, &[&[0xA1], report].concat());
        }
        self.record.add(Direction::Sent, "input_report", json!({"role": role.name(), "hex": hex(report)}));
        Ok(())
    }

    fn output_report(&mut self, role: Role, report: &[u8]) {
        let mut fields = json!({"role": role.name(), "hex": hex(report)});
        if let [1, lights] = report {
            let on = LIGHTS.iter().enumerate().filter(|(i, _)| lights >> i & 1 != 0);
            fields["lights"] = on.map(|(_, name)| *name).collect();
        }
        self.record.event(Direction::Received, "output_report", fields);
    }

    fn feature_report(&mut self, role: Role, report: &[u8]) {
        let fields = json!({"role": role.name(), "hex": hex(report)});
        self.record.event(Direction::Received, "feature_report", fields);
    }

    // --- The HID channels over BR/EDR

    pub fn hid_channel_opened(&mut self, link: u16, channel: ChannelId, psm: u16) {
        self.classic.link = Some(link);
        if psm == CONTROL_PSM {
            self.classic.control = Some(channel);
        } else {
            self.classic.interrupt = Some(channel);
            let role = self.classic.active.unwrap_or(Role::Hid).name();
            self.event("ready", json!({"role": role}));
        }
    }

    fn on_channel_data(&mut self, host: &mut Host, channel: ChannelId, data: &[u8]) {
        if self.central.on_channel_data(&mut self.record, channel, data) {
            return;
        }
        let role = self.classic.active.unwrap_or(Role::Hid);
        if self.classic.interrupt == Some(channel) {
            // DATA | Output
            if let [0xA2, report @ ..] = data {
                self.output_report(role, report);
            }
        } else if self.classic.control == Some(channel)
            && let Some((&first, rest)) = data.split_first()
        {
            const HANDSHAKE_OK: u8 = 0x00;
            const HANDSHAKE_INVALID_REPORT: u8 = 0x02;
            const HANDSHAKE_UNSUPPORTED: u8 = 0x03;
            const FEATURE: u8 = 3;
            const DATA_FEATURE: u8 = 0xA3;
            let feature = role == Role::Gamepad && first & 3 == FEATURE && rest.first() == Some(&GAMEPAD_FEATURE);
            // HID profile 1.1, 3.1
            let answer: &[u8] = match first >> 4 {
                0x4 if feature => &[&[DATA_FEATURE, GAMEPAD_FEATURE][..], &GAMEPAD_FEATURE_DATA].concat(),
                0x5 if feature => {
                    self.feature_report(role, rest);
                    &[HANDSHAKE_OK]
                }
                0x1 => return, // a HID Control has no answer
                0x4 => &[HANDSHAKE_INVALID_REPORT],
                0x5 => {
                    const OUTPUT: u8 = 2;
                    if first & 3 == OUTPUT {
                        self.output_report(role, rest);
                    }
                    &[HANDSHAKE_OK]
                }
                // Report protocol
                0x6 => &[0xA0, 1],
                0x7 => &[HANDSHAKE_OK],
                0x0 | 0xA => return,
                _ => &[HANDSHAKE_UNSUPPORTED],
            };
            host.send(channel, answer);
        }
    }

    // --- Files

    pub fn start_serving(&mut self, host: &mut Host, inbox: Inbox, max_packet: usize) -> Serving {
        let serving =
            Serving { folder: inbox.folder.to_string_lossy().into_owned(), max_size: inbox.max_size, max_packet };
        self.inbox = Some(inbox);
        self.serving = Some(serving.clone());
        self.stay_away = false;
        host.listen_rfcomm(PUSH_CHANNEL);
        host.add_record(OBJECT_PUSH_RECORD, object_push_record(PUSH_CHANNEL));
        self.update_visibility(host);
        serving
    }

    pub fn stop_serving(&mut self, host: &mut Host) {
        if self.serving.take().is_some() {
            host.stop_listening_rfcomm(PUSH_CHANNEL);
            host.remove_record(OBJECT_PUSH_RECORD);
            // Still there for connections
            self.tell_services(host);
        }
    }

    fn on_stream_data(&mut self, host: &mut Host, stream: StreamId, data: &[u8]) {
        if let Some(answers) = self.answers.get_mut(&stream) {
            answers.feed(data);
        } else if let (Some(receiver), Some(inbox)) = (self.receivers.get_mut(&stream), &mut self.inbox) {
            let output = receiver.server.feed(data, inbox);
            let (closed, address) = (receiver.server.closed, receiver.address.clone());
            self.pass_on(host, stream, &address, output);
            if closed {
                let ticket = host.close_stream(stream);
                host.forget(ticket);
            }
        }
    }

    fn pass_on(&mut self, host: &mut Host, stream: StreamId, address: &str, output: Vec<Output>) {
        for output in output {
            match output {
                Output::Send(answer) => host.write(stream, &answer),
                Output::Event(kind, fields) => {
                    self.record.event(Direction::Received, kind, with(json!({"address": address}), fields));
                }
            }
        }
    }

    // --- Links

    fn on_connected(&mut self, link: &Link) {
        self.event("connected", about(link));
        if link.le && !link.outgoing {
            self.le.link = Some(link.handle);
            self.le.links += 1;
        }
    }

    fn on_disconnected(&mut self, host: &mut Host, link: &Link, reason: u8) {
        self.central.link_down(link.handle);
        if self.classic.link == Some(link.handle) {
            self.classic = ClassicHid { active: self.classic.active, ..ClassicHid::default() };
        }
        let keyboard = self.le.link == Some(link.handle);
        if keyboard {
            self.le.link = None;
            self.le.input = InputState::default();
            self.le.subscribed.clear();
        }
        self.event("disconnected", with(about(link), json!({"reason": format!("0x{reason:02X}")})));
        if keyboard && self.le.active && !self.stay_away {
            self.advertise(host);
        }
    }

    fn on_encryption(&mut self, host: &mut Host, link: &Link) {
        self.event("encrypted", with(about(link), json!({"on": link.encrypted})));
        if link.encrypted
            && self.le.link == Some(link.handle)
            && self.le.links > 1
            && let Some(report) = self.le.early_report.clone()
            && let Err(e) = self.send_report(host, self.le.role, &report)
        {
            self.event("problem", json!({"error": e}));
        }
    }
}

impl Application for Peer {
    fn on_event(&mut self, host: &mut Host, event: Event) {
        match event {
            Event::Connected(link) => self.on_connected(&link),
            Event::Disconnected { link, reason } => self.on_disconnected(host, &link, reason),
            Event::EncryptionChanged(link) => self.on_encryption(host, &link),
            Event::Paired(link) => self.event("paired", about(&link)),
            Event::PairingFailed { link, reason } => {
                self.event("pairing_failed", with(about(&link), json!({"reason": reason})));
            }
            Event::PasskeyWanted(link) => self.event("passkey_wanted", about(&link)),
            Event::NumberShown { link, number } => {
                self.event("number_shown", with(about(&link), json!({"number": format!("{number:06}")})));
            }
            Event::ChannelOpened { link, channel, psm } if self.classic.active.is_none() => {
                self.central.on_channel_opened(&link, channel, psm);
            }
            Event::ChannelOpened { link, channel, psm } => self.hid_channel_opened(link.handle, channel, psm),
            Event::ChannelData { channel, data } => self.on_channel_data(host, channel, &data),
            Event::ChannelClosed { channel } => {
                let hid = &mut self.classic;
                if hid.control == Some(channel) {
                    hid.control = None;
                } else if hid.interrupt == Some(channel) {
                    hid.interrupt = None;
                    hid.input = InputState::default();
                }
            }
            Event::StreamOpened { link, stream, .. } => {
                let max_packet = self.serving.as_ref().map_or(crate::obex::DEFAULT_MAX_PACKET, |s| s.max_packet);
                let receiver = Receiver { server: ObexServer::new(max_packet), address: link.address.to_string() };
                self.receivers.insert(stream, receiver);
            }
            Event::StreamData { stream, data } => self.on_stream_data(host, stream, &data),
            Event::StreamClosed { stream } => {
                if let Some(answers) = self.answers.get_mut(&stream) {
                    answers.closed = true;
                } else if let Some(mut receiver) = self.receivers.remove(&stream) {
                    let output = receiver.server.close();
                    self.pass_on(host, stream, &receiver.address, output);
                }
            }
            Event::InquiryResult { address, class_of_device, rssi, data } => {
                self.central.on_inquiry_result(address, class_of_device, rssi, &data);
            }
            Event::InquiryEnded => {}
            Event::Advertisement { address, connectable, rssi, data, .. } => {
                self.central.on_advertisement(address, connectable, rssi, &data);
            }
            Event::Written { link, handle, value } => {
                let (role, (id, output)) = (self.le.role, self.le.output);
                if self.le.link != Some(link.handle) {
                } else if output == handle {
                    self.output_report(role, &[&[id], value.as_slice()].concat());
                } else if self.le.feature == Some(handle) {
                    self.feature_report(role, &[&[GAMEPAD_FEATURE], value.as_slice()].concat());
                }
            }
            Event::Subscribed { link, handle, on } => {
                let role = self.le.role;
                let before = self.is_ready(role);
                if self.le.link == Some(link.handle) && self.le.reports.iter().any(|(_, h)| *h == handle) {
                    if on {
                        self.le.subscribed.insert(handle);
                    } else {
                        self.le.subscribed.remove(&handle);
                    }
                }
                if !before && self.is_ready(role) {
                    self.event("ready", json!({"role": role.name()}));
                }
            }
            Event::Notified { link, handle, value } => {
                self.central.on_notification(&mut self.record, link.handle, handle, &value);
            }
            // It lists no channel for them
            Event::LeKeysAsked(_) | Event::LeKeysMade { .. } | Event::LeKeysFailed { .. } => {}
            // Its LE pairings leave none
            Event::LinkKeyMade { .. } => {}
            // It takes no streams
            Event::IsoAsked { .. }
            | Event::IsoUp { .. }
            | Event::IsoDown { .. }
            | Event::IsoData { .. }
            | Event::SduReceived(_)
            | Event::IsoSent { .. }
            | Event::WriteAsked { .. }
            | Event::Read { .. } => {}
            // Nor broadcasts
            Event::TrainFound { .. }
            | Event::TrainNotFound { .. }
            | Event::TrainData { .. }
            | Event::GroupTold { .. }
            | Event::TrainLost { .. }
            | Event::GroupUp { .. }
            | Event::GroupDown { .. } => {}
            Event::VoiceAsked { link, .. } => {
                let taken = self.voice.asked(host, &link);
                self.event("voice_asked", with(about(&link), json!({"taken": taken})));
            }
            Event::VoiceUp { link, voice, .. } => {
                self.voice.up(&link, voice);
                self.event("voice_up", about(&link));
            }
            Event::VoiceFailed { link, reason } => {
                self.event("voice_failed", with(about(&link), json!({"reason": format!("0x{reason:02X}")})));
            }
            Event::VoiceDown { voice, reason } => {
                if let Some(address) = self.voice.down(voice) {
                    self.event("voice_down", json!({"address": address, "reason": format!("0x{reason:02X}")}));
                }
            }
            Event::VoiceData { voice, status, data } => self.voice.data(voice, status, &data),
            Event::Problem(problem) => self.event("problem", json!({"error": problem})),
            // Not asked for here
            Event::ChannelRequested(_) | Event::CloseHeld(_) | Event::Searched(_) | Event::EarlySent { .. } => {}
        }
    }

    fn on_lost(&mut self, why: &str) {
        self.event("controller_gone", json!({"error": why}));
    }
}
