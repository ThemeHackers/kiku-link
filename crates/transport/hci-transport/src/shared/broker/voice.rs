//! Voice links (SCO and eSCO) of both hosts.
//!
//! Whose: a voice link runs on a data link, so it belongs to that link's
//! owner ([`super::classic`]). The owner alone hears of it, sends and gets
//! its data, and can end it.
//!
//! One host at a time: while one host has a voice link, or one is being set
//! up for it, the other host gets none. Its own attempt is refused with
//! [`LIMITED_RESOURCES`], and a device that asks for one is turned away with
//! the same reason. The first one keeps it, whichever host that is: a call
//! that runs is worth more than one that has not started. This has three
//! reasons:
//!
//! - Both voice links would take reserved slots from this host's stream.
//! - The adapter has few voice buffers, often no more than one link needs.
//!   One host having all of them needs no split.
//! - On USB, the adapter's isochronous interface is set for one voice format
//!   and number of links at a time.
//!
//! How many links the one host has is between it and the adapter.
//!
//! Settings the adapter has once:
//!
//! - The voice setting is this host's. Windows' own is kept here and read
//!   back to it. It needs no more: each setup and each answer to a request
//!   carries the setting of its link.
//! - Flow control (whether the adapter counts voice packets) can only change
//!   while there is no connection. So the broker turns it on when this host
//!   starts, and it stays on. Each host is told the counts only if it turned
//!   them on itself.
//!
//! All this applies while the adapter's transport carries voice data. Windows
//! is offered voice only if the way to it does too ([`Broker::offer_voice`]).
//!
//! An adapter on USB ([`Way::Isochronous`]) needs no counting of its own: USB
//! tells when each voice packet is out ([`super::super::voice_pipe`]). The
//! flow control of such an adapter stays off, as without sharing, and the
//! hosts share the queue in front of it instead of its buffers.

use std::time::{Duration, Instant};

use super::classic::{Address, DISALLOWED, INVALID_PARAMETERS, LIMITED_RESOURCES, Owner, UNKNOWN_CONNECTION, address};
use super::{Broker, EVENT, Io, OP_DISCONNECT, Origin, cmd, complete, complete_with, status_event, u16_at};

const OP_ADD_SCO: u16 = 0x0407;
const OP_SETUP: u16 = 0x0428;
const OP_ACCEPT: u16 = 0x0429;
pub(super) const OP_REJECT: u16 = 0x042A;
const OP_ENHANCED_SETUP: u16 = 0x043D;
const OP_ENHANCED_ACCEPT: u16 = 0x043E;
const OP_READ_VOICE_SETTING: u16 = 0x0C25;
const OP_WRITE_VOICE_SETTING: u16 = 0x0C26;
const OP_READ_FLOW_CONTROL: u16 = 0x0C2E;
const OP_WRITE_FLOW_CONTROL: u16 = 0x0C2F;

/// Command, handle or address, and the parameters of the link
const SETUP_LENGTH: usize = 4 + 17;
const ACCEPT_LENGTH: usize = 4 + 21;
const REJECT_LENGTH: usize = 4 + 7;

/// A link is up or has failed within this: the adapter gives up far sooner
const SETUP_MAX: Duration = Duration::from_secs(20);
const LOCAL_HOST_TERMINATED: u8 = 0x16;
/// CVSD from 16-bit linear samples: what a controller has after a reset
const DEFAULT_SETTING: u16 = 0x0060;

fn is_setup(op: u16) -> bool {
    matches!(op, OP_ADD_SCO | OP_SETUP | OP_ENHANCED_SETUP)
}

fn is_accept(op: u16) -> bool {
    matches!(op, OP_ACCEPT | OP_ENHANCED_ACCEPT)
}

#[derive(Debug, Clone)]
struct Link {
    handle: u16,
    addr: Address,
    owner: Owner,
}

/// A link being made: until its Synchronous Connection Complete
#[derive(Debug, Clone)]
struct Pending {
    addr: Address,
    /// Nobody: Windows left meanwhile
    owner: Owner,
    since: Instant,
    /// The owner's command, until the adapter answered it
    asked: Option<u16>,
    /// The device asked for it (else the owner did)
    incoming: bool,
    /// The broker turned the device away: neither host heard of it
    turned_away: bool,
}

/// What a host set itself
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Settings {
    voice: u16,
    counts: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { voice: DEFAULT_SETTING, counts: false }
    }
}

/// How voice data gets to the adapter
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Way {
    /// Not at all
    #[default]
    None,
    /// As whole packets, which the adapter counts
    Packets,
    /// Over the isochronous interface, and the way counts them
    Isochronous,
}

