//! The media players of the user's session, by freedesktop.org's MPRIS: each
//! has a name below org.mpris.MediaPlayer2 on the session's D-Bus, tells what
//! it plays, and takes the commands of a player's buttons.
//!
//! [`Players`] keeps the list. A thread of its own hears the players' signals
//! and asks a player when it sends one: nothing is polled. MPRIS does not say
//! when a player was last used, so the thread counts what it sees since it
//! started ([`Players::current`]).
//!
//! No player is started: the calls go to who has a name now. Nothing here
//! logs what is played, or by which player.
//!
//! Tested with stand-ins for players on a bus of their own. Not yet run on a
//! real desktop, or with a real player.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use zbus::connection::{Builder, Connection};
use zbus::export::futures_core::Stream;
use zbus::message::Type;
use zbus::{Message, MessageStream, ObjectPath, OwnedVariant, Variant};

use crate::realtime_kit::refusal;
use crate::thread_priority::Refusal;

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const APPLICATION: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
/// Passes on what another player has: it would be there twice
const RELAY: &str = "org.mpris.MediaPlayer2.playerctld";

/// For one question to one player
const ANSWER: Duration = Duration::from_secs(1);
/// For all of the start, with the players there are
const START: Duration = Duration::from_secs(4);

/// The signals that change the list: players that come and go, what they
/// play, and jumps within it
const SIGNALS: [&str; 3] = [
    "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',\
     arg0namespace='org.mpris.MediaPlayer2'",
    "type='signal',path='/org/mpris/MediaPlayer2',interface='org.freedesktop.DBus.Properties',\
     member='PropertiesChanged',arg0='org.mpris.MediaPlayer2.Player'",
    "type='signal',path='/org/mpris/MediaPlayer2',interface='org.mpris.MediaPlayer2.Player',member='Seeked'",
];

type Properties = HashMap<String, OwnedVariant>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Playback {
    Playing,
    Paused,
    Stopped,
}

/// A button of a player
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
}

impl Button {
    /// MPRIS' name for it
    fn method(self) -> &'static str {
        match self {
            Button::Play => "Play",
            Button::Pause => "Pause",
            Button::PlayPause => "PlayPause",
            Button::Stop => "Stop",
            Button::Next => "Next",
            Button::Previous => "Previous",
        }
    }
}

/// A player as it last told of itself. Texts are empty, and times None, where
/// it did not tell.
#[derive(Clone, PartialEq)]
pub struct Player {
    /// Its connection. A new player never gets the one of a player that ended.
    owner: String,
    /// Its own name, for the user ("VLC media player")
    pub name: String,
    pub playback: Playback,
    pub rate: f64,
    pub can_seek: bool,
    /// Whether it takes commands at all
    can_control: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// The player's ID of the track, mostly an object path
    pub track: String,
    /// Of the track, in microseconds
    pub length: Option<i64>,
    /// In the track at `read_at`, in microseconds. It moves on at `rate`
    /// while the player plays; MPRIS does not tell of that.
    pub position: Option<i64>,
    pub read_at: Instant,
}

