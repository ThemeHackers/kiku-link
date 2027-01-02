//! A connection to a pair of headphones, from the page to the list of what
//! they can play, and back down in order.
//!
//! The link is secured before anything else is asked: some headphones
//! answer no SDP query before (#602). A device may open the signaling
//! channel itself at any point of this; its channel is used then.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::hci::status;
use bt_proto::l2cap::{DEFAULT_MTU, connection_result, psm};
use bt_proto::sdp::{attribute, uuid};

use crate::acl::{AclTx, Class};
use crate::avdtp::{Failure, LocalEndpoint, RemoteEndpoint, Session, SessionEvent, Step, StreamConfig};
use crate::l2cap::{ChannelConfig, ChannelEvent, Client, CloseReason, L2cap};
use crate::link::Links;
use crate::sdp::{Answer, QueryError, SdpClient};
use crate::{Note, Time};

/// From the link to the list of endpoints. Every step has its own, shorter
/// limit; this one is for a device that is slow in all of them.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
/// Closing the stream and the channels before the link is dropped
const LEAVE_TIMEOUT: Duration = Duration::from_secs(5);
/// The device closed the signaling channel: it may end the link itself
const RELEASED_TIMEOUT: Duration = Duration::from_secs(1);
/// A device that opened the signaling channel itself is asked for its
/// endpoints this much later: it may not listen yet when the channel opens,
/// and often asks for ours first
const DEVICE_FIRST: Duration = Duration::from_millis(100);
/// Audio still on its way when the stream is to stop
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

pub const CHANNEL: ChannelConfig = ChannelConfig { mtu: DEFAULT_MTU, flush_timeout: None, secure: true };

/// What the clients of L2CAP work with
#[derive(Debug)]
pub struct Core {
    pub links: Links,
    pub l2cap: L2cap,
    pub tx: AclTx,
    pub sdp: SdpClient,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectFailure {
    /// The device is off or away
    NoAnswer,
    /// It was connecting to us, and did not finish
    Crossed,
    /// The link key does not fit, or pairing failed (HCI status)
    Security(u8),
    /// The link broke or could not be made (HCI status)
    Link(u8),
    /// The device refused a channel or its list of endpoints
    Refused,
    /// It accepted a channel and never went on
    Stalled,
    /// No A2DP sink
    NotASink,
    Cancelled,
}

#[derive(Debug, PartialEq, Eq)]
pub enum A2dpEvent {
    /// The signaling channel is open; the endpoints are asked for next
    Signaling {
        addr: BdAddr,
        handle: u16,
        cid: u16,
    },
    /// The device's sinks are known; a stream can be configured
    Connected {
        addr: BdAddr,
        by_device: bool,
        endpoints: Vec<RemoteEndpoint>,
    },
    ConnectFailed {
        addr: BdAddr,
        failure: ConnectFailure,
    },
    /// The connection was given up; its link stays, unless the device
    /// confirmed nothing ([`Note::Silent`])
    Released {
        addr: BdAddr,
    },
    /// All of its channels are closed: the link is dropped next
    Dropping {
        addr: BdAddr,
    },
    Note {
        addr: BdAddr,
        note: Note,
    },
    /// The link is gone, and with it the stream (HCI reason)
    Disconnected {
        addr: BdAddr,
        reason: u8,
    },
    Stream {
        addr: BdAddr,
        event: SessionEvent,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Page,
    Secure,
    Sdp,
    Signaling,
    Discover,
    Up,
    Leaving,
}

/// What waits for the audio to be sent
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    Suspend,
    Close,
    Release,
    Disconnect,
}

#[derive(Debug)]
struct Peer {
    addr: BdAddr,
    handle: Option<u16>,
    phase: Phase,
    by_device: bool,
    /// A connect waits for its answer
    wanted: bool,
    /// Connected was told
    told: bool,
    deadline: Option<Time>,
    signaling: Option<u16>,
    /// The device's signaling channel while ours is opening too: the first
    /// one open is used
    second: Option<u16>,
    /// Which of the two the device opened
    theirs: Option<u16>,
    /// When its endpoints are asked for ([`DEVICE_FIRST`])
    discover_at: Option<Time>,
    media: Option<u16>,
    session: Option<Session>,
    endpoints: Vec<RemoteEndpoint>,
    after_media: Option<(After, Time)>,
    /// The stream and its signaling are closed; the link's other channels
    /// are closing
    closing_link: bool,
    /// Leaving, but not the link
    keep_link: bool,
    /// The device did not confirm the end of the signaling channel
    silent: bool,
}

#[derive(Debug)]
pub struct A2dp {
    local: Vec<LocalEndpoint>,
    peers: Vec<Peer>,
    out: VecDeque<A2dpEvent>,
}

impl A2dp {
    pub fn new(local: Vec<LocalEndpoint>) -> A2dp {
        A2dp { local, peers: Vec::new(), out: VecDeque::new() }
    }

