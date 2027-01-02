//! One AVDTP signaling connection to a device (AVDTP 1.3), and the stream on
//! it, with this side as the source; or as the sink, which only answers
//! ([`Session::sink`]).
//!
//! The session reads and writes the packets of the signaling channel; its
//! owner opens and closes the L2CAP channels it asks for. One command of
//! ours is under way at a time, and only the response with its label and its
//! signal ends the wait: some headsets answer OPEN with a stray reject of
//! another signal first. What the device asks for is answered at any time.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::avdtp::{
    Assembler, Capability, MAX_SEID, MEDIA_AUDIO, Message, MessageKind, SepInfo, category, error, parse_seid,
    seid_byte, signal,
};
use bt_proto::rtp;

use crate::Time;

/// Setting up a stream: some headphones take seconds
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);
/// Ending one: gone on with after this
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// The device opens or closes the media channel after its own OPEN, CLOSE
/// or ABORT
const DEVICE_MEDIA_TIMEOUT: Duration = Duration::from_secs(5);
/// The least a codec's capability holds (SBC's 4 bytes); what a vendor codec
/// is told by: its vendor and codec ID
const VENDOR_CODEC: u8 = 0xFF;
const VENDOR_ID_LEN: usize = 6;

/// A stream endpoint of this side. Its SEID is its place in the list,
/// from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEndpoint {
    /// AVDTP media codec type
    pub codec_type: u8,
    /// The media codec information offered
    pub info: Vec<u8>,
}

/// An audio sink endpoint of the device
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEndpoint {
    pub seid: u8,
    /// Another device streams to it
    pub in_use: bool,
    pub codec_type: u8,
    pub info: Vec<u8>,
    pub delay_reporting: bool,
    /// The device's content protection takes part in the configuration only
    /// if a codec's user asks for it; listed for the log
    pub content_protection: bool,
}

/// A stream to configure
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamConfig {
    pub local_seid: u8,
    pub remote_seid: u8,
    pub codec_type: u8,
    pub info: Vec<u8>,
    /// The device tells its playout delay; only if both ends list it
    pub delay_reporting: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The device refused, with the AVDTP error code
    Rejected(u8),
    NoAnswer,
    /// Not possible in the state the stream is in
    BadState,
    /// The media channel did not open
    MediaChannel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Discover,
    Configure,
    Start,
    Suspend,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionEvent {
    Discovered(Vec<RemoteEndpoint>),
    /// The device set an endpoint up; told by a sink only
    Configured(StreamConfig),
    /// The media channel is up; packets may have this many bytes
    Opened {
        config: StreamConfig,
        mtu: u16,
        by_device: bool,
    },
    Started {
        by_device: bool,
    },
    Suspended {
        by_device: bool,
    },
    Closed {
        by_device: bool,
    },
    Failed(Step, Failure),
    /// In 0.1 ms
    Delay(u16),
    /// An answer to nothing that was asked was ignored
    Stray {
        signal: u8,
        awaited: u8,
    },
}

/// A command one end refused, with the AVDTP error code
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    pub signal: u8,
    pub code: u8,
    /// This side refused the device's command
    pub by_us: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    /// A packet for the signaling channel
    Send(Vec<u8>),
    OpenMedia,
    CloseMedia,
    Event(SessionEvent),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    /// SET_CONFIGURATION is under way
    Configuring,
    /// The device configured the stream and has not opened it yet
    Configured,
    /// OPEN is under way
    Opening,
    /// Opened: the media channel is not up yet
    WaitMedia,
    Open,
    Starting,
    Streaming,
    Suspending,
    /// CLOSE or ABORT is under way
    Closing,
    /// Closed: the media channel is not down yet
    WaitMediaClosed,
}

#[derive(Debug)]
struct Pending {
    label: u8,
    signal: u8,
    deadline: Time,
}

#[derive(Debug)]
struct Discovery {
    /// Endpoints still to be asked
    seps: VecDeque<SepInfo>,
    found: Vec<RemoteEndpoint>,
    /// GET_ALL_CAPABILITIES (AVDTP 1.3) or GET_CAPABILITIES
    all: bool,
}

