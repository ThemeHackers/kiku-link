//! The headphones on a Bluetooth host: links and channels go to the parts
//! that know what to do with them. What happens is told in lines, which the
//! tests look for.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::Sender;

use bluecaster_emu_host::runtime::Application;
use bluecaster_emu_host::{
    Address, Advertising, ChannelId, Config, Event, Host, Identity, IoCapability, LeKeys, Link, PairingRules, StreamId,
};

use crate::avdtp::{Endpoint, Session, State, Step};
use crate::codecs::{self, Codec};
use crate::description::{Description, LeKeyAnswer, LowEnergy};
use crate::earbuds::{self, Act, Earbuds, Out, Place};
use crate::jobs::Job;
use crate::media::Counts;
use crate::{low_energy, records};

const AVDTP: u16 = 0x0019;
/// Audio, wearable headset
const HEADSET: u32 = 0x24_0404;
/// The RFCOMM channel of a maker's service
const CONTROL_CHANNEL: u8 = 1;
const AUDIO_SINK_RECORD: u32 = 0x0001_0001;
const DEVICE_ID_RECORD: u32 = 0x0001_0010;
const USER_ENDED: u8 = 0x13;
/// The reasons of a link whose two sides have different keys
const WRONG_KEY: [u8; 2] = [0x05, 0x06];
/// The signal of a pairing request
const PAIRING_REQUEST: u8 = 0x01;

/// A line for the log. All of the program's output is in lines, flushed
pub fn say(line: &str) {
    println!("{line}");
}

/// The maker's control channel
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Stream(StreamId),
    L2cap(ChannelId),
}

struct ControlChannel {
    link: u16,
    channel: Channel,
}

/// The A2DP connection of a link
struct Signalling {
    channel: ChannelId,
    session: Session,
}

struct Media {
    link: u16,
    counts: Counts,
}

pub struct Headset {
    description: Description,
    earbuds: Option<Box<dyn Earbuds>>,
    jobs: Sender<Job>,
    /// Links so far, LE ones included
    connections: u32,
    pub(crate) pages_refused: u32,
    signalling: BTreeMap<u16, Signalling>,
    media: BTreeMap<ChannelId, Media>,
    control: Option<ControlChannel>,
    /// Data of a channel the earbuds opened, from before they know of it
    early: Vec<(ChannelId, Vec<u8>)>,
    advertising: Option<Advertising>,
    le_links_to_drop: Option<u8>,
    /// The link key the pairing under way made over LE
    made_link_key: Option<[u8; 16]>,
    /// Classic links whose key comes from a pairing on them
    paired: BTreeSet<u16>,
}

/// How the host of these headphones is set up
pub fn config(description: &Description) -> Config {
    // "a0a1…af" in the order in which it is sent
    let mut key: [u8; 16] = std::array::from_fn(|i| 0xA0 + i as u8);
    key.reverse();
    let own = Address::random([0xC3, 0x5A, 0x11, 0x22, 0x33, 0x44]);
    let public = description.le_keys.as_ref().is_none_or(|k| k.public_identity);
    Config {
        name: description.name.clone(),
        class_of_device: HEADSET,
        pairing: PairingRules { io: IoCapability::NoInputNoOutput, protected: false, bonding: true },
        identity: Identity { address: (!public).then_some(own), key },
    }
}

fn hex(bytes: impl Iterator<Item = u8>) -> String {
    bytes.map(|b| format!("{b:02x}")).collect()
}

impl Headset {
    pub fn new(description: Description, jobs: Sender<Job>) -> Headset {
        Headset {
            earbuds: description.maker.as_ref().map(earbuds::earbuds),
            le_links_to_drop: description.drops_first_le_link,
            description,
            jobs,
            connections: 0,
            pages_refused: 0,
            signalling: BTreeMap::new(),
            media: BTreeMap::new(),
            control: None,
            early: Vec::new(),
            advertising: None,
            made_link_key: None,
            paired: BTreeSet::new(),
        }
    }

