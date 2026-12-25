//! RFCOMM (1.2): one multiplexer session per link, over one L2CAP channel,
//! and in it a DLC for each service. This side has one service at most
//! ([`Rfcomm::serve`]): any other DLC the device wants to open is refused.
//!
//! Whoever opens the session is its initiator. That can be the device; the
//! application's DLCs then go through its session.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::l2cap::{connection_result, psm};
use bt_proto::rfcomm::{
    CHANNELS, FLOW_AGREED, FLOW_ASKED, FRAME_OVERHEAD, Frame, Kind, MAX_INITIAL_CREDITS, Message, Parameters, Parsed,
    SIGNAL_FLOW_OFF, SIGNALS_READY,
};

use crate::Time;
use crate::acl::Class;
use crate::channels::{AppEvent, CHANNEL, End, end_of};
use crate::l2cap::{ChannelEvent, Client, CloseReason, L2cap};

/// Each step of opening a session and a DLC. A device that asks its user
/// first would need longer; none is known to.
const STEP_TIMEOUT: Duration = Duration::from_secs(10);
/// The device tells its signals right after the DLC is open. One that does
/// not takes data all the same.
const SIGNALS_TIMEOUT: Duration = Duration::from_secs(1);
/// Closing a DLC, and what is left to send before that
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// A session without a DLC stays for the next one
const IDLE_TIMEOUT: Duration = Duration::from_secs(1);
/// Frames the device may send ahead, and when it gets the next credits
const CREDITS: u32 = 32;
const LOW_CREDITS: u32 = 16;
const PRIORITY: u8 = 7;
/// The information of a frame without parameters agreed on (5.5.3)
const DEFAULT_MAX_FRAME: u16 = 127;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DlcState {
    /// For the session
    Waiting,
    /// The device agreed on parameters for one of this side's service, and
    /// opens it next
    Awaited,
    /// Its parameters are proposed
    Negotiating,
    /// SABM sent
    Opening,
    /// Open, once the signals were told both ways
    Signals {
        told: bool,
        taken: bool,
    },
    Open,
    /// DISC sent; the application knows nothing of it any more
    Closing,
}

#[derive(Debug)]
struct Dlc {
    id: u32,
    channel: u8,
    /// Of this side's service
    served: bool,
    state: DlcState,
    deadline: Option<Time>,
    max_frame: u16,
    /// Frames the device takes yet
    tx_credits: u32,
    /// Frames it may send yet
    rx_credits: u32,
    /// Its signals say that it takes no frames (without credits only)
    held: bool,
    queue: VecDeque<Vec<u8>>,
    queued: usize,
    /// Closed by the application: once the queue is sent
    closing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The L2CAP channel opens
    Channel,
    /// SABM on DLC 0 sent, or awaited
    Starting,
    Up,
    /// The L2CAP channel closes
    Closing,
}

#[derive(Debug)]
struct Session {
    handle: u16,
    cid: u16,
    initiator: bool,
    state: State,
    deadline: Option<Time>,
    /// The largest information of a frame on this L2CAP channel
    max_frame: u16,
    /// Credit based flow control, once agreed
    credits: bool,
    /// The device takes no frames on any DLC (without credits only)
    held: bool,
    dlcs: Vec<Dlc>,
}

/// This side's service
#[derive(Debug, Clone, Copy)]
struct Service {
    channel: u8,
    first_id: u32,
    next_id: u32,
}

#[derive(Debug, Default)]
pub struct Rfcomm {
    service: Option<Service>,
    sessions: Vec<Session>,
    out: VecDeque<AppEvent>,
}

impl Rfcomm {
    pub fn next_event(&mut self) -> Option<AppEvent> {
        self.out.pop_front()
    }

    /// Nothing waits for its owner
    pub fn is_idle(&self) -> bool {
        self.out.is_empty()
    }

    /// Lets devices open a server channel, one at a time:
    /// [`AppEvent::Accepted`]. Its DLCs are named from `first_id` on.
    pub fn serve(&mut self, channel: u8, first_id: u32) {
        self.service = Some(Service { channel, first_id, next_id: first_id });
    }

