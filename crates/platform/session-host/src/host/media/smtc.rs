//! LE Audio (experimental), MCP: the Windows side of the media control
//! server (v1 le_audio_mcp_media.cpp). The MCP module of bt-host (GMCS on
//! the PC) asks it what plays and hands it the headset's Media Control
//! Point commands. [`WindowsMedia`] runs where the session host does: in
//! the core ([`crate::LocalHost`]) or in the session agent (the `media`
//! handler; the core then holds a [`super::RemoteMedia`]).
//!
//! One thread of its own (never the BTstack thread):
//! - reads the current Windows media session (System Media Transport
//!   Controls, Windows.Media.Control: the player of the volume flyout)
//!   about once a second: player, state, title, duration, position;
//! - carries out the commands through that session (Play / Pause / Stop /
//!   Next / Previous / seek / Fast Forward / Rewind), or as media keys (as AVRCP buttons are) when
//!   Windows has no media session.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use le_audio::mcp_model::{
    self, ChangedFn, DoneFn, MediaBackend, MediaInfo, OP_FAST_FORWARD, OP_FAST_REWIND, OP_MOVE_RELATIVE, OP_NEXT_TRACK, OP_PAUSE, OP_PLAY,
    OP_PREVIOUS_TRACK, OP_STOP, RESULT_COMMAND_CANNOT_BE_COMPLETED, RESULT_MEDIA_PLAYER_INACTIVE,
    RESULT_OPCODE_NOT_SUPPORTED, RESULT_SUCCESS, STATE_INACTIVE, STATE_PAUSED, STATE_PLAYING,
    STATE_SEEKING,
};
use win_sys::media_keys::MediaKey;
use windows::ApplicationModel::AppInfo;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::core::HSTRING;

/// Session state read every
const POLL: Duration = Duration::from_secs(1);
/// ... and this long after a command (the player reacts first)
const POLL_AFTER_COMMAND: Duration = Duration::from_millis(300);
/// SMTC not available: tried again after
const RETRY_MANAGER: Duration = Duration::from_secs(30);
/// An async WinRT call answers within
const WINRT_TIMEOUT: Duration = Duration::from_secs(2);
/// A player asked to fast forward plays faster within
const SEEK_START: Duration = Duration::from_secs(3);
/// How often the clients are told the position while the player seeks (MCS
/// 3.7.1: it should be notified then, how often is up to the server)
const SEEK_POSITION_EVERY: Duration = Duration::from_secs(1);
/// 100 ns units per 0.01 s
const TICKS_PER_CENTISECOND: i64 = 100_000;

/// The clock of [`MediaInfo::updated_ms`], shared with the MCP module
fn now_ms() -> u64 {
    mcp_model::now_ms()
}

/// "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify" -> "SpotifyMusic",
/// "C:\...\foobar2000.exe" / "Spotify.exe" -> "foobar2000" / "Spotify"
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
    if s.is_empty() { "Windows".into() } else { s.into() }
}

fn fold_hash(s: &str) -> u32 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    let h = h.finish();
    (h ^ (h >> 32)) as u32
}

/// The result of an async WinRT call, waited for with a timeout (the
/// backend thread is in the MTA, blocking is allowed there)
macro_rules! wait_result {
    ($op:expr) => {{
        match $op {
            Ok(op) => {
                let until = Instant::now() + WINRT_TIMEOUT;
                loop {
                    match op.Status() {
                        // Started
                        Ok(s) if s.0 == 0 && Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
                        // Completed
                        Ok(s) if s.0 == 1 => break op.GetResults().ok(),
                        _ => break None,
                    }
                }
            }
            Err(_) => None,
        }
    }};
}

enum Task {
    Command(u8, i32, DoneFn),
    Seek(i32),
}

#[derive(Default)]
struct State {
    stopping: bool,
    tasks: VecDeque<Task>,
    info: MediaInfo,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    cv: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The Windows media session backend (v1 mcp::MediaBackend, not dry run)
#[derive(Default)]
pub(crate) struct WindowsMedia {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl MediaBackend for WindowsMedia {
    fn start(&mut self, changed: ChangedFn) {
        tracing::debug!("MCP media: starting the Windows backend");
        self.stop();
        self.shared = Arc::new(Shared::default());
        let shared = self.shared.clone();
        self.thread = std::thread::Builder::new()
            .name("mcp-media".into())
            .spawn(move || Worker::new(shared, changed).run())
            .map_err(|e| tracing::warn!("MCP: cannot start the media thread: {e}"))
            .ok();
    }

    fn stop(&mut self) {
        let Some(t) = self.thread.take() else { return };
        {
            let mut s = self.shared.lock();
            tracing::debug!("MCP media: stopping, {} task(s) dropped", s.tasks.len());
            s.stopping = true;
            s.tasks.clear();
        }
        self.shared.cv.notify_all();
        let _ = t.join();
    }

    fn dry_run(&self) -> bool {
        false
    }

    fn info(&self) -> MediaInfo {
        self.shared.lock().info.clone()
    }

    fn command(&mut self, opcode: u8, param: i32, done: DoneFn) {
        tracing::debug!(
            "MCP media: command {} (param {param}), backend running {}",
            mcp_model::opcode_name(opcode),
            self.thread.is_some()
        );
        if self.thread.is_none() {
            return done(RESULT_MEDIA_PLAYER_INACTIVE);
        }
        self.post(Task::Command(opcode, param, done));
    }