/// Not what is played, nor by which player: this is for the log
impl fmt::Debug for Player {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Player")
            .field("playback", &self.playback)
            .field("rate", &self.rate)
            .field("can_seek", &self.can_seek)
            .field("length", &self.length)
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl Player {
    fn read(owner: &str, name: &str, properties: &Properties) -> Player {
        let get = |name: &str| properties.get(name).map(|v| &**v);
        let metadata =
            properties.get("Metadata").and_then(|m| Properties::try_from(m.clone()).ok()).unwrap_or_default();
        let of_track = |name: &str| metadata.get(name).map(|v| &**v);
        let flag = |name: &str, otherwise| match get(name) {
            Some(Variant::Bool(b)) => *b,
            _ => otherwise,
        };
        Player {
            owner: owner.to_owned(),
            name: name.to_owned(),
            playback: match text(get("PlaybackStatus")).as_str() {
                "Playing" => Playback::Playing,
                "Paused" => Playback::Paused,
                _ => Playback::Stopped,
            },
            rate: match get("Rate") {
                Some(Variant::F64(r)) if r.is_finite() && *r > 0.0 => *r,
                _ => 1.0,
            },
            can_seek: flag("CanSeek", false),
            can_control: flag("CanControl", true),
            title: text(of_track("xesam:title")),
            artist: text(of_track("xesam:artist")),
            album: text(of_track("xesam:album")),
            track: text(of_track("mpris:trackid")),
            length: number(of_track("mpris:length")).filter(|l| *l > 0),
            position: number(get("Position")).filter(|p| *p >= 0),
            read_at: Instant::now(),
        }
    }

    fn same_track(&self, other: &Player) -> bool {
        (&self.track, &self.title, &self.artist, &self.album)
            == (&other.track, &other.title, &other.artist, &other.album)
    }

    /// The position now, in microseconds
    pub fn position_now(&self) -> Option<i64> {
        let passed = match self.playback {
            Playback::Playing => self.read_at.elapsed().as_micros() as f64 * self.rate,
            _ => 0.0,
        };
        let now = self.position?.saturating_add(passed as i64);
        Some(self.length.map_or(now, |l| now.min(l)))
    }
}

/// A text, or a list of them (the artists); players mix the two up
fn text(value: Option<&Variant<'_>>) -> String {
    match value {
        Some(Variant::Str(s)) => s.to_string(),
        Some(Variant::ObjectPath(p)) => p.to_string(),
        Some(Variant::Array(list)) => {
            list.iter().map(|v| text(Some(v))).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(", ")
        }
        Some(Variant::Variant(inner)) => text(Some(inner)),
        _ => String::new(),
    }
}

/// MPRIS wants an INT64; some players send another number
fn number(value: Option<&Variant<'_>>) -> Option<i64> {
    match value? {
        Variant::I64(n) => Some(*n),
        Variant::U64(n) => i64::try_from(*n).ok(),
        Variant::I32(n) => Some((*n).into()),
        Variant::U32(n) => Some((*n).into()),
        Variant::F64(n) => Some(*n as i64),
        _ => None,
    }
}

/// The name of a player that does not tell one: "vlc" of
/// "org.mpris.MediaPlayer2.vlc.instance42"
fn name_on_bus(bus_name: &str) -> &str {
    bus_name.strip_prefix(PREFIX).unwrap_or(bus_name).split('.').next().unwrap_or_default()
}

/// A name below org.mpris.MediaPlayer2
#[derive(Debug, Clone)]
struct Entry {
    bus_name: String,
    owner: String,
    /// None: it has not answered yet
    player: Option<Player>,
    /// Higher: used later. 0: not used since the watch started
    used: u64,
}

/// The player that a button is for: the one that plays, of several the one
/// that started last; else the one last used, and of those not used since the
/// watch started, one that is paused before one that is stopped
fn choose(players: &[Entry]) -> Option<&Player> {
    let rank = |e: &Entry| {
        let playback = e.player.as_ref().map(|p| p.playback);
        (playback == Some(Playback::Playing), e.used, playback == Some(Playback::Paused))
    };
    players
        .iter()
        .filter(|e| e.player.as_ref().is_some_and(|p| p.can_control))
        .max_by(|a, b| (rank(a), Reverse(&a.bus_name)).cmp(&(rank(b), Reverse(&b.bus_name))))
        .and_then(|e| e.player.as_ref())
}

/// The players in the order the bus told of them
#[derive(Debug, Default)]
struct List {
    entries: Vec<Entry>,
    uses: u64,
}

impl List {
    /// `bus_name` belongs to `owner` now; nobody has it if that is empty
    fn owned(&mut self, bus_name: &str, owner: &str) {
        self.entries.retain(|e| e.bus_name != bus_name);
        if !owner.is_empty() && bus_name.starts_with(PREFIX) && bus_name != RELAY {
            self.entries.push(Entry { bus_name: bus_name.into(), owner: owner.into(), player: None, used: 0 });
        }
    }

    /// What the player behind `bus_name` told of itself. It counts as used
    /// when it plays or stops playing, and when it plays another track.
    fn told(&mut self, bus_name: &str, player: Player) {
        let Some(e) = self.entries.iter_mut().find(|e| e.bus_name == bus_name && e.owner == player.owner) else {
            return;
        };
        let playing = player.playback == Playback::Playing;
        let used = match &e.player {
            None => playing,
            Some(before) => before.playback != player.playback || (playing && !before.same_track(&player)),
        };
        if used {
            self.uses += 1;
            e.used = self.uses;
        }
        e.player = Some(player);
    }