    /// Opens a DLC to a server channel: [`AppEvent::Open`] or
    /// [`AppEvent::Closed`] follows
    pub fn open(&mut self, now: Time, l2cap: &mut L2cap, id: u32, handle: u16, channel: u8) {
        if !CHANNELS.contains(&channel) {
            return self.out.push_back(AppEvent::Closed { id, end: End::Declined });
        }
        let i = match self.sessions.iter().position(|s| s.handle == handle) {
            Some(i) => i,
            None => {
                let Some(cid) = l2cap.open(now, handle, psm::RFCOMM, Client::Rfcomm, CHANNEL) else {
                    return self.out.push_back(AppEvent::Closed { id, end: End::Remote });
                };
                self.sessions.push(Session::new(handle, cid, true));
                self.sessions.len() - 1
            }
        };
        let s = &mut self.sessions[i];
        // One that closes is out of the way before the next SABM
        if s.dlcs.iter().any(|d| d.channel == channel && !d.served && d.state != DlcState::Closing) {
            return self.out.push_back(AppEvent::Closed { id, end: End::AlreadyOpen });
        }
        s.dlcs.push(Dlc::new(id, channel, false));
        s.go_on(now, l2cap);
    }

    /// Bytes that wait for the device; None when it is not open
    pub fn queued(&self, id: u32) -> Option<usize> {
        let all = self.sessions.iter().flat_map(|s| &s.dlcs);
        all.into_iter().find(|d| d.takes_data(id)).map(|d| d.queued)
    }

    /// Sends data, cut into frames
    pub fn send(&mut self, l2cap: &mut L2cap, id: u32, data: &[u8]) -> bool {
        for s in &mut self.sessions {
            if let Some(i) = s.dlcs.iter().position(|d| d.takes_data(id)) {
                let d = &mut s.dlcs[i];
                d.queue.extend(data.chunks(d.max_frame.into()).map(<[u8]>::to_vec));
                d.queued += data.len();
                s.pump(l2cap, i);
                return true;
            }
        }
        false
    }

    /// Closes a DLC, one that is open behind the data sent before; no event
    /// follows. False: no such DLC.
    pub fn close(&mut self, now: Time, l2cap: &mut L2cap, id: u32) -> bool {
        for s in &mut self.sessions {
            let ours = |d: &Dlc| d.id == id && !d.closing && d.state != DlcState::Closing;
            let Some(i) = s.dlcs.iter().position(ours) else { continue };
            let d = &mut s.dlcs[i];
            match d.state {
                DlcState::Waiting | DlcState::Negotiating => {
                    s.dlcs.remove(i);
                }
                DlcState::Open if !d.queue.is_empty() => {
                    d.closing = true;
                    d.deadline = Some(now + CLOSE_TIMEOUT);
                }
                _ => s.disconnect(now, l2cap, i),
            }
            s.go_on(now, l2cap);
            return true;
        }
        false
    }

    pub fn on_channel(&mut self, now: Time, l2cap: &mut L2cap, event: ChannelEvent) {
        match event {
            ChannelEvent::Incoming { cid, handle, .. } => {
                if self.sessions.iter().any(|s| s.handle == handle) {
                    return l2cap.refuse(cid, connection_result::NO_RESOURCES);
                }
                self.sessions.push(Session::new(handle, cid, false));
                l2cap.accept(now, cid);
            }
            ChannelEvent::Open { cid, mtu, .. } => {
                let Some(s) = self.sessions.iter_mut().find(|s| s.cid == cid) else { return };
                s.max_frame = mtu.min(CHANNEL.mtu).saturating_sub(FRAME_OVERHEAD).max(1);
                s.state = State::Starting;
                s.deadline = Some(now + STEP_TIMEOUT);
                if s.initiator {
                    s.send(l2cap, Kind::Sabm, 0);
                }
            }
            ChannelEvent::Data { cid, data } => {
                let Some(s) = self.sessions.iter_mut().find(|s| s.cid == cid) else { return };
                // What cannot be read is dropped: the timeouts go on
                if let Ok(frame) = Frame::parse(&data, s.credits) {
                    s.on_frame(now, l2cap, &mut self.out, &mut self.service, frame);
                }
            }
            ChannelEvent::Closed { cid, reason, .. } => self.on_closed(now, l2cap, cid, reason),
        }
    }

