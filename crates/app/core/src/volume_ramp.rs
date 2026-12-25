//! Smooth volume fade-in after extended silence or initial headphone connect.
//!
//! Global live handle shared by classic A2DP and LE Audio encode threads,
//! updated immediately when a device connects or its profile changes.

use std::sync::LazyLock;

use pipeline::volume_ramp::{VolumeRampHandle, VolumeRampSettings};

static HANDLE: LazyLock<VolumeRampHandle> = LazyLock::new(VolumeRampHandle::default);

/// Shared handle for audio encoding pipelines.
pub fn handle() -> VolumeRampHandle {
    HANDLE.clone()
}

/// Active soft volume ramp settings.
pub fn settings() -> VolumeRampSettings {
    HANDLE.get()
}

/// Applies the profile's soft volume ramp settings (or disables when `None`).
pub fn apply(vr: Option<&ipc::VolumeRamp>) {
    let settings = match vr {
        Some(v) => VolumeRampSettings {
            enabled: v.enabled,
            idle_seconds: v.idle_seconds,
            ramp_ms: v.ramp_ms,
            start_percent: v.start_percent,
            arm_on_connect: v.arm_on_connect,
        },
        None => VolumeRampSettings::default(),
    };
    HANDLE.set(settings);
    if !settings.enabled {
        HANDLE.clear_arm();
    }
}

/// Temporarily bypasses ramping (for example while measurement test tones play).
pub fn set_bypass(bypass: bool) {
    HANDLE.set_bypass(bypass);
}

/// Arms the fade-in for a newly connected playback session when enabled and
/// `arm_on_connect` is turned on.
pub fn arm_for_connect() {
    let s = HANDLE.get();
    if s.enabled && s.arm_on_connect {
        HANDLE.arm();
    } else {
        HANDLE.clear_arm();
    }
}

/// Clears any pending initial-connect arm (e.g. on disconnect or live restart).
pub fn clear_arm() {
    HANDLE.clear_arm();
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline::volume_ramp::{RampStage, VolumeRampProcessor};
    use std::sync::Mutex;

    // These tests share the global handle; serialize them.
    static LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn apply_sets_and_clamps_settings() {
        let _g = LOCK.lock().unwrap();
        let cfg =
            ipc::VolumeRamp { enabled: true, idle_seconds: 45, ramp_ms: 4000, start_percent: 15, arm_on_connect: true };
        apply(Some(&cfg));
        assert_eq!(
            settings(),
            VolumeRampSettings {
                enabled: true,
                idle_seconds: 45,
                ramp_ms: 4000,
                start_percent: 15,
                arm_on_connect: true
            }
        );

        apply(None);
        assert_eq!(settings(), VolumeRampSettings::default());
    }

    #[test]
    fn arm_for_connect_arms_only_when_enabled_and_opted_in() {
        let _g = LOCK.lock().unwrap();
        apply(Some(&ipc::VolumeRamp { enabled: true, arm_on_connect: true, ..ipc::VolumeRamp::default() }));
        arm_for_connect();
        assert_eq!(VolumeRampProcessor::new(handle(), 48_000).stage(), RampStage::Armed);

        apply(Some(&ipc::VolumeRamp { enabled: true, arm_on_connect: false, ..ipc::VolumeRamp::default() }));
        arm_for_connect();
        assert_eq!(VolumeRampProcessor::new(handle(), 48_000).stage(), RampStage::Monitoring);

        apply(None);
    }

    #[test]
    fn set_bypass_toggles_global_bypass_flag() {
        let _g = LOCK.lock().unwrap();
        set_bypass(true);
        assert!(handle().bypass());
        set_bypass(false);
        assert!(!handle().bypass());
    }
}