    fn seek(&mut self, position: i32) {
        tracing::debug!("MCP media: seek to {position} cs, backend running {}", self.thread.is_some());
        if self.thread.is_some() {
            self.post(Task::Seek(position));
        }
    }
}

impl WindowsMedia {
    fn post(&self, task: Task) {
        {
            let mut s = self.shared.lock();
            if s.stopping {
                return;
            }
            s.tasks.push_back(task);
        }
        self.shared.cv.notify_all();
    }
}

impl Drop for WindowsMedia {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The backend thread's own state
struct Worker {
    shared: Arc<Shared>,
    changed: ChangedFn,
    manager: Option<Manager>,
    manager_tried: Option<Instant>,
    manager_logged: bool,
    /// AUMID -> display name
    names: HashMap<String, String>,
    /// The last Play or Pause, and whether it went out as the Play/Pause
    /// media key ([`route`])
    last: Option<(u8, bool)>,
    seeks: Seeks,
    /// The app ID of the player that took a Fast Forward or Fast Rewind and no
    /// Play, Pause or Stop since. It may still seek, whatever the state read
    /// says: many players do not report their speed.
    sought: Option<Sought>,
    /// When the clients were last told a change
    told: Instant,
}

/// Whether the player seeks. Windows' media session never says so: it is
/// read from the playback rate ([`mcp_model::seeking_speed_from_rate`]). A
/// player that jumps ahead instead keeps its rate and is not told as seeking.
///
/// What it knows is about one player and one track: another player's rate, or
/// the next track's, says nothing about a seek asked for before.
struct Seeks {
    /// The player's app ID
    app: String,
    /// The track (None: not known yet)
    track: Option<u32>,
    /// The playback rate while not seeking
    normal: f64,
    /// A Fast Forward the player took, and when
    forward: Option<Instant>,
    /// It plays faster since
    begun: bool,
}

impl Default for Seeks {
    fn default() -> Seeks {
        Seeks { app: String::new(), track: None, normal: 1.0, forward: None, begun: false }
    }
}

impl Seeks {
    /// `app` is the player now, playing `track` (None: not known now)
    fn of(&mut self, app: &str, track: Option<u32>) {
        if self.app != app {
            *self = Seeks { app: app.to_string(), track, ..Seeks::default() };
        } else if track.is_some() && self.track != track {
            if self.track.is_some() {
                self.forward = None;
                self.begun = false;
            }
            self.track = track;
        }
    }

    /// The player `app` took the command `op` at `now`
    fn took(&mut self, app: &str, op: u8, now: Instant) {
        self.of(app, None);
        if op == OP_FAST_FORWARD {
            // Again while seeking: faster still, or the same
            self.forward = Some(now);
        } else {
            self.forward = None;
            self.begun = false;
        }
    }

    /// The session's playback `rate` at `now`: the seeking speed (0: none)
    fn read(&mut self, plays: bool, rate: f64, now: Instant) -> i8 {
        let asked = self.forward.is_some_and(|t| self.begun || now.duration_since(t) < SEEK_START);
        let speed = if plays { mcp_model::seeking_speed_from_rate(rate, self.normal, asked) } else { 0 };
        if speed > 0 {
            self.begun = true;
        } else if self.begun || !asked {
            self.forward = None;
            self.begun = false;
        }
        if speed == 0 && rate > 0.0 && rate.is_finite() {
            self.normal = rate;
        }
        speed
    }
}

/// The player that took a Fast Forward or Fast Rewind, and when
#[derive(Debug, Clone, PartialEq)]
struct Sought {
    app: String,
    at: Instant,
}

/// `sought` after a look at the player `app` (`stopped`: it is paused, stopped
/// or closed). A seek ends with that, also when it was paused at the PC: the
/// next Pause is for whatever plays then. Not right after the command, which
/// the player may not have carried out yet.
fn sought_seen(sought: Option<Sought>, app: &str, stopped: bool, now: Instant) -> Option<Sought> {
    sought.filter(|s| !(stopped && s.app == app && now.duration_since(s.at) >= POLL_AFTER_COMMAND))
}

/// Whether a Play has nothing to do: the player plays already. Not after a
/// Fast Forward or Fast Rewind (`sought`): Play is what ends those, and a
/// player that seeks may read as playing.
fn plays_already(state: u8, sought: bool) -> bool {
    state == STATE_PLAYING && !sought
}

/// The player that may still seek after `app` answered the command `op`
/// (`ok`; None: no answer, it may have taken it)
fn sought_after(sought: Option<Sought>, app: &str, op: u8, ok: Option<bool>, now: Instant) -> Option<Sought> {
    match op {
        OP_FAST_FORWARD | OP_FAST_REWIND if ok != Some(false) => Some(Sought { app: app.to_string(), at: now }),
        OP_PLAY | OP_PAUSE | OP_STOP if ok == Some(true) && sought.as_ref().is_some_and(|s| s.app == app) => None,
        _ => sought,
    }
}

/// Where a Play or Pause goes
#[derive(Debug, PartialEq)]
enum Route {
    /// Windows' media session
    Session,
    /// The Play/Pause media key
    Key,
    /// Nowhere: the same command already went out as the key
    Done,
}

/// A Pause while Windows' media session does not play goes out as the
/// Play/Pause media key (a player without a session, VLC 3, plays), and the
/// Play after it as well. The key toggles, so a Pause or Play that repeats
/// the last one sent as the key is not sent again (a receiver's own Pause
/// and its assistant's for it, or both earbuds of a set).
fn route(last: &mut Option<(u8, bool)>, op: u8, playing: bool) -> Route {
    let route = match (op, *last) {
        (OP_PAUSE, _) if playing => Route::Session,
        (OP_PAUSE, Some((OP_PAUSE, _))) => Route::Done,
        (OP_PAUSE, _) => Route::Key,
        (OP_PLAY, Some((OP_PLAY, true))) => Route::Done,
        (OP_PLAY, Some((OP_PAUSE, true))) if !playing => Route::Key,
        (OP_PLAY, _) => Route::Session,
        _ => {
            *last = None;
            return Route::Session;
        }
    };
    if route != Route::Done {
        *last = Some((op, route == Route::Key));
    }
    route
}

impl Worker {
    fn new(shared: Arc<Shared>, changed: ChangedFn) -> Worker {
        Worker {
            shared,
            changed,
            manager: None,
            manager_tried: None,
            manager_logged: false,
            names: HashMap::new(),
            last: None,
            seeks: Seeks::default(),
            sought: None,
            told: Instant::now(),
        }
    }