    fn on_closed(&mut self, now: Time, l2cap: &mut L2cap, cid: u16, reason: CloseReason) {
        let Some(i) = self.sessions.iter().position(|s| s.cid == cid) else { return };
        let s = self.sessions.remove(i);
        // Asked for while the session closed for want of DLCs: the next one
        let again = s.state == State::Closing && reason != CloseReason::LinkDown;
        for d in s.dlcs {
            if again && d.state == DlcState::Waiting {
                self.open(now, l2cap, d.id, s.handle, d.channel);
            } else if d.state != DlcState::Closing && !d.closing {
                let open = matches!(d.state, DlcState::Open | DlcState::Signals { .. });
                self.out.push_back(AppEvent::Closed { id: d.id, end: end_of(reason, open) });
            }
        }
    }

    pub fn next_timeout(&self) -> Option<Time> {
        let dlcs = self.sessions.iter().flat_map(|s| &s.dlcs).filter_map(|d| d.deadline);
        dlcs.chain(self.sessions.iter().filter_map(|s| s.deadline)).min()
    }

    pub fn on_timeout(&mut self, now: Time, l2cap: &mut L2cap) {
        for s in &mut self.sessions {
            s.on_timeout(now, l2cap, &mut self.out);
        }
    }
}

impl Dlc {
    fn new(id: u32, channel: u8, served: bool) -> Dlc {
        Dlc {
            id,
            channel,
            served,
            state: DlcState::Waiting,
            deadline: None,
            max_frame: 0,
            tx_credits: 0,
            rx_credits: 0,
            held: false,
            queue: VecDeque::new(),
            queued: 0,
            closing: false,
        }
    }

    fn takes_data(&self, id: u32) -> bool {
        self.id == id && self.state == DlcState::Open && !self.closing
    }
}

impl Session {
    fn new(handle: u16, cid: u16, initiator: bool) -> Session {
        Session {
            handle,
            cid,
            initiator,
            state: State::Channel,
            deadline: None,
            max_frame: 0,
            credits: false,
            held: false,
            dlcs: Vec::new(),
        }
    }

    /// The device's server channels have the direction bit of the side that
    /// did not open the session (5.4)
    fn dlci(&self, d: &Dlc) -> u8 {
        d.channel << 1 | u8::from(self.initiator == d.served)
    }

    fn send(&self, l2cap: &mut L2cap, kind: Kind, dlci: u8) {
        l2cap.send(self.cid, &Frame::new(self.initiator, kind, dlci).encode(), Class::Control);
    }

    fn message(&self, l2cap: &mut L2cap, command: bool, message: &Message) {
        let mut f = Frame::new(self.initiator, Kind::Uih, 0);
        f.data = message.encode(command);
        l2cap.send(self.cid, &f.encode(), Class::Control);
    }

    /// Starts what waits for the session, and ends one without a DLC
    fn go_on(&mut self, now: Time, l2cap: &mut L2cap) {
        if self.state != State::Up {
            return;
        }
        for i in 0..self.dlcs.len() {
            let channel = self.dlcs[i].channel;
            let closing = self.dlcs.iter().any(|d| d.channel == channel && !d.served && d.state == DlcState::Closing);
            if self.dlcs[i].state != DlcState::Waiting || closing {
                continue;
            }
            let (dlci, max_frame) = (self.dlci(&self.dlcs[i]), self.max_frame);
            let credits = MAX_INITIAL_CREDITS;
            let p = Parameters { dlci, flow: FLOW_ASKED, priority: PRIORITY, max_frame, credits };
            self.message(l2cap, true, &Message::Parameters(p));
            let d = &mut self.dlcs[i];
            d.state = DlcState::Negotiating;
            d.deadline = Some(now + STEP_TIMEOUT);
        }
        self.deadline = self.dlcs.is_empty().then_some(now + IDLE_TIMEOUT);
    }

    fn find(&self, dlci: u8) -> Option<usize> {
        self.dlcs.iter().position(|d| d.state != DlcState::Waiting && self.dlci(d) == dlci)
    }

