//! Windows Global System Media Transport Controls (SMTC) watcher and
//! transport command dispatcher.
//!
//! Runs on a dedicated worker thread that initializes `keep_mta()` and pins
//! WinRT activation factory DLLs via `com::pin_module_of` so cached factories
//! never point into an unloaded DLL.

use std::collections::HashMap;
use std::fmt;
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc as async_mpsc;
use windows::ApplicationModel::AppInfo;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionMediaProperties, GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;
use windows::core::{HSTRING, IInspectable, Interface, RuntimeName};

use crate::media_keys::{self, MediaKey};

const WINRT_TIMEOUT: Duration = Duration::from_millis(1500);
const MAX_THUMBNAIL_BYTES: u64 = 2 * 1024 * 1024;
const TICKS_PER_MS: i64 = 10_000;
const UNIX_TO_1601_MS: i64 = 11_644_473_600_000;

/// Supported encoded image formats extracted from SMTC album art streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbnailFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
    Bmp,
    Tiff,
    Ico,
}

/// Cached album artwork bytes extracted from the active SMTC media session.
#[derive(Clone)]
pub struct MediaThumbnail {
    pub id: u64,
    pub format: ThumbnailFormat,
    pub bytes: Arc<[u8]>,
}

impl PartialEq for MediaThumbnail {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.format == other.format && self.bytes.len() == other.bytes.len()
    }
}

impl Eq for MediaThumbnail {}

impl fmt::Debug for MediaThumbnail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaThumbnail")
            .field("id", &self.id)
            .field("format", &self.format)
            .field("len", &self.bytes.len())
            .finish()
    }
}

use std::sync::Arc;

/// Summary of an active or paused Windows SMTC media session for multi-source switching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaSessionChoice {
    pub source_app: String,
    pub player_name: String,
    pub title: String,
    pub playing: bool,
}

impl MediaSessionChoice {
    /// Short display pill label for this media session ("YT", "Spotify", etc.).
    pub fn badge(&self) -> String {
        badge_for(&self.title, &self.source_app, &self.player_name)
    }
}

/// Snapshot of the active Windows media playback session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaNowPlaying {
    pub title: String,
    pub artist: String,
    pub player_name: String,
    pub playing: bool,
    pub can_play_pause: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub can_seek: bool,
    pub duration_ms: u64,
    pub position_ms: u64,
    /// Unix epoch timestamp (ms) corresponding to `position_ms`.
    pub position_at_ms: u64,
    /// Playback rate scaled by 1000 (`1000` = 1.0x).
    pub rate_milli: u32,
    pub source_app: String,
    pub thumbnail: Option<MediaThumbnail>,
    /// All active Windows SMTC media players available to switch between.
    pub sessions: Vec<MediaSessionChoice>,
}

impl Default for MediaNowPlaying {
    fn default() -> Self {
        Self {
            title: String::new(),
            artist: String::new(),
            player_name: String::new(),
            playing: false,
            can_play_pause: false,
            can_next: false,
            can_previous: false,
            can_seek: false,
            duration_ms: 0,
            position_ms: 0,
            position_at_ms: 0,
            rate_milli: 1000,
            source_app: String::new(),
            thumbnail: None,
            sessions: Vec::new(),
        }
    }
}

impl MediaNowPlaying {
    /// Compact display string ("Title · Artist", or whichever is non-empty).
    pub fn summary(&self) -> String {
        join_pair(&self.title, &self.artist)
    }

    /// Secondary subtitle line ("Artist · Player", or whichever is non-empty).
    pub fn subtitle(&self) -> String {
        let fallback_player =
            if self.player_name.is_empty() { name_from_aumid(&self.source_app) } else { self.player_name.clone() };
        join_pair(&self.artist, &fallback_player)
    }

    /// Short display pill label for the active media source ("YT", "Spotify", "Chrome", etc.).
    pub fn source_badge(&self) -> String {
        badge_for(&self.title, &self.source_app, &self.player_name)
    }

