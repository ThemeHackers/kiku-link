//! AVRCP (AVRCP 1.6) on the control channel. This side is the controller of
//! the headphones' volume, and the player their buttons control.
//!
//! One volume command is out at a time; of those asked for meanwhile only
//! the newest is sent. Headphones that do not know absolute volume refuse
//! the first one, and their volume stays unknown.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::avctp::{Assembler, Message, PID_AVRCP};
use bt_proto::avrcp::{
    Body, Frame, PlaybackStatus, capability, company_capability, ctype, error, event, no_element_attributes, pdu,
};
use bt_proto::l2cap::{connection_result, psm};
use bt_proto::sdp::{Element, Record, attribute, uuid};

use crate::Time;
use crate::a2dp::Core;
use crate::acl::Class;
use crate::l2cap::{ChannelConfig, ChannelEvent, Client, CloseReason};
use crate::sink::SinkEvent;

/// A volume command without an answer: the next one goes out
const VOLUME_TIMEOUT: Duration = Duration::from_millis(1000);
/// The first answer to a registration, which comes at once
const REGISTER_TIMEOUT: Duration = Duration::from_secs(2);
/// The volume's range (AVRCP 1.6, 6.13.1)
const MAX_VOLUME: u8 = 0x7F;

/// AV/C frames are at most 512 bytes long
pub const CHANNEL: ChannelConfig = ChannelConfig { mtu: 1024, flush_timeout: None, secure: true };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvrcpEvent {
    Connected {
        cid: u16,
    },
    Disconnected {
        cid: u16,
    },
    /// The control channel did not open
    Failed(CloseReason),
    /// A volume was sent, `restored`: the one of
    /// [`Avrcp::set_restore_volume`]
    VolumeSent {
        volume: u8,
        restored: bool,
    },
    /// The device took the volume, and which it made of it
    VolumeConfirmed(u8),
    /// It has no absolute volume, or refused this one: the one it told last
    VolumeRefused(Option<u8>),
    /// Its volume, changed by its user or told for the first time
    Volume(u8),
    /// A button (see [`bt_proto::avrcp::operation`])
    Button {
        operation: u8,
        pressed: bool,
    },
}

/// The registration for the device's volume
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Registration {
    None,
    /// Until when its first answer is waited for
    Asked(u8, Time),
    /// The device tells the next change with this label
    Waiting(u8),
}

#[derive(Debug)]
struct Peer {
    addr: BdAddr,
    /// It streams to this PC and sets this side's volume; nothing is asked
    /// of it ([`crate::sink`])
    source: bool,
    handle: u16,
    cid: u16,
    /// The device's channel while ours opens too: the first one open stays
    second: Option<u16>,
    open: bool,
    assembler: Assembler,
    label: u8,
    /// The volume command that is out
    sent: Option<(u8, Time)>,
    wanted: Option<u8>,
    registration: Registration,
    /// The last volume told or confirmed
    volume: Option<u8>,
    /// The device wants the next change of the playback status, with this
    /// label
    watches_playback: Option<u8>,
}

/// What the devices are told
#[derive(Debug, Clone, Copy)]
struct Told {
    playback: PlaybackStatus,
    /// This side's volume, for the source of a stream to it
    volume: Option<u8>,
}

#[derive(Debug, Default)]
pub struct Avrcp {
    peers: Vec<Peer>,
    restore: Option<u8>,
    /// Headphones beside the stream's, and whether their volume and buttons
    /// are wanted
    beside: Vec<(BdAddr, bool)>,
    playback: PlaybackStatus,
    out: VecDeque<(BdAddr, AvrcpEvent)>,
    /// What the source does
    of_source: VecDeque<SinkEvent>,
}

impl Avrcp {
    pub fn next_event(&mut self) -> Option<(BdAddr, AvrcpEvent)> {
        self.out.pop_front()
    }

    pub fn next_source_event(&mut self) -> Option<SinkEvent> {
        self.of_source.pop_front()
    }

    /// Nothing waits for its owner
    pub fn is_idle(&self) -> bool {
        self.out.is_empty() && self.of_source.is_empty()
    }

    /// The volume set as soon as a device connects; None: it keeps its own.
    /// Follows the device's when it goes.
    pub fn set_restore_volume(&mut self, volume: Option<u8>) {
        self.restore = volume.map(|v| v.min(MAX_VOLUME));
    }

