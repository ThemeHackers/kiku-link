//! LE Audio headphones, or one earbud: the services a unicast server needs
//! (PACS 1.0.1, ASCS 1.0, CAP 1.0), and a battery. What happens is told in
//! lines, which the tests look for.

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::Sender;
use std::time::Duration;

use bluecaster_emu_host::data::{self, FLAGS, NAME};
use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::runtime::Application;
use bluecaster_emu_host::{
    Address, Advertising, Config, Event, Host, Identity, IoCapability, IsoDirection, KeyRefusal, OwnAddress,
    PairingRules,
};

use crate::ascs::{self, Act, CONTEXT_GAME, Direction, Endpoints, Refused};
use crate::client::{Script, hex};
use crate::microphone::Microphone;
use crate::quality::Quality;
use crate::roles::{self, Gaming};
use crate::set::{self, Change, Member, Set};
use crate::volume::{Control, Volume};

/// From a change of Sony's setting to the end of the link
const QUALITY_CHANGE: Duration = Duration::from_millis(100);

mod uuid {
    pub const BATTERY: u16 = 0x180F;
    pub const BATTERY_LEVEL: u16 = 0x2A19;
    pub const STREAM_CONTROL: u16 = 0x184E;
    pub const PUBLISHED_CAPABILITIES: u16 = 0x1850;
    pub const COMMON_AUDIO: u16 = 0x1853;
    pub const SINK_ENDPOINT: u16 = 0x2BC4;
    pub const SOURCE_ENDPOINT: u16 = 0x2BC5;
    pub const CONTROL_POINT: u16 = 0x2BC6;
    pub const SINK_CAPABILITIES: u16 = 0x2BC9;
    pub const SINK_LOCATIONS: u16 = 0x2BCA;
    pub const SOURCE_CAPABILITIES: u16 = 0x2BCB;
    pub const SOURCE_LOCATIONS: u16 = 0x2BCC;
    pub const AVAILABLE_CONTEXTS: u16 = 0x2BCD;
    pub const SUPPORTED_CONTEXTS: u16 = 0x2BCE;
    /// Of nobody, for a service that was not there before
    pub const ADDED: u16 = 0xFFF0;
    pub const ADDED_VALUE: u16 = 0xFFF1;
}

const CONTEXT_UNSPECIFIED: u16 = 1;
const CONTEXT_CONVERSATIONAL: u16 = 1 << 1;
const CONTEXT_MEDIA: u16 = 1 << 2;
const CONTEXTS: u16 = CONTEXT_UNSPECIFIED | CONTEXT_CONVERSATIONAL | CONTEXT_MEDIA | CONTEXT_GAME;
/// Those of the microphone
const SOURCE_CONTEXTS: u16 = CONTEXT_UNSPECIFIED | CONTEXT_CONVERSATIONAL | CONTEXT_GAME;
const FRONT_LEFT: u32 = 1;

const DISCOVERABLE: u8 = 0x06;
const SHORTENED_NAME: u8 = 0x08;
const SERVICE_DATA: u8 = 0x16;
/// What an advertisement or a scan response holds
const ADVERTISING_SPACE: usize = 31;
const USER_ENDED: u8 = 0x13;
const LIMITED_RESOURCES: u8 = 0x0D;

