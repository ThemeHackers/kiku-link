//! Keyboards and mice over LE come back by advertising. One thread listens
//! for those of the list that are away and connects to them, one at a time;
//! a thread of its own then sets each link up (its key or a pairing, its
//! services, its input reports), as a pairing waits for the user to type.

use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use bt_api::{LeAddr, LeGattService};
use bt_stack::{
    AdvReport, BdAddr, GattAnswer, LeConnectFailure, LeError, Operation, PairFailure, ScanTiming, Stack, status,
};

use super::{Inner, State};
use crate::le::{FINAL_REASONS, LINK, NOT_FOUND, SCAN};
use crate::{adverts, le};

/// 15 ms every 160 ms: a stream plays on
const BACKGROUND_SCAN: ScanTiming = ScanTiming { interval: 0x100, window: 0x18 };
/// It was heard a moment ago
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// A device whose link failed is left alone for this long
const LATER: Duration = Duration::from_secs(1);
const GATT_TIMEOUT: Duration = Duration::from_secs(30);
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// SMP Pairing Failed reasons of a device that wants a passkey or more than
/// Just Works gives: Passkey Entry Failed, Authentication Requirements,
/// Pairing Not Supported
const NEEDS_MORE: [u8; 3] = [0x01, 0x03, 0x05];

impl State {
    /// The LE keyboards and mice on the list that are not connected, and not
    /// left out for refusing pairing
    fn away(&self) -> Vec<LeAddr> {
        let here = |a: &LeAddr| self.le_links.iter().any(|l| l.addrs().contains(&a.addr));
        self.engine.le.iter().filter(|a| !self.blocked.contains(&a.addr) && !here(a)).copied().collect()
    }

    /// Those that may be connected to now
    fn wanted(&self) -> Vec<LeAddr> {
        if self.closed || !self.has_le || self.found.is_some() || self.connecting.is_some() {
            return Vec::new();
        }
        let mut away = self.away();
        away.retain(|a| !self.later.iter().any(|(l, until)| *l == a.addr && Instant::now() < *until));
        away
    }

    fn leave_for_later(&mut self, addr: LeAddr) {
        self.later.retain(|l| l.0 != addr.addr);
        self.later.push((addr.addr, Instant::now() + LATER));
    }
}

/// Why the setup of a link ends early; it was logged
struct Failed;

/// One link being set up
struct Setup {
    inner: Arc<Inner>,
    stack: Arc<Stack>,
    id: u32,
    handle: u16,
}

impl Inner {
    /// An advertiser, on the stack's thread
    pub fn on_heard(&self, r: &AdvReport) {
        if !r.connectable {
            return;
        }
        let wanted = self.update(|s| s.wanted());
        if wanted.is_empty() {
            return;
        }
        let peer = adverts::address(r);
        let listed = wanted.iter().find(|a| **a == peer).or_else(|| {
            // Its identity is known by its bond
            let identity = self.bonds.resolve(&peer)?;
            wanted.iter().find(|a| a.addr == identity.addr)
        });
        if let Some(listed) = listed {
            self.update(|s| s.found = Some((*listed, peer)));
            self.wake_le();
        }
    }

    /// The thread that waits for the devices, until the stack ends
    pub fn run_le(self: &Arc<Self>, stack: &Arc<Stack>, told: &Receiver<()>) {
        let mut waiting = Vec::new();
        while told.recv().is_ok() {
            told.try_iter().for_each(drop);
            let (closed, away, found) = self.update(|s| (s.closed, s.away(), s.found.take()));
            if closed {
                break;
            }
            if let Some((listed, peer)) = found.filter(|f| away.contains(&f.0)) {
                self.connect_le(stack, listed, peer);
                // The list may have changed meanwhile
                self.wake_le();
            } else if away != waiting {
                stack.le_background_scan((!away.is_empty()).then_some(BACKGROUND_SCAN));
                tracing::debug!("LE: waiting in the background for {} keyboard(s) or mice", away.len());
                waiting = away;
            }
        }
        let setups = std::mem::take(&mut *crate::state::lock(&self.setups));
        for t in setups {
            let _ = t.join();
        }
    }

