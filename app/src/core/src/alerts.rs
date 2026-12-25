//! What reaches the user as a notification (a Windows toast from the tray
//! icon): the events there are, how important each is, how soon one may
//! repeat, and how a burst of events is kept from being a burst of toasts.
//! What a notification says stays with the code that sees the event
//! (`state.rs`); the gate here is what every one of them passes through.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kikulink_core::settings::Settings;

use crate::state::BalloonRequest;

/// At least this long between any two notifications: one that comes sooner
/// waits its turn (it is shown then, not dropped)
#[cfg_attr(test, allow(dead_code))]
pub const SPACING: Duration = Duration::from_millis(1500);
/// The same notification (its kind and its text) again within this time is
/// dropped: an event that flaps is told once
const SAME_TEXT_QUIET: Duration = Duration::from_secs(60);
/// Whatever its text, a kind tells nothing again within this time
const KIND_QUIET: Duration = Duration::from_secs(2);
/// Notifications waiting for their turn beyond this many are dropped
const PENDING_MAX: usize = 16;
/// Recent notifications remembered, for the two rules above
const REMEMBERED: usize = 32;

/// What a notification is about: the settings switch that allows it, and
/// how soon it may repeat
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlertKind {
    /// The UI hid to the tray: "still running in the tray" (once ever, by
    /// the caller)
    TrayHint,
    /// A device connected: its codec and battery (once per connection)
    Connected,
    /// The headphones went away while they played
    Disconnected,
    BatteryLow,
    BatteryCritical,
    SignalWeak,
    /// The stream was playing and stopped with an error
    StreamError,
    /// The headset microphone did not open (the stream plays on)
    MicFailed,
    /// A crash report is ready (Diagnostics)
    CrashReport,
    /// A newer release was found
    Update,
    /// Settings > Notifications: "Send a test notification"
    Test,
}

impl AlertKind {
    /// Whether the settings allow this notification now. The thresholds of
    /// the battery and signal alerts are read by the code that sees the
    /// level and the strength
    pub fn allowed(self, s: &Settings) -> bool {
        if self != AlertKind::Test && !s.notifications_enabled {
            return false;
        }
        match self {
            AlertKind::Disconnected => s.notify_disconnected,
            AlertKind::StreamError => s.notify_stream_error,
            AlertKind::MicFailed => s.notify_mic_failed,
            AlertKind::CrashReport => s.notify_crash,
            _ => true,
        }
    }

    /// How long the same text of this kind stays quiet. A connection and an
    /// update have their own rules (once per connection, once per check)
    fn quiet(self) -> Duration {
        match self {
            AlertKind::TrayHint | AlertKind::Connected | AlertKind::Update | AlertKind::Test => Duration::ZERO,
            _ => SAME_TEXT_QUIET,
        }
    }
}

/// One notification shown
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// At once
    Now,
    /// After the one before it ([`SPACING`])
    Later,
}

/// The gate every notification passes: it shows the ones allowed through
/// and keeps them apart in time
#[derive(Clone)]
pub struct Alerts(Arc<Shared>);

struct Shared {
    inner: Mutex<Inner>,
    show: Box<dyn Fn(BalloonRequest) + Send + Sync>,
    /// Zero where nothing waits (the tests of the state)
    spacing: Duration,
    /// Every notification at once, none held back or dropped (the state's
    /// tests, which see each event as it happens)
    direct: bool,
}

#[derive(Default)]
struct Inner {
    /// (kind, text, when) of the last notifications shown or waiting
    shown: VecDeque<(AlertKind, String, Instant)>,
    /// Not before this the next one goes out
    next: Option<Instant>,
    /// Waiting for [`Inner::next`], oldest first
    pending: VecDeque<BalloonRequest>,
    /// A thread is emptying `pending`
    draining: bool,
}

