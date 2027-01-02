//! Shortcut keys that work in every application, by the desktop portal's
//! org.freedesktop.portal.GlobalShortcuts on the session's D-Bus.
//!
//! The desktop holds the keys, on Wayland as on X11: this program says which
//! ones it would like, the desktop may ask the user, and then says which ones
//! it took and on which key. A desktop whose portal has no such interface has
//! no shortcut keys here.
//!
//! A session of the portal takes its shortcuts once. So other keys are another
//! session, and the one before it is closed first.
//!
//! The portal knows a program by the name of its desktop file. The programs
//! that it cannot tell from their process say it themselves
//! (org.freedesktop.host.portal.Registry); a portal without that interface
//! goes by the process.
//!
//! Nothing here logs a key or a token.
//!
//! Tested with a stand-in for the portal on a bus of its own. Not yet seen on
//! a real desktop.

use std::collections::HashMap;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use zbus::connection::{Builder, Connection};
use zbus::export::futures_core::Stream;
use zbus::export::serde::Serialize;
use zbus::message::Type;
use zbus::{DynamicType, MatchRule, Message, MessageStream, ObjectPath, OwnedVariant, Variant};

use crate::realtime_kit::refusal;
use crate::thread_priority::Refusal;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const REGISTRY: &str = "org.freedesktop.host.portal.Registry";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// For one question. The first one may start the portal.
const ANSWER: Duration = Duration::from_secs(10);
const START: Duration = Duration::from_secs(8);

/// A longer activation token is not one
const MAX_TOKEN: usize = 1024;

/// The modifiers as saved, in the order they are written, and as the portal
/// names them
const MODIFIERS: [(&str, &str); 4] = [("ctrl", "CTRL"), ("alt", "ALT"), ("shift", "SHIFT"), ("win", "LOGO")];

/// The keys other than letters, digits and F keys: as saved, and by the names
/// of the keyboard library that the portal goes by
const NAMED_KEYS: [(&str, &str); 26] = [
    ("space", "space"),
    ("pageup", "Page_Up"),
    ("pagedown", "Page_Down"),
    ("end", "End"),
    ("home", "Home"),
    ("left", "Left"),
    ("up", "Up"),
    ("right", "Right"),
    ("down", "Down"),
    ("insert", "Insert"),
    ("delete", "Delete"),
    ("num0", "KP_0"),
    ("num1", "KP_1"),
    ("num2", "KP_2"),
    ("num3", "KP_3"),
    ("num4", "KP_4"),
    ("num5", "KP_5"),
    ("num6", "KP_6"),
    ("num7", "KP_7"),
    ("num8", "KP_8"),
    ("num9", "KP_9"),
    ("nummultiply", "KP_Multiply"),
    ("numadd", "KP_Add"),
    ("numsubtract", "KP_Subtract"),
    ("numdecimal", "KP_Decimal"),
    ("numdivide", "KP_Divide"),
];

/// The portal's name for a key
fn key_name(key: &str) -> Option<String> {
    if let Some((_, name)) = NAMED_KEYS.iter().find(|(saved, _)| *saved == key) {
        return Some((*name).to_owned());
    }
    let plain = key.len() == 1 && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let f_key = || (1..=24).any(|n| key == format!("f{n}"));
    (plain || f_key()).then(|| if plain { key.to_owned() } else { key.to_ascii_uppercase() })
}

/// The modifiers held, as [`MODIFIERS`] has them, and the key
fn parse(spec: &str) -> Option<([bool; 4], String)> {
    let mut held = [false; 4];
    let mut key = None;
    for part in spec.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        let part = if part == "control" { "ctrl" } else { part.as_str() };
        match MODIFIERS.iter().position(|(saved, _)| *saved == part) {
            Some(at) => held[at] = true,
            None if key.is_none() && key_name(part).is_some() => key = Some(part.to_owned()),
            None => return None,
        }
    }
    // Without a modifier it would take the key from typing
    held.contains(&true).then_some((held, key?))
}