#[derive(Debug, Clone, PartialEq)]
pub struct Description {
    pub name: String,
    /// Bits: 1 is front left, 2 front right. 0: none, it plays mono
    pub locations: u32,
    pub endpoints: usize,
    /// How many channels a stream may have
    pub channel_counts: Vec<u8>,
    /// Another codec beside LC3: the one of Game Mode
    pub game_codec: bool,
    /// It advertises with private addresses, a new one after each link
    pub privacy: bool,
    /// It asks known devices to connect
    pub targeted: bool,
    /// The sampling frequencies of its microphone, as LC3's configuration has
    /// them. Empty: it has none
    pub microphone: Vec<u8>,
    /// Bits of TMAP: what it is for
    pub tmap_role: u16,
    pub gaming: Option<Gaming>,
    /// It asks what the client is for
    pub reads_roles: bool,
    pub refused: Option<Refused>,
    pub release_waits: bool,
    /// The contexts it takes audio for
    pub contexts: u16,
    /// It takes no audio until this long after it was connected
    pub contexts_after: Option<Duration>,
    /// It ends its first link after this long
    pub drops_after: Option<Duration>,
    /// What happens when that link's successor is to be encrypted
    pub reencryption: Option<KeyRefusal>,
    pub battery: Option<u8>,
    /// ... and another level this long after it was connected
    pub battery_change: Option<(Duration, u8)>,
    /// It belongs to a coordinated set
    pub member: Option<Member>,
    /// ... and tells of these changes, each this long after it was connected
    pub set_changes: Vec<(Duration, Change)>,
    /// It does not advertise at all
    pub out_of_range: bool,
    pub volume: Option<Volume>,
    /// What it asks the client's own services on the first link, and on those
    /// after it
    pub scripts: [Option<Script>; 2],
    /// The longest ATT packet it takes
    pub att_mtu: Option<u16>,
    /// It has one more service from the second link on
    pub services_change: bool,
    /// Its services have no hash, so that it has to tell of changes
    pub no_database_hash: bool,
    /// It answers no request for its services
    pub silent: bool,
    /// Sony's setting for the link, and its mode at first
    pub quality: Option<u8>,
}

impl Description {
    /// The codecs it plays (PACS 3.1)
    fn capabilities(&self) -> Vec<u8> {
        let counts = self.channel_counts.iter().fold(0, |bits, n| bits | 1u8 << (n - 1));
        // 16, 24, 32 and 48 kHz; 7.5 and 10 ms; 26 to 155 bytes per channel;
        // one frame per channel and SDU
        let lc3 = [3, 1, 0xB4, 0, 2, 2, 3, 2, 3, counts, 5, 4, 26, 0, 155, 0, 2, 5, 1];
        let mut records = vec![[&[6, 0, 0, 0, 0, lc3.len() as u8][..], &lc3, &[0]].concat()];
        if self.game_codec {
            // 48 kHz, 20 to 500 bytes, preferred for games
            let game = [3, 1, 0x80, 0, 2, 3, counts, 5, 4, 20, 0, 0xF4, 1];
            let metadata = [4, 3, 1, 8, 0];
            records.push([&[0xFF, 0x0A, 0, 2, 0, game.len() as u8][..], &game, &metadata].concat());
        }
        [vec![records.len() as u8], records.concat()].concat()
    }

    /// What its microphone sends: 10 ms, one channel, 40 to 80 bytes, one
    /// frame per SDU
    fn source_capabilities(&self) -> Vec<u8> {
        let [low, high] = self.microphone.iter().fold(0, |bits, n| bits | 1u16 << (n - 1)).to_le_bytes();
        let lc3 = [3, 1, low, high, 2, 2, 2, 2, 3, 1, 5, 4, 40, 0, 80, 0, 2, 5, 1];
        [&[1, 6, 0, 0, 0, 0, lc3.len() as u8][..], &lc3, &[0]].concat()
    }

    /// An earbud's microphone is where it is, a headset's on the left
    fn source_locations(&self) -> u32 {
        if self.locations.count_ones() == 1 { self.locations } else { self.locations & FRONT_LEFT }
    }

    fn source_contexts(&self) -> u16 {
        if self.microphone.is_empty() { 0 } else { SOURCE_CONTEXTS }
    }

    /// The contexts it plays, then those of its microphone
    fn both_contexts(&self, played: u16) -> Vec<u8> {
        [played, self.source_contexts()].map(u16::to_le_bytes).concat()
    }

