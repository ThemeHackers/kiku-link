//! What a keyboard or mouse did, as plain data: the types that the stack's
//! API, the HID engine, the input helper and Windows' side share.
//!
//! - [`Inject`], [`MouseButton`]: one input for Windows. `win-sys` sends it.
//! - [`InputKind`]: what a device's reports carry.
//! - [`InputSink`]: where decoded input goes, with its counters
//!   ([`HidCounters`]) and answers ([`Delivery`], [`SelfTest`]).
//! - [`VirtualKeyboard`]: a keyboard shown to Windows as a USB one.
//! - [`InputBridge`]: the devices shown to Windows as USB devices of their
//!   own, and what Windows sends them ([`ToDevice`]).
//! - [`DryRunSink`]: the sink that only counts, and [`DeliveryLog`], which
//!   every sink records its deliveries in.
//!
//! Never add here: a call into Windows, a report parser, or a dependency.
//! `bt-api` stays free of Windows crates only as long as this crate is.
//! Nothing here logs key codes or report contents: this is keyboard input.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A mouse button
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    /// Usually "Back"
    X1,
    /// Usually "Forward"
    X2,
}

/// One input event for Windows
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inject {
    /// A key by its PS/2 set 1 scan code; `extended` is the E0 prefix
    Key {
        scan: u16,
        extended: bool,
        up: bool,
    },
    /// A key by virtual key code (media and browser keys, Pause)
    VirtualKey {
        vk: u16,
        up: bool,
    },
    /// A relative pointer move in mouse units
    Move {
        dx: i32,
        dy: i32,
    },
    Button {
        button: MouseButton,
        up: bool,
    },
    /// Vertical wheel in `WHEEL_DELTA` units (120 = one notch, positive = away from the user)
    Wheel(i32),
    /// Horizontal wheel in `WHEEL_DELTA` units (positive = right)
    HWheel(i32),
}

/// What a device's reports carry (`hid_input::Decoder::kind`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputKind {
    /// Keys of the keyboard page
    pub keyboard: bool,
    /// Pointer motion or mouse buttons
    pub pointer: bool,
    /// A gamepad's or joystick's buttons and sticks
    pub game_controller: bool,
    /// A touchpad's, touchscreen's or pen's contacts
    pub touch: bool,
}

impl std::ops::BitOr for InputKind {
    type Output = InputKind;

    /// What two reports of one device carry together
    fn bitor(self, other: InputKind) -> InputKind {
        InputKind {
            keyboard: self.keyboard || other.keyboard,
            pointer: self.pointer || other.pointer,
            game_controller: self.game_controller || other.game_controller,
            touch: self.touch || other.touch,
        }
    }
}

impl std::fmt::Display for InputKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts = [
            (self.keyboard, "keys"),
            (self.pointer, "pointer"),
            (self.game_controller, "game controller"),
            (self.touch, "touch"),
        ];
        let parts: Vec<&str> = parts.into_iter().filter(|(on, _)| *on).map(|(_, name)| name).collect();
        if parts.is_empty() { f.write_str("no usable report") } else { f.write_str(&parts.join(", ")) }
    }
}

/// What the HID host did, for diagnostics (counts only)
#[derive(Debug, Default)]
pub struct HidCounters {
    /// Input reports received
    pub reports: AtomicU64,
    /// Reports dropped: no usable report descriptor yet
    pub undecoded: AtomicU64,
    /// Key, button, move and wheel events decoded from the reports
    pub events: AtomicU64,
    /// Events Windows took
    pub injected: AtomicU64,
    /// Events Windows refused (a window of higher privilege has the focus,
    /// or the secure desktop is shown)
    pub blocked: AtomicU64,
    /// Events that never reached Windows: no input helper was running, or
    /// pointer moves dropped while the helper fell behind
    pub dropped: AtomicU64,
    /// Connections refused: the device is not on the list
    pub refused: AtomicU64,
    /// Keyboard light reports sent to keyboards
    pub leds: AtomicU64,
    /// Passing input to Windows is on
    pub active: AtomicBool,
}