    pub fn next_event(&mut self) -> Option<A2dpEvent> {
        self.out.pop_front()
    }

    /// Nothing waits for its owner
    pub fn is_idle(&self) -> bool {
        self.out.is_empty()
    }

    /// It connects to the device, or is connected
    pub fn has(&self, addr: BdAddr) -> bool {
        self.by_addr(addr).is_some()
    }

    fn by_addr(&self, addr: BdAddr) -> Option<usize> {
        self.peers.iter().position(|p| p.addr == addr)
    }

    fn by_handle(&self, handle: u16) -> Option<usize> {
        self.peers.iter().position(|p| p.handle == Some(handle))
    }

    fn add(&mut self, addr: BdAddr, handle: Option<u16>, phase: Phase, deadline: Option<Time>) -> usize {
        self.peers.push(Peer {
            addr,
            handle,
            phase,
            by_device: handle.is_some(),
            wanted: false,
            told: false,
            deadline,
            signaling: None,
            second: None,
            theirs: None,
            discover_at: None,
            media: None,
            session: None,
            endpoints: Vec::new(),
            after_media: None,
            closing_link: false,
            keep_link: false,
            silent: false,
        });
        self.peers.len() - 1
    }

    /// Connects; [`A2dpEvent::Connected`] or [`A2dpEvent::ConnectFailed`]
    /// follows
    pub fn connect(&mut self, now: Time, core: &mut Core, addr: BdAddr) {
        match self.by_addr(addr) {
            Some(i) if self.peers[i].phase == Phase::Up => self.connected(i),
            // Being set up already, or once the old link is gone
            Some(i) => self.peers[i].wanted = true,
            None => {
                let i = self.add(addr, None, Phase::Page, None);
                self.peers[i].wanted = true;
                core.links.connect(now, addr);
            }
        }
    }

    fn connected(&mut self, i: usize) {
        let p = &mut self.peers[i];
        p.phase = Phase::Up;
        p.deadline = None;
        p.wanted = false;
        p.told = true;
        self.out.push_back(A2dpEvent::Connected {
            addr: p.addr,
            by_device: p.by_device,
            endpoints: p.endpoints.clone(),
        });
    }

    /// Ends the connection, or a connect under way. Audio already handed
    /// over is sent first.
    pub fn disconnect(&mut self, now: Time, core: &mut Core, addr: BdAddr) {
        let Some(i) = self.by_addr(addr) else {
            // A link the device opened and has not used, or one left by
            // `release`; other channels may run over it
            if let Some(handle) = core.links.handle(addr).filter(|&h| core.links.is_up(h)) {
                let i = self.add(addr, Some(handle), Phase::Leaving, Some(now + LEAVE_TIMEOUT));
                self.leave(now, core, i);
            }
            return;
        };
        match self.peers[i].phase {
            Phase::Page => core.links.cancel_connect(now, addr),
            Phase::Leaving => {
                self.unwant(i);
                let p = &mut self.peers[i];
                // The link goes as well now
                if std::mem::take(&mut p.keep_link) {
                    self.out.push_back(A2dpEvent::Released { addr });
                }
            }
            Phase::Up => self.after_media(now, core, i, After::Disconnect),
            _ => self.fail(now, core, i, ConnectFailure::Cancelled),
        }
    }

    /// Not connected again once the old link is gone
    fn unwant(&mut self, i: usize) {
        let p = &mut self.peers[i];
        if std::mem::take(&mut p.wanted) {
            self.out.push_back(A2dpEvent::ConnectFailed { addr: p.addr, failure: ConnectFailure::Cancelled });
        }
    }