    fn advertising(&self) -> Advertising {
        let announcement = u8::from(self.targeted);
        let service = |uuid: u16, more: &[u8]| {
            data::field(SERVICE_DATA, &[&uuid.to_le_bytes()[..], &[announcement], more].concat())
        };
        // ... and no metadata
        let streams = service(uuid::STREAM_CONTROL, &[&self.both_contexts(self.contexts)[..], &[0]].concat());
        let mut data = [data::field(FLAGS, &[DISCOVERABLE]), streams, service(uuid::COMMON_AUDIO, &[])].concat();
        if let Some(member) = self.member.filter(|member| member.shown) {
            data.extend(set::identifier(&member));
        }
        let name = self.name.as_bytes();
        let space = ADVERTISING_SPACE - data.len() - 2;
        let (kind, shown) = if name.len() > space { (SHORTENED_NAME, &name[..space]) } else { (NAME, name) };
        data.extend(data::field(kind, shown));
        let own = if self.privacy { OwnAddress::Private } else { OwnAddress::Public };
        Advertising { own, data, scan_response: data::field(NAME, name) }
    }

    pub fn config(&self) -> Config {
        // Without private addresses there is no key to tell them by
        let key = if self.privacy { [0xA0 | self.locations as u8; 16] } else { [0; 16] };
        Config {
            name: self.name.clone(),
            class_of_device: 0,
            pairing: PairingRules { io: IoCapability::NoInputNoOutput, protected: false, bonding: true },
            identity: Identity { address: None, key },
        }
    }
}

/// What the headphones do some time after they were connected
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Later {
    OfferContexts,
    DropLink(u16),
    ChangeBattery(u8),
    /// Ask the client on this link what it is for. It takes several requests,
    /// each of which waits: not for [`Headset::act`]
    ReadRoles(u16),
    /// The same for the script of the first links or those after it: the link
    /// and its number
    RunScript(u16, u32),
    PressVolume(u8),
    VolumeCounterJumps,
    ChangeSet(Change),
}

#[derive(Default)]
struct Handles {
    control_point: u16,
    endpoints: Vec<u16>,
    available_contexts: u16,
    battery: Option<u16>,
    service_changed: u16,
}

/// What the services of the client have told
#[derive(Default)]
pub struct Told {
    /// The UUIDs of the values, by handle
    pub names: BTreeMap<u16, u16>,
    /// UUID and value, until the script takes them
    pub values: VecDeque<(u16, Vec<u8>)>,
}

/// An isochronous stream the headphones know of
struct Stream {
    handle: u16,
    group: u8,
    id: u8,
    /// SDUs with audio, and those that were lost
    received: u32,
    missing: u32,
}

pub struct Headset {
    description: Description,
    handles: Handles,
    endpoints: Endpoints,
    streams: Vec<Stream>,
    /// While it sends
    microphone: Option<Microphone>,
    /// Takes what is to happen later
    later: Sender<(Duration, Later)>,
    links: u32,
    set: Option<Set>,
    volume: Option<Control>,
    quality: Option<Quality>,
    pub told: Told,
    /// The service that is only there from the second link on has come
    changed: bool,
}

impl Headset {
    pub fn new(description: Description, later: Sender<(Duration, Later)>) -> Headset {
        let sinks = std::iter::repeat_n(Direction::Sink, description.endpoints);
        let source = (!description.microphone.is_empty()).then_some(Direction::Source);
        let endpoints = Endpoints::new(sinks.chain(source), description.refused, description.release_waits);
        let handles = Handles::default();
        Headset {
            description,
            handles,
            endpoints,
            streams: Vec::new(),
            microphone: None,
            later,
            links: 0,
            set: None,
            volume: None,
            quality: None,
            told: Told::default(),
            changed: false,
        }
    }

    /// The script for a link, by its number
    pub fn script(&self, number: u32) -> Option<Script> {
        self.description.scripts[usize::from(number > 1)].clone()
    }

    fn say(&self, text: &str) {
        println!("{}: {text}", self.description.name);
    }

