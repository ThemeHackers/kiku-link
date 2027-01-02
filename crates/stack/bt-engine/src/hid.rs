//! Keyboards and mice over BR/EDR (Human Interface Device Profile 1.1),
//! this side as the host: the control and the interrupt channel, opened from
//! here or by a device that wakes up, and the device's report descriptor
//! from its service record.
//!
//! Only devices of a list the layer above keeps get channels
//! ([`Hid::set_devices`]), and only on an encrypted link: whoever is let in
//! here types on this PC. The refusal comes before anything is asked of the
//! link, so that a stranger is never paired with either.
//!
//! Devices stay in report mode, as they are after they connect. What a
//! report means is read above. The tests are in `engine/tests/hid.rs`.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::hci::status;
use bt_proto::l2cap::{DEFAULT_MTU, connection_result, psm};
use bt_proto::sdp::{Element, Record, attribute, uuid};

use crate::Time;
use crate::a2dp::Core;
use crate::acl::Class;
use crate::l2cap::{ChannelConfig, ChannelEvent, Client, CloseReason, L2cap};
use crate::sdp::{Answer, QueryError};

/// Our own channels wait for the encryption. Those of devices are looked at
/// first, see [`Hid::on_channel`].
const OURS: ChannelConfig = ChannelConfig { mtu: DEFAULT_MTU, flush_timeout: None, secure: true };
const THEIRS: ChannelConfig = ChannelConfig { secure: false, ..OURS };

/// A device that opens a channel is about to encrypt the link itself; only
/// after this is that done from here
const SECURITY_GRACE: Duration = Duration::from_millis(500);
/// From the first channel to the second, security included
const OPEN_TIMEOUT: Duration = Duration::from_secs(45);
/// A device answers a request on the control channel within this
const ANSWER_TIMEOUT: Duration = Duration::from_secs(3);
/// Requests that wait for the one before, per device
const REQUESTS_MAX: usize = 16;

/// Message headers (7.3 and 7.4): the kind of message and its parameter
const DATA_INPUT: u8 = 0xA1;
const DATA_OUTPUT: u8 = 0xA2;
const DATA_FEATURE: u8 = 0xA3;
const GET_FEATURE: u8 = 0x43;
const SET_FEATURE: u8 = 0x53;
/// A HANDSHAKE has its result in the low half, 0 for success
const HANDSHAKE_MAX: u8 = 0x0F;
const VIRTUAL_CABLE_UNPLUG: u8 = 0x15;
/// The kind of class descriptor that holds the report descriptor
const REPORT_DESCRIPTOR: u32 = 0x22;

#[derive(Clone, PartialEq, Eq)]
pub enum HidEvent {
    /// The device opens its channels; without `accepted` it is not on the
    /// list and gets none
    Asked { accepted: bool },
    /// Its report descriptor, or why there is none (HCI status). May come
    /// before the channels are open.
    Descriptor(Result<Vec<u8>, u8>),
    /// Both channels are open
    Connected,
    /// An input report, its ID first if the device has IDs
    Report(Vec<u8>),
    /// The feature report [`Hid::get_feature`] asked for, without its ID;
    /// None: the device did not give it
    Feature { id: u8, data: Option<Vec<u8>> },
    /// The channels did not open, whoever wanted them (HCI status)
    ConnectFailed(u8),
    /// The channels are gone, or [`Hid::disconnect`] gave them up before
    Disconnected,
}

