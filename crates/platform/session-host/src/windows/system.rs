//! What [`crate::LocalHost`] asks of Windows itself, beyond the audio crates.
//! portable/system.rs has the same functions for the other systems.

use std::path::Path;
use std::sync::mpsc;

use le_audio::mcp_model::MediaBackend;
use win_sys::audio_policy::{CaptureSessions, ComApartment};

use crate::elevation::ElevatedError;
use crate::endpoints::{Changed, EndpointsWatch, Msg, stopper};
use crate::media::{Key, smtc};

mod result_file;
use result_file::ResultFile;
mod ui_program;
pub(crate) use ui_program::ui_program;

/// The Run value `name`
pub(crate) fn autostart_get(name: &str) -> Result<Option<String>, String> {
    win_sys::autostart::get(name).map_err(|e| e.to_string())
}

pub(crate) fn autostart_set(name: &str, command: &str) -> Result<(), String> {
    win_sys::autostart::set(name, command).map_err(|e| e.to_string())
}

pub(crate) fn autostart_remove(name: &str) -> Result<bool, String> {
    win_sys::autostart::remove(name).map_err(|e| e.to_string())
}

pub(crate) fn autostart_carry_startup_approved(from: &str, to: &str) -> Result<bool, String> {
    win_sys::autostart::carry_startup_approved(from, to).map_err(|e| e.to_string())
}

impl From<win_sys::elevation::ElevationError> for ElevatedError {
    fn from(e: win_sys::elevation::ElevationError) -> ElevatedError {
        match e {
            win_sys::elevation::ElevationError::Cancelled => ElevatedError::Cancelled,
            e => ElevatedError::Failed(e.to_string()),
        }
    }
}

/// Runs `program` as administrator (the UAC prompt) and waits: its exit code
pub(crate) fn run_elevated(program: &Path, args: &[String]) -> Result<u32, ElevatedError> {
    Ok(win_sys::elevation::run_elevated(program, args)?)
}

/// The driver helper as administrator, with `--out` for a file of ours: its
/// exit code and what it wrote ("" if nothing)
pub(crate) fn run_driver_helper(program: &Path, args: &[String]) -> Result<(u32, String), ElevatedError> {
    let mut out =
        ResultFile::new(&std::env::temp_dir()).map_err(|e| ElevatedError::Failed(format!("no result file: {e}")))?;
    let mut args = args.to_vec();
    args.extend(["--out".to_string(), out.path.to_string_lossy().into_owned()]);
    let code = win_sys::elevation::run_elevated(program, &args)?;
    Ok((code, out.read()))
}

/// Shows Windows' volume indicator; false if the key did not go in
pub(crate) fn show_volume_indicator(up: bool) -> bool {
    win_sys::volume_indicator::show(up).is_ok()
}

/// The LE Audio media control backend: Windows' media session
pub(crate) fn media_backend() -> Box<dyn MediaBackend> {
    Box::new(smtc::WindowsMedia::default())
}

/// Presses and releases a media key, or under a replacement shell asks
/// Windows' media session first
pub(crate) fn send_media_key(key: Key) -> Result<(), String> {
    smtc::send_media_key(key)
}

/// Who records from a capture side. Bound to the thread that opened it (COM).
pub(crate) struct Recorders {
    // Dropped before the apartment
    sessions: CaptureSessions,
    _com: ComApartment,
}

impl Recorders {
    /// Ok(None): the render endpoint has no capture side
    pub(crate) fn open(device_id: &str) -> Result<Option<Recorders>, String> {
        let com = ComApartment::init_mta().map_err(|e| e.to_string())?;
        match CaptureSessions::open(device_id) {
            Ok(Some(sessions)) => Ok(Some(Recorders { sessions, _com: com })),
            Ok(None) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.sessions.active()
    }
}

/// [`crate::endpoints::EndpointsHost::watch_endpoints`] in this process
pub(crate) fn watch_endpoints(changed: Changed) -> Result<EndpointsWatch, String> {
    let (tx, rx) = mpsc::channel::<Msg>();
    let (started_tx, started) = mpsc::sync_channel::<Result<(), String>>(1);
    let from_windows = tx.clone();
    // COM and the registration live on this thread, from start to end
    let thread = std::thread::Builder::new()
        .name("audio-endpoints-watch".into())
        .spawn(move || {
            let _com = match win_sys::audio_policy::ComApartment::init_mta() {
                Ok(c) => c,
                Err(e) => {
                    let _ = started_tx.send(Err(format!("COM: HRESULT 0x{:08x}", e.code().0 as u32)));
                    return;
                }
            };
            let watch = win_sys::audio_notify::EndpointWatch::new(move || {
                let _ = from_windows.send(Msg::Changed);
            });
            let watch = match watch {
                Ok(w) => w,
                Err(e) => {
                    let _ = started_tx.send(Err(format!("HRESULT 0x{:08x}", e.code().0 as u32)));
                    return;
                }
            };
            let _ = started_tx.send(Ok(()));
            while let Ok(Msg::Changed) = rx.recv() {
                changed();
            }
            drop(watch);
        })
        .map_err(|e| e.to_string())?;
    match started.recv() {
        Ok(Ok(())) => Ok(EndpointsWatch { stop: Some(stopper(tx, thread)) }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => Err("the watch thread ended".into()),
    }
}