    /// Offers the services and lets others find it. Returns the address they
    /// see
    pub fn turn_on(&mut self, host: &mut Host) -> Address {
        const TOLD: u8 = property::READ | property::NOTIFY;
        // All of LE Audio needs an encrypted link
        let value = |uuid, properties, value: Vec<u8>| Characteristic {
            uuid,
            properties,
            protected: true,
            value,
            descriptors: Vec::new(),
        };
        if let Some(mtu) = self.description.att_mtu {
            host.set_own_mtu(mtu);
        }
        if self.description.silent {
            host.ignore_att_requests();
        }
        self.handles.service_changed = host.add_generic_attribute_service(!self.description.no_database_hash);
        let d = &self.description;
        let available = if d.contexts_after.is_some() { 0 } else { d.contexts };
        let mut characteristics = vec![
            value(uuid::SINK_CAPABILITIES, TOLD, d.capabilities()),
            value(uuid::AVAILABLE_CONTEXTS, TOLD, d.both_contexts(available)),
            value(uuid::SUPPORTED_CONTEXTS, TOLD, d.both_contexts(CONTEXTS)),
        ];
        // Without this one, a sink is mono (BAP 3.5.2)
        characteristics.push(value(uuid::SINK_LOCATIONS, TOLD, d.locations.to_le_bytes().into()));
        if !d.microphone.is_empty() {
            characteristics.push(value(uuid::SOURCE_CAPABILITIES, TOLD, d.source_capabilities()));
            characteristics.push(value(uuid::SOURCE_LOCATIONS, TOLD, d.source_locations().to_le_bytes().into()));
        }
        self.handles.available_contexts =
            host.add_service(Service { uuid: uuid::PUBLISHED_CAPABILITIES, characteristics })[1];

        const CONTROL: u8 = property::WRITE | property::WRITE_WITHOUT_RESPONSE | property::NOTIFY;
        let mut characteristics = vec![value(uuid::CONTROL_POINT, CONTROL, Vec::new())];
        let d = &self.description;
        let endpoints = std::iter::repeat_n(uuid::SINK_ENDPOINT, d.endpoints)
            .chain((!d.microphone.is_empty()).then_some(uuid::SOURCE_ENDPOINT));
        characteristics.extend(endpoints.enumerate().map(|(i, uuid)| value(uuid, TOLD, self.endpoints.value(i))));
        let handles = host.add_service(Service { uuid: uuid::STREAM_CONTROL, characteristics });
        self.handles.control_point = handles[0];
        self.handles.endpoints = handles[1..].to_vec();
        host.add_service(Service { uuid: uuid::COMMON_AUDIO, characteristics: Vec::new() });
        for service in roles::services(d.tmap_role, d.gaming) {
            host.add_service(service);
        }
        if let Some(level) = self.description.battery {
            let level = Characteristic { protected: false, ..value(uuid::BATTERY_LEVEL, TOLD, vec![level]) };
            let service = Service { uuid: uuid::BATTERY, characteristics: vec![level] };
            self.handles.battery = Some(host.add_service(service)[0]);
        }
        self.set = self.description.member.map(|member| Set::offer(host, member));
        self.volume = self.description.volume.as_ref().map(|volume| Control::offer(host, volume));
        self.quality = self.description.quality.map(|mode| Quality::offer(host, mode));
        host.take_streams();
        let address = host.start_advertising(&self.description.advertising());
        if self.description.out_of_range {
            host.stop_advertising();
        }
        address
    }

    /// Does what was put off
    pub fn act(&mut self, host: &mut Host, what: Later) {
        match what {
            Later::OfferContexts => {
                let contexts = self.description.contexts;
                self.say(&format!("available sink contexts now 0x{contexts:04x}"));
                host.set_value(self.handles.available_contexts, &self.description.both_contexts(contexts));
            }
            Later::ReadRoles(_) | Later::RunScript(..) => {}
            Later::PressVolume(level) => {
                let line = self.volume.as_mut().map(|volume| volume.press(host, level, ""));
                line.iter().for_each(|line| self.say(line));
            }
            Later::VolumeCounterJumps => {
                let line = self.volume.as_mut().map(|volume| volume.jump(host));
                line.iter().for_each(|line| self.say(line));
            }
            Later::ChangeSet(change) => {
                let line = self.set.as_mut().map(|set| set.change(host, change));
                line.iter().for_each(|line| self.say(line));
                // Its advertisements have the new key, too
                if let Some(member) =
                    self.description.member.as_mut().filter(|_| matches!(change, Change::Key | Change::LateKey))
                {
                    member.new_key = true;
                }
            }
            Later::DropLink(link) => {
                self.say("dropping the LE link");
                let ticket = host.disconnect(link, USER_ENDED);
                host.forget(ticket);
            }
            Later::ChangeBattery(level) => {
                self.say(&format!("battery level {level}%"));
                if let Some(handle) = self.handles.battery {
                    host.set_value(handle, &[level]);
                }
            }
        }
    }

