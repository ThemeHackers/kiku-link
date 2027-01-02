//! The stack's thread

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use bt_chips::quirks;
use bt_engine::avdtp::{Failure, SessionEvent, Step};
use bt_engine::avrcp::AvrcpEvent;
use bt_engine::details::Detail;
use bt_engine::hci::{ControllerInfo, Fault};
use bt_engine::hfp::{HfpEvent, NO_SCO_PATH, ScoPath};
use bt_engine::le::Event as LeEvent;
use bt_engine::{Engine, Event, Role, Time};
use bt_hci::capture::{HciCapture, LOG_MESSAGE_PACKET};
use bt_hci::consts::{
    HCI_ACL_DATA_PACKET, HCI_COMMAND_DATA_PACKET, HCI_EVENT_PACKET, HCI_ISO_DATA_PACKET, HCI_SCO_DATA_PACKET,
};
use bt_hci::{ControlRequest, HciBackend, Upstream, UsbNeeds};
use bt_proto::BdAddr;
use media_queue::LinkStats;
use media_queue::media::RTP_HEADER_SIZE;

use crate::bad_channels::{self, BadChannels, Do};
use crate::channels::Channels;
use crate::esco_watch::AfterVoice;
use crate::iso;
use crate::le::Le;
use crate::loader::{LoadFailure, LoaderSetup, Loading, Need, Next};
use crate::media::Media;
use crate::playback::Playback;
use crate::sco::Sco;
use crate::voice::Voice;
use crate::{Answer, Error, Inbox, KeyStore, Message, Observer, Reply, Request, Setup, StartError, Tuning};

/// Beyond every limit of the engine's own for the same: only so that no
/// call can wait for ever
pub(crate) fn limit(request: &Request) -> Duration {
    Duration::from_secs(match request {
        // Page, crossed page, pairing and discovery
        Request::Connect => 120,
        Request::Configure(_) => 40,
        Request::Start => 15,
        Request::Suspend | Request::Close => 15,
        Request::Release | Request::Disconnect => 40,
    })
}

/// Closing the connections when the stack stops
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// Without a timer to wait for
const IDLE_WAIT: Duration = Duration::from_secs(60);
/// Packets in a row the transport did not take: it is gone
const MAX_SEND_FAILURES: u32 = 3;
/// An asynchronous transport says when a packet is out, and has room for the
/// next. Longer than any transfer of theirs takes to give up (USB: 2 s): it
/// is gone.
const SENT_TIMEOUT: Duration = Duration::from_secs(5);
/// A transport without room for one kind of packet does not say when it has
/// room again
const ROOM_RETRY: Duration = Duration::from_millis(5);
/// Messages of the voice link taken in one turn: more than its packets on
/// the way make
const MAX_TOGETHER: usize = 128;
/// Voice packets sent in one turn. On a PC that is too slow for them the
/// transport has room for the next as soon as one is handed over, and all
/// else would never have its turn. The word that they are out makes the next
/// turn.
const VOICE_IN_A_TURN: usize = 4;

struct Waiter {
    addr: BdAddr,
    request: Request,
    reply: Reply,
    deadline: Time,
}

/// Why the thread ends
#[derive(Debug)]
enum End {
    /// [`crate::Stack::stop`]
    Asked,
    Open(String),
    Firmware(LoadFailure),
    Controller(Fault),
    Transport(String),
}

impl fmt::Display for End {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            End::Asked => f.write_str("stopped"),
            End::Open(why) | End::Transport(why) => f.write_str(why),
            End::Firmware(why) => why.error.fmt(f),
            End::Controller(fault) => fault.fmt(f),
        }
    }
}

type Ready = Sender<Result<ControllerInfo, StartError>>;

/// What an asynchronous transport is waited for. It has one packet at a
/// time, of whatever kind but the voice link's ([`Sco`]).
#[derive(Default)]
struct Outgoing {
    /// It has a packet and has not said that it is out: until when it may
    /// take
    busy: Option<Time>,
    /// Until when it may have no room for a command, and for data, that
    /// waits
    no_room: [Option<Time>; 2],
}

impl Outgoing {
    fn next_timeout(&self, now: Time) -> Option<Time> {
        let retry = self.no_room.iter().any(Option::is_some).then_some(now + ROOM_RETRY);
        self.busy.or(retry)
    }

    fn overdue(&self, now: Time) -> bool {
        self.no_room.iter().chain([&self.busy]).flatten().any(|t| *t <= now)
    }
}

pub struct Runner {
    engine: Engine,
    backend: Box<dyn HciBackend>,
    /// The shared radio, until the loader is done: it opens the adapter that
    /// the loader has to itself first ([`Runner::load_alone`])
    after_loader: Option<Box<dyn HciBackend>>,
    capture: HciCapture,
    keys: Box<dyn KeyStore>,
    media: Media,
    /// The queues of the headphones beside the stream's
    outputs: Vec<(BdAddr, Media)>,
    observer: Box<dyn Observer>,
    tuning: fn() -> Tuning,
    /// [`crate::Config::media_flush`], unless switched off
    media_flush: Option<Duration>,
    /// Until bring-up is over
    ready: Option<Ready>,
    waiters: Vec<Waiter>,
    probes: Vec<Sender<()>>,
    /// The adapter's address
    local: Option<BdAddr>,
    /// Devices with a link
    links: BTreeSet<[u8; 6]>,
    start: Instant,
    loader: Option<LoaderSetup>,
    /// The loader at work; the engine starts after it
    loading: Option<Loading>,
    outgoing: Outgoing,
    stats: Arc<LinkStats>,
    playback: Playback,
    channels: Channels,
    le: Le,
    voice: Voice,
    sco: Sco,
    /// Of [`VOICE_IN_A_TURN`]
    voice_left: usize,
    after_voice: AfterVoice,
    bad: BadChannels,
    /// Buttons reach the player
    media_keys: bool,
    send_failures: u32,
    /// [`Engine::unclaimed`] as last logged
    unclaimed: u64,
    /// Stop was asked for: until when the links may take to close
    stopping: Option<Time>,
    ended: Option<End>,
}