    /// Next open media session's `source_app` after the currently selected one, wrapping cleanly.
    pub fn next_session_source(&self) -> Option<&str> {
        next_session_after(&self.sessions, &self.source_app)
    }

    /// Estimated current playback position (ms) interpolated from the latest timeline timestamp.
    pub fn live_position_ms(&self, now_ms: u64) -> u64 {
        let clamp = |pos: u64| if self.duration_ms > 0 { pos.min(self.duration_ms) } else { pos };
        if !self.playing || self.position_at_ms == 0 {
            return clamp(self.position_ms);
        }
        let elapsed_ms = now_ms.saturating_sub(self.position_at_ms);
        // Ignore stale or clock-jump deltas (> 10 hours).
        if elapsed_ms > 36_000_000 {
            return clamp(self.position_ms);
        }
        let rate = (f64::from(self.rate_milli) / 1000.0).clamp(0.0, 4.0);
        let advance = ((elapsed_ms as f64) * rate).round() as u64;
        clamp(self.position_ms.saturating_add(advance))
    }

    /// Normalized `0.0..=1.0` timeline fraction when duration is known.
    pub fn progress(&self, now_ms: u64) -> Option<f32> {
        if self.duration_ms == 0 {
            return None;
        }
        let pos = self.live_position_ms(now_ms);
        Some((pos as f64 / self.duration_ms as f64).clamp(0.0, 1.0) as f32)
    }
}

fn badge_for(title: &str, source_app: &str, player_name: &str) -> String {
    let title_lower = title.to_ascii_lowercase();
    let src_lower = source_app.to_ascii_lowercase();
    let player_lower = player_name.to_ascii_lowercase();
    if title_lower.contains("youtube music") || src_lower.contains("music.youtube") {
        return "YTM".into();
    }
    if title_lower.contains("youtube") || src_lower.contains("youtube") {
        return "YT".into();
    }
    if player_lower.contains("spotify") || src_lower.contains("spotify") {
        return "Spotify".into();
    }
    if player_lower.contains("edge") || src_lower.contains("msedge") {
        return "Edge".into();
    }
    if player_lower.contains("chrome") || src_lower.contains("chrome") {
        return "Chrome".into();
    }
    if player_lower.contains("firefox") || src_lower.contains("firefox") {
        return "Firefox".into();
    }
    if player_lower.contains("vlc") || src_lower.contains("vlc") {
        return "VLC".into();
    }
    let raw = if player_name.is_empty() { name_from_aumid(source_app) } else { player_name.to_owned() };
    let short: String = raw.chars().take(10).collect();
    if short.is_empty() { "Media".into() } else { short }
}

fn next_session_after<'a>(sessions: &'a [MediaSessionChoice], current_source: &str) -> Option<&'a str> {
    if sessions.len() < 2 {
        return None;
    }
    let pos = sessions.iter().position(|s| s.source_app.eq_ignore_ascii_case(current_source));
    let next_idx = match pos {
        Some(i) => (i + 1) % sessions.len(),
        None => 0,
    };
    Some(sessions[next_idx].source_app.as_str())
}

fn join_pair(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (false, false) => format!("{a} · {b}"),
        (false, true) => a.to_owned(),
        (true, false) => b.to_owned(),
        (true, true) => String::new(),
    }
}

/// Current Unix epoch time in milliseconds, matching `MediaNowPlaying::position_at_ms`.
pub fn unix_now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// Formats milliseconds as `M:SS` or `H:MM:SS`.
pub fn format_duration_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    if hours > 0 { format!("{hours}:{mins:02}:{secs:02}") } else { format!("{mins}:{secs:02}") }
}

/// Formats remaining playback time as `-M:SS` / `-H:MM:SS` when duration is known.
pub fn format_remaining_ms(position_ms: u64, duration_ms: u64) -> String {
    if duration_ms == 0 {
        return String::new();
    }
    let rem = duration_ms.saturating_sub(position_ms);
    format!("-{}", format_duration_ms(rem))
}