    fn disconnect(&mut self, now: Time, l2cap: &mut L2cap, i: usize) {
        self.send(l2cap, Kind::Disc, self.dlci(&self.dlcs[i]));
        let d = &mut self.dlcs[i];
        d.state = DlcState::Closing;
        d.deadline = Some(now + CLOSE_TIMEOUT);
    }

    /// Takes a DLC out; the application is told, if it still has it
    fn end(&mut self, i: usize, out: &mut VecDeque<AppEvent>, end: End) {
        let d = self.dlcs.remove(i);
        if d.state != DlcState::Closing && !d.closing {
            out.push_back(AppEvent::Closed { id: d.id, end });
        }
    }

    /// Sends what the device takes now
    fn pump(&mut self, l2cap: &mut L2cap, i: usize) {
        let dlci = self.dlci(&self.dlcs[i]);
        let held = !self.credits && (self.held || self.dlcs[i].held);
        while !held && (!self.credits || self.dlcs[i].tx_credits > 0) {
            let d = &mut self.dlcs[i];
            let Some(data) = d.queue.pop_front() else { break };
            d.queued -= data.len();
            d.tx_credits = d.tx_credits.saturating_sub(1);
            let mut f = Frame::new(self.initiator, Kind::Uih, dlci);
            f.data = data;
            l2cap.send(self.cid, &f.encode(), Class::Control);
        }
    }

    /// Sends what waits on every DLC, and closes those that waited for that
    fn pump_all(&mut self, now: Time, l2cap: &mut L2cap) {
        for i in 0..self.dlcs.len() {
            if self.dlcs[i].state == DlcState::Open {
                self.pump(l2cap, i);
                if self.dlcs[i].closing && self.dlcs[i].queue.is_empty() {
                    self.disconnect(now, l2cap, i);
                }
            }
        }
    }

    /// Lets the device send [`CREDITS`] frames
    fn give_credits(&mut self, l2cap: &mut L2cap, i: usize) {
        let dlci = self.dlci(&self.dlcs[i]);
        let d = &mut self.dlcs[i];
        if self.credits && d.rx_credits <= LOW_CREDITS {
            let mut f = Frame::new(self.initiator, Kind::Uih, dlci);
            f.credits = Some((CREDITS - d.rx_credits) as u8);
            d.rx_credits = CREDITS;
            l2cap.send(self.cid, &f.encode(), Class::Control);
        }
    }

    /// A DLC of this side's service the device opens, if there is none yet
    fn accept(&mut self, now: Time, service: &mut Option<Service>, dlci: u8) -> Option<usize> {
        let s = service.as_mut()?;
        let mut d = Dlc::new(s.next_id, s.channel, true);
        if self.state != State::Up || self.dlci(&d) != dlci || self.dlcs.iter().any(|d| d.served) {
            return None;
        }
        s.next_id = s.next_id.checked_add(1).unwrap_or(s.first_id);
        d.state = DlcState::Awaited;
        d.deadline = Some(now + STEP_TIMEOUT);
        d.max_frame = self.max_frame.min(DEFAULT_MAX_FRAME);
        self.dlcs.push(d);
        self.deadline = None;
        Some(self.dlcs.len() - 1)
    }

