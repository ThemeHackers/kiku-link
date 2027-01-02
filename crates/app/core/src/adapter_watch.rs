//! Notices that a Bluetooth adapter arrived or left, instead of waiting for
//! the next look at the USB devices.
//!
//! The system tells of every USB device ([`os_api::Adapters::watch_adapters`]),
//! with several notifications for one plug, and a driver change removes the
//! device and brings it back. A thread gathers them ([`Debounce`]), drops
//! those of devices that are no adapter, and reports the rest once
//! ([`AdapterChange`]). What to do then is the caller's: nothing here opens
//! an adapter or stops a stack.
//!
//! docs/driver-method-dev.md, "Adapter arrival".
//!
//! Never logged: which device it was. Its instance ID often ends in the
//! adapter's Bluetooth address.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use os_api::adapters::{AdapterEvent, AdapterWatch};

use crate::adapter_way::Way;
use crate::service::Service;

/// Reported once no notification came for this long: those of one plug come
/// within a few ms, and the driver is up by then
const QUIET: Duration = Duration::from_millis(300);
/// Reported at the latest this long after the first notification
const LONGEST: Duration = Duration::from_millis(1000);
/// The least time between two reports (an adapter with a loose contact)
const GAP: Duration = Duration::from_millis(1000);
/// How often a held report looks whether it may go
const HOLD_TICK: Duration = Duration::from_millis(200);
/// How many looks a report waits for the resume at most: 30 s awake, should
/// Windows never tell that the PC resumed
const SLEEP_TICKS: u32 = 150;

/// The adapters that came and went since the last report, as numbers of
/// notifications
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AdapterChange {
    pub arrivals: usize,
    pub removals: usize,
}

/// Gathers the notifications of one plug or driver change
#[derive(Debug, Default)]
struct Debounce {
    events: Vec<AdapterEvent>,
    first: Option<Instant>,
    last: Option<Instant>,
    reported: Option<Instant>,
}

impl Debounce {
    fn note(&mut self, event: AdapterEvent, now: Instant) {
        self.first.get_or_insert(now);
        self.last = Some(now);
        self.events.push(event);
    }

    /// When the events gathered are to be reported; None without any
    fn due(&self) -> Option<Instant> {
        let due = (self.last? + QUIET).min(self.first? + LONGEST);
        Some(self.reported.map_or(due, |r| due.max(r + GAP)))
    }

    fn take(&mut self) -> Vec<AdapterEvent> {
        self.first = None;
        self.last = None;
        std::mem::take(&mut self.events)
    }
}

/// The notifications that are an adapter's: of a driver BlueCaster bound it
/// to, or of a device listed as an adapter before or now
fn of_adapters(events: &[AdapterEvent], before: &[String], now: &[String]) -> AdapterChange {
    let mut change = AdapterChange::default();
    for e in events {
        let listed = || before.iter().chain(now).any(|id| id.eq_ignore_ascii_case(&e.instance_id));
        if e.bound || listed() {
            if e.arrived {
                change.arrivals += 1;
            } else {
                change.removals += 1;
            }
        }
    }
    change
}

/// What the thread asks and tells
struct Hooks {
    /// The adapters present now (instance IDs)
    present: Box<dyn Fn() -> Vec<String> + Send>,
    /// This adapter is opened directly
    direct: Box<dyn Fn(&str) -> bool + Send>,
    /// Not now: a driver is being changed
    hold: Box<dyn Fn() -> bool + Send>,
    /// The PC is going to sleep or sleeps
    asleep: Box<dyn Fn() -> bool + Send>,
    changed: Box<dyn Fn(AdapterChange) + Send>,
}

