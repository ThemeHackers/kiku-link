//! usbip-win2 on other systems than Windows: there is none to install.

use ipc::ErrorInfo;

use crate::state::bad_request;

pub fn installed() -> Option<bool> {
    None
}

pub fn install() -> Result<bool, ErrorInfo> {
    Err(bad_request("usbip.install_failed", "adapter.install_usbip", "only available on Windows".into()))
}