    fn connect_le(self: &Arc<Self>, stack: &Arc<Stack>, listed: LeAddr, peer: LeAddr) {
        let private = listed != peer;
        if private {
            tracing::info!("LE: a keyboard or mouse advertises with a private address, connecting");
        }
        let to = bt_stack::LeAddr { random: peer.addr_type != LeAddr::PUBLIC, addr: BdAddr(peer.addr) };
        let result = self.devices.radio.in_background(|| {
            // Its link is told to the watcher first, which knows it by this
            self.update(|s| s.connecting = Some((listed, peer)));
            let result = stack.le_connect_in_background(to, SCAN, LINK, CONNECT_TIMEOUT);
            self.update(|s| s.connecting = None);
            result
        });
        let handle = match result {
            Ok((handle, _)) => handle,
            Err(why) => {
                self.update(|s| s.leave_for_later(listed));
                let whose = if private { "found by its private address " } else { "" };
                match why {
                    LeConnectFailure::Status(s) => {
                        tracing::info!("LE: a keyboard or mouse {whose}did not connect (0x{s:02x})");
                    }
                    LeConnectFailure::Timeout => {
                        tracing::info!("LE: a keyboard or mouse {whose}did not connect in time");
                    }
                    // Another device goes first
                    LeConnectFailure::Cancelled | LeConnectFailure::Busy => {}
                }
                return;
            }
        };
        // It may be gone already, or off the list since
        let id = self.update(|s| {
            let id = s.le_links.iter().find(|l| l.handle == handle && l.listed == listed)?.id;
            Some((id, s.engine.le_listed(&listed.addr).is_some() && !s.closed))
        });
        let id = match id {
            Some((id, true)) => id,
            Some((_, false)) => {
                stack.le_disconnect(handle, DISCONNECT_TIMEOUT);
                return;
            }
            None => return self.update(|s| s.leave_for_later(listed)),
        };
        let setup = Setup { inner: self.clone(), stack: stack.clone(), id, handle };
        let thread = std::thread::Builder::new().name("hid-le-setup".into()).spawn(move || setup.run());
        match thread {
            Ok(thread) => {
                let mut setups = crate::state::lock(&self.setups);
                setups.retain(|t| !t.is_finished());
                setups.push(thread);
            }
            Err(e) => {
                tracing::error!("LE: no thread for a keyboard or mouse: {e}");
                stack.le_disconnect(handle, DISCONNECT_TIMEOUT);
            }
        }
    }
}