/// "Alt + Ctrl + R" -> "ctrl+alt+r": the same shortcut is always written the
/// same way. None if it is none.
pub fn normalize(spec: &str) -> Option<String> {
    let (held, key) = parse(spec)?;
    let mut parts: Vec<&str> = MODIFIERS.iter().zip(held).filter(|(_, on)| *on).map(|((saved, _), _)| *saved).collect();
    parts.push(&key);
    Some(parts.join("+"))
}

/// The shortcut as the portal reads it: "CTRL+ALT+r"
fn trigger(spec: &str) -> Option<String> {
    let (held, key) = parse(spec)?;
    let mut parts: Vec<&str> = MODIFIERS.iter().zip(held).filter(|(_, on)| *on).map(|((_, name), _)| *name).collect();
    let key = key_name(&key)?;
    parts.push(&key);
    Some(parts.join("+"))
}

/// A shortcut the program would like
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    /// The program's name for it. The desktop remembers the user's choice
    /// under it.
    pub id: String,
    /// What it does, for the user
    pub description: String,
    /// As saved: "ctrl+alt+r"
    pub key: String,
}

/// What the desktop said
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// No portal with shortcut keys is there (any more)
    Unavailable,
    /// There is one. It has not answered yet, or nothing was asked for.
    Available,
    /// The shortcuts it took, by their id, each with the key that it is on as
    /// the desktop writes it. Those that have no key are left out.
    Bound(HashMap<String, String>),
    /// The shortcut with this id was pressed, with the desktop's token for a
    /// window that opens
    Pressed(String, Option<String>),
}

/// Where the shortcuts are on their way into force
#[derive(Default)]
enum Step {
    #[default]
    Nothing,
    /// The portal answers `request` with a session
    Creating {
        request: String,
    },
    /// The user may be asked meanwhile
    Binding {
        request: String,
        session: String,
    },
    Bound {
        session: String,
    },
}

#[derive(Default)]
struct State {
    /// The bus' own name of the portal that was found; None: no portal, or one
    /// without shortcut keys
    portal: Option<String>,
    wanted: Vec<Shortcut>,
    step: Step,
    /// Makes each request's and session's name another one
    count: u32,
}

struct Shared {
    bus: Connection,
    app: String,
    state: Mutex<State>,
    tell: Box<dyn Fn(Told) + Send + Sync>,
}

/// The program's shortcut keys. While this is there, a thread listens to the
/// portal.
pub struct Shortcuts {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Shortcuts {
    /// `app`: the name of the program's desktop file. `start`: a portal that is
    /// not running is started, which only a program inside a desktop may do; one
    /// that starts later is used either way. `tell` must not drop this value.
    pub fn new(app: &str, start: bool, tell: impl Fn(Told) + Send + Sync + 'static) -> Result<Shortcuts, Refusal> {
        Shortcuts::on(Builder::session(), app, start, tell)
    }

    fn on(
        bus: Builder<'static>,
        app: &str,
        start: bool,
        tell: impl Fn(Told) + Send + Sync + 'static,
    ) -> Result<Shortcuts, Refusal> {
        // No room in the channel: a start that nobody waits for any more
        // fails to send, and the thread ends
        let (started, starting) = mpsc::sync_channel(0);
        let (app, tell) = (app.to_owned(), Box::new(tell));
        let thread = std::thread::Builder::new()
            .name("shortcut-keys".into())
            .spawn(move || {
                let (bus, streams) = match zbus::block_on(connect(bus)) {
                    Ok(connected) => connected,
                    Err(e) => {
                        let _ = started.send(Err(e));
                        return;
                    }
                };
                let shared = Arc::new(Shared { bus, app, state: Mutex::default(), tell });
                if started.send(Ok(shared.clone())).is_ok() {
                    shared.look(start);
                    shared.listen(streams);
                    shared.lost();
                }
            })
            .map_err(|_| Refusal::NoAnswer)?;
        let shared = starting.recv_timeout(START).unwrap_or(Err(Refusal::NoAnswer))?;
        Ok(Shortcuts { shared, thread: Some(thread) })
    }