#[derive(Debug)]
pub struct Session {
    local: Vec<LocalEndpoint>,
    /// This side plays, the device is the source
    sink: bool,
    /// Payload the signaling channel takes
    mtu: usize,
    assembler: Assembler,
    label: u8,
    pending: Option<Pending>,
    /// Our commands that wait for the pending one's answer
    commands: VecDeque<(u8, Vec<u8>)>,
    discovery: Option<Discovery>,
    state: State,
    /// The stream's configuration, while there is one
    stream: Option<StreamConfig>,
    by_device: bool,
    media_up: bool,
    /// What the media channel takes
    media_mtu: u16,
    /// Waiting for the device to open or close the media channel
    media_deadline: Option<Time>,
    /// Configured once the present stream is closed
    next_stream: Option<StreamConfig>,
    sequence: u16,
    /// The last packet's
    refusal: Option<Refusal>,
    out: VecDeque<Output>,
}

impl Session {
    pub fn new(local: Vec<LocalEndpoint>, mtu: u16) -> Session {
        Session {
            local,
            sink: false,
            mtu: mtu.into(),
            assembler: Assembler::default(),
            label: 0,
            pending: None,
            commands: VecDeque::new(),
            discovery: None,
            state: State::Idle,
            stream: None,
            by_device: false,
            media_up: false,
            media_mtu: 0,
            media_deadline: None,
            next_stream: None,
            sequence: 0,
            refusal: None,
            out: VecDeque::new(),
        }
    }

