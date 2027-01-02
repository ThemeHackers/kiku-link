//! Classic connections that a device starts: which host gets the request.
//!
//! The broker decides before either host hears of it, by the device's
//! address ([`Broker::classic_answerer`]), in this order:
//!
//! 1. BlueCaster's device (connected, connecting, or a saved audio device):
//!    this host's.
//! 2. Windows' device (it has a link key for it from a pairing through the
//!    shared adapter, is connecting to it, or it is on the list of shared
//!    peripherals): Windows'.
//! 3. Another device this host paired with: this host's.
//! 4. A device nobody knows: Windows', while Windows is connectable and
//!    discoverable, which it is while its user adds a device; else this
//!    host's.
//!
//! A device of Windows' that Windows cannot take now is turned away. This
//! host must not take it instead: it has no link key for it, and the device
//! may drop its own then.
//!
//! The device's name plays no part, nor does its class. The host that got
//! the request answers it; if it does not within [`ANSWER_MAX`], the broker
//! turns the device away for it. Everything after the answer goes by the
//! owner of the address or handle, as for connections Windows starts.

use std::time::{Duration, Instant};

use super::classic::{Address, LIMITED_RESOURCES, OVERDUE, Owner, UNKNOWN_CONNECTION, address};
use super::{Broker, EVENT, Io, MAX_LINKS, Origin, address_text, cmd, status_event};

pub(super) const OP_ACCEPT_CONNECTION: u16 = 0x0409;
pub(super) const OP_REJECT_CONNECTION: u16 = 0x040A;

/// The host answers within this: the adapter gives up by itself after about
/// five seconds (Connection Accept Timeout)
const ANSWER_MAX: Duration = Duration::from_secs(3);
/// Answered, a connection is up or has failed within this
const SETUP_MAX: Duration = Duration::from_secs(20);
pub(super) const ACCEPT_TIMEOUT: u8 = 0x10;
/// Windows' devices that are remembered at most: the oldest goes first
const REMEMBERED: usize = 64;

/// A connection request, until its Connection Complete
#[derive(Debug, Clone)]
struct Request {
    addr: Address,
    /// Nobody: Windows' controller was reset or detached since
    owner: Owner,
    since: Instant,
    answered: bool,
    /// The broker turned the device away: the owner hears this status
    turned_away: Option<u8>,
}

#[derive(Debug, Default)]
pub(super) struct Incoming {
    requests: Vec<Request>,
    /// The devices Windows has a link key for, the latest last. Addresses
    /// only: the keys are Windows'
    windows: Vec<Address>,
    /// Devices this host has a link key for
    paired: Vec<Address>,
}

impl Incoming {
    pub(super) fn owner(&self, addr: Address) -> Option<Owner> {
        self.requests.iter().find(|r| r.addr == addr && r.turned_away.is_none()).map(|r| r.owner)
    }

    /// Connections that will be Windows', of [`MAX_LINKS`]
    pub(super) fn of_windows(&self) -> usize {
        self.requests.iter().filter(|r| r.owner == Owner::Windows).count()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.requests.is_empty()
    }

    pub(super) fn waits_for(&self, addr: Address) -> bool {
        self.requests.iter().any(|r| r.addr == addr)
    }

    pub(super) fn set_windows(&mut self, devices: Vec<Address>) {
        self.windows = devices;
    }

    pub(super) fn set_paired(&mut self, devices: Vec<Address>) {
        self.paired = devices;
    }

    /// Paired with BlueCaster, and not with Windows
    pub(super) fn only_ours(&self, addr: Address) -> bool {
        self.paired.contains(&addr) && !self.windows.contains(&addr)
    }

    /// The adapter was reset: its requests are gone. Those Windows heard of
    pub(super) fn reset(&mut self) -> Vec<Address> {
        self.requests.drain(..).filter(|r| r.owner == Owner::Windows).map(|r| r.addr).collect()
    }

