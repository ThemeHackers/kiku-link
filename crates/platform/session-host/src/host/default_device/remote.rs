//! [`DefaultDeviceHost`] through the session agent, with what the core keeps
//! to give to a new agent ([`Mirror`]).

use std::sync::{Arc, Mutex, MutexGuard, Weak};

use audio_capture::{CaptureError, EndpointRole};
use serde_json::Value;

use super::{CaptureHold, DefaultDeviceHost, Event, GROUP, OP_TIMEOUT, Output, PerOutput, RenderHold, Request, Role};
use crate::host::devices::capture_error;
use crate::hub::Hub;
use crate::wire::{decode, decode_reply, to_body};
use crate::{HostError, RemoteHost};

/// How the mirror reaches the agent (the hub, or a fake in tests)
pub(crate) trait Agent {
    fn call(&self, request: &Request) -> Result<Value, HostError>;
}

struct HubAgent<'a>(&'a Hub);

impl Agent for HubAgent<'_> {
    fn call(&self, request: &Request) -> Result<Value, HostError> {
        self.0.request_on(GROUP, to_body(request), OP_TIMEOUT).map(|(v, _)| v)
    }
}

/// Whether a request got to an agent (its handler answered, even with an
/// error); one that timed out may have, and is given to the next agent too
fn reached(r: &Result<Value, HostError>) -> bool {
    matches!(r, Ok(_) | Err(HostError::Remote(_)))
}

fn unit(r: Result<Value, HostError>) -> Result<(), CaptureError> {
    r.and_then(decode_reply::<()>).map_err(capture_error)
}

/// What the core holds through the agent, to give to a new agent
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Mirror {
    render: PerOutput<Option<RenderHold>>,
    /// A restore that did not reach an agent: the next one does it, unless
    /// the next switch takes it as its device to restore
    lost_restore: PerOutput<Option<String>>,
    capture: Option<CaptureHold>,
    /// A release of which a step did not reach an agent
    lost_release: Option<CaptureHold>,
    /// A capture switch or restore did not reach an agent since the last
    /// hold
    capture_failed: bool,
}

impl Mirror {
    const fn new() -> Mirror {
        Mirror {
            render: PerOutput { main: None, calls: None },
            lost_restore: PerOutput { main: None, calls: None },
            capture: None,
            lost_release: None,
            capture_failed: false,
        }
    }

    fn switch_render(
        &mut self,
        agent: &dyn Agent,
        output: Output,
        to: &str,
        restore: Option<&str>,
    ) -> Result<(), CaptureError> {
        // Held even when the switch fails: Windows may have switched one
        // role before the other failed (the guard restores it too)
        *self.render.get_mut(output) = restore.map(|r| RenderHold { to: to.to_string(), restore: r.to_string() });
        unit(agent.call(&Request::switch(output, to, restore)))
    }

    fn restore_render(&mut self, agent: &dyn Agent, output: Output, id: &str) -> Result<(), CaptureError> {
        *self.render.get_mut(output) = None;
        let r = agent.call(&Request::restore(output, id));
        if !reached(&r) {
            tracing::info!("default output ({output:?}): the restore waits for the next session agent");
            *self.lost_restore.get_mut(output) = Some(id.to_string());
        }
        unit(r)
    }

    fn clear_render(&mut self, agent: &dyn Agent) {
        *self.render.get_mut(Output::Main) = None;
        *self.lost_restore.get_mut(Output::Main) = None;
        let _ = agent.call(&Request::ClearRenderHold);
    }

    fn set_capture(&mut self, agent: &dyn Agent, id: &str, role: Role) -> Result<(), CaptureError> {
        let r = agent.call(&Request::SetCapture { id: id.to_string(), role });
        if !reached(&r) {
            self.capture_failed = true;
        }
        unit(r)
    }

    fn hold_capture(&mut self, agent: &dyn Agent, hold: Option<CaptureHold>) {
        let before = std::mem::replace(&mut self.capture, hold.clone());
        let failed = std::mem::take(&mut self.capture_failed);
        match (hold, before) {
            // A release that did not get through in full: the agent
            // restores what is still ours (this one, or the next)
            (None, Some(before)) if failed => {
                if !reached(&agent.call(&Request::ReleaseCapture { hold: before.clone() })) {
                    tracing::info!("default input: the restore waits for the next session agent");
                    self.lost_release = Some(before);
                }
            }
            (hold, _) => {
                // `failed`: a switch that did not get through is applied
                // again (by this agent, or the next one when it connects)
                let _ = agent.call(&Request::HoldCapture { hold, apply: failed });
            }
        }
    }

