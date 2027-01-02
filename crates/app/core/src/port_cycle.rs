//! Replug recovery without administrator rights: an adapter on BlueCaster's
//! own driver that stopped answering has its USB port reset through the
//! driver, which Windows handles as unplugging the adapter and plugging it
//! in again. It needs no user: it also works in the service while nobody is
//! signed in.
//!
//! Used after a start of the stack failed in a way a replug may end
//! ([`after_failed_start`], by the core's own stack and by a child process
//! with a second adapter), and by a repair the user asks for ([`recover`]).
//! The stack is closed in both cases, which the driver needs: it takes one
//! open at a time. On WinUSB nothing here runs: there only the elevated
//! helper can reset a port.
//!
//! Never logged: which adapter it was. Its instance ID often ends in the
//! adapter's Bluetooth address.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use bt_api::InitFailure;
use hci_transport::usb_link::cycle;
use hci_transport::{LinkMethod, TransportConfig};
use os_api::Adapters;
use os_api::adapters::AdapterEvent;

/// The adapter leaves within this (20 to 240 ms were seen in the test VM)
const GONE_WAIT: Duration = Duration::from_secs(3);
/// It is back within this, counted from the reset
const BACK_WAIT: Duration = Duration::from_secs(10);
/// How often the device list is looked at beside the notifications
const POLL: Duration = Duration::from_millis(100);
/// The least time between two resets of an adapter after failed starts: one
/// that hangs again at once would otherwise be reset at every arrival
const AGAIN: Duration = Duration::from_secs(300);

/// How a reset went
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The adapter left and is back on the driver
    Back,
    /// The driver did not do it (or the adapter could not be opened)
    Refused,
    /// The driver took the request, but the adapter stayed
    Stayed,
    /// The adapter left and did not come back in time
    Lost,
    /// Given up on `stop`'s word
    Stopped,
}

/// Failures whose advice is to unplug the adapter and plug it in again
pub(crate) fn replug_may_help(failure: InitFailure) -> bool {
    match failure {
        InitFailure::NoAnswer | InitFailure::NeedsReplug | InitFailure::FirmwareFailed => true,
        InitFailure::Failed
        | InitFailure::Timeout
        | InitFailure::Busy
        | InitFailure::FirmwareMissing
        | InitFailure::NotSupported => false,
    }
}

/// The transport reaches its adapter through BlueCaster's own driver
pub(crate) fn on_own_driver(transport: &TransportConfig) -> bool {
    match transport {
        TransportConfig::Usb(sel) => sel.link == LinkMethod::Driver,
        TransportConfig::SharedRadio { link, .. } => *link == LinkMethod::Driver,
        _ => false,
    }
}

/// When each adapter (instance ID, in capitals) was last reset after a
/// failed start
#[derive(Default)]
struct Turns(BTreeMap<String, Instant>);

impl Turns {
    /// Whether the adapter may be reset now; if so, this is its turn
    fn take(&mut self, instance_id: &str, now: Instant) -> bool {
        self.0.retain(|_, last| now.saturating_duration_since(*last) < AGAIN);
        let id = instance_id.to_ascii_uppercase();
        if self.0.contains_key(&id) {
            return false;
        }
        self.0.insert(id, now);
        true
    }
}

static TURNS: Mutex<Turns> = Mutex::new(Turns(BTreeMap::new()));

/// A start of the stack on the adapter it opened last failed with `failure`,
/// and its transport is closed. True: the adapter was reset and is back, so
/// one more start is worth it. `own_driver`: [`on_own_driver`] of that
/// start; `stop`: ends the wait.
pub(crate) fn after_failed_start(failure: InitFailure, own_driver: bool, stop: &dyn Fn() -> bool) -> bool {
    if !own_driver || !replug_may_help(failure) || stop() {
        return false;
    }
    let Some(id) = hci_transport::usb::last_opened_instance() else { return false };
    if !TURNS.lock().unwrap_or_else(|e| e.into_inner()).take(&id, Instant::now()) {
        tracing::info!("adapter: not reset again, its USB port was reset less than {} s ago", AGAIN.as_secs());
        return false;
    }
    tracing::warn!("adapter: the start failed ({failure:?}), resetting its USB port through BlueCaster's own driver");
    recover(&id, stop) == Outcome::Back
}