    /// Offers the services, and lets others find and connect to them
    pub fn turn_on(&mut self, host: &mut Host) {
        host.allow_switch_and_sniff();
        host.listen(AVDTP);
        host.add_record(AUDIO_SINK_RECORD, records::audio_sink());
        match self.earbuds.as_ref().map(|e| e.place()) {
            Some(Place::Serial { service, handle }) => {
                host.listen_rfcomm(CONTROL_CHANNEL);
                host.add_record(handle, records::serial(service, CONTROL_CHANNEL));
            }
            Some(Place::Unlisted(channel)) => host.listen_rfcomm(channel),
            Some(Place::Channel(psm)) => host.listen(psm),
            Some(Place::OwnChannel(_)) | None => {}
        }
        let own = self.description.device_id.or(self.description.maker.as_ref().map(|m| m.device_id()));
        if let Some(id) = own.filter(|_| !self.description.no_device_id) {
            let protocols = !self.description.device_id_without_protocols;
            host.add_record(DEVICE_ID_RECORD, records::device_id(id, protocols));
        }
        if let Some(pairing) = &self.description.le_pairing {
            host.set_link_keys_over_le(pairing.link_key, pairing.h7);
        }
        if let Some(kind) = self.description.low_energy {
            for service in low_energy::services(kind) {
                host.add_service(service);
            }
            match kind {
                LowEnergy::LeAudio => say("LE GATT: PACS, ASCS and CAS"),
                LowEnergy::Battery => say("LE GATT: Battery Service only"),
                LowEnergy::Announced => {}
            }
            if kind == LowEnergy::Announced {
                self.advertise(host, low_energy::le_audio(&self.description.name));
                say("advertising LE Audio (CAS)");
            } else {
                self.advertise(host, low_energy::plain(&self.description.name));
                say("LE GATT: advertising without LE Audio");
            }
        }
        host.set_visible(true);
    }

    fn advertise(&mut self, host: &mut Host, advertising: Advertising) {
        host.start_advertising(&advertising);
        self.advertising = Some(advertising);
    }

    fn job(&self, job: Job) {
        // Without anyone who does them the program is ending
        let _ = self.jobs.send(job);
    }

    // --- The maker's service

    pub fn has_control(&self) -> bool {
        self.control.is_some()
    }

    /// Lets the earbuds react to something, and does what they want
    fn tell_earbuds(&mut self, host: &mut Host, tell: impl FnOnce(&mut dyn Earbuds, &mut Out)) {
        let Some(earbuds) = &mut self.earbuds else { return };
        let mut out = Out::default();
        tell(earbuds.as_mut(), &mut out);
        out.lines.iter().for_each(|line| say(line));
        for act in out.acts {
            self.act(host, act);
        }
    }

    pub fn act(&mut self, host: &mut Host, act: Act) {
        if let Act::AdvertiseLeAudio = act {
            host.stop_advertising();
            self.advertise(host, low_energy::le_audio(&self.description.name));
            return say("advertising LE Audio (CAS)");
        }
        let Some(ControlChannel { link, channel }) = self.control else { return };
        match act {
            Act::AdvertiseLeAudio => {}
            Act::Send(bytes) => match channel {
                Channel::Stream(stream) => host.write(stream, &bytes),
                Channel::L2cap(channel) => host.send(channel, &bytes),
            },
            Act::SendThenSay(bytes, line) => {
                self.act(host, Act::Send(bytes));
                say(line);
            }
            Act::Disconnect => {
                let ticket = host.disconnect(link, USER_ENDED);
                host.forget(ticket);
            }
            Act::Close => {
                let ticket = match channel {
                    Channel::Stream(stream) => host.close_stream(stream),
                    Channel::L2cap(channel) => host.close_channel(channel),
                };
                host.forget(ticket);
            }
            Act::Wake => self.tell_earbuds(host, |e, out| e.woken(out)),
            Act::After(time, act) => self.job(Job::Later(time, *act)),
            Act::RestartAfter(after) => {
                let who = self.earbuds.as_ref().map_or("", |e| e.name());
                self.job(Job::Restart { after, link, who });
            }
        }
    }

