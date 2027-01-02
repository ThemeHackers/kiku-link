//! BlueCaster's own Bluetooth host stack, running: one thread owns the
//! engine (bt-engine) and the transport, and every call comes to it as a
//! message.
//!
//! [`Stack`]'s calls wait for their answer, each for a limited time, so
//! they are not for the thread that encodes audio: that one has the
//! [`MediaSink`], which never waits. The [`Observer`] is told of everything
//! that happens, asked for or not.
//!
//! [`run_tool`] runs a chip tool in place of a stack.
//!
//! What to do about a failure (try again, drop a key, connect to somebody
//! else) is not decided here: that is bt-stack-host's part.

#![forbid(unsafe_code)]

mod bad_channels;
mod channels;
mod esco_watch;
mod hid;
mod iso;
mod le;
mod loader;
mod media;
mod playback;
mod run;
mod sco;
#[cfg(test)]
mod tests;
mod tool;
mod voice;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use bt_hci::capture::HciCapture;
use bt_hci::{HostSink, TransportSource, UsbNeeds};
use media_queue::{LinkStats, MediaSink};

use bad_channels::Policy;

pub use bt_engine::a2dp::ConnectFailure;
pub use bt_engine::app::SendError;
pub use bt_engine::avdtp::{Failure, LocalEndpoint, RemoteEndpoint, SessionEvent, Step, StreamConfig};
pub use bt_engine::avrcp::AvrcpEvent;
pub use bt_engine::channels::{End, Target};
pub use bt_engine::details::Detail;
pub use bt_engine::hci::{ControllerInfo, Fault, OPTIONAL_TIMEOUT};
pub use bt_engine::hfp::{HfpEvent, NO_SCO_PATH, Refusal};
pub use bt_engine::hid::HidEvent;
pub use bt_engine::inquiry::{InquiryEvent, PagingHint};
pub use bt_engine::iso::{Advertising, Connectable, Event as IsoEvent, Iso};
pub use bt_engine::le::att::{Answer as GattAnswer, Characteristic, NO_ANSWER, Operation, Service, property};
pub use bt_engine::le::coc::{Event as LeChannelEvent, OpenFailure};
pub use bt_engine::le::link::ConnectFailure as LeConnectFailure;
pub use bt_engine::le::{AdvReport, ConnectionParams, CrossFailure, Event as LeEvent, LeAddr, ScanTiming};
pub use bt_engine::sdp::QueryError;
pub use bt_engine::sink::SinkEvent;
pub use bt_engine::smp::crypto::resolves;
pub use bt_engine::smp::{Bond, Failure as PairFailure, Passkey};
pub use bt_engine::{Config, Event, Note, Role};
pub use bt_proto::BdAddr;
pub use bt_proto::att::Uuid;
pub use bt_proto::avrcp::operation;
pub use bt_proto::hci::iso::{BigParams, CigParams, CisEstablished, CisParams, CisRequest};
pub use bt_proto::hci::status;
pub use bt_proto::sdp;
pub use channels::{Accept, ChannelEnd, ChannelError, ChannelEvent, ChannelSink, Done, next_channel_id};
pub use le::LeError;
pub use loader::{LoadFailure, LoaderSetup};
pub use tool::{ToolSetup, run_tool};
pub use voice::{VoiceData, VoiceError, codec_name, volume_of};

/// Random bytes from the operating system, for [`Config::random`]. Keys made
/// from anything else could be guessed: without them the stack ends.
pub fn random(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("the operating system gives random bytes");
}

/// Longer than the engine's own bring-up takes to give up
const INIT_TIMEOUT: Duration = Duration::from_secs(30);
/// Closing the connections and the transport
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
/// The same for an adapter that is not there any more
const LOST_STOP_TIMEOUT: Duration = Duration::from_secs(1);

/// Where link keys are kept. Called on the stack's thread.
pub trait KeyStore: Send {
    fn link_key(&mut self, addr: BdAddr) -> Option<[u8; 16]>;
    /// In place of the device's old one
    fn store(&mut self, addr: BdAddr, key: [u8; 16], key_type: u8);
    /// The key of this name of an LE device that connected to this side
    /// ([`Stack::le_accept`]) and was paired
    fn le_key(&mut self, _peer: LeAddr, _ediv: u16, _rand: [u8; 8]) -> Option<[u8; 16]> {
        None
    }
}

