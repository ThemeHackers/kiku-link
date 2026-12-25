//! Keyboards and mice (the HID host; experimental, developer mode): the role
//! [`Hid`] and its events. What a device types is never logged nor kept
//! here.

use std::sync::Arc;

use hid_types::InputKind;
pub use hid_types::{HidCounters, InputSink};

use crate::le::LeAddr;

/// A keyboard or mouse connected or went away
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HidEvent {
    Connected([u8; 6]),
    Disconnected([u8; 6]),
    /// [`Hid::hid_connect`] did not get its channels (HCI or
    /// L2CAP status)
    ConnectFailed([u8; 6], u8),
    /// A device connected and is ready for input: its report descriptor is
    /// read (or known from before) and, over LE, its input reports are
    /// subscribed to. `kind` from the descriptor; all false when none is
    /// usable. Sent once per connection.
    Ready([u8; 6], InputKind),
    /// Pairing the device the user adds: the user types this number on it
    /// ([`Hid::hid_pairing_begin`])
    Passkey([u8; 6], Passkey),
    /// That pairing ended (done, failed or timed out): the number goes away
    PasskeyDone([u8; 6]),
    /// An LE device listed with a resolvable private address told its
    /// identity address when it paired: listed with the identity from now on
    /// (the stack's list is changed already), so that it is found again
    /// once its private address changes
    Identity {
        listed: LeAddr,
        identity: LeAddr,
    },
}

/// A passkey to show: six digits. Its Debug form hides it, so that a log
/// of a whole event never holds it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Passkey(u32);

impl Passkey {
    pub fn new(value: u32) -> Passkey {
        Passkey(value % 1_000_000)
    }

    /// A fresh one (legacy pairing's PIN, which BlueCaster chooses)
    pub fn random() -> Passkey {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        Passkey::new((h.finish() % 1_000_000) as u32)
    }

    /// The six digits, leading zeros included
    pub fn digits(&self) -> String {
        format!("{:06}", self.0)
    }
}

impl std::fmt::Debug for Passkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Passkey(hidden)")
    }
}

/// Snapshot of HID report latency & interval profiler counters.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HidProfilerSnapshot {
    pub reports: u64,
    pub rate_hz: f32,
    pub avg_ms: f32,
    pub p99_ms: f32,
    pub max_ms: f32,
    /// Buckets: [<= 10 ms, 10..=20 ms, 20..=40 ms, > 40 ms].
    pub buckets: [u64; 4],
}

/// The HID host (experimental, developer mode): keyboards and mice, classic
/// and LE, whose input goes to Windows. Only the devices on the list may
/// connect.
pub trait Hid: Send + Sync {
    /// The stack was started with the HID host
    fn hid_enabled(&self) -> bool;

    /// Where the HID host's input goes: what reached Windows from which
    /// device, and the self-test. None without the HID host.
    fn hid_sink(&self) -> Option<Arc<dyn InputSink>>;

    /// What the HID host did so far (counts only)
    fn hid_counters(&self) -> &Arc<HidCounters>;

    /// The keyboards and mice that may connect from now on, classic and LE;
    /// the links of the others are closed (empty lists close all). LE ones
    /// are connected in the background whenever they advertise.
    fn hid_set_devices(&self, devices: Vec<[u8; 6]>, le_devices: Vec<LeAddr>);

    /// The stack can connect LE keyboards and mice: its LE core runs, HCI
    /// works and the adapter has LE. False for a while after the start.
    fn hid_le_ready(&self) -> bool;

    /// The adapter turned out to have no Bluetooth LE (known once HCI
    /// works)
    fn hid_le_unavailable(&self) -> bool;

    /// Connects an LE keyboard or mouse on the list (pairing it first if
    /// needed): in the background, as soon as it advertises; a device that
    /// refused pairing before is tried again. [`HidEvent`] tells when it is
    /// connected. Err: the HCI status, 0xFF when the stack did not answer.
    fn hid_le_connect(&self, addr: LeAddr) -> Result<(), u8>;

    /// Opens the HID channels to a device on the list (pairing it first if
    /// needed). [`HidEvent`] tells how it went. Err: the HCI or L2CAP
    /// status, 0xFF when the stack did not answer.
    fn hid_connect(&self, addr: [u8; 6]) -> Result<(), u8>;

    /// Shows the connected classic keyboard `addr` to Windows as a virtual
    /// USB keyboard (developer mode; None: none). Only for a model the USB
    /// side serves.
    fn hid_virtual_keyboard(&self, addr: Option<[u8; 6]>);