    fn current(&self) -> MediaInfo {
        self.shared.lock().info.clone()
    }

    /// New state; `changed` unless only the position moved on as expected
    fn publish(&mut self, next: MediaInfo) {
        let prev = std::mem::replace(&mut self.shared.lock().info, next.clone());
        if !prev.differs_from(&next, now_ms()) {
            // While it seeks, the clients are told the position regularly
            if next.state == STATE_SEEKING && self.told.elapsed() >= SEEK_POSITION_EVERY {
                self.told = Instant::now();
                (self.changed)();
            }
            return;
        }
        self.told = Instant::now();
        tracing::debug!(
            "MCP media: changed: state {}, track {:08x} -> {:08x}, duration {} cs, position {} cs, rate {}, seeking {}, seek {}",
            mcp_model::state_name(next.state),
            prev.track,
            next.track,
            next.duration,
            next.position,
            next.rate,
            next.seeking_speed,
            next.can_seek
        );
        if prev.state != next.state || prev.player != next.player {
            tracing::info!(
                "MCP: media player \"{}\": {}",
                if next.session { next.player.as_str() } else { "(none)" },
                mcp_model::state_name(next.state)
            );
        }
        (self.changed)();
    }

    // ---- Windows media session (SMTC) ----

    fn ensure_manager(&mut self) {
        if self.manager.is_some() || self.manager_tried.is_some_and(|t| t.elapsed() < RETRY_MANAGER) {
            return;
        }
        self.manager_tried = Some(Instant::now());
        pin_factory_dll::<Manager>("session manager factory");
        self.manager = wait_result!(Manager::RequestAsync());
        tracing::debug!("MCP media: session manager request: available {}", self.manager.is_some());
        if let Some(m) = &self.manager {
            pin_dll_of("session manager", m);
        }
        match &self.manager {
            Some(_) => tracing::info!("MCP: reading the Windows media session (System Media Transport Controls)"),
            None if !self.manager_logged => {
                tracing::warn!("MCP: Windows media sessions not available: media keys only, no player state");
                self.manager_logged = true;
            }
            None => {}
        }
    }

    fn session(&mut self) -> Option<Session> {
        self.ensure_manager();
        self.manager.as_ref()?.GetCurrentSession().ok()
    }

    fn display_name(&mut self, aumid: &str) -> String {
        if let Some(n) = self.names.get(aumid) {
            return n.clone();
        }
        pin_factory_dll::<AppInfo>("app info factory");
        let name = AppInfo::GetFromAppUserModelId(&HSTRING::from(aumid))
            .inspect(|a| pin_dll_of("app info", a))
            .and_then(|a| a.DisplayInfo())
            .and_then(|d| d.DisplayName())
            .map(|n| n.to_string_lossy())
            .ok()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| name_from_aumid(aumid));
        // Quoted: the session agent does not forward names (crate::redact)
        tracing::debug!("MCP media: player \u{201C}{aumid}\u{201D} is \"{name}\"");
        self.names.insert(aumid.to_string(), name.clone());
        name
    }

    fn read_session(&mut self) -> MediaInfo {
        let Some(s) = self.session() else { return MediaInfo::default() };
        self.read(&s).unwrap_or_default()
    }

