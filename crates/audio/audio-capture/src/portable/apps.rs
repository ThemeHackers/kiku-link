//! Application capture helpers where BlueCaster cannot capture an app yet.

use crate::audio_app::AudioApp;

/// Whether BlueCaster can capture a single application here
pub fn app_capture_supported() -> bool {
    false
}

/// Apps that play audio
pub fn audio_apps() -> Vec<AudioApp> {
    Vec::new()
}

/// Process ID of the running app `exe`: never found, so nothing tries to
/// attach to it
pub fn find_process(_exe: &str) -> Option<u32> {
    None
}

/// Whether the process has exited. [`find_process`] gives out no process, so
/// there is none to watch: the answer is the one for an unknown process
pub fn process_exited(_process_id: u32) -> bool {
    true
}