    /// The user adds the keyboard or mouse `addr`: until
    /// [`Hid::hid_pairing_end`], its pairing may show a number the user
    /// types on it ([`HidEvent::Passkey`]). Every other device pairs as
    /// before. Returns the window's generation for hid_pairing_end.
    fn hid_pairing_begin(&self, addr: [u8; 6], le: bool) -> u32;

    /// Ends the pairing window of `addr` (with `generation`: only that one)
    fn hid_pairing_end(&self, addr: [u8; 6], generation: Option<u32>);

    /// Live HID latency & interval profiler metrics.
    fn hid_profiler(&self) -> HidProfilerSnapshot {
        HidProfilerSnapshot::default()
    }

    /// Resets HID latency profiler counters.
    fn hid_profiler_reset(&self) {}

    /// Active LE HID connection interval in milliseconds, if connected and known.
    fn hid_le_interval_ms(&self) -> Option<f32> {
        None
    }

    /// Requests a connection interval update (e.g. `0x0006` = 7.5 ms) on connected LE HID.
    fn hid_request_le_interval(&self, _addr: Option<[u8; 6]>, _interval: u16) -> Result<usize, u8> {
        Err(0x0C)
    }

    /// The keyboards and mice connected now
    fn hid_connected(&self) -> Vec<[u8; 6]>;
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use hid_types::DryRunSink;

    use super::*;

    /// A host with no stack behind it: a listed device connects at once
    struct Fake {
        counters: Arc<HidCounters>,
        listed: Mutex<Vec<[u8; 6]>>,
        connected: Mutex<Vec<[u8; 6]>>,
        events: std::sync::mpsc::Sender<HidEvent>,
    }

    impl Hid for Fake {
        fn hid_enabled(&self) -> bool {
            true
        }

        fn hid_sink(&self) -> Option<Arc<dyn InputSink>> {
            Some(Arc::new(DryRunSink::default()))
        }

        fn hid_counters(&self) -> &Arc<HidCounters> {
            &self.counters
        }

        fn hid_set_devices(&self, devices: Vec<[u8; 6]>, _: Vec<LeAddr>) {
            self.connected.lock().unwrap().retain(|a| devices.contains(a));
            *self.listed.lock().unwrap() = devices;
        }

        fn hid_le_ready(&self) -> bool {
            false
        }

        fn hid_le_unavailable(&self) -> bool {
            true
        }

        fn hid_le_connect(&self, _: LeAddr) -> Result<(), u8> {
            Err(0xFF)
        }

        fn hid_connect(&self, addr: [u8; 6]) -> Result<(), u8> {
            if !self.listed.lock().unwrap().contains(&addr) {
                return Err(0x0D);
            }
            self.connected.lock().unwrap().push(addr);
            let _ = self.events.send(HidEvent::Connected(addr));
            Ok(())
        }

        fn hid_virtual_keyboard(&self, _: Option<[u8; 6]>) {}

        fn hid_pairing_begin(&self, addr: [u8; 6], _: bool) -> u32 {
            let _ = self.events.send(HidEvent::Passkey(addr, Passkey::new(12)));
            1
        }

        fn hid_pairing_end(&self, addr: [u8; 6], _: Option<u32>) {
            let _ = self.events.send(HidEvent::PasskeyDone(addr));
        }

        fn hid_connected(&self) -> Vec<[u8; 6]> {
            self.connected.lock().unwrap().clone()
        }
    }

    #[test]
    fn a_keyboard_connects_over_a_host_without_a_stack() {
        const KEYBOARD: [u8; 6] = [1; 6];
        let (events, got) = std::sync::mpsc::channel();
        let fake = Fake { counters: Arc::default(), listed: Mutex::default(), connected: Mutex::default(), events };
        let host: &dyn Hid = &fake;
        // Not on the list: refused
        assert!(host.hid_connect(KEYBOARD).is_err());
        host.hid_set_devices(vec![KEYBOARD], Vec::new());
        let window = host.hid_pairing_begin(KEYBOARD, false);
        let Ok(HidEvent::Passkey(KEYBOARD, passkey)) = got.recv() else { panic!("no passkey") };
        assert_eq!(passkey.digits(), "000012");
        assert!(!format!("{passkey:?}").contains("12"));
        assert_eq!(host.hid_connect(KEYBOARD), Ok(()));
        host.hid_pairing_end(KEYBOARD, Some(window));
        assert_eq!(got.recv(), Ok(HidEvent::Connected(KEYBOARD)));
        assert_eq!(got.recv(), Ok(HidEvent::PasskeyDone(KEYBOARD)));
        assert_eq!(host.hid_connected(), [KEYBOARD]);
        host.hid_set_devices(Vec::new(), Vec::new());
        assert!(host.hid_connected().is_empty());
    }
}