    /// Closes everything but the link: [`A2dpEvent::Released`] follows. A
    /// connect under way is given up with its link.
    pub fn release(&mut self, now: Time, core: &mut Core, addr: BdAddr) {
        match self.by_addr(addr) {
            None => self.out.push_back(A2dpEvent::Released { addr }),
            Some(i) if self.peers[i].phase == Phase::Up => self.after_media(now, core, i, After::Release),
            Some(i) if self.peers[i].phase == Phase::Leaving => self.unwant(i),
            Some(_) => self.disconnect(now, core, addr),
        }
    }

    pub fn configure(&mut self, now: Time, core: &mut Core, addr: BdAddr, config: StreamConfig) {
        self.with_session(now, core, addr, Step::Configure, |s| s.configure(now, config));
    }

    pub fn start(&mut self, now: Time, core: &mut Core, addr: BdAddr) {
        self.with_session(now, core, addr, Step::Start, |s| s.start(now));
    }

    /// Pauses the stream once the audio handed over is sent
    pub fn suspend(&mut self, now: Time, core: &mut Core, addr: BdAddr) {
        match self.by_addr(addr) {
            Some(i) if self.peers[i].phase == Phase::Up => self.after_media(now, core, i, After::Suspend),
            _ => self.no_stream(addr, Step::Suspend),
        }
    }

    /// Closes the stream, likewise
    pub fn close(&mut self, now: Time, core: &mut Core, addr: BdAddr) {
        match self.by_addr(addr) {
            Some(i) if self.peers[i].phase == Phase::Up => self.after_media(now, core, i, After::Close),
            _ => self.out.push_back(A2dpEvent::Stream { addr, event: SessionEvent::Closed { by_device: false } }),
        }
    }

    fn no_stream(&mut self, addr: BdAddr, step: Step) {
        let event = SessionEvent::Failed(step, Failure::BadState);
        self.out.push_back(A2dpEvent::Stream { addr, event });
    }

    fn with_session(&mut self, now: Time, core: &mut Core, addr: BdAddr, step: Step, f: impl FnOnce(&mut Session)) {
        let i = self.by_addr(addr).filter(|&i| self.peers[i].phase == Phase::Up);
        match i.and_then(|i| self.peers[i].session.as_mut().map(|s| (i, s))) {
            Some((i, session)) => {
                f(session);
                self.run_session(now, core, i);
            }
            None => self.no_stream(addr, step),
        }
    }

    /// Whether audio handed over now would go to the controller at once
    pub fn media_ready(&self, core: &Core, addr: BdAddr) -> bool {
        self.sending(addr).is_some_and(|(handle, _)| core.tx.media_ready(handle))
    }

    /// There is a stream to the device, playing or not
    pub fn has_stream(&self, addr: BdAddr) -> bool {
        self.peers.iter().any(|p| p.addr == addr && p.media.is_some())
    }

    /// The link and the media channel of a stream that plays
    fn sending(&self, addr: BdAddr) -> Option<(u16, u16)> {
        let p = self.peers.iter().find(|p| p.addr == addr && p.after_media.is_none())?;
        p.session.as_ref().filter(|s| s.is_streaming())?;
        p.handle.zip(p.media)
    }

    /// Queues a media packet, with an RTP header in front unless the codec
    /// has none. False when nothing plays or the packet is too large.
    pub fn send_media(
        &mut self,
        core: &mut Core,
        addr: BdAddr,
        timestamp: u32,
        marker: bool,
        rtp: bool,
        payload: &[u8],
    ) -> bool {
        let Some((_, cid)) = self.sending(addr) else { return false };
        if !rtp {
            return core.l2cap.send(cid, payload, Class::Media);
        }
        let session = self.peers.iter_mut().find(|p| p.addr == addr).and_then(|p| p.session.as_mut());
        let Some(session) = session else { return false };
        let mut packet = session.rtp_header(timestamp, marker).to_vec();
        packet.extend_from_slice(payload);
        core.l2cap.send(cid, &packet, Class::Media)
    }

    // ---- the way up ----