/// Transport and session-selection actions sent to the SMTC worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaCommand {
    TogglePlayPause,
    Next,
    Previous,
    SeekMs(u64),
    SelectSession(String),
}

enum WorkerMsg {
    RefreshSession,
    RefreshMetadata,
    RefreshTimeline,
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
    /// back to global media keys for transport toggles when no SMTC session handles it.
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
    source_app: String,
    session: GlobalSystemMediaTransportControlsSession,
    props_token: i64,
    playback_token: i64,
    timeline_token: Option<i64>,
}

impl SessionSub {
    fn clear(self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.props_token);
        let _ = self.session.RemovePlaybackInfoChanged(self.playback_token);
        if let Some(tok) = self.timeline_token {
            let _ = self.session.RemoveTimelinePropertiesChanged(tok);
        }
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
        let _ = tx_pb.send(WorkerMsg::RefreshTimeline);
        Ok(())
    })) {
        Ok(tok) => tok,
        Err(_) => {
            let _ = session.RemoveMediaPropertiesChanged(props_token);
            return None;
        }
    };
    let tx_tl = tx.clone();
    let timeline_token = session
        .TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx_tl.send(WorkerMsg::RefreshTimeline);
            Ok(())
        }))
        .ok();
    let source_app = session.SourceAppUserModelId().map(|s| s.to_string_lossy()).unwrap_or_default();
    Some(SessionSub { source_app, session, props_token, playback_token, timeline_token })
}

macro_rules! wait_result {
    ($op:expr) => {{
        match $op {
            Ok(op) => {
                let until = Instant::now() + WINRT_TIMEOUT;
                loop {
                    match op.Status() {
                        Ok(s) if s.0 == 0 && Instant::now() < until => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Ok(s) if s.0 == 1 => break op.GetResults().ok(),
                        _ => break None,
                    }
                }
            }
            Err(_) => None,
        }
    }};
}

fn pin_factory_dll<C: RuntimeName>(what: &'static str) {
    static PINNED: OnceLock<Mutex<Vec<&'static str>>> = OnceLock::new();
    let list = PINNED.get_or_init(|| Mutex::new(Vec::new()));
    if list.lock().unwrap_or_else(|e| e.into_inner()).contains(&what) {
        return;
    }
    let pinned = windows::core::factory::<C, IInspectable>().ok().and_then(|f| crate::com::pin_module_of(&f));
    if let Some(dll) = pinned {
        let mut guard = list.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.contains(&what) {
            guard.push(what);
        }
        tracing::debug!("media_session: pinned {what} ({dll})");
    }
}

fn pin_object_dll<I: Interface>(what: &'static str, obj: &I) {
    static PINNED: OnceLock<Mutex<Vec<&'static str>>> = OnceLock::new();
    let list = PINNED.get_or_init(|| Mutex::new(Vec::new()));
    if list.lock().unwrap_or_else(|e| e.into_inner()).contains(&what) {
        return;
    }
    if let Some(dll) = crate::com::pin_module_of(obj) {
        let mut guard = list.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.contains(&what) {
            guard.push(what);
        }
        tracing::debug!("media_session: pinned {what} ({dll})");
    }
}