/// What was typed is nobody's business
impl std::fmt::Debug for HidEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HidEvent::Asked { accepted } => write!(f, "Asked(accepted {accepted})"),
            HidEvent::Descriptor(Ok(d)) => write!(f, "Descriptor({} bytes)", d.len()),
            HidEvent::Descriptor(Err(status)) => write!(f, "Descriptor(status 0x{status:02X})"),
            HidEvent::Connected => f.write_str("Connected"),
            HidEvent::Report(_) => f.write_str("Report"),
            HidEvent::Feature { data, .. } => write!(f, "Feature({:?} bytes)", data.as_ref().map(Vec::len)),
            HidEvent::ConnectFailed(status) => write!(f, "ConnectFailed(0x{status:02X})"),
            HidEvent::Disconnected => f.write_str("Disconnected"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Event {
        addr: BdAddr,
        event: HidEvent,
    },
    /// Nothing here needs the link any more
    Idle {
        handle: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Ours: the link, its encryption, the service record, the channels
    Page,
    Secure,
    Query,
    Opening,
    /// The device opens its channels
    Waiting,
    Open,
    Closing,
}

/// A request on the control channel, where one at a time is answered (7.4)
struct Ask {
    message: Vec<u8>,
    /// The feature report it asks for; None: it sets one
    get: Option<u8>,
}

/// What is written there is nobody's business either
impl std::fmt::Debug for Ask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ask({:?}, {} bytes)", self.get, self.message.len())
    }
}

#[derive(Debug)]
struct Peer {
    addr: BdAddr,
    handle: Option<u16>,
    phase: Phase,
    control: Option<u16>,
    interrupt: Option<u16>,
    /// Those of the two that are open
    open: Vec<u16>,
    /// Channels of the device's that wait for the encryption
    held: Vec<u16>,
    /// The encryption is started from here then
    secure_at: Option<Time>,
    deadline: Option<Time>,
    /// The service record was asked for on this connection
    queried: bool,
    /// The first is sent once `answer_by` is set
    asks: VecDeque<Ask>,
    answer_by: Option<Time>,
}

impl Peer {
    fn new(addr: BdAddr, handle: Option<u16>, phase: Phase) -> Peer {
        Peer {
            addr,
            handle,
            phase,
            control: None,
            interrupt: None,
            open: Vec::new(),
            held: Vec::new(),
            secure_at: None,
            deadline: None,
            queried: false,
            asks: VecDeque::new(),
            answer_by: None,
        }
    }

    /// It was not connected yet, whoever began
    fn is_connecting(&self) -> bool {
        !matches!(self.phase, Phase::Open | Phase::Closing)
    }

    fn has(&self, cid: u16) -> bool {
        self.control == Some(cid) || self.interrupt == Some(cid)
    }
}

#[derive(Debug, Default)]
pub struct Hid {
    on: bool,
    allowed: Vec<BdAddr>,
    peers: Vec<Peer>,
    out: VecDeque<Output>,
}

/// The report descriptor in the records of a device
fn descriptor(records: &[Record]) -> Option<Vec<u8>> {
    let lists = records.iter().filter_map(|r| r.get(attribute::HID_DESCRIPTOR_LIST)?.as_list());
    lists.flatten().find_map(|d| match d.as_list()? {
        [kind, Element::Text(d), ..] if kind.as_uint() == Some(REPORT_DESCRIPTOR) && !d.is_empty() => Some(d.clone()),
        _ => None,
    })
}