    pub fn on_link_up(&mut self, now: Time, core: &mut Core, handle: u16, addr: BdAddr) {
        if let Some(i) = self.by_addr(addr).filter(|&i| self.peers[i].phase == Phase::Page) {
            let p = &mut self.peers[i];
            p.handle = Some(handle);
            p.phase = Phase::Secure;
            p.deadline = Some(now + CONNECT_TIMEOUT);
            if !core.links.is_encrypted(handle) {
                self.out.push_back(A2dpEvent::Note { addr, note: Note::SecuresFirst });
            }
            core.links.secure(now, handle);
        }
    }

    pub fn on_page_failed(&mut self, now: Time, core: &mut Core, addr: BdAddr, status: u8) {
        if let Some(i) = self.by_addr(addr).filter(|&i| self.peers[i].phase == Phase::Page) {
            let failure = match status {
                status::PAGE_TIMEOUT | status::CONNECTION_ACCEPT_TIMEOUT => ConnectFailure::NoAnswer,
                status::CONNECTION_ALREADY_EXISTS => ConnectFailure::Crossed,
                status::UNKNOWN_CONNECTION => ConnectFailure::Cancelled,
                other => ConnectFailure::Link(other),
            };
            self.fail(now, core, i, failure);
        }
    }

    pub fn on_security(&mut self, now: Time, core: &mut Core, handle: u16, result: Result<(), u8>) {
        let Some(i) = self.by_handle(handle).filter(|&i| self.peers[i].phase == Phase::Secure) else { return };
        match result {
            Ok(()) => {
                self.peers[i].phase = Phase::Sdp;
                // Protocols and profiles
                let ranges = [(attribute::PROTOCOL_DESCRIPTOR_LIST, attribute::PROFILE_DESCRIPTOR_LIST)];
                core.sdp.query(now, &mut core.l2cap, Client::A2dp, handle, uuid::AUDIO_SINK, &ranges);
            }
            Err(status) => self.fail(now, core, i, ConnectFailure::Security(status)),
        }
    }

    pub fn on_sdp(&mut self, now: Time, core: &mut Core, answer: Answer) {
        let i = self.by_handle(answer.handle).filter(|&i| self.peers[i].phase == Phase::Sdp);
        let Some(i) = i else { return };
        match answer.result {
            Ok(records) if records.is_empty() => self.fail(now, core, i, ConnectFailure::NotASink),
            // What it did not tell in SDP, AVDTP will
            Ok(_) | Err(QueryError::Refused) => {
                self.peers[i].phase = Phase::Signaling;
                let cid = core.l2cap.open(now, answer.handle, psm::AVDTP, Client::A2dp, CHANNEL);
                self.peers[i].signaling = cid;
            }
            Err(QueryError::NoAnswer) => self.fail(now, core, i, ConnectFailure::Stalled),
            // The end of the link tells the reason
            Err(QueryError::Lost) if !core.links.is_up(answer.handle) => {}
            Err(QueryError::Lost) => self.fail(now, core, i, ConnectFailure::Refused),
        }
    }

    pub fn on_channel(&mut self, now: Time, core: &mut Core, event: ChannelEvent) {
        match event {
            ChannelEvent::Incoming { cid, handle, .. } => self.on_incoming(now, core, cid, handle),
            ChannelEvent::Open { cid, handle, mtu } => self.on_open(now, core, cid, handle, mtu),
            ChannelEvent::Data { cid, data } => {
                let Some(i) = self.peers.iter().position(|p| p.signaling == Some(cid)) else { return };
                let addr = self.peers[i].addr;
                if let Some(s) = self.peers[i].session.as_mut() {
                    s.on_packet(now, &data);
                    let refused = s.take_refusal().map(Note::StreamCommandRefused);
                    self.out.extend(refused.map(|note| A2dpEvent::Note { addr, note }));
                    self.run_session(now, core, i);
                }
            }
            ChannelEvent::Closed { cid, handle, reason } => self.on_closed(now, core, cid, handle, reason),
        }
    }

