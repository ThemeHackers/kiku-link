//! VB-Audio's virtual cables on other systems than Windows: BlueCaster
//! installs and removes none.

use std::path::Path;

use ipc::ErrorInfo;

use crate::state::bad_request;

const WHY: &str = "only available on Windows";

pub fn install() -> Result<bool, ErrorInfo> {
    Err(bad_request("vb_cable.install_failed", "audio.install_vb_cable", WHY.into()))
}

pub fn uninstall(_config: &Path, _hifi: bool) -> Result<bool, ErrorInfo> {
    Err(bad_request("vb_cable.uninstall_failed", "audio.uninstall_cable", WHY.into()))
}