    /// Headphones beside the stream's keep their own volume, and have no
    /// control channel without `control`. None: the stream's again.
    pub fn set_beside(&mut self, addr: BdAddr, control: Option<bool>) {
        self.beside.retain(|b| b.0 != addr);
        self.beside.extend(control.map(|c| (addr, c)));
    }

    pub fn is_beside(&self, addr: BdAddr) -> bool {
        self.beside(addr).is_some()
    }

    /// There are headphones beside the stream's
    pub fn has_beside(&self) -> bool {
        !self.beside.is_empty()
    }

    fn beside(&self, addr: BdAddr) -> Option<bool> {
        self.beside.iter().find(|b| b.0 == addr).map(|b| b.1)
    }

    /// Opens the control channel, unless there is one
    pub fn connect(&mut self, now: Time, core: &mut Core, handle: u16) {
        let Some(addr) = core.links.addr(handle) else { return };
        if self.beside(addr) == Some(false) || self.peers.iter().any(|p| p.handle == handle) {
            return;
        }
        if let Some(cid) = core.l2cap.open(now, handle, psm::AVCTP, Client::Avrcp, CHANNEL) {
            self.peers.push(Peer::new(addr, handle, cid));
        }
    }

    pub fn set_volume(&mut self, now: Time, core: &mut Core, addr: BdAddr, volume: u8) {
        if let Some(p) = self.peers.iter_mut().find(|p| p.addr == addr && p.open) {
            p.wanted = Some(volume.min(MAX_VOLUME));
            p.send_volume(now, core, &mut self.out, false);
        }
    }

    /// What the player does, for the devices that show it or whose buttons
    /// go by it
    pub fn set_playback_status(&mut self, core: &mut Core, status: PlaybackStatus) {
        if std::mem::replace(&mut self.playback, status) == status {
            return;
        }
        for p in &mut self.peers {
            if let Some(label) = p.watches_playback.take() {
                let params = [event::PLAYBACK_STATUS_CHANGED, status.to_wire()];
                p.respond(core, label, &Frame::vendor(ctype::CHANGED, pdu::REGISTER_NOTIFICATION, &params));
            }
        }
    }

    /// `source`: a device that opens a channel is one that streams to this
    /// PC
    pub fn on_channel(&mut self, now: Time, core: &mut Core, event: ChannelEvent, source: bool) {
        match event {
            ChannelEvent::Incoming { cid, handle, .. } => self.on_incoming(now, core, cid, handle, source),
            ChannelEvent::Open { cid, handle, .. } => self.on_open(now, core, cid, handle),
            ChannelEvent::Data { cid, data } => {
                let Some(i) = self.peers.iter().position(|p| p.cid == cid && p.open) else { return };
                // What cannot be read is dropped: the timeouts go on
                if let Ok(Some(m)) = self.peers[i].assembler.push(&data) {
                    self.on_message(now, core, i, m);
                }
            }
            ChannelEvent::Closed { cid, handle, reason } => self.on_closed(cid, handle, reason),
        }
    }

    fn on_incoming(&mut self, now: Time, core: &mut Core, cid: u16, handle: u16, source: bool) {
        let Some(addr) = core.links.addr(handle) else { return };
        if self.beside(addr) == Some(false) {
            return core.l2cap.refuse(cid, connection_result::NO_RESOURCES);
        }
        match self.peers.iter_mut().find(|p| p.handle == handle) {
            None => self.peers.push(Peer { source, ..Peer::new(addr, handle, cid) }),
            Some(p) if !p.open && p.second.is_none() => p.second = Some(cid),
            Some(_) => return core.l2cap.refuse(cid, connection_result::NO_RESOURCES),
        }
        core.l2cap.accept(now, cid);
    }

    fn on_open(&mut self, now: Time, core: &mut Core, cid: u16, handle: u16) {
        let known = |p: &&mut Peer| p.handle == handle && !p.open && (p.cid == cid || p.second == Some(cid));
        let Some(p) = self.peers.iter_mut().find(known) else { return core.l2cap.close(now, cid) };
        let other = if p.cid == cid { p.second.take() } else { Some(std::mem::replace(&mut p.cid, cid)) };
        p.second = None;
        p.open = true;
        if let Some(other) = other {
            core.l2cap.close(now, other);
        }
        if p.source {
            self.of_source.push_back(SinkEvent::ControlOpen { cid });
            return;
        }
        self.out.push_back((p.addr, AvrcpEvent::Connected { cid }));
        // Before the registration, whose first answer then has it already
        let beside = self.beside.iter().any(|b| b.0 == p.addr);
        p.wanted = self.restore.filter(|_| !beside);
        p.send_volume(now, core, &mut self.out, true);
        p.register(now, core);
    }

