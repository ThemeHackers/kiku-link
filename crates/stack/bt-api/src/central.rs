//! The PC as an LE central of LE Audio devices: the role [`LeCentral`], why
//! a connection failed, and the parameters a link starts with.

#[cfg(doc)]
use crate::GattClient;
use std::time::Duration;

use crate::le::{LeAddr, LeDeviceId, LeScanResult};

/// [`LeCentral::le_connect_within`]: the link did not come up
pub const LE_NO_LINK: &str = "no answer at that address";
/// [`LeCentral::le_connect_within`]: the link went down (or SM timed out)
/// while the stored key secured it: the bond is fine, another try may do
pub const LE_SECURING_CUT: &str = "the link went down while it was being secured";
/// [`LeCentral::le_connect_with_keys`]: the device wanted a new pairing (or
/// refused the stored key), which that connection does not do
pub const LE_PAIRING_NOT_ASKED: &str = "the device wanted to pair, which was not asked for";
/// [`LeCentral::le_connect`]: the device turned the pairing down (and may
/// have closed the link), with its SMP reason after it: it keeps a pairing
/// of its own until it is put in pairing mode or reset
pub const LE_PAIRING_REFUSED: &str = "the device refused pairing";
/// [`LeCentral::le_connect`]: the stack sets up one LE connection at a time
pub const LE_CONNECT_BUSY: &str = "another LE connection is being set up";
/// [`LeCentral::le_connect`]: the link went down before it was secured or
/// ready, with the HCI reason after it ("(0x3e)")
pub const LE_LINK_DOWN: &str = "the link went down during setup";
/// [`LeCentral::le_connect`]: nothing ended the attempt before its timeout
pub const LE_CONNECT_TIMED_OUT: &str = "no answer (timeout)";

/// The parameters a link starts with
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeLinkParams {
    /// Connection interval, 1.25 ms units
    pub interval: u16,
    /// Connection events the peripheral may skip
    pub latency: u16,
    /// Supervision timeout, 10 ms units
    pub supervision_timeout: u16,
}

/// LE Audio devices as the PC's central sees them: finding them, connecting
/// and pairing, their links, sets and volume. What works on any connected LE
/// device is in [`GattClient`].
///
/// Err of the connects is why, for the log; it is or starts with one of the
/// constants here ([`LE_NO_LINK`] ...) where a caller tells the causes apart.
pub trait LeCentral: Send + Sync {
    /// LE Audio usable: configured, the LE core initialized and HCI working
    fn le_ready(&self) -> bool;

    /// Scans until `addr` is seen (to learn its address type and name).
    /// `addr` may be an identity address or an RPA of a bonded device: an
    /// advertiser whose RPA resolves to the same identity matches too, and
    /// the result's `addr` is the address it advertises now (connect with
    /// that). None on timeout / cancel.
    fn le_find(&self, addr: [u8; 6], timeout: Duration) -> Option<LeScanResult>;

    /// [`LeCentral::le_find`] for the first of several devices to show up (the
    /// members of a coordinated set: whichever earbud is out of its case):
    /// its index in `addrs` and what was found. None on timeout / cancel or
    /// when `addrs` is empty.
    fn le_find_any(&self, addrs: &[[u8; 6]], timeout: Duration) -> Option<(usize, LeScanResult)>;

    /// [`LeCentral::le_find_any`] after a connection got no answer: at first
    /// only an advertiser at another address than `avoid` counts (another
    /// advertising set of the device, or the other earbud). After that the
    /// addresses of `avoid` count again.
    fn le_find_any_avoiding(
        &self,
        addrs: &[[u8; 6]],
        avoid: &[[u8; 6]],
        timeout: Duration,
    ) -> Option<(usize, LeScanResult)>;

    /// [`LeCentral::le_find_any`] with a scan that leaves the radio to a
    /// running stream most of the time (a short window every 200 ms): the
    /// other earbud of a set looked for while one plays
    fn le_find_any_quietly(&self, addrs: &[[u8; 6]], timeout: Duration) -> Option<(usize, LeScanResult)>;

