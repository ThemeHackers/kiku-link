//! L2CAP channels in basic mode (Core Vol 3 Part A, 4 to 6): opening them
//! from either side, their configuration, and the signaling channel's other
//! requests.
//!
//! A protocol is a client of this module: it opens channels with
//! [`L2cap::open`], or serves a PSM ([`L2cap::serve`]) and answers
//! [`ChannelEvent::Incoming`]. Everything it learns comes as a
//! [`ChannelEvent`] under its [`Client`] name.
//!
//! Both ends configure a channel, each for what it receives, in any order
//! and at the same time. It is open once both requests were accepted.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::l2cap::{
    CID_DYNAMIC_FIRST, CID_SIGNALING, CONFIG_CONTINUATION, ConfigOption, DEFAULT_MTU, MIN_MTU, Parsed, Signal,
    config_result, connection_result, frame, information, parse_frame, parse_signals, reject_reason,
};

use bt_proto::smp::BR_EDR_CHANNEL_BIT;

use crate::acl::Class;
use crate::{Note, Time};

/// Waiting for the answer to a Connection Request (RTX)
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The device said it needs longer (ERTX)
const PENDING_TIMEOUT: Duration = Duration::from_secs(60);
/// A channel the device accepted and has not configured after this: it never
/// will (a Sony ULT WEAR answers within 50 ms, or not at all, #602)
const CONFIG_TIMEOUT: Duration = Duration::from_secs(4);
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// A device that opens a channel is about to encrypt the link itself; over
/// USB its request can arrive before the Encryption Change. Only after this
/// is the link secured from here.
const SECURITY_GRACE: Duration = Duration::from_millis(500);
/// ... and that takes at most this long
const SECURITY_TIMEOUT: Duration = Duration::from_secs(40);
/// Requests of ours a device may refuse before the channel is given up
const CONFIG_TRIES: u32 = 4;
/// Signaling frames of more than this are refused (MTUsig)
const SIGNALING_MTU: usize = 672;
/// Channels of one link a device may open
const MAX_INCOMING: usize = 16;

/// The protocols on top of L2CAP
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Client {
    SdpClient,
    SdpServer,
    A2dp,
    Avrcp,
    Rfcomm,
    Hid,
    /// Channels of the application's own, and its SDP queries
    App,
}

