//! All LE devices nearby for Windows, not only the listed ones.
//!
//! A room can have hundreds of devices, each heard several times a second.
//! The adapter reports them all to this host in any case. What Windows gets
//! of them is limited here: nothing while it does not scan, a device it has
//! not heard yet at once, one it has once a second, and at most
//! [`PER_SECOND`] reports altogether, once as many more after a pause. New
//! devices come before repeated ones: repeats leave half of that to them. The listed peripherals' reports are
//! never held back.
//!
//! A device Windows wants to connect to is added to the broker's peers, in a
//! place no other one uses. Devices of this host stay hidden: those
//! [`super::classic`] keeps from Windows, and those paired with BlueCaster.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::identities::LeAddress;
use super::{Broker, Peer};

/// Reports to Windows in a second, and at once after a pause
const PER_SECOND: u32 = 50;
/// A report's share of the second
const COST: Duration = Duration::from_millis(1000 / PER_SECOND as u64);
/// A device's report of one kind is repeated this often
const REPEAT: Duration = Duration::from_secs(1);
/// Devices and kinds of report remembered at most
const HEARD_MAX: usize = 1024;
/// Unlisted peers at most: more than Windows' accept list and links need
const UNLISTED_MAX: usize = 16;

#[derive(Default)]
pub(super) struct Nearby {
    /// Windows sees every device, not only the listed ones
    pub all: bool,
    scanning: bool,
    /// When a device's report of a kind (its event type) went to Windows
    heard: HashMap<(LeAddress, u16), Instant>,
    /// The reports that went out are paid for until then
    paid: Option<Instant>,
}

impl Nearby {
    /// Windows starts its scan, or stops it. A new one finds everything anew
    pub fn scan(&mut self, on: bool) {
        self.scanning = on;
        self.heard.clear();
    }

    /// This report goes to Windows
    pub fn passes(&mut self, now: Instant, address: LeAddress, kind: u16) -> bool {
        if !self.scanning {
            return false;
        }
        let last = self.heard.get(&(address, kind));
        if last.is_some_and(|&t| now.saturating_duration_since(t) < REPEAT) {
            return false;
        }
        let room = Duration::from_secs(1) / if last.is_some() { 2 } else { 1 };
        let paid = self.paid.map_or(now, |t| t.max(now)) + COST;
        if paid.saturating_duration_since(now) > room {
            return false;
        }
        if last.is_none() && self.heard.len() >= HEARD_MAX {
            self.heard.retain(|_, t| now.saturating_duration_since(*t) < REPEAT);
        }
        self.paid = Some(paid);
        self.heard.insert((address, kind), now);
        true
    }
}

impl Broker {
    /// Windows may see and connect to every LE device that is not this
    /// host's
    pub(crate) fn share_all(&mut self, all: bool) {
        self.nearby.all = all;
    }

    /// The device is this host's: hidden from Windows' LE too
    pub(super) fn hidden(&self, addr: [u8; 6]) -> bool {
        self.classic.ours(addr) || self.classic.incoming.only_ours(addr)
    }

    /// A place for an unlisted device Windows wants to connect to. None:
    /// all are taken
    pub(super) fn adopt(&mut self, address: LeAddress) -> Option<usize> {
        let mut peer = Peer::new(address.addr);
        peer.listed = false;
        peer.address_type = Some(address.kind);
        let unlisted = self.peers.iter().filter(|p| !p.listed).count();
        if unlisted < UNLISTED_MAX {
            self.peers.push(peer);
            return Some(self.peers.len() - 1);
        }
        let i = (0..self.peers.len()).find(|&i| self.idle(i))?;
        self.peers[i] = peer;
        Some(i)
    }

    /// An unlisted device Windows no longer wants anything of
    fn idle(&self, i: usize) -> bool {
        let p = &self.peers[i];
        !p.listed
            && p.handle.is_none()
            && !self.peer_leaves(i)
            && !self.connecting_to(i)
            && !self.accept_list.iter().any(|a| p.has(a))
    }
}

#[cfg(test)]
mod tests {
    use super::super::identities::tests::{IDENTITY, IRK, PRIVATE, add, another};
    use super::super::identities::{OP_ADD, OP_ENABLE};
    use super::super::tests::{PEER, Rig, Sinks, accept_list_create, connection_complete};
    use super::super::*;
    use super::*;

