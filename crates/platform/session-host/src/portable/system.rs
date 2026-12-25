//! What [`crate::LocalHost`] asks of the system itself, where BlueCaster has
//! no code for it or where only Windows has such a thing. Nothing here
//! pretends: what would change something fails, what would be read is not
//! there.

use std::convert::Infallible;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::sync::mpsc;

use le_audio::mcp_model::{ChangedFn, DoneFn, MediaBackend, MediaInfo, RESULT_MEDIA_PLAYER_INACTIVE};

use crate::elevation::ElevatedError;
use crate::endpoints::{Changed, EndpointsWatch};
#[cfg(target_os = "macos")]
use crate::endpoints::{Msg, stopper};
use crate::media::Key;

fn unsupported() -> Error {
    ErrorKind::Unsupported.into()
}

/// The Run value `name`: Windows' registry has those, so there is none
pub(crate) fn autostart_get(_name: &str) -> Result<Option<String>, String> {
    Ok(None)
}

pub(crate) fn autostart_set(_name: &str, _command: &str) -> Result<(), String> {
    Err(unsupported().to_string())
}

/// Ok(false): there was none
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

/// False: no indicator was shown
pub(crate) fn show_volume_indicator(_up: bool) -> bool {
    false
}

/// The LE Audio media control backend: one without a player. (No backend at
/// all would make bt-host take its simulated player, and the headset would
/// be told of tracks that do not exist.)
pub(crate) fn media_backend() -> Box<dyn MediaBackend> {
    Box::new(NoPlayer)
}

struct NoPlayer;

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

pub(crate) fn send_media_key(_key: Key) -> Result<(), String> {
    Err(unsupported().to_string())
}

/// Who records from a capture side. [`Recorders::open`] always fails for now,
/// so no value of this type exists
pub(crate) struct Recorders {
    never: Infallible,
}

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
        assert_eq!(LocalHost.autostart_get("BlueCaster"), Ok(None));
        assert!(LocalHost.autostart_set("BlueCaster", "x").is_err());
        assert_eq!(LocalHost.autostart_remove("BlueCaster"), Ok(false));
        assert!(matches!(LocalHost.run_setup(Path::new("x"), &[]), Err(ElevatedError::Failed(_))));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        assert!(LocalHost.watch_endpoints(Box::new(|| {})).is_err());
        assert!(LocalHost.watch_recording("x", std::time::Duration::from_millis(50)).is_err());
    }

    /// Not the simulated player, which only a dry run gets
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