/// A keyboard Windows sees as a USB device, fed with the reports of a
/// Bluetooth one (developer mode). Dropping it unplugs the keyboard and
/// never blocks. Called on the stack's thread, though not always started
/// there: no call may wait.
pub trait VirtualKeyboard: Send {
    /// Windows reads the keyboard's reports; until then its input goes to
    /// the [`InputSink`]
    fn live(&self) -> bool;
    /// One input report, report ID first, as the Bluetooth keyboard sent it
    fn push_report(&self, report: &[u8]);
    /// The next output or feature report Windows sent (keyboard lights)
    fn take_output(&self) -> Option<Vec<u8>>;
}

/// Starts a [`VirtualKeyboard`] and has Windows attach it. None: it cannot
/// run on this PC (the log says why), and input stays with the
/// [`InputSink`].
pub type StartVirtualKeyboard = fn() -> Option<Box<dyn VirtualKeyboard>>;

/// A device's Device ID (SDP record, or PnP ID over LE). `source` 1:
/// `vendor` is a Bluetooth company id, 2: a USB vendor id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceId {
    pub source: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
}

impl DeviceId {
    /// The value of the PnP ID characteristic
    pub fn from_pnp(value: &[u8]) -> Option<DeviceId> {
        let &[source, v0, v1, p0, p1, n0, n1, ..] = value else { return None };
        let [vendor, product, version] = [[v0, v1], [p0, p1], [n0, n1]].map(u16::from_le_bytes);
        Some(DeviceId { source: source.into(), vendor, product, version })
    }
}

/// A report for a device, without its ID; `id` 0: its reports have none
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToDevice {
    Output {
        id: u8,
        data: Vec<u8>,
    },
    SetFeature {
        id: u8,
        data: Vec<u8>,
    },
    /// Answered with [`InputBridge::feature`]
    GetFeature {
        id: u8,
    },
}

/// The devices Windows sees as USB devices of their own, such as game
/// controllers (developer mode): what the stacks tell and ask it. `service`
/// tells a device's HID services apart (LE; 0 over classic). Called on the
/// stack's thread: no call waits.
pub trait InputBridge: std::fmt::Debug + Send + Sync {
    /// A stack starts: whatever the one before had connected is gone. `wake`
    /// is called, on any thread, when [`Self::take`] has something.
    fn start(&self, wake: Box<dyn Fn() + Send + Sync>);
    fn connected(&self, device: [u8; 6]);
    fn disconnected(&self, device: [u8; 6]);
    /// Its report descriptor: a stored one or the one just read, again if
    /// it is the same
    fn descriptor(&self, device: [u8; 6], service: u16, descriptor: &[u8]);
    /// Its Device ID; None: it has none. Nothing is shown before.
    fn identify(&self, device: [u8; 6], id: Option<DeviceId>);
    /// An input report, its ID first if it has IDs. True: Windows got it
    /// this way, and it must not go to the [`InputSink`].
    fn report(&self, device: [u8; 6], service: u16, report: &[u8]) -> bool;
    /// The next report for a device
    fn take(&self) -> Option<([u8; 6], u16, ToDevice)>;
    /// The feature report asked for, without its ID; None: it did not come
    fn feature(&self, device: [u8; 6], service: u16, id: u8, data: Option<&[u8]>);
}

/// When input of one device last reached Windows ([`InputSink::delivered`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delivery {
    pub at: Instant,
    /// Windows registered input in the injecting process's session since
    /// then (GetLastInputInfo): a hint, not a proof. None: not checked (no
    /// input goes to Windows, or the check is not available).
    pub windows_saw: Option<bool>,
}

/// Why [`InputSink::self_test`] failed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfTestFailure {
    /// No input helper took input within the wait
    HelperNotStarted,
    /// Windows did not take the test input
    Refused,
    /// The test input was not answered within the wait
    TimedOut,
}

