//! The voice link (HFP 1.9), this side as the audio gateway: the service
//! level connection beside the stream's, which also tells the battery level,
//! and the audio connection over SCO or eSCO.
//!
//! It goes to the headphones of the stream, one at a time. Their payloads
//! pass through as they are: the codec is the caller's business.

mod ag;

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::hci::{Command, LinkType, ScoHeader, SyncLink, SyncParams, packet_type as ty, status};
use bt_proto::hfp::{AUDIO_GATEWAY, GENERIC_AUDIO, HANDS_FREE, codec};
use bt_proto::sdp::{Element, Record, attribute, uuid};

use crate::Time;
use crate::a2dp::Core;
use crate::app::App;
use crate::channels::{AppEvent, End, Target};
use crate::sdp::QueryError;
use ag::Ag;

/// Numbers of the channels and queries that are HFP's, not the
/// application's: from here on
pub const FIRST_ID: u32 = 0xFFFF_0000;
/// ... those the headphones open
pub const FIRST_SERVED_ID: u32 = 0xFFFF_8000;
/// The RFCOMM server channel for them
pub const CHANNEL: u8 = 1;

/// The commands of a service level connection
const SETUP_TIMEOUT: Duration = Duration::from_secs(10);
/// The headphones take a codec
const OFFER_TIMEOUT: Duration = Duration::from_secs(5);
/// They get the answer to that before the audio connection: a command
/// overtakes data on its way to the controller, and headphones that see the
/// connection first take it for one with CVSD
const ANSWER_TIMEOUT: Duration = Duration::from_millis(200);
/// One try of an audio connection. The controller gives up before.
const AUDIO_TIMEOUT: Duration = Duration::from_secs(10);
/// ... and its end
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// How old the service level connection is before an audio connection is
/// asked for, and how long the headphones have sent no command: they have a
/// lot to say at first, and some mix the codec up with it
const SETTLE: Duration = Duration::from_millis(1000);
const QUIET: Duration = Duration::from_millis(500);

/// Packets ahead in the controller
const AHEAD: u16 = 4;
/// The most data of a packet: what one eSCO packet carries in 7.5 ms
const MAX_PACKET: u8 = 60;

/// 16-bit samples, which the controller encodes
const VOICE_CVSD: u16 = 0x0060;
/// The codec's own frames, in bytes: over USB the sample size decides how
/// much room the voice link gets there
const VOICE_TRANSPARENT: u16 = 0x0043;

/// What a USB transport takes at a time, 3 ms: 16-bit samples, and a codec's
/// frames
const USB_CVSD: u8 = 48;
const USB_WIDE: u8 = 24;

/// The status of [`HfpEvent::AudioFailed`] when no data can go over the
/// audio connection. No HCI status.
pub const NO_SCO_PATH: u8 = 0xFF;

/// How the transport carries SCO data
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScoPath {
    /// Like other data, into the controller's buffers
    #[default]
    Buffers,
    /// Over USB's isochronous pipes, 3 ms a packet. The transport says when
    /// it takes the next one.
    Isochronous,
    /// Not at all
    None,
}

const EV3_AND_2EV3: u16 = ty::EV3 | ty::NO_3EV3 | ty::NO_2EV5 | ty::NO_3EV5;

const fn cvsd(max_latency: u16, retransmission: u8, packet_types: u16) -> SyncParams {
    SyncParams { max_latency, voice_setting: VOICE_CVSD, retransmission, packet_types }
}

const fn transparent(max_latency: u16, retransmission: u8, packet_types: u16) -> SyncParams {
    SyncParams { max_latency, voice_setting: VOICE_TRANSPARENT, retransmission, packet_types }
}

