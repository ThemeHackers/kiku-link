//! The modules put together: every packet, command and timeout goes to the
//! module it is for, and what comes out of one goes to the next until all
//! are at rest.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::avrcp::PlaybackStatus;
use bt_proto::hci::{AclHeader, Command, Event as HciEvent, LinkType, Role, status};
use bt_proto::l2cap::{parse_frame, psm};
use bt_proto::sdp::{Record, Uuid};
use bt_proto::smp::CID_BR_EDR;

use crate::a2dp::{A2dp, A2dpEvent, ConnectFailure, Core};
use crate::acl::{AclRx, AclTx, Class};
use crate::app::{self, App, SendError};
use crate::avdtp::{LocalEndpoint, RemoteEndpoint, SessionEvent, StreamConfig};
use crate::avrcp::{self, Avrcp, AvrcpEvent};
use crate::channels::{self, AppEvent, Target};
use crate::details::{self, Detail, Details};
use crate::hci::{self, ControllerInfo, Fault, Hci, Setup};
use crate::hfp::{self, Hfp, HfpEvent, Refusal, ScoPath};
use crate::hid::{self, Hid, HidEvent};
use crate::inquiry::{Inquiry, InquiryEvent, PagingHint};
use crate::iso::{self, Connectable, Iso};
use crate::l2cap::{self, ChannelEvent, Client, L2cap};
use crate::le::att::Operation;
use crate::le::{self, ConnectionParams, CrossFailure, Le, LeAddr, ScanTiming};
use crate::link::{self, Links};
use crate::note::Whose;
use crate::sdp::{self, QueryError, SdpClient, SdpServer};
use crate::sink::{self, Sink, SinkEvent};
use crate::smp::Passkey;
use crate::{Note, Time, smp};

/// Over USB, events and data take different pipes, so data of a link can
/// arrive before the event that announces the link. So much is kept, for so
/// long: the event is a few milliseconds late at most.
const EARLY_PACKETS: usize = 32;
const EARLY_TIMEOUT: Duration = Duration::from_millis(200);
/// Likewise the last data of a link can arrive after the event of its end,
/// and must not be taken for that of the next link with the same handle.
/// Less than a new link takes to come up.
const STALE_TIME: Duration = Duration::from_millis(50);
/// Write Scan Enable: devices find this PC, and can connect to it (as after
/// bring-up)
const INQUIRY_SCAN: u8 = 0x01;
const PAGE_SCAN: u8 = 0x02;

/// Service record handles
const AVRCP_RECORDS: u32 = 0x0001_0001;
const SINK_RECORD: u32 = 0x0001_0020;

#[derive(Debug, Clone)]
pub struct Config {
    pub local_name: String,
    pub class_of_device: u32,
    pub page_timeout: Duration,
    /// Devices may pair that were not asked to
    pub pair_incoming: bool,
    /// Audio the controller could not send in this time is dropped; None:
    /// never. Only with a controller that can keep signaling out of it.
    pub media_flush: Option<Duration>,
    /// What this side offers devices that set up the stream themselves
    pub endpoints: Vec<LocalEndpoint>,
    /// Bluetooth LE, if the controller has it
    pub le: bool,
    /// The service level connection (HFP) of the stream's headphones: their
    /// battery level, and with `voice` the voice link
    pub battery: bool,
    pub voice: bool,
    /// Keyboards and mice over BR/EDR, those of [`Engine::hid_set_devices`]
    pub hid: bool,
    /// For keys: random bytes nobody can guess
    pub random: smp::Random,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// The controller is set up
    Ready(ControllerInfo),
    /// It cannot be used, or not any more: nothing else follows
    Failed(Fault),
    /// The controller answered [`Engine::probe`]
    Probed,
    /// A link is up; [`Event::LinkDown`] ends it. What else is told of a
    /// device comes in between.
    LinkUp {
        addr: BdAddr,
        handle: u16,
        by_device: bool,
    },
    /// No link to the device (HCI status)
    PageFailed {
        addr: BdAddr,
        status: u8,
    },
    LinkDown {
        addr: BdAddr,
        handle: u16,
        /// HCI reason
        reason: u8,
        /// Packets the controller sent on it
        completed: u64,
    },
    /// Its encryption is on, with a key of so many bytes (None: the
    /// controller cannot tell)
    Encrypted {
        addr: BdAddr,
        key_size: Option<u8>,
        /// With the cipher of Secure Connections
        aes_ccm: bool,
    },
    /// This side's role on the link now
    RoleChanged {
        addr: BdAddr,
        role: Role,
    },
    /// The A2DP signaling channel is open
    Signaling {
        addr: BdAddr,
        handle: u16,
        cid: u16,
    },
    /// [`Engine::link_key_reply`] is awaited
    KeyNeeded {
        addr: BdAddr,
    },
    /// To be stored in place of the device's old one
    KeyCreated {
        addr: BdAddr,
        key: [u8; 16],
        key_type: u8,
    },
    Connected {
        addr: BdAddr,
        by_device: bool,
        endpoints: Vec<RemoteEndpoint>,
    },
    ConnectFailed {
        addr: BdAddr,
        failure: ConnectFailure,
    },
    /// The link and its stream are gone (HCI reason)
    Disconnected {
        addr: BdAddr,
        reason: u8,
    },
    Stream {
        addr: BdAddr,
        event: SessionEvent,
    },
    /// The volume and the buttons
    Avrcp {
        addr: BdAddr,
        event: AvrcpEvent,
    },
    /// A disconnect asked for has closed all channels: the link goes next
    DroppingLink {
        addr: BdAddr,
    },
    /// The end of [`Engine::release`]
    Released {
        addr: BdAddr,
    },
    /// For the log
    Note {
        addr: BdAddr,
        note: Note,
    },
    /// Devices can connect to this PC again, or not for now
    /// ([`Engine::set_quiet_scan`])
    PageScan {
        on: bool,
    },
    Inquiry(InquiryEvent),
    /// Something the controllers tell of a link
    Detail {
        addr: BdAddr,
        detail: Detail,
    },
    /// The controller does not have a command that reads such a detail (HCI
    /// status), or did not answer it (None)
    CommandMissing {
        opcode: u16,
        status: Option<u8>,
    },
    /// The controller answered [`Engine::set_afh_channels`] (HCI status)
    ChannelsAnswered {
        status: u8,
    },
    /// The end of [`Engine::send_command`]: the HCI status, or None without
    /// an answer
    CommandAnswered {
        opcode: u16,
        status: Option<u8>,
    },
    /// A channel of the application's own
    Channel(AppEvent),
    /// The answer to [`Engine::query`]
    Records {
        id: u32,
        result: Result<Vec<Record>, QueryError>,
    },
    Le(le::Event),
    /// Isochronous channels
    Iso(iso::Event),
    /// The voice link and the battery level
    Hfp {
        addr: BdAddr,
        event: HfpEvent,
    },
    /// This PC as a speaker
    Sink(SinkEvent),
    /// A keyboard or mouse
    Hid {
        addr: BdAddr,
        event: HidEvent,
    },
    /// The user is to type this number on the device, `legacy`: as its PIN
    Passkey {
        addr: BdAddr,
        passkey: Passkey,
        legacy: bool,
    },
    /// The pairing [`Engine::set_display`] was for has ended, well or not
    DisplayEnded {
        addr: BdAddr,
    },
}

