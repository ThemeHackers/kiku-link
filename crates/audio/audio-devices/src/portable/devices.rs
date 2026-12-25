//! The device functions where BlueCaster cannot reach the devices yet: the
//! lists are empty, there is no default device, and what would change or
//! read a device returns [`CaptureError::Unsupported`].

pub use crate::volume::EndpointVolume;
use crate::{CaptureError, DeviceInfo, EndpointRole, MixFormat};

/// Output devices
pub fn render_devices() -> Result<Vec<DeviceInfo>, CaptureError> {
    Ok(Vec::new())
}

/// Input devices
pub fn capture_devices() -> Result<Vec<DeviceInfo>, CaptureError> {
    Ok(Vec::new())
}

/// ID of the default output device, if there is one
pub fn default_render_device() -> Option<String> {
    None
}

/// Make `id` the default output device
pub fn set_default_render_device(id: &str) -> Result<(), CaptureError> {
    set_default(id, "switching the default output device")
}

/// ID of the default input device, if there is one
pub fn default_capture_device(_role: EndpointRole) -> Option<String> {
    None
}

/// The input side of the virtual output device `id`, if there is one
pub fn paired_capture_device(_id: &str) -> Option<String> {
    None
}

/// Make `id` the default input device
pub fn set_default_capture_device(id: &str, _role: EndpointRole) -> Result<(), CaptureError> {
    set_default(id, "switching the default input device")
}

fn set_default(id: &str, what: &'static str) -> Result<(), CaptureError> {
    if id.is_empty() {
        return Err(CaptureError::DeviceNotFound(String::new()));
    }
    Err(CaptureError::Unsupported(what))
}

/// Whether an application records from the input side of the virtual output
/// device `id`. An error rather than "nobody does", which is not known
pub fn mic_capture_active(_id: &str) -> Result<Option<bool>, CaptureError> {
    Err(CaptureError::Unsupported("telling who records"))
}

/// Who records from the input side of `id`, for the log; empty when that
/// cannot be read
pub fn mic_recorders(_id: &str) -> Vec<String> {
    Vec::new()
}

/// Sample rate of an output device (None = the default one); None if it
/// cannot be read
pub fn mix_rate(_device_id: Option<&str>) -> Option<u32> {
    None
}

/// [`MixFormat`] of an output device (None = the default one); None if it
/// cannot be read
pub fn mix_format(_device_id: Option<&str>) -> Option<MixFormat> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_devices_and_no_control_over_them_yet() {
        assert!(render_devices().unwrap().is_empty());
        assert!(capture_devices().unwrap().is_empty());
        assert_eq!(default_render_device(), None);
        assert!(matches!(set_default_render_device(""), Err(CaptureError::DeviceNotFound(_))));
        assert!(matches!(set_default_render_device("x"), Err(CaptureError::Unsupported(_))));
        assert!(matches!(mic_capture_active("x"), Err(CaptureError::Unsupported(_))));
    }
}