    /// The adapter did not take a host's answer (the device gave up before
    /// it): no Connection Complete follows
    pub(super) fn answer_refused(&mut self, op: u16, origin: Origin) {
        let owner = match origin {
            Origin::Primary => Owner::BlueCaster,
            Origin::Guest | Origin::Gone => Owner::Windows,
            _ => return,
        };
        if op == OP_ACCEPT_CONNECTION || op == OP_REJECT_CONNECTION {
            self.requests.retain(|r| r.owner != owner || !r.answered || r.turned_away.is_some());
        }
    }
}

/// Who gets a request
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Answerer {
    owner: Owner,
    /// For the trace
    why: &'static str,
}

impl Broker {
    /// The rule of this module
    fn classic_answerer(&self, addr: Address) -> Answerer {
        let c = &self.classic;
        let to = |owner, why| Answerer { owner, why };
        if c.ours(addr) {
            to(Owner::BlueCaster, "connection request: BlueCaster's device")
        } else if c.windows_device(addr)
            || c.windows_wants(addr)
            || c.incoming.windows.contains(&addr)
            || self.peer(&addr).is_some_and(|i| self.peers[i].listed)
        {
            to(Owner::Windows, "connection request: Windows' device")
        } else if c.incoming.paired.contains(&addr) {
            to(Owner::BlueCaster, "connection request: a device paired with BlueCaster")
        } else if self.on_air.windows_connectable() && self.on_air.windows_discoverable() {
            to(Owner::Windows, "connection request: unknown device, Windows is discoverable")
        } else {
            to(Owner::BlueCaster, "connection request: unknown device")
        }
    }

    /// Connection Request for a data link. True: this host does not hear of
    /// it
    pub(super) fn connection_request(&mut self, io: &mut dyn Io, packet: &[u8], addr: Address) -> bool {
        let Answerer { owner, why } = self.classic_answerer(addr);
        io.decided(why);
        // The device asks again: its last request is over
        self.classic.incoming.requests.retain(|r| r.addr != addr);
        let no_room = self.taken() >= MAX_LINKS || !self.credits.room(false);
        self.classic.incoming.requests.push(Request {
            addr,
            owner,
            since: (self.clock)(),
            answered: false,
            turned_away: None,
        });
        if owner != Owner::Windows {
            return false;
        }
        if !self.on_air.windows_connectable() || no_room {
            io.decided(if no_room {
                "connection request turned away: no room for Windows"
            } else {
                "connection request turned away: Windows takes none"
            });
            // Windows did not hear of it, and does not hear of its end
            self.classic.incoming.requests.last_mut().unwrap().owner = Owner::Nobody;
            self.turn_away(io, addr, LIMITED_RESOURCES);
            return true;
        }
        tracing::info!(target: "shared_radio", "a classic device connects to Windows");
        io.guest(packet);
        true
    }

    /// The device is turned away for the host that does not take it; `status`
    /// is what that host hears
    fn turn_away(&mut self, io: &mut dyn Io, addr: Address, status: u8) {
        if let Some(r) = self.classic.incoming.requests.iter_mut().find(|r| r.addr == addr) {
            (r.answered, r.turned_away) = (true, Some(status));
        }
        let mut p = addr.to_vec();
        p.push(LIMITED_RESOURCES);
        self.queue(io, Origin::Internal, cmd(OP_REJECT_CONNECTION, &p));
    }

    /// Windows' Accept or Reject Connection Request
    pub(super) fn windows_answers(&mut self, io: &mut dyn Io, op: u16, packet: &[u8]) {
        let request = address(packet, 4).and_then(|a| {
            self.classic.incoming.requests.iter_mut().find(|r| r.addr == a && r.owner == Owner::Windows && !r.answered)
        });
        let Some(request) = request.filter(|_| packet.len() == 11) else {
            io.guest(&status_event(op, UNKNOWN_CONNECTION));
            return;
        };
        request.answered = true;
        let mut packet = packet.to_vec();
        if op == OP_ACCEPT_CONNECTION {
            // This adapter becomes the central, as for the links Windows
            // starts: as a peripheral it would follow the device's clock,
            // beside the audio's
            packet[10] = 0;
        }
        self.queue(io, Origin::Guest, packet);
    }