    /// None: the session went away while reading
    fn read(&mut self, s: &Session) -> Option<MediaInfo> {
        let mut mi = MediaInfo::default();
        let aumid = s.SourceAppUserModelId().ok()?.to_string_lossy();
        mi.session = true;
        mi.player = self.display_name(&aumid);
        let pb = s.GetPlaybackInfo().ok()?;
        let status = pb.PlaybackStatus().ok()?;
        // Not while it opens or changes the track
        let stopped = [PlaybackStatus::Paused, PlaybackStatus::Stopped, PlaybackStatus::Closed].contains(&status);
        self.sought = sought_seen(self.sought.take(), &aumid, stopped, Instant::now());
        mi.state = match status {
            PlaybackStatus::Playing => STATE_PLAYING,
            PlaybackStatus::Closed => STATE_INACTIVE,
            // paused, stopped, opened, changing
            _ => STATE_PAUSED,
        };
        let mut artist = String::new();
        let mut track = None;
        if let Some(props) = wait_result!(s.TryGetMediaPropertiesAsync()) {
            mi.title = props.Title().map(|t| t.to_string_lossy()).unwrap_or_default();
            artist = props.Artist().map(|t| t.to_string_lossy()).unwrap_or_default();
            // Without the duration: players give it later than the title
            track = (!mi.title.is_empty()).then(|| fold_hash(&format!("{}\n{artist}", mi.title)));
        }
        self.seeks.of(&aumid, track);
        // How fast the position moves
        let mut speed = mi.rate;
        if let Ok(rate) = pb.PlaybackRate().and_then(|r| r.Value()) {
            speed = rate;
            mi.seeking_speed = self.seeks.read(mi.state == STATE_PLAYING, rate, Instant::now());
            mi.rate = if mi.seeking_speed == 0 { rate } else { self.seeks.normal };
        }
        let plays = mi.state == STATE_PLAYING;
        if mi.seeking_speed != 0 {
            mi.state = STATE_SEEKING;
        }
        if let Ok(can) = pb.Controls() {
            mi.can_seek = can.IsPlaybackPositionEnabled().unwrap_or(false);
            mi.can_fast_forward = can.IsFastForwardEnabled().unwrap_or(false);
            mi.can_rewind = can.IsRewindEnabled().unwrap_or(false);
        }
        let tl = s.GetTimelineProperties().ok()?;
        let start = tl.StartTime().ok()?.Duration;
        let end = tl.EndTime().ok()?.Duration;
        let pos = tl.Position().ok()?.Duration;
        if end > start {
            mi.duration = ((end - start) / TICKS_PER_CENTISECOND).min(i64::from(i32::MAX - 1)) as i32;
        }
        if end > start || pos > 0 {
            let mut p = pos - start;
            if plays
                && let Ok(updated) = tl.LastUpdatedTime()
            {
                let elapsed = filetime_now() - updated.UniversalTime;
                if elapsed > 0 && elapsed < 36_000_000_000 {
                    p += (elapsed as f64 * speed) as i64;
                }
            }
            mi.position = (p / TICKS_PER_CENTISECOND).clamp(0, i64::from(i32::MAX - 1)) as i32;
            if mi.duration > 0 {
                mi.position = mi.position.min(mi.duration);
            }
            mi.updated_ms = now_ms();
        }
        mi.track = fold_hash(&format!("{aumid}\n{}\n{artist}\n{}", mi.title, mi.duration));
        Some(mi)
    }

    fn seek_session(s: &Session, position: i32) -> bool {
        let Some(start) = s.GetTimelineProperties().and_then(|t| t.StartTime()).ok().map(|t| t.Duration) else {
            return false;
        };
        wait_result!(s.TryChangePlaybackPositionAsync(start + i64::from(position) * TICKS_PER_CENTISECOND))
            .unwrap_or(false)
    }

    fn execute(&mut self, op: u8, param: i32) -> u8 {
        let cur = self.current();
        let Some(s) = self.session() else {
            self.last = None;
            // No media session: the media keys AVRCP buttons use
            let key = match op {
                OP_PLAY | OP_PAUSE => MediaKey::PlayPause,
                OP_STOP => MediaKey::Stop,
                OP_NEXT_TRACK => MediaKey::Next,
                OP_PREVIOUS_TRACK => MediaKey::Previous,
                _ => {
                    tracing::info!("MCP: {}: no media session in Windows", mcp_model::opcode_name(op));
                    return RESULT_MEDIA_PLAYER_INACTIVE;
                }
            };
            tracing::info!("MCP: {} -> media key {key:?} (no media session in Windows)", mcp_model::opcode_name(op));
            if let Err(e) = win_sys::media_keys::send(key) {
                tracing::warn!("MCP: media key {key:?}: {e}");
                return RESULT_COMMAND_CANNOT_BE_COMPLETED;
            }
            return RESULT_SUCCESS;
        };
        let app = s.SourceAppUserModelId().map(|a| a.to_string_lossy()).unwrap_or_default();
        let sought = self.sought.as_ref().is_some_and(|s| s.app == app);
        let plays = sought || matches!(cur.state, STATE_PLAYING | STATE_SEEKING);
        let prev_last = self.last;
        match route(&mut self.last, op, plays) {
            Route::Session => {}
            Route::Done => {
                tracing::info!("MCP: {} again: already sent as the media key", mcp_model::opcode_name(op));
                return RESULT_SUCCESS;
            }
            Route::Key => {
                let key = MediaKey::PlayPause;
                tracing::info!(
                    "MCP: {} -> media key {key:?} (\"{}\" does not play: another player)",
                    mcp_model::opcode_name(op),
                    cur.player
                );
                if let Err(e) = win_sys::media_keys::send(key) {
                    tracing::warn!("MCP: media key {key:?}: {e}");
                    self.last = prev_last;
                    return RESULT_COMMAND_CANNOT_BE_COMPLETED;
                }
                return RESULT_SUCCESS;
            }
        }
        let ok: Option<bool> = match op {
            OP_PLAY if plays_already(cur.state, sought) => Some(true),
            OP_PLAY => wait_result!(s.TryPlayAsync()),
            OP_PAUSE => wait_result!(s.TryPauseAsync()),
            OP_STOP => {
                // MCS: Stop = paused at the start of the track
                match wait_result!(s.TryStopAsync()) {
                    Some(true) => Some(true),
                    _ => {
                        let paused = wait_result!(s.TryPauseAsync());
                        if paused == Some(true) && cur.can_seek {
                            Worker::seek_session(&s, 0);
                        }
                        paused
                    }
                }
            }
            OP_FAST_FORWARD => wait_result!(s.TryFastForwardAsync()),
            OP_FAST_REWIND => wait_result!(s.TryRewindAsync()),
            OP_NEXT_TRACK => wait_result!(s.TrySkipNextAsync()),
            OP_PREVIOUS_TRACK => wait_result!(s.TrySkipPreviousAsync()),
            OP_MOVE_RELATIVE => {
                let now = cur.position_now(now_ms());
                if !cur.can_seek || now < 0 {
                    tracing::debug!(
                        "MCP media: move relative {param} not possible (seek {}, position {now})",
                        cur.can_seek
                    );
                    return RESULT_COMMAND_CANNOT_BE_COMPLETED;
                }
                let mut target = (i64::from(now) + i64::from(param)).max(0);
                if cur.duration > 0 {
                    target = target.min(i64::from(cur.duration));
                }
                Some(Worker::seek_session(&s, target as i32))
            }
            _ => {
                tracing::debug!("MCP media: opcode 0x{op:02x} not supported");
                return RESULT_OPCODE_NOT_SUPPORTED;
            }
        };
        tracing::info!(
            "MCP: {} -> \"{}\": {}",
            mcp_model::opcode_name(op),
            cur.player,
            match ok {
                None => "no answer",
                Some(true) => "done",
                Some(false) => "refused by the player",
            }
        );
        self.sought = sought_after(self.sought.take(), &app, op, ok, Instant::now());
        if ok == Some(true) {
            self.seeks.took(&app, op, Instant::now());
            RESULT_SUCCESS
        } else {
            self.last = prev_last;
            RESULT_COMMAND_CANNOT_BE_COMPLETED
        }
    }