/// The parameter sets of HFP 5.7, best first: S4, S3, S1, then plain SCO
const CVSD_SETS: [SyncParams; 4] = [
    cvsd(12, 2, EV3_AND_2EV3),
    cvsd(10, 1, EV3_AND_2EV3),
    cvsd(7, 1, ty::EV3 | ty::NO_EDR),
    cvsd(0xFFFF, 0xFF, ty::HV1 | ty::HV3 | ty::NO_EDR),
];
/// T2, T1
const WIDE_SETS: [SyncParams; 2] = [transparent(13, 2, EV3_AND_2EV3), transparent(8, 2, ty::EV3 | ty::NO_EDR)];
/// For an audio connection of the headphones: they choose
const TAKEN_SCO: SyncParams = cvsd(0xFFFF, 0xFF, ty::HV1 | ty::HV3 | ty::NO_EDR);
const TAKEN_ESCO: SyncParams = cvsd(0xFFFF, 0xFF, ty::EV3 | ty::EV4 | ty::EV5);

/// The record of the audio gateway (HFP 1.9, 6.3)
pub fn record(handle: u32, voice: bool) -> Record {
    // Wide band speech, super wide band speech
    const WIDE: u16 = 1 << 5 | 1 << 8;
    let uuid = Element::Uuid;
    let list = Element::Sequence;
    let rfcomm = list(vec![uuid(uuid::RFCOMM), Element::U8(CHANNEL)]);
    Record(vec![
        (attribute::SERVICE_RECORD_HANDLE, Element::U32(handle)),
        (attribute::SERVICE_CLASS_ID_LIST, list(vec![uuid(AUDIO_GATEWAY), uuid(GENERIC_AUDIO)])),
        (attribute::PROTOCOL_DESCRIPTOR_LIST, list(vec![list(vec![uuid(uuid::L2CAP)]), rfcomm])),
        (attribute::BROWSE_GROUP_LIST, list(vec![uuid(uuid::PUBLIC_BROWSE_ROOT)])),
        (attribute::PROFILE_DESCRIPTOR_LIST, list(vec![list(vec![uuid(HANDS_FREE), Element::U16(0x0109)])])),
        // There are no calls to reject
        (attribute::NETWORK, Element::U8(0)),
        (attribute::SUPPORTED_FEATURES, Element::U16(if voice { WIDE } else { 0 })),
    ])
}

/// Why an audio connection cannot be asked for now
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// There is no service level connection
    NotConnected,
    /// There is an audio connection, or one is being made
    Busy,
    /// The headphones are not ready for it yet: soon
    Settling,
    /// The controller or the transport carries no voice
    NoPath,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HfpEvent {
    /// The service level connection is being opened
    Opening,
    /// It is up, to headphones with these codecs
    Up {
        codecs: Vec<u8>,
    },
    /// It did not come up; `refused`: by the headphones, which may have one
    /// to another device
    Failed {
        status: u8,
        refused: bool,
    },
    Released,
    /// In percent
    Battery(u8),
    /// From 0 to 9
    AppleBattery(u8),
    /// What the headphones play the voice link at, 0 to 15
    SpeakerGain(u8),
    MicrophoneGain(u8),
    /// The audio connection is up: its packets hold up to `packet_len` bytes
    AudioUp {
        codec: u8,
        handle: u16,
        link: SyncLink,
        packet_types: u16,
        voice_setting: u16,
        packet_len: usize,
    },
    /// HCI status, or [`NO_SCO_PATH`]
    AudioFailed(u8),
    AudioReleased,
}

#[derive(Debug)]
pub enum Output {
    Command(Command),
    Event { addr: BdAddr, event: HfpEvent },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Its service is looked up
    Query,
    /// The RFCOMM channel opens
    Opening,
    /// AT commands
    Setup {
        deadline: Time,
    },
    Up,
}