    /// The player of the connection `owner` jumped to `position`
    fn jumped(&mut self, owner: &str, position: i64) {
        for player in self.entries.iter_mut().filter_map(|e| e.player.as_mut()).filter(|p| p.owner == owner) {
            player.position = Some(position.max(0));
            player.read_at = Instant::now();
        }
    }
}

#[derive(Default)]
struct Shared {
    list: Mutex<List>,
    /// The bus went away, or the watch is dropped
    ended: AtomicBool,
}

impl Shared {
    fn list(&self) -> MutexGuard<'_, List> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The players of the session, until it is dropped
pub struct Players {
    shared: Arc<Shared>,
    /// Hears the signals. It is another connection than `calls`, whose
    /// answers must not wait behind them.
    signals: Connection,
    calls: Connection,
    thread: Option<JoinHandle<()>>,
}

impl Players {
    /// The players there are, and a thread that keeps the list. `changed` runs
    /// on it when a player told something new, came or went, and once when
    /// the bus went away. It must not drop the watch, which waits for that
    /// thread.
    pub fn watch(changed: impl Fn() + Send + 'static) -> Result<Players, Refusal> {
        Players::on(Builder::session, changed)
    }

    fn on(
        bus: impl Fn() -> Builder<'static> + Send + 'static,
        changed: impl Fn() + Send + 'static,
    ) -> Result<Players, Refusal> {
        let shared = Arc::new(Shared::default());
        // No room in the channel: a start that nobody waits for any more
        // fails to send, and the thread ends
        let (started, start) = mpsc::sync_channel(0);
        let its_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("media-players".into())
            .spawn(move || {
                zbus::block_on(async {
                    let mut watch = match Watch::start(bus, its_shared).await {
                        Ok(watch) => watch,
                        Err(e) => {
                            let _ = started.send(Err(e));
                            return;
                        }
                    };
                    if started.send(Ok((watch.signals.clone(), watch.calls.clone()))).is_err() {
                        return;
                    }
                    watch.hear(&changed).await;
                    if !watch.shared.ended.swap(true, Ordering::AcqRel) {
                        tracing::warn!("no more media players: the D-Bus connection ended");
                        *watch.shared.list() = List::default();
                        changed();
                    }
                });
            })
            .map_err(|_| Refusal::NoAnswer)?;
        let (signals, calls) = start.recv_timeout(START).unwrap_or(Err(Refusal::NoAnswer))?;
        Ok(Players { shared, signals, calls, thread: Some(thread) })
    }

    /// The bus went away: this watch hears of no player any more
    pub fn ended(&self) -> bool {
        self.shared.ended.load(Ordering::Acquire)
    }

    /// How many players there are
    pub fn count(&self) -> usize {
        self.shared.list().entries.len()
    }

    /// The player that a button is for: the one that plays, else the one last
    /// used. None: there is no player that takes commands.
    pub fn current(&self) -> Option<Player> {
        choose(&self.shared.list().entries).cloned()
    }

    /// Asks the players that have not answered yet again: one that had just
    /// started, for example. Waits for them.
    pub fn ask_again(&self) {
        let silent: Vec<Entry> = self.shared.list().entries.iter().filter(|e| e.player.is_none()).cloned().collect();
        for e in silent {
            zbus::block_on(ask(&self.calls, &self.shared, &e, Properties::new()));
        }
    }

    /// Presses `button` of `player`. Ok: the player took it.
    pub fn press(&self, player: &Player, button: Button) -> Result<(), Refusal> {
        self.tell(player, button.method(), &())
    }

    /// Goes to `position` in the track, in microseconds from its start
    pub fn go_to(&self, player: &Player, position: i64) -> Result<(), Refusal> {
        // The player ignores it once it plays another track
        if let Ok(track) = ObjectPath::try_from(player.track.as_str()) {
            return self.tell(player, "SetPosition", &(track, position));
        }
        let now = player.position_now().ok_or(Refusal::Refused)?;
        self.tell(player, "Seek", &(position.saturating_sub(now),))
    }