/// Resets the USB port of the adapter `instance_id`, which is on
/// BlueCaster's own driver and which nothing has open, and waits until it is
/// back
pub fn recover(instance_id: &str, stop: &dyn Fn() -> bool) -> Outcome {
    // Nothing opens it to read its address meanwhile (#786)
    let _opening = crate::adapter::opening();
    let started = Instant::now();
    let ways = Ways {
        reset: &|| cycle::cycle_own_driver(instance_id),
        listed: &|| cycle::own_driver_lists(instance_id),
        stop,
        gone_wait: GONE_WAIT,
        back_wait: BACK_WAIT,
    };
    let outcome = reset_and_wait(crate::os_hooks::os(), instance_id, &ways);
    let ms = started.elapsed().as_millis();
    match outcome {
        Outcome::Back => tracing::info!("adapter: USB port reset, the adapter is back after {ms} ms"),
        o => tracing::warn!("adapter: the USB port reset did not help ({o:?}, {ms} ms)"),
    }
    outcome
}

/// What [`reset_and_wait`] works with
struct Ways<'a> {
    reset: &'a dyn Fn() -> Result<(), String>,
    /// The adapter is there and the driver runs it
    listed: &'a dyn Fn() -> bool,
    stop: &'a dyn Fn() -> bool,
    gone_wait: Duration,
    back_wait: Duration,
}

/// Follows the adapter from the reset until it is back. The notifications
/// and the device list each have to tell of its leaving before they are
/// believed about its return: the list may show the old device for a moment
/// after the notification of its removal.
#[derive(Debug, Default)]
struct Comeback {
    left: bool,
    unlisted: bool,
}

impl Comeback {
    /// A notification of this adapter; true: it is back
    fn notified(&mut self, event: &AdapterEvent) -> bool {
        if !event.arrived {
            self.left = true;
        }
        // Only the driver's own arrival: the USB device's comes before the
        // driver runs
        event.arrived && event.bound && self.gone()
    }

    /// A look at the list; true: it is back
    fn looked(&mut self, listed: bool) -> bool {
        self.unlisted |= !listed;
        listed && self.unlisted
    }

    fn gone(&self) -> bool {
        self.left || self.unlisted
    }
}