fn name_from_aumid(aumid: &str) -> String {
    let mut s = aumid;
    if let Some((package, _)) = s.split_once('!') {
        s = package.split('_').next().unwrap_or(package);
        if let Some((_, last)) = s.rsplit_once('.')
            && !last.is_empty()
        {
            s = last;
        }
    }
    if let Some((_, file)) = s.rsplit_once(['\\', '/']) {
        s = file;
    }
    if s.len() > 4 && s.as_bytes()[s.len() - 4..].eq_ignore_ascii_case(b".exe") {
        s = &s[..s.len() - 4];
    }
    if s.eq_ignore_ascii_case("SpotifyMusic") {
        "Spotify".into()
    } else if s.eq_ignore_ascii_case("msedge") {
        "Edge".into()
    } else if s.eq_ignore_ascii_case("chrome") {
        "Chrome".into()
    } else if s.is_empty() {
        "Windows".into()
    } else {
        s.into()
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn detect_thumbnail_format(content_type: &str, bytes: &[u8]) -> Option<ThumbnailFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ThumbnailFormat::Png);
    }
    if bytes.len() >= 3 && bytes[0..3] == [0xFF, 0xD8, 0xFF] {
        return Some(ThumbnailFormat::Jpeg);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ThumbnailFormat::Webp);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ThumbnailFormat::Gif);
    }
    if bytes.starts_with(b"BM") {
        return Some(ThumbnailFormat::Bmp);
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some(ThumbnailFormat::Tiff);
    }
    if bytes.len() >= 4 && bytes[0..4] == [0x00, 0x00, 0x01, 0x00] {
        return Some(ThumbnailFormat::Ico);
    }
    let mime = content_type.trim().to_ascii_lowercase();
    if mime.contains("png") {
        Some(ThumbnailFormat::Png)
    } else if mime.contains("jpeg") || mime.contains("jpg") {
        Some(ThumbnailFormat::Jpeg)
    } else if mime.contains("webp") {
        Some(ThumbnailFormat::Webp)
    } else if mime.contains("gif") {
        Some(ThumbnailFormat::Gif)
    } else if mime.contains("bmp") {
        Some(ThumbnailFormat::Bmp)
    } else if mime.contains("tiff") {
        Some(ThumbnailFormat::Tiff)
    } else if mime.contains("icon") || mime.contains("ico") {
        Some(ThumbnailFormat::Ico)
    } else {
        None
    }
}

fn read_thumbnail(props: &GlobalSystemMediaTransportControlsSessionMediaProperties) -> Option<MediaThumbnail> {
    let thumb_ref = props.Thumbnail().ok()?;
    let stream = wait_result!(thumb_ref.OpenReadAsync())?;
    let size_u64 = stream.Size().ok()?;
    if size_u64 == 0 || size_u64 > MAX_THUMBNAIL_BYTES {
        return None;
    }
    let size = size_u64 as u32;
    let content_type = stream.ContentType().map(|s| s.to_string_lossy()).unwrap_or_default();
    let input = stream.GetInputStreamAt(0).ok()?;
    pin_factory_dll::<DataReader>("data reader factory");
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let loaded = wait_result!(reader.LoadAsync(size))?;
    if loaded == 0 {
        let _ = reader.Close();
        return None;
    }
    let mut bytes = vec![0u8; loaded as usize];
    let ok = reader.ReadBytes(&mut bytes).is_ok();
    let _ = reader.Close();
    if !ok {
        return None;
    }
    let format = detect_thumbnail_format(&content_type, &bytes)?;
    let id = hash_bytes(&bytes);
    Some(MediaThumbnail { id, format, bytes: Arc::from(bytes) })
}

struct SessionCache {
    names: HashMap<String, String>,
    thumb_key: String,
    thumb: Option<MediaThumbnail>,
}

impl SessionCache {
    fn new() -> Self {
        Self { names: HashMap::new(), thumb_key: String::new(), thumb: None }
    }

    fn player_name(&mut self, aumid: &str) -> String {
        if let Some(n) = self.names.get(aumid) {
            return n.clone();
        }
        pin_factory_dll::<AppInfo>("app info factory");
        let name = AppInfo::GetFromAppUserModelId(&HSTRING::from(aumid))
            .inspect(|a| pin_object_dll("app info", a))
            .and_then(|a| a.DisplayInfo())
            .and_then(|d| d.DisplayName())
            .map(|n| n.to_string_lossy().trim().to_owned())
            .ok()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| name_from_aumid(aumid));
        self.names.insert(aumid.to_owned(), name.clone());
        name
    }

    fn thumbnail_for(
        &mut self,
        track_key: &str,
        props: Option<&GlobalSystemMediaTransportControlsSessionMediaProperties>,
        refresh_thumb: bool,
    ) -> Option<MediaThumbnail> {
        if self.thumb_key == track_key && !refresh_thumb {
            return self.thumb.clone();
        }
        let next = props.and_then(read_thumbnail);
        // Keep the existing cover briefly if an in-between metadata event had no stream
        // while the track identity itself did not change.
        let resolved = if next.is_none() && self.thumb_key == track_key { self.thumb.clone() } else { next };
        self.thumb_key.clear();
        self.thumb_key.push_str(track_key);
        self.thumb = resolved.clone();
        resolved
    }

    fn clear_track(&mut self) {
        self.thumb_key.clear();
        self.thumb = None;
    }
}