    /// A new agent connected: it does what the last one did not get, and
    /// holds (and applies again) what is switched
    fn resync(&mut self, agent: &dyn Agent) {
        if self.render == PerOutput::default()
            && self.lost_restore == PerOutput::default()
            && self.capture.is_none()
            && self.lost_release.is_none()
        {
            return;
        }
        let mut lost = 0;
        for output in Output::ALL {
            let restore = self.lost_restore.get_mut(output);
            if let Some(id) = restore.take()
                && !reached(&agent.call(&Request::restore(output, &id)))
            {
                *restore = Some(id);
                lost += 1;
            }
            if let Some(h) = self.render.get(output)
                && !reached(&agent.call(&Request::switch(output, &h.to, Some(&h.restore))))
            {
                lost += 1;
            }
        }
        if let Some(hold) = self.lost_release.take()
            && !reached(&agent.call(&Request::ReleaseCapture { hold: hold.clone() }))
        {
            self.lost_release = Some(hold);
            lost += 1;
        }
        if let Some(hold) = &self.capture {
            if reached(&agent.call(&Request::HoldCapture { hold: Some(hold.clone()), apply: true })) {
                self.capture_failed = false;
            } else {
                lost += 1;
            }
        }
        tracing::info!(
            "default devices: given to the new session agent (output held: {}, for calls: {}, input held: {}, {lost} not delivered)",
            self.render.main.is_some(),
            self.render.calls.is_some(),
            self.capture.is_some()
        );
    }
}

