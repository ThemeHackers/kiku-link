//! Windows Global System Media Transport Controls (SMTC) watcher and
//! transport command dispatcher.
//!
//! Runs on a dedicated worker thread that initializes `keep_mta()` and pins
//! `Windows.Media.MediaControl.dll` via `com::pin_module_of` so WinRT factory
//! caches never point into an unloaded DLL.

use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::mpsc as async_mpsc;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};

use crate::media_keys::{self, MediaKey};

/// Compact snapshot of the active Windows media playback session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaNowPlaying {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub can_play_pause: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub source_app: String,
}

impl MediaNowPlaying {
    /// Compact display string ("Title · Artist", or whichever is non-empty).
    pub fn summary(&self) -> String {
        match (self.title.is_empty(), self.artist.is_empty()) {
            (false, false) => format!("{} · {}", self.title, self.artist),
            (false, true) => self.title.clone(),
            (true, false) => self.artist.clone(),
            (true, true) => String::new(),
        }
    }
}

/// Transport actions sent to the SMTC worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    TogglePlayPause,
    Next,
    Previous,
}

enum WorkerMsg {
    RefreshSession,
    RefreshMetadata,
    Command(MediaCommand),
    Stop,
}

/// Async stream of active Windows media snapshots (`None` when no session has metadata).
pub struct MediaSessionReceiver(async_mpsc::UnboundedReceiver<Option<MediaNowPlaying>>);

impl MediaSessionReceiver {
    pub async fn recv(&mut self) -> Option<Option<MediaNowPlaying>> {
        self.0.recv().await
    }
}

/// Owns the SMTC watcher thread; stops cleanly when dropped.
pub struct MediaSessionHandle {
    tx: mpsc::Sender<WorkerMsg>,
    join: Option<JoinHandle<()>>,
}

impl MediaSessionHandle {
    /// Dispatches a playback control command on the active SMTC session, falling
    /// back to global media keys when no SMTC session handles it.
    pub fn send(&self, cmd: MediaCommand) {
        let _ = self.tx.send(WorkerMsg::Command(cmd));
    }
}

impl Drop for MediaSessionHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerMsg::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Starts watching Windows SMTC media playback on a background worker thread.
pub fn watch() -> Option<(MediaSessionHandle, MediaSessionReceiver)> {
    let (worker_tx, worker_rx) = mpsc::channel();
    let (ui_tx, ui_rx) = async_mpsc::unbounded_channel();
    let tx_clone = worker_tx.clone();
    let join = std::thread::Builder::new()
        .name("smtc-watcher".into())
        .spawn(move || run_worker(tx_clone, worker_rx, ui_tx))
        .ok()?;
    Some((MediaSessionHandle { tx: worker_tx, join: Some(join) }, MediaSessionReceiver(ui_rx)))
}

struct SessionSub {
    session: GlobalSystemMediaTransportControlsSession,
    props_token: i64,
    playback_token: i64,
}

impl SessionSub {
    fn clear(self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.props_token);
        let _ = self.session.RemovePlaybackInfoChanged(self.playback_token);
    }
}

fn attach_session(
    session: GlobalSystemMediaTransportControlsSession,
    tx: &mpsc::Sender<WorkerMsg>,
) -> Option<SessionSub> {
    let tx_props = tx.clone();
    let props_token = session
        .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx_props.send(WorkerMsg::RefreshMetadata);
            Ok(())
        }))
        .ok()?;
    let tx_pb = tx.clone();
    let playback_token = match session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
        let _ = tx_pb.send(WorkerMsg::RefreshMetadata);
        Ok(())
    })) {
        Ok(tok) => tok,
        Err(_) => {
            let _ = session.RemoveMediaPropertiesChanged(props_token);
            return None;
        }
    };
    Some(SessionSub { session, props_token, playback_token })
}

fn read_now_playing(session: &GlobalSystemMediaTransportControlsSession) -> Option<MediaNowPlaying> {
    let info = session.GetPlaybackInfo().ok()?;
    let status = info.PlaybackStatus().ok()?;
    let playing = status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let controls = info.Controls().ok();
    let can_play_pause = controls.as_ref().and_then(|c| c.IsPlayPauseToggleEnabled().ok()).unwrap_or(true);
    let can_next = controls.as_ref().and_then(|c| c.IsNextEnabled().ok()).unwrap_or(true);
    let can_previous = controls.as_ref().and_then(|c| c.IsPreviousEnabled().ok()).unwrap_or(true);
    let source_app = session.SourceAppUserModelId().map(|s| s.to_string_lossy()).unwrap_or_default();
    let props = session.TryGetMediaPropertiesAsync().ok().and_then(|op| op.join().ok());
    let (title, artist) = match props {
        Some(p) => (
            p.Title().map(|s| s.to_string_lossy().trim().to_owned()).unwrap_or_default(),
            p.Artist().map(|s| s.to_string_lossy().trim().to_owned()).unwrap_or_default(),
        ),
        None => (String::new(), String::new()),
    };
    if title.is_empty() && artist.is_empty() {
        return None;
    }
    Some(MediaNowPlaying { title, artist, playing, can_play_pause, can_next, can_previous, source_app })
}