    fn on_frame(
        &mut self,
        now: Time,
        l2cap: &mut L2cap,
        out: &mut VecDeque<AppEvent>,
        service: &mut Option<Service>,
        f: Frame,
    ) {
        if f.dlci == 0 {
            return self.on_session_frame(now, l2cap, out, service, &f);
        }
        if f.kind == Kind::Sabm && self.find(f.dlci).is_none() {
            // Without parameters: the usual ones
            self.accept(now, service, f.dlci);
        }
        let Some(i) = self.find(f.dlci) else {
            // No service of this side's
            if matches!(f.kind, Kind::Sabm | Kind::Disc) {
                self.send(l2cap, Kind::Dm, f.dlci);
            }
            return;
        };
        match f.kind {
            Kind::Ua => match self.dlcs[i].state {
                DlcState::Opening => self.signals(now, l2cap, i),
                DlcState::Closing => {
                    self.dlcs.remove(i);
                }
                _ => {}
            },
            Kind::Dm => {
                let open = matches!(self.dlcs[i].state, DlcState::Open | DlcState::Signals { .. });
                self.end(i, out, if open { End::Remote } else { End::Declined });
            }
            Kind::Disc => {
                self.send(l2cap, Kind::Ua, f.dlci);
                self.end(i, out, End::Remote);
            }
            Kind::Sabm if self.dlcs[i].state == DlcState::Awaited => {
                self.send(l2cap, Kind::Ua, f.dlci);
                out.push_back(AppEvent::Accepted { id: self.dlcs[i].id, handle: self.handle });
                self.signals(now, l2cap, i);
            }
            Kind::Sabm => self.send(l2cap, Kind::Dm, f.dlci),
            Kind::Uih => return self.on_data(now, l2cap, out, i, f),
        }
        self.go_on(now, l2cap);
    }

    fn on_data(&mut self, now: Time, l2cap: &mut L2cap, out: &mut VecDeque<AppEvent>, i: usize, f: Frame) {
        // A device that sends before it has told its signals is open
        if matches!(self.dlcs[i].state, DlcState::Signals { .. }) {
            self.opened(l2cap, out, i);
        }
        let d = &mut self.dlcs[i];
        if d.state != DlcState::Open {
            return;
        }
        d.tx_credits += u32::from(f.credits.unwrap_or(0));
        if !f.data.is_empty() {
            d.rx_credits = d.rx_credits.saturating_sub(1);
            if !d.closing {
                out.push_back(AppEvent::Data { id: d.id, data: f.data });
            }
            self.give_credits(l2cap, i);
        }
        self.pump_all(now, l2cap);
    }

    /// The DLC is open, the signals are told next
    fn signals(&mut self, now: Time, l2cap: &mut L2cap, i: usize) {
        let dlci = self.dlci(&self.dlcs[i]);
        let d = &mut self.dlcs[i];
        d.state = DlcState::Signals { told: false, taken: false };
        d.deadline = Some(now + SIGNALS_TIMEOUT);
        self.message(l2cap, true, &Message::ModemStatus { dlci, signals: SIGNALS_READY });
    }

    fn opened(&mut self, l2cap: &mut L2cap, out: &mut VecDeque<AppEvent>, i: usize) {
        let d = &mut self.dlcs[i];
        d.state = DlcState::Open;
        d.deadline = None;
        out.push_back(AppEvent::Open { id: d.id, mtu: d.max_frame });
        self.give_credits(l2cap, i);
    }

    fn on_session_frame(
        &mut self,
        now: Time,
        l2cap: &mut L2cap,
        out: &mut VecDeque<AppEvent>,
        service: &mut Option<Service>,
        f: &Frame,
    ) {
        match (f.kind, self.state) {
            (Kind::Sabm, _) => {
                self.send(l2cap, Kind::Ua, 0);
                if self.state == State::Starting && !self.initiator {
                    self.state = State::Up;
                }
            }
            (Kind::Ua, State::Starting) if self.initiator => self.state = State::Up,
            // The device closes the L2CAP channel next; if not, this side
            (Kind::Disc | Kind::Dm, _) => {
                if f.kind == Kind::Disc {
                    self.send(l2cap, Kind::Ua, 0);
                }
                let end = if self.state == State::Up { End::Remote } else { End::Declined };
                while !self.dlcs.is_empty() {
                    self.end(0, out, end);
                }
                self.state = State::Closing;
                self.deadline = Some(now + IDLE_TIMEOUT);
                return;
            }
            (Kind::Uih, _) => match Message::parse(&f.data) {
                Ok(Parsed::Message { command, message }) => self.on_message(now, l2cap, out, service, command, message),
                Ok(Parsed::Unknown(kind)) => self.message(l2cap, false, &Message::NotSupported(kind)),
                Err(_) => {}
            },
            _ => {}
        }
        self.go_on(now, l2cap);
    }