    fn on_incoming(&mut self, now: Time, core: &mut Core, cid: u16, handle: u16) {
        let Some(addr) = core.links.addr(handle) else { return };
        let i = match self.by_handle(handle) {
            Some(i) => i,
            None => self.add(addr, Some(handle), Phase::Signaling, Some(now + CONNECT_TIMEOUT)),
        };
        let p = &mut self.peers[i];
        match &p.session {
            _ if p.phase == Phase::Leaving => return core.l2cap.refuse(cid, connection_result::NO_RESOURCES),
            Some(s) if s.expects_media() && p.media.is_none() => p.media = Some(cid),
            Some(_) => return core.l2cap.refuse(cid, connection_result::NO_RESOURCES),
            None if p.signaling.is_none() => {
                core.sdp.cancel(now, &mut core.l2cap, Client::A2dp, handle);
                if p.phase == Phase::Sdp {
                    self.out.push_back(A2dpEvent::Note { addr, note: Note::QueryDropped });
                }
                p.phase = Phase::Signaling;
                p.signaling = Some(cid);
                p.theirs = Some(cid);
            }
            None if p.second.is_none() => {
                p.second = Some(cid);
                p.theirs = Some(cid);
            }
            None => return core.l2cap.refuse(cid, connection_result::NO_RESOURCES),
        }
        core.l2cap.accept(now, cid);
    }

    fn on_open(&mut self, now: Time, core: &mut Core, cid: u16, handle: u16, mtu: u16) {
        let Some(i) = self.by_handle(handle) else { return core.l2cap.close(now, cid) };
        let p = &mut self.peers[i];
        if p.media == Some(cid) {
            if let Some(s) = p.session.as_mut() {
                s.on_media_open(mtu);
            }
        } else if p.session.is_none() && (p.signaling == Some(cid) || p.second == Some(cid)) {
            let other = if p.signaling == Some(cid) { p.second.take() } else { p.signaling.take() };
            p.second = None;
            p.signaling = Some(cid);
            p.phase = Phase::Discover;
            let mut session = Session::new(self.local.clone(), mtu);
            if p.theirs == Some(cid) {
                p.discover_at = Some(now + DEVICE_FIRST);
            } else {
                // A device older than AVDTP 1.3 refuses it once
                session.discover(now, true);
            }
            p.session = Some(session);
            self.out.push_back(A2dpEvent::Signaling { addr: p.addr, handle, cid });
            if let Some(other) = other {
                core.l2cap.close(now, other);
            }
        } else {
            return core.l2cap.close(now, cid);
        }
        self.run_session(now, core, i);
    }

    fn on_closed(&mut self, now: Time, core: &mut Core, cid: u16, handle: u16, reason: CloseReason) {
        let Some(i) = self.by_handle(handle) else { return };
        let p = &mut self.peers[i];
        if p.media == Some(cid) {
            p.media = None;
            if let Some(s) = p.session.as_mut() {
                s.on_media_closed(now);
                self.run_session(now, core, i);
            }
        } else if p.second == Some(cid) {
            p.second = None;
        } else if p.signaling == Some(cid) {
            p.signaling = p.second.take();
            if p.signaling.is_some() {
                return;
            }
            p.session = None;
            p.discover_at = None;
            p.silent = reason == CloseReason::Unconfirmed;
            match (p.phase, reason) {
                (Phase::Leaving, _) => self.leave(now, core, i),
                // Nothing can be asked of it any more. Headphones turned off
                // end the link next, with a reason that says so.
                (Phase::Up, _) => {
                    p.phase = Phase::Leaving;
                    p.deadline = Some(now + RELEASED_TIMEOUT);
                }
                // The device's own link stays: it may open A2DP there itself
                // a moment later (issue #671)
                (Phase::Signaling, CloseReason::Refused(_)) if core.links.is_by_device(handle) => {
                    let p = self.peers.remove(i);
                    if p.wanted {
                        let failure = ConnectFailure::Refused;
                        self.out.push_back(A2dpEvent::ConnectFailed { addr: p.addr, failure });
                    }
                }
                _ => {
                    let failure = match reason {
                        CloseReason::NoAnswer | CloseReason::ConfigStalled => ConnectFailure::Stalled,
                        CloseReason::Security => ConnectFailure::Security(status::AUTHENTICATION_FAILURE),
                        _ => ConnectFailure::Refused,
                    };
                    self.fail(now, core, i, failure);
                }
            }
        }
    }