    fn connected(&mut self, host: &mut Host, link: u16) {
        self.links += 1;
        self.say(&format!("LE connection {}", self.links));
        let d = &self.description;
        if self.links == 1 {
            let contexts = d.contexts_after.map(|after| (after, Later::OfferContexts));
            let drop = d.drops_after.map(|after| (after, Later::DropLink(link)));
            let battery = d.battery_change.map(|(after, level)| (after, Later::ChangeBattery(level)));
            let presses = d.volume.iter().flat_map(|volume| &volume.presses);
            let presses = presses.map(|(after, level)| (*after, Later::PressVolume(*level)));
            let set = d.set_changes.iter().map(|(after, change)| (*after, Later::ChangeSet(*change)));
            for later in [contexts, drop, battery].into_iter().flatten().chain(presses).chain(set) {
                // Only gone when the program ends
                let _ = self.later.send(later);
            }
        } else if self.links == 2
            && let Some(how) = d.reencryption
        {
            host.refuse_next_key(how);
            self.say(match how {
                KeyRefusal::EndsLink => "ends this link when it is encrypted",
                KeyRefusal::NoKey => "has no key for this link",
            });
        }
    }

    fn disconnected(&mut self, host: &mut Host) {
        self.say("LE link down");
        if let Some(quality) = &mut self.quality {
            quality.disconnected();
        }
        self.told = Told::default();
        let acts = self.endpoints.reset();
        self.carry_out(host, None, acts);
        if self.description.services_change && !std::mem::replace(&mut self.changed, true) {
            let value = Characteristic {
                uuid: uuid::ADDED_VALUE,
                properties: property::READ,
                protected: false,
                value: vec![1],
                descriptors: Vec::new(),
            };
            host.add_service(Service { uuid: uuid::ADDED, characteristics: vec![value] });
            self.say(&format!("database changed: service 0x{:04X} added", uuid::ADDED));
        }
        let address = host.start_advertising(&self.description.advertising());
        if self.description.privacy {
            self.say(&format!("new address {address}"));
        }
    }

    fn carry_out(&mut self, host: &mut Host, link: Option<u16>, acts: Vec<Act>) {
        for act in acts {
            match act {
                Act::Answer(answer) => {
                    if let Some(link) = link {
                        host.notify(link, self.handles.control_point, &answer);
                    }
                }
                Act::Tell { place, value, state } => {
                    self.say(&format!("ASE {} -> {state}", place + 1));
                    if let Some(metadata) = ascs::metadata(&value) {
                        self.say(&format!("ASE {} metadata {}", place + 1, hex(metadata)));
                    }
                    host.set_value(self.handles.endpoints[place], &value);
                }
                Act::OpenPath(stream, Direction::Sink) => host.open_data_path(stream, IsoDirection::Receive),
                Act::OpenPath(stream, Direction::Source) => host.open_data_path(stream, IsoDirection::Send),
                Act::Send(stream, frames) => {
                    self.microphone = frames.and_then(|frames| Microphone::start(host, stream, frames));
                    self.say(&match self.microphone {
                        Some(_) => "microphone: sending a tone".into(),
                        None => format!("problem: no tone for a microphone with {frames:?}"),
                    });
                }
                Act::StopSending(_) => {
                    // At once: the program may be stopped soon
                    if let Some(microphone) = self.microphone.take() {
                        self.say(&format!("microphone: sent {} SDUs", microphone.sent()));
                    }
                }
            }
        }
    }
}