impl Inner {
    /// When this kind last went out, and when its text did (the later of
    /// each)
    fn told(&self, kind: AlertKind, text: &str) -> (Option<Instant>, Option<Instant>) {
        let (mut kind_at, mut same_at) = (None, None);
        for (k, t, at) in &self.shown {
            if *k != kind {
                continue;
            }
            kind_at = kind_at.max(Some(*at));
            if t == text {
                same_at = same_at.max(Some(*at));
            }
        }
        (kind_at, same_at)
    }

    fn remember(&mut self, kind: AlertKind, text: &str, now: Instant) {
        self.shown.push_back((kind, text.to_owned(), now));
        while self.shown.len() > REMEMBERED {
            self.shown.pop_front();
        }
    }
}

impl Alerts {
    /// `show` gets each notification that is due, on the thread that asked
    /// for it or on the one that keeps them apart
    pub fn new(show: Box<dyn Fn(BalloonRequest) + Send + Sync>, spacing: Duration) -> Alerts {
        Alerts(Arc::new(Shared { inner: Mutex::new(Inner::default()), show, spacing, direct: false }))
    }

    /// Every notification at once: the state's tests, which see each event
    /// as it happens (the gate's own rules are tested here)
    #[cfg(test)]
    pub fn direct(show: Box<dyn Fn(BalloonRequest) + Send + Sync>) -> Alerts {
        Alerts(Arc::new(Shared { inner: Mutex::new(Inner::default()), show, spacing: Duration::ZERO, direct: true }))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Offers a notification: shown at once, or after the one before it, or
    /// not at all (again too soon). The settings are the caller's to read
    /// ([`AlertKind::allowed`])
    pub fn show(&self, kind: AlertKind, request: BalloonRequest, now: Instant) -> Option<Shown> {
        if self.0.direct {
            (self.0.show)(request);
            return Some(Shown::Now);
        }
        let (now_show, start_draining) = {
            let mut inner = self.lock();
            let (kind_at, same_at) = inner.told(kind, &request.text);
            let ago = |at: Option<Instant>| at.map(|at| now.saturating_duration_since(at));
            if ago(kind_at).is_some_and(|d| d < KIND_QUIET) || ago(same_at).is_some_and(|d| d < kind.quiet()) {
                return None;
            }
            inner.remember(kind, &request.text, now);
            let free = inner.next.unwrap_or(now);
            if free <= now {
                inner.next = Some(now + self.0.spacing);
                (Some(request), false)
            } else {
                inner.pending.push_back(request);
                while inner.pending.len() > PENDING_MAX {
                    let _ = inner.pending.pop_front();
                }
                (None, !std::mem::replace(&mut inner.draining, true))
            }
        };
        let now_shown = now_show.is_some();
        if let Some(r) = now_show {
            (self.0.show)(r);
        }
        if start_draining {
            let this = self.clone();
            let worker = this.clone();
            // The caller goes on: the waiting ones are shown from a thread
            // of their own
            if let Err(e) = std::thread::Builder::new().name("alerts".into()).spawn(move || worker.drain()) {
                tracing::warn!("alerts: the waiting notifications cannot be shown: {e}");
                this.lock().draining = false;
            }
        }
        if now_shown { Some(Shown::Now) } else { Some(Shown::Later) }
    }

    /// Shows what waited, each [`SPACING`] after the one before, until
    /// nothing is left
    fn drain(&self) {
        loop {
            let wait = match self.lock().next {
                Some(t) if t > Instant::now() => t - Instant::now(),
                _ => Duration::ZERO,
            };
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
            let next = {
                let mut inner = self.lock();
                if inner.next.is_some_and(|t| t > Instant::now()) {
                    continue;
                }
                match inner.pending.pop_front() {
                    Some(r) => {
                        inner.next = Some(Instant::now() + self.0.spacing);
                        r
                    }
                    None => {
                        inner.draining = false;
                        return;
                    }
                }
            };
            (self.0.show)(next);
        }
    }
}

// ---------------------------------------------------------------------------
// Battery
// ---------------------------------------------------------------------------

/// A low battery alert comes again only after the level was back this much
/// above the setting's level (charged)
pub const BATTERY_REARM: u8 = 5;
/// How far above the alert threshold the signal must come back before the
/// weak-signal notification is shown again
pub const SIGNAL_REARM_MARGIN: i32 = 5;
/// The critical-battery notification comes again this often while the level
/// stays below its threshold
pub const CRITICAL_EVERY: Duration = Duration::from_secs(15 * 60);
/// How the time left is estimated: from reports at least this far apart in
/// level and in time, within [`SEEN_WINDOW`]
const ESTIMATE_DROP: u8 = 5;
const ESTIMATE_SPAN: Duration = Duration::from_secs(5 * 60);
const SEEN_WINDOW: Duration = Duration::from_secs(3 * 3600);
const SEEN_MAX: usize = 64;

/// The one earbud of a pair that is below `below` while the other is not:
/// (it is the left one, its level). None for a device with one battery, and
/// when both earbuds are that low or neither is
pub fn low_bud(stream: &ipc::StreamStatus, below: u8) -> Option<(bool, u8)> {
    let buds = stream.buds.as_ref()?;
    let (l, r) = (buds.left?, buds.right?);
    match (l.percent < below, r.percent < below) {
        (true, false) => Some((true, l.percent)),
        (false, true) => Some((false, r.percent)),
        _ => None,
    }
}

/// What tells how long the headphones play on: the lowest level of the
/// parts that are not charging, and whether every part is charging (nothing
/// to warn about then). A device with one battery: its level, not known to
/// be charging. One earbud that is charging while the other is not counts
/// with the one that is not.
pub fn battery_to_alert(stream: &ipc::StreamStatus) -> (u8, bool) {
    let level = stream.battery.unwrap_or(0);
    let Some(buds) = stream.buds.as_ref() else { return (level, false) };
    let parts: Vec<(u8, bool)> =
        [buds.left, buds.right].into_iter().flatten().map(|b| (b.percent, b.charging)).collect();
    if parts.is_empty() {
        return (level, false);
    }
    let charging = parts.iter().all(|(_, c)| *c);
    let lowest = parts.iter().filter(|(_, c)| !c).map(|(p, _)| *p).min().unwrap_or(level);
    (lowest, charging)
}

/// Which battery notification a report makes due
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryAlert {
    None,
    Low,
    /// Almost empty: the stronger one, shown alone where both are due
    Critical,
}

/// What the battery notifications remember of a connection: what they
/// showed, and how fast the level falls
#[derive(Debug, Default)]
pub struct BatteryAlerts {
    /// The low one was shown for this connection
    low_warned: bool,
    /// The critical one was shown since the level was last clear of it
    critical_warned: bool,
    /// When the critical one last went out
    critical_at: Option<Instant>,
    /// (when, level) of the reports, oldest first
    seen: VecDeque<(Instant, u8)>,
}

impl BatteryAlerts {
    /// A new connection: nothing was shown yet, and the level has not been
    /// seen falling
    pub fn reset(&mut self) {
        *self = BatteryAlerts::default();
    }