    fn control_opened(&mut self, host: &mut Host, link: u16, channel: Channel) {
        self.control = Some(ControlChannel { link, channel });
        self.tell_earbuds(host, |e, out| e.opened(out));
    }

    fn control_closed(&mut self, host: &mut Host, channel: Channel) -> bool {
        let ours = self.control.take_if(|c| c.channel == channel).is_some();
        if ours {
            self.tell_earbuds(host, |e, out| e.closed(out));
        }
        ours
    }

    /// The channel that they opened themselves
    pub fn own_channel_opened(&mut self, host: &mut Host, link: u16, channel: ChannelId) {
        self.control_opened(host, link, Channel::L2cap(channel));
        for (from, data) in std::mem::take(&mut self.early) {
            if from == channel {
                self.tell_earbuds(host, |e, out| e.data(&data, out));
            }
        }
    }

    // --- A2DP

    /// What is listed now: a setting of the maker's service may change it
    fn endpoints(&self) -> Vec<Endpoint> {
        let description = &self.description;
        let listed = |codec: Codec| {
            let setting = self.earbuds.as_ref().and_then(|e| e.lists(codec));
            setting.unwrap_or_else(|| match &description.codecs {
                Some(codecs) => codecs.contains(&codec),
                None => !matches!(codec, Codec::AptxAd | Codec::Ssc),
            })
        };
        let limited = self.earbuds.as_ref().is_some_and(|e| e.limits_lhdc());
        let unknown = (0..description.unknown_endpoints).map(|_| Endpoint::new(None, codecs::unknown()));
        let known = Codec::ALL.into_iter().filter(|c| listed(*c)).map(|codec| {
            let mut endpoint = Endpoint::new(Some(codec), codecs::capability(codec, description, limited));
            endpoint.taken = description.in_use.contains(&codec);
            endpoint.refuses_dual_channel = description.sbc.refuses_dual_channel;
            endpoint.reports_delay = description.delay_report.is_some();
            endpoint
        });
        unknown.chain(known).collect()
    }

    /// The first channel of a link is for signalling, the next one for media
    fn avdtp_opened(&mut self, host: &mut Host, link: u16, channel: ChannelId) {
        let Some(signalling) = self.signalling.get(&link) else {
            say("AVDTP connection");
            let session = Session::new(self.endpoints(), host.channel_mtu(channel));
            self.signalling.insert(link, Signalling { channel, session });
            return;
        };
        let session = &signalling.session;
        let Some(endpoint) = session.active().map(|i| &session.endpoints[i]) else {
            return say("media channel without an open stream");
        };
        let codec = endpoint.configured_codec().and_then(Codec::of);
        say(&format!("stream: media channel open ({})", codec.map_or("unknown codec", Codec::name)));
        let counts = Counts::new(codec.is_none_or(Codec::has_rtp));
        self.media.insert(channel, Media { link, counts });
    }

    fn on_signal(&mut self, host: &mut Host, link: u16, data: &[u8]) {
        let Some(Signalling { channel, session }) = self.signalling.get_mut(&link) else { return };
        let mut steps = session.on_packet(data);
        let mut reports = Vec::new();
        for step in &steps {
            match step {
                Step::Changed(index, State::Open) if session.endpoints[*index].state == State::Open => {
                    // Once per stream: not when it is suspended
                    let endpoint = &mut session.endpoints[*index];
                    if let Some(delay) = self.description.delay_report
                        && !std::mem::replace(&mut endpoint.delay_reported, true)
                    {
                        say(&format!("delay report: sending {delay:.1} ms"));
                        reports.extend(session.report_delay(*index, (delay * 10.0).round() as u16));
                    }
                }
                Step::Unlisted(index) => {
                    let name = session.endpoints[*index].codec.map_or("unknown codec", Codec::name);
                    say(&format!("stream: another codec than listed by the {name} endpoint"));
                }
                Step::DelayReported(taken) => {
                    say(if *taken { "delay report: taken" } else { "delay report: refused" });
                }
                Step::DualChannelRefused => say("refusing a dual channel SBC configuration"),
                Step::Send(_) | Step::Changed(..) => {}
            }
        }
        steps.extend(reports);
        for step in steps {
            if let Step::Send(packet) = step {
                host.send(*channel, &packet);
            }
        }
    }