    fn seek(&mut self, mut position: i32) {
        let cur = self.current();
        let Some(s) = self.session() else {
            tracing::debug!("MCP media: seek ignored, no media session");
            return;
        };
        if !cur.can_seek {
            tracing::debug!("MCP media: seek ignored, \"{}\" cannot seek", cur.player);
            return;
        }
        position = position.max(0);
        if cur.duration > 0 {
            position = position.min(cur.duration);
        }
        let done = Worker::seek_session(&s, position);
        tracing::info!("MCP: seek -> \"{}\": {}", cur.player, if done { "done" } else { "refused" });
    }

    fn run(mut self) {
        // WinRT on an MTA thread (blocking waits allowed)
        let _com = win_sys::audio_policy::ComApartment::init_mta().map_err(|e| tracing::warn!("MCP: COM: {e}")).ok();
        let mut wait = Duration::ZERO;
        loop {
            let tasks: Vec<Task> = {
                let guard = self.shared.lock();
                let (mut s, _) = self
                    .shared
                    .cv
                    .wait_timeout_while(guard, wait, |s| !s.stopping && s.tasks.is_empty())
                    .unwrap_or_else(|e| e.into_inner());
                if s.stopping {
                    break;
                }
                s.tasks.drain(..).collect()
            };
            if !tasks.is_empty() {
                for t in tasks {
                    match t {
                        Task::Command(op, param, done) => {
                            let r = self.execute(op, param);
                            done(r);
                        }
                        Task::Seek(p) => self.seek(p),
                    }
                }
                // Let the player react, then read it
                wait = POLL_AFTER_COMMAND;
                continue;
            }
            let info = self.read_session();
            self.publish(info);
            wait = POLL;
        }
        self.manager = None;
    }
}

fn pin_registry() -> &'static Mutex<Vec<&'static str>> {
    static PINNED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    &PINNED
}

fn is_pinned(what: &'static str) -> bool {
    pin_registry().lock().unwrap_or_else(|e| e.into_inner()).contains(&what)
}

fn mark_pinned(what: &'static str) {
    let mut pinned = pin_registry().lock().unwrap_or_else(|e| e.into_inner());
    if !pinned.contains(&what) {
        pinned.push(what);
    }
}

/// Keeps the DLL of a WinRT class's activation factory loaded for good,
/// before the first static call caches the factory: windows-rs caches it
/// for the process, and a media thread that started after COM unloaded the
/// DLL crashed in it (win_sys::com). Pinning the object a call returns is
/// not enough: a call that fails caches the factory too, and returns
/// nothing to pin (GetFromAppUserModelId for Chrome, no packaged app,
/// left Windows.ApplicationModel.dll to be unloaded: crash on 2026-10-22).
fn pin_factory_dll<C: windows::core::RuntimeName>(what: &'static str) {
    if is_pinned(what) {
        return;
    }
    let pinned =
        windows::core::factory::<C, windows::core::IInspectable>().ok().and_then(|f| win_sys::com::pin_module_of(&f));
    match pinned {
        Some(dll) => {
            mark_pinned(what);
            tracing::debug!("MCP media: {what}: {dll} kept loaded");
        }
        None => tracing::warn!("MCP media: {what}: cannot keep its DLL loaded"),
    }
}

/// Keeps the DLL of a WinRT object loaded for good, once per class (see
/// [`pin_factory_dll`])
fn pin_dll_of<I: windows::core::Interface>(what: &'static str, object: &I) {
    if is_pinned(what) {
        return;
    }
    match win_sys::com::pin_module_of(object) {
        Some(dll) => {
            mark_pinned(what);
            tracing::debug!("MCP media: {what}: {dll} kept loaded");
        }
        None => tracing::warn!("MCP media: {what}: cannot keep its DLL loaded"),
    }
}

/// A headphone button that waited longer than this is dropped: a player that
/// hangs must not get old presses long after the user made them
const KEY_MAX_AGE: Duration = Duration::from_secs(1);

/// What became of a button sent to a media session
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// The player took it
    Done,
    /// The player refused it, or the call failed: nothing happened
    Refused,
    /// No answer in time: the player may still carry it out
    TimedOut,
}

/// Whether the media key goes out as well. Not after [`Answer::TimedOut`]:
/// the player could act on both, and one press would toggle twice or skip
/// two tracks.
fn falls_back(answer: Option<Answer>) -> bool {
    matches!(answer, None | Some(Answer::Refused))
}

/// The session a button is for: the current one if it plays, else one that
/// does (a Pause must not start a paused player while another one plays),
/// else the current one (a Play resumes it)
fn button_target<S>(current: Option<S>, others: impl IntoIterator<Item = S>, plays: impl Fn(&S) -> bool) -> Option<S> {
    match current {
        Some(s) if plays(&s) => Some(s),
        current => others.into_iter().find(|s| plays(s)).or(current),
    }
}

/// The [`Answer`] to an async WinRT call that returns a bool
macro_rules! wait_answer {
    ($op:expr) => {{
        match $op {
            Ok(op) => {
                let until = Instant::now() + WINRT_TIMEOUT;
                loop {
                    match op.Status() {
                        // Started
                        Ok(s) if s.0 == 0 && Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
                        Ok(s) if s.0 == 0 => break Answer::TimedOut,
                        // Completed
                        Ok(s) if s.0 == 1 && op.GetResults().unwrap_or(false) => break Answer::Done,
                        _ => break Answer::Refused,
                    }
                }
            }
            Err(_) => Answer::Refused,
        }
    }};
}

/// Sends the headphone buttons to Windows' media sessions, on a thread of
/// its own ("avrcp-smtc")
#[derive(Default)]
struct ButtonWorker {
    manager: Option<Manager>,
    manager_tried: Option<Instant>,
}

impl ButtonWorker {
    fn run(mut self, keys: std::sync::mpsc::Receiver<(super::Key, Instant)>) {
        // WinRT on an MTA thread (blocking waits allowed)
        let _com =
            win_sys::audio_policy::ComApartment::init_mta().map_err(|e| tracing::warn!("AVRCP SMTC: COM: {e}")).ok();
        while let Ok((key, pressed)) = keys.recv() {
            if pressed.elapsed() > KEY_MAX_AGE {
                tracing::info!("media key {key:?}: dropped, the player took too long with the one before");
                continue;
            }
            let answer = self.send(key);
            tracing::info!("media key {key:?} -> media session: {answer:?}");
            if falls_back(answer)
                && let Err(e) = win_sys::media_keys::send(key.into())
            {
                tracing::warn!("media key {key:?}: {e}");
            }
        }
    }