    /// One whose endpoints take a stream
    pub fn sink(local: Vec<LocalEndpoint>, mtu: u16) -> Session {
        Session { sink: true, ..Session::new(local, mtu) }
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    /// What was refused with the packet given last
    pub fn take_refusal(&mut self) -> Option<Refusal> {
        self.refusal.take()
    }

    pub fn is_streaming(&self) -> bool {
        self.state == State::Streaming
    }

    /// There is a stream, in whatever state
    pub fn has_stream(&self) -> bool {
        self.state != State::Idle
    }

    /// The device opens the media channel next, not we
    pub fn expects_media(&self) -> bool {
        self.state == State::WaitMedia && self.by_device && !self.media_up
    }

    fn event(&mut self, e: SessionEvent) {
        self.out.push_back(Output::Event(e));
    }

    fn fail(&mut self, step: Step, failure: Failure) {
        self.event(SessionEvent::Failed(step, failure));
    }

    // ---- what this side asks for ----

    /// Finds the device's audio sinks and what each can do
    pub fn discover(&mut self, now: Time, all: bool) {
        if self.discovery.is_none() {
            self.discovery = Some(Discovery { seps: VecDeque::new(), found: Vec::new(), all });
            self.command(now, signal::DISCOVER, Vec::new());
        }
    }

    /// Configures and opens a stream; a stream there is gets closed first,
    /// unless it is the same: headphones that connect by themselves often
    /// set up what they played last
    pub fn configure(&mut self, now: Time, config: StreamConfig) {
        let known = (1..=self.local.len()).contains(&config.local_seid.into());
        let same = |s: &StreamConfig| {
            (s.local_seid, s.remote_seid, s.codec_type) == (config.local_seid, config.remote_seid, config.codec_type)
                && s.info == config.info
        };
        match self.state {
            State::Open | State::Streaming
                if self.next_stream.is_none() && self.by_device && self.stream.as_ref().is_some_and(same) =>
            {
                let mtu = self.media_mtu;
                self.event(SessionEvent::Opened { config, mtu, by_device: false });
            }
            _ if !known || self.next_stream.is_some() => self.fail(Step::Configure, Failure::BadState),
            State::Idle => self.set_configuration(now, config),
            State::Configured | State::WaitMedia | State::Open | State::Streaming => {
                self.next_stream = Some(config);
                self.close(now);
            }
            State::Closing | State::WaitMediaClosed => self.next_stream = Some(config),
            _ => self.fail(Step::Configure, Failure::BadState),
        }
    }

    fn set_configuration(&mut self, now: Time, config: StreamConfig) {
        let mut data = vec![seid_byte(config.remote_seid), seid_byte(config.local_seid)];
        data.extend(Capability::encode_all(&capabilities(config.codec_type, &config.info, config.delay_reporting)));
        self.state = State::Configuring;
        self.stream = Some(config);
        self.by_device = false;
        self.command(now, signal::SET_CONFIGURATION, data);
    }

    pub fn start(&mut self, now: Time) {
        match self.state {
            State::Open => self.stream_command(now, signal::START, State::Starting),
            State::Streaming => self.event(SessionEvent::Started { by_device: false }),
            _ => self.fail(Step::Start, Failure::BadState),
        }
    }

    pub fn suspend(&mut self, now: Time) {
        match self.state {
            State::Streaming => self.stream_command(now, signal::SUSPEND, State::Suspending),
            State::Open => self.event(SessionEvent::Suspended { by_device: false }),
            _ => self.fail(Step::Suspend, Failure::BadState),
        }
    }

    /// Closes the stream; [`SessionEvent::Closed`] always follows, unless
    /// another one was to be configured
    pub fn close(&mut self, now: Time) {
        match self.state {
            State::Idle => self.event(SessionEvent::Closed { by_device: false }),
            State::Open | State::Starting | State::Streaming | State::Suspending => {
                self.stream_command(now, signal::CLOSE, State::Closing);
            }
            State::Configuring | State::Configured | State::Opening | State::WaitMedia => self.abort(now),
            State::Closing | State::WaitMediaClosed => {}
        }
    }

    fn abort(&mut self, now: Time) {
        self.stream_command(now, signal::ABORT, State::Closing);
    }

    /// A command about the stream's endpoint
    fn stream_command(&mut self, now: Time, signal: u8, state: State) {
        self.state = state;
        let seid = self.stream.as_ref().map_or(0, |s| s.remote_seid);
        self.command(now, signal, vec![seid_byte(seid)]);
    }

    /// The header of the next media packet
    pub fn rtp_header(&mut self, timestamp: u32, marker: bool) -> [u8; rtp::HEADER_SIZE] {
        let sequence = self.sequence;
        self.sequence = sequence.wrapping_add(1);
        rtp::Header { marker, payload_type: rtp::PAYLOAD_TYPE, sequence, timestamp, ssrc: 1 }.to_bytes()
    }

    fn command(&mut self, now: Time, signal: u8, data: Vec<u8>) {
        self.commands.push_back((signal, data));
        self.send_next(now);
    }

    fn send_next(&mut self, now: Time) {
        if self.pending.is_some() {
            return;
        }
        let Some((signal, data)) = self.commands.pop_front() else { return };
        let label = self.label;
        self.label = (label + 1) & 0x0F;
        let wait = match signal {
            signal::SUSPEND | signal::CLOSE | signal::ABORT => CLOSE_TIMEOUT,
            _ => RESPONSE_TIMEOUT,
        };
        self.pending = Some(Pending { label, signal, deadline: now + wait });
        self.send(Message { label, kind: MessageKind::Command, signal, data });
    }

    fn send(&mut self, message: Message) {
        self.out.extend(message.packets(self.mtu).into_iter().map(Output::Send));
    }

    // ---- the media channel ----

    /// It is open and takes this many bytes
    pub fn on_media_open(&mut self, mtu: u16) {
        self.media_up = true;
        self.media_mtu = mtu;
        if self.state == State::WaitMedia {
            self.state = State::Open;
            self.media_deadline = None;
            self.sequence = 0;
            if let Some(config) = self.stream.clone() {
                let by_device = self.by_device;
                self.event(SessionEvent::Opened { config, mtu, by_device });
            }
        }
    }

    /// It is closed, or did not open
    pub fn on_media_closed(&mut self, now: Time) {
        self.media_up = false;
        match self.state {
            State::Idle | State::Configuring | State::Configured | State::Opening => {}
            State::WaitMedia => {
                if !self.by_device {
                    self.fail(Step::Configure, Failure::MediaChannel);
                }
                self.abort(now);
            }
            // The answer to CLOSE is still to come
            State::Closing => {}
            State::WaitMediaClosed => self.ended(now),
            // Without a CLOSE: the stream is gone all the same
            State::Open | State::Starting | State::Streaming | State::Suspending => {
                self.by_device = true;
                self.ended(now);
            }
        }
    }

    /// CLOSE or ABORT is answered, by either side
    fn closed(&mut self, now: Time) {
        if self.media_up {
            self.state = State::WaitMediaClosed;
            if self.by_device {
                self.media_deadline = Some(now + DEVICE_MEDIA_TIMEOUT);
            } else {
                self.out.push_back(Output::CloseMedia);
            }
        } else {
            // One that is still opening is not wanted any more
            if !self.by_device {
                self.out.push_back(Output::CloseMedia);
            }
            self.ended(now);
        }
    }

    fn ended(&mut self, now: Time) {
        self.state = State::Idle;
        self.stream = None;
        self.media_deadline = None;
        // Commands about the stream that did not go out; discovery goes on
        self.commands
            .retain(|c| matches!(c.0, signal::DISCOVER | signal::GET_CAPABILITIES | signal::GET_ALL_CAPABILITIES));
        match self.next_stream.take() {
            Some(config) => self.set_configuration(now, config),
            None => {
                let by_device = self.by_device;
                self.event(SessionEvent::Closed { by_device });
            }
        }
    }

    // ---- what comes from the device ----

    /// A packet of the signaling channel
    pub fn on_packet(&mut self, now: Time, packet: &[u8]) {
        let Ok(Some(message)) = self.assembler.push(packet) else { return };
        if message.kind == MessageKind::Command {
            self.on_command(now, message);
            return;
        }
        let ours = |p: &mut Pending| {
            p.label == message.label && (p.signal == message.signal || message.kind == MessageKind::GeneralReject)
        };
        let Some(pending) = self.pending.take_if(ours) else {
            if let Some(p) = &self.pending {
                self.event(SessionEvent::Stray { signal: message.signal, awaited: p.signal });
            }
            return;
        };
        let result = match message.kind {
            MessageKind::Accept => Ok(message.data),
            MessageKind::GeneralReject => Err(Failure::Rejected(error::NOT_SUPPORTED_COMMAND)),
            // The error code comes last, after the category or SEID
            _ => Err(Failure::Rejected(message.data.last().copied().unwrap_or(0))),
        };
        // Older devices do not know GET_ALL_CAPABILITIES: asked the old way
        // then, nothing went wrong
        if let Err(Failure::Rejected(code)) = result
            && pending.signal != signal::GET_ALL_CAPABILITIES
        {
            self.refusal = Some(Refusal { signal: pending.signal, code, by_us: false });
        }
        self.on_response(now, pending.signal, result);
        self.send_next(now);
    }

    fn on_response(&mut self, now: Time, signal: u8, result: Result<Vec<u8>, Failure>) {
        match signal {
            signal::DISCOVER | signal::GET_CAPABILITIES | signal::GET_ALL_CAPABILITIES => {
                self.on_discovery(now, signal, result);
            }
            signal::CLOSE if self.state == State::Closing => match result {
                Ok(_) => self.closed(now),
                Err(_) => self.abort(now),
            },
            // Whatever the answer, the stream is over
            signal::ABORT if self.state == State::Closing => self.closed(now),
            signal::SET_CONFIGURATION if self.state == State::Configuring => match result {
                Ok(_) => self.stream_command(now, signal::OPEN, State::Opening),
                Err(f) => {
                    self.fail(Step::Configure, f);
                    if f == Failure::NoAnswer {
                        // It may have taken the configuration
                        self.abort(now);
                    } else {
                        self.state = State::Idle;
                        self.stream = None;
                    }
                }
            },
            signal::OPEN if self.state == State::Opening => match result {
                Ok(_) => {
                    self.state = State::WaitMedia;
                    self.out.push_back(Output::OpenMedia);
                }
                Err(f) => {
                    self.fail(Step::Configure, f);
                    self.abort(now);
                }
            },
            signal::START if self.state == State::Starting => match result {
                Ok(_) => {
                    self.state = State::Streaming;
                    self.event(SessionEvent::Started { by_device: false });
                }
                Err(f) => {
                    self.state = State::Open;
                    self.fail(Step::Start, f);
                }
            },
            signal::SUSPEND if self.state == State::Suspending => match result {
                Ok(_) => {
                    self.state = State::Open;
                    self.event(SessionEvent::Suspended { by_device: false });
                }
                Err(f) => {
                    self.state = State::Streaming;
                    self.fail(Step::Suspend, f);
                }
            },
            // The device was faster with the same, or the stream is gone
            _ => {}
        }
    }

    fn on_discovery(&mut self, now: Time, signal: u8, result: Result<Vec<u8>, Failure>) {
        let Some(d) = self.discovery.as_mut() else { return };
        match (signal, result) {
            (_, Err(Failure::NoAnswer)) => {
                self.discovery = None;
                return self.fail(Step::Discover, Failure::NoAnswer);
            }
            (signal::DISCOVER, Ok(data)) => {
                let mut seen = [false; MAX_SEID as usize + 1];
                // One the device streams from here is in use as well, by us
                let ours = self.stream.as_ref().map(|s| s.remote_seid);
                d.seps = SepInfo::parse_all(&data)
                    .into_iter()
                    .filter(|s| s.sink && s.media_type == MEDIA_AUDIO)
                    .filter(|s| !std::mem::replace(&mut seen[usize::from(s.seid)], true))
                    .map(|s| SepInfo { in_use: s.in_use && ours != Some(s.seid), ..s })
                    .collect();
            }
            (signal::DISCOVER, Err(f)) => {
                self.discovery = None;
                return self.fail(Step::Discover, f);
            }
            // Older than its SDP record says: this endpoint once more
            (signal::GET_ALL_CAPABILITIES, Err(_)) => d.all = false,
            (_, answer) => {
                // An endpoint whose capabilities cannot be read is left out
                if let Some(sep) = d.seps.pop_front()
                    && let Ok(data) = answer
                    && let Some(endpoint) = remote_endpoint(sep, &data)
                {
                    d.found.push(endpoint);
                }
            }
        }
        match d.seps.front() {
            Some(sep) => {
                let signal = if d.all { signal::GET_ALL_CAPABILITIES } else { signal::GET_CAPABILITIES };
                let data = vec![seid_byte(sep.seid)];
                self.command(now, signal, data);
            }
            None => {
                let found = std::mem::take(&mut d.found);
                self.discovery = None;
                self.event(SessionEvent::Discovered(found));
            }
        }
    }

    fn on_command(&mut self, now: Time, m: Message) {
        let (label, signal) = (m.label, m.signal);
        // What a refusal names in front of the error code
        let mut context = Vec::new();
        let result = self.handle_command(now, signal, &m.data, &mut context);
        let (kind, data) = match result {
            Some(Ok(data)) => (MessageKind::Accept, data),
            Some(Err(code)) => {
                context.push(code);
                (MessageKind::Reject, context)
            }
            None if signal == signal::ABORT => return,
            None => (MessageKind::GeneralReject, Vec::new()),
        };
        if kind != MessageKind::Accept {
            let code = data.last().copied().unwrap_or(error::NOT_SUPPORTED_COMMAND);
            self.refusal = Some(Refusal { signal, code, by_us: true });
        }
        // The answer goes out before what follows from it
        let follows = std::mem::take(&mut self.out);
        self.send(Message { label, kind, signal, data });
        self.out.extend(follows);
    }

    /// The answer to a device's command: accept with this data, reject with
    /// this error; None: the signal is unknown (or ABORT not answered)
    fn handle_command(
        &mut self,
        now: Time,
        signal: u8,
        data: &[u8],
        context: &mut Vec<u8>,
    ) -> Option<Result<Vec<u8>, u8>> {
        let seid = data.first().map(|b| parse_seid(*b));
        let of_stream = seid.is_some() && seid == self.stream.as_ref().map(|s| s.local_seid);
        let endpoint = seid.and_then(|s| self.local.get(usize::from(s).checked_sub(1)?));
        Some(match signal {
            signal::DISCOVER => Ok(SepInfo::encode_all(&self.local_seps())),
            signal::GET_CAPABILITIES | signal::GET_ALL_CAPABILITIES => match endpoint {
                _ if data.len() != 1 => Err(error::BAD_LENGTH),
                Some(e) => {
                    // A sink's delay is not told
                    let all = signal == signal::GET_ALL_CAPABILITIES && !self.sink;
                    Ok(Capability::encode_all(&capabilities(e.codec_type, &e.info, all)))
                }
                None => Err(error::BAD_ACP_SEID),
            },
            signal::SET_CONFIGURATION => match self.device_configures(data) {
                Ok(config) => {
                    if self.sink {
                        self.event(SessionEvent::Configured(config.clone()));
                    }
                    self.stream = Some(config);
                    self.by_device = true;
                    self.state = State::Configured;
                    Ok(Vec::new())
                }
                Err((category, code)) => {
                    context.push(category);
                    Err(code)
                }
            },
            signal::GET_CONFIGURATION => match &self.stream {
                _ if data.len() != 1 => Err(error::BAD_LENGTH),
                Some(s) if of_stream => {
                    Ok(Capability::encode_all(&capabilities(s.codec_type, &s.info, s.delay_reporting)))
                }
                _ if endpoint.is_some() => Err(error::SEP_NOT_IN_USE),
                _ => Err(error::BAD_ACP_SEID),
            },
            signal::RECONFIGURE => {
                context.push(0);
                Err(error::NOT_SUPPORTED_COMMAND)
            }
            signal::OPEN => match self.state {
                _ if endpoint.is_none() => Err(error::BAD_ACP_SEID),
                State::Configured if of_stream => {
                    self.state = State::WaitMedia;
                    self.media_deadline = Some(now + DEVICE_MEDIA_TIMEOUT);
                    Ok(Vec::new())
                }
                _ => Err(error::BAD_STATE),
            },
            signal::START | signal::SUSPEND => {
                context.push(seid_byte(seid.unwrap_or(0)));
                // Several streams may be named; there is one
                if endpoint.is_none() || data.iter().any(|b| Some(parse_seid(*b)) != seid) {
                    return Some(Err(if data.is_empty() { error::BAD_LENGTH } else { error::BAD_ACP_SEID }));
                }
                match (signal, self.state) {
                    _ if !of_stream => Err(error::BAD_STATE),
                    (signal::START, State::Open | State::Starting) => {
                        self.state = State::Streaming;
                        self.event(SessionEvent::Started { by_device: true });
                        Ok(Vec::new())
                    }
                    (signal::SUSPEND, State::Streaming | State::Suspending) => {
                        self.state = State::Open;
                        self.event(SessionEvent::Suspended { by_device: true });
                        Ok(Vec::new())
                    }
                    _ => Err(error::BAD_STATE),
                }
            }
            signal::CLOSE => match self.state {
                _ if endpoint.is_none() => Err(error::BAD_ACP_SEID),
                State::Open | State::Starting | State::Streaming | State::Suspending | State::Closing if of_stream => {
                    self.device_closes(now);
                    Ok(Vec::new())
                }
                _ => Err(error::BAD_STATE),
            },
            signal::ABORT => {
                endpoint?;
                if of_stream && self.state != State::WaitMediaClosed {
                    self.device_closes(now);
                }
                Ok(Vec::new())
            }
            signal::SECURITY_CONTROL => Err(error::NOT_SUPPORTED_COMMAND),
            signal::DELAY_REPORT => match data {
                [_, hi, lo] if of_stream => {
                    self.event(SessionEvent::Delay(u16::from_be_bytes([*hi, *lo])));
                    Ok(Vec::new())
                }
                [_, _, _] => Err(if endpoint.is_some() { error::BAD_STATE } else { error::BAD_ACP_SEID }),
                _ => Err(error::BAD_LENGTH),
            },
            _ => return None,
        })
    }

    fn device_closes(&mut self, now: Time) {
        self.by_device = true;
        self.closed(now);
    }

    fn local_seps(&self) -> Vec<SepInfo> {
        let used = self.stream.as_ref().map(|s| s.local_seid);
        (1..=MAX_SEID)
            .take(self.local.len())
            .map(|seid| SepInfo { seid, in_use: used == Some(seid), media_type: MEDIA_AUDIO, sink: self.sink })
            .collect()
    }

    /// The stream a SET_CONFIGURATION of the device asks for, or the
    /// category and error of the refusal
    fn device_configures(&self, data: &[u8]) -> Result<StreamConfig, (u8, u8)> {
        let [acp, int, rest @ ..] = data else { return Err((0, error::BAD_LENGTH)) };
        let (local_seid, remote_seid) = (parse_seid(*acp), parse_seid(*int));
        let local = usize::from(local_seid).checked_sub(1).and_then(|i| self.local.get(i));
        let Some(local) = local else { return Err((0, error::BAD_ACP_SEID)) };
        if self.state != State::Idle {
            return Err((0, error::SEP_IN_USE));
        }
        let services = Capability::parse_all(rest).map_err(|_| (0, error::BAD_PAYLOAD_FORMAT))?;
        let mut codec = None;
        let mut delay_reporting = false;
        for s in &services {
            match s.category {
                category::MEDIA_TRANSPORT => {}
                category::DELAY_REPORTING if !self.sink => delay_reporting = true,
                category::MEDIA_CODEC => codec = s.as_audio_codec(),
                // Not offered
                c => return Err((c, error::UNSUPPORTED_CONFIGURATION)),
            }
        }
        let matches = |(codec_type, info): &(u8, &[u8])| {
            *codec_type == local.codec_type
                && info.len() == local.info.len()
                && (*codec_type != VENDOR_CODEC || info.get(..VENDOR_ID_LEN) == local.info.get(..VENDOR_ID_LEN))
        };
        let Some((codec_type, info)) = codec.filter(matches) else {
            return Err((category::MEDIA_CODEC, error::UNSUPPORTED_CONFIGURATION));
        };
        Ok(StreamConfig { local_seid, remote_seid, codec_type, info: info.to_vec(), delay_reporting })
    }

    // ---- time ----

    pub fn next_timeout(&self) -> Option<Time> {
        self.pending.as_ref().map(|p| p.deadline).into_iter().chain(self.media_deadline).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        if let Some(p) = self.pending.take_if(|p| p.deadline <= now) {
            self.on_response(now, p.signal, Err(Failure::NoAnswer));
            self.send_next(now);
        }
        if self.media_deadline.take_if(|t| *t <= now).is_some() {
            match self.state {
                State::WaitMedia => self.abort(now),
                State::WaitMediaClosed => self.out.push_back(Output::CloseMedia),
                _ => {}
            }
        }
    }
}

fn capabilities(codec_type: u8, info: &[u8], delay_reporting: bool) -> Vec<Capability> {
    let mut caps = vec![Capability::new(category::MEDIA_TRANSPORT), Capability::audio_codec(codec_type, info)];
    if delay_reporting {
        caps.push(Capability::new(category::DELAY_REPORTING));
    }
    caps
}

fn remote_endpoint(sep: SepInfo, data: &[u8]) -> Option<RemoteEndpoint> {
    let caps = Capability::parse_all(data).ok()?;
    let (codec_type, info) = caps.iter().find_map(Capability::as_audio_codec)?;
    let has = |category| caps.iter().any(|c| c.category == category);
    Some(RemoteEndpoint {
        seid: sep.seid,
        in_use: sep.in_use,
        codec_type,
        info: info.to_vec(),
        delay_reporting: has(category::DELAY_REPORTING),
        content_protection: has(category::CONTENT_PROTECTION),
    })
}

#[cfg(test)]
mod tests;