    fn channel_closed(&mut self, host: &mut Host, channel: ChannelId) {
        if let Some(media) = self.media.remove(&channel) {
            say(&format!("stream: ended, {}", media.counts));
        } else if !self.control_closed(host, Channel::L2cap(channel)) {
            self.signalling.retain(|_, s| s.channel != channel);
        }
    }

    // --- Links

    fn connected(&mut self, host: &mut Host, link: Link) {
        say(&format!("ACL connection from {}", link.address));
        self.connections += 1;
        self.set_le_keys(host);
        if link.le {
            // The controller stopped advertising
            if self.description.low_energy.is_some() {
                say("LE GATT: LE connection");
            }
            return;
        }
        self.tell_earbuds(host, |e, _| e.linked());
        if let Some(Place::OwnChannel(psm)) = self.earbuds.as_ref().map(|e| e.place()) {
            self.job(Job::OpenChannel { link: link.handle, psm });
        }
        if let Some(reason) = self.le_links_to_drop.take() {
            self.job(Job::DropLeLink { of: link.address, reason });
        }
    }

    fn set_le_keys(&self, host: &mut Host) {
        let Some(keys) = &self.description.le_keys else { return };
        let listed = self.connections >= keys.from_connection;
        host.set_le_keys(match keys.answer {
            _ if !listed => LeKeys::NotListed,
            LeKeyAnswer::Give => LeKeys::Made,
            LeKeyAnswer::Refuse => LeKeys::Refused,
            LeKeyAnswer::Ignore => LeKeys::Ignored,
        });
        let listed = if listed { "listed" } else { "not listed" };
        say(&format!("SMP over BR/EDR {listed} (connection {})", self.connections));
    }

    fn disconnected(&mut self, host: &mut Host, link: Link, reason: u8) {
        say(&format!("link down (0x{reason:02X})"));
        self.paired.remove(&link.handle);
        if !link.le && WRONG_KEY.contains(&reason) {
            say("link key: authentication failed");
        }
        self.signalling.remove(&link.handle);
        // The host closes the channels first; this is for what it did not know
        self.media.retain(|_, m| m.link != link.handle);
        self.control.take_if(|c| c.link == link.handle);
        if link.le {
            if let Some(advertising) = &self.advertising {
                host.start_advertising(advertising);
            }
        } else {
            self.tell_earbuds(host, |e, out| e.unlinked(out));
        }
    }

    /// The new key of a pairing: over LE that may be one for BR/EDR, too
    fn paired(&mut self, host: &mut Host, link: Link) {
        let Some(rules) = &self.description.le_pairing else { return };
        if !link.le {
            self.paired.insert(link.handle);
            return say("classic pairing");
        }
        let made = self.made_link_key.take().map_or("-".into(), |key| hex(key.into_iter()));
        say(&format!("LE pairing: link key {made}"));
        if let Some(text) = &rules.keeps_link_key {
            match u128::from_str_radix(text, 16) {
                Ok(key) if text.len() == 32 => {
                    let device = host.identity_of(link.handle).unwrap_or(link.address);
                    host.set_link_key(device, Some(key.to_be_bytes()));
                }
                _ => say("problem: keeps_link_key is not 32 hex digits"),
            }
        }
    }

    fn encrypted(&self, link: Link) {
        if self.description.le_pairing.is_some() && !link.le && link.encrypted && !self.paired.contains(&link.handle) {
            say("link key: authenticated with the key the sink has");
        }
    }

