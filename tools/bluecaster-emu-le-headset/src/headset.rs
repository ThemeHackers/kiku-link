//! LE Audio headphones, or one earbud: the services a unicast server needs
//! (PACS 1.0.1, ASCS 1.0, CAP 1.0), and a battery. What happens is told in
//! lines, which the tests look for.

use std::sync::mpsc::Sender;
use std::time::Duration;

use bluecaster_emu_host::data::{self, FLAGS, NAME};
use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::runtime::Application;
use bluecaster_emu_host::{
    Address, Advertising, Config, Event, Host, Identity, IoCapability, IsoDirection, KeyRefusal, OwnAddress,
    PairingRules,
};

use crate::ascs::{Act, CONTEXT_GAME, Endpoints, Refused};

mod uuid {
    pub const BATTERY: u16 = 0x180F;
    pub const BATTERY_LEVEL: u16 = 0x2A19;
    pub const STREAM_CONTROL: u16 = 0x184E;
    pub const PUBLISHED_CAPABILITIES: u16 = 0x1850;
    pub const COMMON_AUDIO: u16 = 0x1853;
    pub const SINK_ENDPOINT: u16 = 0x2BC4;
    pub const CONTROL_POINT: u16 = 0x2BC6;
    pub const SINK_CAPABILITIES: u16 = 0x2BC9;
    pub const SINK_LOCATIONS: u16 = 0x2BCA;
    pub const AVAILABLE_CONTEXTS: u16 = 0x2BCD;
    pub const SUPPORTED_CONTEXTS: u16 = 0x2BCE;
}

const CONTEXT_UNSPECIFIED: u16 = 1;
const CONTEXT_CONVERSATIONAL: u16 = 1 << 1;
const CONTEXT_MEDIA: u16 = 1 << 2;
const CONTEXTS: u16 = CONTEXT_UNSPECIFIED | CONTEXT_CONVERSATIONAL | CONTEXT_MEDIA | CONTEXT_GAME;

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
    pub refused: Option<Refused>,
    pub release_waits: bool,
    /// It takes no audio until this long after it was connected
    pub contexts_after: Option<Duration>,
    /// It ends its first link after this long
    pub drops_after: Option<Duration>,
    /// What happens when that link's successor is to be encrypted
    pub reencryption: Option<KeyRefusal>,
    pub battery: Option<u8>,
    /// ... and another level this long after it was connected
    pub battery_change: Option<(Duration, u8)>,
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

    fn advertising(&self) -> Advertising {
        let announcement = u8::from(self.targeted);
        let service = |uuid: u16, more: &[u8]| {
            data::field(SERVICE_DATA, &[&uuid.to_le_bytes()[..], &[announcement], more].concat())
        };
        // The contexts it takes and those it sends, and no metadata
        let [low, high] = CONTEXTS.to_le_bytes();
        let streams = service(uuid::STREAM_CONTROL, &[low, high, 0, 0, 0]);
        let mut data = [data::field(FLAGS, &[DISCOVERABLE]), streams, service(uuid::COMMON_AUDIO, &[])].concat();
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
}

#[derive(Default)]
struct Handles {
    control_point: u16,
    endpoints: Vec<u16>,
    available_contexts: u16,
    battery: Option<u16>,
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
    /// Takes what is to happen later
    later: Sender<(Duration, Later)>,
    links: u32,
}

impl Headset {
    pub fn new(description: Description, later: Sender<(Duration, Later)>) -> Headset {
        let endpoints = Endpoints::new(description.endpoints, description.refused, description.release_waits);
        Headset { description, handles: Handles::default(), endpoints, streams: Vec::new(), later, links: 0 }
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
        let d = &self.description;
        // Those for sinks, then those for sources: it has none
        let contexts = |available: u16| [available.to_le_bytes(), [0; 2]].concat();
        let available = if d.contexts_after.is_some() { 0 } else { CONTEXTS };
        let mut characteristics = vec![
            value(uuid::SINK_CAPABILITIES, TOLD, d.capabilities()),
            value(uuid::AVAILABLE_CONTEXTS, TOLD, contexts(available)),
            value(uuid::SUPPORTED_CONTEXTS, TOLD, contexts(CONTEXTS)),
        ];
        // Without this one, a sink is mono (BAP 3.5.2)
        characteristics.push(value(uuid::SINK_LOCATIONS, TOLD, d.locations.to_le_bytes().into()));
        self.handles.available_contexts =
            host.add_service(Service { uuid: uuid::PUBLISHED_CAPABILITIES, characteristics })[1];

        const CONTROL: u8 = property::WRITE | property::WRITE_WITHOUT_RESPONSE | property::NOTIFY;
        let mut characteristics = vec![value(uuid::CONTROL_POINT, CONTROL, Vec::new())];
        let endpoints = 0..self.description.endpoints;
        characteristics.extend(endpoints.map(|i| value(uuid::SINK_ENDPOINT, TOLD, self.endpoints.value(i))));
        let handles = host.add_service(Service { uuid: uuid::STREAM_CONTROL, characteristics });
        self.handles.control_point = handles[0];
        self.handles.endpoints = handles[1..].to_vec();
        host.add_service(Service { uuid: uuid::COMMON_AUDIO, characteristics: Vec::new() });
        if let Some(level) = self.description.battery {
            let level = Characteristic { protected: false, ..value(uuid::BATTERY_LEVEL, TOLD, vec![level]) };
            let service = Service { uuid: uuid::BATTERY, characteristics: vec![level] };
            self.handles.battery = Some(host.add_service(service)[0]);
        }
        host.take_streams();
        host.start_advertising(&self.description.advertising())
    }

    /// Does what was put off
    pub fn act(&mut self, host: &mut Host, what: Later) {
        match what {
            Later::OfferContexts => {
                self.say(&format!("available sink contexts now 0x{CONTEXTS:04x}"));
                host.set_value(self.handles.available_contexts, &[CONTEXTS.to_le_bytes(), [0; 2]].concat());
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
            for later in [contexts, drop, battery].into_iter().flatten() {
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
        let acts = self.endpoints.reset();
        self.carry_out(host, None, acts);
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
                    host.set_value(self.handles.endpoints[place], &value);
                }
                Act::OpenPath(stream) => host.open_data_path(stream, IsoDirection::Receive),
            }
        }
    }
}

impl Application for Headset {
    fn on_event(&mut self, host: &mut Host, event: Event) {
        match event {
            Event::Connected(link) => self.connected(host, link.handle),
            Event::Disconnected { .. } => self.disconnected(host),
            Event::Paired(_) => self.say("paired"),
            Event::PairingFailed { reason, .. } => self.say(&format!("pairing failed: {reason}")),
            Event::Written { link, handle, value } if handle == self.handles.control_point => {
                let acts = self.endpoints.write(&value);
                self.carry_out(host, Some(link.handle), acts);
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
            Event::Problem(problem) => self.say(&format!("problem: {problem}")),
            _ => {}
        }
    }

    fn on_lost(&mut self, why: &str) {
        self.say(why);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn description() -> Description {
        Description {
            name: "BlueCaster LE".into(),
            locations: 3,
            endpoints: 2,
            channel_counts: vec![1, 2],
            game_codec: false,
            privacy: false,
            targeted: false,
            refused: None,
            release_waits: false,
            contexts_after: None,
            drops_after: None,
            reencryption: None,
            battery: None,
            battery_change: None,
        }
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
    }
}
