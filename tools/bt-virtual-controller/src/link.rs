//! The virtual link: the controllers, and what they send each other.

use std::collections::VecDeque;
use std::fmt;

use crate::codes::h4;
use crate::message::{Envelope, Outgoing};
use crate::{BdAddr, Config, Controller, Fault, FaultId, Message, Note, Paging, Rule, Time};

/// Which controller of the link
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ControllerId(pub usize);

/// Any number of controllers that reach each other.
///
/// One message is carried at a time, in the order they were sent, until
/// nobody sends any more. So the same calls with the same times give the
/// same packets.
#[derive(Default)]
pub struct Link {
    controllers: Vec<Controller>,
    now: Time,
    in_transit: VecDeque<Envelope>,
    hangs: Vec<Hang>,
    faults: u32,
    notes: VecDeque<Note>,
}

/// A controller that takes in nothing
struct Hang {
    fault: FaultId,
    who: usize,
    until: Time,
    ends_links: bool,
    since: Time,
    /// What it has not taken in or sent yet
    held: Vec<Envelope>,
}

/// What the host sent is no HCI
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    PacketType(u8),
    /// The packet is not as long as its header says
    Length,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::PacketType(t) => write!(f, "packet type 0x{t:02X} is not taken from a host"),
            HostError::Length => f.write_str("a packet is not as long as its header says"),
        }
    }
}

impl std::error::Error for HostError {}

/// The length of the packet after its H4 type byte, once `bytes` holds the
/// header; None: more bytes are needed
fn packet_length(packet_type: u8, bytes: &[u8]) -> Result<Option<usize>, HostError> {
    let u16_at = |i: usize| Some(usize::from(u16::from_le_bytes([*bytes.get(i)?, *bytes.get(i + 1)?])));
    Ok(match packet_type {
        h4::COMMAND | h4::SCO => bytes.get(2).map(|&n| 3 + usize::from(n)),
        h4::ACL => u16_at(2).map(|n| 4 + n),
        h4::ISO => u16_at(2).map(|n| 4 + (n & 0x3FFF)),
        other => return Err(HostError::PacketType(other)),
    })
}

/// Where the first packet of what a host sent ends, its H4 type included;
/// None: it is not complete yet
pub fn packet_end(bytes: &[u8]) -> Result<Option<usize>, HostError> {
    let Some((&packet_type, packet)) = bytes.split_first() else { return Ok(None) };
    Ok(packet_length(packet_type, packet)?.map(|n| 1 + n).filter(|&n| n <= bytes.len()))
}

impl Link {
    pub fn new() -> Link {
        Link::default()
    }

    /// Adds a controller; no host uses it yet. Fails if its address is
    /// taken.
    pub fn add(&mut self, config: Config) -> Result<ControllerId, String> {
        if self.find(config.address).is_some() {
            return Err(format!("there is a controller {} already", config.address));
        }
        let id = ControllerId(self.controllers.len());
        self.controllers.push(Controller::new(id, config));
        Ok(id)
    }

    pub fn controllers(&self) -> &[Controller] {
        &self.controllers
    }

    fn find(&self, address: BdAddr) -> Option<usize> {
        self.controllers.iter().position(|c| c.address() == address)
    }

    // --- Hosts

    /// A host uses the controller from now on: it is like new
    pub fn connect_host(&mut self, id: ControllerId) {
        self.controllers[id.0].host_arrived();
        self.carry();
    }

    /// The host is gone, as if the adapter was pulled out
    pub fn disconnect_host(&mut self, id: ControllerId) {
        self.controllers[id.0].host_left();
        self.carry();
    }

    /// One packet from the host: the H4 packet type, then the packet
    pub fn from_host(&mut self, id: ControllerId, packet: &[u8]) -> Result<(), HostError> {
        let (&packet_type, packet) = packet.split_first().ok_or(HostError::Length)?;
        if packet_length(packet_type, packet)? != Some(packet.len()) {
            return Err(HostError::Length);
        }
        let controller = &mut self.controllers[id.0];
        match packet_type {
            h4::COMMAND => controller.on_command(packet),
            h4::ACL => controller.on_acl_from_host(packet),
            h4::ISO => controller.on_iso_from_host(packet),
            h4::SCO if controller.has_sco() => controller.on_sco_from_host(packet),
            _ => return Err(HostError::PacketType(packet_type)),
        }
        self.carry();
        Ok(())
    }