impl Runner {
    pub fn new(setup: Setup, media: Media, ready: Ready) -> Runner {
        // Firmware for a shared radio's adapter goes through the adapter's
        // own link. A chip tool runs on what the transport opens.
        let for_loader = setup.loader.as_ref().filter(|l| l.report.is_none()).and_then(|_| {
            let needs = UsbNeeds { sco: false, ..setup.usb.clone() };
            setup.transport.shared_adapter_backend(needs)
        });
        let own = setup.transport.backend(setup.usb);
        let (backend, after_loader) = match for_loader {
            Some(adapter) => (adapter, Some(own)),
            None => (own, None),
        };
        Runner {
            media_flush: setup.config.media_flush,
            engine: Engine::new(setup.config),
            backend,
            after_loader,
            capture: setup.capture,
            keys: setup.keys,
            media,
            outputs: Vec::new(),
            observer: setup.observer,
            tuning: setup.tuning,
            ready: Some(ready),
            waiters: Vec::new(),
            probes: Vec::new(),
            local: None,
            links: BTreeSet::new(),
            start: Instant::now(),
            loader: setup.loader,
            loading: None,
            outgoing: Outgoing::default(),
            stats: setup.stats,
            playback: Playback::default(),
            channels: Channels::default(),
            le: Le::default(),
            voice: Voice::default(),
            sco: Sco::default(),
            voice_left: 0,
            after_voice: AfterVoice::default(),
            bad: BadChannels::default(),
            media_keys: true,
            send_failures: 0,
            unclaimed: 0,
            stopping: None,
            ended: None,
        }
    }

    fn now(&self) -> Time {
        self.start.elapsed()
    }

    fn is_output(&self, addr: BdAddr) -> bool {
        self.outputs.iter().any(|o| o.0 == addr)
    }

    /// The queue of the stream to `addr`
    fn media_to(&mut self, addr: BdAddr) -> &mut Media {
        match self.outputs.iter_mut().find(|o| o.0 == addr) {
            Some(o) => &mut o.1,
            None => &mut self.media,
        }
    }

    /// Every queue, the stream's first
    fn all_media(&mut self) -> impl Iterator<Item = &mut Media> {
        std::iter::once(&mut self.media).chain(self.outputs.iter_mut().map(|o| &mut o.1))
    }

    fn every_media(&self) -> impl Iterator<Item = &Media> {
        std::iter::once(&self.media).chain(self.outputs.iter().map(|o| &o.1))
    }

    /// The devices whose streams play
    fn playing(&self) -> Vec<BdAddr> {
        self.every_media().filter_map(Media::playing).collect()
    }

