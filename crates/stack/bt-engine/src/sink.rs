//! This PC as a Bluetooth speaker, while that is turned on: a phone or
//! another PC finds it, pairs, sets one of its endpoints up and streams to
//! it. One source at a time.
//!
//! It runs beside the streams to headphones. A signaling channel belongs
//! here when a device opens it that this side does not connect to itself
//! ([`crate::a2dp`]); the source sets everything up, this side only answers.
//! Codecs are the caller's: the media packets go up as they came.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::l2cap::connection_result;

use crate::Time;
use crate::a2dp::Core;
use crate::acl::Class;
use crate::avdtp::{LocalEndpoint, Output, Session, SessionEvent, StreamConfig};
use crate::l2cap::{ChannelConfig, ChannelEvent};

/// What a source may send in one packet: more than any codec here fills
const MEDIA_MTU: u16 = 1691;

pub const CHANNEL: ChannelConfig = ChannelConfig { mtu: MEDIA_MTU, flush_timeout: None, secure: true };

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SinkEvent {
    /// Devices do not find this PC any more; those that paired still connect
    Hidden,
    Connected {
        addr: BdAddr,
        cid: u16,
    },
    /// The source set an endpoint up (`local_seid`: its place in the list,
    /// from 1)
    Configured(StreamConfig),
    MediaOpen,
    Started,
    Stopped,
    /// The stream is over, and its configuration with it
    Closed,
    Disconnected {
        cid: u16,
    },
    /// A media packet, from the RTP header on
    Media(Vec<u8>),
    /// The source controls the volume
    ControlOpen {
        cid: u16,
    },
    ControlClosed,
    /// 0 to 127
    Volume(u8),
}

#[derive(Debug)]
struct Source {
    addr: BdAddr,
    handle: u16,
    signaling: u16,
    /// Once the signaling channel is open
    session: Option<Session>,
    media: Option<u16>,
}

#[derive(Debug, Default)]
pub struct Sink {
    /// The endpoints offered, while it is on
    on: Option<Vec<LocalEndpoint>>,
    visible_until: Option<Time>,
    source: Option<Source>,
    out: VecDeque<SinkEvent>,
}

impl Sink {
    pub fn turn_on(&mut self, now: Time, endpoints: Vec<LocalEndpoint>, visible: Duration) {
        self.on = Some(endpoints);
        self.visible_until = Some(now + visible);
    }

    /// Takes nothing any more. The device whose link is to be ended.
    pub fn turn_off(&mut self) -> Option<BdAddr> {
        self.on = None;
        self.visible_until = None;
        self.source.as_ref().map(|s| s.addr)
    }

    pub fn is_on(&self) -> bool {
        self.on.is_some()
    }

    pub fn next_event(&mut self) -> Option<SinkEvent> {
        self.out.pop_front()
    }

    /// Nothing waits for its owner
    pub fn is_idle(&self) -> bool {
        self.out.is_empty()
    }

    /// A channel of the source's: the signaling or the media channel
    pub fn owns(&self, cid: u16) -> bool {
        self.source.as_ref().is_some_and(|s| s.signaling == cid || s.media == Some(cid))
    }

    pub fn source_link(&self) -> Option<u16> {
        self.source.as_ref().map(|s| s.handle)
    }

    pub fn is_source(&self, addr: BdAddr) -> bool {
        self.source.as_ref().is_some_and(|s| s.addr == addr)
    }