    /// Does what the session asks for
    fn run_session(&mut self, now: Time, core: &mut Core, i: usize) {
        loop {
            let p = &mut self.peers[i];
            let (Some(session), Some(handle)) = (p.session.as_mut(), p.handle) else { return };
            let Some(output) = session.next_output() else { return };
            match output {
                crate::avdtp::Output::Send(packet) => {
                    if let Some(cid) = p.signaling {
                        core.l2cap.send(cid, &packet, Class::Control);
                    }
                }
                crate::avdtp::Output::OpenMedia => {
                    p.media = core.l2cap.open(now, handle, psm::AVDTP, Client::A2dp, CHANNEL);
                    if p.media.is_none() {
                        session.on_media_closed(now);
                    }
                }
                crate::avdtp::Output::CloseMedia => {
                    core.tx.drop_media(handle);
                    if let Some(cid) = p.media {
                        core.l2cap.close(now, cid);
                    }
                }
                crate::avdtp::Output::Event(SessionEvent::Discovered(endpoints)) => {
                    p.endpoints = endpoints;
                    if p.phase == Phase::Discover {
                        self.connected(i);
                    }
                }
                crate::avdtp::Output::Event(SessionEvent::Failed(Step::Discover, f)) => {
                    let failure =
                        if f == Failure::NoAnswer { ConnectFailure::Stalled } else { ConnectFailure::Refused };
                    if p.phase == Phase::Discover {
                        self.fail(now, core, i, failure);
                    }
                }
                crate::avdtp::Output::Event(event) => {
                    let closed = matches!(event, SessionEvent::Closed { .. });
                    self.out.push_back(A2dpEvent::Stream { addr: p.addr, event });
                    if closed && p.phase == Phase::Leaving {
                        self.leave(now, core, i);
                    }
                }
            }
        }
    }

    // ---- the way down ----

    /// The connection does not come about: the link is dropped, so that the
    /// next try starts afresh
    fn fail(&mut self, now: Time, core: &mut Core, i: usize, failure: ConnectFailure) {
        let p = &mut self.peers[i];
        let addr = p.addr;
        if std::mem::take(&mut p.wanted) {
            self.out.push_back(A2dpEvent::ConnectFailed { addr, failure });
        }
        let p = &mut self.peers[i];
        match p.handle {
            Some(handle) => {
                p.phase = Phase::Leaving;
                p.deadline = None;
                core.sdp.cancel(now, &mut core.l2cap, Client::A2dp, handle);
                core.links.disconnect(now, handle, status::REMOTE_USER_TERMINATED);
            }
            None => {
                self.peers.remove(i);
            }
        }
    }

    fn after_media(&mut self, now: Time, core: &mut Core, i: usize, after: After) {
        let p = &mut self.peers[i];
        // Disconnecting closes, closing suspends
        let after = match p.after_media {
            Some((a, _)) if a as u8 > after as u8 => a,
            _ => after,
        };
        p.after_media = Some((after, p.after_media.map_or(now + DRAIN_TIMEOUT, |a| a.1)));
        self.check_media(now, core);
    }

    /// Drops the links whose last channels have closed, or lets them go
    fn check_closing(&mut self, now: Time, core: &mut Core) {
        let closed =
            |p: &Peer, core: &Core| p.closing_link && p.handle.is_some_and(|handle| !core.l2cap.is_closing(handle));
        while let Some(i) = self.peers.iter().position(|p| closed(p, core)) {
            let p = &mut self.peers[i];
            let (addr, Some(handle)) = (p.addr, p.handle) else { return };
            if p.keep_link && p.silent {
                self.drop_silent(now, core, i);
            } else if p.keep_link {
                let p = self.peers.remove(i);
                self.out.push_back(A2dpEvent::Released { addr });
                if p.wanted {
                    self.connect(now, core, addr);
                }
            } else {
                p.closing_link = false;
                p.deadline = None;
                self.out.push_back(A2dpEvent::Dropping { addr });
                core.links.disconnect(now, handle, status::REMOTE_USER_TERMINATED);
            }
        }
    }

    /// A device that confirms nothing: nothing more would come over its link
    fn drop_silent(&mut self, now: Time, core: &mut Core, i: usize) {
        let p = &mut self.peers[i];
        (p.keep_link, p.closing_link, p.deadline) = (false, false, None);
        self.out.push_back(A2dpEvent::Note { addr: p.addr, note: Note::Silent });
        self.out.push_back(A2dpEvent::Released { addr: p.addr });
        if let Some(handle) = p.handle {
            core.links.disconnect(now, handle, status::REMOTE_USER_TERMINATED);
        }
    }