fn reset_and_wait(os: &dyn Adapters, instance_id: &str, ways: &Ways) -> Outcome {
    // Watched from before the reset, so that no notification is missed. The
    // sender kept here keeps the channel open on a system without them.
    let (tx, events) = mpsc::channel();
    let to_wait = tx.clone();
    let _watch = os
        .watch_adapters(Box::new(move |e| {
            let _ = to_wait.send(e);
        }))
        .inspect_err(|e| tracing::debug!("adapter: no notifications while its port is reset: {e}"))
        .ok()
        .flatten();
    if let Err(e) = (ways.reset)() {
        tracing::warn!("adapter: the USB port was not reset: {e}");
        return Outcome::Refused;
    }
    let start = Instant::now();
    let mut comeback = Comeback::default();
    loop {
        let back = match events.recv_timeout(POLL) {
            Ok(e) => e.instance_id.eq_ignore_ascii_case(instance_id) && comeback.notified(&e),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => comeback.looked((ways.listed)()),
        };
        if back {
            return Outcome::Back;
        }
        if (ways.stop)() {
            return Outcome::Stopped;
        }
        if !comeback.gone() && start.elapsed() >= ways.gone_wait {
            return Outcome::Stayed;
        }
        if start.elapsed() >= ways.back_wait {
            return Outcome::Lost;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    use hci_transport::UsbSelector;
    use os_api::fake::FakeOs;

    const ADAPTER: &str = r"USB\VID_0BDA&PID_8771\1";

    fn event(arrived: bool, bound: bool, id: &str) -> AdapterEvent {
        AdapterEvent { arrived, bound, system_driver: false, instance_id: id.into() }
    }

    /// `reset` and `listed` with short waits, never stopped
    fn run(os: &FakeOs, reset: &dyn Fn() -> Result<(), String>, listed: &dyn Fn() -> bool) -> Outcome {
        let ways = Ways {
            reset,
            listed,
            stop: &|| false,
            gone_wait: Duration::from_millis(400),
            back_wait: Duration::from_millis(1200),
        };
        let outcome = reset_and_wait(os, ADAPTER, &ways);
        assert_eq!(os.adapter_watches(), 0);
        outcome
    }

    #[test]
    fn only_failures_a_replug_may_end_and_only_on_the_own_driver() {
        for f in [InitFailure::NoAnswer, InitFailure::NeedsReplug, InitFailure::FirmwareFailed] {
            assert!(replug_may_help(f), "{f:?}");
            // WinUSB: as before, nothing is reset
            assert!(!after_failed_start(f, false, &|| false));
            // The user stopped it meanwhile
            assert!(!after_failed_start(f, true, &|| true));
        }
        for f in [
            InitFailure::Failed,
            InitFailure::Timeout,
            InitFailure::Busy,
            InitFailure::FirmwareMissing,
            InitFailure::NotSupported,
        ] {
            assert!(!after_failed_start(f, true, &|| false), "{f:?}");
        }
    }

    #[test]
    fn the_link_of_the_transport_decides() {
        let usb = |link| TransportConfig::Usb(UsbSelector { link, ..Default::default() });
        let shared = |link| TransportConfig::SharedRadio {
            adapter: "8087:0032".into(),
            peers: Vec::new(),
            all: false,
            voice: false,
            link,
        };
        assert!(on_own_driver(&usb(LinkMethod::Driver)));
        assert!(!on_own_driver(&usb(LinkMethod::WinUsb)));
        assert!(on_own_driver(&shared(LinkMethod::Driver)));
        assert!(!on_own_driver(&shared(LinkMethod::WinUsb)));
        assert!(!on_own_driver(&TransportConfig::Tcp("127.0.0.1:1".into())));
    }

    #[test]
    fn an_adapter_that_hangs_again_waits_for_its_next_turn() {
        let t = Instant::now();
        let mut turns = Turns::default();
        assert!(turns.take(ADAPTER, t));
        assert!(!turns.take(&ADAPTER.to_lowercase(), t + AGAIN - POLL));
        // Another adapter has its own
        assert!(turns.take(r"USB\VID_0A12&PID_0001\2", t + POLL));
        assert!(turns.take(ADAPTER, t + AGAIN));
    }

    #[test]
    fn a_refused_reset_waits_for_nothing() {
        let os = FakeOs::default();
        let outcome = run(&os, &|| Err("error 5".into()), &|| panic!("not looked at"));
        assert_eq!(outcome, Outcome::Refused);
    }

    /// It left and came back between two looks at the list
    #[test]
    fn the_notifications_tell_of_a_quick_return() {
        let os = FakeOs::default();
        let reset = || {
            os.send_adapter_event(&event(false, true, ADAPTER));
            os.send_adapter_event(&event(true, false, ADAPTER));
            os.send_adapter_event(&event(true, true, &ADAPTER.to_lowercase()));
            Ok(())
        };
        assert_eq!(run(&os, &reset, &|| true), Outcome::Back);
    }

    /// Without the driver's own arrival it is not back: neither the USB
    /// device's nor another adapter's counts, and a list that still shows
    /// the old device does not either
    #[test]
    fn another_arrival_is_not_its_return() {
        let os = FakeOs::default();
        let reset = || {
            os.send_adapter_event(&event(false, true, ADAPTER));
            os.send_adapter_event(&event(true, false, ADAPTER));
            os.send_adapter_event(&event(true, true, r"USB\VID_0BDA&PID_8771\2"));
            Ok(())
        };
        assert_eq!(run(&os, &reset, &|| true), Outcome::Lost);
    }

    /// No notification at all: the list alone
    #[test]
    fn the_list_tells_too() {
        let os = FakeOs::default();
        let looks = Cell::new(0);
        let listed = || {
            looks.set(looks.get() + 1);
            !(2..4).contains(&looks.get())
        };
        assert_eq!(run(&os, &|| Ok(()), &listed), Outcome::Back);
        assert_eq!(looks.get(), 4);
    }

    #[test]
    fn an_adapter_that_stays_or_never_returns() {
        let os = FakeOs::default();
        assert_eq!(run(&os, &|| Ok(()), &|| true), Outcome::Stayed);
        assert_eq!(run(&os, &|| Ok(()), &|| false), Outcome::Lost);
    }

    #[test]
    fn a_stop_ends_the_wait() {
        let os = FakeOs::default();
        let ways =
            Ways { reset: &|| Ok(()), listed: &|| false, stop: &|| true, gone_wait: GONE_WAIT, back_wait: BACK_WAIT };
        assert_eq!(reset_and_wait(&os, ADAPTER, &ways), Outcome::Stopped);
    }
}