static MIRROR: Mutex<Mirror> = Mutex::new(Mirror::new());
/// The hub whose agents get [`MIRROR`]
static ATTACHED: Mutex<Option<Weak<Hub>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives the mirror to each new agent of `hub` (once per hub; a new hub
/// starts with an empty mirror)
fn attach(hub: &Arc<Hub>) {
    let mut attached = lock(&ATTACHED);
    if attached.as_ref().and_then(Weak::upgrade).is_some_and(|h| Arc::ptr_eq(&h, hub)) {
        return;
    }
    *attached = Some(Arc::downgrade(hub));
    *lock(&MIRROR) = Mirror::default();
    let weak = Arc::downgrade(hub);
    // On the hub's thread: the requests run on a thread of their own
    hub.on_event(GROUP, move |body| {
        if decode::<Event>(body) != Ok(Event::Ready) {
            return;
        }
        let weak = weak.clone();
        let spawned = std::thread::Builder::new().name("default-device-sync".into()).spawn(move || {
            if let Some(hub) = weak.upgrade() {
                lock(&MIRROR).resync(&HubAgent(&hub));
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("default devices: not given to the new session agent: {e}");
        }
    });
}

impl RemoteHost {
    fn mirror(&self, f: impl FnOnce(&mut Mirror, &dyn Agent) -> Result<(), CaptureError>) -> Result<(), CaptureError> {
        attach(&self.hub);
        f(&mut lock(&MIRROR), &HubAgent(&self.hub))
    }
}

impl DefaultDeviceHost for RemoteHost {
    fn switch_render_default(&self, output: Output, to: &str, restore: Option<&str>) -> Result<(), CaptureError> {
        self.mirror(|m, a| m.switch_render(a, output, to, restore))
    }

    fn restore_render_default(&self, output: Output, id: &str) -> Result<(), CaptureError> {
        self.mirror(|m, a| m.restore_render(a, output, id))
    }

    fn default_calls_device(&self) -> Option<String> {
        HubAgent(&self.hub).call(&Request::DefaultCalls).and_then(decode_reply).unwrap_or_else(|e| {
            tracing::warn!("session host: default output for calls not read: {e}");
            None
        })
    }

    fn clear_render_hold(&self) {
        let _ = self.mirror(|m, a| {
            m.clear_render(a);
            Ok(())
        });
    }

    fn default_capture_device(&self, role: EndpointRole) -> Option<String> {
        let request = Request::DefaultCapture { role: role.into() };
        HubAgent(&self.hub).call(&request).and_then(decode_reply).unwrap_or_else(|e| {
            tracing::warn!("session host: default input not read: {e}");
            None
        })
    }

    fn paired_capture_device(&self, render_id: &str) -> Option<String> {
        let request = Request::PairedCapture { render: render_id.to_string() };
        HubAgent(&self.hub).call(&request).and_then(decode_reply).unwrap_or_else(|e| {
            tracing::warn!("session host: recording side not read: {e}");
            None
        })
    }

    fn set_default_capture_device(&self, id: &str, role: EndpointRole) -> Result<(), CaptureError> {
        self.mirror(|m, a| m.set_capture(a, id, role.into()))
    }

    fn hold_capture_default(&self, ours: Option<&str>, restore: &[(EndpointRole, String)]) {
        let hold = ours.map(|ours| CaptureHold {
            ours: ours.to_string(),
            restore: restore.iter().map(|(r, id)| ((*r).into(), id.clone())).collect(),
        });
        let _ = self.mirror(|m, a| {
            m.hold_capture(a, hold);
            Ok(())
        });
    }
}

/// [`super::take_lost_restore`]
pub(super) fn take_lost_restore(output: Output) -> Option<String> {
    lock(&MIRROR).lost_restore.get_mut(output).take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::WireError;
    use std::cell::RefCell;

    /// Records the requests; answers null, or fails as told
    #[derive(Default)]
    struct Fake {
        sent: RefCell<Vec<Request>>,
        lost: bool,
    }

    impl Agent for Fake {
        fn call(&self, request: &Request) -> Result<Value, HostError> {
            self.sent.borrow_mut().push(request.clone());
            if self.lost { Err(HostError::AgentLost) } else { Ok(Value::Null) }
        }
    }

    fn lost() -> Fake {
        Fake { lost: true, ..Fake::default() }
    }

    fn switch(to: &str, restore: Option<&str>) -> Request {
        Request::SwitchRender { to: to.into(), restore: restore.map(Into::into) }
    }

    fn cable(restore: &[(Role, &str)]) -> CaptureHold {
        CaptureHold {
            ours: "{cable-out}".into(),
            restore: restore.iter().map(|(r, id)| (*r, id.to_string())).collect(),
        }
    }

    #[test]
    fn a_held_switch_is_applied_again_by_the_next_agent() {
        let mut m = Mirror::default();
        m.switch_render(&Fake::default(), Output::Main, "{bt}", Some("{speakers}")).unwrap();
        // The agent died; the next one switches again and holds the same
        let next = Fake::default();
        m.resync(&next);
        assert_eq!(*next.sent.borrow(), [switch("{bt}", Some("{speakers}"))]);
        // Restored: the agent after that gets nothing
        m.restore_render(&next, Output::Main, "{speakers}").unwrap();
        let after = Fake::default();
        m.resync(&after);
        assert!(after.sent.borrow().is_empty());
    }

    #[test]
    fn a_switch_that_did_not_get_through_is_held_for_the_next_agent() {
        let mut m = Mirror::default();
        assert!(matches!(m.switch_render(&lost(), Output::Main, "{bt}", Some("{speakers}")), Err(CaptureError::Agent(_))));
        let next = Fake::default();
        m.resync(&next);
        assert_eq!(*next.sent.borrow(), [switch("{bt}", Some("{speakers}"))]);
        // Nothing to restore: nothing held
        let mut m = Mirror::default();
        m.switch_render(&Fake::default(), Output::Main, "{bt}", None).unwrap();
        let next = Fake::default();
        m.resync(&next);
        assert!(next.sent.borrow().is_empty());
    }

    #[test]
    fn a_lost_restore_is_done_by_the_next_agent() {
        let mut m = Mirror::default();
        m.switch_render(&Fake::default(), Output::Main, "{bt}", Some("{speakers}")).unwrap();
        assert!(m.restore_render(&lost(), Output::Main, "{speakers}").is_err());
        // No agent for this one either: kept
        m.resync(&lost());
        let next = Fake::default();
        m.resync(&next);
        assert_eq!(*next.sent.borrow(), [Request::RestoreRender { id: "{speakers}".into() }]);
        assert_eq!(m, Mirror::default());
    }

    /// The two outputs are held, restored and made up for apart (issue #1308)
    #[test]
    fn the_output_for_calls_is_held_on_its_own() {
        let mut m = Mirror::default();
        let agent = Fake::default();
        m.switch_render(&agent, Output::Main, "{bt}", Some("{speakers}")).unwrap();
        m.switch_render(&agent, Output::Calls, "{bt}", Some("{usb}")).unwrap();
        let calls = Request::SwitchCalls { to: "{bt}".into(), restore: Some("{usb}".into()) };
        assert_eq!(*agent.sent.borrow(), [switch("{bt}", Some("{speakers}")), calls.clone()]);
        // Only the main one is restored: the next agent holds the other
        m.restore_render(&agent, Output::Main, "{speakers}").unwrap();
        let next = Fake::default();
        m.resync(&next);
        assert_eq!(*next.sent.borrow(), [calls]);
        // Its restore did not get through: the agent after that does it
        assert!(m.restore_render(&lost(), Output::Calls, "{usb}").is_err());
        let after = Fake::default();
        m.resync(&after);
        assert_eq!(*after.sent.borrow(), [Request::RestoreCalls { id: "{usb}".into() }]);
        assert_eq!(m, Mirror::default());
    }

    #[test]
    fn the_input_hold_follows_and_a_failed_release_is_finished() {
        let mut m = Mirror::default();
        let agent = Fake::default();
        let hold = cable(&[(Role::Console, "{pc-mic}"), (Role::Communications, "{usb}")]);
        m.hold_capture(&agent, Some(hold.clone()));
        assert_eq!(*agent.sent.borrow(), [Request::HoldCapture { hold: Some(hold.clone()), apply: false }]);
        // The release's restores did not get through, nor the release
        assert!(m.set_capture(&lost(), "{pc-mic}", Role::Console).is_err());
        m.hold_capture(&lost(), None);
        assert_eq!(m.lost_release, Some(hold.clone()));
        let next = Fake::default();
        m.resync(&next);
        assert_eq!(*next.sent.borrow(), [Request::ReleaseCapture { hold }]);
        assert_eq!(m, Mirror::default());
    }

    #[test]
    fn a_switched_input_is_applied_again_by_the_next_agent() {
        let mut m = Mirror::default();
        // The switch's requests did not get through
        assert!(m.set_capture(&lost(), "{cable-out}", Role::Console).is_err());
        let hold = cable(&[(Role::Console, "{pc-mic}")]);
        let agent = lost();
        m.hold_capture(&agent, Some(hold.clone()));
        assert_eq!(*agent.sent.borrow(), [Request::HoldCapture { hold: Some(hold.clone()), apply: true }]);
        let next = Fake::default();
        m.resync(&next);
        assert_eq!(*next.sent.borrow(), [Request::HoldCapture { hold: Some(hold), apply: true }]);
        // Released in full: the agent gets the empty hold
        let agent = Fake::default();
        m.hold_capture(&agent, None);
        assert_eq!(*agent.sent.borrow(), [Request::HoldCapture { hold: None, apply: false }]);
        assert_eq!(m, Mirror::default());
    }

    #[test]
    fn the_agents_errors_are_capture_errors() {
        struct Refuses;
        impl Agent for Refuses {
            fn call(&self, _: &Request) -> Result<Value, HostError> {
                let e = audio_capture::CaptureWireError::from(&CaptureError::DeviceNotFound("x".into()));
                Err(HostError::Remote(WireError::failed("switch", &e)))
            }
        }
        let mut m = Mirror::default();
        assert!(matches!(m.switch_render(&Refuses, Output::Main, "{bt}", Some("{a}")), Err(CaptureError::DeviceNotFound(_))));
        // It got to the agent: no restore left for the next one
        assert!(m.restore_render(&Refuses, Output::Main, "{a}").is_err());
        assert_eq!(m.lost_restore, PerOutput::default());
    }

    #[test]
    fn clear_render_drops_held_and_lost_restore() {
        let mut m = Mirror::default();
        m.switch_render(&Fake::default(), Output::Main, "{bt}", Some("{speakers}")).unwrap();
        assert!(m.restore_render(&lost(), Output::Main, "{speakers}").is_err());
        assert!(m.lost_restore.get(Output::Main).is_some());
        let agent = Fake::default();
        m.clear_render(&agent);
        assert_eq!(*agent.sent.borrow(), [Request::ClearRenderHold]);
        assert_eq!(m, Mirror::default());
        let next = Fake::default();
        m.resync(&next);
        assert!(next.sent.borrow().is_empty());
    }
}
