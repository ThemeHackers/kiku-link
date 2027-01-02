//! Group `media` on Linux: the media players of the user's session
//! ([`linux_sys::mpris`]) take the headphones' AVRCP buttons, and LE Audio's
//! media control tells the headset what they play. What Windows' media
//! session is for host/media/smtc.rs.
//!
//! One watch of the players serves the process. It starts with the first
//! backend, thus with the Bluetooth stack, to know by the first button which
//! player was used last. Nothing waits for a player but the threads here: one
//! for the buttons, and one for each backend that runs.
//!
//! The log has the commands and the states, not what is played, nor the
//! players' names. Not yet run with a real player or a real headset.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use le_audio::mcp_model::{
    self, ChangedFn, DoneFn, MediaBackend, MediaInfo, OP_MOVE_RELATIVE, OP_NEXT_TRACK, OP_PAUSE, OP_PLAY,
    OP_PREVIOUS_TRACK, OP_STOP, RESULT_COMMAND_CANNOT_BE_COMPLETED, RESULT_MEDIA_PLAYER_INACTIVE,
    RESULT_OPCODE_NOT_SUPPORTED, RESULT_SUCCESS, STATE_PAUSED, STATE_PLAYING,
};
use linux_sys::mpris::{Button, Playback, Player, Players};
use linux_sys::thread_priority::Refusal;

use crate::media::Key;

/// No D-Bus of the session: tried again after
const RETRY: Duration = Duration::from_secs(30);
/// A button that waited longer than this is dropped: a player that hangs must
/// not get old presses long after the user made them
const KEY_MAX_AGE: Duration = Duration::from_secs(2);
/// Microseconds in 0.01 s
const CENTISECOND: i64 = 10_000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Called when the players changed, until it returns false
type Listener = Box<dyn Fn() -> bool + Send>;
/// Never held together with [`players`]' lock: the watch's thread takes it,
/// and the end of a watch waits for that thread
static LISTENERS: Mutex<Vec<Listener>> = Mutex::new(Vec::new());

/// The process's watch of the players, started if none runs. This can take
/// a few seconds.
fn players() -> Result<Arc<Players>, Refusal> {
    static WATCH: Mutex<Option<Arc<Players>>> = Mutex::new(None);
    static FAILED: Mutex<Option<(Instant, Refusal)>> = Mutex::new(None);
    let mut watch = lock(&WATCH);
    if let Some(running) = watch.as_ref().filter(|w| !w.ended()) {
        return Ok(running.clone());
    }
    let mut failed = lock(&FAILED);
    if let Some((_, why)) = failed.filter(|(since, _)| since.elapsed() < RETRY) {
        return Err(why);
    }
    // One whose bus went away
    *watch = None;
    match Players::watch(|| lock(&LISTENERS).retain(|changed| changed())) {
        Ok(started) => {
            tracing::info!("media players: {} there now", started.count());
            let started = Arc::new(started);
            *watch = Some(started.clone());
            Ok(started)
        }
        Err(why) => {
            tracing::info!("media players: not reached ({why}): the headphones' buttons control none");
            *failed = Some((Instant::now(), why));
            Err(why)
        }
    }
}

/// The player that a command is for
fn target() -> Option<(Arc<Players>, Player)> {
    let players = players().ok()?;
    players.ask_again();
    let player = players.current()?;
    Some((players, player))
}

/// The thread that presses the players' buttons, started by the first call
fn keys() -> Option<&'static Sender<(Key, Instant)>> {
    static KEYS: OnceLock<Option<Sender<(Key, Instant)>>> = OnceLock::new();
    let start = || {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new().name("media-keys".into()).spawn(move || press_keys(&rx));
        thread.map_err(|e| tracing::warn!("media keys: cannot start the thread: {e}")).ok().map(|_| tx)
    };
    KEYS.get_or_init(start).as_ref()
}

