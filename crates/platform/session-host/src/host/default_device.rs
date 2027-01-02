//! Group `default_device`: switching Windows' default output and input and
//! restoring them, and reading the default input.
//!
//! The agent holds what the core switched on the user's behalf: "the
//! default output is ours, the device before was R" and "the default
//! input is our cable for these roles, each role's device before was ...".
//! When the core goes away (exits or dies), the agent restores both, as the
//! core's own guards do when a session ends. The core keeps the same
//! (remote.rs) and gives it to each new agent: an agent that died while a
//! switch was held is replaced by one that applies the switch again and
//! holds it, and a restore the dead agent did not get is done by the next.
//!
//! The requests wait at most [`OP_TIMEOUT`]: one that does not reach an
//! agent is kept in the mirror and done when the next agent connects (its
//! handler says [`Event::Ready`]).

use std::time::Duration;

use audio_capture::{CaptureError, EndpointRole};
use serde::{Deserialize, Serialize};

use crate::LocalHost;

#[cfg(windows)]
mod remote;

pub const GROUP: &str = "default_device";

/// How long a switch or restore waits for the agent (a session start waits
/// on it); one that did not get through is done by the next agent
pub const OP_TIMEOUT: Duration = Duration::from_secs(3);

/// A default-device role on the wire
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Console,
    Multimedia,
    Communications,
}

impl From<EndpointRole> for Role {
    fn from(r: EndpointRole) -> Role {
        match r {
            EndpointRole::Console => Role::Console,
            EndpointRole::Multimedia => Role::Multimedia,
            EndpointRole::Communications => Role::Communications,
        }
    }
}

impl From<Role> for EndpointRole {
    fn from(r: Role) -> EndpointRole {
        match r {
            Role::Console => EndpointRole::Console,
            Role::Multimedia => EndpointRole::Multimedia,
            Role::Communications => EndpointRole::Communications,
        }
    }
}

/// The default outputs Windows keeps apart, each switched and restored on
/// its own
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// What apps play to (Console and Multimedia)
    Main,
    /// What call apps play to (Communications), switched only on request
    /// (issue #1308)
    Calls,
}

impl Output {
    pub const ALL: [Output; 2] = [Output::Main, Output::Calls];
}

/// One value for each [`Output`]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PerOutput<T> {
    pub main: T,
    pub calls: T,
}

impl<T> PerOutput<T> {
    pub fn get(&self, output: Output) -> &T {
        match output {
            Output::Main => &self.main,
            Output::Calls => &self.calls,
        }
    }

    pub fn get_mut(&mut self, output: Output) -> &mut T {
        match output {
            Output::Main => &mut self.main,
            Output::Calls => &mut self.calls,
        }
    }
}

/// A default output switched to `to`; `restore` is the device before
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderHold {
    pub to: String,
    pub restore: String,
}