/// The host stack. After each call: send what [`Engine::next_command`] and
/// [`Engine::next_acl`] and [`Engine::next_iso`] give, read [`Engine::next_event`], and call
/// [`Engine::handle_timeout`] at [`Engine::next_timeout`].
#[derive(Debug)]
pub struct Engine {
    config: Config,
    hci: Hci,
    /// [`Engine::set_max_acl_payload`]
    max_acl_payload: Option<u16>,
    core: Core,
    rx: Vec<(u16, AclRx)>,
    early: VecDeque<(Time, Vec<u8>)>,
    /// Handles of links that just ended, and until when their data is stale
    ended: Vec<(u16, Time)>,
    unclaimed: u64,
    sdp_server: SdpServer,
    a2dp: A2dp,
    avrcp: Avrcp,
    inquiry: Inquiry,
    details: Details,
    app: App,
    le: Le,
    iso: Iso,
    hfp: Hfp,
    sink: Sink,
    hid: Hid,
    /// The device the stream plays to
    playing: Option<BdAddr>,
    short_poll: bool,
    quiet_scan: bool,
    /// See [`Engine::set_le_only`]
    le_only: bool,
    /// Devices find this PC
    discoverable: bool,
    /// What the controller was last told to listen for
    scans: u8,
    /// Opcodes of [`Engine::send_command`] not answered yet
    asked: Vec<u16>,
    flushed: u64,
    malformed: u64,
    events: VecDeque<Event>,
}

impl Engine {
    pub fn new(config: Config) -> Engine {
        let mut l2cap = L2cap::default();
        l2cap.serve(psm::SDP, Client::SdpServer, sdp::CHANNEL);
        l2cap.serve(psm::AVDTP, Client::A2dp, crate::a2dp::CHANNEL);
        l2cap.serve(psm::AVCTP, Client::Avrcp, avrcp::CHANNEL);
        l2cap.serve(psm::RFCOMM, Client::Rfcomm, channels::CHANNEL);
        let hid = Hid::new(config.hid, &mut l2cap);
        let mut sdp_server = SdpServer::default();
        sdp_server.records.push(sdp::a2dp_source_record(0x0001_0000));
        sdp_server.records.extend(avrcp::records(AVRCP_RECORDS, false));
        let mut app = App::default();
        if config.battery || config.voice {
            app.rfcomm.serve(hfp::CHANNEL, hfp::FIRST_SERVED_ID);
            sdp_server.records.push(hfp::record(0x0001_0010, config.voice));
        }
        Engine {
            hci: Hci::new(Setup {
                local_name: config.local_name.clone(),
                class_of_device: config.class_of_device,
                page_timeout: config.page_timeout,
                le: config.le,
                secure_connections: config.le,
                passkeys: config.hid,
            }),
            max_acl_payload: None,
            core: Core {
                links: Links::new(config.page_timeout, config.pair_incoming),
                l2cap,
                tx: AclTx::default(),
                sdp: SdpClient::default(),
            },
            rx: Vec::new(),
            early: VecDeque::new(),
            ended: Vec::new(),
            unclaimed: 0,
            sdp_server,
            a2dp: A2dp::new(config.endpoints.clone()),
            avrcp: Avrcp::default(),
            inquiry: Inquiry::default(),
            details: Details::default(),
            app,
            le: Le::new(config.random),
            iso: Iso::default(),
            hfp: Hfp::new(config.battery, config.voice),
            sink: Sink::default(),
            hid,
            playing: None,
            short_poll: false,
            quiet_scan: false,
            le_only: false,
            discoverable: false,
            scans: PAGE_SCAN,
            asked: Vec::new(),
            flushed: 0,
            malformed: 0,
            events: VecDeque::new(),
            config,
        }
    }

    // ---- commands ----

    /// Commands this controller lists and answers wrongly (octet and bit of
    /// Read Local Supported Commands), told before [`Engine::start`]
    pub fn set_broken_commands(&mut self, broken: &'static [(usize, u8)]) {
        self.hci.set_broken_commands(broken);
    }

    /// The most data the transport carries in one ACL packet, told before
    /// [`Engine::start`]: packets stay below it, whatever the controller
    /// takes
    pub fn set_max_acl_payload(&mut self, max: Option<u16>) {
        self.max_acl_payload = max;
    }

    /// Sets the controller up; [`Event::Ready`] or [`Event::Failed`] follows
    pub fn start(&mut self) {
        self.scans = PAGE_SCAN;
        self.hci.start();
    }

    pub fn connect(&mut self, now: Time, addr: BdAddr) {
        self.a2dp.connect(now, &mut self.core, addr);
        self.settle(now);
    }

    pub fn disconnect(&mut self, now: Time, addr: BdAddr) {
        self.hfp.close(now, &mut self.core, &mut self.app, addr);
        self.a2dp.disconnect(now, &mut self.core, addr);
        self.settle(now);
    }

    /// Gives up the connection and keeps its link for the next one:
    /// [`Event::Released`] follows, or the end of the link
    pub fn release(&mut self, now: Time, addr: BdAddr) {
        self.hfp.close(now, &mut self.core, &mut self.app, addr);
        self.a2dp.release(now, &mut self.core, addr);
        self.settle(now);
    }

    pub fn configure(&mut self, now: Time, addr: BdAddr, config: StreamConfig) {
        self.a2dp.configure(now, &mut self.core, addr, config);
        self.settle(now);
    }

    pub fn start_stream(&mut self, now: Time, addr: BdAddr) {
        self.a2dp.start(now, &mut self.core, addr);
        self.settle(now);
    }

    pub fn suspend_stream(&mut self, now: Time, addr: BdAddr) {
        self.a2dp.suspend(now, &mut self.core, addr);
        self.settle(now);
    }

    pub fn close_stream(&mut self, now: Time, addr: BdAddr) {
        self.a2dp.close(now, &mut self.core, addr);
        self.settle(now);
    }

    pub fn link_key_reply(&mut self, now: Time, addr: BdAddr, key: Option<[u8; 16]>) {
        self.core.links.link_key_reply(addr, key);
        self.settle(now);
    }

    /// Sets the volume of headphones whose AVRCP is up. Of volumes asked for
    /// while one is on its way, the last is sent.
    pub fn set_volume(&mut self, now: Time, addr: BdAddr, volume: u8) {
        self.avrcp.set_volume(now, &mut self.core, addr, volume);
        self.settle(now);
    }

    /// See [`Avrcp::set_restore_volume`]
    pub fn set_restore_volume(&mut self, volume: Option<u8>) {
        self.avrcp.set_restore_volume(volume);
    }

    /// See [`Avrcp::set_beside`]; before the connection
    pub fn set_beside(&mut self, addr: BdAddr, control: Option<bool>) {
        self.avrcp.set_beside(addr, control);
        self.update_scans();
    }

    /// What the player does, for the headphones' buttons
    pub fn set_playback_status(&mut self, now: Time, status: PlaybackStatus) {
        self.avrcp.set_playback_status(&mut self.core, status);
        self.settle(now);
    }

    /// Asks the controller for a sign of life: [`Event::Probed`], or
    /// nothing
    pub fn probe(&mut self) {
        self.hci.send(Command::ReadBdAddr);
    }

    /// Sends a command the stack itself has no use for, such as a chip
    /// maker's own: [`Event::CommandAnswered`] follows
    pub fn send_command(&mut self, opcode: u16, params: Vec<u8>) {
        self.asked.push(opcode);
        self.hci.send(Command::Raw { opcode, params });
    }

