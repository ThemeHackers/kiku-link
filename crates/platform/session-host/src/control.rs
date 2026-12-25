//! The device control the core's volume logic works against: an output
//! device's volume and mute ([`Endpoint`]) and the default input
//! ([`InputEndpoints`]), each a trait with Windows behind it
//! ([`WindowsEndpoints`], [`WindowsInputs`]) and fakes in the core's tests.
//! It is no group of its own: the calls go to the groups
//! [`volume`](crate::volume) and [`default_device`](crate::default_device).
//!
//! When to sync, mute or switch is the core's (volume_sync.rs,
//! mute_output.rs, default_input.rs); nothing here decides that.

use audio_capture::{EndpointRole as Role, EndpointVolume};

/// The log target [`WindowsInputs`] had in bluecaster-core, which log
/// filters match on
const INPUT_LOG_TARGET: &str = "bluecaster_core::default_input";

/// The Windows side: the master volume of one output device
pub trait Endpoint {
    /// The endpoint ID this volume belongs to
    fn device_id(&self) -> &str;
    /// Master volume scalar 0.0..=1.0 (the Windows slider); None if it
    /// cannot be read (device removed, ...)
    fn volume(&self) -> Option<f32>;
    /// Sets the master volume scalar; false if it failed
    fn set_volume(&self, scalar: f32) -> bool;
    /// The volume it had is given back when syncing stops (not for the
    /// simulated volume, as in v1)
    fn restores(&self) -> bool {
        true
    }
    /// Whether the device is muted; None if it cannot be read
    fn muted(&self) -> Option<bool> {
        None
    }
    /// Sets the device's mute; false if it failed
    fn set_muted(&self, _muted: bool) -> bool {
        false
    }
    /// Whether a mute set here is kept by the endpoint's side itself (the
    /// session agent mutes it again after Windows' keys and reports them,
    /// [`crate::volume::on_mute_key`]); false: the caller watches
    fn keeps_mute(&self) -> bool {
        false
    }
    /// Shows Windows' volume indicator, which is the default output's, with
    /// a volume key (`win_sys::volume_indicator`): Volume Up if `up`.
    /// False if it was not shown.
    fn show_indicator(&self, _up: bool) -> bool {
        false
    }
}

/// Opens [`Endpoint`]s and tells which device is the default output
pub trait EndpointProvider {
    type Endpoint: Endpoint;
    /// ID of the default output device (Console role), if there is one
    fn default_device(&self) -> Option<String>;
    /// Opens the volume of this endpoint
    fn open(&self, device_id: &str) -> Result<Self::Endpoint, String>;
}

/// The real endpoints, through the session host: in this process (COM on
/// the calling thread) or in the session agent, which watches them and
/// reports changes, so reading them on every tick asks nothing
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsEndpoints;

impl Endpoint for EndpointVolume {
    fn device_id(&self) -> &str {
        EndpointVolume::device_id(self)
    }

    fn volume(&self) -> Option<f32> {
        EndpointVolume::volume(self).ok()
    }

    fn set_volume(&self, scalar: f32) -> bool {
        EndpointVolume::set_volume(self, scalar).is_ok()
    }

    fn muted(&self) -> Option<bool> {
        EndpointVolume::muted(self).ok()
    }

    fn set_muted(&self, muted: bool) -> bool {
        EndpointVolume::set_muted(self, muted).is_ok()
    }

    fn show_indicator(&self, up: bool) -> bool {
        crate::system::show_volume_indicator(up)
    }
}

impl Endpoint for crate::volume::OutputVolume {
    fn device_id(&self) -> &str {
        crate::volume::OutputVolume::device_id(self)
    }

    fn volume(&self) -> Option<f32> {
        crate::volume::OutputVolume::volume(self)
    }

    fn set_volume(&self, scalar: f32) -> bool {
        crate::volume::OutputVolume::set_volume(self, scalar)
    }

    fn muted(&self) -> Option<bool> {
        crate::volume::OutputVolume::muted(self)
    }

    fn set_muted(&self, muted: bool) -> bool {
        crate::volume::OutputVolume::set_muted(self, muted)
    }

    fn keeps_mute(&self) -> bool {
        crate::volume::OutputVolume::keeps_mute(self)
    }

    fn show_indicator(&self, up: bool) -> bool {
        crate::volume::OutputVolume::show_indicator(self, up)
    }
}

impl EndpointProvider for WindowsEndpoints {
    type Endpoint = crate::volume::OutputVolume;

    fn default_device(&self) -> Option<String> {
        crate::volume::default_output()
    }

    fn open(&self, device_id: &str) -> Result<crate::volume::OutputVolume, String> {
        crate::volume::open_output_volume(device_id)
    }
}

/// One output device's volume in this process, kept open between looks: for
/// a thread that looks at the device every few milliseconds
#[derive(Default)]
pub struct LocalEndpoint(Option<EndpointVolume>);

impl LocalEndpoint {
    /// The volume of `device_id`, opened when another device was open. None
    /// if it cannot be opened (tried again at the next look).
    pub fn device(&mut self, device_id: &str) -> Option<&EndpointVolume> {
        if self.0.as_ref().map(EndpointVolume::device_id) != Some(device_id) {
            self.0 = EndpointVolume::open(Some(device_id)).ok();
        }
        self.0.as_ref()
    }

    pub fn close(&mut self) {
        self.0 = None;
    }
}

/// Windows' capture endpoints, behind a trait so the logic is tested with
/// fakes
pub trait InputEndpoints: Send + Sync {
    /// The default input device's ID for `role`
    fn default_input(&self, role: Role) -> Option<String>;
    /// The recording side of the render endpoint `render_id`
    fn capture_side(&self, render_id: &str) -> Option<String>;
    /// Makes `id` the default input for `role`; false when it failed
    fn set_default_input(&self, id: &str, role: Role) -> bool;
    /// What is switched after each change: `ours` for the roles in
    /// `restore`, each with its device before (None: nothing). The session
    /// agent restores it if the core goes away.
    fn held(&self, ours: Option<&str>, restore: &[(Role, String)]) {
        let _ = (ours, restore);
    }
}

/// Windows' own endpoints (through the session host)
pub struct WindowsInputs;

impl InputEndpoints for WindowsInputs {
    fn default_input(&self, role: Role) -> Option<String> {
        crate::default_device::default_capture_device(role)
    }

    fn capture_side(&self, render_id: &str) -> Option<String> {
        crate::default_device::paired_capture_device(render_id)
    }

    fn set_default_input(&self, id: &str, role: Role) -> bool {
        match crate::default_device::set_default_capture_device(id, role) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(target: INPUT_LOG_TARGET, "default input: could not switch ({role:?}): {e}");
                false
            }
        }
    }

    fn held(&self, ours: Option<&str>, restore: &[(Role, String)]) {
        crate::default_device::hold_capture_default(ours, restore);
    }
}