    fn device(n: u16) -> LeAddress {
        let [lo, hi] = n.to_le_bytes();
        LeAddress { kind: 1, addr: [lo, hi, 0, 0, 0xEE, 0xC0] }
    }

    fn report(address: LeAddress) -> Vec<u8> {
        [&[EVENT, 0x3E, 15, 2, 1, 0, address.kind], &address.addr[..], &[3, 2, 1, 6, 0xC6]].concat()
    }

    fn create_to(address: LeAddress) -> Vec<u8> {
        let mut p = vec![0u8; 25];
        p[5] = address.kind;
        p[6..12].copy_from_slice(&address.addr);
        cmd(OP_LE_CREATE, &p)
    }

    fn accept(address: LeAddress) -> Vec<u8> {
        cmd(OP_LE_ADD_ACCEPT, &[&[address.kind][..], &address.addr].concat())
    }

    /// Nothing listed, Windows sees all and scans
    fn all() -> Rig {
        let mut r = Rig::new(&[]);
        r.b.share_all(true);
        assert!(!r.guest(&cmd(OP_LE_SCAN_ENABLE, &[1, 0])));
        r
    }

    impl Rig {
        fn hears(&mut self, address: LeAddress) {
            self.b.advertising(&mut self.io, &report(address));
        }

        fn connected(&mut self, address: LeAddress, handle: u16) {
            assert_eq!(self.created_to(), address.addr);
            self.controller(&status_event(OP_LE_CREATE, 0));
            self.controller(&connection_complete(0, handle, &address.addr, 24));
            assert_eq!(self.b.link(handle).map(|i| self.b.peers[i].listed), Some(false));
        }
    }

    #[test]
    fn unlisted_devices_are_seen_only_when_all_are_shared() {
        for all in [false, true] {
            let mut r = Rig::new(&[PEER]);
            r.b.share_all(all);
            r.guest(&cmd(OP_LE_SCAN_ENABLE, &[1, 0]));
            r.hears(device(1));
            assert_eq!(r.io.adverts.len(), usize::from(all));
            r.guest(&create_to(device(1)));
            assert_eq!(r.io.phy.len(), usize::from(all));
        }
    }

    #[test]
    fn a_scan_gets_each_device_at_once_and_then_every_second() {
        let mut r = all();
        for _ in 0..5 {
            r.hears(device(1));
        }
        assert_eq!(r.io.adverts.len(), 1);
        r.advance(1000);
        r.hears(device(1));
        assert_eq!(r.io.adverts.len(), 2);
        // Not without a scan; a new one starts over
        r.guest(&cmd(OP_LE_SCAN_ENABLE, &[0, 0]));
        r.advance(1000);
        r.hears(device(1));
        assert_eq!(r.io.adverts.len(), 2);
        r.guest(&cmd(OP_LE_EXT_SCAN_ENABLE, &[1, 0, 0, 0, 0, 0]));
        r.hears(device(1));
        assert_eq!(r.io.adverts.len(), 3);
        r.guest(&cmd(OP_RESET, &[]));
        r.advance(1000);
        r.hears(device(1));
        assert_eq!(r.io.adverts.len(), 3);
    }

    /// 300 devices heard ten times a second: Windows gets its reports a
    /// second, and one that starts then is among them at once
    #[test]
    fn a_crowd_is_limited_and_new_devices_come_first() {
        let mut r = all();
        for tenth in 0..200 {
            for n in 0..300 {
                r.hears(device(n));
            }
            r.advance(100);
            if tenth == 99 {
                r.io.adverts.clear();
            }
        }
        let in_ten_seconds = r.io.adverts.len();
        assert!((450..=500).contains(&in_ten_seconds), "{in_ten_seconds}");
        r.io.adverts.clear();
        r.hears(device(1000));
        assert_eq!(r.io.adverts.len(), 1);
        assert!(r.b.nearby.heard.len() <= HEARD_MAX);
    }

    /// Changing addresses do not pile up
    #[test]
    fn what_was_heard_is_bounded() {
        let mut r = all();
        for n in 0..5000 {
            r.hears(device(n));
            r.advance(25);
        }
        assert_eq!(r.io.adverts.len(), 5000);
        assert!(r.b.nearby.heard.len() <= HEARD_MAX);
    }