impl Setup {
    fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        self.inner.update(f)
    }

    fn run(self) {
        if self.secure().and_then(|()| self.read_services()).is_err() {
            // Unless the link is gone, and its handle maybe another's
            let listed = self.update(|s| {
                let listed = s.le_link(self.id).map(|l| l.listed)?;
                s.leave_for_later(listed);
                Some(listed)
            });
            if listed.is_some() {
                self.stack.le_disconnect(self.handle, DISCONNECT_TIMEOUT);
            }
        }
        self.inner.wake_le();
        self.inner.wake_leds();
    }

    /// The link is encrypted after this
    fn secure(&self) -> Result<(), Failed> {
        let addrs = self.update(|s| s.le_link(self.id).map(|l| (l.listed, l.peer)));
        let (listed, peer) = addrs.ok_or(Failed)?;
        let bonds = &self.inner.bonds;
        if let Some(b) = bonds.key_for(&listed).or_else(|| bonds.key_for(&peer)) {
            // Before the first report arrives
            let kept = self.update(|s| s.prepare_kept(self.id));
            self.inner.capture.hide_att_values(self.handle, kept);
            match self.stack.le_encrypt(self.handle, b.ltk, b.ediv, b.rand) {
                Ok(()) => return Ok(()),
                Err(LeError::Status(s @ status::PIN_OR_KEY_MISSING)) => {
                    tracing::warn!("LE: a keyboard or mouse has no key for the stored bond (0x{s:02x}): pairing again");
                    bonds.delete(&b.identity_addr);
                }
                Err(LeError::Status(s @ status::AUTHENTICATION_FAILURE)) => tracing::warn!(
                    "LE: a keyboard or mouse refused the stored key (0x{s:02x}): pairing again, the stored bond stays \
                     until then"
                ),
                Err(LeError::Status(s)) => {
                    tracing::warn!(
                        "LE: the stored key did not secure the link to a keyboard or mouse (0x{s:02x}): bond kept"
                    );
                    return Err(Failed);
                }
                Err(LeError::LinkDown(s)) => {
                    tracing::info!(
                        "LE: the link to a keyboard or mouse went down while the stored key secured it (0x{s:02x}): \
                         bond kept"
                    );
                    return Err(Failed);
                }
            }
            self.update(|s| s.forget_kept(self.id));
        }
        self.pair(listed, peer)
    }

    fn pair(&self, listed: LeAddr, peer: LeAddr) -> Result<(), Failed> {
        let addrs = [listed.addr, peer.addr];
        let is_added = || self.update(|s| s.engine.pairing_with(&addrs));
        let mut again = true;
        let bond = loop {
            let adding = is_added();
            let (reason, shown) = match self.stack.le_pair(self.handle, adding) {
                Ok(bond) => break bond,
                Err(PairFailure::LinkDown(s)) => {
                    tracing::info!("LE: the link to a keyboard or mouse went down while it was paired (0x{s:02x})");
                    return Err(Failed);
                }
                Err(PairFailure::Refused(r) | PairFailure::Rejected(r)) => (r, format!("reason 0x{r:02x}")),
                Err(PairFailure::Encryption(s)) => (0, format!("0x{s:02x}")),
                Err(PairFailure::Timeout) => (FINAL_REASONS[1], "no answer".into()),
            };
            if NEEDS_MORE.contains(&reason) {
                // A wrong number typed, a device that wants a passkey while
                // it is not being added (it lost its bond), or more security
                // than BlueCaster offers: asking again would not change that
                if adding {
                    tracing::warn!("LE: the new keyboard or mouse refused pairing (reason 0x{reason:02x})");
                } else {
                    tracing::warn!(
                        "LE: a keyboard or mouse refused pairing without a number (reason 0x{reason:02x}): add it again"
                    );
                }
            } else if std::mem::replace(&mut again, false) && !FINAL_REASONS.contains(&reason) {
                tracing::warn!("LE: pairing a keyboard or mouse failed ({shown}), trying again");
                continue;
            } else {
                tracing::warn!("LE: pairing a keyboard or mouse failed ({shown})");
            }
            // Not waited for until it is added or connected anew
            self.update(|s| s.blocked.push(listed.addr));
            self.pairing_ends(&addrs);
            return Err(Failed);
        };
        let (identity, _) = self.inner.bonds.store_pairing(peer, &bond, &self.inner.keys);
        let key = if bond.irk.is_some() { "identity key received" } else { "no identity key" };
        tracing::info!("LE: a keyboard or mouse is paired and bonded ({key})");
        self.pairing_ends(&addrs);
        self.update(|s| s.on_le_identity(self.id, identity));
        Ok(())
    }

    /// The pairing window ends with the pairing of the device being added
    fn pairing_ends(&self, addrs: &[[u8; 6]]) {
        self.update(|s| {
            for a in addrs {
                s.engine.pairing_end(Some(a), None);
            }
        });
    }

    fn gatt(&self, operation: Operation) -> Result<GattAnswer, u8> {
        self.stack.le_gatt(self.handle, operation, GATT_TIMEOUT)
    }

    fn is_up(&self) -> bool {
        self.update(|s| s.le_link(self.id).is_some())
    }

    fn read_services(&self) -> Result<(), Failed> {
        let services: Vec<LeGattService> = match self.gatt(Operation::Discover) {
            Ok(GattAnswer::Services(list)) => list.iter().map(le::service).collect(),
            Ok(_) => Vec::new(),
            Err(s) => {
                if self.is_up() {
                    tracing::warn!("LE: the services of a keyboard or mouse could not be read (0x{s:02x})");
                }
                return Err(Failed);
            }
        };
        self.inner.capture.hide_att_values(self.handle, super::hogp::private_values(&services));
        let Some(work) = self.update(|s| s.on_le_services(self.id, &services)) else { return Ok(()) };
        if let Some(value) = self.update(|s| s.pnp_id(self.id, &services)) {
            let id = match self.gatt(Operation::Read { value }) {
                Ok(GattAnswer::Value(v)) => Some(v),
                _ => None,
            };
            self.update(|s| s.on_pnp_id(self.id, id.as_deref()));
        }
        for w in &work {
            if let Some(value) = w.map {
                let map = match self.gatt(Operation::Read { value }) {
                    Ok(GattAnswer::Value(v)) => Ok(v),
                    Ok(_) => Err(0),
                    Err(s) => Err(s),
                };
                self.update(|s| s.on_report_map(self.id, w.instance, map.as_deref().map_err(|s| *s)));
            }
            let (start, end) = (w.start, w.end);
            let references = match self.gatt(Operation::ReadByType { start, end, uuid: REPORT_REFERENCE }) {
                Ok(GattAnswer::Values(v)) => v,
                Ok(_) | Err(NOT_FOUND) => Vec::new(),
                Err(s) => {
                    if self.is_up() {
                        tracing::warn!("hid: reading the Report References failed (0x{s:02x})");
                    }
                    continue;
                }
            };
            for c in self.update(|s| s.on_references(self.id, w, &references)) {
                let (value, end) = (c.value_handle, c.end_handle);
                if let Err(s) = self.gatt(Operation::Subscribe { value, end, indicate: false })
                    && self.is_up()
                {
                    tracing::warn!("hid: an input report refused notifications (0x{s:02x})");
                }
            }
        }
        self.update(|s| s.on_le_subscribed(self.id));
        Ok(())
    }
}

const REPORT_REFERENCE: u16 = 0x2908;