    pub fn run(mut self, host: &Arc<Inbox>, inbox: &Receiver<Message>) {
        self.capture.reset_tracking();
        self.load_alone(host, inbox);
        if self.ended.is_none() {
            self.open_and_serve(host, inbox);
        }
        host.running.store(false, Ordering::Release);
        self.all_media().for_each(Media::end);
        self.channels.stop();
        self.le.stop();
        self.voice.end();
        self.sco.close(&mut *self.backend);
        self.backend.close();
        let end = self.ended.take().unwrap_or(End::Asked);
        let why = end.to_string();
        tracing::debug!(
            "ended ({why}): {} media packets flushed, {} packets not understood",
            self.engine.flushed(),
            self.engine.malformed()
        );
        self.observer.ended(&why, matches!(end, End::Asked));
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(Err(match end {
                End::Open(why) => StartError::Open(why),
                End::Firmware(why) => StartError::Firmware(why),
                End::Controller(fault) => StartError::Controller(fault),
                End::Transport(_) | End::Asked => StartError::Failed(why.clone()),
            }));
        }
        for w in self.waiters.drain(..) {
            let _ = w.reply.send(Err(Error::Stopped(why.clone())));
        }
    }

    fn open_and_serve(&mut self, host: &Arc<Inbox>, inbox: &Receiver<Message>) {
        match self.backend.open(Upstream::new(host.clone())) {
            Ok(()) => {
                match self.loader.take() {
                    Some(setup) => self.loading = Some(Loading::start(self.now(), setup)),
                    None => self.start_engine(),
                }
                self.serve(inbox);
                // The adapter went away under a chip tool
                if let Some(End::Transport(why)) = &self.ended {
                    self.report(Some(why.clone()));
                }
            }
            Err(e) => self.ended = Some(End::Open(e)),
        }
    }

    /// The adapter behind a shared radio by itself: its loader runs, then the
    /// adapter is closed for the shared radio to open. With a loader that
    /// failed, nothing is shared.
    fn load_alone(&mut self, host: &Inbox, inbox: &Receiver<Message>) {
        if self.after_loader.is_none() {
            return;
        }
        let alone = Arc::new(Inbox { messages: host.messages.clone(), running: AtomicBool::new(true) });
        match self.backend.open(Upstream::new(alone.clone())) {
            Ok(()) => {
                self.loading = self.loader.take().map(|setup| Loading::start(self.now(), setup));
                self.serve(inbox);
            }
            Err(e) => self.fail(End::Open(e)),
        }
        // Stopped meanwhile
        if self.loading.is_some() {
            self.fail(End::Asked);
        }
        if self.ended.is_some() {
            // Closed as after any other start that failed
            return alone.running.store(false, Ordering::Release);
        }
        self.backend.close();
        alone.running.store(false, Ordering::Release);
        // The last it said is not the shared radio's: an adapter that
        // restarts with its firmware leaves USB for a moment
        for m in inbox.try_iter() {
            if !matches!(m, Message::Packet(..) | Message::Sent | Message::TransportFailed(_)) {
                self.on_message(m);
            }
        }
        self.outgoing = Outgoing::default();
        self.send_failures = 0;
        if self.stopping.is_some() {
            self.fail(End::Asked);
        }
        if let Some(shared) = self.after_loader.take() {
            self.backend = shared;
        }
    }

    fn start_engine(&mut self) {
        // The device descriptor: idVendor and idProduct at 8 and 10
        let device = self.backend.usb_descriptors().map(|d| d.device).unwrap_or_default();
        if let Some(&[v0, v1, p0, p1]) = device.get(8..12) {
            let broken = quirks::broken_command_bits(u16::from_le_bytes([v0, v1]), u16::from_le_bytes([p0, p1]));
            if !broken.is_empty() {
                tracing::debug!("{} command(s) this adapter lists are not used", broken.len());
            }
            self.engine.set_broken_commands(broken);
        }
        self.engine.set_max_acl_payload(self.backend.max_acl_payload());
        self.sco = Sco::new(&*self.backend);
        self.engine.set_sco_path(self.sco.path());
        self.engine.start();
    }

    fn serve(&mut self, inbox: &Receiver<Message>) {
        loop {
            self.advance();
            if self.ended.is_some() || (self.after_loader.is_some() && self.loading.is_none()) {
                return;
            }
            let now = self.now();
            let closed = self.links.is_empty() && !self.connecting(|_| true);
            let closed = closed && self.engine.le_links().is_empty() && !self.le.is_connecting();
            if self.stopping.is_some_and(|t| closed || t <= now) {
                return;
            }
            let waiters = self.waiters.iter().map(|w| w.deadline);
            let others = [
                self.engine.next_timeout(),
                self.stopping,
                self.every_media().filter_map(Media::next_tick).min(),
                self.outgoing.next_timeout(now),
                self.loading.as_ref().map(Loading::next_timeout),
                self.playback.next_tick(),
                self.after_voice.next_tick(),
                self.bad.next_timeout(Instant::now()).map(|t| t.saturating_duration_since(self.start)),
            ];
            let next = waiters.chain(others.into_iter().flatten()).min();
            let wait = next.map_or(IDLE_WAIT, |t| t.saturating_sub(now));
            match inbox.recv_timeout(wait) {
                Ok(m) => self.on_messages(m, inbox),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let now = self.now();
            if self.engine.next_timeout().is_some_and(|t| t <= now) {
                self.engine.handle_timeout(now);
            }
            if let Some(l) = self.loading.as_mut().filter(|l| l.next_timeout() <= now) {
                l.on_timeout(now);
            }
            if self.outgoing.overdue(now) {
                self.fail(End::Transport("the adapter does not send packets any more".into()));
            }
            if let Some(status) = self.playback.on_timeout(now, self.captured()) {
                self.engine.set_playback_status(now, status);
            }
            self.watch_voice(now);
            self.log_unclaimed();
            self.expire_waiters(now);
            self.watch_stream(now);
            self.watch_channels();
        }
    }

    /// A packet of the voice link makes several messages. With a turn for
    /// each they would pile up on a busy PC, and with them all else that
    /// comes: those that wait are taken together.
    fn on_messages(&mut self, first: Message, inbox: &Receiver<Message>) {
        let mut next = Some(first);
        for _ in 0..MAX_TOGETHER {
            let Some(message) = next.take() else { return };
            let more = match &message {
                Message::Sent => self.voice.is_up(),
                Message::Packet(HCI_SCO_DATA_PACKET, _) => true,
                Message::Packet(packet_type, packet) => self.sco.is_room_event(*packet_type, packet),
                _ => false,
            };
            self.on_message(message);
            if more {
                next = inbox.try_recv().ok();
            }
        }
        if let Some(message) = next {
            self.on_message(message);
        }
    }

    fn on_message(&mut self, message: Message) {
        let now = self.now();
        match message {
            Message::Packet(packet_type, packet) if self.sco.is_room_event(packet_type, &packet) => {}
            Message::Packet(packet_type, packet) => {
                self.capture.log_packet(packet_type, true, &packet);
                if let Some(l) = &mut self.loading {
                    if packet_type == HCI_EVENT_PACKET {
                        l.on_event(&packet);
                    }
                    return;
                }
                match packet_type {
                    HCI_EVENT_PACKET => {
                        self.update_flush();
                        self.engine.handle_event(now, &packet);
                        self.media.on_flushed(self.engine.flushed());
                        self.look_at_controller();
                        self.count_tries();
                    }
                    HCI_ACL_DATA_PACKET => self.engine.handle_acl(now, &packet),
                    HCI_SCO_DATA_PACKET => self.voice.on_received(&mut self.engine, &packet),
                    HCI_ISO_DATA_PACKET => self.engine.handle_iso(now, &packet),
                    _ => {}
                }
            }
            Message::Sent => {
                if !self.sco.on_sent() {
                    self.outgoing.busy = None;
                }
            }
            Message::TransportFailed(why) => self.fail(End::Transport(why)),
            Message::Media => {
                self.spare_media();
                self.all_media().for_each(Media::on_queued);
            }
            Message::AddOutput(addr, control, mut media) => {
                media.set_acl_len(self.media.acl_len());
                self.remove_output(addr);
                self.engine.set_beside(addr, Some(control));
                self.outputs.push((addr, *media));
            }
            Message::RemoveOutput(addr) => self.remove_output(addr),
            Message::Request(addr, request, within, reply) => {
                self.waiters.push(Waiter { addr, request: request.clone(), reply, deadline: now + within });
                self.on_request(now, addr, request);
            }
            Message::Cancel => self.cancel(now),
            Message::Probe(reply) => {
                self.probes.push(reply);
                self.engine.probe();
            }
            Message::Command(opcode, params) => self.engine.send_command(opcode, params),
            Message::AfhChannels(policy) => {
                let link = self.stream_link();
                self.bad.set_policy(Instant::now(), policy, link);
                self.tell_channels();
            }
            Message::LeaveBadChannels(on) => self.bad.set_leaves(Instant::now(), on),
            Message::ShortPoll(on) => self.engine.set_short_poll(on),
            Message::QuietScan(on) => self.engine.set_quiet_scan(on),
            Message::ReadChannels(addr) => {
                let link = self.stream_link();
                if self.bad.start_off(Instant::now(), addr, link) {
                    self.tell_channels();
                } else {
                    self.engine.read_channels(now, addr);
                }
            }
            Message::FollowClock(addr) => {
                if self.engine.follow_clock(now, addr) {
                    tracing::info!("role switch: asking to be the central of the A2DP link");
                }
            }
            Message::Inquire(units) => self.engine.inquire(now, units),
            Message::CancelInquiry => self.engine.cancel_inquiry(now),
            Message::AskName(addr, hint, within) => self.engine.ask_name(now, addr, hint, within),
            Message::CancelName => self.engine.cancel_name(now),
            Message::Channel(request) => self.channels.on_request(now, &mut self.engine, request),
            Message::Le(request) => self.le.on_request(now, &mut self.engine, request),
            Message::Hid(request) => crate::hid::on_request(now, &mut self.engine, request),
            Message::Iso(iso::Request::Do(f)) => self.engine.iso(now, |iso| f(now, iso)),
            Message::Iso(iso::Request::Sdu { handle, sequence, data }) => {
                self.engine.iso(now, |iso| iso.send_sdu(handle, sequence, &data));
            }
            Message::Sink(Some((endpoints, class, visible))) => self.engine.sink_on(now, endpoints, class, visible),
            Message::Sink(None) => self.engine.sink_off(now),
            Message::Voice(request) => self.voice.on_request(now, &mut self.engine, request),
            Message::Volume(addr, volume) => {
                if !self.is_output(addr) {
                    self.voice.on_volume(now, &mut self.engine, volume);
                }
                self.engine.set_volume(now, addr, volume);
            }
            Message::RestoreVolume(volume) => {
                if let Some(volume) = volume {
                    self.voice.on_volume(now, &mut self.engine, volume);
                }
                self.engine.set_restore_volume(volume);
            }
            Message::MediaKeys(on) => self.media_keys = on,
            Message::Stop { lost: true } => self.ended = Some(End::Asked),
            Message::Stop { lost: false } => {
                self.stopping = Some(now + STOP_TIMEOUT);
                self.engine.hid_set_devices(now, Vec::new());
                self.engine.le_background_scan(now, None);
                let connecting = self.waiters.iter().filter(|w| w.request == Request::Connect).map(|w| w.addr.0);
                for a in self.links.iter().copied().chain(connecting).collect::<BTreeSet<_>>() {
                    self.flush_media(now, BdAddr(a));
                    self.engine.disconnect(now, BdAddr(a));
                }
                self.engine.le_stop_scan(now);
                self.engine.le_cancel_connect(now);
                for handle in self.engine.le_links() {
                    self.engine.le_disconnect(now, handle);
                }
            }
        }
    }

    fn on_request(&mut self, now: Time, addr: BdAddr, request: Request) {
        match request {
            Request::Connect => self.engine.connect(now, addr),
            Request::Configure(config) => {
                self.flush_media(now, addr);
                if !self.is_output(addr) {
                    self.after_voice.configured(&self.stats);
                }
                self.engine.configure(now, addr, config);
            }
            Request::Start => self.engine.start_stream(now, addr),
            Request::Suspend => {
                self.flush_media(now, addr);
                self.engine.suspend_stream(now, addr);
            }
            Request::Close => {
                self.flush_media(now, addr);
                self.engine.close_stream(now, addr);
            }
            Request::Release => {
                self.flush_media(now, addr);
                self.engine.release(now, addr);
            }
            // Answered once the link is down ([`Runner::settle_disconnects`])
            Request::Disconnect => {
                self.flush_media(now, addr);
                self.engine.disconnect(now, addr);
            }
        }
    }

    fn cancel(&mut self, now: Time) {
        let connects: Vec<BdAddr> =
            self.waiters.iter().filter(|w| w.request == Request::Connect).map(|w| w.addr).collect();
        // Told by their own event, once nothing is left of them
        for addr in connects {
            self.engine.disconnect(now, addr);
        }
        self.engine.le_cancel_connect(now);
        self.waiters.retain(|w| {
            let ends = matches!(w.request, Request::Configure(_) | Request::Start);
            if ends {
                let _ = w.reply.send(Err(Error::Cancelled));
            }
            !ends
        });
    }

    fn remove_output(&mut self, addr: BdAddr) {
        self.engine.set_beside(addr, None);
        self.outputs.iter_mut().filter(|o| o.0 == addr).for_each(|o| o.1.end());
        self.outputs.retain(|o| o.0 != addr);
    }

    /// The stream is about to stop: takes no more audio, and hands the
    /// engine all there is, which sends it before it stops the stream
    fn flush_media(&mut self, now: Time, addr: BdAddr) {
        if self.media_to(addr).pause(addr) {
            while let Some(p) = self.media_to(addr).pop() {
                let taken = self.engine.send_media(now, addr, p.timestamp, p.marker, p.rtp, p.payload());
                self.media_to(addr).on_sent(&p, taken);
            }
        }
    }

    /// The switch applies to the links that come up next
    fn update_flush(&mut self) {
        let off = (self.tuning)().media_flush_off;
        self.engine.set_media_flush(self.media_flush.filter(|_| !off));
    }

    /// Audio frames captured so far
    fn captured(&self) -> u64 {
        self.stats.capture_frames.load(Ordering::Relaxed)
    }

    fn on_avrcp(&mut self, addr: BdAddr, event: AvrcpEvent) {
        let (now, frames) = (self.now(), self.captured());
        match event {
            // The player is watched for as long as the stream's headphones
            // are there
            AvrcpEvent::Connected { .. } | AvrcpEvent::Disconnected { .. } if self.is_output(addr) => {}
            AvrcpEvent::Connected { .. } => self.playback.start(now, frames),
            AvrcpEvent::Disconnected { .. } => self.playback.stop(),
            AvrcpEvent::Volume(volume) | AvrcpEvent::VolumeConfirmed(volume) if !self.is_output(addr) => {
                self.voice.on_volume(now, &mut self.engine, volume);
            }
            AvrcpEvent::Button { operation, pressed: true } if self.media_keys => {
                if let Some(status) = self.playback.on_button(now, operation, frames) {
                    self.engine.set_playback_status(now, status);
                }
            }
            _ => {}
        }
    }

    fn fail(&mut self, why: End) {
        if self.ended.is_none() {
            self.ended = Some(why);
        }
    }

    fn log_unclaimed(&mut self) {
        let n = self.engine.unclaimed();
        if n != self.unclaimed {
            tracing::debug!("dropped {} data packet(s) of links that are not there", n - self.unclaimed);
            self.unclaimed = n;
        }
    }

    /// The loader's steps, as far as the transport has room for them
    fn load(&mut self) {
        while self.ended.is_none()
            && let Some(l) = &self.loading
        {
            let room = match l.needs() {
                None => true,
                Some(Need::Command) => self.room(HCI_COMMAND_DATA_PACKET, true),
                Some(Need::Data) => self.room(HCI_ACL_DATA_PACKET, true),
                Some(Need::Quiet) => self.outgoing.busy.is_none(),
            };
            let now = self.now();
            let Some(next) = self.loading.as_mut().filter(|_| room).and_then(|l| l.next(now)) else { return };
            let taken = match next {
                Next::Command(c) => self.send_as(HCI_COMMAND_DATA_PACKET, &c),
                Next::BulkCommand(c) => self.send_as(HCI_ACL_DATA_PACKET, &c),
                Next::Control(request) => {
                    let result = self.control(&request);
                    if let Some(l) = &mut self.loading {
                        l.on_control(result);
                    }
                    true
                }
                Next::Bootloader(on) => {
                    self.backend.set_bootloader(on);
                    true
                }
                Next::Done(result) => {
                    self.loading = None;
                    match result {
                        // The engine starts on the shared radio
                        Ok(()) if self.after_loader.is_some() => return,
                        Ok(()) => self.start_engine(),
                        // Its bootloader still runs, if it has one: the
                        // transport closes without a reset
                        Err(why) => self.fail(End::Firmware(why)),
                    }
                    true
                }
                Next::Report(error) => {
                    self.report(error.map(|e| e.to_string()));
                    self.fail(End::Asked);
                    true
                }
            };
            if let Some(l) = self.loading.as_mut().filter(|_| !taken) {
                l.give_up("the adapter does not take commands");
            }
        }
    }

    /// What a chip tool read so far goes to who asked for it
    fn report(&mut self, error: Option<String>) {
        if let Some(l) = self.loading.take() {
            l.report(error, self.backend.usb_descriptors());
        }
    }

    /// A control transfer, shown in the capture as a line of text
    fn control(&mut self, request: &ControlRequest) -> Result<Vec<u8>, String> {
        let result = self.backend.control(request);
        let outcome = match &result {
            Ok(data) if data.is_empty() => "ok".to_owned(),
            Ok(data) => data.iter().map(|b| format!("{b:02x}")).collect(),
            Err(e) => format!("failed: {e}"),
        };
        let line = format!("USB control {} -> {outcome}", request.describe());
        tracing::debug!(target: "hci", "{line}");
        self.capture.log_packet(LOG_MESSAGE_PACKET, false, line.as_bytes());
        result
    }

    /// Everything that can be done now: events, audio, packets
    fn advance(&mut self) {
        self.load();
        if self.loading.is_some() || self.after_loader.is_some() {
            return;
        }
        self.voice_left = VOICE_IN_A_TURN;
        loop {
            while let Some(e) = self.engine.next_event() {
                self.on_event(&e);
            }
            self.settle_disconnects();
            self.feed_media();
            if self.ended.is_some() || !self.send_one() {
                self.look_at_controller();
                return;
            }
        }
    }

    /// The next audio packet, once the controller has room for it. Until
    /// then it stays in the queue, whose depth shows how the link does.
    fn feed_media(&mut self) {
        for addr in self.playing() {
            self.feed(addr);
        }
    }

    fn feed(&mut self, addr: BdAddr) {
        if self.media.playing() == Some(addr) {
            if self.bad.rests(Instant::now()) {
                return;
            }
            self.spare_media();
        }
        let tuning = (self.tuning)();
        let max = u16::from(tuning.controller_media_max);
        let room = self.engine.media_ready(addr)
            && (max == 0 || self.engine.controller_packets(addr).0 < max)
            // With nothing of the stream's own in front of it
            && self.can_send(HCI_ACL_DATA_PACKET);
        let Some(p) = self.media_to(addr).next(room) else { return };
        if tuning.packet_dump {
            self.media_to(addr).dump(&p);
        }
        let now = self.now();
        let taken = self.engine.send_media(now, addr, p.timestamp, p.marker, p.rtp, p.payload());
        self.media_to(addr).on_sent(&p, taken);
    }

    fn look_at_controller(&mut self) {
        for addr in self.playing() {
            let (waiting, completed) = self.engine.controller_packets(addr);
            self.media_to(addr).on_controller(waiting, completed);
        }
    }

    /// The stream's link, for [`BadChannels`]
    fn stream_link(&self) -> bad_channels::Link {
        let device = self.bad.device();
        bad_channels::Link {
            held: device.map_or(0, |a| self.engine.controller_packets(a).0.into()),
            central: device.is_some_and(|a| self.engine.role(a) == Some(Role::Central)),
            plays: self.media.playing().is_some(),
        }
    }

    /// Does what the search for bad channels asks for
    fn tell_channels(&mut self) {
        let now = self.now();
        while let Some(next) = self.bad.next_step() {
            match (next, self.bad.device()) {
                (Do::Tell(map), _) => self.engine.set_afh_channels(map),
                (Do::ReadChannels, Some(addr)) => self.engine.read_channels(now, addr),
                (Do::ReadClock, Some(addr)) => self.engine.read_clock(now, addr),
                (Do::ReadChannels | Do::ReadClock, None) => {}
            }
        }
    }

    /// The controller may have reported packets of the stream sent
    fn count_tries(&mut self) {
        if let Some(addr) = self.media.playing().filter(|a| self.bad.device() == Some(*a)) {
            let (held, completed) = self.engine.controller_packets(addr);
            self.bad.on_controller(Instant::now(), completed, held.into());
            self.tell_channels();
        }
    }

    fn watch_channels(&mut self) {
        let now = Instant::now();
        if self.bad.next_timeout(now).is_some_and(|t| t <= now) {
            let link = self.stream_link();
            self.bad.on_timeout(now, link);
            self.tell_channels();
        }
    }

    /// What waits while the media rests is not too old yet
    fn spare_media(&mut self) {
        let held = self.stream_link().held;
        self.media.spare(self.bad.spared_wait(held));
    }

    /// A link that takes no packets any more is dropped. Nothing else could
    /// be sent over it either, not even the end of the stream.
    fn watch_stream(&mut self, now: Time) {
        for addr in self.playing() {
            let (waiting, completed) = self.engine.controller_packets(addr);
            if let Some((took, waiting)) = self.media_to(addr).on_tick(now, waiting, completed) {
                tracing::warn!(
                    "stream: no packet completed for {} s with {waiting} waiting in the controller; dropping the link to connect again",
                    took.as_secs()
                );
                self.engine.drop_link(now, addr);
            }
        }
    }

    /// The voice link's way through the transport, and how the stream does
    /// after one
    fn watch_voice(&mut self, now: Time) {
        if self.voice.is_up() && self.sco.is_broken(&*self.backend) {
            tracing::warn!("HFP: the adapter carries no more SCO audio, closing the audio connection");
            self.sco.close(&mut *self.backend);
            self.engine.give_up_audio(now, NO_SCO_PATH);
        }
        if let Some(addr) = self.after_voice.due(now) {
            let plays = self.media.playing() == Some(addr);
            let completed = plays.then(|| self.engine.controller_packets(addr).1);
            let keep = (self.tuning)().keep_bitrate_on_slow_link;
            self.after_voice.on_tick(now, completed, keep, &self.stats);
        }
    }

    /// False: the application is not told of `event`, another one follows
    fn on_hfp(&mut self, now: Time, addr: BdAddr, event: &HfpEvent) -> bool {
        match event {
            HfpEvent::AudioUp { voice_setting, .. } => {
                if !self.sco.open(&mut *self.backend, *voice_setting) {
                    tracing::warn!("HFP: the adapter cannot carry SCO audio, closing the audio connection");
                    self.sco.close(&mut *self.backend);
                    self.engine.give_up_audio(now, NO_SCO_PATH);
                    return false;
                }
            }
            HfpEvent::AudioReleased | HfpEvent::AudioFailed(_) => {
                self.sco.close(&mut *self.backend);
                if self.voice.is_up() {
                    self.after_voice.voice_ended(now, addr, &self.stats);
                }
            }
            _ => {}
        }
        self.voice.on_event(now, &mut self.engine, event);
        true
    }

    fn can_send(&mut self, packet_type: u8) -> bool {
        !self.backend.is_async() || (self.outgoing.busy.is_none() && self.backend.can_send(packet_type))
    }

    /// [`Runner::can_send`], for a packet that `waits`: how long it has to is
    /// watched
    fn room(&mut self, packet_type: u8, waits: bool) -> bool {
        let can = self.can_send(packet_type);
        if self.outgoing.busy.is_none() {
            let limit = self.now() + SENT_TIMEOUT;
            let slot = &mut self.outgoing.no_room[usize::from(packet_type != HCI_COMMAND_DATA_PACKET)];
            if can || !waits {
                *slot = None;
            } else {
                slot.get_or_insert(limit);
            }
        }
        can
    }

    fn send_one(&mut self) -> bool {
        let now = self.now();
        let waits = self.engine.has_command();
        if self.room(HCI_COMMAND_DATA_PACKET, waits)
            && let Some(p) = self.engine.next_command(now)
        {
            self.send(HCI_COMMAND_DATA_PACKET, &p);
            return true;
        }
        // It has a deadline, and a pace of its own: it waits for no other
        // packet to be out
        if self.voice.is_up()
            && (self.voice_left > 0 || self.sco.path() != ScoPath::Isochronous)
            && self.sco.has_room(&mut *self.backend)
            && let Some(p) = self.voice.packet(&mut self.engine)
        {
            self.voice_left = self.voice_left.saturating_sub(1);
            let failures = self.send_failures;
            self.send(HCI_SCO_DATA_PACKET, &p);
            self.voice.on_sent(self.send_failures <= failures);
            return true;
        }
        // Before the rest: it is of use only in its interval
        let waits = self.engine.has_iso();
        if waits
            && self.room(HCI_ISO_DATA_PACKET, waits)
            && let Some(p) = self.engine.next_iso()
        {
            self.send(HCI_ISO_DATA_PACKET, &p);
            return true;
        }
        let waits = waits || self.engine.has_acl() || self.every_media().any(Media::waits);
        if self.room(HCI_ACL_DATA_PACKET, waits)
            && let Some(p) = self.engine.next_acl()
        {
            self.send(HCI_ACL_DATA_PACKET, &p);
            let held = self.stream_link().held;
            self.bad.handed(Instant::now(), held);
            return true;
        }
        false
    }

    /// Sends a command by the transport's slot for `slot` packets
    fn send_as(&mut self, slot: u8, command: &[u8]) -> bool {
        self.capture.log_packet(HCI_COMMAND_DATA_PACKET, false, command);
        self.hand_over(slot, command)
    }

    fn hand_over(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        let taken = self.backend.send(packet_type, packet);
        if taken && packet_type == HCI_SCO_DATA_PACKET {
            self.sco.on_taken();
        } else if taken && self.backend.is_async() {
            self.outgoing.busy = Some(self.now() + SENT_TIMEOUT);
        }
        taken
    }

    fn send(&mut self, packet_type: u8, packet: &[u8]) {
        self.capture.log_packet(packet_type, false, packet);
        if self.hand_over(packet_type, packet) {
            self.send_failures = 0;
        } else {
            self.send_failures += 1;
            tracing::warn!("the adapter did not take a packet (type {packet_type})");
            if self.send_failures >= MAX_SEND_FAILURES {
                self.fail(End::Transport("the adapter takes no packets any more".into()));
            }
        }
    }

    /// Answers the calls for `addr` this is the result of
    fn answer(&mut self, addr: BdAddr, what: impl Fn(&Request) -> bool, result: impl Fn() -> Result<Answer, Error>) {
        self.waiters.retain(|w| {
            let ends = w.addr == addr && what(&w.request);
            if ends {
                let _ = w.reply.send(result());
            }
            !ends
        });
    }

    /// Whether a connect to such a device waits for its result
    fn connecting(&self, addr: impl Fn(BdAddr) -> bool) -> bool {
        self.waiters.iter().any(|w| w.request == Request::Connect && addr(w.addr))
    }

    /// Answers each disconnect of which nothing is left to wait for
    fn settle_disconnects(&mut self) {
        let ends = |r: &Request| matches!(r, Request::Release | Request::Disconnect);
        let asked = self.waiters.iter().filter(|w| ends(&w.request)).map(|w| w.addr);
        for addr in asked.collect::<Vec<_>>() {
            if !self.links.contains(&addr.0) && !self.connecting(|a| a == addr) {
                self.answer(addr, ends, || Ok(Answer::default()));
            }
        }
    }

    fn expire_waiters(&mut self, now: Time) {
        while let Some(i) = self.waiters.iter().position(|w| w.deadline <= now) {
            let w = self.waiters.remove(i);
            tracing::warn!("no result in time");
            let _ = w.reply.send(Err(Error::Timeout));
            if w.request == Request::Connect {
                self.engine.disconnect(now, w.addr);
            }
        }
    }

    fn on_event(&mut self, event: &Event) {
        let now = self.now();
        // Keys go no further
        match event {
            Event::KeyNeeded { addr } => {
                let key = self.keys.link_key(*addr);
                tracing::info!("link key requested: {}", if key.is_some() { "known" } else { "none" });
                return self.engine.link_key_reply(now, *addr, key);
            }
            Event::KeyCreated { addr, key, key_type } => {
                tracing::debug!("new link key (type {key_type})");
                return self.keys.store(*addr, *key, *key_type);
            }
            Event::Le(LeEvent::KeyAsked { handle, peer, ediv, rand }) => {
                let key = self.keys.le_key(*peer, *ediv, *rand);
                tracing::debug!("LE key asked for: {}", if key.is_some() { "known" } else { "none" });
                return self.engine.le_key_reply(now, *handle, key);
            }
            // Their owners' alone
            Event::Channel(event) => return self.channels.on_event(now, &mut self.engine, event),
            Event::Records { id, result } => return self.channels.on_records(*id, result),
            Event::ChannelsAnswered { .. } => self.bad.answered(Instant::now()),
            Event::Detail { addr, detail } if self.bad.device() == Some(*addr) => self.on_detail(detail),
            Event::Hfp { addr, event: HfpEvent::SpeakerGain(gain) } => {
                let Some(volume) = self.voice.on_gain(*gain) else { return };
                self.engine.set_volume(now, *addr, volume);
            }
            Event::Hfp { addr, event } if !self.on_hfp(now, *addr, event) => return,
            _ => {}
        }
        // A stream one device starts while another one's plays is not fed
        let ignored = matches!(event, Event::Stream { addr, event: SessionEvent::Started { by_device: true } }
            if !self.is_output(*addr) && self.media.playing().is_some_and(|a| a != *addr));
        self.observer.event(event);
        match event {
            Event::Ready(info) => {
                self.local = info.addr;
                self.media.set_acl_len(info.acl_len);
                if let Some(ready) = self.ready.take() {
                    let _ = ready.send(Ok(info.clone()));
                }
            }
            Event::Failed(fault) => self.fail(End::Controller(*fault)),
            Event::Probed => {
                for p in self.probes.drain(..) {
                    let _ = p.send(());
                }
            }
            Event::LinkUp { addr, .. } => {
                self.links.insert(addr.0);
            }
            Event::LinkDown { addr, .. } => {
                self.links.remove(&addr.0);
                self.media_to(*addr).closed(*addr);
                self.after_voice.link_down(*addr, &self.stats);
                self.bad.link_down(*addr);
                self.channels.on_disconnected(&mut self.engine, *addr);
            }
            Event::Connected { addr, endpoints, .. } => {
                let answer = || Ok(Answer { endpoints: endpoints.clone(), payload: 0 });
                self.answer(*addr, |r| *r == Request::Connect, answer);
            }
            Event::ConnectFailed { addr, failure } => {
                self.answer(*addr, |r| *r == Request::Connect, || Err(Error::Connect(*failure)));
            }
            // A connect goes on: its own event ends it
            Event::Disconnected { addr, .. } | Event::Released { addr } => {
                self.channels.on_disconnected(&mut self.engine, *addr);
                self.answer(*addr, |r| *r == Request::Release, || Ok(Answer::default()));
                let ends = |r: &Request| !matches!(r, Request::Connect | Request::Disconnect);
                self.answer(*addr, ends, || Err(Error::Disconnected));
            }
            Event::Le(e) => self.le.on_event(e),
            Event::Encrypted { addr, aes_ccm: true, .. } => {
                if self.observer.asks_le_keys(*addr) {
                    self.engine.ask_cross_keys(now, *addr);
                }
            }
            Event::Stream { addr, event } if !ignored => self.on_stream(*addr, event),
            Event::Avrcp { addr, event } => self.on_avrcp(*addr, *event),
            _ => {}
        }
    }

    /// What the search for bad channels learns of the stream's link
    fn on_detail(&mut self, detail: &Detail) {
        match *detail {
            Detail::Clock(Some(clock)) => self.bad.clock_read(Instant::now(), clock),
            Detail::Channels { adaptive, map: Some(map) } => {
                self.bad.map_reported(Instant::now(), if adaptive { map } else { bad_channels::ALL_CHANNELS });
                self.observer.channels_known(self.bad.told(), self.bad.map());
            }
            _ => {}
        }
    }

    fn on_stream(&mut self, addr: BdAddr, event: &SessionEvent) {
        let done = || Ok(Answer::default());
        if matches!(event, SessionEvent::Suspended { .. } | SessionEvent::Closed { .. }) && !self.is_output(addr) {
            let completed = self.engine.controller_packets(addr).1;
            self.after_voice.stopped(self.now(), completed);
        }
        match event {
            SessionEvent::Discovered(_) | SessionEvent::Configured(_) | SessionEvent::Stray { .. } => {}
            SessionEvent::Opened { mtu, .. } => {
                let payload = usize::from(*mtu).saturating_sub(RTP_HEADER_SIZE);
                let answer = || Ok(Answer { endpoints: Vec::new(), payload });
                self.answer(addr, |r| matches!(r, Request::Configure(_)), answer);
            }
            SessionEvent::Started { .. } => {
                let (now, completed) = (self.now(), self.engine.controller_packets(addr).1);
                let stale = self.media_to(addr).start(addr, now, completed);
                if !self.is_output(addr) {
                    self.after_voice.started(now, completed);
                    let central = (self.engine.role(addr) == Some(Role::Central)).then_some(self.local).flatten();
                    self.bad.started(Instant::now(), addr, central, completed);
                }
                if stale > 0 {
                    tracing::info!("dropped {stale} media packet(s) queued before the stream started");
                }
                self.answer(addr, |r| *r == Request::Start, done);
            }
            SessionEvent::Suspended { .. } => {
                self.media_to(addr).suspended(addr);
                self.answer(addr, |r| *r == Request::Suspend, done);
            }
            SessionEvent::Closed { .. } => {
                self.media_to(addr).closed(addr);
                self.answer(addr, |r| matches!(r, Request::Close | Request::Suspend), done);
                // The device ended what was being set up
                let ended = || Err(Error::Stream(Failure::BadState));
                self.answer(addr, |r| matches!(r, Request::Start | Request::Configure(_)), ended);
            }
            SessionEvent::Failed(step, failure) => {
                let about = |r: &Request| {
                    matches!(
                        (r, step),
                        (Request::Configure(_), Step::Configure)
                            | (Request::Start, Step::Start)
                            | (Request::Suspend, Step::Suspend)
                    )
                };
                // Still playing: the audio goes on
                if *step == Step::Suspend && *failure != Failure::BadState {
                    self.media_to(addr).resume(addr);
                }
                self.answer(addr, about, || Err(Error::Stream(*failure)));
            }
            SessionEvent::Delay(delay) => self.media_to(addr).set_sink_delay(addr, *delay),
        }
    }
}