impl Application for Headset {
    fn on_event(&mut self, host: &mut Host, event: Event) {
        match event {
            Event::Connected(link) => self.connected(host, link.handle),
            Event::Disconnected { link, .. } => {
                let line = self.set.as_mut().and_then(|set| set.disconnected(host, link.handle));
                line.iter().for_each(|line| self.say(line));
                self.disconnected(host);
            }
            Event::EncryptionChanged(link) if link.encrypted => {
                if let Some(set) = &mut self.set {
                    set.encrypted(host, link.handle);
                }
                let roles = self.description.reads_roles.then_some(Later::ReadRoles(link.handle));
                let script = self.script(self.links).map(|_| Later::RunScript(link.handle, self.links));
                for later in roles.into_iter().chain(script) {
                    let _ = self.later.send((Duration::ZERO, later));
                }
            }
            Event::Read { handle, .. } => {
                let key = self.set.as_mut().and_then(|set| set.read(host, handle));
                let volume = self.volume.as_mut().and_then(|volume| volume.read(handle));
                if let Some((_, Some(after))) = volume {
                    let _ = self.later.send((after, Later::VolumeCounterJumps));
                }
                key.into_iter().chain(volume.map(|(line, _)| line)).for_each(|line| self.say(&line));
            }
            Event::WriteAsked { link, handle, value } => {
                let lock = self.set.as_mut().and_then(|set| set.write(host, link.handle, handle, &value));
                let volume = self.volume.as_mut().and_then(|volume| volume.write(host, link.handle, handle, &value));
                lock.into_iter().chain(volume.into_iter().flatten()).for_each(|line| self.say(&line));
            }
            Event::Subscribed { link, handle, on: true } if handle == self.handles.service_changed => {
                // Those who know the hash find out by themselves
                if self.changed && self.description.no_database_hash {
                    self.say("Service Changed indicated");
                    host.indicate(link.handle, handle, &[1, 0, 0xFF, 0xFF]);
                }
            }
            Event::Notified { handle, value, .. } => {
                if let Some(&uuid) = self.told.names.get(&handle) {
                    self.say(&format!("client {}: told {uuid:04x} {}", self.links, hex(&value)));
                    self.told.values.push_back((uuid, value));
                }
            }
            Event::Paired(_) => self.say("paired"),
            Event::PairingFailed { reason, .. } => self.say(&format!("pairing failed: {reason}")),
            Event::Written { link, handle, value } if handle == self.handles.control_point => {
                let acts = self.endpoints.write(&value);
                self.carry_out(host, Some(link.handle), acts);
            }
            Event::Written { link, handle, value } => {
                let written = self.quality.as_mut().map(|q| q.write(host, link.handle, handle, &value));
                let (lines, ends) = written.unwrap_or_default();
                lines.iter().for_each(|line| self.say(line));
                if ends {
                    let _ = self.later.send((QUALITY_CHANGE, Later::DropLink(link.handle)));
                }
            }
            Event::IsoAsked { stream, group, id, .. } => {
                if self.endpoints.expects(group, id) {
                    self.streams.push(Stream { handle: stream, group, id, received: 0, missing: 0 });
                    host.accept_stream(stream);
                } else {
                    self.say(&format!("problem: stream {id} of group {group} was not enabled"));
                    host.reject_stream(stream, LIMITED_RESOURCES);
                }
            }
            Event::IsoUp { stream } => {
                let known = self.streams.iter().find(|s| s.handle == stream);
                if let Some((group, id)) = known.map(|s| (s.group, s.id)) {
                    let acts = self.endpoints.stream_up(stream, group, id);
                    self.carry_out(host, None, acts);
                }
            }
            Event::IsoDown { stream, reason } => {
                if let Some(at) = self.streams.iter().position(|s| s.handle == stream) {
                    let Stream { group, id, received, missing, .. } = self.streams.swap_remove(at);
                    self.say(&format!(
                        "stream {id} of group {group} down: {received} SDUs, {missing} missing, reason 0x{reason:02x}"
                    ));
                }
                let acts = self.endpoints.stream_down(stream);
                self.carry_out(host, None, acts);
            }
            Event::IsoData { stream, data, .. } => {
                if let Some(stream) = self.streams.iter_mut().find(|s| s.handle == stream) {
                    let count = if data.is_empty() { &mut stream.missing } else { &mut stream.received };
                    *count += 1;
                }
            }
            Event::IsoSent { stream, count } => {
                if let Some(microphone) = self.microphone.as_mut().filter(|m| m.stream() == stream) {
                    microphone.send(host, count);
                }
            }
            Event::Problem(problem) => self.say(&format!("problem: {problem}")),
            _ => {}
        }
    }