fn filetime_ticks_to_unix_ms(ticks: i64) -> Option<u64> {
    let ms = ticks.checked_div(TICKS_PER_MS)?;
    u64::try_from(ms.checked_sub(UNIX_TO_1601_MS)?).ok()
}

fn read_now_playing(
    session: &GlobalSystemMediaTransportControlsSession,
    cache: &mut SessionCache,
    refresh_thumb: bool,
    sessions: Vec<MediaSessionChoice>,
) -> Option<MediaNowPlaying> {
    let info = session.GetPlaybackInfo().ok()?;
    let status = info.PlaybackStatus().ok()?;
    if status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Closed {
        return None;
    }
    let playing = status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let controls = info.Controls().ok();
    let can_play_pause = controls.as_ref().and_then(|c| c.IsPlayPauseToggleEnabled().ok()).unwrap_or(true);
    let can_next = controls.as_ref().and_then(|c| c.IsNextEnabled().ok()).unwrap_or(true);
    let can_previous = controls.as_ref().and_then(|c| c.IsPreviousEnabled().ok()).unwrap_or(true);
    let can_seek = controls.as_ref().and_then(|c| c.IsPlaybackPositionEnabled().ok()).unwrap_or(false);
    let rate_milli = info
        .PlaybackRate()
        .and_then(|r| r.Value())
        .ok()
        .map(|r| (r.clamp(0.0, 4.0) * 1000.0).round() as u32)
        .filter(|&r| r > 0)
        .unwrap_or(1000);

    let source_app = session.SourceAppUserModelId().map(|s| s.to_string_lossy()).unwrap_or_default();
    let player_name = cache.player_name(&source_app);
    let props = wait_result!(session.TryGetMediaPropertiesAsync());
    let (title, artist) = match &props {
        Some(p) => (
            p.Title().map(|s| s.to_string_lossy().trim().to_owned()).unwrap_or_default(),
            p.Artist().map(|s| s.to_string_lossy().trim().to_owned()).unwrap_or_default(),
        ),
        None => (String::new(), String::new()),
    };
    if title.is_empty() && artist.is_empty() {
        return None;
    }

    let track_key = format!("{source_app}\n{title}\n{artist}");
    let thumbnail = cache.thumbnail_for(&track_key, props.as_ref(), refresh_thumb);

    let (duration_ms, position_ms, position_at_ms) = match session.GetTimelineProperties().ok() {
        Some(tl) => {
            let start = tl.StartTime().ok().map(|t| t.Duration).unwrap_or(0);
            let end = tl.EndTime().ok().map(|t| t.Duration).unwrap_or(0);
            let pos = tl.Position().ok().map(|t| t.Duration).unwrap_or(0);
            let dur_ms = if end > start { (end.saturating_sub(start) / TICKS_PER_MS).max(0) as u64 } else { 0 };
            let pos_ms = (pos.saturating_sub(start).max(0) / TICKS_PER_MS) as u64;
            let pos_ms = if dur_ms > 0 { pos_ms.min(dur_ms) } else { pos_ms };
            let at_ms = tl
                .LastUpdatedTime()
                .ok()
                .and_then(|dt| filetime_ticks_to_unix_ms(dt.UniversalTime))
                .unwrap_or_else(unix_now_ms);
            (dur_ms, pos_ms, at_ms)
        }
        None => (0, 0, 0),
    };

    Some(MediaNowPlaying {
        title,
        artist,
        player_name,
        playing,
        can_play_pause,
        can_next,
        can_previous,
        can_seek,
        duration_ms,
        position_ms,
        position_at_ms,
        rate_milli,
        source_app,
        thumbnail,
        sessions,
    })
}