    /// An event of a channel [`Sink::owns`], or a new one of a device that
    /// is nobody else's
    pub fn on_channel(&mut self, now: Time, core: &mut Core, event: ChannelEvent) {
        match event {
            ChannelEvent::Incoming { cid, handle, .. } => self.on_incoming(now, core, cid, handle),
            ChannelEvent::Open { cid, mtu, .. } => {
                let (Some(s), Some(local)) = (self.source.as_mut(), &self.on) else {
                    return core.l2cap.close(now, cid);
                };
                if s.signaling == cid {
                    s.session = Some(Session::sink(local.clone(), mtu));
                    self.out.push_back(SinkEvent::Connected { addr: s.addr, cid });
                } else if let Some(session) = s.session.as_mut() {
                    session.on_media_open(mtu);
                    self.run(now, core);
                }
            }
            ChannelEvent::Data { cid, data } => {
                let Some(s) = self.source.as_mut() else { return };
                let Some(session) = s.session.as_mut() else { return };
                if s.media == Some(cid) {
                    // Some start before their START is answered
                    if session.has_stream() && self.on.is_some() {
                        self.out.push_back(SinkEvent::Media(data));
                    }
                } else {
                    session.on_packet(now, &data);
                    self.run(now, core);
                }
            }
            ChannelEvent::Closed { cid, .. } => self.on_closed(now, core, cid),
        }
    }

    fn on_incoming(&mut self, now: Time, core: &mut Core, cid: u16, handle: u16) {
        let refuse = connection_result::NO_RESOURCES;
        match self.source.as_mut() {
            Some(s) => {
                let expected = s.handle == handle && s.session.as_ref().is_some_and(Session::expects_media);
                if !expected || s.media.is_some() {
                    return core.l2cap.refuse(cid, refuse);
                }
                s.media = Some(cid);
            }
            None => {
                let Some(addr) = core.links.addr(handle).filter(|_| self.is_on()) else {
                    return core.l2cap.refuse(cid, refuse);
                };
                self.source = Some(Source { addr, handle, signaling: cid, session: None, media: None });
            }
        }
        core.l2cap.accept(now, cid);
    }

    fn on_closed(&mut self, now: Time, core: &mut Core, cid: u16) {
        let Some(s) = self.source.as_mut() else { return };
        if s.media == Some(cid) {
            s.media = None;
            if let Some(session) = s.session.as_mut() {
                session.on_media_closed(now);
                self.run(now, core);
            }
        } else if s.signaling == cid {
            if let Some(media) = s.media {
                core.l2cap.close(now, media);
            }
            let told = s.session.is_some();
            self.source = None;
            if told {
                self.out.push_back(SinkEvent::Disconnected { cid });
            }
        }
    }

    /// Does what the session asks for
    fn run(&mut self, now: Time, core: &mut Core) {
        let Some(s) = self.source.as_mut() else { return };
        let Some(session) = s.session.as_mut() else { return };
        while let Some(output) = session.next_output() {
            let event = match output {
                Output::Send(packet) => {
                    core.l2cap.send(s.signaling, &packet, Class::Control);
                    continue;
                }
                // The source opens it
                Output::OpenMedia => continue,
                Output::CloseMedia => {
                    if let Some(cid) = s.media {
                        core.l2cap.close(now, cid);
                    }
                    continue;
                }
                Output::Event(e) => e,
            };
            self.out.push_back(match event {
                SessionEvent::Configured(config) => SinkEvent::Configured(config),
                SessionEvent::Opened { .. } => SinkEvent::MediaOpen,
                SessionEvent::Started { .. } => SinkEvent::Started,
                SessionEvent::Suspended { .. } => SinkEvent::Stopped,
                SessionEvent::Closed { .. } => SinkEvent::Closed,
                SessionEvent::Discovered(_)
                | SessionEvent::Failed(..)
                | SessionEvent::Delay(_)
                | SessionEvent::Stray { .. } => continue,
            });
        }
    }

    pub fn next_timeout(&self) -> Option<Time> {
        let session = self.source.as_ref().and_then(|s| s.session.as_ref()).and_then(Session::next_timeout);
        self.visible_until.into_iter().chain(session).min()
    }

    /// True: the time in which devices find this PC is over
    pub fn on_timeout(&mut self, now: Time, core: &mut Core) -> bool {
        if let Some(session) = self.source.as_mut().and_then(|s| s.session.as_mut()) {
            session.on_timeout(now);
            self.run(now, core);
        }
        let hidden = self.visible_until.take_if(|t| *t <= now).is_some();
        if hidden {
            self.out.push_back(SinkEvent::Hidden);
        }
        hidden
    }
}

#[cfg(test)]
mod tests;