    /// A report of `level` percent. `charging`: the part that is lowest is
    /// charging, so there is nothing to warn about (and both alerts start
    /// over once it is off the charger). `low` and `critical` are the
    /// settings' levels (0: never that one).
    pub fn report(&mut self, level: u8, charging: bool, low: u8, critical: u8, now: Instant) -> BatteryAlert {
        self.note(level, now);
        if charging {
            self.low_warned = false;
            self.critical_warned = false;
            self.critical_at = None;
            return BatteryAlert::None;
        }
        let mut out = BatteryAlert::None;
        // Low: once per connection, again once the level was back above it
        if low > 0 {
            if level >= low.saturating_add(BATTERY_REARM) {
                self.low_warned = false;
            } else if level < low && !self.low_warned {
                self.low_warned = true;
                // Below the critical level too: that one says it
                if critical == 0 || level >= critical {
                    out = BatteryAlert::Low;
                }
            }
        }
        // Critical: at once when it is reached, then now and then while the
        // level stays below, until it is back clear of it
        if critical > 0 {
            if level >= critical.saturating_add(BATTERY_REARM) {
                self.critical_warned = false;
                self.critical_at = None;
            } else if level < critical {
                let again = self.critical_at.is_none_or(|t| now.saturating_duration_since(t) >= CRITICAL_EVERY);
                if !self.critical_warned || again {
                    self.critical_warned = true;
                    self.critical_at = Some(now);
                    out = BatteryAlert::Critical;
                }
            }
        }
        out
    }