    fn on_lost(&mut self, why: &str) {
        self.say(why);
    }
}

impl Default for Description {
    /// Stereo headphones that do nothing special
    fn default() -> Description {
        Description {
            name: "BlueCaster LE".into(),
            locations: 3,
            endpoints: 2,
            channel_counts: vec![1, 2],
            game_codec: false,
            privacy: false,
            targeted: false,
            microphone: Vec::new(),
            tmap_role: roles::PLAYS_MEDIA,
            gaming: None,
            reads_roles: false,
            refused: None,
            release_waits: false,
            contexts: CONTEXTS,
            contexts_after: None,
            drops_after: None,
            reencryption: None,
            battery: None,
            battery_change: None,
            member: None,
            set_changes: Vec::new(),
            out_of_range: false,
            volume: None,
            scripts: [None, None],
            att_mtu: None,
            services_change: false,
            no_database_hash: false,
            silent: false,
            quality: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn description() -> Description {
        Description::default()
    }

    #[test]
    fn a_microphone_is_listed_with_its_place() {
        use crate::microphone::{HZ_16000, HZ_32000};
        let earbud = |locations| Description { locations, microphone: vec![HZ_16000, HZ_32000], ..description() };
        assert_eq!(earbud(3).source_capabilities()[..13], [1, 6, 0, 0, 0, 0, 19, 3, 1, 0x24, 0, 2, 2]);
        assert_eq!([0, 1, 2, 3].map(|l| earbud(l).source_locations()), [0, 1, 2, 1]);
        assert_eq!((earbud(3).both_contexts(4), description().both_contexts(4)), (vec![4, 0, 11, 0], vec![4, 0, 0, 0]));
    }

    #[test]
    fn it_lists_what_it_plays() {
        let lc3 = description().capabilities();
        assert_eq!(lc3[..8], [1, 6, 0, 0, 0, 0, 19, 3]);
        assert_eq!((lc3.len(), lc3[16]), (1 + 6 + 19 + 1, 3));
        let both = Description { game_codec: true, channel_counts: vec![1], ..description() }.capabilities();
        assert_eq!((both[0], both[16]), (2, 1));
        assert_eq!(both[lc3.len()..][..6], [0xFF, 0x0A, 0, 2, 0, 13]);
    }

    #[test]
    fn it_advertises_its_streams() {
        let shown = Description { targeted: true, ..description() }.advertising();
        assert_eq!(shown.data[3..13], [9, 0x16, 0x4E, 0x18, 1, 15, 0, 0, 0, 0]);
        assert_eq!(shown.data[13..18], [4, 0x16, 0x53, 0x18, 1]);
        assert_eq!(shown.data[18..20], [12, SHORTENED_NAME]);
        assert!(shown.data.len() <= ADVERTISING_SPACE && shown.scan_response.len() <= ADVERTISING_SPACE);
        let member =
            Member { encrypted: false, size: 2, rank: 1, shown: true, lock: None, tells_rank: false, new_key: false };
        let shown = Description { member: Some(member), ..description() }.advertising();
        assert_eq!((shown.data.len(), &shown.data[18..20]), (ADVERTISING_SPACE, &[7, 0x2E][..]));
    }
}