    /// None: Windows has no media session
    fn send(&mut self, key: super::Key) -> Option<Answer> {
        let s = self.target()?;
        Some(match key {
            super::Key::PlayPause => wait_answer!(s.TryTogglePlayPauseAsync()),
            super::Key::Stop => wait_answer!(s.TryStopAsync()),
            super::Key::Next => wait_answer!(s.TrySkipNextAsync()),
            super::Key::Previous => wait_answer!(s.TrySkipPreviousAsync()),
        })
    }

    fn target(&mut self) -> Option<Session> {
        if self.manager.is_none() && self.manager_tried.is_none_or(|t| t.elapsed() >= RETRY_MANAGER) {
            self.manager_tried = Some(Instant::now());
            pin_factory_dll::<Manager>("session manager factory");
            self.manager = wait_result!(Manager::RequestAsync());
            tracing::debug!("AVRCP SMTC: session manager request: available {}", self.manager.is_some());
            if let Some(m) = &self.manager {
                pin_dll_of("session manager", m);
            }
        }
        let manager = self.manager.as_ref()?;
        let others = manager.GetSessions().ok().into_iter().flatten();
        button_target(manager.GetCurrentSession().ok(), others, |s| {
            s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|p| p == PlaybackStatus::Playing)
        })
    }
}

/// Sends a headphone button (AVRCP) to Windows. Explorer passes media keys
/// on to the players, so with it the key goes out as from a keyboard, and
/// every program that listens for the keys gets it. Under a replacement
/// shell nothing may pass the key on: Windows' media session is asked
/// first there, and the key only follows if no session took the button.
pub(crate) fn send_media_key(key: super::Key) -> Result<(), String> {
    use std::sync::{OnceLock, mpsc};

    if !win_sys::shell::explorer_is_shell() {
        static KEYS: OnceLock<Option<mpsc::Sender<(super::Key, Instant)>>> = OnceLock::new();
        let keys = KEYS.get_or_init(|| {
            tracing::info!("media keys: explorer.exe is not the shell, asking the Windows media session first");
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("avrcp-smtc".into())
                .spawn(move || ButtonWorker::default().run(rx))
                .map_err(|e| tracing::warn!("AVRCP SMTC: cannot start the thread: {e}"))
                .ok()
                .map(|_| tx)
        });
        if keys.as_ref().is_some_and(|k| k.send((key, Instant::now())).is_ok()) {
            return Ok(());
        }
    }
    win_sys::media_keys::send(key.into()).map_err(|e| e.to_string())
}

