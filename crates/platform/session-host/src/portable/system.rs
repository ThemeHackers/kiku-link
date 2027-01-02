//! What [`crate::LocalHost`] asks of the system itself, where BlueCaster has
//! no code for it or where only Windows has such a thing. Nothing here
//! pretends: what would change something fails, what would be read is not
//! there.

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
use std::convert::Infallible;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::sync::mpsc;

use le_audio::mcp_model::MediaBackend;
#[cfg(not(target_os = "linux"))]
use le_audio::mcp_model::{ChangedFn, DoneFn, MediaInfo, RESULT_MEDIA_PLAYER_INACTIVE};

use crate::elevation::ElevatedError;
use crate::endpoints::{Changed, EndpointsWatch};
#[cfg(target_os = "macos")]
use crate::endpoints::{Msg, stopper};
#[cfg(target_os = "macos")]
use crate::launch_agent as autostart_entry;
#[cfg(not(target_os = "linux"))]
use crate::media::Key;
#[cfg(target_os = "linux")]
use crate::xdg_autostart as autostart_entry;
#[cfg(target_os = "linux")]
use crate::{mpris, own_microphone};

fn unsupported() -> Error {
    ErrorKind::Unsupported.into()
}

/// The entry `name` that starts BlueCaster when the user signs in. Only
/// Windows, Linux and macOS have code for one: there is none elsewhere.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn autostart_get(name: &str) -> Result<Option<String>, String> {
    let Some(folder) = autostart_entry::folder() else { return Ok(None) };
    autostart_entry::get(&folder, name).map_err(|e| e.to_string())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn autostart_get(_name: &str) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn autostart_set(name: &str, command: &str) -> Result<(), String> {
    let folder = autostart_entry::folder().ok_or_else(autostart_entry::no_folder);
    folder.and_then(|f| autostart_entry::set(&f, name, command)).map_err(|e| e.to_string())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn autostart_set(_name: &str, _command: &str) -> Result<(), String> {
    Err(unsupported().to_string())
}

/// Ok(false): there was none
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn autostart_remove(name: &str) -> Result<bool, String> {
    let Some(folder) = autostart_entry::folder() else { return Ok(false) };
    autostart_entry::remove(&folder, name).map_err(|e| e.to_string())
}

/// Ok(false): there was none
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn autostart_remove(_name: &str) -> Result<bool, String> {
    Ok(false)
}

/// Ok(false): there is no state of Task Manager to carry over
pub(crate) fn autostart_carry_startup_approved(_from: &str, _to: &str) -> Result<bool, String> {
    Ok(false)
}

/// Running a program as administrator: the helpers it is for are Windows'
pub(crate) fn run_elevated(_program: &Path, _args: &[String]) -> Result<u32, ElevatedError> {
    Err(ElevatedError::Failed(unsupported().to_string()))
}

/// The driver helper as administrator: its exit code and result
pub(crate) fn run_driver_helper(_program: &Path, _args: &[String]) -> Result<(u32, String), ElevatedError> {
    Err(ElevatedError::Failed(unsupported().to_string()))
}

/// False: no indicator was shown
pub(crate) fn show_volume_indicator(_up: bool) -> bool {
    false
}

/// The LE Audio media control backend: the media players of the session
#[cfg(target_os = "linux")]
pub(crate) fn media_backend() -> Box<dyn MediaBackend> {
    Box::new(mpris::SessionPlayers::new())
}

/// The LE Audio media control backend: one without a player. (No backend at
/// all would make bt-host take its simulated player, and the headset would
/// be told of tracks that do not exist.)
#[cfg(not(target_os = "linux"))]
pub(crate) fn media_backend() -> Box<dyn MediaBackend> {
    Box::new(NoPlayer)
}

#[cfg(not(target_os = "linux"))]
struct NoPlayer;

#[cfg(not(target_os = "linux"))]
impl MediaBackend for NoPlayer {
    fn start(&mut self, _changed: ChangedFn) {}

    fn stop(&mut self) {}

    fn dry_run(&self) -> bool {
        false
    }

    fn info(&self) -> MediaInfo {
        MediaInfo::default()
    }

    fn command(&mut self, _opcode: u8, _param: i32, done: DoneFn) {
        done(RESULT_MEDIA_PLAYER_INACTIVE);
    }

    fn seek(&mut self, _position: i32) {}
}

#[cfg(target_os = "linux")]
pub(crate) use mpris::send_media_key;

/// Presses the key a keyboard has for it, which needs the user's permission
#[cfg(target_os = "macos")]
pub(crate) fn send_media_key(key: Key) -> Result<(), String> {
    use mac_sys::media_key::{self, MediaKey};
    let key = match key {
        Key::PlayPause => MediaKey::Play,
        Key::Next => MediaKey::Next,
        Key::Previous => MediaKey::Previous,
        // No keyboard has one
        Key::Stop => return Err(unsupported().to_string()),
    };
    if !media_key::allowed() {
        return Err("macOS has no Accessibility permission for BlueCaster".into());
    }
    media_key::press(key).map_err(|e| e.to_string())
}

/// Has macOS ask the user whether BlueCaster may press media keys
#[cfg(target_os = "macos")]
pub(crate) fn ask_for_media_keys() {
    let allowed = mac_sys::media_key::ask();
    tracing::info!("media keys: Accessibility permission {}", if allowed { "granted" } else { "not granted yet" });
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn send_media_key(_key: Key) -> Result<(), String> {
    Err(unsupported().to_string())
}

/// Whether an application records from a capture side
#[cfg(target_os = "macos")]
pub(crate) struct Recorders(audio_capture::RecordingDevice);

#[cfg(target_os = "macos")]
impl Recorders {
    /// Ok(None): the output device has no input side
    pub(crate) fn open(device_id: &str) -> Result<Option<Recorders>, String> {
        let device = audio_capture::RecordingDevice::open(device_id).map_err(|e| e.to_string())?;
        Ok(device.map(Recorders))
    }

    /// False for a device that is gone
    pub(crate) fn active(&self) -> bool {
        self.0.active().unwrap_or(false)
    }
}

/// Whether an application records from BlueCaster's own microphone, the only
/// output here with an input side. It is there while this is.
#[cfg(target_os = "linux")]
pub(crate) struct Recorders(own_microphone::Recorded);

#[cfg(target_os = "linux")]
impl Recorders {
    /// Ok(None): the output device has no input side
    pub(crate) fn open(device_id: &str) -> Result<Option<Recorders>, String> {
        Ok(own_microphone::is_own(device_id).then(|| Recorders(own_microphone::Recorded::new())))
    }

    /// False without PipeWire, too, until it is there again
    pub(crate) fn active(&self) -> bool {
        self.0.active()
    }
}

/// Who records from a capture side. [`Recorders::open`] always fails, so no
/// value of this type exists
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) struct Recorders {
    never: Infallible,
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
impl Recorders {
    /// An error rather than "no capture side", which is not known
    pub(crate) fn open(_device_id: &str) -> Result<Option<Recorders>, String> {
        Err(unsupported().to_string())
    }

    pub(crate) fn active(&self) -> bool {
        match self.never {}
    }
}

/// [`crate::endpoints::EndpointsHost::watch_endpoints`] in this process
#[cfg(target_os = "macos")]
pub(crate) fn watch_endpoints(changed: Changed) -> Result<EndpointsWatch, String> {
    let (tx, rx) = mpsc::channel::<Msg>();
    let (started_tx, started) = mpsc::sync_channel::<Result<(), String>>(1);
    let from_core_audio = tx.clone();
    // `changed` may block, which Core Audio's callback must not
    let thread = std::thread::Builder::new()
        .name("audio-endpoints-watch".into())
        .spawn(move || {
            let watch = mac_sys::audio_notify::DeviceWatch::new(move || {
                let _ = from_core_audio.send(Msg::Changed);
            });
            let _watch = match watch {
                Ok(w) => w,
                Err(e) => {
                    let _ = started_tx.send(Err(e.to_string()));
                    return;
                }
            };
            let _ = started_tx.send(Ok(()));
            while let Ok(Msg::Changed) = rx.recv() {
                changed();
            }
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

/// Changes of PipeWire's devices
#[cfg(target_os = "linux")]
pub(crate) fn watch_endpoints(changed: Changed) -> Result<EndpointsWatch, String> {
    let watch = audio_capture::watch_devices(changed).map_err(|e| e.to_string())?;
    Ok(EndpointsWatch { stop: Some(Box::new(move || drop(watch))) })
}

/// Changes of the audio devices are not reported here
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn watch_endpoints(_changed: Changed) -> Result<EndpointsWatch, String> {
    Err(unsupported().to_string())
}

/// The UI's program, next to this one
pub(crate) fn ui_program() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("bluecaster"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalHost;
    use crate::prelude::*;

    #[test]
    fn what_only_windows_has_is_refused_or_absent() {
        // Linux and macOS have it (xdg_autostart, launch_agent). Not asked
        // here: this host's entry is the user's own, and the tests of those
        // two use a folder of their own
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            assert_eq!(LocalHost.autostart_get("BlueCaster"), Ok(None));
            assert!(LocalHost.autostart_set("BlueCaster", "x").is_err());
            assert_eq!(LocalHost.autostart_remove("BlueCaster"), Ok(false));
        }
        assert!(matches!(LocalHost.run_setup(Path::new("x"), &[]), Err(ElevatedError::Failed(_))));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        assert!(LocalHost.watch_endpoints(Box::new(|| {})).is_err());
        let recording = LocalHost.watch_recording("x", std::time::Duration::from_millis(50));
        // On Linux every device is known, and that this one has no input side
        #[cfg(target_os = "linux")]
        assert!(matches!(recording, Ok(None)));
        #[cfg(not(target_os = "linux"))]
        assert!(recording.is_err());
    }

    /// Not the simulated player, which only a dry run gets. Linux has the
    /// session's players (tests/mpris.rs).
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn the_media_backend_has_no_player() {
        assert!(LocalHost.media_backend(true).is_none());
        let mut b = LocalHost.media_backend(false).unwrap();
        assert!(!b.dry_run() && !b.info().session);
        let (tx, rx) = std::sync::mpsc::channel();
        b.command(1, 0, Box::new(move |r| tx.send(r).unwrap()));
        assert_eq!(rx.recv().unwrap(), RESULT_MEDIA_PLAYER_INACTIVE);
    }
}