/// The default input switched to `ours` for the roles in `restore`, each
/// with its device before (restored only while ours is still the default)
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureHold {
    pub ours: String,
    pub restore: Vec<(Role, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Makes `to` the default output and holds `restore` (None: nothing to
    /// restore). Reply: null, or a failure with the capture error
    SwitchRender { to: String, restore: Option<String> },
    /// Makes `id` the default output again; nothing held any more. Reply
    /// as for `switch_render`
    RestoreRender { id: String },
    /// As `switch_render`, for the output calls use
    SwitchCalls { to: String, restore: Option<String> },
    /// As `restore_render`, for the output calls use
    RestoreCalls { id: String },
    /// The output calls use. Reply: `Option<String>`
    DefaultCalls,
    /// Reply: `Option<String>`
    DefaultCapture { role: Role },
    /// The recording side of a render endpoint. Reply: `Option<String>`
    PairedCapture { render: String },
    /// Reply as for `switch_render`
    SetCapture { id: String, role: Role },
    /// Holds `hold` (None: nothing). `apply`: makes `ours` the default for
    /// its roles again first. Reply: null
    HoldCapture { hold: Option<CaptureHold>, apply: bool },
    /// Restores `hold`'s roles that are still ours; nothing held any more.
    /// Reply: null
    ReleaseCapture { hold: CaptureHold },
    /// Forgets any held render-output restore without changing the default
    /// output (e.g. after disconnect fallback). Reply: null
    ClearRenderHold,
}

impl Request {
    /// Makes `to` the default `output` and holds `restore`
    #[cfg(windows)]
    fn switch(output: Output, to: &str, restore: Option<&str>) -> Request {
        let (to, restore) = (to.to_string(), restore.map(str::to_string));
        match output {
            Output::Main => Request::SwitchRender { to, restore },
            Output::Calls => Request::SwitchCalls { to, restore },
        }
    }

    /// Makes `id` the default `output` again
    #[cfg(windows)]
    fn restore(output: Output, id: &str) -> Request {
        let id = id.to_string();
        match output {
            Output::Main => Request::RestoreRender { id },
            Output::Calls => Request::RestoreCalls { id },
        }
    }
}

/// What the agent's handler sends unasked
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// A new connection's handler is up: the core gives it what it holds
    Ready,
}

/// The facade's default-device methods. They block until Windows (or the
/// agent) answers: not for the BTstack thread or an audio thread.
pub trait DefaultDeviceHost {
    /// Makes `to` the default `output` device. `restore`: the device to
    /// restore if the core goes away (None: nothing to restore). Changes the
    /// user's setting: the caller restores it with
    /// [`DefaultDeviceHost::restore_render_default`].
    fn switch_render_default(&self, output: Output, to: &str, restore: Option<&str>) -> Result<(), CaptureError>;
    /// Makes `id` the default `output` device again, ending the switch
    fn restore_render_default(&self, output: Output, id: &str) -> Result<(), CaptureError>;
    /// The ID of the output device calls use by default
    fn default_calls_device(&self) -> Option<String>;
    /// The default input device's ID for `role`
    fn default_capture_device(&self, role: EndpointRole) -> Option<String>;
    /// The capture endpoint paired with the render endpoint `render_id`
    fn paired_capture_device(&self, render_id: &str) -> Option<String>;
    /// Makes `id` the default input device for `role`
    fn set_default_capture_device(&self, id: &str, role: EndpointRole) -> Result<(), CaptureError>;
    /// What the default-input switch holds after each change: `ours` for
    /// the roles in `restore`, each with its device before (None: nothing
    /// switched). Kept to be restored if the core goes away.
    fn hold_capture_default(&self, ours: Option<&str>, restore: &[(EndpointRole, String)]);
    /// Forgets any held render-output restore without changing the default output.
    fn clear_render_hold(&self) {}
}

impl DefaultDeviceHost for LocalHost {
    fn switch_render_default(&self, output: Output, to: &str, _restore: Option<&str>) -> Result<(), CaptureError> {
        match output {
            Output::Main => audio_capture::set_default_render_device(to),
            Output::Calls => audio_devices::set_default_communications_device(to),
        }
    }

    fn restore_render_default(&self, output: Output, id: &str) -> Result<(), CaptureError> {
        self.switch_render_default(output, id, None)
    }

    fn default_calls_device(&self) -> Option<String> {
        audio_devices::default_communications_device()
    }

    fn default_capture_device(&self, role: EndpointRole) -> Option<String> {
        audio_capture::default_capture_device(role)
    }

    fn paired_capture_device(&self, render_id: &str) -> Option<String> {
        audio_capture::paired_capture_device(render_id)
    }

    fn set_default_capture_device(&self, id: &str, role: EndpointRole) -> Result<(), CaptureError> {
        audio_capture::set_default_capture_device(id, role)
    }

    // In this process the core's own guards restore (nothing outlives it)
    fn hold_capture_default(&self, _ours: Option<&str>, _restore: &[(EndpointRole, String)]) {}
}

/// [`DefaultDeviceHost::switch_render_default`] of this process's host
pub fn switch_render_default(output: Output, to: &str, restore: Option<&str>) -> Result<(), CaptureError> {
    DefaultDeviceHost::switch_render_default(crate::host(), output, to, restore)
}

/// [`DefaultDeviceHost::restore_render_default`] of this process's host
pub fn restore_render_default(output: Output, id: &str) -> Result<(), CaptureError> {
    DefaultDeviceHost::restore_render_default(crate::host(), output, id)
}

/// [`DefaultDeviceHost::default_calls_device`] of this process's host
pub fn default_calls_device() -> Option<String> {
    DefaultDeviceHost::default_calls_device(crate::host())
}

/// [`DefaultDeviceHost::clear_render_hold`] of this process's host
pub fn clear_render_hold() {
    DefaultDeviceHost::clear_render_hold(crate::host());
}

/// A restore of the default `output` that no agent got yet (the agent was
/// lost), taken by the caller as the device to restore after its own switch
#[cfg(windows)]
pub fn take_lost_restore(output: Output) -> Option<String> {
    remote::take_lost_restore(output)
}

/// A restore of the default output that got lost: none, there is no agent
/// here to lose it
#[cfg(not(windows))]
pub fn take_lost_restore(_output: Output) -> Option<String> {
    None
}

/// [`DefaultDeviceHost::default_capture_device`] of this process's host
pub fn default_capture_device(role: EndpointRole) -> Option<String> {
    DefaultDeviceHost::default_capture_device(crate::host(), role)
}

/// [`DefaultDeviceHost::paired_capture_device`] of this process's host
pub fn paired_capture_device(render_id: &str) -> Option<String> {
    DefaultDeviceHost::paired_capture_device(crate::host(), render_id)
}

/// [`DefaultDeviceHost::set_default_capture_device`] of this process's host
pub fn set_default_capture_device(id: &str, role: EndpointRole) -> Result<(), CaptureError> {
    DefaultDeviceHost::set_default_capture_device(crate::host(), id, role)
}

/// [`DefaultDeviceHost::hold_capture_default`] of this process's host
pub fn hold_capture_default(ours: Option<&str>, restore: &[(EndpointRole, String)]) {
    DefaultDeviceHost::hold_capture_default(crate::host(), ours, restore)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_have_a_stable_shape() {
        let json = serde_json::to_string(&Request::SwitchRender { to: "{a}".into(), restore: Some("{b}".into()) }).unwrap();
        assert_eq!(json, r#"{"op":"switch_render","to":"{a}","restore":"{b}"}"#);
        let json = serde_json::to_string(&Request::SwitchCalls { to: "{a}".into(), restore: None }).unwrap();
        assert_eq!(json, r#"{"op":"switch_calls","to":"{a}","restore":null}"#);
        let json = serde_json::to_string(&Request::DefaultCapture { role: Role::Communications }).unwrap();
        assert_eq!(json, r#"{"op":"default_capture","role":"communications"}"#);
        assert_eq!(serde_json::to_string(&Event::Ready).unwrap(), r#"{"kind":"ready"}"#);
        for r in EndpointRole::ALL {
            assert_eq!(EndpointRole::from(Role::from(r)), r);
        }
    }
}