    /// Watches, with the quiet scan, for one of `addrs` (bonded LE Audio
    /// devices) that asks to connect again: a targeted announcement or
    /// advertising directed at the PC ([`LeScanResult::asks_to_connect`]).
    /// Headphones that only advertise (in use with a phone, or in their
    /// case) do not count. Ends early once `stop` is true. Not a user
    /// operation: a cancel left by a stop stays.
    fn le_watch_returning(
        &self,
        addrs: &[[u8; 6]],
        timeout: Duration,
        stop: &dyn Fn() -> bool,
    ) -> Option<(usize, LeScanResult)>;

    /// Connects, pairs / encrypts, discovers GATT and reads what LE Audio
    /// needs. An already connected device returns at once. `addr` may be an
    /// RPA or the identity of a bonded device: the id is the same for both.
    fn le_connect(&self, addr: LeAddr, name: &str, timeout: Duration) -> Result<LeDeviceId, String>;

    /// [`LeCentral::le_connect`] that gives up ([`LE_NO_LINK`]) when the link
    /// is not up after `link`: the private address of an earbud seen a moment
    /// ago may be gone already (a WF-1000XM6 gave no answer for 30 s). To be
    /// looked for again then.
    fn le_connect_within(
        &self,
        addr: LeAddr,
        name: &str,
        link: Duration,
        timeout: Duration,
    ) -> Result<LeDeviceId, String>;

    /// [`LeCentral::le_connect`] that only secures the link (pairing if
    /// needed) and discovers the services: no PACS / ASCS reads, and the
    /// profiles (VCP, CSIP, ...) leave the device alone. A few seconds; for
    /// GATT work of its own (the Auracast assistant).
    fn le_connect_bare(&self, addr: LeAddr, name: &str, timeout: Duration) -> Result<LeDeviceId, String>;

    /// [`LeCentral::le_connect_bare`] with the keys stored for the device
    /// only: never a pairing, never a bond created or deleted. Fails with
    /// [`LE_PAIRING_NOT_ASKED`] when the device wants to pair. For a look at
    /// the services of a device whose LE keys came from its classic pairing
    /// (issue #814).
    fn le_connect_with_keys(&self, addr: LeAddr, timeout: Duration) -> Result<LeDeviceId, String>;

    /// Disconnects every LE device (waits up to 3 s)
    fn le_disconnect_all(&self);

    /// The LE operation in progress is being cancelled (stop, a new connect)
    fn le_cancelled(&self) -> bool;

    /// Asks the LE link of `device` for a connection interval of `interval`
    /// (1.25 ms units, 6..=3200), no peripheral latency and a supervision
    /// timeout of `timeout` (10 ms units): a link kept beside a broadcast
    /// with few events. Err: the HCI status (0x02: not connected).
    fn le_set_link_interval(&self, device: LeDeviceId, interval: u16, timeout: u16) -> Result<(), u8>;

    /// Why the LE link of `device` went down (the HCI reason of its last
    /// disconnection), while it is down; None while it is up
    fn le_down_reason(&self, device: LeDeviceId) -> Option<u8>;

    /// The connection interval of the LE link of `device` (1.25 ms units)
    fn le_link_interval(&self, device: LeDeviceId) -> Option<u16>;

    /// The coordinated sets the stack knows: (the set's
    /// [`LeScanResult::set_id`], the identity addresses of its bonded and
    /// connected members). Empty without LE Audio.
    fn le_known_sets(&self) -> Vec<(u32, Vec<[u8; 6]>)>;

    /// The volume of the connected LE Audio headphones (or the hearing aids
    /// that stream), 0-127, None while unknown; any thread
    fn le_remote_volume(&self) -> Option<u8>;

    /// Sets the volume (0-127) of the devices [`LeCentral::le_remote_volume`]
    /// is of; false when they have none to set. Any thread.
    fn le_request_volume(&self, level: u8) -> bool;
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const EARBUD: LeAddr = LeAddr { addr: [0xC0; 6], addr_type: LeAddr::RANDOM };

    /// A host with no stack behind it: one earbud around, which refuses to
    /// pair until it was asked twice
    #[derive(Default)]
    struct Fake {
        asked: Mutex<u32>,
        connected: Mutex<bool>,
        volume: Mutex<Option<u8>>,
    }

    impl LeCentral for Fake {
        fn le_ready(&self) -> bool {
            true
        }