    fn command_ended(&mut self, command: &Command, status: Option<u8>) {
        if let (Command::SetAfhHostChannelClassification { .. }, Some(status)) = (command, status) {
            self.events.push_back(Event::ChannelsAnswered { status });
        }
        let Command::Raw { opcode, .. } = *command else { return };
        if let Some(i) = self.asked.iter().position(|&o| o == opcode) {
            self.asked.remove(i);
            self.events.push_back(Event::CommandAnswered { opcode, status });
        }
    }

    /// Tells the controller which of the 79 channels may be used (bit n:
    /// channel n); the others are avoided on every link this side leads.
    /// [`Event::ChannelsAnswered`] follows.
    pub fn set_afh_channels(&mut self, map: [u8; 10]) {
        self.hci.send(Command::SetAfhHostChannelClassification { map });
    }

    /// Reads the channels the link to a device hops over now, not only every
    /// few seconds: [`Detail::Channels`] follows
    pub fn read_channels(&mut self, now: Time, addr: BdAddr) {
        if let Some(handle) = self.core.links.handle(addr) {
            self.details.read_channels(handle);
            self.settle(now);
        }
    }

    /// Reads the clock of the piconet a device's link belongs to:
    /// [`Detail::Clock`] follows
    pub fn read_clock(&mut self, now: Time, addr: BdAddr) {
        if let Some(handle) = self.core.links.handle(addr) {
            self.details.read_clock(handle);
            self.settle(now);
        }
    }

    /// [`Config::media_flush`] of the links that come up from now on
    pub fn set_media_flush(&mut self, flush: Option<Duration>) {
        self.config.media_flush = flush;
    }

    /// Whether each start of the stream asks for a short poll interval
    /// ([`Details::short_poll`]); not for headphones beside it
    pub fn set_short_poll(&mut self, on: bool) {
        self.short_poll = on;
    }

    /// Whether the stream needs the radio time page scan takes: 11.25 ms of
    /// every 1.28 s, about 0.9 %. No device can connect while it plays then.
    /// The scan stays on for what needs it: keyboards and mice, headphones
    /// beside the stream's, and this PC as a speaker.
    pub fn set_quiet_scan(&mut self, on: bool) {
        self.quiet_scan = on;
        self.update_scans();
    }

    /// While this side is an LE device to others: page scan is off, whatever
    /// needs it, so that they do not take the classic path instead
    pub fn set_le_only(&mut self, on: bool) {
        self.le_only = on;
        self.update_scans();
    }

    fn update_scans(&mut self) {
        let quiet = self.quiet_scan
            && self.playing.is_some()
            && !self.config.hid
            && !self.avrcp.has_beside()
            && !self.sink.is_on()
            || self.le_only;
        let scans = if quiet { 0 } else { PAGE_SCAN } | if self.discoverable { INQUIRY_SCAN } else { 0 };
        let before = std::mem::replace(&mut self.scans, scans);
        if before == scans {
            return;
        }
        self.hci.send(Command::WriteScanEnable { scans });
        if (before ^ scans) & PAGE_SCAN != 0 {
            self.events.push_back(Event::PageScan { on: !quiet });
        }
    }

    /// Packets of the link to a device the controller holds, and those it
    /// has sent since the link came up
    pub fn controller_packets(&self, addr: BdAddr) -> (u16, u64) {
        self.core.links.handle(addr).map_or((0, 0), |h| (self.core.tx.in_controller(h), self.core.tx.completed(h)))
    }

    /// This side's role on the link to a device
    pub fn role(&self, addr: BdAddr) -> Option<Role> {
        self.core.links.role(self.core.links.handle(addr)?)
    }

    /// The stream to come follows the link's clock: it is read from now on
    /// ([`Detail::Clock`]). The central sets it, so that role is asked for on
    /// a link the device opened; true then. The device may refuse.
    pub fn follow_clock(&mut self, now: Time, addr: BdAddr) -> bool {
        let links = &mut self.core.links;
        let Some((handle, role)) = links.handle(addr).and_then(|h| Some((h, links.role(h)?))) else { return false };
        let asks = self.details.want_clock(now, handle, role);
        if asks {
            links.request_central(handle);
        }
        self.settle(now);
        asks
    }

    /// Looks for devices for `units` x 1.28 s: [`InquiryEvent::Found`] for
    /// each answer, then [`InquiryEvent::Ended`]
    pub fn inquire(&mut self, now: Time, units: u8) {
        self.inquiry.start(now, units);
        self.settle(now);
    }

    pub fn cancel_inquiry(&mut self, now: Time) {
        self.inquiry.cancel(now);
        self.settle(now);
    }

    /// Asks a device for its name: [`InquiryEvent::Named`] follows
    pub fn ask_name(&mut self, now: Time, addr: BdAddr, hint: PagingHint, within: Duration) {
        self.inquiry.ask_name(now, addr, hint, within);
        self.settle(now);
    }

    pub fn cancel_name(&mut self, now: Time) {
        self.inquiry.cancel_name(now);
        self.settle(now);
    }

    /// The device a link goes to
    pub fn address(&self, handle: u16) -> Option<BdAddr> {
        self.core.links.addr(handle)
    }

    /// Opens a channel to a service of a device there is a link to:
    /// [`AppEvent::Open`] or [`AppEvent::Closed`] follows. `id` names no
    /// other channel.
    pub fn open_channel(&mut self, now: Time, id: u32, addr: BdAddr, to: Target) {
        self.app.open(now, &mut self.core, id, addr, to);
        self.settle(now);
    }

    pub fn send_channel(&mut self, now: Time, id: u32, data: &[u8]) -> Result<(), SendError> {
        let result = self.app.send(&mut self.core, id, data);
        self.settle(now);
        result
    }

    /// Closes a channel behind the data sent before; false: no such channel
    pub fn close_channel(&mut self, now: Time, id: u32) -> bool {
        let closed = self.app.close(now, &mut self.core, id);
        self.settle(now);
        closed
    }

    /// Lets devices open channels to a PSM ([`AppEvent::Incoming`]); false
    /// when the stack has it itself
    pub fn listen(&mut self, psm: u16) -> bool {
        self.app.listen(&mut self.core, psm)
    }

    pub fn unlisten(&mut self, psm: u16) {
        self.app.unlisten(&mut self.core, psm);
    }

    /// Takes a channel of [`AppEvent::Incoming`] under a name, or refuses it
    pub fn answer_channel(&mut self, now: Time, handle: u16, cid: u16, id: Option<u32>) {
        self.app.channels.answer(now, &mut self.core.l2cap, handle, cid, id);
        self.settle(now);
    }

    /// Asks a device there is a link to for its service records with `uuid`
    /// in them, one query after the other: [`Event::Records`] follows
    pub fn query(&mut self, now: Time, id: u32, addr: BdAddr, uuid: Uuid, ranges: Vec<(u16, u16)>) {
        self.app.query(now, &mut self.core, id, addr, uuid, ranges);
        self.settle(now);
    }

    /// Ends the link to a device at once, for one that takes no packets any
    /// more; [`Event::LinkDown`] follows
    pub fn drop_link(&mut self, now: Time, addr: BdAddr) {
        if let Some(handle) = self.core.links.handle(addr) {
            self.core.links.disconnect(now, handle, status::REMOTE_USER_TERMINATED);
            self.settle(now);
        }
    }

    // ---- this PC as a speaker ----