/// Runs until the sender is gone, which the watch's callback holds
fn run(events: &Receiver<AdapterEvent>, hooks: &Hooks) {
    let mut known = (hooks.present)();
    let mut gathered = Debounce::default();
    let mut sleep_ticks = 0;
    // Held: looked at again then
    let mut held_until: Option<Instant> = None;
    loop {
        let event = match gathered.due() {
            None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(due) => {
                let due = held_until.map_or(due, |h| h.max(due));
                match due.saturating_duration_since(Instant::now()) {
                    // Due now, however many more come
                    Duration::ZERO => Err(RecvTimeoutError::Timeout),
                    wait => events.recv_timeout(wait),
                }
            }
        };
        match event {
            Ok(e) => {
                gathered.note(e, Instant::now());
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let asleep = (hooks.asleep)() && sleep_ticks < SLEEP_TICKS;
        if asleep || (hooks.hold)() {
            sleep_ticks += u32::from(asleep);
            held_until = Some(Instant::now() + HOLD_TICK);
            continue;
        }
        sleep_ticks = 0;
        held_until = None;
        let mut events = gathered.take();
        let now = (hooks.present)();
        // The system's driver has back what a stack gave up: no arrival, or
        // a start that fails would be tried again at once for ever
        events.retain(|e| !(e.system_driver && (hooks.direct)(&e.instance_id)));
        let change = of_adapters(&events, &known, &now);
        known = now;
        if change == AdapterChange::default() {
            tracing::trace!("adapter watch: {} notification(s) of other USB devices", events.len());
            continue;
        }
        tracing::info!(
            "adapter watch: {} arrival and {} removal notification(s), {} adapter(s) present now",
            change.arrivals,
            change.removals,
            known.len()
        );
        gathered.reported = Some(Instant::now());
        (hooks.changed)(change);
    }
}

/// Watches for adapters until it is dropped. A report that runs then still
/// ends; no other one follows.
pub struct AdapterWatcher {
    /// Dropping it unregisters; its callback holds the thread's sender, so
    /// the thread ends with it
    _watch: Box<dyn AdapterWatch>,
}

fn start(os: &dyn os_api::Adapters, hooks: Hooks) -> Option<AdapterWatcher> {
    let (tx, rx) = mpsc::channel();
    let watch = match os.watch_adapters(Box::new(move |e| {
        let _ = tx.send(e);
    })) {
        Ok(Some(watch)) => watch,
        Ok(None) => {
            tracing::debug!("adapter watch: this system sends no notifications");
            return None;
        }
        Err(e) => {
            tracing::warn!("no notifications of adapters that arrive or leave: {e}");
            return None;
        }
    };
    let spawned = std::thread::Builder::new().name("adapter-watch".into()).spawn(move || run(&rx, &hooks));
    if let Err(e) = spawned {
        tracing::warn!("adapter watch: cannot spawn its thread: {e}");
        return None;
    }
    Some(AdapterWatcher { _watch: watch })
}

impl Service {
    /// Calls `changed` a moment after an adapter arrived or left, on a
    /// thread of its own, until the watcher is dropped. Not while `hold` says
    /// so (a driver is being changed) nor while the PC sleeps: then once
    /// afterwards. None where the system sends no notifications.
    ///
    /// A session that waits for its adapter tries again at once on an
    /// arrival; one that streams is left alone, also on a removal: its own
    /// failure path ends it.
    pub fn watch_adapters(
        self: &Arc<Self>,
        hold: impl Fn() -> bool + Send + 'static,
        changed: impl Fn(AdapterChange) + Send + 'static,
    ) -> Option<AdapterWatcher> {
        let (listing, power, session) = (Arc::downgrade(self), Arc::downgrade(self), Arc::downgrade(self));
        let ways = Arc::downgrade(self);
        start(
            crate::os_hooks::os(),
            Hooks {
                present: Box::new(move || {
                    let Some(service) = listing.upgrade() else { return Vec::new() };
                    let filter = service.settings().adapter_filter_on();
                    crate::adapter::adapters(false, filter).into_iter().map(|a| a.device.instance_id).collect()
                }),
                direct: Box::new(move |id| {
                    let Some(service) = ways.upgrade() else { return false };
                    let present = crate::adapter::adapters(false, service.settings().adapter_filter_on());
                    present.iter().any(|a| a.way == Some(Way::Direct) && a.device.instance_id.eq_ignore_ascii_case(id))
                }),
                hold: Box::new(hold),
                asleep: Box::new(move || power.upgrade().is_some_and(|s| s.inner().power.suspending())),
                changed: Box::new(move |change| {
                    // Before the list is made anew
                    if change.arrivals > 0 {
                        crate::silent_adapter::arrived();
                    }
                    changed(change);
                    if change.arrivals > 0
                        && let Some(service) = session.upgrade()
                    {
                        service.inner().adapter_arrived();
                    }
                }),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use os_api::fake::FakeOs;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    const ADAPTER: &str = r"USB\VID_0BDA&PID_8771\1";
    const BUILT_IN: &str = r"HCI\serial0-0";

    fn event(arrived: bool, bound: bool, id: &str) -> AdapterEvent {
        AdapterEvent { arrived, bound, system_driver: false, instance_id: id.into() }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_burst_is_due_once_it_is_quiet_or_after_the_longest_wait() {
        let t = Instant::now();
        let mut d = Debounce::default();
        assert_eq!(d.due(), None);
        d.note(event(true, false, ADAPTER), t);
        assert_eq!(d.due(), Some(t + QUIET));
        d.note(event(true, true, ADAPTER), t + ms(200));
        assert_eq!(d.due(), Some(t + ms(200) + QUIET));
        // Notifications without a pause do not put it off for ever
        for i in 2..20 {
            d.note(event(true, true, ADAPTER), t + ms(200 * i));
        }
        assert_eq!(d.due(), Some(t + LONGEST));
        assert_eq!(d.take().len(), 20);
        assert_eq!(d.due(), None);
    }

    #[test]
    fn two_reports_keep_their_distance() {
        let t = Instant::now();
        let mut d = Debounce { reported: Some(t), ..Default::default() };
        d.note(event(false, true, ADAPTER), t + ms(100));
        assert_eq!(d.due(), Some(t + GAP));
        d.take();
        d.note(event(false, true, ADAPTER), t + ms(5000));
        assert_eq!(d.due(), Some(t + ms(5000) + QUIET));
    }

    #[test]
    fn only_adapters_count() {
        let change = |e: &[AdapterEvent], before: &[&str], now: &[&str]| {
            let own = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            of_adapters(e, &own(before), &own(now))
        };
        let stick = event(true, false, r"USB\VID_0781&PID_5567\2");
        assert_eq!(change(&[stick], &[ADAPTER], &[ADAPTER]), AdapterChange::default());
        // One that left is known from before, one that came from now;
        // Windows writes an ID in either case
        let lower = ADAPTER.to_lowercase();
        let left = change(&[event(false, false, &lower)], &[ADAPTER], &[]);
        assert_eq!(left, AdapterChange { arrivals: 0, removals: 1 });
        let came = change(&[event(true, false, &lower)], &[], &[ADAPTER]);
        assert_eq!(came, AdapterChange { arrivals: 1, removals: 0 });
        // A function of a composite adapter, bound to BlueCaster
        let function = event(true, true, r"USB\VID_0BDA&PID_8771&MI_00\1");
        assert_eq!(change(&[function], &[], &[]), AdapterChange { arrivals: 1, removals: 0 });
    }

    struct Rig {
        os: FakeOs,
        watcher: Option<AdapterWatcher>,
        reports: Receiver<AdapterChange>,
        hold: Arc<AtomicBool>,
        asleep: Arc<AtomicBool>,
    }

    fn rig() -> Rig {
        let os = FakeOs::default();
        let (tx, reports) = mpsc::channel();
        let tx = Mutex::new(tx);
        let (hold, asleep) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (h, a) = (hold.clone(), asleep.clone());
        let watcher = start(
            &os,
            Hooks {
                present: Box::new(|| vec![ADAPTER.to_string(), BUILT_IN.to_string()]),
                direct: Box::new(|id| id == ADAPTER),
                hold: Box::new(move || h.load(Ordering::SeqCst)),
                asleep: Box::new(move || a.load(Ordering::SeqCst)),
                changed: Box::new(move |c| {
                    let _ = tx.lock().unwrap().send(c);
                }),
            },
        );
        assert!(watcher.is_some());
        assert_eq!(os.adapter_watches(), 1);
        Rig { os, watcher, reports, hold, asleep }
    }

    const SOON: Duration = Duration::from_secs(10);

    #[test]
    fn an_adapter_given_back_to_the_system_is_no_arrival() {
        let r = rig();
        let controller = |id: &str| AdapterEvent { system_driver: true, ..event(true, false, id) };
        r.os.send_adapter_event(&controller(ADAPTER));
        r.os.send_adapter_event(&controller(BUILT_IN));
        assert_eq!(r.reports.recv_timeout(SOON), Ok(AdapterChange { arrivals: 1, removals: 0 }));
    }

    #[test]
    fn a_driver_change_is_one_report() {
        let r = rig();
        r.os.send_adapter_event(&event(false, true, ADAPTER));
        r.os.send_adapter_event(&event(false, false, ADAPTER));
        r.os.send_adapter_event(&event(true, false, ADAPTER));
        r.os.send_adapter_event(&event(true, true, ADAPTER));
        assert_eq!(r.reports.recv_timeout(SOON), Ok(AdapterChange { arrivals: 2, removals: 2 }));
        assert_eq!(r.reports.recv_timeout(QUIET * 2), Err(RecvTimeoutError::Timeout));
    }

    #[test]
    fn another_usb_device_is_no_report() {
        let r = rig();
        r.os.send_adapter_event(&event(true, false, r"USB\VID_0781&PID_5567\2"));
        assert_eq!(r.reports.recv_timeout(QUIET * 3), Err(RecvTimeoutError::Timeout));
    }

    #[test]
    fn a_driver_change_or_sleep_holds_the_report() {
        for held_by_sleep in [false, true] {
            let r = rig();
            let flag = if held_by_sleep { &r.asleep } else { &r.hold };
            flag.store(true, Ordering::SeqCst);
            r.os.send_adapter_event(&event(true, true, ADAPTER));
            assert_eq!(r.reports.recv_timeout(QUIET * 3), Err(RecvTimeoutError::Timeout));
            flag.store(false, Ordering::SeqCst);
            assert_eq!(r.reports.recv_timeout(SOON), Ok(AdapterChange { arrivals: 1, removals: 0 }));
        }
    }

    #[test]
    fn dropping_it_unregisters_and_ends_the_thread() {
        let mut r = rig();
        // Gathered, but not reported yet
        r.os.send_adapter_event(&event(true, true, ADAPTER));
        r.watcher = None;
        assert_eq!(r.os.adapter_watches(), 0);
        // The thread is gone with its hooks: the report's sender, too
        assert_eq!(r.reports.recv_timeout(SOON), Err(RecvTimeoutError::Disconnected));
    }

    /// A system without notifications: the timer alone, as before
    #[test]
    fn a_system_may_have_no_notifications() {
        struct Silent;
        impl os_api::Adapters for Silent {
            fn usb_devices(&self, _: bool) -> Result<Vec<driver_info::usb::UsbDevice>, os_api::OsError> {
                Ok(Vec::new())
            }
            fn read_bd_addr(&self, _: &str, _: Duration) -> Result<[u8; 6], String> {
                Err(String::new())
            }
            fn usb_nodes(&self) -> Vec<driver_info::usb::UsbNode> {
                Vec::new()
            }
            fn device_power(&self, _: &str) -> Vec<(&'static str, u32)> {
                Vec::new()
            }
        }
        let hooks = Hooks {
            present: Box::new(Vec::new),
            direct: Box::new(|_| false),
            hold: Box::new(|| false),
            asleep: Box::new(|| false),
            changed: Box::new(|_| {}),
        };
        assert!(start(&Silent, hooks).is_none());
    }
}