fn collect_sessions(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    cache: &mut SessionCache,
    preferred: Option<&str>,
) -> (Option<GlobalSystemMediaTransportControlsSession>, Vec<MediaSessionChoice>) {
    let default_session = manager.GetCurrentSession().ok();
    let default_src = default_session
        .as_ref()
        .and_then(|s| s.SourceAppUserModelId().ok())
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();

    let mut chosen: Option<GlobalSystemMediaTransportControlsSession> = None;
    let mut choices: Vec<MediaSessionChoice> = Vec::new();

    if let Ok(list) = manager.GetSessions() {
        for session in list.into_iter().take(8) {
            let Ok(info) = session.GetPlaybackInfo() else { continue };
            let Ok(status) = info.PlaybackStatus() else { continue };
            if status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Closed {
                continue;
            }
            let playing = status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
            let source_app = session.SourceAppUserModelId().map(|s| s.to_string_lossy()).unwrap_or_default();
            if source_app.is_empty() {
                continue;
            }
            let player_name = cache.player_name(&source_app);
            let title = wait_result!(session.TryGetMediaPropertiesAsync())
                .and_then(|p| p.Title().ok())
                .map(|t| t.to_string_lossy().trim().to_owned())
                .unwrap_or_default();

            if let Some(pref) = preferred
                && source_app.eq_ignore_ascii_case(pref)
                && chosen.is_none()
            {
                chosen = Some(session.clone());
            }
            if !choices.iter().any(|c| c.source_app.eq_ignore_ascii_case(&source_app)) {
                choices.push(MediaSessionChoice { source_app, player_name, title, playing });
            }
        }
    }

    choices.sort_by(|a, b| {
        b.playing
            .cmp(&a.playing)
            .then_with(|| {
                b.source_app.eq_ignore_ascii_case(&default_src).cmp(&a.source_app.eq_ignore_ascii_case(&default_src))
            })
            .then_with(|| a.player_name.cmp(&b.player_name))
    });
    let target = chosen.or(default_session);
    (target, choices)
}

fn seek_session(session: &GlobalSystemMediaTransportControlsSession, target_ms: u64) -> bool {
    let Some(start) = session.GetTimelineProperties().and_then(|t| t.StartTime()).ok().map(|t| t.Duration) else {
        return false;
    };
    let delta_ticks = i64::try_from(target_ms).unwrap_or(i64::MAX).saturating_mul(TICKS_PER_MS);
    let target_ticks = start.saturating_add(delta_ticks);
    wait_result!(session.TryChangePlaybackPositionAsync(target_ticks)).unwrap_or(false)
}

fn dispatch_command(session: Option<&GlobalSystemMediaTransportControlsSession>, cmd: &MediaCommand) {
    match (session, cmd) {
        (Some(s), &MediaCommand::SeekMs(target_ms)) => {
            let _ = seek_session(s, target_ms);
            return;
        }
        (None, MediaCommand::SeekMs(_)) | (_, MediaCommand::SelectSession(_)) => return,
        _ => {}
    }
    let handled = match (session, cmd) {
        (Some(s), MediaCommand::TogglePlayPause) => wait_result!(s.TryTogglePlayPauseAsync()).unwrap_or(false),
        (Some(s), MediaCommand::Next) => wait_result!(s.TrySkipNextAsync()).unwrap_or(false),
        (Some(s), MediaCommand::Previous) => wait_result!(s.TrySkipPreviousAsync()).unwrap_or(false),
        _ => false,
    };
    if !handled {
        let key = match cmd {
            MediaCommand::TogglePlayPause => MediaKey::PlayPause,
            MediaCommand::Next => MediaKey::Next,
            MediaCommand::Previous => MediaKey::Previous,
            MediaCommand::SeekMs(_) | MediaCommand::SelectSession(_) => return,
        };
        let _ = media_keys::send(key);
    }
}