fn press_keys(keys: &Receiver<(Key, Instant)>) {
    let _ = players();
    while let Ok((key, pressed)) = keys.recv() {
        if pressed.elapsed() > KEY_MAX_AGE {
            tracing::info!("media key {key:?}: dropped, the player took too long with the one before");
            continue;
        }
        let Some((players, player)) = target() else {
            tracing::info!("media key {key:?}: there is no media player");
            continue;
        };
        let button = match key {
            Key::PlayPause => Button::PlayPause,
            Key::Stop => Button::Stop,
            Key::Next => Button::Next,
            Key::Previous => Button::Previous,
        };
        let result = players.press(&player, button);
        tracing::info!("media key {key:?} -> {} ({:?} before)", answer(result), player.playback);
    }
}

/// For the log
fn answer(result: Result<(), Refusal>) -> String {
    result.map_or_else(|e| format!("media player: {e}"), |()| "media player: done".into())
}

/// Sends a button of the headphones to the player in use. It does not wait
/// for the player, whose refusal is only logged.
pub(crate) fn send_media_key(key: Key) -> Result<(), String> {
    let sent = keys().is_some_and(|k| k.send((key, Instant::now())).is_ok());
    if sent { Ok(()) } else { Err("its thread does not run".into()) }
}

/// Of the player in use, as the headset is told
fn media_info(player: Option<&Player>) -> MediaInfo {
    let Some(p) = player else { return MediaInfo::default() };
    let time = |us: Option<i64>| us.and_then(|us| i32::try_from(us / CENTISECOND).ok()).unwrap_or(-1);
    let mut track = DefaultHasher::new();
    (&p.name, &p.track, &p.title, &p.artist, &p.album).hash(&mut track);
    MediaInfo {
        session: true,
        // As Windows' stopped session: Play starts it again
        state: if p.playback == Playback::Playing { STATE_PLAYING } else { STATE_PAUSED },
        player: p.name.clone(),
        title: p.title.clone(),
        duration: time(p.length),
        position: time(p.position_now()),
        // Its clock starts with the first call; 0 is "never read"
        updated_ms: mcp_model::now_ms().max(1),
        rate: p.rate,
        can_seek: p.can_seek,
        // MPRIS has neither fast forward nor rewind, nor says that a player
        // seeks
        seeking_speed: 0,
        can_fast_forward: false,
        can_rewind: false,
        track: track.finish() as u32,
    }
}

enum Task {
    Command(u8, i32, DoneFn),
    Seek(i32),
    /// The players changed
    Look,
    Stop,
}

/// The backend's thread
struct Running {
    tasks: Sender<Task>,
    stopping: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// The LE Audio media control backend
#[derive(Default)]
pub(crate) struct SessionPlayers {
    info: Arc<Mutex<MediaInfo>>,
    running: Option<Running>,
}

impl SessionPlayers {
    pub(crate) fn new() -> SessionPlayers {
        // The players are watched from now on
        let _ = keys();
        SessionPlayers::default()
    }
}

impl MediaBackend for SessionPlayers {
    fn start(&mut self, changed: ChangedFn) {
        self.stop();
        let (tasks, rx) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let worker = Worker { info: self.info.clone(), stopping: stopping.clone(), changed };
        let look = tasks.clone();
        let thread = std::thread::Builder::new().name("mcp-media".into()).spawn(move || {
            lock(&LISTENERS).push(Box::new(move || look.send(Task::Look).is_ok()));
            worker.run(&rx);
        });
        match thread {
            Ok(thread) => self.running = Some(Running { tasks, stopping, thread }),
            Err(e) => tracing::warn!("MCP: cannot start the media thread: {e}"),
        }
    }

    fn stop(&mut self) {
        let Some(running) = self.running.take() else { return };
        // The commands that wait are dropped
        running.stopping.store(true, Ordering::Release);
        let _ = running.tasks.send(Task::Stop);
        let _ = running.thread.join();
        *lock(&self.info) = MediaInfo::default();
    }