/// Packets in front of an isochronous interface: 24 ms of a usual size
const ISOCHRONOUS_COUNT: u16 = 8;
/// 3 ms of 16-bit samples: what the isochronous interface sends at a time
const ISOCHRONOUS_LENGTH: u8 = 48;

#[derive(Debug, Default)]
pub(super) struct Voice {
    way: Way,
    /// ...and the way to Windows
    offered: bool,
    /// The adapter's buffers: length and count
    buffers: Option<(u8, u16)>,
    /// The adapter counts voice packets
    counting: bool,
    /// This host wants the counts
    host_counts: bool,
    windows: Settings,
    links: Vec<Link>,
    pending: Vec<Pending>,
    /// Windows' packets at the adapter, by handle
    out: Vec<(u16, u16)>,
}

impl Voice {
    pub(super) fn owner(&self, handle: u16) -> Option<Owner> {
        self.links.iter().find(|l| l.handle == handle & 0x0FFF).map(|l| l.owner)
    }

    fn carried(&self) -> bool {
        self.way != Way::None
    }

    /// Another host than `owner` has voice, or is about to
    fn busy_for(&self, owner: Owner) -> bool {
        self.links.iter().any(|l| l.owner != owner) || self.pending.iter().any(|p| p.owner != owner && !p.turned_away)
    }

    fn host_counts(&self, owner: Owner) -> bool {
        match owner {
            Owner::BlueCaster => self.host_counts,
            Owner::Windows => self.windows.counts,
            Owner::Nobody => false,
        }
    }

    fn at_adapter(&self) -> u16 {
        self.out.iter().map(|&(_, n)| n).sum()
    }

    fn link_down(&mut self, handle: u16) {
        self.links.retain(|l| l.handle != handle);
        self.out.retain(|&(h, _)| h != handle);
    }
}

/// Synchronous Connection Complete of a link that did not come up
fn failed(addr: Address, status: u8) -> Vec<u8> {
    let mut p = vec![EVENT, 0x2C, 17, status, 0, 0];
    p.extend_from_slice(&addr);
    p.push(2); // eSCO
    p.resize(3 + 17, 0);
    p
}

impl Broker {
    /// How voice data gets to the adapter. Told before this host sets the
    /// adapter up
    pub(crate) fn carry_voice(&mut self, way: Way) {
        self.voice.way = way;
    }

    /// Windows' voice packets that wait at the adapter; None: Windows has no
    /// voice link, or they are not counted
    pub(crate) fn windows_voice_queue(&self) -> Option<usize> {
        let v = &self.voice;
        let up = v.links.iter().any(|l| l.owner == Owner::Windows);
        (up && v.counting).then(|| usize::from(v.at_adapter()))
    }

    /// Windows attached: whether voice data can go to it. Returns whether
    /// Windows gets voice links
    pub(crate) fn offer_voice(&mut self, possible: bool) -> bool {
        // Known by then: Windows attaches to an adapter that is set up
        let usable = self.voice.way != Way::Isochronous || self.voice.buffers.is_some_and(|(_, count)| count > 0);
        self.voice.offered = possible && usable && self.voice.carried();
        self.voice.offered
    }

    // ---- from the hosts ----------------------------------------------------

    /// This host's command about voice, before anything else looks at it:
    /// what goes to the adapter. None: answered here
    pub(super) fn voice_primary(&mut self, io: &mut dyn Io, op: u16, packet: &[u8]) -> Option<Vec<u8>> {
        let on = Some(packet.to_vec());
        if op == OP_WRITE_FLOW_CONTROL && packet.len() == 5 {
            self.voice.host_counts = packet[4] != 0;
            if self.voice.way == Way::Isochronous {
                io.primary(&complete(op, 0));
                return None;
            }
            let keep = self.voice.carried() && self.voice.buffers.is_some_and(|(_, count)| count > 0);
            return if keep { Some(cmd(op, &[1])) } else { on };
        }
        let addr = if is_setup(op) {
            let handle = u16_at(packet, 4);
            // On a voice link that is up: it only changes
            if self.voice.owner(handle).is_some() {
                return on;
            }
            self.classic.address_of(handle)
        } else if is_accept(op) {
            address(packet, 4)
        } else {
            return on;
        };
        if self.voice_asks(io, Owner::BlueCaster, op, addr.unwrap_or_default()) { on } else { None }
    }