fn run_worker(
    tx: mpsc::Sender<WorkerMsg>,
    rx: mpsc::Receiver<WorkerMsg>,
    ui_tx: async_mpsc::UnboundedSender<Option<MediaNowPlaying>>,
) {
    // Mandatory: keeps COM multithreaded apartment & WinRT DLLs loaded for process lifetime.
    crate::com::keep_mta();
    pin_factory_dll::<GlobalSystemMediaTransportControlsSessionManager>("session manager factory");

    let manager = match wait_result!(GlobalSystemMediaTransportControlsSessionManager::RequestAsync()) {
        Some(m) => m,
        None => {
            tracing::debug!("media_session: SMTC unavailable");
            return;
        }
    };
    pin_object_dll("session manager", &manager);

    let tx_cur = tx.clone();
    let cur_token = manager
        .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx_cur.send(WorkerMsg::RefreshSession);
            Ok(())
        }))
        .ok();
    let tx_all = tx.clone();
    let sessions_token = manager
        .SessionsChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx_all.send(WorkerMsg::RefreshSession);
            Ok(())
        }))
        .ok();

    let mut active_sub: Option<SessionSub> = None;
    let mut cache = SessionCache::new();
    let mut last_sent: Option<Option<MediaNowPlaying>> = None;
    let mut preferred_source: Option<String> = None;
    let mut session_choices: Vec<MediaSessionChoice> = Vec::new();

    let mut refresh_session = true;
    let mut refresh_thumb = true;
    loop {
        if refresh_session {
            let (target, choices) = collect_sessions(&manager, &mut cache, preferred_source.as_deref());
            session_choices = choices;
            let target_src = target
                .as_ref()
                .and_then(|s| s.SourceAppUserModelId().ok())
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            if let Some(ref pref) = preferred_source
                && !target_src.eq_ignore_ascii_case(pref)
            {
                // The user-selected player closed: fall back cleanly to Windows default.
                preferred_source = None;
            }
            let same_sub = active_sub.as_ref().is_some_and(|s| s.source_app.eq_ignore_ascii_case(&target_src));
            if !same_sub || target.is_none() {
                if let Some(old) = active_sub.take() {
                    old.clear();
                }
                cache.clear_track();
                if let Some(session) = target {
                    active_sub = attach_session(session, &tx);
                }
                refresh_thumb = true;
            }
            refresh_session = false;
        }

        let current = active_sub
            .as_ref()
            .and_then(|sub| read_now_playing(&sub.session, &mut cache, refresh_thumb, session_choices.clone()));
        refresh_thumb = false;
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
        let mut handle_msg = |m: WorkerMsg| -> bool {
            match m {
                WorkerMsg::Stop => return false,
                WorkerMsg::RefreshSession => refresh_session = true,
                WorkerMsg::RefreshMetadata => refresh_thumb = true,
                WorkerMsg::RefreshTimeline => {}
                WorkerMsg::Command(MediaCommand::SelectSession(src)) => {
                    preferred_source = (!src.is_empty()).then_some(src);
                    refresh_session = true;
                }
                WorkerMsg::Command(cmd) => {
                    dispatch_command(active_sub.as_ref().map(|s| &s.session), &cmd);
                }
            }
            true
        };
        if !handle_msg(msg) {
            break;
        }
        while let Ok(extra) = rx.try_recv() {
            if !handle_msg(extra) {
                if let Some(old) = active_sub.take() {
                    old.clear();
                }
                if let Some(tok) = cur_token {
                    let _ = manager.RemoveCurrentSessionChanged(tok);
                }
                if let Some(tok) = sessions_token {
                    let _ = manager.RemoveSessionsChanged(tok);
                }
                return;
            }
        }
    }

    if let Some(old) = active_sub.take() {
        old.clear();
    }
    if let Some(tok) = cur_token {
        let _ = manager.RemoveCurrentSessionChanged(tok);
    }
    if let Some(tok) = sessions_token {
        let _ = manager.RemoveSessionsChanged(tok);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_subtitle_and_badges_format_cleanly() {
        let both = MediaNowPlaying {
            title: "Lofi Beats (YouTube)".into(),
            artist: "ChilledCow".into(),
            player_name: "Google Chrome".into(),
            playing: true,
            can_play_pause: true,
            can_next: true,
            can_previous: true,
            can_seek: true,
            duration_ms: 245_000,
            position_ms: 84_000,
            position_at_ms: 1_000_000,
            rate_milli: 1000,
            source_app: "chrome.exe".into(),
            thumbnail: None,
            sessions: Vec::new(),
        };
        assert_eq!(both.summary(), "Lofi Beats (YouTube) · ChilledCow");
        assert_eq!(both.subtitle(), "ChilledCow · Google Chrome");
        assert_eq!(both.source_badge(), "YT");

        let title_only = MediaNowPlaying { artist: String::new(), ..both.clone() };
        assert_eq!(title_only.summary(), "Lofi Beats (YouTube)");
        assert_eq!(title_only.subtitle(), "Google Chrome");

        let artist_only = MediaNowPlaying { title: String::new(), ..both.clone() };
        assert_eq!(artist_only.summary(), "ChilledCow");

        let spotify = MediaNowPlaying {
            title: "Track".into(),
            artist: "Band".into(),
            player_name: String::new(),
            source_app: "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify".into(),
            ..MediaNowPlaying::default()
        };
        assert_eq!(spotify.source_badge(), "Spotify");
        assert_eq!(spotify.subtitle(), "Band · Spotify");
    }

    #[test]
    fn timeline_interpolates_and_formats_duration() {
        let m = MediaNowPlaying {
            title: "Track".into(),
            playing: true,
            duration_ms: 245_000,
            position_ms: 84_000,
            position_at_ms: 5_000_000,
            rate_milli: 1000,
            ..MediaNowPlaying::default()
        };
        assert_eq!(m.live_position_ms(5_005_000), 89_000);
        assert_eq!(m.live_position_ms(5_500_000), 245_000);
        assert_eq!(format_duration_ms(84_000), "1:24");
        assert_eq!(format_remaining_ms(84_000, 245_000), "-2:41");

        let paused = MediaNowPlaying { playing: false, ..m };
        assert_eq!(paused.live_position_ms(5_050_000), 84_000);
    }

    #[test]
    fn thumbnail_format_sniffs_magic_bytes_and_mime() {
        assert_eq!(detect_thumbnail_format("", b"\x89PNG\r\n\x1a\nxxxx"), Some(ThumbnailFormat::Png));
        assert_eq!(detect_thumbnail_format("", &[0xFF, 0xD8, 0xFF, 0xE0]), Some(ThumbnailFormat::Jpeg));
        assert_eq!(detect_thumbnail_format("", b"RIFF\x00\x00\x00\x00WEBP"), Some(ThumbnailFormat::Webp));
        assert_eq!(detect_thumbnail_format("image/jpeg", b"unknown"), Some(ThumbnailFormat::Jpeg));
        assert_eq!(detect_thumbnail_format("", b"unknown"), None);
    }

    #[test]
    fn multi_session_switcher_cycles_cleanly() {
        let mut np = MediaNowPlaying {
            source_app: "chrome.exe".into(),
            sessions: vec![
                MediaSessionChoice {
                    source_app: "chrome.exe".into(),
                    player_name: "Google Chrome".into(),
                    title: "Lofi (YouTube)".into(),
                    playing: true,
                },
                MediaSessionChoice {
                    source_app: "Spotify.exe".into(),
                    player_name: "Spotify".into(),
                    title: "Midnight".into(),
                    playing: false,
                },
            ],
            ..MediaNowPlaying::default()
        };
        assert_eq!(np.sessions[0].badge(), "YT");
        assert_eq!(np.sessions[1].badge(), "Spotify");
        assert_eq!(np.next_session_source(), Some("Spotify.exe"));

        np.source_app = "Spotify.exe".into();
        assert_eq!(np.next_session_source(), Some("chrome.exe"));

        np.sessions.truncate(1);
        assert_eq!(np.next_session_source(), None);
    }
}