    fn tell<B>(&self, player: &Player, method: &str, body: &B) -> Result<(), Refusal>
    where
        B: zbus::export::serde::Serialize + zbus::DynamicType,
    {
        zbus::block_on(self.calls.call_method(Some(player.owner.as_str()), PATH, Some(PLAYER), method, body))
            .map(drop)
            .map_err(|e| refusal(&e))
    }
}

impl Drop for Players {
    fn drop(&mut self) {
        self.shared.ended.store(true, Ordering::Release);
        // Ends the thread's stream
        let _ = zbus::block_on(self.signals.clone().close());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = zbus::block_on(self.calls.clone().close());
    }
}

/// The thread's side of [`Players`]
struct Watch {
    shared: Arc<Shared>,
    signals: Connection,
    stream: MessageStream,
    calls: Connection,
}

impl Watch {
    async fn start(bus: impl Fn() -> Builder<'static>, shared: Arc<Shared>) -> Result<Watch, Refusal> {
        let signals = bus().method_timeout(ANSWER).build().await.map_err(|_| Refusal::NoBus)?;
        let calls = bus().method_timeout(ANSWER).build().await.map_err(|_| Refusal::NoBus)?;
        // Heard before the players are asked, so that no change falls between
        let stream = MessageStream::from(&signals);
        for rule in SIGNALS {
            let added = signals.call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "AddMatch", &rule).await;
            added.map_err(|e| refusal(&e))?;
        }
        let watch = Watch { shared, signals, stream, calls };
        let names = watch.calls.call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "ListNames", &()).await;
        let names: Vec<String> = names.and_then(|n| n.body().deserialize()).map_err(|e| refusal(&e))?;
        for name in names.iter().filter(|n| n.starts_with(PREFIX)) {
            let owner = watch.calls.call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "GetNameOwner", name).await;
            // It may have ended since
            if let Ok(owner) = owner.and_then(|o| o.body().deserialize::<String>()) {
                watch.owned(name, &owner).await;
            }
        }
        Ok(watch)
    }

    async fn owned(&self, bus_name: &str, owner: &str) {
        self.shared.list().owned(bus_name, owner);
        let entry = self.shared.list().entries.iter().find(|e| e.bus_name == bus_name).cloned();
        if let Some(entry) = entry {
            ask(&self.calls, &self.shared, &entry, Properties::new()).await;
        }
    }

    /// Until the connection ends
    async fn hear(&mut self, changed: &impl Fn()) {
        while let Some(message) = poll_fn(|cx| Pin::new(&mut self.stream).poll_next(cx)).await {
            // An error is the connection's, and the last item
            let Ok(message) = message else { continue };
            if message.message_type() == Type::Signal && self.signal(&message).await {
                changed();
            }
        }
    }

    /// Whether it was about a player
    async fn signal(&self, message: &Message) -> bool {
        let header = message.header();
        let (Some(member), Some(sender)) = (header.member(), header.sender()) else { return false };
        let body = message.body();
        match member.as_str() {
            "NameOwnerChanged" if sender.as_str() == DBUS => {
                let Ok((name, _, owner)) = body.deserialize::<(String, String, String)>() else { return false };
                if !name.starts_with(PREFIX) {
                    return false;
                }
                self.owned(&name, &owner).await;
                true
            }
            "PropertiesChanged" => {
                let Ok((interface, new, _)) = body.deserialize::<(String, Properties, Vec<String>)>() else {
                    return false;
                };
                let of_sender = |e: &&Entry| e.owner == sender.as_str();
                let entries: Vec<Entry> = self.shared.list().entries.iter().filter(of_sender).cloned().collect();
                if interface != PLAYER {
                    return false;
                }
                // The rest is asked for: the position is never in the signal
                for e in &entries {
                    ask(&self.calls, &self.shared, e, new.clone()).await;
                }
                !entries.is_empty()
            }
            "Seeked" => {
                let Ok(position) = body.deserialize::<i64>() else { return false };
                self.shared.list().jumped(sender.as_str(), position);
                true
            }
            _ => false,
        }
    }
}