    /// The packets for the host since the last call, each with its H4 type
    pub fn to_host(&mut self, id: ControllerId) -> impl Iterator<Item = Vec<u8>> {
        self.controllers[id.0].take_to_host()
    }

    /// What happened since the last call
    pub fn notes(&mut self) -> impl Iterator<Item = Note> {
        self.notes.drain(..)
    }

    /// Ends the BR/EDR link of two controllers the way a lost radio link can
    /// end: the peer's host hears that the other side ended it, and the host
    /// of `id` hears nothing. False: there is no such link
    pub fn end_unnoticed_by(&mut self, id: ControllerId, peer: BdAddr) -> bool {
        let Some(other) = self.find(peer).filter(|_| self.controllers[id.0].miss_the_end(peer)) else { return false };
        let own = self.controllers[id.0].address();
        self.controllers[other].drop_link(own, crate::codes::error::REMOTE_USER_TERMINATED);
        self.carry();
        true
    }

    // --- Faults

    pub fn install(&mut self, id: ControllerId, rule: Rule) -> FaultId {
        self.faults += 1;
        let fault = FaultId(self.faults);
        if let Fault::Hang { lasts, ends_links } = rule.fault {
            let until = self.now + lasts;
            self.hangs.push(Hang { fault, who: id.0, until, ends_links, since: self.now, held: Vec::new() });
        } else {
            self.controllers[id.0].install(fault, rule);
        }
        fault
    }

    /// Whether the rule was still there
    pub fn remove(&mut self, id: FaultId) -> bool {
        if let Some(i) = self.hangs.iter().position(|h| h.fault == id) {
            self.end_hang(i);
            return true;
        }
        self.controllers.iter_mut().any(|c| c.remove_fault(id))
    }

    /// The rules in force
    pub fn faults(&self) -> Vec<(ControllerId, FaultId, Rule)> {
        let hangs = self.hangs.iter().map(|h| {
            let fault = Fault::Hang { lasts: h.until - h.since, ends_links: h.ends_links };
            (ControllerId(h.who), h.fault, Rule::once(fault))
        });
        let rules = self.controllers.iter().enumerate();
        let rules = rules.flat_map(|(i, c)| c.faults().map(move |(id, rule)| (ControllerId(i), id, rule)));
        let mut all: Vec<_> = hangs.chain(rules).collect();
        all.sort_by_key(|f| f.1);
        all
    }

    // --- Time

    pub fn now(&self) -> Time {
        self.now
    }

    /// When [`Link::advance`] is needed next, if no packet comes before
    pub fn next_timeout(&self) -> Option<Time> {
        self.next_due().map(|d| d.0)
    }

    /// The time goes on to `now`; what is due meanwhile happens at its time,
    /// in order
    pub fn advance(&mut self, now: Time) {
        self.set_lag(Time::ZERO);
        while let Some((at, due)) = self.next_due().filter(|d| d.0 <= now) {
            // A timer set for a moment that has passed runs now
            self.set_time(at.max(self.now));
            self.set_lag(now - self.now);
            match due {
                Due::LinkLost(a, b) => self.lose_link(a, b),
                Due::LeLinkLost(a, b) => self.lose_le_link(a, b),
                Due::HangEnds(i) => self.end_hang(i),
                Due::Timer(i) => self.controllers[i].on_timeout(),
            }
            self.carry();
        }
        self.set_time(now.max(self.now));
    }

    /// Whether isochronous data or voice is on its way. The caller should then look at
    /// the clock every few milliseconds, and tell when it could not
    pub fn carries_streams(&self) -> bool {
        self.controllers.iter().any(Controller::carries_streams)
    }

    /// The caller did not run between these times. What a host sent meanwhile
    /// was read late, which is not the host's fault
    pub fn stood_still(&mut self, from: Time, to: Time) {
        for controller in &mut self.controllers {
            controller.stood_still(from, to);
        }
    }

    /// How much later than due the caller lets the next things happen
    fn set_lag(&mut self, lag: Time) {
        for controller in &mut self.controllers {
            controller.set_lag(lag);
        }
    }

    fn set_time(&mut self, now: Time) {
        self.now = now;
        for controller in &mut self.controllers {
            controller.set_time(now);
        }
    }

    fn next_due(&self) -> Option<(Time, Due)> {
        // On a tie the first counts: links end before the hang does
        let timers = self.controllers.iter().enumerate();
        self.links_to_lose()
            .chain(self.hangs.iter().enumerate().map(|(i, h)| (h.until, Due::HangEnds(i))))
            .chain(timers.filter_map(|(i, c)| Some((c.next_timeout()?, Due::Timer(i)))))
            .min_by_key(|d| d.0)
    }