    /// Lets devices stream to this PC: they find it for `visible`, as a
    /// device of `class`, and may pair as long. [`Event::Sink`] tells of
    /// them.
    pub fn sink_on(&mut self, now: Time, endpoints: Vec<LocalEndpoint>, class: u32, visible: Duration) {
        self.sink.turn_on(now, endpoints, visible);
        self.core.l2cap.set_server_config(psm::AVDTP, sink::CHANNEL);
        self.sink_offer(Some(class));
        self.sink_visible(true);
        self.settle(now);
    }

    /// Ends that, and the source's link
    pub fn sink_off(&mut self, now: Time) {
        if let Some(addr) = self.sink.turn_off().filter(|a| !self.a2dp.has(*a)) {
            self.a2dp.disconnect(now, &mut self.core, addr);
        }
        self.core.l2cap.set_server_config(psm::AVDTP, crate::a2dp::CHANNEL);
        self.sink_offer(None);
        self.sink_visible(false);
        self.settle(now);
    }

    fn sink_visible(&mut self, on: bool) {
        self.discoverable = on;
        self.core.links.set_pair_incoming(on || self.config.pair_incoming);
    }

    /// The service records and the class of device
    fn sink_offer(&mut self, class: Option<u32>) {
        let records = &mut self.sdp_server.records;
        let avrcp = avrcp::records(AVRCP_RECORDS, class.is_some());
        records.retain(|r| *r != sdp::a2dp_sink_record(SINK_RECORD));
        for (i, r) in avrcp.into_iter().enumerate() {
            // Behind the source's
            records[1 + i] = r;
        }
        if class.is_some() {
            records.push(sdp::a2dp_sink_record(SINK_RECORD));
        }
        self.hci.send(Command::WriteClassOfDevice { class: class.unwrap_or(self.config.class_of_device) });
    }

    /// A device that opens a channel is a source: this side does not
    /// connect to it
    fn is_source(&self, handle: u16) -> bool {
        self.sink.is_on() && self.core.links.addr(handle).is_some_and(|a| !self.a2dp.has(a))
    }

    fn on_sink(&mut self, now: Time, event: SinkEvent) {
        if let Some(handle) = self.sink.source_link() {
            match event {
                SinkEvent::Connected { .. } => self.details.on_connected(now, handle),
                SinkEvent::Started => self.details.on_stream(handle, true),
                SinkEvent::Stopped | SinkEvent::Closed => self.details.on_stream(handle, false),
                _ => {}
            }
        }
        self.events.push_back(Event::Sink(event));
    }

    // ---- keyboards and mice ----

    /// The devices that may connect as a keyboard or mouse from now on; the
    /// channels of the others are closed
    pub fn hid_set_devices(&mut self, now: Time, devices: Vec<BdAddr>) {
        self.hid.set_devices(now, &mut self.core, devices);
        self.settle(now);
    }

    /// See [`Hid::connect`]; [`Event::Hid`] follows
    pub fn hid_connect(&mut self, now: Time, addr: BdAddr) {
        self.hid.connect(now, &mut self.core, addr);
        self.settle(now);
    }

    /// See [`Hid::send_output`]
    pub fn hid_send_output(&mut self, now: Time, addr: BdAddr, report: &[u8]) -> bool {
        let sent = self.hid.send_output(&mut self.core, addr, report);
        self.settle(now);
        sent
    }

    /// See [`Hid::get_feature`]; [`Event::Hid`] follows
    pub fn hid_get_feature(&mut self, now: Time, addr: BdAddr, id: u8) {
        self.hid.get_feature(now, &mut self.core, addr, id);
        self.settle(now);
    }

    /// See [`Hid::set_feature`]
    pub fn hid_set_feature(&mut self, now: Time, addr: BdAddr, report: &[u8]) {
        self.hid.set_feature(now, &mut self.core, addr, report);
        self.settle(now);
    }

    /// The one device that may pair over BR/EDR with a number shown to the
    /// user ([`Event::Passkey`]), until that pairing ends
    pub fn set_display(&mut self, addr: Option<BdAddr>) {
        self.core.links.set_display(addr.map(|a| (a, self.config.random)));
    }

    /// The link to a device has done its work here
    fn hid_idle(&mut self, now: Time, handle: u16) {
        let Some(addr) = self.core.links.addr(handle) else { return };
        if !(self.hid.has(addr) || self.a2dp.has(addr) || self.sink.is_source(addr)) {
            self.core.links.disconnect(now, handle, status::REMOTE_USER_TERMINATED);
        }
    }

    // ---- the voice link ----

    /// How the transport carries SCO data, told before [`Engine::start`]
    pub fn set_sco_path(&mut self, path: ScoPath) {
        self.hfp.set_path(path);
    }

    /// Whether [`Engine::start_audio`] would open one now
    pub fn check_audio(&self, now: Time) -> Result<(), Refusal> {
        self.hfp.check_audio(now)
    }

    /// Opens the voice link: [`HfpEvent::AudioUp`] or
    /// [`HfpEvent::AudioFailed`] follows
    pub fn start_audio(&mut self, now: Time, max_codec: Option<u8>) -> Result<(), Refusal> {
        let result = self.hfp.start_audio(now, &mut self.core, &mut self.app, max_codec);
        self.settle(now);
        result
    }

    /// Closes it: [`HfpEvent::AudioReleased`] follows. False: there is none.
    pub fn stop_audio(&mut self, now: Time) -> bool {
        let stops = self.hfp.stop_audio(now);
        self.settle(now);
        stops
    }

    /// Closes a voice link that is up because no data goes over it:
    /// [`HfpEvent::AudioFailed`] with `status` follows
    pub fn give_up_audio(&mut self, now: Time, status: u8) {
        self.hfp.give_up_audio(now, status);
        self.settle(now);
    }

    /// How loud the headphones play the voice link, 0 to 15
    pub fn set_speaker_gain(&mut self, now: Time, gain: u8) {
        self.hfp.set_speaker_gain(now, &mut self.core, &mut self.app, gain);
        self.settle(now);
    }

    pub fn set_microphone_gain(&mut self, now: Time, gain: u8) {
        self.hfp.set_microphone_gain(now, &mut self.core, &mut self.app, gain);
        self.settle(now);
    }