/// Told of what happens, on the stack's thread: it must not wait, and must
/// not call the [`Stack`]. A call returns after its result was told here.
pub trait Observer: Send {
    /// Link keys are not told ([`KeyStore`])
    fn event(&mut self, event: &Event);
    /// The link to `addr` was just encrypted with Secure Connections: whether
    /// the device is asked for its LE keys. [`LeEvent::CrossKeys`] follows.
    fn asks_le_keys(&mut self, _addr: BdAddr) -> bool {
        false
    }
    /// Before the channels of the stream's link are told
    /// ([`Detail::Channels`]): those the controller was last told to use, if
    /// they are not all of [`Stack::set_afh_channels`], and those the link
    /// is known to hop over from what its packets lost
    fn channels_known(&mut self, _told: Option<[u8; 10]>, _in_use: Option<[u8; 10]>) {}
    /// The stack has ended, `asked` to or not. Nothing follows.
    fn ended(&mut self, why: &str, asked: bool);
}

/// Switches read while a stream runs
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tuning {
    /// ACL packets the controller may hold before it is given more audio;
    /// 0: as many as it takes
    pub controller_media_max: u8,
    /// Log the start of the first media packets
    pub packet_dump: bool,
    /// The controller keeps audio it could not send in time, on links that
    /// come up from now on ([`Config::media_flush`])
    pub media_flush_off: bool,
    /// The bit rate stays as it is on a link that is slow after a voice link
    pub keep_bitrate_on_slow_link: bool,
}

/// What a stack is started from
pub struct Setup {
    pub config: Config,
    pub transport: Box<dyn TransportSource>,
    /// What a USB transport is told
    pub usb: UsbNeeds,
    /// Downloads the adapter's firmware first, for one that starts without
    pub loader: Option<LoaderSetup>,
    pub capture: HciCapture,
    pub keys: Box<dyn KeyStore>,
    pub stats: Arc<LinkStats>,
    pub observer: Box<dyn Observer>,
    pub tuning: fn() -> Tuning,
    /// Called on the stack's thread as it starts, to raise its priority:
    /// every media packet passes through it. What it returns is dropped when
    /// the thread ends.
    pub thread_priority: Option<ThreadPriority>,
}

/// See [`Setup::thread_priority`]
pub type ThreadPriority = fn() -> Box<dyn std::any::Any>;

/// Why the stack did not start
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// The transport did not open
    Open(String),
    /// Its firmware could not be loaded
    Firmware(LoadFailure),
    /// The controller cannot be used
    Controller(Fault),
    /// The adapter went away meanwhile, or nothing came of it in time
    Failed(String),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::Open(why) | StartError::Failed(why) => f.write_str(why),
            StartError::Firmware(why) => why.error.fmt(f),
            StartError::Controller(fault) => fault.fmt(f),
        }
    }
}

impl std::error::Error for StartError {}