    pub(super) fn host_answers(&mut self, addr: Address) {
        if let Some(r) = self.classic.incoming.requests.iter_mut().find(|r| r.addr == addr) {
            r.answered = true;
        }
    }

    /// This host pages a device whose request Windows was to answer: it is
    /// this host's. True: the page waits for the end of the request
    pub(super) fn page_ends_request(&mut self, io: &mut dyn Io, addr: Address, status: u8) -> bool {
        let Some(r) = self.classic.incoming.requests.iter().find(|r| r.addr == addr && r.owner != Owner::BlueCaster)
        else {
            return false;
        };
        if !r.answered {
            self.turn_away(io, addr, status);
        }
        true
    }

    /// Requests nobody answers, or that never end
    pub(super) fn incoming_step(&mut self, io: &mut dyn Io, now: Instant) {
        let late: Vec<Address> = self
            .classic
            .incoming
            .requests
            .iter()
            .filter(|r| !r.answered && now.saturating_duration_since(r.since) >= ANSWER_MAX)
            .map(|r| r.addr)
            .collect();
        for addr in late {
            io.decided("connection request turned away: no answer");
            self.turn_away(io, addr, ACCEPT_TIMEOUT);
        }
        let mut i = 0;
        while let Some(r) = self.classic.incoming.requests.get(i) {
            let limit = if r.turned_away.is_some() { ANSWER_MAX + OVERDUE } else { SETUP_MAX };
            if now.saturating_duration_since(r.since) < limit {
                i += 1;
                continue;
            }
            let r = self.classic.incoming.requests.remove(i);
            io.decided("connection request given up");
            if r.owner == Owner::Windows {
                io.guest(&failed(r.addr, r.turned_away.unwrap_or(ACCEPT_TIMEOUT)));
            }
        }
    }

    /// Windows' controller was reset or detached: the devices it was to
    /// answer are turned away
    pub(super) fn incoming_guest_closed(&mut self, io: &mut dyn Io) {
        let mut open = Vec::new();
        for r in self.classic.incoming.requests.iter_mut().filter(|r| r.owner == Owner::Windows) {
            r.owner = Owner::Nobody;
            if !r.answered {
                open.push(r.addr);
            }
        }
        for addr in open {
            self.turn_away(io, addr, LIMITED_RESOURCES);
        }
    }

    /// Connection Complete of a request: the host whose link it is now. None:
    /// no answered request was open, it is a connection a host started
    pub(super) fn request_complete(&mut self, addr: Address) -> Option<(Owner, Option<u8>)> {
        let requests = &mut self.classic.incoming.requests;
        let at = requests.iter().position(|r| r.addr == addr && r.answered)?;
        let r = requests.remove(at);
        Some((r.owner, r.turned_away))
    }

    // ---- which devices are Windows' ---------------------------------------

    /// Windows paired with the device: it has the link key now
    pub(super) fn windows_paired(&mut self, io: &mut dyn Io, addr: Address) {
        let known = &mut self.classic.incoming.windows;
        if known.last() == Some(&addr) {
            return;
        }
        known.retain(|a| *a != addr);
        if known.len() >= REMEMBERED {
            known.remove(0);
        }
        known.push(addr);
        self.tell_windows_devices(io);
    }

    /// Windows has no link key for the device (its user removed it), or this
    /// host paired with it, which replaced the key
    pub(super) fn windows_forgot(&mut self, io: &mut dyn Io, addr: Address) {
        let known = &mut self.classic.incoming.windows;
        if let Some(i) = known.iter().position(|a| *a == addr) {
            known.remove(i);
            self.tell_windows_devices(io);
        }
    }

    fn tell_windows_devices(&self, io: &mut dyn Io) {
        io.windows_devices(self.classic.incoming.windows.iter().map(address_text).collect());
    }
}

/// Connection Complete without a link
pub(super) fn failed(addr: Address, status: u8) -> Vec<u8> {
    let mut p = vec![EVENT, 0x03, 11, status, 0, 0];
    p.extend_from_slice(&addr);
    p.extend_from_slice(&[1, 0]);
    p
}