    /// These from now on, and no others. The answer is a [`Told::Bound`].
    pub fn set(&self, wanted: Vec<Shortcut>) {
        let mut state = self.shared.state();
        if state.wanted == wanted && !matches!(state.step, Step::Nothing) {
            return;
        }
        state.wanted = wanted;
        self.shared.ask(&mut state);
    }
}

impl Drop for Shortcuts {
    fn drop(&mut self) {
        // The portal closes the sessions of a program that leaves the bus.
        // This also ends the thread's streams.
        let _ = zbus::block_on(self.shared.bus.clone().close());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The portal's signals, and the bus' about who has the portal's name
async fn connect(bus: Builder<'static>) -> Result<(Connection, [MessageStream; 2]), Refusal> {
    let bus = bus.method_timeout(ANSWER).build().await.map_err(|_| Refusal::NoBus)?;
    let streams = async {
        let portal = MatchRule::builder().msg_type(Type::Signal).sender(PORTAL).build()?;
        let owner = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(DBUS)
            .interface(DBUS)
            .member("NameOwnerChanged")
            .arg(0, PORTAL)
            .build()?;
        let portal = MessageStream::for_match_rule(portal, &bus, None).await?;
        Ok([portal, MessageStream::for_match_rule(owner, &bus, None).await?])
    };
    let streams = streams.await.map_err(|e: zbus::Error| refusal(&e))?;
    Ok((bus, streams))
}

type Options<'a> = HashMap<&'a str, Variant<'a>>;
type Results = HashMap<String, OwnedVariant>;
/// A shortcut in the portal's answers
type Taken = (String, Results);

fn text(v: Option<&OwnedVariant>) -> Option<&str> {
    match &**v? {
        Variant::Str(s) => Some(s.as_str()),
        Variant::ObjectPath(p) => Some(p.as_str()),
        _ => None,
    }
}

/// Those of the shortcuts that have a key
fn with_a_key(taken: Vec<Taken>) -> HashMap<String, String> {
    let key = |about: &Results| text(about.get("trigger_description")).filter(|t| !t.is_empty()).map(str::to_owned);
    taken.into_iter().filter_map(|(id, about)| Some((id, key(&about)?))).collect()
}

fn token(options: &Results) -> Option<String> {
    let token = text(options.get("activation_token"))?;
    ((1..=MAX_TOKEN).contains(&token.len()) && !token.contains(char::is_control)).then(|| token.to_owned())
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn call<B: Serialize + DynamicType>(
        &self,
        to: &str,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> zbus::Result<Message> {
        zbus::block_on(self.bus.call_method(Some(to), path, Some(interface), method, body))
    }

    /// Looks for the portal, and asks it for the shortcuts
    fn look(&self, start: bool) {
        let mut state = self.state();
        state.portal = self.find(start);
        state.step = Step::Nothing;
        if state.portal.is_none() {
            (self.tell)(Told::Unavailable);
        } else {
            self.ask(&mut state);
        }
    }

    /// The bus' name of a portal with shortcut keys
    fn find(&self, start: bool) -> Option<String> {
        if !start {
            let there = self.call(DBUS, DBUS_PATH, DBUS, "NameHasOwner", &PORTAL).ok()?;
            there.body().deserialize::<bool>().ok().filter(|there| *there)?;
        }
        // Before anything else is asked, or the portal has made up its mind.
        // Many portals do not know the question.
        let _ = self.call(PORTAL, PATH, REGISTRY, "Register", &(&self.app, Options::new()));
        self.call(PORTAL, PATH, PROPERTIES, "Get", &(SHORTCUTS, "version")).ok()?;
        self.call(DBUS, DBUS_PATH, DBUS, "GetNameOwner", &PORTAL).ok()?.body().deserialize().ok()
    }

    /// Asks for the shortcuts wanted, in a session of their own
    fn ask(&self, state: &mut State) {
        if state.portal.is_none() {
            return;
        }
        match &state.step {
            // They go into the session that is on its way
            Step::Creating { .. } => return,
            Step::Binding { session, .. } | Step::Bound { session } => {
                let _ = self.call(PORTAL, session, SESSION, "Close", &());
            }
            Step::Nothing => {}
        }
        state.step = Step::Nothing;
        (self.tell)(Told::Available);
        if state.wanted.is_empty() {
            return;
        }
        let (request, session) = (state.name(), state.name());
        let options = Options::from([
            ("handle_token", request.as_str().into()),
            ("session_handle_token", session.as_str().into()),
        ]);
        match self.request("CreateSession", &(options,)) {
            Some(request) => state.step = Step::Creating { request },
            None => (self.tell)(Told::Bound(HashMap::new())),
        }
    }

    /// The path of the request that the portal answers later
    fn request<B: Serialize + DynamicType>(&self, method: &str, body: &B) -> Option<String> {
        let answer = self.call(PORTAL, PATH, SHORTCUTS, method, body).ok()?;
        answer.body().deserialize::<ObjectPath<'_>>().ok().map(|path| path.to_string())
    }

    fn bind(&self, state: &mut State, session: String) {
        let about = |s: &Shortcut| {
            let mut about = Options::from([("description", s.description.clone().into())]);
            if let Some(trigger) = trigger(&s.key) {
                about.insert("preferred_trigger", trigger.into());
            }
            (s.id.clone(), about)
        };
        let shortcuts: Vec<(String, Options<'_>)> = state.wanted.iter().map(about).collect();
        let name = state.name();
        let options = Options::from([("handle_token", name.as_str().into())]);
        let request = ObjectPath::try_from(session.as_str())
            .ok()
            .and_then(|path| self.request("BindShortcuts", &(path, shortcuts, "", options)));
        state.step = match request {
            Some(request) => Step::Binding { request, session },
            None => {
                (self.tell)(Told::Bound(HashMap::new()));
                Step::Bound { session }
            }
        };
    }

    /// Until the connection ends
    fn listen(&self, mut streams: [MessageStream; 2]) {
        loop {
            let next = poll_fn(|cx| {
                for stream in &mut streams {
                    if let std::task::Poll::Ready(message) = Pin::new(stream).poll_next(cx) {
                        return std::task::Poll::Ready(message);
                    }
                }
                std::task::Poll::Pending
            });
            match zbus::block_on(next) {
                None => return,
                // An error is the connection's, and the last item
                Some(Err(_)) => {}
                Some(Ok(message)) => {
                    // What cannot be read is not for this program
                    let _ = self.heard(&message);
                }
            }
        }
    }

    fn heard(&self, message: &Message) -> Option<()> {
        let (header, body) = (message.header(), message.body());
        let path = header.path()?.as_str();
        match (header.interface()?.as_str(), header.member()?.as_str()) {
            (REQUEST, "Response") => {
                let (code, results) = body.deserialize::<(u32, Results)>().ok()?;
                self.answered(path, (code == 0).then_some(results));
            }
            (SESSION, "Closed") => {
                let mut state = self.state();
                if state.session() == Some(path) {
                    state.step = Step::Nothing;
                    (self.tell)(Told::Bound(HashMap::new()));
                }
            }
            (SHORTCUTS, "ShortcutsChanged") => {
                let (session, taken) = body.deserialize::<(ObjectPath<'_>, Vec<Taken>)>().ok()?;
                if self.state().session() == Some(session.as_str()) {
                    (self.tell)(Told::Bound(with_a_key(taken)));
                }
            }
            (SHORTCUTS, "Activated") => {
                let (session, id, _time, options) =
                    body.deserialize::<(ObjectPath<'_>, String, u64, Results)>().ok()?;
                let ours = self.state().session() == Some(session.as_str());
                if ours {
                    (self.tell)(Told::Pressed(id, token(&options)));
                }
            }
            (DBUS, "NameOwnerChanged") => {
                let (_, _, new) = body.deserialize::<(&str, &str, &str)>().ok()?;
                if new.is_empty() {
                    self.lost();
                } else if self.state().portal.as_deref() != Some(new) {
                    self.look(false);
                }
            }
            _ => {}
        }
        Some(())
    }

    /// The answer to `request`; None: refused, by the user or the desktop
    fn answered(&self, request: &str, results: Option<Results>) {
        let mut state = self.state();
        match std::mem::take(&mut state.step) {
            Step::Creating { request: ours } if ours == request => {
                match results.and_then(|r| text(r.get("session_handle")).map(str::to_owned)) {
                    Some(session) => self.bind(&mut state, session),
                    None => (self.tell)(Told::Bound(HashMap::new())),
                }
            }
            Step::Binding { request: ours, session } if ours == request => {
                state.step = Step::Bound { session };
                let taken = results.and_then(|mut r| r.remove("shortcuts"));
                let taken = taken.and_then(|t| Vec::<Taken>::try_from(t).ok()).unwrap_or_default();
                (self.tell)(Told::Bound(with_a_key(taken)));
            }
            other => state.step = other,
        }
    }

    fn lost(&self) {
        let mut state = self.state();
        state.step = Step::Nothing;
        if state.portal.take().is_some() {
            (self.tell)(Told::Unavailable);
        }
    }
}

impl State {
    fn name(&mut self) -> String {
        self.count = self.count.wrapping_add(1);
        format!("bluecaster{}", self.count)
    }

    fn session(&self) -> Option<&str> {
        match &self.step {
            Step::Binding { session, .. } | Step::Bound { session } => Some(session),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc::Receiver;

    use super::*;
    use crate::test_bus::{Bus, answer, member, service, unknown};

    const SOON: Duration = Duration::from_secs(5);
    const SHORT: Duration = Duration::from_millis(300);
    const APP: &str = "org.example.App";

    #[test]
    fn a_shortcut_is_written_one_way() {
        assert_eq!(normalize(" Alt + Control + R ").as_deref(), Some("ctrl+alt+r"));
        assert_eq!(normalize("win+shift+PageUp").as_deref(), Some("shift+win+pageup"));
        for none in
            ["", "r", "ctrl", "ctrl+alt", "ctrl+r+s", "ctrl+tab", "ctrl+f25", "ctrl+f0", "ctrl+f01", "cmd+r", "ctrl+é"]
        {
            assert_eq!(normalize(none), None, "{none}");
        }
    }

    #[test]
    fn the_portal_gets_its_own_names() {
        for (saved, portal) in [
            ("ctrl+alt+r", "CTRL+ALT+r"),
            ("win+shift+f12", "SHIFT+LOGO+F12"),
            ("ctrl+1", "CTRL+1"),
            ("ctrl+num1", "CTRL+KP_1"),
            ("alt+pagedown", "ALT+Page_Down"),
            ("ctrl+space", "CTRL+space"),
        ] {
            assert_eq!(trigger(saved).as_deref(), Some(portal));
        }
        assert_eq!(trigger("r"), None);
    }

    /// What the stand-in was asked
    #[derive(Debug, PartialEq, Eq)]
    enum Asked {
        Register(String),
        /// Id, description and trigger of each
        Bind(Vec<(String, String, String)>),
        Close(String),
    }

    /// Stands in for the portal. Its sessions are s1, s2, ...; the answer to
    /// BindShortcuts is up to the test.
    struct Portal {
        bus: Connection,
        asked: Receiver<Asked>,
    }

    type Bind = (zbus::OwnedObjectPath, Vec<(String, Results)>, String, Results);

    impl Portal {
        fn start(on: &Bus, has_shortcuts: bool) -> Portal {
            let (tx, asked) = mpsc::channel();
            let sessions = AtomicU32::new(0);
            // The service's own connection, for the answers it sends later
            let own = Arc::new(Mutex::new(None::<Connection>));
            let its_own = own.clone();
            let bus = service(on, PORTAL, move |call| {
                let to = call.header().sender().unwrap().to_owned();
                Some(match member(call).as_str() {
                    "Register" => {
                        tx.send(Asked::Register(call.body().deserialize::<(String, Results)>().unwrap().0)).unwrap();
                        answer(call, &())
                    }
                    "Get" if has_shortcuts => answer(call, &Variant::from(1u32)),
                    "CreateSession" => {
                        let n = sessions.fetch_add(1, Ordering::Relaxed) + 1;
                        let bus = its_own.lock().unwrap().clone().expect("the bus");
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(30));
                            let results = HashMap::from([("session_handle", Variant::from(format!("/s{n}")))]);
                            let request = format!("/create{n}");
                            zbus::block_on(bus.emit_signal(Some(&to), request, REQUEST, "Response", &(0u32, results)))
                                .unwrap();
                        });
                        answer(call, &ObjectPath::try_from(format!("/create{n}")).unwrap())
                    }
                    "BindShortcuts" => {
                        let (session, shortcuts, parent, _) = call.body().deserialize::<Bind>().unwrap();
                        assert_eq!(parent, "");
                        let of = |about: &Results, what| text(about.get(what)).unwrap_or_default().to_owned();
                        let list = shortcuts
                            .iter()
                            .map(|(id, a)| (id.clone(), of(a, "description"), of(a, "preferred_trigger")));
                        tx.send(Asked::Bind(list.collect())).unwrap();
                        answer(call, &ObjectPath::try_from(format!("/bind{}", session.as_str())).unwrap())
                    }
                    "Close" => {
                        tx.send(Asked::Close(call.header().path().unwrap().to_string())).unwrap();
                        answer(call, &())
                    }
                    _ => unknown(call),
                })
            });
            *own.lock().unwrap() = Some(bus.clone());
            Portal { bus, asked }
        }

        fn asked(&self) -> Asked {
            self.asked.recv_timeout(SOON).expect("a call")
        }

        fn signal<B: Serialize + DynamicType>(&self, path: &str, interface: &str, name: &str, body: &B) {
            zbus::block_on(self.bus.emit_signal(None::<&str>, path, interface, name, body)).unwrap();
        }

        /// The user's answer about the shortcuts of `session`
        fn bound(&self, session: &str, code: u32, taken: &[(&str, &str)]) {
            let results = HashMap::from([("shortcuts", Variant::from(list(taken)))]);
            self.signal(&format!("/bind{session}"), REQUEST, "Response", &(code, results));
        }

        fn press(&self, session: &str, id: &str, options: Options<'_>) {
            let session = ObjectPath::try_from(session).unwrap();
            self.signal(PATH, SHORTCUTS, "Activated", &(session, id, 1u64, options));
        }
    }

    fn list(taken: &[(&str, &str)]) -> Vec<(String, HashMap<String, Variant<'static>>)> {
        let about = |key: &str| HashMap::from([("trigger_description".to_owned(), Variant::from(key.to_owned()))]);
        taken.iter().map(|(id, key)| ((*id).to_owned(), about(key))).collect()
    }

    fn shortcuts(bus: &Bus, start: bool) -> (Shortcuts, Receiver<Told>) {
        let (tx, told) = mpsc::channel();
        let tell = move |t| {
            let _ = tx.send(t);
        };
        (Shortcuts::on(bus.builder(), APP, start, tell).unwrap(), told)
    }

    fn want(id: &str, key: &str) -> Shortcut {
        Shortcut { id: id.into(), description: format!("Does {id}"), key: key.into() }
    }

    fn bind(id: &str, trigger: &str) -> Asked {
        Asked::Bind(vec![(id.into(), format!("Does {id}"), trigger.into())])
    }

    fn keys(taken: &[(&str, &str)]) -> Told {
        Told::Bound(taken.iter().map(|(id, key)| ((*id).to_owned(), (*key).to_owned())).collect())
    }

    #[test]
    fn the_desktop_holds_the_keys_it_took() {
        let Some(bus) = Bus::start() else { return };
        let portal = Portal::start(&bus, true);
        let (keys_of, told) = shortcuts(&bus, true);
        let next = || told.recv_timeout(SOON).expect("news");
        assert_eq!(portal.asked(), Asked::Register(APP.into()));
        assert_eq!(next(), Told::Available);
        keys_of.set(vec![want("a", "ctrl+alt+r")]);
        assert_eq!(next(), Told::Available);
        assert_eq!(portal.asked(), bind("a", "CTRL+ALT+r"));
        // One has a key, one lost its to another program
        portal.bound("/s1", 0, &[("a", "Ctrl+Alt+R"), ("b", "")]);
        assert_eq!(next(), keys(&[("a", "Ctrl+Alt+R")]));

        portal.press("/s9", "a", Options::new());
        portal.press("/s1", "a", Options::new());
        assert_eq!(next(), Told::Pressed("a".into(), None));
        portal.press("/s1", "a", Options::from([("activation_token", "t1".into())]));
        assert_eq!(next(), Told::Pressed("a".into(), Some("t1".into())));

        // The user changed the key in the desktop's settings
        let session = ObjectPath::try_from("/s1").unwrap();
        portal.signal(PATH, SHORTCUTS, "ShortcutsChanged", &(session, list(&[("a", "Meta+A")])));
        assert_eq!(next(), keys(&[("a", "Meta+A")]));

        // The same again asks nothing; others are another session
        keys_of.set(vec![want("a", "ctrl+alt+r")]);
        assert!(told.recv_timeout(SHORT).is_err());
        keys_of.set(vec![want("a", "ctrl+alt+s")]);
        assert_eq!(portal.asked(), Asked::Close("/s1".into()));
        assert_eq!(portal.asked(), bind("a", "CTRL+ALT+s"));
        assert_eq!(next(), Told::Available);
        // Cancelled by the user
        portal.bound("/s2", 1, &[]);
        assert_eq!(next(), keys(&[]));
        keys_of.set(Vec::new());
        assert_eq!(portal.asked(), Asked::Close("/s2".into()));
        assert_eq!(next(), Told::Available);
        assert!(portal.asked.recv_timeout(SHORT).is_err());
    }

    #[test]
    fn keys_changed_while_a_session_is_made_go_into_it() {
        let Some(bus) = Bus::start() else { return };
        let portal = Portal::start(&bus, true);
        let (keys_of, _told) = shortcuts(&bus, true);
        assert_eq!(portal.asked(), Asked::Register(APP.into()));
        keys_of.set(vec![want("a", "ctrl+1")]);
        keys_of.set(vec![want("b", "ctrl+2")]);
        assert_eq!(portal.asked(), bind("b", "CTRL+2"));
        assert!(portal.asked.recv_timeout(SHORT).is_err());
    }

    #[test]
    fn a_portal_that_comes_later_or_again_gets_the_keys() {
        let Some(bus) = Bus::start() else { return };
        let (keys_of, told) = shortcuts(&bus, false);
        let next = || told.recv_timeout(SOON).expect("news");
        assert_eq!(next(), Told::Unavailable);
        keys_of.set(vec![want("a", "ctrl+1")]);
        assert!(told.recv_timeout(SHORT).is_err());
        for _ in 0..2 {
            let portal = Portal::start(&bus, true);
            assert_eq!(portal.asked(), Asked::Register(APP.into()));
            assert_eq!(portal.asked(), bind("a", "CTRL+1"));
            assert_eq!(next(), Told::Available);
            portal.bound("/s1", 0, &[("a", "Ctrl+1")]);
            assert_eq!(next(), keys(&[("a", "Ctrl+1")]));
            zbus::block_on(portal.bus.close()).unwrap();
            assert_eq!(next(), Told::Unavailable);
        }
        drop(bus);
        assert!(told.recv_timeout(SHORT).is_err());
    }

    #[test]
    fn a_portal_without_shortcut_keys_is_none() {
        let Some(bus) = Bus::start() else { return };
        let _portal = Portal::start(&bus, false);
        let (keys_of, told) = shortcuts(&bus, true);
        assert_eq!(told.recv_timeout(SOON), Ok(Told::Unavailable));
        keys_of.set(vec![want("a", "ctrl+1")]);
        assert!(told.recv_timeout(SHORT).is_err());
    }

    #[test]
    fn a_session_the_desktop_closes_has_no_keys() {
        let Some(bus) = Bus::start() else { return };
        let portal = Portal::start(&bus, true);
        let (keys_of, told) = shortcuts(&bus, true);
        let next = || told.recv_timeout(SOON).expect("news");
        keys_of.set(vec![want("a", "ctrl+1")]);
        assert_eq!((portal.asked(), portal.asked()), (Asked::Register(APP.into()), bind("a", "CTRL+1")));
        portal.bound("/s1", 0, &[("a", "Ctrl+1")]);
        while next() != keys(&[("a", "Ctrl+1")]) {}
        portal.signal("/s1", SESSION, "Closed", &Options::new());
        assert_eq!(next(), keys(&[]));
        // The same keys are asked for again
        keys_of.set(vec![want("a", "ctrl+1")]);
        assert_eq!(portal.asked(), bind("a", "CTRL+1"));
    }
}