fn dispatch_command(session: Option<&GlobalSystemMediaTransportControlsSession>, cmd: MediaCommand) {
    let handled = match (session, cmd) {
        (Some(s), MediaCommand::TogglePlayPause) => {
            s.TryTogglePlayPauseAsync().and_then(|op| op.join()).unwrap_or(false)
        }
        (Some(s), MediaCommand::Next) => s.TrySkipNextAsync().and_then(|op| op.join()).unwrap_or(false),
        (Some(s), MediaCommand::Previous) => s.TrySkipPreviousAsync().and_then(|op| op.join()).unwrap_or(false),
        (None, _) => false,
    };
    if !handled {
        let key = match cmd {
            MediaCommand::TogglePlayPause => MediaKey::PlayPause,
            MediaCommand::Next => MediaKey::Next,
            MediaCommand::Previous => MediaKey::Previous,
        };
        let _ = media_keys::send(key);
    }
}

fn run_worker(
    tx: mpsc::Sender<WorkerMsg>,
    rx: mpsc::Receiver<WorkerMsg>,
    ui_tx: async_mpsc::UnboundedSender<Option<MediaNowPlaying>>,
) {
    // Mandatory: keeps Windows.Media.MediaControl.dll loaded for process lifetime.
    crate::com::keep_mta();

    let manager = match GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.join()) {
        Ok(m) => m,
        Err(e) => {
            tracing::debug!("media_session: SMTC unavailable: {e}");
            return;
        }
    };
    let _ = crate::com::pin_module_of(&manager);

    let tx_cur = tx.clone();
    let cur_token = manager
        .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx_cur.send(WorkerMsg::RefreshSession);
            Ok(())
        }))
        .ok();

    let mut active_sub: Option<SessionSub> = None;
    let mut last_sent: Option<Option<MediaNowPlaying>> = None;

    let mut refresh_session = true;
    loop {
        if refresh_session {
            if let Some(old) = active_sub.take() {
                old.clear();
            }
            if let Ok(session) = manager.GetCurrentSession() {
                active_sub = attach_session(session, &tx);
            }
            refresh_session = false;
        }

        let current = active_sub.as_ref().and_then(|sub| read_now_playing(&sub.session));
        if last_sent.as_ref() != Some(&current) {
            last_sent = Some(current.clone());
            if ui_tx.send(current).is_err() {
                break;
            }
        }

        // Wait for next event, coalescing bursts into one refresh.
        let msg = match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(m) => m,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match msg {
            WorkerMsg::Stop => break,
            WorkerMsg::RefreshSession => refresh_session = true,
            WorkerMsg::RefreshMetadata => {}
            WorkerMsg::Command(cmd) => {
                dispatch_command(active_sub.as_ref().map(|s| &s.session), cmd);
            }
        }
        while let Ok(extra) = rx.try_recv() {
            match extra {
                WorkerMsg::Stop => {
                    if let Some(old) = active_sub.take() {
                        old.clear();
                    }
                    if let Some(tok) = cur_token {
                        let _ = manager.RemoveCurrentSessionChanged(tok);
                    }
                    return;
                }
                WorkerMsg::RefreshSession => refresh_session = true,
                WorkerMsg::RefreshMetadata => {}
                WorkerMsg::Command(cmd) => {
                    dispatch_command(active_sub.as_ref().map(|s| &s.session), cmd);
                }
            }
        }
    }

    if let Some(old) = active_sub.take() {
        old.clear();
    }
    if let Some(tok) = cur_token {
        let _ = manager.RemoveCurrentSessionChanged(tok);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_formats_title_and_artist() {
        let both = MediaNowPlaying {
            title: "Song".into(),
            artist: "Artist".into(),
            playing: true,
            can_play_pause: true,
            can_next: true,
            can_previous: true,
            source_app: "Spotify.exe".into(),
        };
        assert_eq!(both.summary(), "Song · Artist");

        let title_only = MediaNowPlaying { artist: String::new(), ..both.clone() };
        assert_eq!(title_only.summary(), "Song");

        let artist_only = MediaNowPlaying { title: String::new(), ..both.clone() };
        assert_eq!(artist_only.summary(), "Artist");

        let empty = MediaNowPlaying { title: String::new(), artist: String::new(), ..both };
        assert_eq!(empty.summary(), "");
    }
}
