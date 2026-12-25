//! [`CaptureError`] from the errors of the `wasapi` crate.

use crate::CaptureError;

impl CaptureError {
    #[doc(hidden)]
    pub fn from_wasapi(context: &'static str, e: wasapi::WasapiError) -> CaptureError {
        match e {
            wasapi::WasapiError::Windows(w) => Self::windows(context, w.code().0, w.message()),
            other => CaptureError::Wasapi { context, message: other.to_string() },
        }
    }

    #[doc(hidden)]
    pub fn activation(e: &wasapi::WasapiError) -> CaptureError {
        match e {
            wasapi::WasapiError::Windows(w) => {
                CaptureError::Activation { hresult: w.code().0 as u32, message: w.message() }
            }
            other => CaptureError::Activation { hresult: 0, message: other.to_string() },
        }
    }
}