    /// `owner` sets a link up, or takes a device's. False: refused, and told
    fn voice_asks(&mut self, io: &mut dyn Io, owner: Owner, op: u16, addr: Address) -> bool {
        let now = (self.clock)();
        self.voice_step(now);
        if self.voice.busy_for(owner) {
            io.decided(match owner {
                Owner::BlueCaster => "BlueCaster's voice link refused: Windows has one",
                _ => "windows voice link refused: BlueCaster has one",
            });
            let refused = status_event(op, LIMITED_RESOURCES);
            if owner == Owner::BlueCaster {
                io.primary(&refused)
            } else {
                io.guest(&refused)
            }
            return false;
        }
        if is_accept(op)
            && let Some(p) = self.voice.pending.iter_mut().find(|p| p.addr == addr && p.incoming && p.owner == owner)
        {
            p.asked = Some(op);
        } else if is_setup(op) {
            let pending = Pending { addr, owner, since: now, asked: Some(op), incoming: false, turned_away: false };
            self.voice.pending.push(pending);
        }
        true
    }

    /// A voice command of Windows'. True: taken; false: not one, or Windows
    /// gets no voice, and the virtual controller answers it
    pub(super) fn voice_command(&mut self, io: &mut dyn Io, op: u16, packet: &[u8]) -> bool {
        if !self.voice.offered {
            return false;
        }
        let p = &packet[4..];
        match op {
            OP_SETUP => {
                let handle = u16_at(p, 0);
                let change = self.voice.owner(handle) == Some(Owner::Windows);
                let addr =
                    self.classic.address_of(handle).filter(|_| self.classic.owner(handle) == Some(Owner::Windows));
                if packet.len() != SETUP_LENGTH {
                    io.guest(&status_event(op, INVALID_PARAMETERS));
                } else if change || addr.is_some_and(|a| self.voice_asks(io, Owner::Windows, op, a)) {
                    self.queue(io, Origin::Guest, packet.to_vec());
                } else if addr.is_none() {
                    io.guest(&status_event(op, UNKNOWN_CONNECTION));
                }
            }
            OP_ACCEPT | OP_REJECT => {
                let length = if op == OP_ACCEPT { ACCEPT_LENGTH } else { REJECT_LENGTH };
                let asked = |a: &Address| {
                    let mut pending = self.voice.pending.iter();
                    pending.any(|p| p.addr == *a && p.incoming && p.owner == Owner::Windows && p.asked.is_none())
                };
                if packet.len() != length {
                    io.guest(&status_event(op, INVALID_PARAMETERS));
                } else if let Some(addr) = address(p, 0).filter(asked) {
                    if op == OP_REJECT || self.voice_asks(io, Owner::Windows, op, addr) {
                        self.queue(io, Origin::Guest, packet.to_vec());
                    }
                } else {
                    io.guest(&status_event(op, UNKNOWN_CONNECTION));
                }
            }
            OP_DISCONNECT if self.voice.owner(u16_at(p, 0)) == Some(Owner::Windows) => {
                self.queue(io, Origin::Guest, packet.to_vec());
            }
            OP_READ_VOICE_SETTING => {
                let [lo, hi] = self.voice.windows.voice.to_le_bytes();
                io.guest(&complete_with(op, &[0, lo, hi]));
            }
            OP_WRITE_VOICE_SETTING => {
                let setting = <[u8; 2]>::try_from(p).map(u16::from_le_bytes);
                if let Ok(setting) = setting {
                    self.voice.windows.voice = setting;
                }
                io.guest(&complete(op, if setting.is_ok() { 0 } else { INVALID_PARAMETERS }));
            }
            OP_READ_FLOW_CONTROL => {
                io.guest(&complete_with(op, &[0, u8::from(self.voice.windows.counts)]));
            }
            OP_WRITE_FLOW_CONTROL => {
                let status = match p {
                    [1] if !self.voice.counting => DISALLOWED,
                    [on @ 0..=1] => {
                        self.voice.windows.counts = *on == 1;
                        0
                    }
                    _ => INVALID_PARAMETERS,
                };
                io.guest(&complete(op, status));
            }
            _ => return false,
        }
        true
    }