    /// Links of a controller that hangs, and when they time out
    fn links_to_lose(&self) -> impl Iterator<Item = (Time, Due)> {
        self.hangs.iter().flat_map(move |hang| {
            self.controllers.iter().enumerate().flat_map(move |(i, controller)| {
                let classic = controller.links().map(|l| (l.peer, controller.supervision_timeout(l.peer), false));
                let le = controller.le_links().map(|l| (l.peer, Some(l.parameters.supervision()), true));
                classic.chain(le).filter_map(move |(peer, supervision, is_le)| {
                    let peer = self.find(peer)?;
                    if i != hang.who && peer != hang.who {
                        return None;
                    }
                    let lost = supervision.map(|t| hang.since + t);
                    let ended = hang.ends_links.then_some(hang.until);
                    let due = if is_le { Due::LeLinkLost(i, peer) } else { Due::LinkLost(i, peer) };
                    Some((lost.into_iter().chain(ended).min()?, due))
                })
            })
        })
    }

    fn lose_link(&mut self, a: usize, b: usize) {
        let (first, second) = (self.controllers[a].address(), self.controllers[b].address());
        self.controllers[a].lose_link(second);
        self.controllers[b].lose_link(first);
    }

    fn lose_le_link(&mut self, a: usize, b: usize) {
        let (first, second) = (self.controllers[a].address(), self.controllers[b].address());
        self.controllers[a].lose_le_link(second);
        self.controllers[b].lose_le_link(first);
    }

    fn end_hang(&mut self, i: usize) {
        let hang = self.hangs.remove(i);
        self.in_transit.extend(hang.held);
        self.carry();
    }

    // --- Messages

    /// Carries messages until there are none
    fn carry(&mut self) {
        loop {
            for i in 0..self.controllers.len() {
                while let Some(outgoing) = self.controllers[i].next_outgoing() {
                    self.take(i, outgoing);
                }
                self.notes.extend(self.controllers[i].take_notes());
            }
            let Some(envelope) = self.in_transit.pop_front() else { return };
            self.deliver(envelope);
        }
    }

    fn take(&mut self, sender: usize, outgoing: Outgoing) {
        let own = self.controllers[sender].address();
        match outgoing {
            Outgoing::Send(envelope) if envelope.to.is_some() => self.in_transit.push_back(envelope),
            Outgoing::Send(Envelope { from, message, .. }) => {
                let others = self.controllers.iter().map(Controller::address).filter(|&a| a != own);
                self.in_transit.extend(others.map(|to| Envelope { from, to: Some(to), message: message.clone() }));
            }
            Outgoing::Discard { to, sequences } => self.drop_held(|e| {
                let gone = matches!(&e.message, Message::Acl(f) if sequences.contains(&f.sequence));
                e.from == own && e.to == Some(to) && gone
            }),
            Outgoing::Forget { peer } => self.drop_held(|e| e.is_between(own, peer) && !e.message.is_of_le_link()),
            Outgoing::ForgetLe { peer } => self.drop_held(|e| e.is_between(own, peer) && e.message.is_of_le_link()),
        }
    }

    fn drop_held(&mut self, which: impl Fn(&Envelope) -> bool) {
        for hang in &mut self.hangs {
            hang.held.retain(|e| !which(e));
        }
    }

    fn deliver(&mut self, envelope: Envelope) {
        // Nobody there: a page into the void
        let Some(to) = envelope.to.and_then(|to| self.find(to)) else { return };
        let from = self.find(envelope.from);
        if let Some(hang) = self.hangs.iter_mut().find(|h| h.who == to || Some(h.who) == from) {
            // Baseband packets of a link are sent again until they arrive;
            // a page or an advertisement is not heard
            let unheard = matches!(
                envelope.message,
                Message::Inquiry { .. }
                    | Message::InquiryAnswer(_)
                    | Message::Paging(Paging::Request { .. } | Paging::NameRequest)
                    | Message::Advertisement(_)
                    | Message::PeriodicAdvertisement(_)
                    | Message::Advertising(_)
                    | Message::Iso(_)
                    | Message::Sco(_)
            );
            if !unheard {
                hang.held.push(envelope);
            }
            return;
        }
        self.controllers[to].on_message(envelope.from, envelope.message);
    }
}

enum Due {
    LinkLost(usize, usize),
    LeLinkLost(usize, usize),
    HangEnds(usize),
    Timer(usize),
}
