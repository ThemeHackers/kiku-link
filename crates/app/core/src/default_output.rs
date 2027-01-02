//! Windows' default output while a session plays: a virtual or output device
//! whose source asks for it ("Set as Windows default output while
//! connected") is made the default, and the device before is restored when
//! the session ends, its source changes or the headphones are turned off.
//!
//! Windows keeps an output of its own for calls. It stays as it is, unless
//! [`Settings::switch_calls_output`] is on (issue #1308): then it is switched
//! with the default output, and goes back to its own device from before,
//! which may be another one. No default input is touched here
//! (default_input.rs switches those, for the headset microphone).
//!
//! [`Settings::switch_calls_output`]: crate::settings::Settings::switch_calls_output

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use audio_capture::CaptureError;
use session_host::default_device::{Output, PerOutput};

use crate::stream::SourceRequest;

/// [`crate::settings::Settings::switch_calls_output`]
static CALLS: AtomicBool = AtomicBool::new(false);

/// Whether the output for calls is switched too. A session that plays follows
/// at its next tick ([`DefaultDeviceGuard::tick`]). Only Windows has one.
pub(crate) fn set_calls(on: bool) {
    CALLS.store(on && cfg!(windows), Ordering::Relaxed);
}

/// Windows' default outputs, behind a trait so the logic is tested with fakes
trait Outputs {
    /// The default device's ID
    fn default(&self, output: Output) -> Option<String>;
    /// Makes `to` the default; `restore` is held by the session agent too
    /// (restored if the core goes away)
    fn switch(&self, output: Output, to: &str, restore: Option<&str>) -> Result<(), CaptureError>;
    fn restore(&self, output: Output, id: &str) -> Result<(), CaptureError>;
    /// A restore the session agent did not get (it was lost)
    fn take_lost(&self, output: Output) -> Option<String>;
}

struct Windows;

impl Outputs for Windows {
    fn default(&self, output: Output) -> Option<String> {
        match output {
            Output::Main => session_host::devices::default_render_device(),
            Output::Calls => session_host::default_device::default_calls_device(),
        }
    }

    fn switch(&self, output: Output, to: &str, restore: Option<&str>) -> Result<(), CaptureError> {
        session_host::default_device::switch_render_default(output, to, restore)
    }

    fn restore(&self, output: Output, id: &str) -> Result<(), CaptureError> {
        session_host::default_device::restore_render_default(output, id)
    }

    fn take_lost(&self, output: Output) -> Option<String> {
        session_host::default_device::take_lost_restore(output)
    }
}

/// Restores the default output device when the session ends (virtual or
/// output device mode switched it)
#[derive(Default)]
pub(crate) struct DefaultDeviceGuard(Switched);

impl DefaultDeviceGuard {
    /// Follows the session's source: its device becomes the default output
    /// when it asks for that, keeping the device to restore; any other source
    /// plays through the device from before, restored now. Before the source
    /// opens: System Loopback captures whatever is the default.
    pub(crate) fn follow(&mut self, source: &SourceRequest) {
        match source.default_switch_device() {
            Some((id, name)) => {
                let keep = std::mem::take(&mut self.0.restore);
                let calls = CALLS.load(Ordering::Relaxed);
                self.0 = Switched::to(&Windows, &mut handover(), (id, name), keep, calls);
            }
            None => *self = DefaultDeviceGuard::default(),
        }
    }

    /// The guard of a session that starts with `source`
    pub(crate) fn of(source: &SourceRequest) -> DefaultDeviceGuard {
        let mut guard = DefaultDeviceGuard::default();
        guard.follow(source);
        guard
    }

    /// A device waits to be restored
    pub(crate) fn switched(&self) -> bool {
        self.0.restore != PerOutput::default()
    }

    /// Follows the setting for calls, when it changed since the switch
    pub(crate) fn tick(&mut self) {
        self.0.follow_calls(&Windows, CALLS.load(Ordering::Relaxed));
    }
}

impl Drop for DefaultDeviceGuard {
    fn drop(&mut self) {
        if self.switched() {
            self.0.end(&Windows, &mut handover());
        }
    }
}

/// What a session switched
#[derive(Debug, Default, PartialEq)]
struct Switched {
    /// The device made the default
    to: Option<String>,
    /// The devices to restore
    restore: PerOutput<Option<String>>,
    /// The output for calls was switched too
    calls: bool,
}