    /// Whether the critical notification is due again now (its own timer:
    /// reports do not come while a level stays put). `charging` as for
    /// [`BatteryAlerts::report`]; false once the level left the critical
    /// range or the charger took over
    pub fn critical_again(&mut self, level: u8, charging: bool, critical: u8, now: Instant) -> bool {
        if critical == 0 || charging || level >= critical {
            return false;
        }
        let Some(at) = self.critical_at else { return false };
        if now.saturating_duration_since(at) < CRITICAL_EVERY {
            return false;
        }
        self.critical_at = Some(now);
        true
    }

    /// Minutes of play left, in fives, once the reports show how fast the
    /// level falls: two at least [`ESTIMATE_DROP`] apart within
    /// [`SEEN_WINDOW`]. The level is taken to have gone on falling since
    /// the last report (a device reports a new level, not the time). None
    /// while that is not known.
    pub fn minutes_left(&self, now: Instant) -> Option<u32> {
        let (first, last) = (*self.seen.front()?, *self.seen.back()?);
        let drop = first.1.saturating_sub(last.1);
        if drop < ESTIMATE_DROP {
            return None;
        }
        let span = last.0.checked_duration_since(first.0).filter(|s| *s >= ESTIMATE_SPAN)?;
        let per_hour = f64::from(drop) * 3600.0 / span.as_secs_f64();
        if per_hour <= 0.0 {
            return None;
        }
        let since = now.saturating_duration_since(last.0).as_secs_f64() / 3600.0;
        let left = (f64::from(last.1) - per_hour * since).max(0.0) / per_hour * 60.0;
        Some(((left / 5.0).round() as u32).max(5) * 5)
    }