/// Now as a WinRT DateTime (100 ns since 1601-01-01 UTC)
fn filetime_now() -> i64 {
    const UNIX_TO_1601: i64 = 11_644_473_600 * 10_000_000;
    let since_unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    UNIX_TO_1601 + (since_unix.as_nanos() / 100) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_pause_does_not_toggle_the_key_back() {
        // Nothing plays in Windows' session: the key, once
        let mut last = None;
        assert_eq!(route(&mut last, OP_PAUSE, false), Route::Key);
        assert_eq!(route(&mut last, OP_PAUSE, false), Route::Done);
        assert_eq!(route(&mut last, OP_PLAY, false), Route::Key);
        assert_eq!(route(&mut last, OP_PLAY, false), Route::Done);
        // The session plays: it is paused; a second Pause finds it paused
        let mut last = None;
        assert_eq!(route(&mut last, OP_PAUSE, true), Route::Session);
        assert_eq!(route(&mut last, OP_PAUSE, false), Route::Done);
        assert_eq!(route(&mut last, OP_PLAY, false), Route::Session);
        // Another command in between: the next Pause is judged afresh
        assert_eq!(route(&mut last, OP_NEXT_TRACK, false), Route::Session);
        assert_eq!(route(&mut last, OP_PAUSE, false), Route::Key);
    }

    #[test]
    fn a_seek_is_told_from_the_playback_rate() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        // The user plays faster: no seek
        let mut seeks = Seeks::default();
        assert_eq!(seeks.read(true, 1.5, at(0)), 0);
        assert_eq!(seeks.normal, 1.5);
        // Fast Forward: the player needs a moment, then seeks for long
        seeks.took("", OP_FAST_FORWARD, at(1));
        assert_eq!(seeks.read(true, 1.5, at(1)), 0);
        assert_eq!(seeks.read(true, 4.0, at(2)), 4);
        assert_eq!(seeks.read(true, 8.0, at(60)), 8);
        assert_eq!(seeks.normal, 1.5);
        // Over: faster playback later is the user's again
        assert_eq!(seeks.read(true, 1.5, at(61)), 0);
        assert_eq!(seeks.read(true, 2.0, at(61)), 0);
        // A player that jumped ahead instead
        seeks.took("", OP_FAST_FORWARD, at(70));
        assert_eq!(seeks.read(true, 2.0, at(71)), 0);
        assert_eq!(seeks.read(true, 3.0, at(74)), 0);
        // Back is a seek, whoever asked. Paused: none
        assert_eq!(seeks.read(true, -2.0, at(80)), -2);
        assert_eq!(seeks.normal, 3.0);
        assert_eq!(seeks.read(false, -2.0, at(81)), 0);
        // Play ends a seek for a player that keeps its rate
        seeks.took("", OP_FAST_FORWARD, at(90));
        assert_eq!(seeks.read(true, 6.0, at(91)), 6);
        seeks.took("", OP_PLAY, at(92));
        assert_eq!(seeks.read(true, 6.0, at(93)), 0);
    }

    /// A Fast Forward in one player made another's faster playback a seek
    #[test]
    fn a_seek_belongs_to_its_player_and_track() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let sought = || {
            let mut seeks = Seeks::default();
            seeks.of("player", Some(1));
            seeks.took("player", OP_FAST_FORWARD, at(0));
            assert_eq!(seeks.read(true, 4.0, at(1)), 4);
            seeks
        };
        let mut seeks = sought();
        seeks.of("podcasts", Some(2));
        assert_eq!(seeks.read(true, 1.5, at(300)), 0);
        assert_eq!(seeks.normal, 1.5);
        let mut seeks = sought();
        seeks.of("player", Some(2));
        assert_eq!(seeks.read(true, 1.5, at(2)), 0, "the next track");
        // The same track, or its title not read this time
        for track in [Some(1), None] {
            let mut seeks = sought();
            seeks.of("player", track);
            assert_eq!(seeks.read(true, 4.0, at(60)), 4);
        }
        // The command went to a player not read yet
        let mut seeks = sought();
        seeks.took("podcasts", OP_FAST_FORWARD, at(10));
        seeks.of("podcasts", Some(2));
        assert_eq!(seeks.read(true, 2.0, at(11)), 2);
    }

    /// Hold-to-seek ends with a Play. A player that does not report its speed
    /// reads as playing meanwhile, and was left seeking.
    #[test]
    fn play_after_a_seek_goes_to_the_player() {
        assert!(plays_already(STATE_PLAYING, false));
        assert!(!plays_already(STATE_PAUSED, false) && !plays_already(STATE_SEEKING, false));
        assert!(!plays_already(STATE_PLAYING, true));
        let at = Instant::now();
        let after = |sought: Option<&str>, op, ok| {
            sought_after(sought.map(|app| Sought { app: app.into(), at }), "a", op, ok, at).map(|s| s.app)
        };
        for op in [OP_FAST_FORWARD, OP_FAST_REWIND] {
            assert_eq!(after(None, op, Some(true)).as_deref(), Some("a"));
            assert_eq!(after(None, op, None).as_deref(), Some("a"), "it may have taken it");
            assert_eq!(after(None, op, Some(false)), None);
            assert_eq!(after(Some("a"), op, Some(false)).as_deref(), Some("a"), "still the first one's");
        }
        for op in [OP_PLAY, OP_PAUSE, OP_STOP] {
            assert_eq!(after(Some("a"), op, Some(true)), None);
            assert_eq!(after(Some("a"), op, Some(false)).as_deref(), Some("a"));
            assert_eq!(after(Some("b"), op, Some(true)).as_deref(), Some("b"), "another player");
        }
        assert_eq!(after(Some("a"), OP_NEXT_TRACK, Some(true)).as_deref(), Some("a"));
        // And a Pause goes to it too, not out as the toggling key
        let mut last = None;
        assert_eq!(route(&mut last, OP_FAST_FORWARD, false), Route::Session);
        assert_eq!(route(&mut last, OP_PAUSE, true), Route::Session);
    }

    /// The earbuds seek in player A, the user pauses A at the PC and plays
    /// something in a player without a media session: the earbuds' buttons are
    /// for that one, not for A
    #[test]
    fn a_seek_ends_when_its_player_is_paused_at_the_pc() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut last = None;
        // Fast Forward: A takes it, and reads as playing for as long as it is held
        assert_eq!(route(&mut last, OP_FAST_FORWARD, true), Route::Session);
        let mut sought = sought_after(None, "a", OP_FAST_FORWARD, Some(true), at(0));
        for ms in [300, 1300, 60_000] {
            sought = sought_seen(sought, "a", false, at(ms));
            assert!(sought.is_some(), "{ms}");
        }
        // Paused at the PC, seen at the next look
        sought = sought_seen(sought, "a", true, at(61_000));
        assert_eq!(sought, None);
        // Pause, Pause again (the assistant's), Play: all the other player's
        let plays = sought.is_some();
        assert_eq!(route(&mut last, OP_PAUSE, plays), Route::Key);
        assert_eq!(route(&mut last, OP_PAUSE, plays), Route::Done);
        assert_eq!(route(&mut last, OP_PLAY, plays), Route::Key);

        // Sought from a pause: not over before the player had time to start
        let sought = sought_after(None, "a", OP_FAST_FORWARD, Some(true), at(0));
        assert!(sought_seen(sought.clone(), "a", true, at(100)).is_some());
        assert!(sought_seen(sought, "b", true, at(5000)).is_some(), "another player's pause");
    }

    #[test]
    fn a_button_goes_to_the_player_that_plays() {
        let plays = |s: &(&str, bool)| s.1;
        // The current session is paused, another one plays: that one
        assert_eq!(button_target(Some(("a", false)), [("a", false), ("b", true)], plays), Some(("b", true)));
        // The current one plays: it, whatever else does
        assert_eq!(button_target(Some(("a", true)), [("b", true), ("a", true)], plays), Some(("a", true)));
        // Nothing plays: the current one is resumed
        assert_eq!(button_target(Some(("a", false)), [("b", false), ("a", false)], plays), Some(("a", false)));
        assert_eq!(button_target(None, [("b", false)], plays), None);
    }

    #[test]
    fn a_button_is_not_sent_twice() {
        assert!(falls_back(None));
        assert!(falls_back(Some(Answer::Refused)));
        assert!(!falls_back(Some(Answer::Done)));
        // The player may still act on it
        assert!(!falls_back(Some(Answer::TimedOut)));
    }

    #[test]
    fn player_names_from_aumids() {
        assert_eq!(name_from_aumid("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "SpotifyMusic");
        assert_eq!(name_from_aumid("เพลงไทย"), "เพลงไทย");
        assert_eq!(name_from_aumid("音乐播放器.EXE"), "音乐播放器");
        assert_eq!(name_from_aumid(r"C:\Program Files\foobar2000\foobar2000.exe"), "foobar2000");
        assert_eq!(name_from_aumid("Spotify.exe"), "Spotify");
        assert_eq!(name_from_aumid("chrome"), "chrome");
        assert_eq!(name_from_aumid(""), "Windows");
    }

    #[test]
    fn stopped_backend_answers_inactive() {
        let mut b = WindowsMedia::default();
        assert!(!b.dry_run());
        let (tx, rx) = std::sync::mpsc::channel();
        b.command(OP_PLAY, 0, Box::new(move |r| tx.send(r).unwrap()));
        assert_eq!(rx.recv().unwrap(), RESULT_MEDIA_PLAYER_INACTIVE);
        b.seek(100);
        b.stop();
        assert!(!b.info().session);
    }

    #[test]
    fn filetime_is_after_2020() {
        // 2020-01-01 in 100 ns since 1601
        assert!(filetime_now() > 132_223_104_000_000_000);
    }

    /// The session manager's DLL stays loaded for the cached factory
    /// (two crashes on 2026-10-22 in RequestAsync after COM unloaded it)
    #[test]
    fn the_session_manager_dll_is_kept_loaded() {
        let _com = win_sys::audio_policy::ComApartment::init_mta().unwrap();
        // No media sessions on a build machine: nothing to check there
        let Some(m) = wait_result!(Manager::RequestAsync()) else { return };
        let dll = win_sys::com::pin_module_of(&m).unwrap();
        assert!(dll.to_ascii_lowercase().ends_with(".dll"), "{dll}");
    }
}