    fn on_closed(&mut self, cid: u16, handle: u16, reason: CloseReason) {
        let Some(i) = self.peers.iter().position(|p| p.handle == handle) else { return };
        let p = &mut self.peers[i];
        if p.second == Some(cid) {
            p.second = None;
        } else if p.cid == cid {
            if let Some(second) = p.second.take() {
                p.cid = second;
                return;
            }
            let p = self.peers.remove(i);
            if p.open && p.source {
                self.of_source.push_back(SinkEvent::ControlClosed);
            } else if p.open {
                if self.restore.is_some() && p.volume.is_some() && self.beside(p.addr).is_none() {
                    self.restore = p.volume;
                }
                self.out.push_back((p.addr, AvrcpEvent::Disconnected { cid }));
            } else if !p.source
                && !matches!(reason, CloseReason::Local | CloseReason::Unconfirmed | CloseReason::LinkDown)
            {
                self.out.push_back((p.addr, AvrcpEvent::Failed(reason)));
            }
            if self.peers.is_empty() {
                // The next device starts with a player that has not played
                self.playback = PlaybackStatus::Stopped;
            }
        }
    }

    fn on_message(&mut self, now: Time, core: &mut Core, i: usize, m: Message) {
        let p = &mut self.peers[i];
        if m.response {
            if let Ok(frame) = Frame::parse(&m.payload) {
                p.on_response(now, core, m.label, frame, &mut self.out);
            }
            return;
        }
        if m.profile != PID_AVRCP {
            let answer = Message { response: true, invalid_profile: true, payload: Vec::new(), ..m };
            core.l2cap.send(p.cid, &answer.encode(), Class::Control);
            return;
        }
        let Ok(frame) = Frame::parse(&m.payload) else { return };
        let told = Told { playback: self.playback, volume: p.source.then(|| p.volume.unwrap_or(MAX_VOLUME)) };
        let answer = match frame.body {
            Body::PassThrough { operation, pressed, .. } => {
                if !p.source {
                    self.out.push_back((p.addr, AvrcpEvent::Button { operation, pressed }));
                }
                Frame { ctype: ctype::ACCEPTED, ..frame }
            }
            Body::UnitInfo | Body::SubunitInfo => Frame { ctype: ctype::STABLE, ..frame },
            Body::Vendor { pdu: pdu::SET_ABSOLUTE_VOLUME, params } if p.source && !params.is_empty() => {
                let volume = params[0] & MAX_VOLUME;
                p.volume = Some(volume);
                self.of_source.push_back(SinkEvent::Volume(volume));
                Frame::vendor(ctype::ACCEPTED, pdu::SET_ABSOLUTE_VOLUME, &[volume])
            }
            Body::Vendor { pdu, params } => match command(pdu, &params, told) {
                Ok((ctype, answer)) => {
                    // The volume changes only as the source sets it
                    if ctype == ctype::INTERIM && answer[0] == event::PLAYBACK_STATUS_CHANGED {
                        p.watches_playback = Some(m.label);
                    }
                    Frame::vendor(ctype, pdu, &answer)
                }
                Err(code) => Frame::vendor(ctype::REJECTED, pdu, &[code]),
            },
            Body::Other(_) => Frame { ctype: ctype::NOT_IMPLEMENTED, ..frame },
        };
        p.respond(core, m.label, &answer);
    }

    pub fn next_timeout(&self) -> Option<Time> {
        let peers = self.peers.iter().flat_map(|p| {
            let asked = match p.registration {
                Registration::Asked(_, t) => Some(t),
                _ => None,
            };
            [p.sent.map(|s| s.1), asked]
        });
        peers.flatten().min()
    }

    pub fn on_timeout(&mut self, now: Time, core: &mut Core) {
        for p in &mut self.peers {
            if p.sent.take_if(|s| s.1 <= now).is_some() {
                p.send_volume(now, core, &mut self.out, false);
            }
            if matches!(p.registration, Registration::Asked(_, t) if t <= now) {
                p.registration = Registration::None;
            }
        }
    }
}