#[derive(Debug, PartialEq, Eq)]
enum Audio {
    None,
    /// The headphones were offered a codec
    Offered {
        deadline: Time,
    },
    /// They took it, the answer is on its way
    Agreed {
        codec: u8,
        deadline: Time,
    },
    Connecting {
        codec: u8,
        params: SyncParams,
        /// The parameter sets not tried yet
        left: &'static [SyncParams],
        deadline: Time,
        /// It was given up meanwhile
        unwanted: bool,
    },
    /// No link for the codec came up: CVSD is offered instead
    Fallback {
        at: Time,
    },
    Up {
        handle: u16,
        packet_len: usize,
        /// Packets the controller has and has not sent
        waiting: u16,
        /// Without flow control: packets due for those received
        due: u16,
    },
    Closing {
        handle: u16,
        deadline: Time,
        /// It is closed because no data goes over it
        failed: Option<u8>,
    },
}

impl Audio {
    /// What the application is told once it is closed
    fn end(&self) -> HfpEvent {
        match self {
            Audio::Closing { failed: Some(status), .. } => HfpEvent::AudioFailed(*status),
            _ => HfpEvent::AudioReleased,
        }
    }
}

#[derive(Debug)]
struct Peer {
    id: u32,
    addr: BdAddr,
    handle: u16,
    state: State,
    ag: Ag,
    since: Time,
    last_command: Time,
    /// The best codec to be offered
    max_codec: u8,
    audio: Audio,
}

#[derive(Debug, Default)]
pub struct Hfp {
    /// Service level connections are wanted at all
    on: bool,
    /// ... and audio connections
    voice: bool,
    path: ScoPath,
    /// The controller's buffers for it
    sco_len: u8,
    sco_packets: u16,
    /// The controller has what codecs other than CVSD take
    wide: bool,
    /// It counts SCO packets as completed
    counted: bool,
    peer: Option<Peer>,
    next_id: u32,
    out: VecDeque<Output>,
}

impl Hfp {
    pub fn new(on: bool, voice: bool) -> Hfp {
        Hfp { on: on || voice, voice, ..Hfp::default() }
    }

    /// How the transport carries SCO data; into buffers unless told
    pub fn set_path(&mut self, path: ScoPath) {
        self.path = path;
    }

    /// The controller is set up
    pub fn on_ready(&mut self, sco_len: u8, sco_packets: u16, wide: bool) {
        (self.sco_len, self.sco_packets, self.wide) = (sco_len, sco_packets, wide);
        // Over USB the pace is the transport's
        if self.voice && self.has_path() && self.path == ScoPath::Buffers {
            self.command(Command::WriteSynchronousFlowControlEnable { on: true });
        }
    }

    fn has_path(&self) -> bool {
        self.packet_len(codec::MSBC).is_some()
    }