/// Asks a player for all it tells. `new`: what it just sent, which counts
/// more than its answer.
async fn ask(calls: &Connection, shared: &Shared, entry: &Entry, new: Properties) {
    let owner = entry.owner.as_str();
    let all = calls.call_method(Some(owner), PATH, Some(PROPERTIES), "GetAll", &PLAYER).await;
    let mut properties: Properties = match all.and_then(|a| a.body().deserialize()) {
        Ok(all) => all,
        Err(e) => {
            tracing::debug!("a media player does not tell its state: {}", refusal(&e));
            if new.is_empty() {
                return;
            }
            Properties::new()
        }
    };
    properties.extend(new);
    let name = match &entry.player {
        Some(p) => p.name.clone(),
        None => {
            let identity = calls.call_method(Some(owner), PATH, Some(PROPERTIES), "Get", &(APPLICATION, "Identity"));
            let identity = identity.await.and_then(|i| i.body().deserialize::<OwnedVariant>());
            let identity = identity.map(|i| text(Some(&i))).unwrap_or_default();
            if identity.trim().is_empty() { name_on_bus(&entry.bus_name).to_owned() } else { identity }
        }
    };
    shared.list().told(&entry.bus_name, Player::read(owner, &name, &properties));
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use super::*;
    use crate::test_bus::{Bus, answer, member, service, unknown};

    const SOON: Duration = Duration::from_secs(5);
    const SHORT: Duration = Duration::from_millis(300);

    fn properties(playback: &str, title: &str) -> Properties {
        let value = |v: Variant<'_>| v.try_to_owned().unwrap();
        let track: HashMap<String, OwnedVariant> = [
            ("mpris:trackid", Variant::ObjectPath(ObjectPath::try_from("/track/1").unwrap())),
            ("mpris:length", Variant::I64(180_000_000)),
            ("xesam:title", Variant::from(title)),
            ("xesam:artist", Variant::from(vec!["One", "Two"])),
            ("xesam:album", Variant::from("Album")),
        ]
        .map(|(k, v)| (k.to_owned(), value(v)))
        .into();
        [
            ("PlaybackStatus", value(Variant::from(playback))),
            ("Rate", value(Variant::F64(1.0))),
            ("CanSeek", value(Variant::Bool(true))),
            ("Position", value(Variant::I64(60_000_000))),
            ("Metadata", track.into()),
        ]
        .map(|(k, v)| (k.to_owned(), v))
        .into()
    }

    fn player(owner: &str, playback: &str, title: &str) -> Player {
        Player::read(owner, "Player", &properties(playback, title))
    }

    /// The names a, b and c, each with the state that is given
    fn list(states: [&str; 3]) -> List {
        let mut list = List::default();
        for (name, state) in ["a", "b", "c"].iter().zip(states) {
            let bus_name = format!("{PREFIX}{name}");
            list.owned(&bus_name, &format!(":1.{name}"));
            list.told(&bus_name, player(&format!(":1.{name}"), state, "t"));
        }
        list
    }

    fn chosen(list: &List) -> &str {
        choose(&list.entries).map_or("", |p| &p.owner)
    }

    #[test]
    fn the_player_that_plays_is_chosen() {
        assert_eq!(chosen(&List::default()), "");
        assert_eq!(chosen(&list(["Paused", "Playing", "Stopped"])), ":1.b");
        // Several: the one that came last
        assert_eq!(chosen(&list(["Playing", "Playing", "Paused"])), ":1.b");
        // None: a paused one, always the same
        assert_eq!(chosen(&list(["Stopped", "Paused", "Paused"])), ":1.b");
        assert_eq!(chosen(&list(["Stopped", "Stopped", "Stopped"])), ":1.a");
    }

    #[test]
    fn the_player_last_used_is_chosen_when_none_plays() {
        let mut l = list(["Paused", "Paused", "Paused"]);
        let mut now = |name: &str, state: &str, title: &str| {
            l.told(&format!("{PREFIX}{name}"), player(&format!(":1.{name}"), state, title));
            chosen(&l).to_owned()
        };
        assert_eq!(now("c", "Playing", "t"), ":1.c");
        assert_eq!(now("b", "Playing", "t"), ":1.b", "it started later");
        assert_eq!(now("c", "Playing", "next"), ":1.c", "it plays something new");
        assert_eq!(now("c", "Paused", "next"), ":1.b", "b still plays");
        assert_eq!(now("b", "Stopped", "t"), ":1.b", "the last one that did something");
        assert_eq!(now("a", "Paused", "t"), ":1.b", "a did nothing new");
        l.owned(&format!("{PREFIX}b"), "");
        assert_eq!(chosen(&l), ":1.c");
    }

    #[test]
    fn a_player_that_takes_no_commands_and_a_relay_are_not_chosen() {
        let mut l = list(["Paused", "Playing", "Stopped"]);
        l.told(&format!("{PREFIX}b"), Player { can_control: false, ..player(":1.b", "Playing", "t") });
        assert_eq!(chosen(&l), ":1.a");
        l.owned(RELAY, ":1.r");
        l.owned("org.example.Other", ":1.o");
        assert_eq!(l.entries.len(), 3);
        // An answer of the one that had the name before
        l.told(&format!("{PREFIX}a"), player(":1.old", "Playing", "t"));
        assert_eq!(choose(&l.entries).unwrap().playback, Playback::Paused);
    }

    #[test]
    fn what_a_player_tells_is_read() {
        let p = player(":1.a", "Paused", "Title");
        assert_eq!((p.title.as_str(), p.artist.as_str(), p.album.as_str()), ("Title", "One, Two", "Album"));
        assert_eq!((p.length, p.position, p.position_now()), (Some(180_000_000), Some(60_000_000), Some(60_000_000)));
        assert!(p.can_seek && p.can_control);
        assert_eq!(p.track, "/track/1");
        for private in ["Title", "One", "Album", "Player\""] {
            assert!(!format!("{p:?}").contains(private), "{p:?}");
        }
        // Nothing told, or nonsense
        let mut odd = Properties::new();
        let p = Player::read(":1.a", "n", &odd);
        assert_eq!((p.playback, p.rate, p.position, p.length), (Playback::Stopped, 1.0, None, None));
        for (name, value) in
            [("Rate", Variant::F64(0.0)), ("Position", Variant::I64(-5)), ("Metadata", Variant::I32(1))]
        {
            odd.insert(name.into(), value.try_to_owned().unwrap());
        }
        assert_eq!(Player { read_at: p.read_at, ..Player::read(":1.a", "n", &odd) }, p);
        assert_eq!(number(Some(&Variant::U64(7))), Some(7));
        assert_eq!(number(Some(&Variant::U64(u64::MAX))), None);
        assert_eq!(name_on_bus("org.mpris.MediaPlayer2.vlc.instance42"), "vlc");
    }

    #[test]
    fn the_position_moves_on_while_it_plays() {
        let mut p = player(":1.a", "Playing", "t");
        p.read_at = Instant::now().checked_sub(Duration::from_secs(10)).unwrap();
        p.rate = 2.0;
        let now = p.position_now().unwrap();
        assert!((80_000_000..81_000_000).contains(&now), "{now}");
        p.position = Some(179_000_000);
        assert_eq!(p.position_now(), p.length, "not past the end");
    }

    /// A player on the bus
    struct Fake {
        bus: Connection,
        properties: Arc<Mutex<Properties>>,
        /// The commands it got
        got: Receiver<String>,
    }

    impl Fake {
        fn start(on: &Bus, name: &str, playback: &str) -> Fake {
            let properties = Arc::new(Mutex::new(properties(playback, "Title")));
            let (tx, got) = mpsc::channel();
            let its = properties.clone();
            let identity = name.to_uppercase();
            let bus = service(on, &format!("{PREFIX}{name}"), move |call| {
                let body = call.body();
                let command = match member(call).as_str() {
                    "GetAll" => return Some(answer(call, &*its.lock().unwrap())),
                    "Get" => return Some(answer(call, &Variant::from(identity.as_str()))),
                    "Previous" => return Some(unknown(call)),
                    "Next" => return None,
                    "SetPosition" => {
                        let (track, to) = body.deserialize::<(ObjectPath<'_>, i64)>().unwrap();
                        format!("SetPosition {track} {to}")
                    }
                    "Seek" => format!("Seek {}", body.deserialize::<i64>().unwrap()),
                    other => other.to_owned(),
                };
                tx.send(command).unwrap();
                Some(answer(call, &()))
            });
            Fake { bus, properties, got }
        }

        fn now(&self, playback: &str) {
            let new: Properties =
                [("PlaybackStatus".to_owned(), Variant::from(playback).try_to_owned().unwrap())].into();
            self.properties.lock().unwrap().extend(new.clone());
            let signal = (PLAYER, new, Vec::<String>::new());
            zbus::block_on(self.bus.emit_signal(None::<&str>, PATH, PROPERTIES, "PropertiesChanged", &signal)).unwrap();
        }

        fn command(&self) -> String {
            self.got.recv_timeout(SOON).expect("a command")
        }
    }

    fn watch(bus: &Bus) -> (Result<Players, Refusal>, Receiver<()>) {
        let (tx, changes) = mpsc::channel();
        let address = bus.address().to_owned();
        let changed = move || {
            let _ = tx.send(());
        };
        (Players::on(move || Builder::address(address.as_str()), changed), changes)
    }

    /// Waits until the chosen player is as `is` wants it
    fn until(players: &Players, changes: &Receiver<()>, is: impl Fn(Option<&Player>) -> bool) {
        let deadline = Instant::now() + SOON;
        while !is(players.current().as_ref()) {
            let left = deadline.saturating_duration_since(Instant::now());
            changes.recv_timeout(left).unwrap_or_else(|_| panic!("still {:?}", players.current()));
        }
    }

    #[test]
    fn buttons_go_to_the_player_in_use() {
        let Some(bus) = Bus::start() else { return };
        let first = Fake::start(&bus, "first", "Paused");
        let (players, changes) = watch(&bus);
        let players = players.unwrap();
        assert_eq!(players.count(), 1);
        let p = players.current().unwrap();
        assert_eq!((p.name.as_str(), p.title.as_str(), p.playback), ("FIRST", "Title", Playback::Paused));
        players.press(&p, Button::PlayPause).unwrap();
        assert_eq!(first.command(), "PlayPause");

        // One that comes later, and plays
        let second = Fake::start(&bus, "second.instance7", "Playing");
        until(&players, &changes, |p| p.is_some_and(|p| p.name.starts_with("SECOND")));
        let p = players.current().unwrap();
        players.press(&p, Button::Stop).unwrap();
        players.go_to(&p, 1_000_000).unwrap();
        assert_eq!([second.command(), second.command()], ["Stop", "SetPosition /track/1 1000000"]);
        assert_eq!(players.press(&p, Button::Previous), Err(Refusal::Refused));
        assert_eq!(players.press(&p, Button::Next), Err(Refusal::NoAnswer));
        assert!(first.got.try_recv().is_err());

        first.now("Playing");
        until(&players, &changes, |p| p.is_some_and(|p| p.name == "FIRST"));
        first.now("Paused");
        until(&players, &changes, |p| p.is_some_and(|p| p.name.starts_with("SECOND")));
        zbus::block_on(second.bus.close()).unwrap();
        until(&players, &changes, |p| p.is_some_and(|p| p.name == "FIRST" && p.playback == Playback::Paused));
        assert_eq!(players.press(&p, Button::Play), Err(Refusal::NotInstalled));
        zbus::block_on(first.bus.close()).unwrap();
        until(&players, &changes, |p| p.is_none());
        assert!(!players.ended());
    }

    #[test]
    fn a_jump_moves_the_position() {
        let Some(bus) = Bus::start() else { return };
        let fake = Fake::start(&bus, "a", "Paused");
        let (players, changes) = watch(&bus);
        let players = players.unwrap();
        zbus::block_on(fake.bus.emit_signal(None::<&str>, PATH, PLAYER, "Seeked", &5_000_000i64)).unwrap();
        until(&players, &changes, |p| p.is_some_and(|p| p.position == Some(5_000_000)));
        // Without a track to name, relative to where it is
        let p = Player { track: String::new(), ..players.current().unwrap() };
        players.go_to(&p, 3_000_000).unwrap();
        assert_eq!(fake.command(), "Seek -2000000");
    }

    /// It has its name before it can answer
    #[test]
    fn a_player_that_did_not_answer_is_asked_again() {
        let Some(bus) = Bus::start() else { return };
        let ready = Arc::new(AtomicBool::new(false));
        let is_ready = ready.clone();
        let _player = service(&bus, &format!("{PREFIX}slow"), move |call| {
            Some(match member(call).as_str() {
                "GetAll" if is_ready.load(Ordering::Acquire) => answer(call, &properties("Paused", "t")),
                _ => unknown(call),
            })
        });
        let (players, _changes) = watch(&bus);
        let players = players.unwrap();
        assert_eq!((players.count(), players.current()), (1, None));
        ready.store(true, Ordering::Release);
        players.ask_again();
        assert_eq!(players.current().unwrap().name, "slow");
    }

    #[test]
    fn the_end_of_the_bus_is_told() {
        let Some(bus) = Bus::start() else { return };
        let _fake = Fake::start(&bus, "a", "Playing");
        let (players, changes) = watch(&bus);
        let players = players.unwrap();
        assert!(players.current().is_some());
        assert!(changes.recv_timeout(SHORT).is_err(), "nothing changed");
        drop(bus);
        until(&players, &changes, |p| p.is_none());
        assert!(players.ended());
        drop(players);
        let nowhere = || Builder::address("unix:path=/nonexistent/bluecaster-test");
        assert_eq!(Players::on(nowhere, || {}).err(), Some(Refusal::NoBus));
    }
}