    /// Voice data of Windows'. True: taken (or dropped: not its link)
    pub(super) fn windows_voice_data(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        if !self.voice.offered {
            return false;
        }
        let v = &mut self.voice;
        let handle = u16_at(packet, 1) & 0x0FFF;
        let (length, count) = v.buffers.unwrap_or_default();
        // The isochronous interface gets packets of its own size
        let fits = v.way == Way::Isochronous || packet.get(3).is_some_and(|n| *n <= length);
        let whole = packet.len() > 4 && fits && packet.len() == 4 + usize::from(packet[3]);
        if !whole || v.owner(handle) != Some(Owner::Windows) {
            return true;
        }
        if v.counting {
            // More than the adapter has room for: one that is late is lost,
            // as at the adapter
            if v.at_adapter() >= count {
                return true;
            }
            match v.out.iter_mut().find(|(h, _)| *h == handle) {
                Some((_, n)) => *n += 1,
                None => v.out.push((handle, 1)),
            }
        }
        io.physical(packet);
        true
    }

    // ---- from the adapter --------------------------------------------------

    /// The voice buffers for Windows, as Read Buffer Size has them
    pub(super) fn voice_buffers(&self) -> (u8, u16) {
        self.voice.buffers.filter(|_| self.voice.offered).unwrap_or_default()
    }

    /// The adapter told its voice buffers to this host, which sets it up:
    /// there is no connection yet, so it can start to count. Returns the
    /// buffers this host is told of
    pub(super) fn voice_adapter(&mut self, io: &mut dyn Io, length: u8, count: u16) -> (u8, u16) {
        if self.voice.way == Way::Isochronous {
            // None of its own, or too small ones: it has no voice
            let count = if length < ISOCHRONOUS_LENGTH || count == 0 { 0 } else { ISOCHRONOUS_COUNT };
            self.voice.buffers = Some((length, count));
            self.voice.counting = count > 0;
            return (length, count);
        }
        self.voice.buffers = Some((length, count));
        if self.voice.carried() && count > 0 && !self.voice.counting {
            self.queue(io, Origin::Internal, cmd(OP_WRITE_FLOW_CONTROL, &[1]));
        }
        (length, count)
    }

    /// The adapter's answer to a command
    pub(super) fn voice_answer(&mut self, origin: Origin, op: u16, status: u8) {
        if op == OP_WRITE_FLOW_CONTROL {
            // What goes to an adapter that carries voice always turns it on
            self.voice.counting =
                self.voice.carried() && status == 0 && (origin == Origin::Internal || self.voice.buffers.is_some());
            return;
        }
        let owner = match origin {
            Origin::Primary => Owner::BlueCaster,
            Origin::Guest | Origin::Gone => Owner::Windows,
            _ => return,
        };
        if !is_setup(op) && !is_accept(op) {
            return;
        }
        let pending = &mut self.voice.pending;
        // The owner may have left since: then it is Nobody's
        let of = |p: &Pending| p.asked == Some(op) && (p.owner == owner || p.owner == Owner::Nobody);
        if let Some(i) = pending.iter().position(of) {
            if status != 0 && !pending[i].incoming {
                pending.remove(i);
            } else {
                // A request that could not be accepted like that is still there
                pending[i].asked = None;
            }
        }
    }

    /// Data from the adapter: true when it was not this host's
    pub(super) fn voice_data(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        match self.voice.owner(u16_at(packet, 1)) {
            Some(Owner::Windows) => io.guest(packet),
            Some(Owner::Nobody) => {}
            Some(Owner::BlueCaster) | None => return false,
        }
        true
    }

    /// Packets of a voice link the adapter sent: whose link it is, and
    /// whether that host is told
    pub(super) fn voice_completed(&mut self, handle: u16, count: u16) -> Option<(Owner, bool)> {
        let owner = self.voice.owner(handle)?;
        if let Some((_, n)) = self.voice.out.iter_mut().find(|(h, _)| *h == handle & 0x0FFF) {
            *n = n.saturating_sub(count);
        }
        // An adapter that counts without being asked to: as without a broker
        let told = self.voice.host_counts(owner) || (owner == Owner::BlueCaster && !self.voice.carried());
        Some((owner, told))
    }

    /// A device wants a voice link on its data link: true when this host
    /// does not hear of it
    pub(super) fn voice_request(&mut self, io: &mut dyn Io, packet: &[u8], addr: Address) -> bool {
        let now = (self.clock)();
        self.voice_step(now);
        let owner = self.classic.owner_of(addr);
        // It asks again: its last request is over
        self.voice.pending.retain(|p| p.addr != addr || !p.incoming);
        let why = if owner == Owner::Nobody {
            Some("voice request turned away: Windows left")
        } else if owner == Owner::Windows && !self.voice.offered {
            Some("windows voice link refused")
        } else if self.voice.busy_for(owner) {
            Some("voice request turned away: the other host has a voice link")
        } else {
            None
        };
        self.voice.pending.push(Pending {
            addr,
            owner,
            since: now,
            asked: None,
            incoming: true,
            turned_away: why.is_some(),
        });
        if let Some(why) = why {
            io.decided(why);
            let mut p = addr.to_vec();
            p.push(LIMITED_RESOURCES);
            self.queue(io, Origin::Internal, cmd(OP_REJECT, &p));
            return true;
        }
        if owner == Owner::Windows {
            io.guest(packet);
        }
        owner == Owner::Windows
    }

