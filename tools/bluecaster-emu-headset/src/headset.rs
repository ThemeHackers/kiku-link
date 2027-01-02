//! The headphones on a Bluetooth host: links and channels go to the parts
//! that know what to do with them. What happens is told in lines, which the
//! tests look for.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::Sender;
use std::time::Duration;

use bluecaster_emu_host::runtime::Application;
use bluecaster_emu_host::sdp::Element;
use bluecaster_emu_host::{
    Address, Advertising, ChannelAnswer, ChannelId, ChannelRequest, Config, Event, Host, Identity, IoCapability,
    LeKeys, Link, PairingRules, StreamId, Voice,
};

use crate::avdtp::{self, Answer, Endpoint, Session, State, Step, signal};
use crate::codecs::{self, Codec};
use crate::description::{Description, EndsLink, LeKeyAnswer, LowEnergy, VoiceCodec};
use crate::earbuds::{self, Act, Earbuds, Out, Place};
use crate::hands_free::{self, HandsFree};
use crate::jobs::Job;
use crate::links::{self, OwnJob};
use crate::media::Counts;
use crate::tozo::{self, Tozo};
use crate::voice::{Heard, Microphone};
use crate::{buttons, low_energy, records};

pub const AVDTP: u16 = 0x0019;
const SDP: u16 = 0x0001;
const RFCOMM: u16 = 0x0003;
/// Audio, wearable headset
const HEADSET: u32 = 0x24_0404;
/// The RFCOMM channel of a maker's service
const CONTROL_CHANNEL: u8 = 1;
const HANDS_FREE_CHANNEL: u8 = 2;
const ECHO_CHANNEL: u8 = 3;
const AUDIO_SINK_RECORD: u32 = 0x0001_0001;
const BUTTONS_RECORD: u32 = 0x0001_0004;
const COMMANDED_RECORD: u32 = 0x0001_0005;
const ECHO_RECORD: u32 = 0x0001_0006;
const HANDS_FREE_RECORD: u32 = 0x0001_000C;
const DEVICE_ID_RECORD: u32 = 0x0001_0010;
/// The reasons of a link whose two sides have different keys
const WRONG_KEY: [u8; 2] = [0x05, 0x06];
/// The signal of a pairing request
const PAIRING_REQUEST: u8 = 0x01;

/// A line for the log. All of the program's output is in lines, flushed
pub fn say(line: &str) {
    println!("{line}");
}