impl Switched {
    /// Makes `id` the default output device, and the one for calls with
    /// `calls`. The device before is restored at the end even when the switch
    /// failed: Windows may have switched one role (Console, Multimedia)
    /// before the other failed. `keep`: the devices to restore already.
    fn to(
        outputs: &dyn Outputs,
        handover: &mut DefaultHandover,
        (id, name): (&str, &str),
        keep: PerOutput<Option<String>>,
        calls: bool,
    ) -> Switched {
        // The session before kept it switched for this one: its device to
        // restore is this one's. So is a restore the session agent did not
        // get (it was lost).
        let mut left = |output| handover.restore.get_mut(output).take().or_else(|| outputs.take_lost(output));
        let handed = PerOutput { main: left(Output::Main), calls: left(Output::Calls) };
        // Both read before either is switched
        let before = PerOutput {
            main: outputs.default(Output::Main),
            calls: calls.then(|| outputs.default(Output::Calls)).flatten(),
        };
        let name = crate::diag::quoted(crate::diag::log_name(name));
        if crate::paths::service_mode() {
            // The service's log: no device IDs
            tracing::debug!(
                "default output: switching (one before: {}, handed over: {})",
                before.main.is_some(),
                handed.main.is_some()
            );
        } else {
            tracing::debug!(
                "default output: switching to {name} ({id}), was {:?}, handed over {:?}",
                before.main,
                handed.main
            );
        }
        let main = keep.main.or(handed.main).or_else(|| restore_target(before.main, id));
        if let Err(e) = outputs.switch(Output::Main, id, main.as_deref()) {
            tracing::warn!("failed to make {name} the default output device: {e}");
        }
        let mut switched = Switched {
            to: Some(id.to_string()),
            restore: PerOutput { main, calls: keep.calls.or(handed.calls) },
            calls,
        };
        if calls {
            switched.switch_calls(outputs, before.calls);
        } else {
            // Turned off since the switch before
            switched.restore_calls(outputs);
        }
        switched
    }

    /// Switches the output for calls, `before` until now, as the default
    /// output is
    fn switch_calls(&mut self, outputs: &dyn Outputs, before: Option<String>) {
        let Some(to) = self.to.as_deref() else { return };
        let restore = self.restore.calls.take().or_else(|| restore_target(before, to));
        tracing::debug!("default output for calls: switching (one to restore: {})", restore.is_some());
        if let Err(e) = outputs.switch(Output::Calls, to, restore.as_deref()) {
            tracing::warn!("failed to switch the default output device for calls: {e}");
        }
        self.restore.calls = restore;
    }

    fn restore_calls(&mut self, outputs: &dyn Outputs) {
        if let Some(id) = self.restore.calls.take() {
            restore_default(outputs, Output::Calls, &id);
        }
    }

    /// The setting for calls is `calls` now
    fn follow_calls(&mut self, outputs: &dyn Outputs, calls: bool) {
        if self.to.is_none() || self.calls == calls {
            return;
        }
        self.calls = calls;
        if calls {
            self.switch_calls(outputs, outputs.default(Output::Calls));
        } else {
            self.restore_calls(outputs);
        }
    }

    /// Restores the devices before, or leaves them to the next session
    fn end(&mut self, outputs: &dyn Outputs, handover: &mut DefaultHandover) {
        self.to = None;
        for output in Output::ALL {
            let Some(id) = self.restore.get_mut(output).take() else { continue };
            let current = handover.next.is_some().then(|| outputs.default(output)).flatten();
            match handover.end(output, current.as_deref(), id) {
                Some(id) => restore_default(outputs, output, &id),
                None => tracing::debug!("default output ({output:?}): kept for the next session"),
            }
        }
    }
}

/// The device to restore: the one before, unless that is the one switched to
fn restore_target(before: Option<String>, switched_to: &str) -> Option<String> {
    before.filter(|b| b != switched_to)
}

/// A session stopped for one that switches the default output to the same
/// device (its settings changed, issue #203): Windows stays on that device
/// through the reconnect instead of playing through the speakers for a few
/// seconds, and the device to restore passes to the new session
#[derive(Debug, Default, PartialEq)]
struct DefaultHandover {
    /// The device the session about to start switches to (set while the
    /// running one stops)
    next: Option<String>,
    /// The devices to restore that the stopped session left to the new one
    restore: PerOutput<Option<String>>,
}

static HANDOVER: Mutex<DefaultHandover> =
    Mutex::new(DefaultHandover { next: None, restore: PerOutput { main: None, calls: None } });

fn handover() -> std::sync::MutexGuard<'static, DefaultHandover> {
    HANDOVER.lock().unwrap_or_else(|e| e.into_inner())
}

impl DefaultHandover {
    /// A session ends with `restore` to restore while `current` is the
    /// default `output`: kept for the next session when it switches to the
    /// current one; otherwise the device to restore now
    fn end(&mut self, output: Output, current: Option<&str>, restore: String) -> Option<String> {
        if self.next.is_some() && self.next.as_deref() == current {
            *self.restore.get_mut(output) = Some(restore);
            None
        } else {
            Some(restore)
        }
    }