    #[test]
    fn listed_peripherals_are_never_held_back() {
        let mut r = Rig::new(&[PEER]);
        r.b.share_all(true);
        r.guest(&cmd(OP_LE_SCAN_ENABLE, &[1, 0]));
        let listed = LeAddress { kind: 0, addr: r.raw(0) };
        for n in 0..100 {
            r.hears(device(n));
        }
        r.io.adverts.clear();
        for _ in 0..5 {
            r.hears(listed);
        }
        assert_eq!(r.io.adverts.len(), 5);
    }

    #[test]
    fn windows_connects_to_an_unlisted_device() {
        let mut r = all();
        r.hears(device(1));
        assert!(r.b.snapshot().is_empty());
        r.guest(&create_to(device(1)));
        r.connected(device(1), 0x40);
        // Shown while connected
        assert_eq!(r.b.snapshot().len(), 1);
        r.controller(&[EVENT, 5, 4, 0, 0x40, 0, 0x13]);
        assert!(r.b.snapshot().is_empty());
        // Back through the accept list
        r.guest(&accept(device(1)));
        r.guest(&accept_list_create());
        r.connected(device(1), 0x41);
    }

    /// Three links at most, as with listed ones
    #[test]
    fn the_link_limit_stays() {
        let mut r = all();
        for n in 0..3 {
            r.guest(&create_to(device(n)));
            r.connected(device(n), 0x40 + n);
        }
        r.guest(&create_to(device(3)));
        assert_eq!(r.told().last(), Some(&status_event(OP_LE_CREATE, 0x0C)));
    }

    #[test]
    fn this_hosts_devices_stay_hidden() {
        let mut r = all();
        let own = |text: &str| LeAddress { kind: 0, addr: address_bytes(text).unwrap() };
        let (headset, paired) = ("00:A2:D0:00:00:02", "00:A2:D0:00:00:03");
        r.b.set_host_devices(&HostDevices { audio: vec![headset.into()], paired: vec![paired.into()] });
        for address in [own(headset), own(paired)] {
            r.hears(address);
            assert!(r.io.adverts.is_empty());
            r.guest(&create_to(address));
            assert_eq!(r.told(), [status_event(OP_LE_CREATE, 0x0F)]);
            // On the accept list, nothing connects to it
            r.guest(&accept(address));
            r.guest(&accept_list_create());
            assert_eq!(r.told(), [status_event(OP_LE_CREATE, 0x02)]);
        }
        // Windows paired with that one too
        r.b.set_windows_devices(&[paired.to_owned()]);
        r.hears(own(paired));
        assert_eq!(r.io.adverts.len(), 1);
    }

    /// A paired device with another address, that Windows names by its
    /// identity
    #[test]
    fn an_unlisted_device_that_changes_its_address() {
        let mut r = all();
        r.guest(&cmd(OP_ADD, &add(IDENTITY, IRK)));
        r.guest(&cmd(OP_ENABLE, &[1]));
        r.primary(&cmd(OP_LE_SCAN_ENABLE, &[1, 0]));
        r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
        r.hears(PRIVATE);
        assert_eq!(&r.io.adverts[0][3..10], [&[2 | IDENTITY.kind][..], &IDENTITY.addr].concat());
        r.guest(&accept(IDENTITY));
        r.guest(&accept_list_create());
        r.io = Sinks::default();
        r.hears(another(1));
        r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
        r.connected(another(1), 0x40);
    }

    /// Places are used again, but not those Windows still wants something of
    #[test]
    fn places_for_unlisted_devices() {
        let mut r = all();
        r.guest(&create_to(device(0)));
        r.connected(device(0), 0x40);
        r.guest(&accept(device(1)));
        for n in 2..200 {
            r.guest(&create_to(device(n)));
            r.controller(&status_event(OP_LE_CREATE, 0));
            r.controller(&connection_complete(0x3E, 0, &[0; 6], 0));
        }
        assert_eq!(r.b.peers.len(), UNLISTED_MAX);
        assert!(r.b.link(0x40).is_some() && r.b.peer(&device(1).addr).is_some());
    }
}