    fn on_message(
        &mut self,
        now: Time,
        l2cap: &mut L2cap,
        out: &mut VecDeque<AppEvent>,
        service: &mut Option<Service>,
        command: bool,
        message: Message,
    ) {
        match message {
            Message::Parameters(p) => {
                if command
                    && self.find(p.dlci).is_none()
                    && let Some(i) = self.accept(now, service, p.dlci)
                {
                    let max_frame = p.max_frame.clamp(1, self.max_frame);
                    self.credits = p.flow == FLOW_ASKED;
                    let d = &mut self.dlcs[i];
                    d.max_frame = max_frame;
                    let (flow, credits) = if self.credits { (FLOW_AGREED, MAX_INITIAL_CREDITS) } else { (0, 0) };
                    (d.tx_credits, d.rx_credits) = (p.credits.into(), credits.into());
                    let agreed = Parameters { flow, max_frame, credits, ..p };
                    return self.message(l2cap, false, &Message::Parameters(agreed));
                }
                let Some(i) = self.find(p.dlci) else {
                    if command {
                        self.send(l2cap, Kind::Dm, p.dlci);
                    }
                    return;
                };
                let d = &mut self.dlcs[i];
                if command {
                    // They stay as they were agreed
                    let flow = if self.credits { FLOW_AGREED } else { 0 };
                    let agreed = Parameters { flow, max_frame: d.max_frame.max(1), credits: 0, ..p };
                    self.message(l2cap, false, &Message::Parameters(agreed));
                } else if d.state == DlcState::Negotiating {
                    d.max_frame = p.max_frame.clamp(1, self.max_frame);
                    self.credits = p.flow == FLOW_AGREED;
                    d.tx_credits = p.credits.into();
                    d.rx_credits = MAX_INITIAL_CREDITS.into();
                    d.state = DlcState::Opening;
                    d.deadline = Some(now + STEP_TIMEOUT);
                    self.send(l2cap, Kind::Sabm, p.dlci);
                }
            }
            Message::ModemStatus { dlci, signals } => {
                if command {
                    self.message(l2cap, false, &Message::ModemStatus { dlci, signals });
                }
                let Some(i) = self.find(dlci) else { return };
                let d = &mut self.dlcs[i];
                if command {
                    d.held = signals & SIGNAL_FLOW_OFF != 0;
                }
                if let DlcState::Signals { told, taken } = &mut d.state {
                    *told |= command;
                    *taken |= !command;
                    if *told && *taken {
                        self.opened(l2cap, out, i);
                    }
                }
                self.pump_all(now, l2cap);
            }
            Message::FlowOn | Message::FlowOff if command => {
                self.held = message == Message::FlowOff;
                self.message(l2cap, false, &message);
                self.pump_all(now, l2cap);
            }
            // The device's port settings and line status change nothing here
            Message::PortSettings(_) | Message::LineStatus { .. } | Message::Test(_) if command => {
                self.message(l2cap, false, &message);
            }
            _ => {}
        }
    }

    fn on_timeout(&mut self, now: Time, l2cap: &mut L2cap, out: &mut VecDeque<AppEvent>) {
        while let Some(i) = self.dlcs.iter().position(|d| d.deadline.is_some_and(|t| t <= now)) {
            match self.dlcs[i].state {
                DlcState::Signals { .. } => self.opened(l2cap, out, i),
                // It did not take the rest of the data
                DlcState::Open => self.disconnect(now, l2cap, i),
                DlcState::Closing => {
                    self.dlcs.remove(i);
                }
                state => {
                    if state == DlcState::Opening {
                        self.send(l2cap, Kind::Disc, self.dlci(&self.dlcs[i]));
                    }
                    self.end(i, out, End::NoAnswer);
                }
            }
            self.go_on(now, l2cap);
        }
        if self.deadline.is_none_or(|t| t > now) {
            return;
        }
        self.deadline = None;
        if self.state == State::Starting {
            while !self.dlcs.is_empty() {
                self.end(0, out, End::NoAnswer);
            }
        } else if self.state == State::Up {
            self.send(l2cap, Kind::Disc, 0);
        }
        self.state = State::Closing;
        l2cap.close(now, self.cid);
    }
}

#[cfg(test)]
mod tests;