/// What [`InputSink::self_test`] found
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfTest {
    /// Windows took the test input; `windows_saw` as in [`Delivery`]
    Passed {
        windows_saw: Option<bool>,
    },
    /// Nothing goes to Windows (dry run): nothing to test, passes
    NotTested,
    Failed(SelfTestFailure),
}

impl SelfTest {
    pub fn failed(&self) -> bool {
        matches!(self, SelfTest::Failed(_))
    }
}

/// The input every self-test injects: a relative pointer move by zero in
/// both directions. The pointer stays where it is, no key or button
/// changes and no window gets a key; Windows still handles it as mouse
/// input (the window under the pointer may get a mouse-move message).
pub const SELF_TEST_INPUT: Inject = Inject::Move { dx: 0, dy: 0 };

/// Devices remembered at most by a [`DeliveryLog`] (the list has 8)
const LOG_MAX: usize = 64;

#[derive(Debug, Clone, Copy)]
struct LogEntry {
    at: Instant,
    /// The tick count just before the injection, to compare with
    /// GetLastInputInfo later; None: not checked
    tick: Option<u32>,
    saw: Option<bool>,
}

/// When input of each device reached Windows: what the sinks record and
/// [`InputSink::delivered`] reads. A short lock, never a wait.
#[derive(Debug, Default)]
pub struct DeliveryLog {
    map: Mutex<HashMap<[u8; 6], LogEntry>>,
}

impl DeliveryLog {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<[u8; 6], LogEntry>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Input of `device` reached Windows now. `tick`: the tick count before
    /// it was injected, checked against Windows' last input later; `saw`:
    /// what is known of Windows' registration already (None: not checked)
    pub fn record(&self, device: [u8; 6], tick: Option<u32>, saw: Option<bool>) {
        let mut m = self.lock();
        if m.len() >= LOG_MAX && !m.contains_key(&device) {
            m.clear();
        }
        m.insert(device, LogEntry { at: Instant::now(), tick, saw });
    }

    /// Windows registered input after the last delivery of `device`
    pub fn saw(&self, device: &[u8; 6]) {
        if let Some(e) = self.lock().get_mut(device) {
            e.saw = Some(true);
        }
    }

    /// The last delivery of `device`; `check` tells from a tick count
    /// whether Windows registered input since then (asked until it does)
    pub fn get(&self, device: &[u8; 6], check: &dyn Fn(u32) -> Option<bool>) -> Option<Delivery> {
        let mut m = self.lock();
        let e = m.get_mut(device)?;
        if e.saw != Some(true)
            && let Some(tick) = e.tick
            && let Some(now) = check(tick)
        {
            e.saw = Some(now);
        }
        Some(Delivery { at: e.at, windows_saw: e.saw })
    }

    pub fn forget(&self, device: &[u8; 6]) {
        self.lock().remove(device);
    }
}

/// Takes the Windows inputs of the HID engine
pub trait InputSink: std::fmt::Debug + Send + Sync {
    /// `injects` in order, as one batch, decoded from a report of `from`
    /// (None: not the user's input, such as the key-ups of a release).
    /// Counts what Windows took (`injected`), refused (`blocked`) or what
    /// never got there (`dropped`) in `counters`, now or later. Must not
    /// block.
    fn pass(&self, from: Option<[u8; 6]>, injects: &[Inject], counters: &Arc<HidCounters>);

    /// Windows' Num, Caps and Scroll Lock state (a `hid_input::leds` mask);
    /// None: not known (nothing is sent to the keyboards then)
    fn lock_keys(&self) -> Option<u8>;

    /// The stack stopped: let go of anything still held that the key-ups
    /// already passed did not cover (the input helper's sink; the others
    /// pass every key-up themselves)
    fn release_all(&self) {}