    fn dry_run(&self) -> bool {
        false
    }

    fn info(&self) -> MediaInfo {
        lock(&self.info).clone()
    }

    fn command(&mut self, opcode: u8, param: i32, done: DoneFn) {
        match &self.running {
            Some(r) => drop(r.tasks.send(Task::Command(opcode, param, done))),
            None => done(RESULT_MEDIA_PLAYER_INACTIVE),
        }
    }

    fn seek(&mut self, position: i32) {
        if let Some(r) = &self.running {
            let _ = r.tasks.send(Task::Seek(position));
        }
    }
}

impl Drop for SessionPlayers {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Worker {
    info: Arc<Mutex<MediaInfo>>,
    stopping: Arc<AtomicBool>,
    changed: ChangedFn,
}

impl Worker {
    fn run(self, tasks: &Receiver<Task>) {
        self.look();
        loop {
            // Without a watch nothing tells of a change: tried again
            let task = tasks.recv_timeout(RETRY + Duration::from_secs(1));
            if self.stopping.load(Ordering::Acquire) {
                return;
            }
            match task {
                Ok(Task::Command(op, param, done)) => done(execute(op, param)),
                Ok(Task::Seek(position)) => seek(position),
                Ok(Task::Look) | Err(RecvTimeoutError::Timeout) => self.look(),
                Ok(Task::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Reads the player in use; `changed` unless only the position moved on
    /// as expected
    fn look(&self) {
        let player = players().ok().and_then(|p| p.current());
        let next = media_info(player.as_ref());
        let before = std::mem::replace(&mut *lock(&self.info), next.clone());
        if !before.differs_from(&next, mcp_model::now_ms()) {
            return;
        }
        if (before.session, before.state) != (next.session, next.state) {
            let state = if next.session { mcp_model::state_name(next.state) } else { "none" };
            tracing::info!("MCP: media player: {state}");
        }
        (self.changed)();
    }
}

/// A Media Control Point opcode; the result code
fn execute(op: u8, param: i32) -> u8 {
    let Some((players, player)) = target() else {
        tracing::info!("MCP: {}: there is no media player", mcp_model::opcode_name(op));
        return RESULT_MEDIA_PLAYER_INACTIVE;
    };
    let result = match op {
        OP_PLAY => players.press(&player, Button::Play),
        OP_PAUSE => players.press(&player, Button::Pause),
        // MCS: Stop = paused at the start of the track. For a player that
        // refuses to stop
        OP_STOP => players.press(&player, Button::Stop).or_else(|_| {
            players.press(&player, Button::Pause)?;
            if player.can_seek { players.go_to(&player, 0) } else { Ok(()) }
        }),
        OP_NEXT_TRACK => players.press(&player, Button::Next),
        OP_PREVIOUS_TRACK => players.press(&player, Button::Previous),
        OP_MOVE_RELATIVE => match player.position_now().filter(|_| player.can_seek) {
            Some(now) => go_to(&players, &player, now.saturating_add(i64::from(param) * CENTISECOND)),
            None => Err(Refusal::Refused),
        },
        _ => return RESULT_OPCODE_NOT_SUPPORTED,
    };
    tracing::info!("MCP: {} -> {}", mcp_model::opcode_name(op), answer(result));
    if result.is_ok() { RESULT_SUCCESS } else { RESULT_COMMAND_CANNOT_BE_COMPLETED }
}

fn seek(position: i32) {
    match target().filter(|(_, player)| player.can_seek) {
        Some((players, player)) => {
            let result = go_to(&players, &player, i64::from(position) * CENTISECOND);
            tracing::info!("MCP: seek -> {}", answer(result));
        }
        None => tracing::debug!("MCP: seek ignored: no media player that can"),
    }
}

/// Within the track
fn go_to(players: &Players, player: &Player, position: i64) -> Result<(), Refusal> {
    let position = position.max(0);
    players.go_to(player, player.length.map_or(position, |l| position.min(l)))
}