        fn le_find(&self, addr: [u8; 6], _: Duration) -> Option<LeScanResult> {
            (addr == EARBUD.addr).then(|| LeScanResult { addr: EARBUD, connectable: true, ..Default::default() })
        }

        fn le_find_any(&self, addrs: &[[u8; 6]], timeout: Duration) -> Option<(usize, LeScanResult)> {
            addrs.iter().enumerate().find_map(|(i, a)| Some((i, self.le_find(*a, timeout)?)))
        }

        fn le_find_any_avoiding(
            &self,
            addrs: &[[u8; 6]],
            _: &[[u8; 6]],
            timeout: Duration,
        ) -> Option<(usize, LeScanResult)> {
            self.le_find_any(addrs, timeout)
        }

        fn le_find_any_quietly(&self, addrs: &[[u8; 6]], timeout: Duration) -> Option<(usize, LeScanResult)> {
            self.le_find_any(addrs, timeout)
        }

        fn le_watch_returning(
            &self,
            addrs: &[[u8; 6]],
            timeout: Duration,
            stop: &dyn Fn() -> bool,
        ) -> Option<(usize, LeScanResult)> {
            if stop() { None } else { self.le_find_any(addrs, timeout) }
        }

        fn le_connect(&self, addr: LeAddr, _: &str, _: Duration) -> Result<LeDeviceId, String> {
            let mut asked = self.asked.lock().unwrap();
            *asked += 1;
            if addr != EARBUD {
                return Err(LE_NO_LINK.into());
            }
            if *asked < 2 {
                return Err(format!("{LE_PAIRING_REFUSED} (reason 0x05)"));
            }
            *self.connected.lock().unwrap() = true;
            *self.volume.lock().unwrap() = Some(64);
            Ok(LeDeviceId(0))
        }

        fn le_connect_within(
            &self,
            addr: LeAddr,
            name: &str,
            _: Duration,
            timeout: Duration,
        ) -> Result<LeDeviceId, String> {
            self.le_connect(addr, name, timeout)
        }

        fn le_connect_bare(&self, addr: LeAddr, name: &str, timeout: Duration) -> Result<LeDeviceId, String> {
            self.le_connect(addr, name, timeout)
        }

        fn le_connect_with_keys(&self, _: LeAddr, _: Duration) -> Result<LeDeviceId, String> {
            Err(LE_PAIRING_NOT_ASKED.into())
        }

        fn le_disconnect_all(&self) {
            *self.connected.lock().unwrap() = false;
            *self.volume.lock().unwrap() = None;
        }

        fn le_cancelled(&self) -> bool {
            false
        }

        fn le_set_link_interval(&self, _: LeDeviceId, _: u16, _: u16) -> Result<(), u8> {
            if *self.connected.lock().unwrap() { Ok(()) } else { Err(0x02) }
        }

        fn le_down_reason(&self, _: LeDeviceId) -> Option<u8> {
            (!*self.connected.lock().unwrap()).then_some(0x16)
        }

        fn le_link_interval(&self, _: LeDeviceId) -> Option<u16> {
            self.connected.lock().unwrap().then_some(24)
        }

        fn le_known_sets(&self) -> Vec<(u32, Vec<[u8; 6]>)> {
            Vec::new()
        }

        fn le_remote_volume(&self) -> Option<u8> {
            *self.volume.lock().unwrap()
        }

        fn le_request_volume(&self, level: u8) -> bool {
            self.volume.lock().unwrap().as_mut().map(|v| *v = level).is_some()
        }
    }

    #[test]
    fn an_earbud_connects_over_a_host_without_a_stack() {
        let host: &dyn LeCentral = &Fake::default();
        let wait = Duration::from_secs(1);
        assert!(!host.le_request_volume(10));
        let (i, found) = host.le_find_any(&[[1; 6], EARBUD.addr], wait).unwrap();
        assert_eq!((i, found.addr), (1, EARBUD));
        assert!(host.le_connect(found.addr, "", wait).unwrap_err().starts_with(LE_PAIRING_REFUSED));
        let id = host.le_connect(found.addr, "", wait).unwrap();
        assert_eq!(host.le_down_reason(id), None);
        assert!(host.le_request_volume(10));
        assert_eq!(host.le_remote_volume(), Some(10));
        host.le_disconnect_all();
        assert_eq!(host.le_down_reason(id), Some(0x16));
    }
}