    /// When input of `device` last reached Windows, as this sink defines
    /// it: `LocalSink` (input-helper) when `SendInput` inserted every input of a batch,
    /// [`DryRunSink`] when a batch was counted, the input helper's sink
    /// when the helper confirmed a batch with nothing refused. Only input
    /// passed with `from` set counts. None: never.
    fn delivered(&self, device: &[u8; 6]) -> Option<Delivery>;

    /// Passes [`SELF_TEST_INPUT`] to Windows the way device input goes,
    /// and says whether Windows took it. Blocks up to about `wait`; never
    /// call it on the BTstack thread.
    fn self_test(&self, wait: Duration) -> SelfTest;

    /// Input of `device` reached Windows by a path other than [`Self::pass`]
    /// (a virtual HID device Windows enumerates itself). Default: ignored.
    fn note_delivery(&self, _device: [u8; 6]) {}
}

/// Input counted only, never passed to Windows
#[derive(Debug, Default)]
pub struct DryRunSink {
    log: DeliveryLog,
}

impl InputSink for DryRunSink {
    fn pass(&self, from: Option<[u8; 6]>, injects: &[Inject], _counters: &Arc<HidCounters>) {
        if let Some(device) = from.filter(|_| !injects.is_empty()) {
            self.log.record(device, None, None);
        }
    }

    fn lock_keys(&self) -> Option<u8> {
        None
    }

    fn delivered(&self, device: &[u8; 6]) -> Option<Delivery> {
        self.log.get(device, &|_| None)
    }

    fn self_test(&self, _wait: Duration) -> SelfTest {
        SelfTest::NotTested
    }

    fn note_delivery(&self, device: [u8; 6]) {
        self.log.record(device, None, None);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    const A: [u8; 6] = [0, 0x11, 0x22, 0x33, 0x44, 0x55];
    const B: [u8; 6] = [0, 0x11, 0x22, 0x33, 0x44, 0x66];

    fn key() -> Inject {
        Inject::Key { scan: 0x1E, extended: false, up: false }
    }

    #[test]
    fn dry_run_counts_nothing_and_knows_no_lights() {
        let c = Arc::new(HidCounters::default());
        let sink = DryRunSink::default();
        sink.pass(Some(A), &[key()], &c);
        assert_eq!(c.injected.load(Ordering::Relaxed) + c.blocked.load(Ordering::Relaxed), 0);
        assert_eq!(sink.lock_keys(), None);
        assert_eq!(sink.self_test(Duration::ZERO), SelfTest::NotTested);
    }

    /// Dry run: a counted batch from a device is its delivery; releases
    /// (no device) and empty batches are not
    #[test]
    fn dry_run_delivery_is_per_device() {
        let c = Arc::new(HidCounters::default());
        let sink = DryRunSink::default();
        sink.pass(None, &[key()], &c);
        sink.pass(Some(B), &[], &c);
        assert_eq!(sink.delivered(&A), None);
        assert_eq!(sink.delivered(&B), None);
        sink.pass(Some(A), &[key()], &c);
        assert_eq!(sink.delivered(&A).unwrap().windows_saw, None);
        assert_eq!(sink.delivered(&B), None);
    }

    #[test]
    fn the_log_is_bounded() {
        let log = DeliveryLog::default();
        let dev = |n: u8| [n, 0, 0, 0, 0, 0];
        for n in 0..=LOG_MAX as u8 {
            log.record(dev(n), None, None);
        }
        assert!(log.get(&dev(LOG_MAX as u8), &|_| None).is_some());
        assert!(log.lock().len() <= LOG_MAX);
        log.saw(&dev(LOG_MAX as u8));
        assert_eq!(log.get(&dev(LOG_MAX as u8), &|_| None).unwrap().windows_saw, Some(true));
        log.forget(&dev(LOG_MAX as u8));
        assert!(log.get(&dev(LOG_MAX as u8), &|_| None).is_none());
    }
}