/// Why a call failed
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Connect(ConnectFailure),
    /// The device or the stream's state did not allow it
    Stream(Failure),
    /// The connection ended meanwhile
    Disconnected,
    /// [`Canceller::cancel`]
    Cancelled,
    /// No result in time
    Timeout,
    /// The stack does not run (any more)
    Stopped(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Connect(e) => write!(f, "connecting failed: {e:?}"),
            Error::Stream(e) => write!(f, "the stream failed: {e:?}"),
            Error::Disconnected => write!(f, "the connection ended"),
            Error::Cancelled => write!(f, "cancelled"),
            Error::Timeout => write!(f, "no result in time"),
            Error::Stopped(why) => write!(f, "the stack stopped: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// What a call asks for
#[derive(Debug, Clone, PartialEq, Eq)]
enum Request {
    Connect,
    Configure(StreamConfig),
    Start,
    Suspend,
    Close,
    Release,
    Disconnect,
}

#[derive(Debug, Default)]
struct Answer {
    endpoints: Vec<RemoteEndpoint>,
    payload: usize,
}

type Reply = Sender<Result<Answer, Error>>;

enum Message {
    /// From the controller (H4 packet type)
    Packet(u8, Vec<u8>),
    /// The transport has room again
    Sent,
    /// The transport is gone
    TransportFailed(String),
    /// Audio is in the queue
    Media,
    /// More headphones, whether their AVRCP is wanted, and their queue
    AddOutput(BdAddr, bool, Box<media::Media>),
    RemoveOutput(BdAddr),
    Request(BdAddr, Request, Duration, Reply),
    Cancel,
    Probe(Sender<()>),
    /// Opcode and parameters
    Command(u16, Vec<u8>),
    AfhChannels(Policy),
    LeaveBadChannels(bool),
    ShortPoll(bool),
    QuietScan(bool),
    ReadChannels(BdAddr),
    FollowClock(BdAddr),
    Inquire(u8),
    CancelInquiry,
    AskName(BdAddr, PagingHint, Duration),
    CancelName,
    Channel(channels::Request),
    Le(le::Request),
    Hid(hid::Request),
    Iso(iso::Request),
    Voice(voice::Request),
    /// This PC as a speaker: the endpoints, the class of device, how long
    /// devices find it. None: not any more.
    Sink(Option<(Vec<LocalEndpoint>, u32, Duration)>),
    Volume(BdAddr, u8),
    RestoreVolume(Option<u8>),
    MediaKeys(bool),
    /// End; `lost`: without a word to the adapter, which is not there
    Stop {
        lost: bool,
    },
}

/// The transport's I/O threads: they only put into the queue
struct Inbox {
    messages: Sender<Message>,
    running: AtomicBool,
}

impl HostSink for Inbox {
    fn current(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    fn deliver(&self, packet_type: u8, packet: &[u8]) {
        if self.current() {
            let _ = self.messages.send(Message::Packet(packet_type, packet.to_vec()));
        }
    }

    fn packet_sent(&self) {
        if self.current() {
            let _ = self.messages.send(Message::Sent);
        }
    }

    fn fail(&self, why: &str) {
        if self.current() {
            let _ = self.messages.send(Message::TransportFailed(why.into()));
        }
    }
}

/// Ends the calls that wait, from any thread
#[derive(Clone)]
pub struct Canceller {
    messages: Sender<Message>,
    cancelled: Arc<AtomicBool>,
}

impl Canceller {
    /// A connect under way is given up. Configuring and starting a stream
    /// return [`Error::Cancelled`] and leave their work to go on; suspending
    /// and closing are not cut short. The same goes for the calls that
    /// follow, until [`clear`](Self::clear).
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let _ = self.messages.send(Message::Cancel);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn clear(&self) {
        self.cancelled.store(false, Ordering::Release);
    }
}

/// A running stack. Dropping it closes the connections and the transport.
pub struct Stack {
    messages: Sender<Message>,
    /// The thread, and the channel that closes when it ends
    thread: Mutex<Option<(JoinHandle<()>, Receiver<()>)>>,
    controller: ControllerInfo,
    media: Mutex<Option<MediaSink>>,
    cancelled: Arc<AtomicBool>,
}

impl fmt::Debug for Stack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stack").finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Both ends of a queue for one stream's audio
fn media_queue(messages: &Sender<Message>, stats: Arc<LinkStats>) -> (MediaSink, media::Media) {
    // One message for however many packets, until the thread looks
    let woken = Arc::new(AtomicBool::new(false));
    let wake = {
        let (messages, woken) = (messages.clone(), woken.clone());
        move || {
            if !woken.swap(true, Ordering::AcqRel) {
                let _ = messages.send(Message::Media);
            }
        }
    };
    let (sink, queue, streaming) = media_queue::media::queue(stats.clone(), Arc::new(wake));
    (sink, media::Media::new(queue, streaming, woken, stats))
}

impl Stack {
    /// Starts the stack and waits until the controller is set up
    pub fn start(setup: Setup) -> Result<Stack, StartError> {
        let (messages, inbox) = mpsc::channel();
        let (ready, ready_out) = mpsc::channel();
        let (ending, ended) = mpsc::channel();
        let (sink, media) = media_queue(&messages, setup.stats.clone());
        let host = Arc::new(Inbox { messages: messages.clone(), running: AtomicBool::new(true) });
        tracing::debug!("starting on {:?}", setup.transport);
        let loading = if setup.loader.is_some() { loader::LOADER_TIMEOUT } else { Duration::ZERO };
        let thread = std::thread::Builder::new()
            .name("bt-stack".into())
            .spawn(move || {
                let _ending = ending;
                let _priority = setup.thread_priority.map(|raise| raise());
                run::Runner::new(setup, media, ready).run(&host, &inbox);
            })
            .map_err(|e| StartError::Failed(e.to_string()))?;
        let mut stack = Stack {
            messages,
            thread: Mutex::new(Some((thread, ended))),
            controller: ControllerInfo::default(),
            media: Mutex::new(Some(sink)),
            cancelled: Arc::default(),
        };
        let nothing = |_| StartError::Failed("the adapter was not set up in time".into());
        stack.controller = ready_out.recv_timeout(INIT_TIMEOUT + loading).map_err(nothing)??;
        Ok(stack)
    }

    pub fn controller(&self) -> &ControllerInfo {
        &self.controller
    }

    /// The end of the media queue for the encode thread; there is one
    pub fn take_media_sink(&self) -> Option<MediaSink> {
        lock(&self.media).take()
    }

    pub fn return_media_sink(&self, sink: MediaSink) {
        *lock(&self.media) = Some(sink);
    }

    /// Headphones beside the stream's, before they are connected: their
    /// stream is fed from the queue this gives the end of. With `control`
    /// their volume and buttons are told, else they have no AVRCP.
    pub fn add_output(&self, addr: BdAddr, control: bool, stats: Arc<LinkStats>) -> MediaSink {
        let (sink, media) = media_queue(&self.messages, stats);
        let _ = self.messages.send(Message::AddOutput(addr, control, Box::new(media)));
        sink
    }

    /// Takes their queue away again, once they are disconnected
    pub fn remove_output(&self, addr: BdAddr) {
        let _ = self.messages.send(Message::RemoveOutput(addr));
    }

    pub fn canceller(&self) -> Canceller {
        Canceller { messages: self.messages.clone(), cancelled: self.cancelled.clone() }
    }

    fn ask(&self, addr: BdAddr, request: Request) -> Result<Answer, Error> {
        let within = run::limit(&request);
        self.ask_within(addr, request, within)
    }

    fn ask_within(&self, addr: BdAddr, request: Request, within: Duration) -> Result<Answer, Error> {
        let (reply, answer) = mpsc::channel();
        let gone = || Error::Stopped("it has ended".into());
        self.messages.send(Message::Request(addr, request, within, reply)).map_err(|_| gone())?;
        // A cancel before this call did not see the request
        if self.cancelled.load(Ordering::Acquire) {
            let _ = self.messages.send(Message::Cancel);
        }
        // The thread answers every request in time, or ends
        answer.recv().map_err(|_| gone())?
    }

    /// Connects and lists the device's audio sinks. One try: whether to
    /// make another is the caller's to say.
    pub fn connect(&self, addr: BdAddr) -> Result<Vec<RemoteEndpoint>, Error> {
        self.ask(addr, Request::Connect).map(|a| a.endpoints)
    }

    /// [`connect`](Self::connect), given up with its link after `within`:
    /// [`Error::Timeout`]
    pub fn connect_within(&self, addr: BdAddr, within: Duration) -> Result<Vec<RemoteEndpoint>, Error> {
        self.ask_within(addr, Request::Connect, within).map(|a| a.endpoints)
    }

    /// Configures and opens a stream, in place of one there is. Gives the
    /// largest media payload it takes, the RTP header not counted.
    pub fn configure(&self, addr: BdAddr, config: StreamConfig) -> Result<usize, Error> {
        self.ask(addr, Request::Configure(config)).map(|a| a.payload)
    }

    /// Starts the stream: what the [`MediaSink`] is given from now on is
    /// sent
    pub fn start_stream(&self, addr: BdAddr) -> Result<(), Error> {
        self.ask(addr, Request::Start).map(drop)
    }

    /// Pauses the stream after the audio already queued
    pub fn suspend(&self, addr: BdAddr) -> Result<(), Error> {
        self.ask(addr, Request::Suspend).map(drop)
    }

    /// Closes the stream, likewise; the connection stays
    pub fn close(&self, addr: BdAddr) -> Result<(), Error> {
        self.ask(addr, Request::Close).map(drop)
    }

    /// Closes the stream and the connection; the link stays for the next
    /// one, unless the device confirms nothing. Ends a
    /// [`connect`](Self::connect) under way with its link.
    pub fn release(&self, addr: BdAddr) -> Result<(), Error> {
        self.ask(addr, Request::Release).map(drop)
    }

    /// Closes the stream and drops the link, whoever opened it; also ends a
    /// [`connect`](Self::connect) under way. Returns once the link is down.
    pub fn disconnect(&self, addr: BdAddr) -> Result<(), Error> {
        self.ask(addr, Request::Disconnect).map(drop)
    }

    /// Whether the controller answers a command within `timeout`
    pub fn probe(&self, timeout: Duration) -> bool {
        let (reply, answer) = mpsc::channel();
        self.messages.send(Message::Probe(reply)).is_ok() && answer.recv_timeout(timeout).is_ok()
    }

    /// Sends an HCI command as it is, such as a chip maker's own, before
    /// anything asked for after this. The observer is told how it ended
    /// ([`Event::CommandAnswered`]).
    pub fn send_command(&self, opcode: u16, params: Vec<u8>) {
        let _ = self.messages.send(Message::Command(opcode, params));
    }

    /// Which of the 79 channels the controller may use (bit n: channel n).
    /// None: all of them; `off`: nothing but the controller is to leave any
    /// out ([`Stack::leave_bad_channels`]).
    pub fn set_afh_channels(&self, map: Option<[u8; 10]>, off: bool) {
        let _ = self.messages.send(Message::AfhChannels(Policy { map, off }));
    }

    /// Whether streams from now on get off the channels that lose packets.
    /// Only for a controller whose packet reports tell how many tries each
    /// packet took, and that is known to take a new map over: an RTL8761BU.
    pub fn leave_bad_channels(&self, on: bool) {
        let _ = self.messages.send(Message::LeaveBadChannels(on));
    }

    /// Whether each start of the stream asks for a short poll interval
    /// ([`Detail::ShortPoll`])
    pub fn set_short_poll(&self, on: bool) {
        let _ = self.messages.send(Message::ShortPoll(on));
    }

    /// Whether page scan is off while the stream plays, unless something
    /// needs it ([`Event::PageScan`])
    pub fn set_quiet_scan(&self, on: bool) {
        let _ = self.messages.send(Message::QuietScan(on));
    }

    /// Asks which channels the link to `addr` hops over now, beside the
    /// reading every few seconds: the observer is told ([`Detail::Channels`])
    pub fn read_channels(&self, addr: BdAddr) {
        let _ = self.messages.send(Message::ReadChannels(addr));
    }

    /// The stream to come follows the link's clock, which is read from now
    /// on. On a link the device opened, asks to become the central, which
    /// sets it; the device may refuse.
    pub fn follow_clock(&self, addr: BdAddr) {
        let _ = self.messages.send(Message::FollowClock(addr));
    }

    /// Looks for devices for `units` x 1.28 s. The observer is told of each
    /// ([`InquiryEvent::Found`]) and of the end ([`InquiryEvent::Ended`]).
    pub fn inquire(&self, units: u8) {
        let _ = self.messages.send(Message::Inquire(units));
    }

    /// [`InquiryEvent::Ended`] follows
    pub fn cancel_inquiry(&self) {
        let _ = self.messages.send(Message::CancelInquiry);
    }

    /// Asks a device for its name, and gives up after `within`: the observer
    /// is told ([`InquiryEvent::Named`])
    pub fn ask_name(&self, addr: BdAddr, hint: PagingHint, within: Duration) {
        let _ = self.messages.send(Message::AskName(addr, hint, within));
    }

    /// [`InquiryEvent::Named`] follows
    pub fn cancel_name(&self) {
        let _ = self.messages.send(Message::CancelName);
    }

    /// Lets devices stream to this PC, one at a time: they find it for
    /// `visible`, as a device of `class`, and may pair as long.
    /// [`Event::Sink`] tells of them. False: the stack has ended.
    pub fn sink_on(&self, endpoints: Vec<LocalEndpoint>, class: u32, visible: Duration) -> bool {
        self.messages.send(Message::Sink(Some((endpoints, class, visible)))).is_ok()
    }

    /// Ends that, and the source's link
    pub fn sink_off(&self) {
        let _ = self.messages.send(Message::Sink(None));
    }

    /// Sets the headphones' volume (0 to 127) over AVRCP, if it is up. While
    /// one is on its way, of those asked for the last is sent.
    pub fn set_volume(&self, addr: BdAddr, volume: u8) {
        let _ = self.messages.send(Message::Volume(addr, volume));
    }

    /// The volume headphones get as soon as AVRCP is up; None: they keep
    /// their own. Follows theirs when they go.
    pub fn set_restore_volume(&self, volume: Option<u8>) {
        let _ = self.messages.send(Message::RestoreVolume(volume));
    }

    /// Whether buttons are passed on to the player: then the headphones are
    /// told the state they asked for at once
    pub fn set_media_keys(&self, on: bool) {
        let _ = self.messages.send(Message::MediaKeys(on));
    }

    /// Closes the connections and the transport, and ends the thread. With
    /// `lost` the adapter is known to be gone: nothing is closed one by one.
    pub fn stop(&self, lost: bool) {
        let Some((thread, ended)) = lock(&self.thread).take() else { return };
        let _ = self.messages.send(Message::Stop { lost });
        let timeout = if lost { LOST_STOP_TIMEOUT } else { STOP_TIMEOUT };
        match ended.recv_timeout(timeout) {
            // A driver may hold up the close of a device that is gone
            Err(RecvTimeoutError::Timeout) if lost => tracing::debug!("the adapter is still being closed"),
            Err(RecvTimeoutError::Timeout) => tracing::error!("the adapter could not be closed in time"),
            _ => {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        self.stop(false);
    }
}