    fn le_keys_asked(&self) {
        match self.description.le_keys.as_ref().map(|k| k.answer) {
            Some(LeKeyAnswer::Refuse) => say("CTKD: refusing the pairing request"),
            Some(LeKeyAnswer::Ignore) => say(&format!("CTKD: ignoring SMP PDU 0x{PAIRING_REQUEST:02X}")),
            Some(LeKeyAnswer::Give) | None => {}
        }
    }

    /// The keys as they are here, invented ones, for the test to compare with
    /// what BlueCaster keeps. In the order in which they are sent
    fn le_keys_made(host: &Host, device: Address) {
        let long_term_key = host.keys_of(device).and_then(|k| k.long_term_key);
        let key = long_term_key.map_or("-".into(), |k| hex(k.into_iter().rev()));
        let identity = host.identity();
        let own = identity.address.unwrap_or(host.address());
        say(&format!("CTKD: keys LTK {key} IRK {} identity {own}", hex(identity.key.iter().rev().copied())));
    }

    /// A fault of the virtual adapters took effect
    pub fn on_fault(&mut self, kind: &str) {
        match kind {
            "pages_unanswered" => {
                self.pages_refused += 1;
                say(&format!("restarting: page {} not answered (Page Timeout)", self.pages_refused));
            }
            "le_encryption_fails" => {
                let reason = self.description.drops_first_le_link.unwrap_or_default();
                say(&format!("LE GATT: dropping the first LE link (0x{reason:02X})"));
            }
            _ => {}
        }
    }
}

impl Application for Headset {
    fn on_event(&mut self, host: &mut Host, event: Event) {
        match event {
            Event::Connected(link) => self.connected(host, link),
            Event::Disconnected { link, reason } => self.disconnected(host, link, reason),
            Event::ChannelOpened { link, channel, psm: AVDTP } => self.avdtp_opened(host, link.handle, channel),
            Event::ChannelOpened { link, channel, .. } => {
                self.control_opened(host, link.handle, Channel::L2cap(channel));
            }
            Event::ChannelData { channel, data } => {
                if let Some(media) = self.media.get_mut(&channel) {
                    media.counts.add(&data);
                } else if let Some(link) = self.signalling.iter().find(|(_, s)| s.channel == channel).map(|(l, _)| *l) {
                    self.on_signal(host, link, &data);
                } else if self.control.as_ref().is_some_and(|c| c.channel == Channel::L2cap(channel)) {
                    self.tell_earbuds(host, |e, out| e.data(&data, out));
                } else {
                    self.early.push((channel, data));
                }
            }
            Event::ChannelClosed { channel } => self.channel_closed(host, channel),
            Event::StreamOpened { link, stream, .. } => {
                self.control_opened(host, link.handle, Channel::Stream(stream));
            }
            Event::StreamData { stream, data } => {
                if self.control.as_ref().is_some_and(|c| c.channel == Channel::Stream(stream)) {
                    self.tell_earbuds(host, |e, out| e.data(&data, out));
                }
            }
            Event::StreamClosed { stream } => _ = self.control_closed(host, Channel::Stream(stream)),
            Event::LinkKeyMade { key, .. } => self.made_link_key = Some(key),
            Event::Paired(link) => self.paired(host, link),
            Event::EncryptionChanged(link) => self.encrypted(link),
            Event::LeKeysAsked(_) => self.le_keys_asked(),
            Event::LeKeysMade { device, .. } => Headset::le_keys_made(host, device),
            Event::LeKeysFailed { reason, .. } => say(&format!("CTKD: pairing failed 0x{reason:02X}")),
            Event::PairingFailed { reason, .. } => say(&format!("pairing failed: {reason}")),
            Event::Problem(problem) => say(&format!("problem: {problem}")),
            _ => {}
        }
    }

    fn on_lost(&mut self, why: &str) {
        say(why);
    }
}