/// The answer to a command of a device: its first field and parameters, or
/// why it is rejected
fn command(pdu: u8, params: &[u8], told: Told) -> Result<(u8, Vec<u8>), u8> {
    Ok(match (pdu, params) {
        (pdu::GET_CAPABILITIES, [capability::COMPANY_ID, ..]) => (ctype::STABLE, company_capability()),
        (pdu::GET_CAPABILITIES, [capability::EVENTS_SUPPORTED, ..]) => {
            let mut events = vec![event::PLAYBACK_STATUS_CHANGED];
            events.extend(told.volume.map(|_| event::VOLUME_CHANGED));
            (ctype::STABLE, [&[capability::EVENTS_SUPPORTED, events.len() as u8][..], &events].concat())
        }
        (pdu::GET_PLAY_STATUS, _) => {
            // Neither the track's length nor the place in it is known
            let mut p = vec![0xFF; 8];
            p.push(told.playback.to_wire());
            (ctype::STABLE, p)
        }
        (pdu::GET_ELEMENT_ATTRIBUTES, _) => {
            (ctype::STABLE, no_element_attributes(params).map_err(|_| error::INVALID_PARAMETER)?)
        }
        (pdu::REGISTER_NOTIFICATION, [event::PLAYBACK_STATUS_CHANGED, ..]) => {
            (ctype::INTERIM, vec![event::PLAYBACK_STATUS_CHANGED, told.playback.to_wire()])
        }
        (pdu::REGISTER_NOTIFICATION, [event::VOLUME_CHANGED, ..]) if told.volume.is_some() => {
            (ctype::INTERIM, vec![event::VOLUME_CHANGED, told.volume.unwrap_or(MAX_VOLUME)])
        }
        (pdu::INFORM_DISPLAYABLE_CHARACTER_SET | pdu::INFORM_BATTERY_STATUS, _) => (ctype::ACCEPTED, Vec::new()),
        (pdu::GET_CAPABILITIES | pdu::REGISTER_NOTIFICATION, _) => return Err(error::INVALID_PARAMETER),
        _ => return Err(error::INVALID_COMMAND),
    })
}

impl Peer {
    fn new(addr: BdAddr, handle: u16, cid: u16) -> Peer {
        Peer {
            addr,
            source: false,
            handle,
            cid,
            second: None,
            open: false,
            assembler: Assembler::default(),
            label: 0,
            sent: None,
            wanted: None,
            registration: Registration::None,
            volume: None,
            watches_playback: None,
        }
    }

    fn respond(&self, core: &mut Core, label: u8, frame: &Frame) {
        let m = Message { label, response: true, invalid_profile: false, profile: PID_AVRCP, payload: frame.encode() };
        core.l2cap.send(self.cid, &m.encode(), Class::Control);
    }

    /// Sends a command, and gives its label
    fn command(&mut self, core: &mut Core, frame: &Frame) -> u8 {
        // Not that of a registration, which may wait for hours
        let in_use = match self.registration {
            Registration::Asked(l, _) | Registration::Waiting(l) => Some(l),
            Registration::None => None,
        };
        self.label = (self.label + 1) & 0x0F;
        if in_use == Some(self.label) {
            self.label = (self.label + 1) & 0x0F;
        }
        let m = Message {
            label: self.label,
            response: false,
            invalid_profile: false,
            profile: PID_AVRCP,
            payload: frame.encode(),
        };
        core.l2cap.send(self.cid, &m.encode(), Class::Control);
        self.label
    }

    fn send_volume(&mut self, now: Time, core: &mut Core, out: &mut VecDeque<(BdAddr, AvrcpEvent)>, restored: bool) {
        if self.sent.is_some() {
            return;
        }
        let Some(volume) = self.wanted.take() else { return };
        let label = self.command(core, &Frame::vendor(ctype::CONTROL, pdu::SET_ABSOLUTE_VOLUME, &[volume]));
        self.sent = Some((label, now + VOLUME_TIMEOUT));
        out.push_back((self.addr, AvrcpEvent::VolumeSent { volume, restored }));
    }