    /// The data of one packet; None: the controller or the transport cannot
    /// carry the codec
    fn packet_len(&self, codec: u8) -> Option<usize> {
        let len = match self.path {
            ScoPath::Buffers => self.sco_len.min(MAX_PACKET),
            ScoPath::Isochronous if codec == codec::CVSD => USB_CVSD,
            ScoPath::Isochronous => USB_WIDE,
            ScoPath::None => return None,
        };
        // Those counted for USB say nothing: some controllers have 0
        let fits = self.sco_len >= len.max(1) && (self.sco_packets > 0 || self.path == ScoPath::Isochronous);
        fits.then_some(len.into())
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    pub fn is_idle(&self) -> bool {
        self.out.is_empty()
    }

    fn command(&mut self, c: Command) {
        self.out.push_back(Output::Command(c));
    }

    fn tell(&mut self, addr: BdAddr, event: HfpEvent) {
        self.out.push_back(Output::Event { addr, event });
    }

    /// Opens the service level connection to the headphones of a link, if it
    /// is wanted and there is none
    pub fn connect(&mut self, now: Time, core: &mut Core, app: &mut App, addr: BdAddr) {
        let Some(handle) = core.links.handle(addr).filter(|_| self.on && self.peer.is_none()) else { return };
        let id = FIRST_ID | self.next_id;
        self.next_id = (self.next_id + 1) & 0x7FFF;
        self.begin(now, id, addr, handle, State::Query);
        let protocols = (attribute::PROTOCOL_DESCRIPTOR_LIST, attribute::PROTOCOL_DESCRIPTOR_LIST);
        app.query(now, core, id, addr, HANDS_FREE, vec![protocols]);
    }

    fn begin(&mut self, now: Time, id: u32, addr: BdAddr, handle: u16, state: State) {
        self.peer = Some(Peer {
            id,
            addr,
            handle,
            state,
            ag: Ag::new(self.voice && self.wide && self.has_path()),
            since: now,
            last_command: now,
            max_codec: codec::LC3_SWB,
            audio: Audio::None,
        });
        self.tell(addr, HfpEvent::Opening);
    }

    /// The headphones open the service level connection themselves. One of
    /// this side's is given up for it, unless its channel opens already.
    fn accepted(&mut self, now: Time, core: &mut Core, app: &mut App, id: u32, handle: u16) {
        let free = self.peer.as_ref().is_none_or(|p| p.handle == handle && p.state == State::Query);
        match core.links.addr(handle).filter(|_| self.on && free) {
            Some(addr) => self.begin(now, id, addr, handle, State::Opening),
            None => {
                app.close(now, core, id);
            }
        }
    }

    /// The answer to the query of [`Hfp::connect`]
    pub fn on_records(
        &mut self,
        now: Time,
        core: &mut Core,
        app: &mut App,
        id: u32,
        result: &Result<Vec<Record>, QueryError>,
    ) {
        let Some(p) = self.peer.as_mut().filter(|p| p.id == id && p.state == State::Query) else { return };
        let channel = match result {
            Ok(records) => records
                .iter()
                .find_map(|r| r.protocol_parameter(&uuid::RFCOMM))
                .and_then(|c| u8::try_from(c).ok())
                .ok_or(status::UNSUPPORTED_REMOTE_FEATURE),
            Err(_) => Err(status::UNSPECIFIED_ERROR),
        };
        match channel {
            Ok(channel) => {
                p.state = State::Opening;
                app.open(now, core, id, p.addr, Target::Rfcomm(channel));
            }
            Err(status) => self.failed(status, false),
        }
    }

    fn failed(&mut self, status: u8, refused: bool) {
        if let Some(p) = self.peer.take() {
            self.tell(p.addr, HfpEvent::Failed { status, refused });
        }
    }

    pub fn on_channel(&mut self, now: Time, core: &mut Core, app: &mut App, event: AppEvent) {
        match event {
            AppEvent::Accepted { id, handle } => self.accepted(now, core, app, id, handle),
            AppEvent::Open { id, .. } => {
                if let Some(p) = self.peer.as_mut().filter(|p| p.id == id) {
                    p.state = State::Setup { deadline: now + SETUP_TIMEOUT };
                }
            }
            AppEvent::Data { id, data } => {
                let Some(p) = self.peer.as_mut().filter(|p| p.id == id) else { return };
                if p.ag.on_data(&data) {
                    p.last_command = now;
                }
                self.run(now, core, app);
            }
            AppEvent::Closed { id, end } => {
                if self.peer.as_ref().is_some_and(|p| p.id == id) {
                    self.on_closed(end);
                }
            }
            AppEvent::Incoming { .. } => {}
        }
    }

    fn on_closed(&mut self, end: End) {
        if self.peer.as_ref().is_some_and(|p| p.state == State::Up) {
            return self.gone();
        }
        let refused = matches!(end, End::Declined | End::Refused(_));
        self.failed(if refused { status::REJECTED_LIMITED_RESOURCES } else { status::CONNECTION_TIMEOUT }, refused);
    }

    /// The service level connection is not there any more, its audio
    /// connection ends with it
    fn gone(&mut self) {
        let Some(p) = self.peer.take() else { return };
        if let Audio::Up { handle, .. } = p.audio {
            self.command(Command::Disconnect { handle, reason: status::REMOTE_USER_TERMINATED });
        }
        // One still being made is closed as it comes up
        if p.audio != Audio::None {
            self.tell(p.addr, p.audio.end());
        }
        if p.state == State::Up {
            self.tell(p.addr, HfpEvent::Released);
        }
    }

    /// Closes the connection to a device
    pub fn close(&mut self, now: Time, core: &mut Core, app: &mut App, addr: BdAddr) {
        if let Some(id) = self.peer.as_ref().filter(|p| p.addr == addr).map(|p| p.id) {
            self.gone();
            app.close(now, core, id);
        }
    }

    pub fn on_link_down(&mut self, handle: u16) {
        if self.peer.as_ref().is_some_and(|p| p.handle == handle) {
            // Its audio connection is down as well
            if let Some(p) = &mut self.peer
                && let Audio::Up { handle, .. } = p.audio
            {
                p.audio = Audio::Closing { handle, deadline: Time::ZERO, failed: None };
            }
            if self.peer.as_ref().is_some_and(|p| p.state == State::Up) {
                self.gone();
            } else {
                self.failed(status::CONNECTION_TIMEOUT, false);
            }
        }
    }

    /// Hands on what the commands of the headphones led to
    fn run(&mut self, now: Time, core: &mut Core, app: &mut App) {
        while let Some(p) = self.peer.as_mut()
            && let Some(o) = p.ag.next_output()
        {
            let addr = p.addr;
            match o {
                ag::Output::Send(data) => {
                    // One that takes nothing any more is closed by RFCOMM
                    let _ = app.send(core, p.id, &data);
                }
                ag::Output::Up => {
                    p.state = State::Up;
                    p.since = now;
                    let codecs = p.ag.codecs().to_vec();
                    self.tell(addr, HfpEvent::Up { codecs });
                }
                ag::Output::Battery(v) => self.tell(addr, HfpEvent::Battery(v)),
                ag::Output::AppleBattery(v) => self.tell(addr, HfpEvent::AppleBattery(v)),
                ag::Output::SpeakerGain(v) => self.tell(addr, HfpEvent::SpeakerGain(v)),
                ag::Output::MicrophoneGain(v) => self.tell(addr, HfpEvent::MicrophoneGain(v)),
                ag::Output::OpenAudio if p.audio == Audio::None => self.offer(now),
                ag::Output::OpenAudio => {}
                ag::Output::Agreed(codec) => {
                    if matches!(p.audio, Audio::Offered { .. }) {
                        p.audio = Audio::Agreed { codec, deadline: now + ANSWER_TIMEOUT };
                    }
                }
                ag::Output::CodecsChanged => self.offer(now),
            }
        }
    }

    // ---- the audio connection ----

    /// Whether [`Hfp::start_audio`] would open one now
    pub fn check_audio(&self, now: Time) -> Result<(), Refusal> {
        if !self.voice || !self.has_path() {
            return Err(Refusal::NoPath);
        }
        let Some(p) = self.peer.as_ref().filter(|p| p.state == State::Up) else {
            return Err(Refusal::NotConnected);
        };
        if p.audio != Audio::None {
            Err(Refusal::Busy)
        } else if now < p.since + SETTLE || now < p.last_command + QUIET {
            Err(Refusal::Settling)
        } else {
            Ok(())
        }
    }

    /// Opens the audio connection with the best codec both sides have, up to
    /// `max_codec`: [`HfpEvent::AudioUp`] or [`HfpEvent::AudioFailed`]
    /// follows
    pub fn start_audio(
        &mut self,
        now: Time,
        core: &mut Core,
        app: &mut App,
        max_codec: Option<u8>,
    ) -> Result<(), Refusal> {
        self.check_audio(now)?;
        if let Some(p) = &mut self.peer {
            p.max_codec = max_codec.unwrap_or(codec::LC3_SWB);
        }
        self.offer(now);
        self.run(now, core, app);
        Ok(())
    }

    fn offer(&mut self, now: Time) {
        let Some(p) = &mut self.peer else { return };
        if !p.ag.negotiates() {
            return self.connect_audio(now, codec::CVSD);
        }
        let known = |c: &u8| *c <= p.max_codec && *c <= codec::LC3_SWB;
        let best = p.ag.codecs().iter().copied().filter(known).max().unwrap_or(codec::CVSD);
        p.ag.offer(best);
        p.audio = Audio::Offered { deadline: now + OFFER_TIMEOUT };
    }

    /// The link whose data has to be sent before the audio connection is
    /// made: [`Hfp::on_all_sent`] then
    pub fn waits_for_data(&self) -> Option<u16> {
        self.peer.as_ref().filter(|p| matches!(p.audio, Audio::Agreed { .. })).map(|p| p.handle)
    }

    pub fn on_all_sent(&mut self, now: Time) {
        if let Some(Audio::Agreed { codec, .. }) = self.peer.as_ref().map(|p| &p.audio) {
            self.connect_audio(now, *codec);
        }
    }

    fn connect_audio(&mut self, now: Time, codec: u8) {
        let Some(p) = &mut self.peer else { return };
        let sets = match codec {
            codec::CVSD if p.ag.has_s4() => &CVSD_SETS[..],
            codec::CVSD => &CVSD_SETS[1..],
            _ => &WIDE_SETS[..],
        };
        self.try_audio(now, codec, sets);
    }

    /// The next parameter set
    fn try_audio(&mut self, now: Time, codec: u8, sets: &'static [SyncParams]) {
        let (Some(p), Some((params, left))) = (&mut self.peer, sets.split_first()) else { return };
        let (handle, params) = (p.handle, *params);
        p.audio = Audio::Connecting { codec, params, left, deadline: now + AUDIO_TIMEOUT, unwanted: false };
        self.command(Command::SetupSynchronousConnection { handle, params });
    }

    /// Closes the audio connection, or gives up the one being made:
    /// [`HfpEvent::AudioReleased`] follows. False: there is none.
    pub fn stop_audio(&mut self, now: Time) -> bool {
        let Some(p) = &mut self.peer else { return false };
        match &mut p.audio {
            Audio::None => return false,
            Audio::Offered { .. } => {
                p.ag.withdraw();
                self.audio_ended(HfpEvent::AudioReleased);
            }
            Audio::Agreed { .. } | Audio::Fallback { .. } => self.audio_ended(HfpEvent::AudioReleased),
            Audio::Connecting { unwanted, .. } => *unwanted = true,
            Audio::Up { handle, .. } => {
                let handle = *handle;
                self.close_audio(now, handle, None);
            }
            Audio::Closing { failed, .. } => *failed = None,
        }
        true
    }

    /// Closes an audio connection that carries no data:
    /// [`HfpEvent::AudioFailed`] follows
    pub fn give_up_audio(&mut self, now: Time, status: u8) {
        if let Some(Audio::Up { handle, .. }) = self.peer.as_ref().map(|p| &p.audio) {
            self.close_audio(now, *handle, Some(status));
        }
    }

    fn close_audio(&mut self, now: Time, handle: u16, failed: Option<u8>) {
        if let Some(p) = &mut self.peer {
            p.audio = Audio::Closing { handle, deadline: now + CLOSE_TIMEOUT, failed };
        }
        self.command(Command::Disconnect { handle, reason: status::REMOTE_USER_TERMINATED });
    }

    fn audio_ended(&mut self, event: HfpEvent) {
        if let Some(p) = &mut self.peer {
            p.audio = Audio::None;
            let addr = p.addr;
            self.tell(addr, event);
        }
    }

    /// Tells the headphones how loud to play the voice link
    pub fn set_speaker_gain(&mut self, now: Time, core: &mut Core, app: &mut App, gain: u8) {
        if let Some(p) = self.peer.as_mut().filter(|p| p.state == State::Up) {
            p.ag.set_speaker_gain(gain);
            self.run(now, core, app);
        }
    }

    /// ... and how loud to send their microphone
    pub fn set_microphone_gain(&mut self, now: Time, core: &mut Core, app: &mut App, gain: u8) {
        if let Some(p) = self.peer.as_mut().filter(|p| p.state == State::Up) {
            p.ag.set_microphone_gain(gain);
            self.run(now, core, app);
        }
    }

    /// A device wants a synchronous connection
    pub fn on_request(&mut self, now: Time, addr: BdAddr, link_type: LinkType) {
        let ready = self.voice && self.has_path();
        let peer = self.peer.as_mut().filter(|p| ready && p.addr == addr && p.state == State::Up);
        let Some(p) = peer.filter(|p| p.audio == Audio::None) else {
            return self
                .command(Command::RejectSynchronousConnection { addr, reason: status::REJECTED_LIMITED_RESOURCES });
        };
        let params = if link_type == LinkType::Sco { TAKEN_SCO } else { TAKEN_ESCO };
        p.audio =
            Audio::Connecting { codec: codec::CVSD, params, left: &[], deadline: now + AUDIO_TIMEOUT, unwanted: false };
        self.command(Command::AcceptSynchronousConnection { addr, params });
    }

    pub fn on_complete(&mut self, now: Time, status: u8, handle: u16, addr: BdAddr, link: SyncLink) {
        let connecting = match self.peer.as_ref().filter(|p| p.addr == addr).map(|p| &p.audio) {
            Some(Audio::Connecting { codec, params, unwanted, .. }) => Some((*codec, *params, *unwanted)),
            _ => None,
        };
        if status != status::SUCCESS {
            return self.audio_failed(now, addr, status);
        }
        match connecting {
            Some((codec, SyncParams { packet_types, voice_setting, .. }, false)) => {
                let Some(packet_len) = self.packet_len(codec) else {
                    return self.close_audio(now, handle, Some(NO_SCO_PATH));
                };
                if let Some(p) = &mut self.peer {
                    p.audio = Audio::Up { handle, packet_len, waiting: 0, due: 2 };
                }
                self.tell(addr, HfpEvent::AudioUp { codec, handle, link, packet_types, voice_setting, packet_len });
            }
            Some(_) => self.close_audio(now, handle, None),
            // Nobody waits for it any more
            None => self.command(Command::Disconnect { handle, reason: status::REMOTE_USER_TERMINATED }),
        }
    }

    fn audio_failed(&mut self, now: Time, addr: BdAddr, status: u8) {
        let Some(p) = self.peer.as_ref().filter(|p| p.addr == addr) else { return };
        let Audio::Connecting { codec, left, unwanted, .. } = p.audio else { return };
        if unwanted {
            self.audio_ended(HfpEvent::AudioReleased);
        } else if left.is_empty() && codec != codec::CVSD {
            if let Some(p) = &mut self.peer {
                p.audio = Audio::Fallback { at: now };
            }
        } else if left.is_empty() {
            self.audio_ended(HfpEvent::AudioFailed(status));
        } else {
            self.try_audio(now, codec, left);
        }
    }

    /// A connection ended that may be the audio connection
    pub fn on_disconnected(&mut self, handle: u16) {
        let ours =
            |a: &Audio| matches!(a, Audio::Up { handle: h, .. } | Audio::Closing { handle: h, .. } if *h == handle);
        if let Some(p) = self.peer.as_ref().filter(|p| ours(&p.audio)) {
            self.audio_ended(p.audio.end());
        }
    }

    pub fn on_answered(&mut self, command: &Command) {
        if let Command::WriteSynchronousFlowControlEnable { on } = command {
            self.counted = *on;
        }
    }

    pub fn on_refused(&mut self, now: Time, command: &Command, status: u8) {
        match *command {
            Command::SetupSynchronousConnection { .. } => {
                if let Some(addr) = self.peer.as_ref().map(|p| p.addr) {
                    self.audio_failed(now, addr, status);
                }
            }
            Command::AcceptSynchronousConnection { addr, .. } => self.audio_failed(now, addr, status),
            Command::Disconnect { handle, .. } => self.on_disconnected(handle),
            _ => {}
        }
    }

    // ---- its data ----

    /// The data of a received packet and its status, if it is the audio
    /// connection's
    pub fn on_data<'a>(&mut self, packet: &'a [u8]) -> Option<(u8, &'a [u8])> {
        let (header, data) = ScoHeader::parse(packet).ok()?;
        match &mut self.peer.as_mut()?.audio {
            Audio::Up { handle, due, .. } if *handle == header.handle => {
                *due = (*due + 1).min(AHEAD);
                Some((header.status, data))
            }
            _ => None,
        }
    }