    /// The devices left to restore that no session took over (the new one
    /// ended before switching)
    fn unclaimed(&mut self) -> PerOutput<Option<String>> {
        if self.next.is_some() { PerOutput::default() } else { std::mem::take(&mut self.restore) }
    }
}

/// The session about to start switches to `next` (None: it does not, or no
/// session starts): set while the running one stops
pub(crate) fn expect_default_switch(next: Option<&str>) {
    handover().next = next.map(str::to_string);
}

/// After a session ended: restores the devices a stopped session left to
/// one that never switched
pub(crate) fn restore_unclaimed_default() {
    let unclaimed = handover().unclaimed();
    for output in Output::ALL {
        if let Some(id) = unclaimed.get(output) {
            restore_default(&Windows, output, id);
        }
    }
}

fn restore_default(outputs: &dyn Outputs, output: Output, id: &str) {
    match output {
        Output::Main => tracing::debug!("default output: restoring {}", crate::diag::log_name(id)),
        Output::Calls => tracing::debug!("default output for calls: restoring"),
    }
    if let Err(e) = outputs.restore(output, id) {
        tracing::warn!("could not restore the default output device ({output:?}): {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Default outputs in memory
    struct Fake {
        now: RefCell<PerOutput<Option<String>>>,
        lost: RefCell<PerOutput<Option<String>>>,
        /// Every switch and restore
        calls: RefCell<Vec<(Output, String)>>,
    }

    impl Fake {
        fn new(main: &str, calls: &str) -> Fake {
            Fake {
                now: RefCell::new(PerOutput { main: Some(main.into()), calls: Some(calls.into()) }),
                lost: RefCell::default(),
                calls: RefCell::default(),
            }
        }

        fn set(&self, output: Output, id: &str) {
            *self.now.borrow_mut().get_mut(output) = Some(id.into());
            self.calls.borrow_mut().push((output, id.into()));
        }

        /// The default output, and the one for calls
        fn now(&self) -> (String, String) {
            let now = self.now.borrow().clone();
            (now.main.unwrap(), now.calls.unwrap())
        }

        fn switches(&self, output: Output) -> usize {
            self.calls.borrow().iter().filter(|(o, _)| *o == output).count()
        }
    }

    impl Outputs for Fake {
        fn default(&self, output: Output) -> Option<String> {
            self.now.borrow().get(output).clone()
        }
        fn switch(&self, output: Output, to: &str, _: Option<&str>) -> Result<(), CaptureError> {
            self.set(output, to);
            Ok(())
        }
        fn restore(&self, output: Output, id: &str) -> Result<(), CaptureError> {
            self.set(output, id);
            Ok(())
        }
        fn take_lost(&self, output: Output) -> Option<String> {
            self.lost.borrow_mut().get_mut(output).take()
        }
    }

    fn switch(f: &Fake, h: &mut DefaultHandover, to: &str, calls: bool) -> Switched {
        Switched::to(f, h, (to, "Cable"), PerOutput::default(), calls)
    }

    fn pair(main: &str, calls: &str) -> (String, String) {
        (main.into(), calls.into())
    }

    #[test]
    fn the_device_before_is_restored_unless_it_was_the_target() {
        assert_eq!(restore_target(Some("{a}".into()), "{b}"), Some("{a}".into()));
        assert_eq!(restore_target(Some("{b}".into()), "{b}"), None);
        assert_eq!(restore_target(None, "{b}"), None);
    }

    #[test]
    fn the_output_for_calls_is_left_alone_by_default() {
        assert!(!crate::settings::Settings::default().switch_calls_output);
        let (f, mut h) = (Fake::new("{speakers}", "{usb}"), DefaultHandover::default());
        let mut s = switch(&f, &mut h, "{cable}", false);
        assert_eq!(f.now(), pair("{cable}", "{usb}"));
        s.follow_calls(&f, false);
        s.end(&f, &mut h);
        assert_eq!(f.now(), pair("{speakers}", "{usb}"));
        assert_eq!(f.switches(Output::Calls), 0);
    }

    /// Each goes back to its own device from before (issue #1308)
    #[test]
    fn the_output_for_calls_is_switched_and_restored_with_the_setting() {
        let (f, mut h) = (Fake::new("{speakers}", "{usb}"), DefaultHandover::default());
        let mut s = switch(&f, &mut h, "{cable}", true);
        assert_eq!(f.now(), pair("{cable}", "{cable}"));
        // Another source: the devices from the start stay the ones to restore
        let keep = std::mem::take(&mut s.restore);
        let mut s = Switched::to(&f, &mut h, ("{monitor}", "Monitor"), keep, true);
        assert_eq!(f.now(), pair("{monitor}", "{monitor}"));
        s.end(&f, &mut h);
        assert_eq!(f.now(), pair("{speakers}", "{usb}"));
        assert_eq!((s.to, s.restore), (None, PerOutput::default()));
    }

    /// The default output was the device already: only the other is switched,
    /// and only that one is restored
    #[test]
    fn an_output_already_on_the_device_is_not_restored() {
        let (f, mut h) = (Fake::new("{cable}", "{usb}"), DefaultHandover::default());
        let mut s = switch(&f, &mut h, "{cable}", true);
        assert_eq!(s.restore, PerOutput { main: None, calls: Some("{usb}".into()) });
        s.end(&f, &mut h);
        assert_eq!(f.now(), pair("{cable}", "{usb}"));
    }

    #[test]
    fn the_setting_changed_while_it_plays_applies_at_once() {
        let (f, mut h) = (Fake::new("{speakers}", "{usb}"), DefaultHandover::default());
        let mut s = switch(&f, &mut h, "{cable}", false);
        s.follow_calls(&f, true);
        assert_eq!(f.now(), pair("{cable}", "{cable}"));
        s.follow_calls(&f, true);
        assert_eq!(f.switches(Output::Calls), 1, "once");
        s.follow_calls(&f, false);
        assert_eq!(f.now(), pair("{cable}", "{usb}"));
        s.end(&f, &mut h);
        assert_eq!(f.now(), pair("{speakers}", "{usb}"));
        // A session that switched nothing has nothing to follow
        let mut none = Switched::default();
        none.follow_calls(&f, true);
        assert_eq!(f.now(), pair("{speakers}", "{usb}"));
    }

    #[test]
    fn both_outputs_stay_switched_for_a_session_to_the_same_device() {
        let (f, mut h) = (Fake::new("{speakers}", "{usb}"), DefaultHandover::default());
        let mut first = switch(&f, &mut h, "{cable}", true);
        h.next = Some("{cable}".into());
        first.end(&f, &mut h);
        h.next = None;
        assert_eq!(f.now(), pair("{cable}", "{cable}"));
        let mut second = switch(&f, &mut h, "{cable}", true);
        assert_eq!(h, DefaultHandover::default());
        second.end(&f, &mut h);
        assert_eq!(f.now(), pair("{speakers}", "{usb}"));
        // Turned off between the two: the one for calls goes back
        let mut first = switch(&f, &mut h, "{cable}", true);
        h.next = Some("{cable}".into());
        first.end(&f, &mut h);
        h.next = None;
        let mut second = switch(&f, &mut h, "{cable}", false);
        assert_eq!(f.now(), pair("{cable}", "{usb}"));
        second.end(&f, &mut h);
        assert_eq!(f.now(), pair("{speakers}", "{usb}"));
    }

    #[test]
    fn a_restore_the_session_agent_did_not_get_is_taken_over() {
        let (f, mut h) = (Fake::new("{cable}", "{cable}"), DefaultHandover::default());
        *f.lost.borrow_mut() = PerOutput { main: Some("{speakers}".into()), calls: Some("{usb}".into()) };
        switch(&f, &mut h, "{cable}", true).end(&f, &mut h);
        assert_eq!(f.now(), pair("{speakers}", "{usb}"));
    }

    #[test]
    fn the_default_output_stays_switched_for_a_session_to_the_same_device() {
        let main = |id: &str| PerOutput { main: Some(id.to_string()), calls: None };
        // Settings changed: the next session switches to the same device
        let mut h = DefaultHandover { next: Some("{cable}".into()), ..Default::default() };
        assert_eq!(h.end(Output::Main, Some("{cable}"), "{speakers}".into()), None);
        assert_eq!(h.restore, main("{speakers}"));
        // Not left to restore while the next session starts
        assert_eq!(h.unclaimed(), PerOutput::default());
        // It never switched (it failed before): restored when it ends
        h.next = None;
        assert_eq!(h.unclaimed(), main("{speakers}"));
        assert_eq!(h, DefaultHandover::default());
        // Another device next, or no session next: restored now
        let mut h = DefaultHandover { next: Some("{other}".into()), ..Default::default() };
        assert_eq!(h.end(Output::Main, Some("{cable}"), "{speakers}".into()).as_deref(), Some("{speakers}"));
        let mut h = DefaultHandover::default();
        assert_eq!(h.end(Output::Main, Some("{cable}"), "{speakers}".into()).as_deref(), Some("{speakers}"));
        assert_eq!(h, DefaultHandover::default());
    }
}