    /// Goes on with what waited for the audio to be sent, or for channels
    /// to close
    pub fn check(&mut self, now: Time, core: &mut Core) {
        self.check_media(now, core);
        self.check_closing(now, core);
    }

    fn check_media(&mut self, now: Time, core: &mut Core) {
        for i in 0..self.peers.len() {
            let p = &mut self.peers[i];
            let (Some((after, deadline)), Some(handle)) = (p.after_media, p.handle) else { continue };
            if deadline > now && (!core.tx.media_sent(handle) || core.tx.in_controller(handle) > 0) {
                continue;
            }
            core.tx.drop_media(handle);
            p.after_media = None;
            match (after, p.session.as_mut()) {
                (After::Disconnect | After::Release, _) => {
                    p.phase = Phase::Leaving;
                    p.keep_link = after == After::Release;
                    p.deadline = Some(now + LEAVE_TIMEOUT);
                    self.leave(now, core, i);
                }
                (After::Suspend, Some(s)) => s.suspend(now),
                (After::Close, Some(s)) => s.close(now),
                (_, None) => {}
            }
            self.run_session(now, core, i);
        }
    }

    /// The next step down: the stream, the signaling channel, what else runs
    /// over the link, the link
    fn leave(&mut self, now: Time, core: &mut Core, i: usize) {
        let p = &mut self.peers[i];
        let Some(handle) = p.handle else { return };
        match (p.session.as_mut().filter(|s| s.has_stream()), p.signaling) {
            (Some(s), Some(_)) => s.close(now),
            (_, Some(cid)) => core.l2cap.close(now, cid),
            (_, None) => {
                p.closing_link = true;
                core.l2cap.close_link(now, handle);
            }
        }
    }

    pub fn on_link_down(&mut self, now: Time, core: &mut Core, handle: u16, reason: u8) {
        let Some(i) = self.by_handle(handle) else { return };
        let p = self.peers.remove(i);
        if p.keep_link {
            self.out.push_back(A2dpEvent::Released { addr: p.addr });
        }
        if p.told {
            self.out.push_back(A2dpEvent::Disconnected { addr: p.addr, reason });
        }
        if p.phase == Phase::Leaving && p.wanted {
            // Asked for while the old link went down
            self.connect(now, core, p.addr);
        } else if p.wanted {
            let failure = match reason {
                status::REMOTE_USER_TERMINATED | status::REMOTE_LOW_RESOURCES | status::REMOTE_POWER_OFF => {
                    ConnectFailure::Refused
                }
                status::AUTHENTICATION_FAILURE | status::PIN_OR_KEY_MISSING => ConnectFailure::Security(reason),
                other => ConnectFailure::Link(other),
            };
            self.out.push_back(A2dpEvent::ConnectFailed { addr: p.addr, failure });
        }
    }

    // ---- time ----

    pub fn next_timeout(&self) -> Option<Time> {
        let peers = self.peers.iter().flat_map(|p| {
            let session = p.session.as_ref().and_then(Session::next_timeout);
            [p.deadline, p.discover_at, p.after_media.map(|a| a.1), session]
        });
        peers.flatten().min()
    }

    pub fn on_timeout(&mut self, now: Time, core: &mut Core) {
        for i in 0..self.peers.len() {
            let p = &mut self.peers[i];
            let discover = p.discover_at.take_if(|t| *t <= now).is_some();
            if let Some(s) = p.session.as_mut() {
                s.on_timeout(now);
                if discover {
                    s.discover(now, true);
                }
                self.run_session(now, core, i);
            }
        }
        self.check_media(now, core);
        while let Some(i) = self.peers.iter().position(|p| p.deadline.is_some_and(|t| t <= now)) {
            let p = &mut self.peers[i];
            p.deadline = None;
            match (p.phase, p.handle) {
                (Phase::Leaving, _) if p.keep_link => self.drop_silent(now, core, i),
                (Phase::Leaving, Some(handle)) => {
                    p.closing_link = false;
                    core.links.disconnect(now, handle, status::REMOTE_USER_TERMINATED);
                }
                _ => self.fail(now, core, i, ConnectFailure::Stalled),
            }
        }
    }
}