impl Hid {
    /// With `on`, devices may open the two channels; without, nobody
    /// listens there
    pub fn new(on: bool, l2cap: &mut L2cap) -> Hid {
        if on {
            l2cap.serve(psm::HID_CONTROL, Client::Hid, THEIRS);
            l2cap.serve(psm::HID_INTERRUPT, Client::Hid, THEIRS);
        }
        Hid { on, ..Hid::default() }
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    /// Nothing waits for its owner
    pub fn is_idle(&self) -> bool {
        self.out.is_empty()
    }

    /// Whether the link to a device is in use here
    pub fn has(&self, addr: BdAddr) -> bool {
        self.peers.iter().any(|p| p.addr == addr)
    }

    fn event(&mut self, addr: BdAddr, event: HidEvent) {
        self.out.push_back(Output::Event { addr, event });
    }

    /// The devices that get channels from now on; those of the others are
    /// closed
    pub fn set_devices(&mut self, now: Time, core: &mut Core, devices: Vec<BdAddr>) {
        self.allowed = devices;
        let gone = self.peers.iter().map(|p| p.addr).filter(|a| !self.allowed.contains(a));
        for addr in gone.collect::<Vec<_>>() {
            self.disconnect(now, core, addr);
        }
    }

    /// Opens the channels to a device of the list: [`HidEvent::Connected`] or
    /// [`HidEvent::ConnectFailed`] follows, unless it has them already
    pub fn connect(&mut self, now: Time, core: &mut Core, addr: BdAddr) {
        if !self.on || !self.allowed.contains(&addr) {
            self.event(addr, HidEvent::ConnectFailed(status::COMMAND_DISALLOWED));
        } else if !self.has(addr) {
            self.peers.push(Peer::new(addr, None, Phase::Page));
            core.links.connect(now, addr);
        }
    }

    /// Closes the channels of a device, and gives up a connect:
    /// [`HidEvent::Disconnected`] follows if there was one or the other
    pub fn disconnect(&mut self, now: Time, core: &mut Core, addr: BdAddr) {
        let Some(i) = self.peers.iter().position(|p| p.addr == addr) else { return };
        if self.peers[i].phase == Phase::Page {
            self.peers.remove(i);
            self.event(addr, HidEvent::Disconnected);
            core.links.cancel_connect(now, addr);
        } else {
            self.close(now, core, i);
        }
    }

    /// Closes what there is, the interrupt channel first (5.2.2)
    fn close(&mut self, now: Time, core: &mut Core, i: usize) {
        let p = &mut self.peers[i];
        p.phase = Phase::Closing;
        (p.secure_at, p.deadline, p.answer_by) = (None, None, None);
        let (interrupt, control) = (p.interrupt, p.control);
        if let Some(handle) = p.handle {
            core.sdp.cancel(now, &mut core.l2cap, Client::Hid, handle);
        }
        for cid in interrupt.into_iter().chain(control) {
            core.l2cap.close(now, cid);
        }
        self.check_closed(i);
    }

    /// The end, once no channel is left
    fn check_closed(&mut self, i: usize) {
        let p = &self.peers[i];
        if p.phase == Phase::Closing && p.control.is_none() && p.interrupt.is_none() {
            let p = self.peers.remove(i);
            self.event(p.addr, HidEvent::Disconnected);
            self.out.extend(p.handle.map(|handle| Output::Idle { handle }));
        }
    }

    /// Connecting came to nothing, or an open channel ended
    fn fail(&mut self, now: Time, core: &mut Core, i: usize, status: u8) {
        let p = &mut self.peers[i];
        if p.is_connecting() {
            let addr = p.addr;
            let p = self.peers.remove(i);
            self.event(addr, HidEvent::ConnectFailed(status));
            if let Some(handle) = p.handle {
                core.sdp.cancel(now, &mut core.l2cap, Client::Hid, handle);
                self.out.push_back(Output::Idle { handle });
            }
            for cid in p.interrupt.into_iter().chain(p.control) {
                core.l2cap.close(now, cid);
            }
        } else {
            self.close(now, core, i);
        }
    }

    /// Sends an output report, its ID first if the device has IDs; false
    /// when it is not connected or takes no report this long
    pub fn send_output(&mut self, core: &mut Core, addr: BdAddr, report: &[u8]) -> bool {
        let peer = self.peers.iter().find(|p| p.addr == addr && p.phase == Phase::Open);
        let Some(cid) = peer.and_then(|p| p.interrupt) else { return false };
        core.l2cap.send(cid, &[&[DATA_OUTPUT], report].concat(), Class::Control)
    }

    /// Asks for a feature report (0: the device has no IDs):
    /// [`HidEvent::Feature`] follows
    pub fn get_feature(&mut self, now: Time, core: &mut Core, addr: BdAddr, id: u8) {
        let mut message = vec![GET_FEATURE];
        message.extend((id != 0).then_some(id));
        self.ask(now, core, addr, Ask { message, get: Some(id) });
    }

    /// Sets a feature report, its ID first if the device has IDs
    pub fn set_feature(&mut self, now: Time, core: &mut Core, addr: BdAddr, report: &[u8]) {
        self.ask(now, core, addr, Ask { message: [&[SET_FEATURE], report].concat(), get: None });
    }

    fn ask(&mut self, now: Time, core: &mut Core, addr: BdAddr, ask: Ask) {
        let peer = self.peers.iter().position(|p| p.addr == addr && p.phase == Phase::Open);
        match peer.filter(|i| self.peers[*i].asks.len() < REQUESTS_MAX) {
            Some(i) => {
                self.peers[i].asks.push_back(ask);
                self.ask_next(now, core, i);
            }
            None => self.answer(addr, &ask, None),
        }
    }

    /// Sends the next request unless one waits for its answer
    fn ask_next(&mut self, now: Time, core: &mut Core, i: usize) {
        while self.peers[i].answer_by.is_none() {
            let p = &mut self.peers[i];
            let (Some(cid), Some(ask)) = (p.control, p.asks.front()) else { return };
            if core.l2cap.send(cid, &ask.message, Class::Control) {
                p.answer_by = Some(now + ANSWER_TIMEOUT);
            } else {
                let addr = p.addr;
                let ask = p.asks.pop_front();
                ask.iter().for_each(|ask| self.answer(addr, ask, None));
            }
        }
    }

    fn answer(&mut self, addr: BdAddr, ask: &Ask, data: Option<Vec<u8>>) {
        if let Some(id) = ask.get {
            self.event(addr, HidEvent::Feature { id, data });
        }
    }

    /// The answer to the request sent last, or none in time
    fn answered(&mut self, now: Time, core: &mut Core, i: usize, feature: Option<&[u8]>) {
        let p = &mut self.peers[i];
        if p.answer_by.take().is_none() {
            return;
        }
        let Some(ask) = p.asks.pop_front() else { return };
        let addr = p.addr;
        let data = feature.and_then(|r| match ask.get {
            Some(0) | None => Some(r),
            Some(id) => r.strip_prefix(&[id]),
        });
        self.answer(addr, &ask, data.map(<[u8]>::to_vec));
        self.ask_next(now, core, i);
    }

    fn by_handle(&self, handle: u16) -> Option<usize> {
        self.peers.iter().position(|p| p.handle == Some(handle))
    }

    pub fn on_link_up(&mut self, now: Time, core: &mut Core, handle: u16, addr: BdAddr) {
        if let Some(p) = self.peers.iter_mut().find(|p| p.addr == addr && p.phase == Phase::Page) {
            p.handle = Some(handle);
            p.phase = Phase::Secure;
            core.links.secure(now, handle);
        }
    }

    pub fn on_page_failed(&mut self, now: Time, core: &mut Core, addr: BdAddr, status: u8) {
        if let Some(i) = self.peers.iter().position(|p| p.addr == addr && p.phase == Phase::Page) {
            self.fail(now, core, i, status);
        }
    }

    pub fn on_security(&mut self, now: Time, core: &mut Core, handle: u16, result: Result<(), u8>) {
        let Some(i) = self.by_handle(handle) else { return };
        let p = &mut self.peers[i];
        p.secure_at = None;
        for cid in std::mem::take(&mut p.held) {
            if result.is_ok() {
                core.l2cap.accept(now, cid);
            } else {
                core.l2cap.refuse(cid, connection_result::SECURITY_BLOCK);
                p.control.take_if(|c| *c == cid);
                p.interrupt.take_if(|c| *c == cid);
            }
        }
        match (result, p.phase) {
            (Ok(()), Phase::Secure) => {
                p.phase = Phase::Query;
                self.query(now, core, i);
            }
            (Err(status), Phase::Secure | Phase::Waiting) => self.fail(now, core, i, status),
            _ => {}
        }
    }

    fn query(&mut self, now: Time, core: &mut Core, i: usize) {
        let p = &mut self.peers[i];
        if let Some(handle) = p.handle.filter(|_| !std::mem::replace(&mut p.queried, true)) {
            let ranges = [(attribute::HID_DESCRIPTOR_LIST, attribute::HID_DESCRIPTOR_LIST)];
            core.sdp.query(now, &mut core.l2cap, Client::Hid, handle, uuid::HUMAN_INTERFACE_DEVICE, &ranges);
        }
    }

    pub fn on_sdp(&mut self, now: Time, core: &mut Core, answer: Answer) {
        let Some(i) = self.by_handle(answer.handle) else { return };
        let told = match answer.result {
            Ok(records) => descriptor(&records).ok_or(status::UNSUPPORTED_REMOTE_FEATURE),
            Err(QueryError::Refused) => Err(status::UNSPECIFIED_ERROR),
            Err(QueryError::NoAnswer) => Err(status::CONNECTION_TIMEOUT),
            // What took the channel tells the rest
            Err(QueryError::Lost) => Err(status::UNKNOWN_CONNECTION),
        };
        let addr = self.peers[i].addr;
        self.event(addr, HidEvent::Descriptor(told));
        let p = &mut self.peers[i];
        if p.phase == Phase::Query {
            p.phase = Phase::Opening;
            p.deadline = Some(now + OPEN_TIMEOUT);
            p.control = core.l2cap.open(now, answer.handle, psm::HID_CONTROL, Client::Hid, OURS);
        }
    }

    fn on_incoming(&mut self, now: Time, core: &mut Core, cid: u16, handle: u16, psm: u16) {
        let control = psm == psm::HID_CONTROL;
        let Some(addr) = core.links.addr(handle) else { return };
        if !self.allowed.contains(&addr) {
            core.l2cap.refuse(cid, connection_result::SECURITY_BLOCK);
            if control {
                self.event(addr, HidEvent::Asked { accepted: false });
            }
            return;
        }
        let known = self.peers.iter().position(|p| p.addr == addr);
        let i = match known {
            Some(i) => i,
            // The control channel comes first
            None if !control => return core.l2cap.refuse(cid, connection_result::NO_RESOURCES),
            None => {
                self.peers.push(Peer::new(addr, Some(handle), Phase::Waiting));
                self.peers.len() - 1
            }
        };
        let p = &mut self.peers[i];
        let has_control = p.control.is_some();
        let slot = if control { &mut p.control } else { &mut p.interrupt };
        let taken = match p.phase {
            // Its own go before ours, of which none is open yet
            Phase::Page | Phase::Secure | Phase::Query | Phase::Opening => control && p.open.is_empty(),
            Phase::Waiting => slot.is_none() && (control || has_control),
            Phase::Open | Phase::Closing => false,
        };
        if !taken {
            return core.l2cap.refuse(cid, connection_result::NO_RESOURCES);
        }
        let ours = slot.replace(cid);
        p.phase = Phase::Waiting;
        p.handle = Some(handle);
        p.deadline = Some(now + OPEN_TIMEOUT);
        if let Some(ours) = ours {
            core.l2cap.close(now, ours);
        }
        if core.links.is_encrypted(handle) {
            core.l2cap.accept(now, cid);
        } else {
            core.l2cap.hold(cid);
            let p = &mut self.peers[i];
            p.held.push(cid);
            p.secure_at.get_or_insert(now + SECURITY_GRACE);
        }
        if control {
            self.event(addr, HidEvent::Asked { accepted: true });
        }
    }

    pub fn on_channel(&mut self, now: Time, core: &mut Core, event: ChannelEvent) {
        let cid = match event {
            ChannelEvent::Incoming { cid, handle, psm } => return self.on_incoming(now, core, cid, handle, psm),
            ChannelEvent::Open { cid, .. } | ChannelEvent::Data { cid, .. } | ChannelEvent::Closed { cid, .. } => cid,
        };
        let Some(i) = self.peers.iter().position(|p| p.has(cid)) else { return };
        let p = &mut self.peers[i];
        match event {
            ChannelEvent::Incoming { .. } => {}
            ChannelEvent::Open { handle, .. } => {
                p.open.push(cid);
                if p.open.len() == 2 {
                    (p.phase, p.deadline) = (Phase::Open, None);
                    let addr = p.addr;
                    self.event(addr, HidEvent::Connected);
                    self.query(now, core, i);
                } else if p.phase == Phase::Opening {
                    p.interrupt = core.l2cap.open(now, handle, psm::HID_INTERRUPT, Client::Hid, OURS);
                }
            }
            ChannelEvent::Data { data, .. } => match data.split_first() {
                Some((&DATA_INPUT, report)) if p.interrupt == Some(cid) && p.phase == Phase::Open => {
                    let addr = p.addr;
                    self.event(addr, HidEvent::Report(report.to_vec()));
                }
                // The user unplugged it on its side: it may end the link or
                // leave that to the host (7.4.2)
                Some((&VIRTUAL_CABLE_UNPLUG, _)) if p.control == Some(cid) => self.close(now, core, i),
                Some((&DATA_FEATURE, report)) if p.control == Some(cid) => self.answered(now, core, i, Some(report)),
                Some((0..=HANDSHAKE_MAX, _)) if p.control == Some(cid) => self.answered(now, core, i, None),
                _ => {}
            },
            ChannelEvent::Closed { reason, .. } => {
                p.open.retain(|c| *c != cid);
                p.held.retain(|c| *c != cid);
                p.control.take_if(|c| *c == cid);
                p.interrupt.take_if(|c| *c == cid);
                if p.phase == Phase::Closing {
                    self.check_closed(i);
                } else {
                    self.fail(now, core, i, status_of(reason));
                }
            }
        }
    }

    pub fn on_link_down(&mut self, handle: u16, reason: u8) {
        let Some(i) = self.by_handle(handle) else { return };
        let p = self.peers.remove(i);
        let event = if p.is_connecting() { HidEvent::ConnectFailed(reason) } else { HidEvent::Disconnected };
        self.event(p.addr, event);
    }

    pub fn next_timeout(&self) -> Option<Time> {
        self.peers.iter().flat_map(|p| [p.secure_at, p.deadline, p.answer_by]).flatten().min()
    }

    pub fn on_timeout(&mut self, now: Time, core: &mut Core) {
        for p in &mut self.peers {
            if p.secure_at.take_if(|t| *t <= now).is_some()
                && let Some(handle) = p.handle
            {
                core.links.secure(now, handle);
            }
        }
        while let Some(i) = self.peers.iter().position(|p| p.answer_by.is_some_and(|t| t <= now)) {
            self.answered(now, core, i, None);
        }
        while let Some(i) = self.peers.iter().position(|p| p.deadline.is_some_and(|t| t <= now)) {
            self.peers[i].deadline = None;
            self.fail(now, core, i, status::CONNECTION_TIMEOUT);
        }
    }
}

/// The HCI status that says the most of why a channel did not open
fn status_of(reason: CloseReason) -> u8 {
    match reason {
        CloseReason::Security => status::AUTHENTICATION_FAILURE,
        CloseReason::Refused(_) | CloseReason::ConfigRefused => status::REJECTED_LIMITED_RESOURCES,
        CloseReason::NoAnswer | CloseReason::ConfigStalled | CloseReason::Unconfirmed => status::CONNECTION_TIMEOUT,
        CloseReason::Remote => status::REMOTE_USER_TERMINATED,
        CloseReason::Local => status::LOCAL_HOST_TERMINATED,
        CloseReason::LinkDown => status::UNKNOWN_CONNECTION,
    }
}