    /// An event about voice links: Some(true) when it was not this host's
    pub(super) fn voice_event(&mut self, io: &mut dyn Io, packet: &[u8]) -> Option<bool> {
        match packet[1] {
            0x2C if packet.len() >= 13 => return Some(self.voice_complete(io, packet)),
            0x05 | 0x2D if packet.len() >= 6 => {}
            _ => return None,
        }
        let handle = u16_at(packet, 4) & 0x0FFF;
        let owner = self.voice.owner(handle)?;
        if owner == Owner::Windows {
            io.guest(packet);
        }
        if packet[1] == 0x05 && packet[3] == 0 {
            self.voice.link_down(handle);
            if owner == Owner::Windows {
                tracing::info!(
                    target: "shared_radio",
                    "Windows voice link ended, reason 0x{:02x}",
                    packet.get(6).copied().unwrap_or(0)
                );
            }
        }
        Some(owner != Owner::BlueCaster)
    }

    fn voice_complete(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        let (status, handle) = (packet[3], u16_at(packet, 4) & 0x0FFF);
        let addr = address(packet, 6).unwrap_or_default();
        let at = self.voice.pending.iter().position(|p| p.addr == addr);
        let pending = at.map(|i| self.voice.pending.remove(i));
        let owner = pending.as_ref().map_or_else(|| self.classic.owner_of(addr), |p| p.owner);
        if pending.is_some_and(|p| p.turned_away) {
            return true;
        }
        if status == 0 {
            self.voice.links.push(Link { handle, addr, owner });
        }
        match owner {
            Owner::BlueCaster => return false,
            Owner::Windows => {
                if status == 0 {
                    tracing::info!(target: "shared_radio", "Windows voice link established");
                } else {
                    tracing::info!(target: "shared_radio", "Windows voice link failed with 0x{status:02x}");
                }
                io.guest(packet);
            }
            Owner::Nobody if status == 0 => self.end_link(io, handle),
            Owner::Nobody => {}
        }
        true
    }

    /// The data link to `addr` ended: nothing of its voice is left. (The
    /// adapter tells of the voice link's end first.)
    pub(super) fn voice_link_lost(&mut self, addr: Address) {
        let handles: Vec<u16> = self.voice.links.iter().filter(|l| l.addr == addr).map(|l| l.handle).collect();
        handles.into_iter().for_each(|h| self.voice.link_down(h));
        self.voice.pending.retain(|p| p.addr != addr);
    }

    // ---- ends --------------------------------------------------------------

    /// Windows left, or reset its controller: it hears of nothing any more.
    /// Its voice links end with their data links
    pub(super) fn voice_guest_closed(&mut self) {
        let v = &mut self.voice;
        v.links.iter_mut().filter(|l| l.owner == Owner::Windows).for_each(|l| l.owner = Owner::Nobody);
        v.pending.iter_mut().filter(|p| p.owner == Owner::Windows).for_each(|p| p.owner = Owner::Nobody);
        v.out.clear();
        v.windows = Settings::default();
    }

    /// This host reset the adapter: every link is gone, and Windows hears so
    pub(super) fn voice_reset(&mut self, io: &mut dyn Io) {
        let v = std::mem::take(&mut self.voice);
        (self.voice.way, self.voice.offered, self.voice.windows) = (v.way, v.offered, v.windows);
        for l in v.links.iter().filter(|l| l.owner == Owner::Windows) {
            let [lo, hi] = l.handle.to_le_bytes();
            io.guest(&[EVENT, 0x05, 4, 0, lo, hi, LOCAL_HOST_TERMINATED]);
        }
        for p in v.pending.iter().filter(|p| p.owner == Owner::Windows && !p.turned_away) {
            io.guest(&failed(p.addr, LOCAL_HOST_TERMINATED));
        }
    }

    /// Links that never came up do not keep the other host from its own
    fn voice_step(&mut self, now: Instant) {
        self.voice.pending.retain(|p| now.saturating_duration_since(p.since) < SETUP_MAX);
    }
}

#[cfg(test)]
mod tests;