/// What became of a turn of the microphone
pub struct Spoken {
    /// The controller had no room
    pub waits: bool,
    /// The time to the next turn
    pub after: Duration,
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
    /// They opened it, not the PC
    own: bool,
    /// The PC's DISCOVER waits until they have set up the stream
    holds_discover: bool,
    /// Of the PC, to their commands
    answers: BTreeMap<u8, Answer>,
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
    /// What they did with links by themselves
    pub(crate) own: links::State,
    /// AVRCP's channel, and the answers to their buttons
    remote_control: Option<ChannelId>,
    pub(crate) button_answers: BTreeMap<u8, buttons::Answer>,
    hands_free: Option<(StreamId, HandsFree)>,
    /// The voice link and what goes over it
    speaking: Option<(u16, Microphone)>,
    heard: Heard,
    reports_voice: bool,
    echo: Option<StreamId>,
    tozo: Tozo,
    /// Of TOZO's service: the commands' handle, and the answers'
    tozo_handles: Option<(u16, u16)>,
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
            own: links::State::default(),
            remote_control: None,
            button_answers: BTreeMap::new(),
            hands_free: None,
            speaking: None,
            heard: Heard::default(),
            reports_voice: false,
            echo: None,
            tozo: Tozo::default(),
            tozo_handles: None,
            made_link_key: None,
            paired: BTreeSet::new(),
        }
    }

    pub fn description(&self) -> &Description {
        &self.description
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
        self.offer_more(host);
        if self.description.hides_name {
            host.set_inquiry_data(&[]);
        }
        if links::asks_about_channels(&self.description.links) {
            host.ask_about_channels();
        }
        self.offer_low_energy(host);
        host.set_visible(true);
        if self.description.links.pages_first.is_some() {
            self.job(Job::Own(OwnJob::PageFirst));
        }
    }

    /// Buttons, hands-free and the echo
    fn offer_more(&self, host: &mut Host) {
        /// Of these tests only
        const ECHO: u128 = 0x5D6A7B8C_0E1F_4A2B_9C3D_4E5F60718293;
        if self.description.buttons.is_some() {
            host.listen(buttons::PSM);
            host.add_record(BUTTONS_RECORD, records::buttons());
            host.add_record(COMMANDED_RECORD, records::commanded());
        }
        if let Some(rules) = self.description.hands_free {
            host.listen_rfcomm(HANDS_FREE_CHANNEL);
            host.add_record(HANDS_FREE_RECORD, records::hands_free(HANDS_FREE_CHANNEL, rules.codec));
            host.take_voice();
            if rules.early {
                host.send_early(HANDS_FREE_CHANNEL, hands_free::first(rules.codec).as_bytes());
            }
        }
        if self.description.echo {
            host.listen_rfcomm(ECHO_CHANNEL);
            host.add_record(ECHO_RECORD, records::serial(Element::LongUuid(ECHO.to_be_bytes()), ECHO_CHANNEL));
        }
    }

    fn offer_low_energy(&mut self, host: &mut Host) {
        match self.description.low_energy {
            Some(LowEnergy::Tozo) => {
                let handles = host.add_service(tozo::service());
                self.tozo_handles = Some((handles[0], handles[1]));
                self.advertise(host, tozo::advertising(host.address()));
                say("TOZO LE: advertising");
            }
            Some(kind) => {
                for service in low_energy::services(kind) {
                    host.add_service(service);
                }
                let what = if kind == LowEnergy::Battery { "Battery Service only" } else { "PACS, ASCS and CAS" };
                say(&format!("LE GATT: {what}"));
                self.advertise(host, low_energy::plain(&self.description.name));
                say("LE GATT: advertising without LE Audio");
            }
            None => {}
        }
        if self.description.advertises_le_audio {
            self.advertise(host, low_energy::le_audio(&self.description.name));
            say("advertising LE Audio (CAS)");
        }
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
            Act::Disconnect => links::end_link(host, link),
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
        for data in self.take_early(channel) {
            self.tell_earbuds(host, |e, out| e.data(&data, out));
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
        if self.signalling.contains_key(&link) {
            return self.media_opened(link, channel);
        }
        let why = match self.description.links.ends_link {
            Some(EndsLink::Replaced) if self.own.replaced.contains(&link) => "the PC replaced our A2DP connection",
            Some(EndsLink::Reopened) if self.own.released.contains(&link) => {
                "the PC's A2DP channel opened again on the link it released"
            }
            _ => {
                let holds_discover = std::mem::take(&mut self.own.resumes_stream);
                return self.signalling_opened(host, link, channel, false, holds_discover);
            }
        };
        say(&format!("ending the link: {why}"));
        links::end_link(host, link);
    }

    fn signalling_opened(&mut self, host: &Host, link: u16, channel: ChannelId, own: bool, holds_discover: bool) {
        say("AVDTP connection");
        let mut session = Session::new(self.endpoints(), host.channel_mtu(channel));
        session.stray_reject = self.description.links.stray_reject;
        self.signalling.insert(link, Signalling { channel, session, own, holds_discover, answers: BTreeMap::new() });
    }

    /// They opened the A2DP connection themselves
    pub fn own_a2dp_opened(&mut self, host: &mut Host, link: u16, channel: ChannelId) {
        self.signalling_opened(host, link, channel, true, false);
        for data in self.take_early(channel) {
            self.on_signal(host, link, &data);
        }
    }

    /// Data of a channel from before they knew what it is for
    fn take_early(&mut self, channel: ChannelId) -> Vec<Vec<u8>> {
        let (ours, others) = std::mem::take(&mut self.early).into_iter().partition(|(from, _)| *from == channel);
        self.early = others;
        let ours: Vec<(ChannelId, Vec<u8>)> = ours;
        ours.into_iter().map(|(_, data)| data).collect()
    }

    /// Sends the PC a command; returns its label
    pub fn ask_pc(&mut self, host: &mut Host, link: u16, signal: u8, parameters: &[u8]) -> Option<u8> {
        let Signalling { channel, session, .. } = self.signalling.get_mut(&link)?;
        let (label, steps) = session.ask(signal, parameters);
        for step in steps {
            if let Step::Send(packet) = step {
                host.send(*channel, &packet);
            }
        }
        Some(label)
    }

    pub fn answer_of_pc(&mut self, link: u16, label: u8) -> Option<Answer> {
        self.signalling.get_mut(&link)?.answers.remove(&label)
    }

    /// The endpoint they list for a codec
    pub fn endpoint_of(&self, link: u16, codec: Codec) -> Option<usize> {
        self.signalling.get(&link)?.session.endpoints.iter().position(|e| e.codec == Some(codec))
    }

    /// The PC took their configuration
    pub fn stream_configured(&mut self, link: u16, index: usize, source: u8, configuration: &[u8]) {
        if let Some(signalling) = self.signalling.get_mut(&link) {
            signalling.session.configured(index, source, configuration);
        }
    }

    pub fn stream_opened(&mut self, link: u16, index: usize) {
        if let Some(signalling) = self.signalling.get_mut(&link) {
            signalling.session.opened(index);
        }
    }

    pub fn media_opened(&mut self, link: u16, channel: ChannelId) {
        let Some(signalling) = self.signalling.get(&link) else { return };
        let session = &signalling.session;
        let Some(endpoint) = session.active().map(|i| &session.endpoints[i]) else {
            return say("media channel without an open stream");
        };
        let codec = endpoint.configured_codec().and_then(Codec::of);
        say(&format!("stream: media channel open ({})", codec.map_or("unknown codec", Codec::name)));
        let mut counts = Counts::new(codec.is_none_or(Codec::has_rtp));
        for data in self.take_early(channel) {
            counts.add(&data);
        }
        self.media.insert(channel, Media { link, counts });
    }

    pub fn on_signal(&mut self, host: &mut Host, link: u16, data: &[u8]) {
        let Some(signalling) = self.signalling.get_mut(&link) else { return };
        if signalling.holds_discover && avdtp::is_discover(data) {
            signalling.holds_discover = false;
            return self.job(Job::Own(OwnJob::OpenStreamThenAnswer { link, discover: data.to_vec() }));
        }
        let Signalling { channel, session, own, answers, .. } = signalling;
        let (own, channel) = (*own, *channel);
        let mut steps = session.on_packet(data);
        let (mut reports, mut taken) = (Vec::new(), None);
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
                Step::Changed(index, State::Configured) => {
                    let endpoint = &session.endpoints[*index];
                    let codec = endpoint.codec.or(endpoint.configured_codec().and_then(Codec::of));
                    self.own.last_stream = codec.map(|codec| (codec, endpoint.configuration().to_vec()));
                }
                Step::DelayReported(true) => {
                    let delay = self.description.delay_report.unwrap_or_default();
                    say(&format!("delay report sent ({delay:.1} ms)"));
                }
                Step::DelayReported(false) => say("delay report: refused"),
                Step::DualChannelRefused => say("refusing a dual channel SBC configuration"),
                Step::Answered(label, answer) => _ = answers.insert(*label, answer.clone()),
                Step::Taken(signal) => taken = Some(*signal),
                Step::StrayReject => say("stray reject: REJECT DISCOVER before the OPEN accept"),
                Step::Send(_) | Step::Changed(..) => {}
            }
        }
        steps.extend(reports);
        for step in steps {
            if let Step::Send(packet) = step {
                host.send(channel, &packet);
            }
        }
        if let Some(signal) = taken {
            self.command_taken(host, link, own, signal);
        }
    }

    /// They did what the PC asked for
    fn command_taken(&mut self, host: &mut Host, link: u16, own: bool, signal: u8) {
        let rules = &self.description.links;
        match signal {
            signal::GET_CAPABILITIES | signal::GET_ALL_CAPABILITIES => {
                let first = own && rules.opens_a2dp_during_sdp.is_some();
                if first && !std::mem::replace(&mut self.own.told_capabilities, true) {
                    self.job(Job::Own(OwnJob::ConfirmClose));
                }
            }
            signal::SUSPEND => {
                if let Some(time) = rules.hangs_after_suspend
                    && !std::mem::replace(&mut self.own.hung, true)
                {
                    say(&format!("SUSPEND accepted: hanging for {time} s"));
                    // The adapter hangs a little later, and the PC may be quicker
                    host.ignore_data(link);
                    self.job(Job::Own(OwnJob::Hang { link }));
                }
            }
            _ => {}
        }
    }

    /// Whether and how the PC gets a channel
    fn channel_requested(&mut self, host: &mut Host, request: ChannelRequest) {
        const NO_RESOURCES: u16 = 4;
        let ChannelRequest { link, psm, .. } = request;
        let rules = &self.description.links;
        let encrypted = host.link(link).is_some_and(|l| l.encrypted);
        if rules.ignores_channels_until_encrypted && !encrypted {
            return say(&format!("L2CAP request for PSM 0x{psm:04X} ignored: link not encrypted"));
        }
        if psm == AVDTP && rules.ends_link == Some(EndsLink::Reopening) && self.own.released.contains(&link) {
            say("ending the link: the PC opened A2DP again on the link it released");
            return links::end_link(host, link);
        }
        if let Some(after) = rules.refuses_a2dp_then_opens
            && psm == AVDTP
            && !self.own.refuses_no_more
        {
            say("the PC's A2DP connection refused");
            host.answer_channel(request, ChannelAnswer::Refuse(NO_RESOURCES));
            if !std::mem::replace(&mut self.own.opens_after_refusal, true) {
                self.job(Job::Own(OwnJob::OpenA2dp { link, after: links::seconds(after) }));
            }
            return;
        }
        if rules.leaves_first_channel_unconfigured && !std::mem::replace(&mut self.own.left_unconfigured, true) {
            say(&format!("L2CAP channel for PSM 0x{psm:04X} accepted and left unconfigured"));
            return host.answer_channel(request, ChannelAnswer::LeaveUnconfigured);
        }
        host.answer_channel(request, ChannelAnswer::Accept);
    }

    /// The PC's first SDP request was answered: they open A2DP at once
    fn searched(&mut self, host: &mut Host, link: Link) {
        if self.description.links.opens_a2dp_during_sdp.is_some() && !std::mem::replace(&mut self.own.searched, true) {
            host.hold_next_close(SDP);
            self.job(Job::Own(OwnJob::OpenA2dp { link: link.handle, after: Duration::ZERO }));
        }
    }

    fn encryption_changed(&mut self, host: &mut Host, link: Link) {
        if !link.encrypted || link.le {
            return;
        }
        if std::mem::take(&mut self.own.encryption_collided) {
            say("the sink encrypted the link itself");
            self.own.encrypted_itself = true;
        }
        if self.description.links.opens_rfcomm_on_encryption && self.own.rfcomm_opened.insert(link.handle) {
            let ticket = host.open_channel(link.handle, RFCOMM);
            self.job(Job::Own(OwnJob::AwaitRfcomm(ticket)));
        }
    }

    // --- Buttons, hands-free, echo and TOZO

    fn on_remote_control(&mut self, host: &mut Host, channel: ChannelId, data: &[u8]) {
        match buttons::read(data) {
            buttons::Message::Answer(label, answer) => _ = self.button_answers.insert(label, answer),
            buttons::Message::Command(answer) => host.send(channel, &answer),
            buttons::Message::Told(..) | buttons::Message::Other => {}
        }
    }

    fn stream_opened_by_pc(&mut self, host: &mut Host, link: u16, stream: StreamId, channel: u8) {
        match (channel, self.description.hands_free) {
            (HANDS_FREE_CHANNEL, Some(rules)) => {
                say("HFP: service level connection starting");
                if !rules.early {
                    host.write(stream, hands_free::first(rules.codec).as_bytes());
                }
                self.hands_free = Some((stream, HandsFree::new(rules.codec)));
            }
            (ECHO_CHANNEL, _) if self.description.echo => {
                say("echo: channel open");
                self.echo = Some(stream);
            }
            _ => self.control_opened(host, link, Channel::Stream(stream)),
        }
    }

    fn on_stream_data(&mut self, host: &mut Host, stream: StreamId, data: &[u8]) {
        if self.echo == Some(stream) {
            say(&format!("echo: {} bytes", data.len()));
            host.write(stream, data);
        } else if let Some((_, hands_free)) = self.hands_free.as_mut().filter(|(s, _)| *s == stream) {
            let out = hands_free.data(data);
            out.lines.iter().for_each(|line| say(line));
            if let Some(command) = out.send {
                host.write(stream, command.as_bytes());
            }
            self.heard.codec = out.codec.unwrap_or(self.heard.codec);
        } else if self.control.as_ref().is_some_and(|c| c.channel == Channel::Stream(stream)) {
            self.tell_earbuds(host, |e, out| e.data(data, out));
        }
    }

    // --- Voice

    fn voice_asked(&mut self, host: &mut Host, link: Link, extended: bool) {
        say(&format!("HFP: audio connection request (link type {})", if extended { 2 } else { 0 }));
        let cvsd = self.heard.codec == VoiceCodec::Cvsd;
        host.accept_voice(link.address, if cvsd { Voice::Cvsd } else { Voice::Transparent });
    }

    fn voice_up(&mut self, voice: u16, air_mode: u8) {
        let codec = self.heard.codec;
        say(&format!("HFP: audio connection up, SCO 0x{voice:04X}, codec {}, air mode {air_mode}", codec.name()));
        self.heard.link_up();
        let speaks = self.description.hands_free.is_some_and(|rules| rules.speech);
        let microphone = if speaks { Microphone::speaking(codec) } else { Microphone::new(codec) };
        self.speaking = Some((voice, microphone));
        self.job(Job::Speak { voice });
        if !std::mem::replace(&mut self.reports_voice, true) {
            self.job(Job::ReportVoice);
        }
    }

    fn voice_down(&mut self, voice: u16) {
        self.speaking.take_if(|(v, _)| *v == voice);
        say("HFP: audio connection down");
        self.report_voice();
    }

    pub fn report_voice(&self) {
        say(&self.heard.to_string());
    }

    /// Sends the next packet of the microphone. None: the link is down
    pub fn speak(&mut self, host: &mut Host, voice: u16) -> Option<Spoken> {
        let (_, microphone) = self.speaking.as_mut().filter(|(v, _)| *v == voice)?;
        let waits = !host.takes_more_voice();
        if waits {
            self.heard.waits += 1;
        } else {
            host.send_voice(voice, &microphone.packet());
            self.heard.sent += 1;
        }
        Some(Spoken { waits, after: microphone.period() })
    }

    fn stream_closed(&mut self, host: &mut Host, stream: StreamId) {
        if self.echo.take_if(|s| *s == stream).is_some() {
            say("echo: channel closed");
        } else if self.hands_free.take_if(|(s, _)| *s == stream).is_none() {
            self.control_closed(host, Channel::Stream(stream));
        }
    }

    fn on_written(&mut self, host: &mut Host, link: Link, handle: u16, value: &[u8]) {
        let Some((commands, answers)) = self.tozo_handles.filter(|(commands, _)| *commands == handle) else { return };
        debug_assert_eq!(commands, handle);
        let out = self.tozo.written(value);
        out.lines.iter().for_each(|line| say(line));
        if let Some(answer) = out.answer {
            host.notify(link.handle, answers, &answer);
        }
        if let Some(mode) = out.mode {
            self.job(Job::Own(OwnJob::TozoMode(mode)));
        }
        if out.drops_link {
            links::end_link(host, link.handle);
        }
    }

    fn on_subscribed(&mut self, host: &mut Host, link: Link, handle: u16) {
        if self.tozo_handles.is_some_and(|(_, answers)| answers == handle) {
            say("TOZO LE: answers subscribed");
            for told in self.tozo.burst() {
                host.notify(link.handle, handle, &told);
            }
        }
    }

    pub fn set_tozo_mode(&mut self, mode: u8) {
        say(&self.tozo.set_mode(mode));
    }

    fn channel_closed(&mut self, host: &mut Host, channel: ChannelId) {
        if let Some(media) = self.media.remove(&channel) {
            say(&format!("stream: ended, {}", media.counts));
        } else if self.remote_control.take_if(|c| *c == channel).is_none()
            && !self.control_closed(host, Channel::L2cap(channel))
            && let Some(link) = self.link_of_signalling(channel)
            && let Some(signalling) = self.signalling.remove(&link)
        {
            if signalling.own {
                say("A2DP closed");
                self.own.replaced.insert(link);
            } else {
                self.own.released.insert(link);
            }
        }
    }

    fn link_of_signalling(&self, channel: ChannelId) -> Option<u16> {
        self.signalling.iter().find(|(_, s)| s.channel == channel).map(|(link, _)| *link)
    }

    // --- Links

    fn connected(&mut self, host: &mut Host, link: Link) {
        say(&format!("ACL connection from {}", link.address));
        self.connections += 1;
        self.set_le_keys(host);
        if link.le {
            // The controller stopped advertising
            match self.description.low_energy {
                Some(LowEnergy::Tozo) => say("TOZO LE: connected"),
                Some(_) => say("LE GATT: LE connection"),
                None => {}
            }
            return;
        }
        if self.description.links.turns_off_after.is_some() && !std::mem::replace(&mut self.own.turned_off, true) {
            self.job(Job::Own(OwnJob::TurnOffAndOn { link: link.handle }));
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
        self.own.forget(link.handle);
        // The host closes the channels first; this is for what it did not know
        self.media.retain(|_, m| m.link != link.handle);
        self.control.take_if(|c| c.link == link.handle);
        if link.le {
            if self.tozo_handles.is_some() {
                say(&format!("TOZO LE: disconnected (0x{reason:02X})"));
            }
            if let Some(advertising) = &self.advertising {
                host.start_advertising(advertising);
            }
        } else {
            if self.description.links.forgets_the_pc {
                host.set_link_key(link.address, None);
            }
            self.tell_earbuds(host, |e, out| e.unlinked(out));
            if self.description.links.pages_after_disconnect.is_some()
                && !std::mem::replace(&mut self.own.paged_back, true)
            {
                self.job(Job::Own(OwnJob::PageBack));
            }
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
    pub fn on_fault(&mut self, kind: &str, rule: u64) {
        match kind {
            "refused" if self.own.crossing == Some(rule) => self.job(Job::Own(OwnJob::PageCrossing)),
            "no_outcome" => say("role switch: accepted, never answered"),
            "authentication_collision" => say("authentication on the link the sink opened: collision (0x2A)"),
            "encryption_collision" => {
                say("encryption of the link the sink opened: collision (0x2A)");
                self.own.encryption_collided = true;
            }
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
            Event::ChannelOpened { channel, psm: buttons::PSM, .. } => {
                say("AVRCP opened");
                self.remote_control = Some(channel);
                self.job(Job::Own(OwnJob::PressButtons { channel }));
            }
            Event::ChannelOpened { link, channel, .. } => {
                self.control_opened(host, link.handle, Channel::L2cap(channel));
            }
            Event::ChannelData { channel, data } => {
                if let Some(media) = self.media.get_mut(&channel) {
                    media.counts.add(&data);
                } else if let Some(link) = self.link_of_signalling(channel) {
                    self.on_signal(host, link, &data);
                } else if self.remote_control == Some(channel) {
                    self.on_remote_control(host, channel, &data);
                } else if self.control.as_ref().is_some_and(|c| c.channel == Channel::L2cap(channel)) {
                    self.tell_earbuds(host, |e, out| e.data(&data, out));
                } else {
                    self.early.push((channel, data));
                }
            }
            Event::ChannelClosed { channel } => self.channel_closed(host, channel),
            Event::ChannelRequested(request) => self.channel_requested(host, request),
            Event::CloseHeld(request) => self.own.held_close = Some(request),
            Event::Searched(link) => self.searched(host, link),
            Event::EncryptionChanged(link) => {
                self.encrypted(link);
                self.encryption_changed(host, link);
            }
            Event::StreamOpened { link, stream, channel } => {
                self.stream_opened_by_pc(host, link.handle, stream, channel);
            }
            Event::EarlySent { credits, had, .. } => {
                let command = hands_free::first(self.description.hands_free.unwrap_or_default().codec);
                say(&format!("HFP: {} sent with {credits} credits, {had} credits from the AG", command.trim()));
            }
            Event::StreamData { stream, data } => self.on_stream_data(host, stream, &data),
            Event::StreamClosed { stream } => self.stream_closed(host, stream),
            Event::VoiceAsked { link, extended } => self.voice_asked(host, link, extended),
            Event::VoiceUp { voice, air_mode, .. } => self.voice_up(voice, air_mode),
            Event::VoiceFailed { reason, .. } => say(&format!("HFP: audio connection failed (0x{reason:02X})")),
            Event::VoiceDown { voice, .. } => self.voice_down(voice),
            Event::VoiceData { status, data, .. } => self.heard.add(status, &data),
            Event::Written { link, handle, value } => self.on_written(host, link, handle, &value),
            Event::Subscribed { link, handle, on: true } => self.on_subscribed(host, link, handle),
            Event::LinkKeyMade { key, .. } => self.made_link_key = Some(key),
            Event::Paired(link) => self.paired(host, link),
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
