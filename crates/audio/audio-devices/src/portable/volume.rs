//! The device volume where BlueCaster has no code for it: it cannot be opened.

use std::convert::Infallible;

use crate::CaptureError;

/// Master volume and mute of an output device. [`EndpointVolume::open`]
/// always fails, so no value of this type exists
#[derive(Debug)]
pub struct EndpointVolume {
    never: Infallible,
}

impl EndpointVolume {
    pub fn open(_device_id: Option<&str>) -> Result<EndpointVolume, CaptureError> {
        Err(CaptureError::Unsupported("the device volume"))
    }

    /// The device this volume belongs to
    pub fn device_id(&self) -> &str {
        match self.never {}
    }

    /// Master volume scalar, 0.0..=1.0
    pub fn volume(&self) -> Result<f32, CaptureError> {
        match self.never {}
    }

    /// Set the master volume scalar (clamped to 0.0..=1.0)
    pub fn set_volume(&self, _level: f32) -> Result<(), CaptureError> {
        match self.never {}
    }

    pub fn muted(&self) -> Result<bool, CaptureError> {
        match self.never {}
    }

    pub fn set_muted(&self, _muted: bool) -> Result<(), CaptureError> {
        match self.never {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_volume_cannot_be_opened() {
        assert!(matches!(EndpointVolume::open(None), Err(CaptureError::Unsupported(_))));
        assert!(matches!(EndpointVolume::open(Some("x")), Err(CaptureError::Unsupported(_))));
    }
}