    pub fn on_completed(&mut self, handle: u16, packets: u16) {
        if let Some(Audio::Up { handle: h, waiting, .. }) = self.peer.as_mut().map(|p| &mut p.audio)
            && *h == handle
        {
            *waiting = waiting.saturating_sub(packets);
        }
    }

    /// How much data the next packet takes, if one is due. Over USB one
    /// always is, as far as the engine knows.
    pub fn room(&self) -> Option<usize> {
        let Some(Audio::Up { packet_len, waiting, due, .. }) = self.peer.as_ref().map(|p| &p.audio) else {
            return None;
        };
        let due = if self.path == ScoPath::Isochronous {
            true
        } else if self.counted {
            *waiting < AHEAD.min(self.sco_packets)
        } else {
            *due > 0
        };
        due.then_some(*packet_len)
    }

    /// A packet with `data`, of the length [`Hfp::room`] told
    pub fn packet(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let room = self.room()?;
        let Audio::Up { handle, waiting, due, .. } = &mut self.peer.as_mut()?.audio else { return None };
        *waiting += 1;
        *due = due.saturating_sub(1);
        let data = &data[..data.len().min(room)];
        let mut packet = Vec::with_capacity(ScoHeader::SIZE + data.len());
        packet.extend_from_slice(&ScoHeader { handle: *handle, status: 0 }.to_bytes(data.len() as u8));
        packet.extend_from_slice(data);
        Some(packet)
    }