    fn note(&mut self, level: u8, now: Instant) {
        // A level that rose was charged: the fall before it says nothing
        if self.seen.back().is_some_and(|(_, l)| level > *l) {
            self.seen.clear();
        }
        self.seen.push_back((now, level));
        while self.seen.front().is_some_and(|(at, _)| now.saturating_duration_since(*at) > SEEN_WINDOW)
            || self.seen.len() > SEEN_MAX
        {
            let _ = self.seen.pop_front();
        }
    }
}

/// Whether a link sample shows the weak-signal notification: once when the
/// strength is at or below `threshold`, again only after it was back
/// [`SIGNAL_REARM_MARGIN`] above. `warned` is cleared when alerts are off.
pub fn signal_alert_due(warned: &mut bool, rssi: i32, threshold: i32) -> bool {
    if rssi >= threshold + SIGNAL_REARM_MARGIN {
        *warned = false;
        return false;
    }
    if rssi <= threshold && !*warned {
        *warned = true;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use session_host::shell::BalloonLevel;

    fn request(text: &str) -> BalloonRequest {
        BalloonRequest { title: String::new(), text: text.into(), url: None, level: BalloonLevel::Info }
    }

    #[test]
    fn the_same_notification_is_quiet_for_a_minute() {
        let shown = Arc::new(Mutex::new(Vec::new()));
        let sink = shown.clone();
        let alerts = Alerts::new(Box::new(move |r| sink.lock().unwrap().push(r.text)), Duration::ZERO);
        let t0 = Instant::now();
        assert_eq!(alerts.show(AlertKind::Disconnected, request("A off"), t0), Some(Shown::Now));
        assert_eq!(alerts.show(AlertKind::Disconnected, request("A off"), t0 + Duration::from_secs(30)), None);
        assert_eq!(
            alerts.show(AlertKind::Disconnected, request("A off"), t0 + Duration::from_secs(61)),
            Some(Shown::Now)
        );
        // Another text of the kind: told, but not in the same breath
        assert_eq!(alerts.show(AlertKind::Disconnected, request("B off"), t0 + Duration::from_secs(61)), None);
        assert_eq!(
            alerts.show(AlertKind::Disconnected, request("B off"), t0 + Duration::from_secs(64)),
            Some(Shown::Now)
        );
        assert_eq!(*shown.lock().unwrap(), ["A off", "A off", "B off"]);
    }

    #[test]
    fn a_connection_is_not_held_back_by_its_text() {
        let alerts = Alerts::new(Box::new(|_| {}), Duration::ZERO);
        let t0 = Instant::now();
        assert_eq!(alerts.show(AlertKind::Connected, request("XM4"), t0), Some(Shown::Now));
        assert_eq!(alerts.show(AlertKind::Connected, request("XM4"), t0 + Duration::from_secs(3)), Some(Shown::Now));
        // Still not twice in the same second
        assert_eq!(alerts.show(AlertKind::Connected, request("XM4"), t0 + Duration::from_secs(3)), None);
    }

    #[test]
    fn a_burst_waits_its_turn_in_order() {
        let (tx, rx) = std::sync::mpsc::channel();
        let alerts = Alerts::new(
            Box::new(move |r| {
                let _ = tx.send(r.text);
            }),
            Duration::from_millis(40),
        );
        let t0 = Instant::now();
        // Three events of different kinds in the same breath: the first
        // goes out at once, the others each after the one before
        for (kind, text) in
            [(AlertKind::CrashReport, "one"), (AlertKind::Disconnected, "two"), (AlertKind::MicFailed, "three")]
        {
            assert!(alerts.show(kind, request(text), t0).is_some(), "{text}");
        }
        // The first at once, the others each after the one before
        let got = (0..3).map(|_| rx.recv_timeout(Duration::from_secs(5)).expect("shown")).collect::<Vec<_>>();
        assert_eq!(got, ["one", "two", "three"]);
        // Nothing is left behind
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn the_settings_allow_each_notification() {
        crate::os::install();
        let mut s = Settings::default();
        assert!(s.notifications_enabled);
        for kind in [
            AlertKind::Connected,
            AlertKind::BatteryLow,
            AlertKind::StreamError,
            AlertKind::MicFailed,
            AlertKind::CrashReport,
        ] {
            assert!(kind.allowed(&s), "{kind:?}");
        }
        assert!(!AlertKind::Disconnected.allowed(&s));
        s.notify_disconnected = true;
        assert!(AlertKind::Disconnected.allowed(&s));
        s.notify_stream_error = false;
        s.notify_mic_failed = false;
        s.notify_crash = false;
        assert!(!AlertKind::StreamError.allowed(&s));
        assert!(!AlertKind::MicFailed.allowed(&s));
        assert!(!AlertKind::CrashReport.allowed(&s));
        // Off altogether, except what the user asks to see: the test
        s.notifications_enabled = false;
        for kind in [AlertKind::Connected, AlertKind::BatteryLow, AlertKind::Disconnected, AlertKind::Update] {
            assert!(!kind.allowed(&s), "{kind:?}");
        }
        assert!(AlertKind::Test.allowed(&s));
    }

    fn minutes(n: u64) -> Duration {
        Duration::from_secs(n * 60)
    }

    #[test]
    fn low_is_told_once_a_connection_and_critical_now_and_then() {
        let t0 = Instant::now();
        let mut b = BatteryAlerts::default();
        let (low, critical) = (20, 10);
        assert_eq!(b.report(50, false, low, critical, t0), BatteryAlert::None);
        // Below 20 once
        assert_eq!(b.report(19, false, low, critical, t0 + minutes(10)), BatteryAlert::Low);
        assert_eq!(b.report(18, false, low, critical, t0 + minutes(12)), BatteryAlert::None);
        // Back at 22: not clear of it; 25 lets it warn again
        assert_eq!(b.report(22, false, low, critical, t0 + minutes(20)), BatteryAlert::None);
        assert_eq!(b.report(19, false, low, critical, t0 + minutes(22)), BatteryAlert::None);
        assert_eq!(b.report(25, false, low, critical, t0 + minutes(30)), BatteryAlert::None);
        assert_eq!(b.report(19, false, low, critical, t0 + minutes(32)), BatteryAlert::Low);
        // Critical: at once, then a quarter of an hour later while it stays
        assert_eq!(b.report(9, false, low, critical, t0 + minutes(40)), BatteryAlert::Critical);
        assert_eq!(b.report(8, false, low, critical, t0 + minutes(50)), BatteryAlert::None);
        assert_eq!(b.report(8, false, low, critical, t0 + minutes(54)), BatteryAlert::None);
        assert_eq!(b.report(8, false, low, critical, t0 + minutes(55)), BatteryAlert::Critical);
        // Clear of it (15), and back: at once again
        assert_eq!(b.report(16, false, low, critical, t0 + minutes(60)), BatteryAlert::None);
        assert_eq!(b.report(9, false, low, critical, t0 + minutes(62)), BatteryAlert::Critical);
    }

    #[test]
    fn a_straight_fall_to_empty_is_told_by_the_critical_one() {
        let t0 = Instant::now();
        let mut b = BatteryAlerts::default();
        // From clear of both to below the critical level in one report
        assert_eq!(b.report(8, false, 20, 10, t0), BatteryAlert::Critical);
        // Low stays told: it comes back only when the level recovers
        assert_eq!(b.report(12, false, 20, 10, t0 + minutes(1)), BatteryAlert::None);
    }

    #[test]
    fn a_connection_that_starts_low_warns_at_once() {
        let t0 = Instant::now();
        let mut b = BatteryAlerts::default();
        assert_eq!(b.report(12, false, 20, 0, t0), BatteryAlert::Low);
        assert_eq!(b.report(11, false, 20, 0, t0), BatteryAlert::None);
        b.reset();
        assert_eq!(b.report(11, false, 20, 0, t0), BatteryAlert::Low);
    }

    #[test]
    fn a_level_that_never_warns() {
        let t0 = Instant::now();
        let mut b = BatteryAlerts::default();
        // Low off (0): nothing, whatever the level; 10 is not below 5
        assert_eq!(b.report(10, false, 5, 0, t0), BatteryAlert::None);
        assert_eq!(b.report(4, false, 5, 0, t0), BatteryAlert::Low);
        let mut b = BatteryAlerts::default();
        assert_eq!(b.report(0, false, 0, 0, t0), BatteryAlert::None);
        // Critical off: the low one is told below it as everywhere else
        assert_eq!(b.report(3, false, 20, 0, t0), BatteryAlert::Low);
        // Critical alone (low off)
        let mut b = BatteryAlerts::default();
        assert_eq!(b.report(9, false, 0, 10, t0), BatteryAlert::Critical);
    }

    #[test]
    fn charging_is_nothing_to_warn_about() {
        let t0 = Instant::now();
        let mut b = BatteryAlerts::default();
        assert_eq!(b.report(15, false, 20, 10, t0), BatteryAlert::Low);
        // On the charger: quiet, and off it the low one comes again
        assert_eq!(b.report(16, true, 20, 10, t0 + minutes(5)), BatteryAlert::None);
        assert_eq!(b.report(16, false, 20, 10, t0 + minutes(6)), BatteryAlert::Low);
        assert_eq!(b.report(9, true, 20, 10, t0 + minutes(7)), BatteryAlert::None);
        assert!(!b.critical_again(9, true, 10, t0 + minutes(40)));
    }

    #[test]
    fn the_critical_one_comes_again_by_the_clock() {
        let t0 = Instant::now();
        let mut b = BatteryAlerts::default();
        assert_eq!(b.report(8, false, 20, 10, t0), BatteryAlert::Critical);
        // Not before a quarter of an hour, then once; not off the critical
        // level, nor with the alert off
        assert!(!b.critical_again(8, false, 10, t0 + minutes(14)));
        assert!(b.critical_again(8, false, 10, t0 + minutes(15)));
        assert!(!b.critical_again(8, false, 10, t0 + minutes(16)));
        assert!(!b.critical_again(11, false, 10, t0 + minutes(31)));
        assert!(b.critical_again(9, false, 10, t0 + minutes(31)));
        assert!(!b.critical_again(9, false, 0, t0 + minutes(60)));
        // Never shown in this connection: nothing to repeat
        let mut b = BatteryAlerts::default();
        assert!(!b.critical_again(9, false, 10, t0 + minutes(60)));
    }

    #[test]
    fn the_time_left_follows_the_fall_of_the_level() {
        let t0 = Instant::now();
        let mut b = BatteryAlerts::default();
        // Unknown from one report, and from two too close in level
        assert_eq!(b.report(80, false, 20, 10, t0), BatteryAlert::None);
        assert_eq!(b.minutes_left(t0), None);
        assert_eq!(b.report(78, false, 20, 10, t0 + minutes(5)), BatteryAlert::None);
        assert_eq!(b.minutes_left(t0 + minutes(5)), None);
        // 10 % in 20 minutes: 30 % an hour, 70 % left: 2 h 20
        assert_eq!(b.report(70, false, 20, 10, t0 + minutes(20)), BatteryAlert::None);
        assert_eq!(b.minutes_left(t0 + minutes(20)), Some(140));
        // An hour later without a report: 40 % left
        assert_eq!(b.minutes_left(t0 + minutes(80)), Some(80));
        // Too short a span to read a rate from
        let mut c = BatteryAlerts::default();
        assert_eq!(c.report(80, false, 20, 10, t0), BatteryAlert::None);
        assert_eq!(c.report(75, false, 20, 10, t0 + minutes(1)), BatteryAlert::None);
        assert_eq!(c.minutes_left(t0 + minutes(1)), None);
        // A level that rose was charged: the fall before it is forgotten
        let mut d = BatteryAlerts::default();
        assert_eq!(d.report(80, false, 20, 10, t0), BatteryAlert::None);
        assert_eq!(d.report(70, false, 20, 10, t0 + minutes(30)), BatteryAlert::None);
        assert_eq!(d.minutes_left(t0 + minutes(30)), Some(210));
        assert_eq!(d.report(90, false, 20, 10, t0 + minutes(60)), BatteryAlert::None);
        assert_eq!(d.minutes_left(t0 + minutes(60)), None);
    }

    #[test]
    fn the_weak_signal_is_told_once_a_fall() {
        let mut warned = false;
        assert!(!signal_alert_due(&mut warned, -60, -80));
        assert!(signal_alert_due(&mut warned, -80, -80));
        assert!(!signal_alert_due(&mut warned, -85, -80));
        // Back above the margin, and down again
        assert!(!signal_alert_due(&mut warned, -76, -80));
        assert!(!signal_alert_due(&mut warned, -75, -80));
        assert!(signal_alert_due(&mut warned, -81, -80));
        // Still weak: not again until it recovered past the margin
        assert!(!signal_alert_due(&mut warned, -90, -80));
    }
}