    /// The payload of a received SCO packet and its status, if it is the
    /// voice link's
    pub fn handle_sco<'a>(&mut self, packet: &'a [u8]) -> Option<(u8, &'a [u8])> {
        self.hfp.on_data(packet)
    }

    /// How much data the next SCO packet takes, if one is due
    pub fn sco_room(&self) -> Option<usize> {
        self.hfp.room()
    }

    /// The packet for so much `data`
    pub fn sco_packet(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        self.hfp.packet(data)
    }

    // ---- LE ----

    /// Reports advertisers until [`Engine::le_stop_scan`]; `active`: with
    /// what they answer when asked for more
    pub fn le_scan(&mut self, now: Time, active: bool, timing: ScanTiming) {
        self.le.scan(active, timing);
        self.settle(now);
    }

    pub fn le_stop_scan(&mut self, now: Time) {
        self.le.stop_scan();
        self.settle(now);
    }

    /// See [`Le::set_background_scan`]
    pub fn le_background_scan(&mut self, now: Time, timing: Option<ScanTiming>) {
        self.le.set_background_scan(timing);
        self.settle(now);
    }

    /// Connects to an LE device once it is heard:
    /// [`le::Event::Connected`] or [`le::Event::ConnectFailed`] follows
    pub fn le_connect(
        &mut self,
        now: Time,
        peer: LeAddr,
        scan: ScanTiming,
        params: ConnectionParams,
        within: Duration,
    ) {
        self.le.connect(now, peer, scan, params, within);
        self.settle(now);
    }

    pub fn le_cancel_connect(&mut self, now: Time) {
        self.le.cancel_connect(now);
        self.settle(now);
    }

    pub fn le_disconnect(&mut self, now: Time, handle: u16) {
        self.le.disconnect(now, handle, status::REMOTE_USER_TERMINATED);
        self.settle(now);
    }

    /// The LE links there are
    pub fn le_links(&self) -> Vec<u16> {
        self.le.handles()
    }

    /// Advertises, so that one device may connect to this side:
    /// [`le::Event::Accepted`] follows, or [`iso::Event::AdvertisingFailed`]
    pub fn le_accept(&mut self, now: Time, a: Connectable) {
        self.le.accept(Some(LeAddr { random: true, addr: a.addr }));
        self.iso.advertise_connectable(a);
        self.settle(now);
    }

    /// Ends [`Engine::le_accept`]; a link stays
    pub fn le_stop_accept(&mut self, now: Time, set: u8) {
        self.le.accept(None);
        self.iso.stop_connectable(set);
        self.settle(now);
    }

    /// Answers [`le::Event::KeyAsked`], see [`Le::reply_key`]
    pub fn le_key_reply(&mut self, now: Time, handle: u16, key: Option<[u8; 16]>) {
        self.le.reply_key(handle, key);
        self.settle(now);
    }

    /// Encrypts a link with a stored key: [`le::Event::Encrypted`] follows
    pub fn le_encrypt(&mut self, now: Time, handle: u16, key: [u8; 16], ediv: u16, rand: [u8; 8]) {
        self.le.encrypt(now, handle, key, ediv, rand);
        self.settle(now);
    }

    /// Pairs: [`le::Event::Paired`] follows. With `display` the device may
    /// ask for a number, see [`le::Event::Passkey`].
    pub fn le_pair(&mut self, now: Time, handle: u16, display: bool) {
        self.le.pair(now, handle, display);
        self.settle(now);
    }

    /// See [`Le::refuse_security`]
    pub fn le_refuse_security(&mut self, now: Time, handle: u16) {
        self.le.refuse_security(handle);
        self.settle(now);
    }

    /// Changes a link's parameters: [`le::Event::Interval`] follows
    pub fn le_update(&mut self, now: Time, handle: u16, params: ConnectionParams) {
        self.le.update(handle, params);
        self.settle(now);
    }

    /// The credit based channels, and [`Le::prepare_stream`]
    pub fn le_channels<R>(&mut self, now: Time, f: impl FnOnce(&mut Le) -> R) -> R {
        let result = f(&mut self.le);
        self.settle(now);
        result
    }

    /// A GATT operation: [`le::Event::Gatt`] with `id` ends it
    pub fn le_gatt(&mut self, now: Time, handle: u16, id: u32, operation: Operation) {
        self.le.gatt(now, handle, id, operation);
        self.settle(now);
    }

    /// See [`Le::serve`]
    pub fn le_serve(&mut self, on: bool) {
        self.le.serve(on);
    }

    /// See [`Le::send_att`]
    pub fn le_send_att(&mut self, now: Time, handle: u16, pdu: &[u8]) {
        self.le.send_att(handle, pdu);
        self.settle(now);
    }

    /// The isochronous channels do `f`: [`Event::Iso`] tells what came of it
    pub fn iso<R>(&mut self, now: Time, f: impl FnOnce(&mut Iso) -> R) -> R {
        let result = f(&mut self.iso);
        self.settle(now);
        result
    }

    /// A received ISO data packet
    pub fn handle_iso(&mut self, now: Time, packet: &[u8]) {
        self.iso.on_data(packet);
        self.settle(now);
    }

    pub fn has_iso(&self) -> bool {
        self.iso.has_packet()
    }

    /// The next ISO data packet for the controller, which has room for it
    pub fn next_iso(&mut self) -> Option<Vec<u8>> {
        self.iso.next_packet()
    }

    /// Whether pairing on one transport gives keys for the other. Told to
    /// devices as they connect.
    pub fn set_cross_keys(&mut self, on: bool) {
        self.le.set_cross_keys(on);
        self.core.l2cap.set_pairing_channel(on);
    }

    /// Asks a device for its LE keys over the BR/EDR link there is, which
    /// this side leads: [`le::Event::CrossKeys`] follows
    pub fn ask_cross_keys(&mut self, now: Time, addr: BdAddr) {
        let links = &self.core.links;
        let handle = links.handle(addr).filter(|h| links.role(*h) == Some(Role::Central));
        match handle.and_then(|h| Some((h, links.secure_key(h)?))) {
            Some((handle, key)) => self.le.ask_cross_keys(now, handle, addr, key),
            None => {
                let result = Err(CrossFailure::NotSecure);
                self.events.push_back(Event::Le(le::Event::CrossKeys { addr, by_device: false, result }));
            }
        }
        self.settle(now);
    }

    /// Whether a media packet would go to the controller at once
    pub fn media_ready(&self, addr: BdAddr) -> bool {
        self.a2dp.media_ready(&self.core, addr)
    }

    /// Sends a media packet; false when nothing plays or it is too large.
    /// With `rtp` it gets an RTP header.
    pub fn send_media(
        &mut self,
        now: Time,
        addr: BdAddr,
        timestamp: u32,
        marker: bool,
        rtp: bool,
        payload: &[u8],
    ) -> bool {
        let sent = self.a2dp.send_media(&mut self.core, addr, timestamp, marker, rtp, payload);
        self.settle(now);
        sent
    }

    // ---- packets and time ----

    pub fn handle_event(&mut self, now: Time, packet: &[u8]) {
        let Ok(event) = HciEvent::parse(packet) else {
            self.malformed += 1;
            return;
        };
        if let Some((whose, note)) = Note::of(&event) {
            let addr = match whose {
                Whose::Device(addr) => Some(addr),
                Whose::Handle(handle) => self.core.links.addr(handle),
            };
            self.events.extend(addr.map(|addr| Event::Note { addr, note }));
        }
        match event {
            HciEvent::CommandComplete { credits, opcode, params } => {
                self.hci.on_command_complete(opcode, credits, &params);
            }
            HciEvent::CommandStatus { status, credits, opcode } => {
                self.hci.on_command_status(opcode, credits, status);
            }
            HciEvent::HardwareError { .. } => self.hci.on_hardware_error(),
            HciEvent::NumberOfCompletedPackets { completed } => {
                for (handle, packets) in completed {
                    self.core.tx.on_completed(handle, packets);
                    self.hfp.on_completed(handle, packets);
                    self.iso.on_completed(handle, packets);
                }
            }
            HciEvent::FlushOccurred { .. } => self.flushed += 1,
            HciEvent::InquiryComplete { .. } | HciEvent::InquiryResult { .. } | HciEvent::RemoteName { .. } => {
                self.inquiry.on_event(event);
            }
            HciEvent::RemoteVersion { .. }
            | HciEvent::RemoteFeatures { .. }
            | HciEvent::QosSetup { .. }
            | HciEvent::PacketTypes { .. }
            | HciEvent::ModeChange { .. } => {
                self.details.on_event(&event);
                self.iso.on_event(now, &event);
            }
            HciEvent::ConnectionRequest { addr, link_type: link_type @ (LinkType::Sco | LinkType::Esco), .. } => {
                self.hfp.on_request(now, addr, link_type);
            }
            HciEvent::SynchronousConnectionComplete { status, handle, addr, link } => {
                self.hfp.on_complete(now, status, handle, addr, link);
            }
            HciEvent::RoleChange { status, addr, .. } if status != status::SUCCESS => {
                self.central_refused(addr, status);
            }
            event => {
                if let HciEvent::DisconnectionComplete { status: status::SUCCESS, handle, .. } = event {
                    self.hfp.on_disconnected(handle);
                }
                self.core.links.on_event(now, &event);
                if self.config.le {
                    self.iso.on_event(now, &event);
                    self.le.on_event(now, event);
                }
            }
        }
        self.settle(now);
    }

    pub fn handle_acl(&mut self, now: Time, packet: &[u8]) {
        let Ok((header, data)) = AclHeader::parse(packet) else {
            self.malformed += 1;
            return;
        };
        let Some((_, rx)) = self.rx.iter_mut().find(|r| r.0 == header.handle) else {
            // USB's bulk pipe has both kinds of data and no word on which
            if self.iso.has(header.handle) {
                return self.handle_iso(now, packet);
            }
            self.expire_early(now);
            let stale = self.ended.iter().any(|e| e.0 == header.handle);
            if !stale && self.early.len() < EARLY_PACKETS {
                self.early.push_back((now, packet.to_vec()));
            } else {
                self.unclaimed += 1;
            }
            return;
        };
        match rx.push(header.boundary, data) {
            Ok(Some(frame)) => self.on_frame(now, header.handle, &frame),
            Ok(None) => {}
            Err(_) => self.malformed += 1,
        }
        self.settle(now);
    }

    fn on_frame(&mut self, now: Time, handle: u16, frame: &[u8]) {
        if self.le.has(handle) {
            return self.le.on_frame(now, handle, frame);
        }
        match (parse_frame(frame), self.core.links.addr(handle)) {
            (Ok((CID_BR_EDR, pdu)), Some(addr)) if self.config.le => {
                let key = self.core.links.secure_key(handle);
                self.le.on_cross_message(now, handle, addr, pdu, key);
            }
            _ => self.core.l2cap.on_frame(now, handle, frame),
        }
    }

    /// The next command for the controller
    pub fn next_command(&mut self, now: Time) -> Option<Vec<u8>> {
        self.hci.next_command(now)
    }

    /// The next ACL packet for the controller, which has room for it
    pub fn next_acl(&mut self) -> Option<Vec<u8>> {
        self.core.tx.next_packet()
    }

    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    pub fn next_timeout(&self) -> Option<Time> {
        let c = &self.core;
        let all = [
            self.hci.next_timeout(),
            c.links.next_timeout(),
            c.l2cap.next_timeout(),
            c.sdp.next_timeout(),
            self.a2dp.next_timeout(),
            self.avrcp.next_timeout(),
            self.inquiry.next_timeout(),
            self.details.next_timeout(),
            self.app.rfcomm.next_timeout(),
            self.hfp.next_timeout(),
            self.sink.next_timeout(),
            self.hid.next_timeout(),
            self.le.next_timeout(),
            self.iso.next_timeout(),
            self.early.front().map(|e| e.0 + EARLY_TIMEOUT),
        ];
        all.into_iter().flatten().min()
    }

    pub fn handle_timeout(&mut self, now: Time) {
        self.expire_early(now);
        self.hci.on_timeout(now);
        self.core.links.on_timeout(now);
        self.core.l2cap.on_timeout(now);
        self.core.sdp.on_timeout(now, &mut self.core.l2cap);
        self.a2dp.on_timeout(now, &mut self.core);
        self.avrcp.on_timeout(now, &mut self.core);
        self.inquiry.on_timeout(now);
        self.details.on_timeout(now);
        self.app.rfcomm.on_timeout(now, &mut self.core.l2cap);
        self.hfp.on_timeout(now, &mut self.core, &mut self.app);
        if self.sink.on_timeout(now, &mut self.core) {
            self.sink_visible(false);
        }
        self.hid.on_timeout(now, &mut self.core);
        self.le.on_timeout(now);
        self.iso.on_timeout(now);
        self.settle(now);
    }

    /// Media packets the controller dropped after the flush timeout
    pub fn flushed(&self) -> u64 {
        self.flushed
    }

    /// Data packets dropped because no link they belong to was announced in
    /// time, or it had ended
    pub fn unclaimed(&self) -> u64 {
        self.unclaimed
    }

    /// Whether a packet of this kind waits, which [`Engine::next_command`]
    /// or [`Engine::next_acl`] would give
    pub fn has_command(&self) -> bool {
        self.hci.has_command()
    }

    pub fn has_acl(&self) -> bool {
        self.core.tx.has_packet()
    }

    /// Packets nobody could read
    pub fn malformed(&self) -> u64 {
        self.malformed + self.iso.malformed()
    }

    // ---- from module to module ----

    fn settle(&mut self, now: Time) {
        self.pass_on(now);
        self.update_scans();
    }

    fn pass_on(&mut self, now: Time) {
        loop {
            if let Some(o) = self.hci.next_output() {
                self.on_hci(now, o);
            } else if let Some(o) = self.core.links.next_output() {
                self.on_link(now, o);
            } else if let Some(o) = self.core.l2cap.next_output() {
                self.on_l2cap(now, o);
            } else if let Some(o) = self.le.next_output(now) {
                self.on_le(now, o);
            } else if let Some((handle, frame)) = self.le.next_data(|h| self.core.tx.control_waiting(h) < 2) {
                self.core.tx.queue(handle, frame, Class::Control);
            } else if let Some(o) = self.iso.next_output() {
                match o {
                    iso::Output::Command(c) => self.hci.send(c),
                    iso::Output::Event(e) => self.events.push_back(Event::Iso(e)),
                }
            } else if let Some(answer) = self.core.sdp.next_answer() {
                match answer.asker {
                    Client::A2dp => self.a2dp.on_sdp(now, &mut self.core, answer),
                    Client::App => self.app.on_sdp(now, &mut self.core, answer),
                    Client::Hid => self.hid.on_sdp(now, &mut self.core, answer),
                    Client::SdpClient | Client::SdpServer | Client::Avrcp | Client::Rfcomm => {}
                }
            } else if let Some(output) = self.app.next_output() {
                self.on_app(now, output);
            } else if let Some(output) = self.hfp.next_output() {
                match output {
                    hfp::Output::Command(c) => self.hci.send(c),
                    hfp::Output::Event { addr, event } => {
                        self.beside_voice(addr, &event);
                        self.events.push_back(Event::Hfp { addr, event });
                    }
                }
            } else if self.hfp.waits_for_data().is_some_and(|h| self.core.tx.all_sent(h)) {
                self.hfp.on_all_sent(now);
            } else if let Some((addr, event)) = self.avrcp.next_event() {
                self.events.push_back(Event::Avrcp { addr, event });
            } else if let Some(event) = self.sink.next_event().or_else(|| self.avrcp.next_source_event()) {
                self.on_sink(now, event);
            } else if let Some(output) = self.hid.next_output() {
                match output {
                    hid::Output::Event { addr, event } => self.events.push_back(Event::Hid { addr, event }),
                    hid::Output::Idle { handle } => self.hid_idle(now, handle),
                }
            } else if let Some(command) = self.inquiry.next_command() {
                self.hci.send(command);
            } else if let Some(event) = self.inquiry.next_event() {
                self.events.push_back(Event::Inquiry(event));
            } else if let Some(o) = self.details.next_output() {
                self.on_detail(o);
            } else if let Some(e) = self.a2dp.next_event() {
                self.beside_a2dp(now, &e);
                self.events.push_back(match e {
                    A2dpEvent::Signaling { addr, handle, cid } => Event::Signaling { addr, handle, cid },
                    A2dpEvent::Connected { addr, by_device, endpoints } => {
                        Event::Connected { addr, by_device, endpoints }
                    }
                    A2dpEvent::ConnectFailed { addr, failure } => Event::ConnectFailed { addr, failure },
                    A2dpEvent::Dropping { addr } => Event::DroppingLink { addr },
                    A2dpEvent::Released { addr } => Event::Released { addr },
                    A2dpEvent::Note { addr, note } => Event::Note { addr, note },
                    A2dpEvent::Disconnected { addr, reason } => Event::Disconnected { addr, reason },
                    A2dpEvent::Stream { addr, event } => Event::Stream { addr, event },
                });
            } else {
                self.a2dp.check(now, &mut self.core);
                let below = self.core.l2cap.is_idle() && self.core.links.is_idle();
                let streams = self.a2dp.is_idle() && self.avrcp.is_idle() && self.sink.is_idle();
                if below && streams && self.app.is_idle() && self.hfp.is_idle() && self.hid.is_idle() {
                    return;
                }
            }
        }
    }

    fn on_app(&mut self, now: Time, output: app::Output) {
        match output {
            // The voice link is the stream's headphones'
            app::Output::Channel(AppEvent::Accepted { id, handle })
                if self.core.links.addr(handle).is_some_and(|a| self.avrcp.is_beside(a) || self.sink.is_source(a)) =>
            {
                self.app.close(now, &mut self.core, id);
            }
            app::Output::Channel(
                event @ (AppEvent::Accepted { id, .. }
                | AppEvent::Open { id, .. }
                | AppEvent::Data { id, .. }
                | AppEvent::Closed { id, .. }),
            ) if id >= hfp::FIRST_ID => self.hfp.on_channel(now, &mut self.core, &mut self.app, event),
            app::Output::Channel(event) => self.events.push_back(Event::Channel(event)),
            app::Output::Records { id, result } if id >= hfp::FIRST_ID => {
                self.hfp.on_records(now, &mut self.core, &mut self.app, id, &result);
            }
            app::Output::Records { id, result } => self.events.push_back(Event::Records { id, result }),
        }
    }

    fn on_le(&mut self, now: Time, output: le::Output) {
        match output {
            le::Output::Command(c) => self.hci.send(c),
            le::Output::Frame { handle, frame } => {
                self.core.tx.queue(handle, frame, Class::Control);
            }
            le::Output::Up { handle } => {
                self.core.tx.link_up(handle, true);
                self.open_rx(handle);
                self.replay_early(now, handle);
            }
            le::Output::Down { handle } => {
                self.core.tx.link_down(handle);
                self.close_rx(now, handle);
                self.iso.on_link_down(now, handle);
            }
            le::Output::AskChannels { handle } => self.core.l2cap.ask_fixed_channels(handle),
            le::Output::Event(e) => self.events.push_back(Event::Le(e)),
        }
    }

    fn open_rx(&mut self, handle: u16) {
        self.rx.retain(|r| r.0 != handle);
        self.rx.push((handle, AclRx::default()));
        self.ended.retain(|e| e.0 != handle);
    }

    fn close_rx(&mut self, now: Time, handle: u16) {
        self.rx.retain(|r| r.0 != handle);
        self.ended.retain(|e| e.0 != handle);
        self.ended.push((handle, now + STALE_TIME));
    }

    /// What goes along with the voice link
    fn beside_voice(&mut self, addr: BdAddr, event: &HfpEvent) {
        let Some(handle) = self.core.links.handle(addr) else { return };
        match event {
            HfpEvent::AudioUp { .. } => self.details.on_voice(handle),
            HfpEvent::AudioReleased | HfpEvent::AudioFailed(_) => {
                self.details.on_voice_ended(handle, self.a2dp.has_stream(addr));
            }
            _ => {}
        }
    }

    /// What goes along with the A2DP connection and its stream
    fn beside_a2dp(&mut self, now: Time, event: &A2dpEvent) {
        match event {
            A2dpEvent::Connected { addr, .. } => {
                if let Some(handle) = self.core.links.handle(*addr) {
                    self.avrcp.connect(now, &mut self.core, handle);
                    self.details.on_connected(now, handle);
                }
            }
            A2dpEvent::Stream { addr, event: SessionEvent::Opened { .. } } => {
                if !self.avrcp.is_beside(*addr) {
                    self.hfp.connect(now, &mut self.core, &mut self.app, *addr);
                }
            }
            A2dpEvent::Disconnected { addr, .. } => {
                self.playing.take_if(|p| p == addr);
                self.hfp.close(now, &mut self.core, &mut self.app, *addr);
            }
            A2dpEvent::Stream { addr, event } => {
                let plays = match event {
                    SessionEvent::Started { .. } => true,
                    SessionEvent::Suspended { .. } | SessionEvent::Closed { .. } => false,
                    _ => return,
                };
                let main = !self.avrcp.is_beside(*addr);
                if !plays {
                    self.playing.take_if(|p| p == addr);
                } else if main {
                    self.playing = Some(*addr);
                }
                if let Some(handle) = self.core.links.handle(*addr) {
                    self.details.on_stream(handle, plays);
                    if plays {
                        self.details.on_playing(handle);
                    }
                    if plays && main && self.short_poll && self.core.links.role(handle) != Some(Role::Peripheral) {
                        self.details.short_poll(handle);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_detail(&mut self, output: details::Output) {
        match output {
            details::Output::Command(c) => self.hci.send(c),
            details::Output::Told { handle, detail } => {
                if let Some(addr) = self.core.links.addr(handle) {
                    self.events.push_back(Event::Detail { addr, detail });
                }
            }
            details::Output::Missing { opcode, status } => {
                self.events.push_back(Event::CommandMissing { opcode, status });
            }
        }
    }

    fn central_refused(&mut self, addr: BdAddr, status: u8) {
        if let Some(handle) = self.core.links.handle(addr) {
            self.details.on_role_refused(handle, status);
        }
    }

    fn on_hci(&mut self, now: Time, output: hci::Output) {
        match output {
            hci::Output::Ready => {
                let mut info = self.hci.info().clone();
                info.acl_len = info.acl_len.min(self.max_acl_payload.unwrap_or(u16::MAX));
                self.details.on_ready(info.commands.clone(), info.link_policy());
                self.hfp.on_ready(info.sco_len, info.sco_packets, info.wide_band_voice());
                self.core.links.set_key_sizes(info.commands.read_encryption_key_size());
                self.core.tx.set_buffers(info.acl_len, info.acl_packets, info.non_flushable_packets());
                if let Some(le) = info.le.as_ref().filter(|le| le.acl_packets > 0) {
                    let len = le.acl_len.min(self.max_acl_payload.unwrap_or(u16::MAX));
                    self.core.tx.set_le_buffers(len, le.acl_packets);
                }
                let (iso_len, iso_packets) = info.le.as_ref().map_or((0, 0), |le| (le.iso_len, le.iso_packets));
                self.iso.on_ready(iso_len, iso_packets);
                let extended = info.commands.extended_advertising();
                self.le.on_ready(info.addr.unwrap_or(BdAddr([0; 6])), extended);
                self.events.push_back(Event::Ready(info));
            }
            hci::Output::Failed(why) => self.events.push_back(Event::Failed(why)),
            hci::Output::Answered(Command::ReadBdAddr, _) => self.events.push_back(Event::Probed),
            hci::Output::Answered(command, params) => {
                self.command_ended(&command, Some(status::SUCCESS));
                self.inquiry.on_answered(&command);
                self.details.on_answered(&command, &params);
                self.core.links.on_answered(now, &command, &params);
                self.hfp.on_answered(&command);
                self.iso.on_answered(&command, &params);
            }
            hci::Output::Refused(command, status) => {
                if let Command::SwitchRole { addr, .. } = command {
                    self.central_refused(addr, status);
                }
                self.command_ended(&command, Some(status));
                self.inquiry.on_refused(&command, status);
                self.details.on_refused(&command, Some(status));
                self.core.links.on_refused(now, &command, status);
                self.hfp.on_refused(now, &command, status);
                self.le.on_refused(&command, status);
                self.iso.on_refused(now, &command, status);
            }
            hci::Output::Unanswered(command) => {
                self.command_ended(&command, None);
                self.details.on_refused(&command, None);
            }
        }
    }

    fn on_link(&mut self, now: Time, output: link::Output) {
        match output {
            link::Output::Command(c) => self.hci.send(c),
            link::Output::Up { handle, addr, incoming, reused } => {
                if !reused {
                    self.events.push_back(Event::LinkUp { addr, handle, by_device: incoming });
                    self.core.tx.link_up(handle, false);
                    self.core.l2cap.on_link_up(handle);
                    self.details.on_link_up(handle, incoming);
                    self.open_rx(handle);
                    if let Some(t) = self.config.media_flush.filter(|_| self.hci.info().non_flushable_packets()) {
                        // 11 bits, in slots
                        let slots = (t.as_micros() / 625).clamp(1, 0x07FF) as u16;
                        self.hci.send(Command::WriteAutomaticFlushTimeout { handle, slots });
                    }
                }
                self.a2dp.on_link_up(now, &mut self.core, handle, addr);
                self.hid.on_link_up(now, &mut self.core, handle, addr);
                if !reused {
                    self.replay_early(now, handle);
                }
            }
            link::Output::PageFailed { addr, status } => {
                self.events.push_back(Event::PageFailed { addr, status });
                self.a2dp.on_page_failed(now, &mut self.core, addr, status);
                self.hid.on_page_failed(now, &mut self.core, addr, status);
            }
            link::Output::Down { handle, addr, reason } => {
                let completed = self.core.tx.completed(handle);
                self.events.push_back(Event::LinkDown { addr, handle, reason, completed });
                self.close_rx(now, handle);
                self.le.on_other_link_down(handle, reason);
                self.hfp.on_link_down(handle);
                self.core.tx.link_down(handle);
                self.a2dp.on_link_down(now, &mut self.core, handle, reason);
                self.hid.on_link_down(handle, reason);
                self.core.l2cap.on_link_down(handle);
                self.details.on_link_down(handle);
            }
            link::Output::Security { handle, result } => {
                self.core.l2cap.on_security(now, handle, result.is_ok());
                self.a2dp.on_security(now, &mut self.core, handle, result);
                self.hid.on_security(now, &mut self.core, handle, result);
            }
            link::Output::Encrypted { handle, key_size, aes_ccm } => {
                if let Some(addr) = self.core.links.addr(handle) {
                    self.events.push_back(Event::Encrypted { addr, key_size, aes_ccm });
                }
            }
            link::Output::RoleChanged { addr, role } => {
                if let Some(handle) = self.core.links.handle(addr) {
                    self.details.on_role_changed(handle);
                }
                self.events.push_back(Event::RoleChanged { addr, role });
            }
            link::Output::Note(addr, note) => self.events.push_back(Event::Note { addr, note }),
            link::Output::KeyNeeded { addr } => self.events.push_back(Event::KeyNeeded { addr }),
            link::Output::KeyCreated { addr, key, key_type } => {
                self.events.push_back(Event::KeyCreated { addr, key, key_type });
            }
            link::Output::Passkey { addr, passkey, legacy } => {
                self.events.push_back(Event::Passkey { addr, passkey, legacy });
            }
            link::Output::DisplayEnded { addr } => self.events.push_back(Event::DisplayEnded { addr }),
        }
    }

    /// Drops the data whose link nothing announced in time
    fn expire_early(&mut self, now: Time) {
        self.ended.retain(|e| e.1 > now);
        while self.early.front().is_some_and(|e| e.0 + EARLY_TIMEOUT <= now) {
            self.early.pop_front();
            self.unclaimed += 1;
        }
    }

    fn replay_early(&mut self, now: Time, handle: u16) {
        self.expire_early(now);
        let early = std::mem::take(&mut self.early);
        for (at, packet) in early {
            let Ok((header, data)) = AclHeader::parse(&packet) else { continue };
            if header.handle != handle {
                self.early.push_back((at, packet));
            } else if let Some((_, rx)) = self.rx.iter_mut().find(|r| r.0 == handle)
                && let Ok(Some(frame)) = rx.push(header.boundary, data)
            {
                self.on_frame(now, handle, &frame);
            }
        }
    }

    fn on_l2cap(&mut self, now: Time, output: l2cap::Output) {
        match output {
            l2cap::Output::Frame { handle, frame, class } => {
                self.core.tx.queue(handle, frame, class);
            }
            l2cap::Output::Secure { handle } => self.core.links.secure(now, handle),
            l2cap::Output::FixedChannels { handle, channels } => self.le.on_fixed_channels(now, handle, channels),
            l2cap::Output::Note(handle, note) => {
                if let Some(addr) = self.core.links.addr(handle) {
                    self.events.push_back(Event::Note { addr, note });
                }
            }
            l2cap::Output::Event(client, event) => match client {
                Client::SdpClient => self.core.sdp.on_channel(now, &mut self.core.l2cap, event),
                Client::SdpServer => self.sdp_server.on_channel(now, &mut self.core.l2cap, event),
                Client::A2dp => {
                    let theirs = match &event {
                        ChannelEvent::Incoming { handle, .. } => self.is_source(*handle),
                        ChannelEvent::Open { cid, .. }
                        | ChannelEvent::Data { cid, .. }
                        | ChannelEvent::Closed { cid, .. } => self.sink.owns(*cid),
                    };
                    if theirs {
                        self.sink.on_channel(now, &mut self.core, event);
                    } else {
                        self.a2dp.on_channel(now, &mut self.core, event);
                    }
                }
                Client::Avrcp => {
                    let source = matches!(event, ChannelEvent::Incoming { handle, .. } if self.is_source(handle));
                    self.avrcp.on_channel(now, &mut self.core, event, source);
                }
                Client::Rfcomm => self.app.rfcomm.on_channel(now, &mut self.core.l2cap, event),
                Client::Hid => self.hid.on_channel(now, &mut self.core, event),
                Client::App => self.app.channels.on_channel(event),
            },
        }
    }
}

#[cfg(test)]
mod tests;