    // ---- time ----

    pub fn next_timeout(&self) -> Option<Time> {
        let p = self.peer.as_ref()?;
        let setup = if let State::Setup { deadline } = p.state { Some(deadline) } else { None };
        let audio = match p.audio {
            Audio::Offered { deadline }
            | Audio::Agreed { deadline, .. }
            | Audio::Connecting { deadline, .. }
            | Audio::Closing { deadline, .. } => Some(deadline),
            Audio::Fallback { at } => Some(at),
            Audio::None | Audio::Up { .. } => None,
        };
        setup.into_iter().chain(audio).min()
    }

    pub fn on_timeout(&mut self, now: Time, core: &mut Core, app: &mut App) {
        let Some(p) = &mut self.peer else { return };
        if matches!(p.state, State::Setup { deadline } if deadline <= now) {
            if p.ag.give_up_waiting() {
                return self.run(now, core, app);
            }
            let id = p.id;
            self.failed(status::CONNECTION_TIMEOUT, false);
            app.close(now, core, id);
            return;
        }
        match p.audio {
            Audio::Offered { deadline } if deadline <= now => {
                p.ag.withdraw();
                self.audio_ended(HfpEvent::AudioFailed(status::CONNECTION_TIMEOUT));
            }
            Audio::Agreed { deadline, .. } if deadline <= now => self.on_all_sent(now),
            Audio::Fallback { at } if at <= now => {
                p.max_codec = codec::CVSD;
                self.offer(now);
                self.run(now, core, app);
            }
            // If it still comes up, it is closed
            Audio::Connecting { deadline, unwanted, .. } if deadline <= now => {
                let failed = HfpEvent::AudioFailed(status::CONNECTION_TIMEOUT);
                self.audio_ended(if unwanted { HfpEvent::AudioReleased } else { failed });
            }
            Audio::Closing { deadline, .. } if deadline <= now => {
                let end = p.audio.end();
                self.audio_ended(end);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