/// What a channel is opened with
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelConfig {
    /// The largest payload we take
    pub mtu: u16,
    /// The flush timeout of what we send, in ms, told to the device; None:
    /// not mentioned
    pub flush_timeout: Option<u16>,
    /// Only on an encrypted link
    pub secure: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// We closed it
    Local,
    /// Likewise, and the device never confirmed it
    Unconfirmed,
    /// The device closed it
    Remote,
    LinkDown,
    /// The device refused the channel (Connection Response result)
    Refused(u16),
    /// The link could not be secured
    Security,
    /// No answer to the Connection Request
    NoAnswer,
    /// The device accepted the channel and never configured it
    ConfigStalled,
    /// No configuration both ends take
    ConfigRefused,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ChannelEvent {
    /// The device wants a channel: [`L2cap::accept`] or [`L2cap::refuse`]
    Incoming {
        cid: u16,
        handle: u16,
        psm: u16,
    },
    /// It is open and takes payloads of up to `mtu` bytes
    Open {
        cid: u16,
        handle: u16,
        mtu: u16,
    },
    Data {
        cid: u16,
        data: Vec<u8>,
    },
    /// It is gone, or never opened
    Closed {
        cid: u16,
        handle: u16,
        reason: CloseReason,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    /// A frame for the link
    Frame {
        handle: u16,
        frame: Vec<u8>,
        class: Class,
    },
    /// The link must be encrypted: [`L2cap::on_security`] tells the result
    Secure {
        handle: u16,
    },
    Event(Client, ChannelEvent),
    /// The answer to [`L2cap::ask_fixed_channels`]: a bit for each of the
    /// first eight
    FixedChannels {
        handle: u16,
        channels: u8,
    },
    /// About the link with this handle
    Note(u16, Note),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Ours, until the link is encrypted
    SecureOut,
    /// Theirs (its request's identifier), until the link is encrypted
    SecureIn {
        id: u8,
        asked: bool,
    },
    /// Theirs, until the client decides
    Deciding {
        id: u8,
    },
    /// Ours, requested with this identifier
    Requested {
        id: u8,
    },
    Configuring,
    Open,
    Closing {
        id: u8,
    },
}

#[derive(Debug)]
struct Channel {
    cid: u16,
    /// The device's channel ID, 0 until known
    remote_cid: u16,
    handle: u16,
    psm: u16,
    client: Client,
    config: ChannelConfig,
    state: State,
    deadline: Option<Time>,
    /// Closed for the client already: only the signaling goes on
    silent: bool,
    /// Our pending Configure Request
    config_id: Option<u8>,
    config_tries: u32,
    /// The device accepted our configuration, and we its
    ours_done: bool,
    theirs_done: bool,
    /// Options of a request that continues in the next one
    partial: Vec<u8>,
    remote_mtu: u16,
}

#[derive(Debug)]
struct Server {
    psm: u16,
    client: Client,
    config: ChannelConfig,
}

#[derive(Debug, Default)]
struct LinkState {
    handle: u16,
    encrypted: bool,
    last_id: u8,
}

#[derive(Debug, Default)]
pub struct L2cap {
    links: Vec<LinkState>,
    channels: Vec<Channel>,
    servers: Vec<Server>,
    last_cid: u16,
    /// The fixed channel for the LE keys of BR/EDR devices is listed
    pairing_channel: bool,
    out: VecDeque<Output>,
}

impl L2cap {
    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    /// Nothing waits for its owner
    pub fn is_idle(&self) -> bool {
        self.out.is_empty()
    }

    /// Whether devices are told of the Security Manager's channel
    pub fn set_pairing_channel(&mut self, listed: bool) {
        self.pairing_channel = listed;
    }

    /// Asks a device which fixed channels it has; its answer may never come
    pub fn ask_fixed_channels(&mut self, handle: u16) {
        self.signal_request(handle, &Signal::InformationRequest { kind: information::FIXED_CHANNELS });
    }

    /// Takes the channels devices open to `psm`; false when another client
    /// does
    pub fn serve(&mut self, psm: u16, client: Client, config: ChannelConfig) -> bool {
        match self.servers.iter().find(|s| s.psm == psm) {
            Some(s) => s.client == client,
            None => {
                self.servers.push(Server { psm, client, config });
                true
            }
        }
    }

    /// Other settings for the channels devices open from now on
    pub fn set_server_config(&mut self, psm: u16, config: ChannelConfig) {
        if let Some(s) = self.servers.iter_mut().find(|s| s.psm == psm) {
            s.config = config;
        }
    }

    /// Takes no more of them; those open stay
    pub fn unserve(&mut self, psm: u16, client: Client) {
        self.servers.retain(|s| s.psm != psm || s.client != client);
    }

    /// Closes every channel of a link; [`L2cap::is_closing`] until the
    /// device has confirmed it
    pub fn close_link(&mut self, now: Time, handle: u16) {
        let all = self.channels.iter().filter(|c| c.handle == handle && !c.silent).map(|c| c.cid);
        for cid in all.collect::<Vec<_>>() {
            self.close(now, cid);
        }
    }

    pub fn is_closing(&self, handle: u16) -> bool {
        self.channels.iter().any(|c| c.handle == handle && matches!(c.state, State::Closing { .. }))
    }

    pub fn on_link_up(&mut self, handle: u16) {
        self.links.retain(|l| l.handle != handle);
        self.links.push(LinkState { handle, ..LinkState::default() });
    }

    pub fn on_link_down(&mut self, handle: u16) {
        self.links.retain(|l| l.handle != handle);
        while let Some(i) = self.channels.iter().position(|c| c.handle == handle) {
            self.remove(i, CloseReason::LinkDown);
        }
    }

    /// The link is encrypted, or could not be
    pub fn on_security(&mut self, now: Time, handle: u16, ok: bool) {
        if let Some(l) = self.links.iter_mut().find(|l| l.handle == handle) {
            l.encrypted = ok;
        }
        let waits = |c: &Channel| c.handle == handle && matches!(c.state, State::SecureOut | State::SecureIn { .. });
        let theirs = |c: &&Channel| c.handle == handle && matches!(c.state, State::SecureIn { .. });
        let held = self.channels.iter().filter(theirs).count();
        if ok && held > 0 {
            self.out.push_back(Output::Note(handle, Note::ChannelsGoOn(held)));
        }
        while let Some(i) = self.channels.iter().position(waits) {
            match (self.channels[i].state, ok) {
                (State::SecureIn { id, .. }, true) => self.ask_client(i, id),
                (State::SecureIn { id, .. }, false) => {
                    self.respond(i, id, connection_result::SECURITY_BLOCK, 0);
                    self.remove(i, CloseReason::Security);
                }
                (_, true) => self.request(now, i),
                (_, false) => self.remove(i, CloseReason::Security),
            }
        }
    }

    /// Opens a channel; None without such a link
    pub fn open(&mut self, now: Time, handle: u16, psm: u16, client: Client, config: ChannelConfig) -> Option<u16> {
        let encrypted = self.links.iter().find(|l| l.handle == handle)?.encrypted;
        let cid = self.new_channel(handle, 0, psm, client, config, State::SecureOut)?;
        let i = self.channels.len() - 1;
        if config.secure && !encrypted {
            self.channels[i].deadline = Some(now + SECURITY_TIMEOUT);
            self.out.push_back(Output::Secure { handle });
        } else {
            self.request(now, i);
        }
        Some(cid)
    }

    /// Takes a channel of [`ChannelEvent::Incoming`]
    pub fn accept(&mut self, now: Time, cid: u16) {
        if let Some((i, id)) = self.deciding(cid) {
            self.respond(i, id, connection_result::SUCCESS, 0);
            self.configure(now, i);
        }
    }

    /// Tells the device that its channel waits until the link is secure:
    /// [`L2cap::accept`] or [`L2cap::refuse`] is still to come
    pub fn hold(&mut self, cid: u16) {
        if let Some((i, id)) = self.deciding(cid) {
            // Authentication pending
            self.respond(i, id, connection_result::PENDING, 1);
        }
    }

    /// Refuses it, with a Connection Response result
    pub fn refuse(&mut self, cid: u16, result: u16) {
        if let Some((i, id)) = self.deciding(cid) {
            self.respond(i, id, result, 0);
            self.channels.remove(i);
        }
    }

    fn deciding(&self, cid: u16) -> Option<(usize, u8)> {
        let i = self.position(cid)?;
        match self.channels[i].state {
            State::Deciding { id } => Some((i, id)),
            _ => None,
        }
    }

    /// Closes a channel; [`ChannelEvent::Closed`] follows, at once unless it
    /// was open
    pub fn close(&mut self, now: Time, cid: u16) {
        let Some(i) = self.position(cid) else { return };
        match self.channels[i].state {
            State::Open => self.disconnect(now, i),
            State::Closing { .. } => {}
            _ => self.give_up(now, i, CloseReason::Local),
        }
    }

    /// Sends a payload; false when the channel is not open or takes less
    pub fn send(&mut self, cid: u16, payload: &[u8], class: Class) -> bool {
        let Some(c) = self.channels.iter().find(|c| c.cid == cid) else { return false };
        if c.state != State::Open || payload.len() > c.remote_mtu.into() {
            return false;
        }
        self.out.push_back(Output::Frame { handle: c.handle, frame: frame(c.remote_cid, payload), class });
        true
    }

    fn position(&self, cid: u16) -> Option<usize> {
        self.channels.iter().position(|c| c.cid == cid && !c.silent)
    }

    fn new_channel(
        &mut self,
        handle: u16,
        remote_cid: u16,
        psm: u16,
        client: Client,
        config: ChannelConfig,
        state: State,
    ) -> Option<u16> {
        // In turn, so that a late frame for a closed channel meets no other
        let mut cid = self.last_cid;
        for _ in 0..=u16::MAX {
            cid = cid.checked_add(1).unwrap_or(0).max(CID_DYNAMIC_FIRST);
            if self.channels.iter().all(|c| c.cid != cid) {
                self.last_cid = cid;
                self.channels.push(Channel {
                    cid,
                    remote_cid,
                    handle,
                    psm,
                    client,
                    config,
                    state,
                    deadline: None,
                    silent: false,
                    config_id: None,
                    config_tries: 0,
                    ours_done: false,
                    theirs_done: false,
                    partial: Vec::new(),
                    remote_mtu: DEFAULT_MTU,
                });
                return Some(cid);
            }
        }
        None
    }

    /// Takes a channel out and tells its client
    fn remove(&mut self, i: usize, reason: CloseReason) {
        let c = self.channels.remove(i);
        // A request the client has not heard of, or a channel it was told
        // about already
        if !c.silent && !matches!(c.state, State::SecureIn { .. }) {
            self.event(c.client, ChannelEvent::Closed { cid: c.cid, handle: c.handle, reason });
        }
    }

    /// Ends a channel that is not open: the client hears it at once, the
    /// device as far as it knows of the channel
    fn give_up(&mut self, now: Time, i: usize, reason: CloseReason) {
        match self.channels[i].state {
            State::Configuring => {
                self.tell_closed(i, reason);
                self.disconnect(now, i);
            }
            // The device may still accept it
            State::Requested { .. } => self.tell_closed(i, reason),
            State::Deciding { id } => {
                self.respond(i, id, connection_result::NO_RESOURCES, 0);
                self.remove(i, reason);
            }
            _ => self.remove(i, reason),
        }
    }

    fn tell_closed(&mut self, i: usize, reason: CloseReason) {
        let c = &mut self.channels[i];
        if !std::mem::replace(&mut c.silent, true) {
            let (client, event) = (c.client, ChannelEvent::Closed { cid: c.cid, handle: c.handle, reason });
            self.event(client, event);
        }
    }

    fn event(&mut self, client: Client, event: ChannelEvent) {
        self.out.push_back(Output::Event(client, event));
    }

    // ---- signaling ----

    fn signal(&mut self, handle: u16, id: u8, signal: &Signal) {
        let frame = frame(CID_SIGNALING, &signal.encode(id));
        self.out.push_back(Output::Frame { handle, frame, class: Class::Control });
    }

    /// Sends a request with a new identifier, and gives it
    fn signal_request(&mut self, handle: u16, signal: &Signal) -> u8 {
        let id = match self.links.iter_mut().find(|l| l.handle == handle) {
            Some(l) => {
                // 0 is not allowed
                l.last_id = l.last_id.checked_add(1).unwrap_or(1);
                l.last_id
            }
            None => 1,
        };
        self.signal(handle, id, signal);
        id
    }

    fn request(&mut self, now: Time, i: usize) {
        let c = &self.channels[i];
        let (handle, signal) = (c.handle, Signal::ConnectionRequest { psm: c.psm, scid: c.cid });
        let id = self.signal_request(handle, &signal);
        let c = &mut self.channels[i];
        c.state = State::Requested { id };
        c.deadline = Some(now + CONNECT_TIMEOUT);
    }

    fn respond(&mut self, i: usize, id: u8, result: u16, status: u16) {
        let c = &self.channels[i];
        let known = matches!(result, connection_result::SUCCESS | connection_result::PENDING);
        let dcid = if known { c.cid } else { 0 };
        let (handle, scid) = (c.handle, c.remote_cid);
        self.signal(handle, id, &Signal::ConnectionResponse { dcid, scid, result, status });
    }

    fn ask_client(&mut self, i: usize, id: u8) {
        let c = &mut self.channels[i];
        c.state = State::Deciding { id };
        c.deadline = None;
        let (client, event) = (c.client, ChannelEvent::Incoming { cid: c.cid, handle: c.handle, psm: c.psm });
        self.event(client, event);
    }

    fn configure(&mut self, now: Time, i: usize) {
        let c = &mut self.channels[i];
        c.state = State::Configuring;
        c.deadline = Some(now + CONFIG_TIMEOUT);
        let mut options = vec![ConfigOption::Mtu(c.config.mtu)];
        options.extend(c.config.flush_timeout.map(ConfigOption::FlushTimeout));
        self.configure_request(i, &options);
    }

    fn configure_request(&mut self, i: usize, options: &[ConfigOption]) {
        let c = &mut self.channels[i];
        c.config_tries += 1;
        let handle = c.handle;
        let signal =
            Signal::ConfigureRequest { dcid: c.remote_cid, flags: 0, options: ConfigOption::encode_all(options) };
        let id = self.signal_request(handle, &signal);
        self.channels[i].config_id = Some(id);
    }

    fn disconnect(&mut self, now: Time, i: usize) {
        let c = &self.channels[i];
        let (handle, signal) = (c.handle, Signal::DisconnectionRequest { dcid: c.remote_cid, scid: c.cid });
        let id = self.signal_request(handle, &signal);
        let c = &mut self.channels[i];
        c.state = State::Closing { id };
        c.deadline = Some(now + DISCONNECT_TIMEOUT);
    }

    /// Both ends have accepted: the channel is open
    fn check_configured(&mut self, i: usize) {
        let c = &mut self.channels[i];
        if c.state == State::Configuring && c.ours_done && c.theirs_done {
            c.state = State::Open;
            c.deadline = None;
            let event = ChannelEvent::Open { cid: c.cid, handle: c.handle, mtu: c.remote_mtu };
            let client = c.client;
            self.event(client, event);
        }
    }

    /// A whole frame from the link
    pub fn on_frame(&mut self, now: Time, handle: u16, frame: &[u8]) {
        let Ok((cid, payload)) = parse_frame(frame) else { return };
        if cid == CID_SIGNALING {
            if payload.len() > SIGNALING_MTU {
                let data = (SIGNALING_MTU as u16).to_le_bytes().to_vec();
                let id = payload.get(1).copied().unwrap_or(0);
                return self.signal(handle, id, &Signal::CommandReject { reason: reject_reason::MTU_EXCEEDED, data });
            }
            for parsed in parse_signals(payload) {
                match parsed {
                    Parsed::Signal { id, signal } => self.on_signal(now, handle, id, signal),
                    // Answering a broken reject would go on for ever
                    Parsed::Unknown { code: 0x01, .. } => {}
                    Parsed::Unknown { id, .. } => {
                        let reject = Signal::CommandReject { reason: reject_reason::NOT_UNDERSTOOD, data: Vec::new() };
                        self.signal(handle, id, &reject);
                    }
                }
            }
            return;
        }
        // Too long for what we said we take: dropped, as is what comes for
        // a channel that is not open
        let open = |c: &&Channel| c.cid == cid && c.handle == handle && c.state == State::Open;
        if let Some(c) = self.channels.iter().find(open)
            && payload.len() <= c.config.mtu.into()
        {
            let client = c.client;
            self.event(client, ChannelEvent::Data { cid, data: payload.to_vec() });
        }
    }

    fn find(&self, handle: u16, cid: u16) -> Option<usize> {
        self.channels.iter().position(|c| c.handle == handle && c.cid == cid)
    }

    fn on_signal(&mut self, now: Time, handle: u16, id: u8, signal: Signal) {
        match signal {
            Signal::ConnectionRequest { psm, scid } => self.on_connection_request(now, handle, id, psm, scid),
            Signal::ConnectionResponse { dcid, result, .. } => {
                self.on_connection_response(now, handle, id, dcid, result);
            }
            Signal::ConfigureRequest { dcid, flags, options } => {
                self.on_configure_request(now, handle, id, dcid, flags, options);
            }
            Signal::ConfigureResponse { flags, result, options, .. } => {
                self.on_configure_response(now, handle, id, flags, result, &options);
            }
            Signal::DisconnectionRequest { dcid, scid } => match self.find(handle, dcid) {
                Some(i) if self.channels[i].remote_cid == scid => {
                    self.signal(handle, id, &Signal::DisconnectionResponse { dcid, scid });
                    let ours = matches!(self.channels[i].state, State::Closing { .. });
                    self.remove(i, if ours { CloseReason::Local } else { CloseReason::Remote });
                }
                Some(_) => {}
                None => self.reject_cid(handle, id, dcid, scid),
            },
            Signal::DisconnectionResponse { .. } => {
                let closing = |c: &Channel| c.handle == handle && c.state == State::Closing { id };
                if let Some(i) = self.channels.iter().position(closing) {
                    self.remove(i, CloseReason::Local);
                }
            }
            Signal::CommandReject { .. } => self.on_reject(now, handle, id),
            Signal::EchoRequest { data } => self.signal(handle, id, &Signal::EchoResponse { data }),
            Signal::InformationRequest { kind } => {
                let (result, data) = match kind {
                    // Fixed channels supported (bit 7), basic mode only
                    information::EXTENDED_FEATURES => (information::SUCCESS, vec![0x80, 0, 0, 0]),
                    information::FIXED_CHANNELS => {
                        // The signaling channel
                        let channels = if self.pairing_channel { 0x02 | BR_EDR_CHANNEL_BIT } else { 0x02 };
                        (information::SUCCESS, vec![channels, 0, 0, 0, 0, 0, 0, 0])
                    }
                    _ => (information::NOT_SUPPORTED, Vec::new()),
                };
                self.signal(handle, id, &Signal::InformationResponse { kind, result, data });
            }
            Signal::InformationResponse { kind: information::FIXED_CHANNELS, result, data } => {
                let known = data.first().filter(|_| result == information::SUCCESS);
                self.out.push_back(Output::FixedChannels { handle, channels: known.copied().unwrap_or(0) });
            }
            // Never asked for
            Signal::EchoResponse { .. } | Signal::InformationResponse { .. } => {}
        }
    }

    fn reject_cid(&mut self, handle: u16, id: u8, local: u16, remote: u16) {
        let mut data = local.to_le_bytes().to_vec();
        data.extend_from_slice(&remote.to_le_bytes());
        self.signal(handle, id, &Signal::CommandReject { reason: reject_reason::INVALID_CID, data });
    }

    fn on_connection_request(&mut self, now: Time, handle: u16, id: u8, psm: u16, scid: u16) {
        let refusal = if scid < CID_DYNAMIC_FIRST {
            Some(connection_result::INVALID_SOURCE_CID)
        } else if self.channels.iter().any(|c| c.handle == handle && c.remote_cid == scid) {
            Some(connection_result::SOURCE_CID_IN_USE)
        } else if self.channels.iter().filter(|c| c.handle == handle).count() >= MAX_INCOMING {
            Some(connection_result::NO_RESOURCES)
        } else {
            None
        };
        let server = self.servers.iter().find(|s| s.psm == psm).map(|s| (s.client, s.config));
        let encrypted = self.links.iter().find(|l| l.handle == handle).map(|l| l.encrypted);
        let (Some((client, config)), Some(encrypted), None) = (server, encrypted, refusal) else {
            let result = refusal.unwrap_or(connection_result::PSM_NOT_SUPPORTED);
            return self.signal(handle, id, &Signal::ConnectionResponse { dcid: 0, scid, result, status: 0 });
        };
        let state = State::SecureIn { id, asked: false };
        if self.new_channel(handle, scid, psm, client, config, state).is_none() {
            return;
        }
        let i = self.channels.len() - 1;
        if config.secure && !encrypted {
            // Authentication pending
            self.respond(i, id, connection_result::PENDING, 1);
            self.channels[i].deadline = Some(now + SECURITY_GRACE);
            self.out.push_back(Output::Note(handle, Note::ChannelWaits));
        } else {
            self.ask_client(i, id);
        }
    }

    fn on_connection_response(&mut self, now: Time, handle: u16, id: u8, dcid: u16, result: u16) {
        let requested = |c: &Channel| c.handle == handle && c.state == State::Requested { id };
        let Some(i) = self.channels.iter().position(requested) else { return };
        match result {
            connection_result::PENDING => self.channels[i].deadline = Some(now + PENDING_TIMEOUT),
            connection_result::SUCCESS if dcid >= CID_DYNAMIC_FIRST => {
                self.channels[i].remote_cid = dcid;
                if self.channels[i].silent {
                    // Given up meanwhile
                    self.disconnect(now, i);
                } else {
                    self.configure(now, i);
                }
            }
            result => self.remove(i, CloseReason::Refused(result)),
        }
    }

    fn on_configure_request(&mut self, now: Time, handle: u16, id: u8, dcid: u16, flags: u16, options: Vec<u8>) {
        let Some(i) = self.find(handle, dcid) else { return self.reject_cid(handle, id, dcid, 0) };
        let c = &mut self.channels[i];
        if !matches!(c.state, State::Configuring | State::Open) {
            // It is closing: the device hears of it anyway
            return;
        }
        let scid = c.remote_cid;
        let answer = |flags, result, options: &[ConfigOption]| Signal::ConfigureResponse {
            scid,
            flags,
            result,
            options: ConfigOption::encode_all(options),
        };
        if c.state == State::Configuring {
            c.deadline = Some(now + CONFIG_TIMEOUT);
        }
        c.partial.extend_from_slice(&options);
        if c.partial.len() > SIGNALING_MTU {
            c.partial.clear();
            return self.signal(handle, id, &answer(0, config_result::REJECTED, &[]));
        }
        if flags & CONFIG_CONTINUATION != 0 {
            return self.signal(handle, id, &answer(CONFIG_CONTINUATION, config_result::SUCCESS, &[]));
        }
        let Ok(options) = ConfigOption::parse_all(&std::mem::take(&mut c.partial)) else {
            return self.signal(handle, id, &answer(0, config_result::REJECTED, &[]));
        };
        let (result, reply) = judge(&options);
        if result == config_result::SUCCESS {
            // The last MTU counts; without one it stays what it was
            for o in &options {
                if let ConfigOption::Mtu(mtu) = o {
                    c.remote_mtu = *mtu;
                }
            }
            c.theirs_done = true;
        }
        self.signal(handle, id, &answer(0, result, &reply));
        self.check_configured(i);
    }

    fn on_configure_response(&mut self, now: Time, handle: u16, id: u8, flags: u16, result: u16, options: &[u8]) {
        let asked = |c: &Channel| c.handle == handle && c.state == State::Configuring && c.config_id == Some(id);
        let Some(i) = self.channels.iter().position(asked) else { return };
        self.channels[i].deadline = Some(now + CONFIG_TIMEOUT);
        match result {
            config_result::PENDING => {}
            config_result::SUCCESS if flags & CONFIG_CONTINUATION != 0 => {
                // The rest of the answer comes for an empty request
                if self.channels[i].config_tries < CONFIG_TRIES {
                    self.configure_request(i, &[]);
                } else {
                    self.give_up(now, i, CloseReason::ConfigRefused);
                }
            }
            config_result::SUCCESS => {
                let c = &mut self.channels[i];
                c.config_id = None;
                c.ours_done = true;
                self.check_configured(i);
            }
            config_result::UNACCEPTABLE | config_result::UNKNOWN_OPTIONS
                if self.channels[i].config_tries < CONFIG_TRIES =>
            {
                let c = &mut self.channels[i];
                let wanted = ConfigOption::parse_all(options).unwrap_or_default();
                let mtu = wanted.iter().find_map(|o| match o {
                    ConfigOption::Mtu(mtu) if result == config_result::UNACCEPTABLE => Some(*mtu),
                    _ => None,
                });
                // The device's MTU, if it names one; nothing but the MTU
                // from now on
                c.config.mtu = mtu.unwrap_or(c.config.mtu).max(MIN_MTU);
                c.config.flush_timeout = None;
                let mtu = c.config.mtu;
                self.configure_request(i, &[ConfigOption::Mtu(mtu)]);
            }
            _ => self.give_up(now, i, CloseReason::ConfigRefused),
        }
    }

    /// The device did not understand a request of ours, or knows no such
    /// channel
    fn on_reject(&mut self, now: Time, handle: u16, id: u8) {
        let about = |c: &Channel| {
            c.handle == handle
                && match c.state {
                    State::Requested { id: i } | State::Closing { id: i } => i == id,
                    State::Configuring => c.config_id == Some(id),
                    _ => false,
                }
        };
        let Some(i) = self.channels.iter().position(about) else { return };
        match self.channels[i].state {
            State::Closing { .. } => self.remove(i, CloseReason::Local),
            State::Requested { .. } => self.remove(i, CloseReason::Refused(connection_result::PSM_NOT_SUPPORTED)),
            _ => self.give_up(now, i, CloseReason::ConfigRefused),
        }
    }

    pub fn next_timeout(&self) -> Option<Time> {
        self.channels.iter().filter_map(|c| c.deadline).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        while let Some(i) = self.channels.iter().position(|c| c.deadline.is_some_and(|t| t <= now)) {
            let c = &mut self.channels[i];
            let handle = c.handle;
            match c.state {
                State::SecureIn { id, asked: false } => {
                    c.state = State::SecureIn { id, asked: true };
                    c.deadline = Some(now + SECURITY_TIMEOUT);
                    self.out.push_back(Output::Secure { handle });
                }
                State::SecureIn { id, asked: true } => {
                    self.respond(i, id, connection_result::SECURITY_BLOCK, 0);
                    self.remove(i, CloseReason::Security);
                }
                State::SecureOut => self.remove(i, CloseReason::Security),
                State::Requested { .. } => self.remove(i, CloseReason::NoAnswer),
                State::Configuring => {
                    let note = Note::ConfigStalled { cid: c.cid, after: CONFIG_TIMEOUT };
                    self.out.push_back(Output::Note(handle, note));
                    self.give_up(now, i, CloseReason::ConfigStalled);
                }
                State::Closing { .. } => self.remove(i, CloseReason::Unconfirmed),
                State::Deciding { .. } | State::Open => c.deadline = None,
            }
        }
    }
}

/// Our answer to the options a device asks for: the result, and the options
/// that go with it
fn judge(options: &[ConfigOption]) -> (u16, Vec<ConfigOption>) {
    let unknown: Vec<ConfigOption> = options
        .iter()
        .filter_map(|o| match o {
            // Named without their values; hints may be ignored
            ConfigOption::Other { kind, .. } if kind & 0x80 == 0 => {
                Some(ConfigOption::Other { kind: *kind, data: Vec::new() })
            }
            _ => None,
        })
        .collect();
    if !unknown.is_empty() {
        return (config_result::UNKNOWN_OPTIONS, unknown);
    }
    let mut refused = Vec::new();
    for o in options {
        match o {
            ConfigOption::Mtu(mtu) if *mtu < MIN_MTU => refused.push(ConfigOption::Mtu(MIN_MTU)),
            // Guaranteed service: best effort is all there is
            ConfigOption::Qos { service: 2, data } => {
                let mut data = data.clone();
                data[1] = 1;
                refused.push(ConfigOption::Qos { service: 1, data });
            }
            // Basic mode only
            ConfigOption::Retransmission { mode, .. } if *mode != 0 => {
                refused.push(ConfigOption::Retransmission { mode: 0, data: vec![0; 9] });
            }
            _ => {}
        }
    }
    if !refused.is_empty() {
        return (config_result::UNACCEPTABLE, refused);
    }
    // What was accepted, named again
    let accepted = options.iter().filter(|o| matches!(o, ConfigOption::Mtu(_) | ConfigOption::FlushTimeout(_)));
    (config_result::SUCCESS, accepted.cloned().collect())
}

#[cfg(test)]
mod tests;