    fn register(&mut self, now: Time, core: &mut Core) {
        let params = [event::VOLUME_CHANGED, 0, 0, 0, 0];
        self.registration = Registration::None;
        let label = self.command(core, &Frame::vendor(ctype::NOTIFY, pdu::REGISTER_NOTIFICATION, &params));
        self.registration = Registration::Asked(label, now + REGISTER_TIMEOUT);
    }

    fn on_response(
        &mut self,
        now: Time,
        core: &mut Core,
        label: u8,
        frame: Frame,
        out: &mut VecDeque<(BdAddr, AvrcpEvent)>,
    ) {
        // One it has no such PDU for may come without the PDU's own answer
        let registered = match self.registration {
            Registration::Asked(l, _) | Registration::Waiting(l) => l == label,
            Registration::None => false,
        };
        if registered {
            let volume = match &frame.body {
                Body::Vendor { pdu: pdu::REGISTER_NOTIFICATION, params } => match params[..] {
                    [event::VOLUME_CHANGED, v, ..] => Some(v & MAX_VOLUME),
                    _ => None,
                },
                _ => None,
            };
            match (frame.ctype, volume) {
                (ctype::INTERIM, Some(v)) => {
                    self.registration = Registration::Waiting(label);
                    // Not the one from before a command that is on its way
                    if self.volume != Some(v) && self.sent.is_none() {
                        self.volume = Some(v);
                        out.push_back((self.addr, AvrcpEvent::Volume(v)));
                    }
                }
                (ctype::CHANGED, Some(v)) => {
                    self.volume = Some(v);
                    out.push_back((self.addr, AvrcpEvent::Volume(v)));
                    // Each registration is for one change
                    self.register(now, core);
                }
                // It does not tell its volume
                _ => self.registration = Registration::None,
            }
        } else if self.sent.take_if(|s| s.0 == label).is_some() {
            let event = match (frame.ctype, &frame.body) {
                (ctype::ACCEPTED, Body::Vendor { pdu: pdu::SET_ABSOLUTE_VOLUME, params }) if !params.is_empty() => {
                    let v = params[0] & MAX_VOLUME;
                    self.volume = Some(v);
                    AvrcpEvent::VolumeConfirmed(v)
                }
                _ => AvrcpEvent::VolumeRefused(self.volume),
            };
            out.push_back((self.addr, event));
            self.send_volume(now, core, out, false);
        }
    }
}

/// AVRCP and AVCTP versions told: 1.4 brought absolute volume, 1.5 needs no
/// browsing channel of a player
const AVRCP_VERSION: u16 = 0x0105;
const AVCTP_VERSION: u16 = 0x0104;

/// This side's records (AVRCP 1.6, 8): the player buttons control, and the
/// controller of a volume. `speaker`: devices set this side's volume too.
pub fn records(first_handle: u32, speaker: bool) -> [Record; 2] {
    let record = |handle: u32, classes: Vec<Element>, features: u16| {
        let versioned = |u, v| Element::Sequence(vec![Element::Uuid(u), Element::U16(v)]);
        Record(vec![
            (attribute::SERVICE_RECORD_HANDLE, Element::U32(handle)),
            (attribute::SERVICE_CLASS_ID_LIST, Element::Sequence(classes)),
            (
                attribute::PROTOCOL_DESCRIPTOR_LIST,
                Element::Sequence(vec![versioned(uuid::L2CAP, psm::AVCTP), versioned(uuid::AVCTP, AVCTP_VERSION)]),
            ),
            (attribute::BROWSE_GROUP_LIST, Element::Sequence(vec![Element::Uuid(uuid::PUBLIC_BROWSE_ROOT)])),
            (
                attribute::PROFILE_DESCRIPTOR_LIST,
                Element::Sequence(vec![versioned(uuid::AV_REMOTE_CONTROL, AVRCP_VERSION)]),
            ),
            (attribute::SUPPORTED_FEATURES, Element::U16(features)),
        ])
    };
    let target = vec![Element::Uuid(uuid::AV_REMOTE_CONTROL_TARGET)];
    let controller = vec![Element::Uuid(uuid::AV_REMOTE_CONTROL), Element::Uuid(uuid::AV_REMOTE_CONTROL_CONTROLLER)];
    // Category 1: player; category 2: monitor or amplifier
    let features = if speaker { 0x0003 } else { 0x0001 };
    [record(first_handle, target, features), record(first_handle + 1, controller, 0x0002)]
}
