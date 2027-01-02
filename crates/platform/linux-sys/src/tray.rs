//! The icon in the system tray, by freedesktop.org's StatusNotifierItem, with
//! the com.canonical.dbusmenu menu that goes with it. Both are objects on the
//! session's D-Bus, and the desktop draws them.
//!
//! The desktop has a tray while org.kde.StatusNotifierWatcher is on the bus
//! and says that something shows the icons. It can come and go at any time:
//! a panel that starts later or crashes, an extension of GNOME that is turned
//! on or off, a locked screen. A thread of its own hears of that, registers
//! the icon again and tells when the icon shows and when it does not. No
//! service is started.
//!
//! On Wayland a program may take the user to its window only with a token of
//! the desktop's. KDE added ProvideXdgActivationToken to the item for that: the
//! desktop calls it before the click it belongs to. A desktop that does not
//! call it gives no token, and the window may stay behind the others.
//!
//! Nothing here logs what the menu says, nor a token.
//!
//! Tested with a stand-in for the desktop on a bus of its own. Not yet seen
//! on a real one.

use std::collections::HashMap;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::task::Poll;
use std::thread::JoinHandle;
use std::time::Duration;

use zbus::connection::{Builder, Connection};
use zbus::export::futures_core::Stream;
use zbus::message::Type;
use zbus::{MatchRule, Message, MessageStream, ObjectPath, OwnedVariant, Variant, fdo};

use crate::realtime_kit::refusal;
use crate::thread_priority::Refusal;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
/// Where the desktops look for the item of a name
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const MENU_PATH: &str = "/MenuBar";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// For one question to the desktop
const ANSWER: Duration = Duration::from_secs(3);
/// For the connection and the name
const START: Duration = Duration::from_secs(8);

/// A longer activation token is not one
const MAX_TOKEN: usize = 1024;

/// The menu itself, as an entry's number
const ROOT: i32 = 0;

/// The icon at one size: ARGB, the bytes of each pixel in this order, row by
/// row from the top
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub width: i32,
    pub height: i32,
    pub argb: Vec<u8>,
}

/// An entry of the menu
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Item {
        /// The caller's name for it, which [`Action::Chosen`] has
        id: String,
        label: String,
        enabled: bool,
        /// None: no check mark at any time
        checked: Option<bool>,
    },
    Separator,
}

/// What the tray shows
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// The tooltip: its first line, and what is below it
    pub title: String,
    pub text: String,
    pub menu: Vec<Entry>,
}

/// What the user did
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A click on the icon
    Click,
    /// The entry of the menu with this id
    Chosen(String),
}

/// A token is a short word. What is not one could not be passed on to the
/// window.
fn is_token(token: &str) -> bool {
    (1..=MAX_TOKEN).contains(&token.len()) && !token.contains(char::is_control)
}

/// The view, and the numbers its entries have on the bus: `first`, and up
struct Shown {
    view: View,
    first: i32,
    revision: u32,
}

/// What a new view changed
#[derive(Debug, PartialEq, Eq)]
struct Changes {
    tooltip: bool,
    menu: bool,
}

impl Shown {
    fn new(view: View) -> Shown {
        Shown { view, first: ROOT + 1, revision: 1 }
    }

    fn set(&mut self, view: View) -> Changes {
        let tooltip = (&view.title, &view.text) != (&self.view.title, &self.view.text);
        let menu = view.menu != self.view.menu;
        if menu {
            // Other entries get other numbers: a click on a menu that was
            // open meanwhile must not do what another entry says
            if !same_entries(&view.menu, &self.view.menu) {
                let next = self.first.saturating_add(self.view.menu.len() as i32);
                self.first = if next > i32::MAX / 2 { ROOT + 1 } else { next };
            }
            self.revision = self.revision.wrapping_add(1);
        }
        self.view = view;
        Changes { tooltip, menu }
    }

    fn entry(&self, number: i32) -> Option<&Entry> {
        let at = number.checked_sub(self.first)?;
        self.view.menu.get(usize::try_from(at).ok()?)
    }

    fn numbered(&self) -> impl Iterator<Item = (i32, &Entry)> {
        (self.first..).zip(&self.view.menu)
    }

    /// `parent` with the entries below it, or None: no such entry. `depth`
    /// is how many levels below it are asked for, -1 all; there is one.
    fn layout(&self, parent: i32, depth: i32, names: &[String]) -> Option<Layout> {
        if parent != ROOT {
            return Some((parent, properties(self.entry(parent)?, names), Vec::new()));
        }
        let entry = |(number, e)| Variant::from((number, properties(e, names), Vec::<Variant<'static>>::new()));
        let entries = if depth == 0 { Vec::new() } else { self.numbered().map(entry).collect() };
        Some((ROOT, root_properties(names), entries))
    }

    /// The id of the entry that a click was on; None: nothing to do
    fn clicked(&self, number: i32, event: &str) -> Option<String> {
        match self.entry(number) {
            Some(Entry::Item { id, enabled: true, .. }) if event == "clicked" => Some(id.clone()),
            _ => None,
        }
    }
}

/// They differ in their check marks at most, and in what can be chosen
fn same_entries(a: &[Entry], b: &[Entry]) -> bool {
    let same = |(a, b): (&Entry, &Entry)| match (a, b) {
        (Entry::Separator, Entry::Separator) => true,
        (Entry::Item { id: a, label: la, .. }, Entry::Item { id: b, label: lb, .. }) => (a, la) == (b, lb),
        _ => false,
    };
    a.len() == b.len() && a.iter().zip(b).all(same)
}

type Properties = HashMap<String, Variant<'static>>;
/// An entry: its number, its properties, and the entries below it, each a
/// layout again
type Layout = (i32, Properties, Vec<Variant<'static>>);

/// Those of `names`, or all without a name
fn asked(all: Vec<(&str, Variant<'static>)>, names: &[String]) -> Properties {
    let wanted = |name: &str| names.is_empty() || names.iter().any(|n| n == name);
    all.into_iter().filter(|(name, _)| wanted(name)).map(|(name, v)| (name.to_owned(), v)).collect()
}

fn root_properties(names: &[String]) -> Properties {
    asked(vec![("children-display", "submenu".into())], names)
}

/// A property that is not there has its usual value: a "standard" entry that
/// shows and can be chosen
fn properties(entry: &Entry, names: &[String]) -> Properties {
    let all = match entry {
        Entry::Separator => vec![("type", "separator".into())],
        Entry::Item { label, enabled, checked, .. } => {
            // One "_" marks the letter that chooses the entry
            let mut all = vec![("label", Variant::from(label.replace('_', "__")))];
            if !enabled {
                all.push(("enabled", false.into()));
            }
            if let Some(checked) = checked {
                all.push(("toggle-type", "checkmark".into()));
                all.push(("toggle-state", i32::from(*checked).into()));
            }
            all
        }
    };
    asked(all, names)
}

/// Passes on what the user does, with the token that came before it
struct Act {
    token: Mutex<Option<String>>,
    tell: Box<dyn Fn(Action, Option<String>) + Send + Sync>,
}

impl Act {
    /// A token is for the next action only, whatever it is
    fn act(&self, action: Action) {
        (self.tell)(action, self.token().take());
    }

    fn token(&self) -> MutexGuard<'_, Option<String>> {
        self.token.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn lock(shown: &Mutex<Shown>) -> MutexGuard<'_, Shown> {
    shown.lock().unwrap_or_else(|e| e.into_inner())
}

type Pixmap = (i32, i32, Vec<u8>);

struct ItemObject {
    /// The program's name
    name: String,
    icons: Vec<Pixmap>,
    shown: Arc<Mutex<Shown>>,
    act: Arc<Act>,
}

/// Every property of the specification: a desktop may read any of them.
/// "spawn = false", here and at the menu: a call is done before the next one
/// starts, so the token is there when its click comes
#[zbus::interface(name = "org.kde.StatusNotifierItem", spawn = false)]
impl ItemObject {
    #[zbus(property(emits_changed_signal = "false"))]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn id(&self) -> &str {
        &self.name
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn title(&self) -> &str {
        &self.name
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn window_id(&self) -> i32 {
        0
    }

    /// No name: a desktop that prefers one it cannot find would show nothing
    #[zbus(property(emits_changed_signal = "false"))]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn icon_theme_path(&self) -> &str {
        ""
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        self.icons.clone()
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn overlay_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn overlay_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn attention_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn attention_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn attention_movie_name(&self) -> &str {
        ""
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        let shown = lock(&self.shown);
        // The text may have markup, the title may not
        let text = shown.view.text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        (String::new(), Vec::new(), shown.view.title.clone(), text)
    }

    /// A click is [`Action::Click`], not the menu
    #[zbus(property(emits_changed_signal = "false"))]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked(MENU_PATH)
    }

    fn activate(&self, _x: i32, _y: i32) {
        self.act.act(Action::Click);
    }

    /// For the click on the icon or in the menu that follows
    fn provide_xdg_activation_token(&self, token: String) {
        *self.act.token() = is_token(&token).then_some(token);
    }

    /// The middle button
    fn secondary_activate(&self, _x: i32, _y: i32) {}

    /// The desktop shows the menu itself
    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}
}

struct MenuObject {
    shown: Arc<Mutex<Shown>>,
    act: Arc<Act>,
}

impl MenuObject {
    /// False: no such entry
    fn on_event(&self, number: i32, event: &str) -> bool {
        // Not locked while the caller runs, who may set another view
        let (there, chosen) = {
            let shown = lock(&self.shown);
            (number == ROOT || shown.entry(number).is_some(), shown.clicked(number, event))
        };
        if let Some(id) = chosen {
            self.act.act(Action::Chosen(id));
        }
        there
    }
}

fn no_entry() -> fdo::Error {
    fdo::Error::InvalidArgs("no such entry".into())
}

#[zbus::interface(name = "com.canonical.dbusmenu", spawn = false)]
impl MenuObject {
    #[zbus(property(emits_changed_signal = "false"))]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(&self, parent: i32, depth: i32, names: Vec<String>) -> fdo::Result<(u32, Layout)> {
        let shown = lock(&self.shown);
        Ok((shown.revision, shown.layout(parent, depth, &names).ok_or_else(no_entry)?))
    }

    /// All entries without a number; the numbers that are none are left out
    fn get_group_properties(&self, numbers: Vec<i32>, names: Vec<String>) -> Vec<(i32, Properties)> {
        let shown = lock(&self.shown);
        let wanted = |number: i32| numbers.is_empty() || numbers.contains(&number);
        let root = wanted(ROOT).then(|| (ROOT, root_properties(&names)));
        let entries = shown.numbered().filter(|(n, _)| wanted(*n)).map(|(n, e)| (n, properties(e, &names)));
        root.into_iter().chain(entries).collect()
    }

    fn get_property(&self, number: i32, name: &str) -> fdo::Result<Variant<'static>> {
        let shown = lock(&self.shown);
        let names = [name.to_owned()];
        let mut found = match shown.entry(number) {
            Some(entry) => properties(entry, &names),
            None if number == ROOT => root_properties(&names),
            None => return Err(no_entry()),
        };
        found.remove(name).ok_or_else(|| fdo::Error::InvalidArgs("no such property".into()))
    }

    fn event(&self, number: i32, event: &str, _data: Variant<'_>, _time: u32) -> fdo::Result<()> {
        if self.on_event(number, event) { Ok(()) } else { Err(no_entry()) }
    }

    /// -> the numbers that are no entries
    fn event_group(&self, events: Vec<(i32, String, OwnedVariant, u32)>) -> Vec<i32> {
        events.into_iter().filter(|(number, event, ..)| !self.on_event(*number, event)).map(|(n, ..)| n).collect()
    }

    /// The menu is always up to date
    fn about_to_show(&self, _number: i32) -> bool {
        false
    }

    /// -> the entries to read again, and the numbers that are no entries
    fn about_to_show_group(&self, numbers: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        let shown = lock(&self.shown);
        (Vec::new(), numbers.into_iter().filter(|n| *n != ROOT && shown.entry(*n).is_none()).collect())
    }
}

/// The icon in the tray, whether or not the desktop has one now, until it is
/// dropped
pub struct Tray {
    bus: Connection,
    shown: Arc<Mutex<Shown>>,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    /// `name` is the program's. `act` gets what the user does, with the token
    /// that lets a window come to the front on Wayland, and `visible`
    /// whether the icon shows, whenever that changed: at first it does not.
    /// Both run on threads of the tray's: they should return quickly and must
    /// not drop the tray.
    pub fn new(
        name: &str,
        icons: Vec<Icon>,
        view: View,
        act: impl Fn(Action, Option<String>) + Send + Sync + 'static,
        visible: impl Fn(bool) + Send + 'static,
    ) -> Result<Tray, Refusal> {
        Tray::on(Builder::session(), name, icons, view, act, visible)
    }

    fn on(
        bus: Builder<'static>,
        name: &str,
        icons: Vec<Icon>,
        view: View,
        act: impl Fn(Action, Option<String>) + Send + Sync + 'static,
        visible: impl Fn(bool) + Send + 'static,
    ) -> Result<Tray, Refusal> {
        let shown = Arc::new(Mutex::new(Shown::new(view)));
        let act = Arc::new(Act { token: Mutex::new(None), tell: Box::new(act) });
        let icons = icons.into_iter().map(|i| (i.width, i.height, i.argb)).collect();
        let item = ItemObject { name: name.to_owned(), icons, shown: shown.clone(), act: act.clone() };
        let menu = MenuObject { shown: shown.clone(), act };
        // No room in the channel: a start that nobody waits for any more
        // fails to send, and the thread ends
        let (started, start) = mpsc::sync_channel(0);
        let stopping = Arc::new(AtomicBool::new(false));
        let stops = stopping.clone();
        let thread = std::thread::Builder::new()
            .name("tray-watch".into())
            .spawn(move || {
                zbus::block_on(async {
                    let mut desktop = match Desktop::connect(bus, item, menu).await {
                        Ok(desktop) => desktop,
                        Err(e) => {
                            let _ = started.send(Err(e));
                            return;
                        }
                    };
                    if started.send(Ok(desktop.bus.clone())).is_err() {
                        return;
                    }
                    desktop
                        .watch(|now| {
                            if !stops.load(Ordering::Acquire) {
                                visible(now);
                            }
                        })
                        .await;
                });
            })
            .map_err(|_| Refusal::NoAnswer)?;
        let bus = start.recv_timeout(START).unwrap_or(Err(Refusal::NoAnswer))?;
        Ok(Tray { bus, shown, stopping, thread: Some(thread) })
    }

    /// Shows `view` from now on. The desktop is told only of a change.
    pub fn set(&self, view: View) {
        let (changes, revision) = {
            let mut shown = lock(&self.shown);
            (shown.set(view), shown.revision)
        };
        let tell = async {
            if changes.tooltip {
                self.bus.emit_signal(None::<&str>, ITEM_PATH, ITEM, "NewToolTip", &()).await?;
            }
            if changes.menu {
                self.bus.emit_signal(None::<&str>, MENU_PATH, MENU, "LayoutUpdated", &(revision, ROOT)).await?;
            }
            Ok::<_, zbus::Error>(())
        };
        if let Err(e) = zbus::block_on(tell) {
            tracing::debug!("tray: the desktop was not told of a change: {}", refusal(&e));
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        // Ends the thread's streams, and the desktop takes the icon away
        let _ = zbus::block_on(self.bus.clone().close());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The desktop's side: whether it has a tray, and shows this icon
struct Desktop {
    bus: Connection,
    /// The name of this item on the bus
    item: String,
    /// The watcher comes and goes
    owners: MessageStream,
    /// What shows the icons comes and goes
    hosts: MessageStream,
}

impl Desktop {
    async fn connect(bus: Builder<'static>, item: ItemObject, menu: MenuObject) -> Result<Desktop, Refusal> {
        let bus = bus.method_timeout(ANSWER).serve_at(ITEM_PATH, item).serve_at(MENU_PATH, menu);
        let bus = bus.build().await.map_err(|_| Refusal::NoBus)?;
        // As the specification forms it
        let item = format!("{ITEM}-{}-1", std::process::id());
        let start = async {
            bus.request_name(item.as_str()).await?;
            // Heard before the first look, so that no change falls between
            let rule = MatchRule::builder()
                .msg_type(Type::Signal)
                .sender(DBUS)
                .path(DBUS_PATH)
                .interface(DBUS)
                .member("NameOwnerChanged")
                .arg(0, WATCHER)
                .build()?;
            let owners = MessageStream::for_match_rule(rule, &bus, None).await?;
            let rule = MatchRule::builder().msg_type(Type::Signal).path(WATCHER_PATH).interface(WATCHER).build()?;
            let hosts = MessageStream::for_match_rule(rule, &bus, None).await?;
            Ok::<_, zbus::Error>((owners, hosts))
        };
        let (owners, hosts) = start.await.map_err(|e| refusal(&e))?;
        Ok(Desktop { bus, item, owners, hosts })
    }

    /// Until the connection ends
    async fn watch(&mut self, visible: impl Fn(bool)) {
        let mut registered = self.has_watcher().await && self.register().await;
        let mut was = false;
        loop {
            let now = registered && self.has_host().await;
            if now != was {
                visible(now);
                was = now;
            }
            match self.next().await {
                Some(News::Watcher(there)) => registered = there && self.register().await,
                Some(News::Hosts) => {}
                None => break,
            }
        }
        if was {
            visible(false);
        }
    }

    async fn next(&mut self) -> Option<News> {
        loop {
            let (owners, hosts) = (&mut self.owners, &mut self.hosts);
            let message = poll_fn(|cx| match Pin::new(&mut *owners).poll_next(cx) {
                Poll::Pending => Pin::new(&mut *hosts).poll_next(cx),
                ready => ready,
            });
            // An error is the connection's, and the last item
            let Ok(message) = message.await? else { continue };
            if let Some(news) = News::read(&message) {
                return Some(news);
            }
        }
    }

    /// Asked first: a call to the name could start a service
    async fn has_watcher(&self) -> bool {
        let answer = self.bus.call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "NameHasOwner", &WATCHER).await;
        answer.and_then(|a| a.body().deserialize()).unwrap_or(false)
    }

    async fn register(&self) -> bool {
        let register = "RegisterStatusNotifierItem";
        let answer = self.bus.call_method(Some(WATCHER), WATCHER_PATH, Some(WATCHER), register, &self.item).await;
        match answer {
            Ok(_) => true,
            Err(e) => {
                tracing::info!("tray: the desktop did not take the icon: {}", refusal(&e));
                false
            }
        }
    }

    /// One that does not say so is taken to show icons
    async fn has_host(&self) -> bool {
        let property = (WATCHER, "IsStatusNotifierHostRegistered");
        let answer = self.bus.call_method(Some(WATCHER), WATCHER_PATH, Some(PROPERTIES), "Get", &property).await;
        let value = answer.and_then(|a| a.body().deserialize::<OwnedVariant>());
        !matches!(value.as_deref(), Ok(Variant::Bool(false)))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum News {
    /// A watcher came (true), or the one there was left
    Watcher(bool),
    /// Look again whether something shows the icons
    Hosts,
}

impl News {
    fn read(signal: &Message) -> Option<News> {
        match signal.header().member()?.as_str() {
            "NameOwnerChanged" => {
                let body = signal.body();
                let (name, _, owner) = body.deserialize::<(&str, &str, &str)>().ok()?;
                (name == WATCHER).then_some(News::Watcher(!owner.is_empty()))
            }
            "StatusNotifierHostRegistered" | "StatusNotifierHostUnregistered" => Some(News::Hosts),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use zbus::export::serde::Serialize;
    use zbus::export::serde::de::DeserializeOwned;
    use zbus::{DynamicType, Type as Typed};

    use super::*;
    use crate::test_bus::{Bus, answer, member, service, unknown};

    const SOON: Duration = Duration::from_secs(5);
    const SHORT: Duration = Duration::from_millis(300);

    fn item(id: &str, label: &str) -> Entry {
        Entry::Item { id: id.into(), label: label.into(), enabled: true, checked: None }
    }

    fn device(id: &str, label: &str, checked: bool) -> Entry {
        Entry::Item { id: id.into(), label: label.into(), enabled: true, checked: Some(checked) }
    }

    fn view(menu: Vec<Entry>) -> View {
        View { title: "BlueCaster".into(), text: String::new(), menu }
    }

    /// Open, a line, two devices, and one entry that cannot be chosen
    fn menu() -> Vec<Entry> {
        vec![
            item("open", "Open"),
            Entry::Separator,
            device("profile:0", "WH_1000", true),
            device("profile:1", "Buds", false),
            Entry::Item { id: "stop".into(), label: "Stop".into(), enabled: false, checked: None },
        ]
    }

    fn text(properties: &Properties) -> Vec<String> {
        let mut all: Vec<_> = properties.iter().map(|(name, v)| format!("{name}={v:?}")).collect();
        all.sort();
        all
    }

    fn owned(all: Vec<(&str, Variant<'static>)>) -> Vec<String> {
        text(&all.into_iter().map(|(n, v)| (n.to_owned(), v)).collect())
    }

    #[test]
    fn entries_have_the_properties_of_the_menu_protocol() {
        let of = |e: &Entry| text(&properties(e, &[]));
        assert_eq!(of(&Entry::Separator), owned(vec![("type", "separator".into())]));
        assert_eq!(of(&item("open", "Open")), owned(vec![("label", "Open".into())]));
        let checked = |state: i32| {
            owned(vec![
                ("label", "WH__1000".into()),
                ("toggle-type", "checkmark".into()),
                ("toggle-state", state.into()),
            ])
        };
        assert_eq!(of(&device("a", "WH_1000", true)), checked(1));
        assert_eq!(of(&device("a", "WH_1000", false)), checked(0));
        let off = Entry::Item { id: "stop".into(), label: "Stop".into(), enabled: false, checked: None };
        assert_eq!(of(&off), owned(vec![("label", "Stop".into()), ("enabled", false.into())]));
        // Only what is asked for
        assert_eq!(text(&properties(&off, &["enabled".into(), "icon-name".into()])), ["enabled=Bool(false)"]);
    }

    #[test]
    fn the_layout_has_the_entries_below_the_menu() {
        let shown = Shown::new(view(menu()));
        let (root, properties, entries) = shown.layout(ROOT, -1, &[]).unwrap();
        assert_eq!((root, entries.len()), (0, 5));
        assert_eq!(text(&properties), owned(vec![("children-display", "submenu".into())]));
        assert_eq!(entries[0].value_signature().to_string(), "(ia{sv}av)");
        // Not the entries, one of them alone, and none
        assert!(shown.layout(ROOT, 0, &[]).unwrap().2.is_empty());
        let (number, properties, below) = shown.layout(2, -1, &[]).unwrap();
        assert_eq!((number, below.len(), text(&properties)), (2, 0, owned(vec![("type", "separator".into())])));
        for none in [-1, 6, i32::MIN, i32::MAX] {
            assert!(shown.layout(none, -1, &[]).is_none(), "{none}");
        }
    }

    #[test]
    fn only_a_click_on_an_entry_that_can_be_chosen_counts() {
        let shown = Shown::new(view(menu()));
        assert_eq!(shown.clicked(3, "clicked").as_deref(), Some("profile:0"));
        for (number, event) in [(3, "hovered"), (2, "clicked"), (5, "clicked"), (0, "clicked"), (9, "clicked")] {
            assert_eq!(shown.clicked(number, event), None, "{number} {event}");
        }
    }

    #[test]
    fn a_click_on_an_older_menu_does_nothing_else() {
        let mut shown = Shown::new(view(menu()));
        // The same view again, and another check mark: the numbers stay
        assert_eq!(shown.set(view(menu())), Changes { tooltip: false, menu: false });
        assert_eq!(shown.revision, 1);
        let mut checked = menu();
        checked[2] = device("profile:0", "WH_1000", false);
        assert_eq!(shown.set(view(checked)), Changes { tooltip: false, menu: true });
        assert_eq!((shown.revision, shown.clicked(3, "clicked").as_deref()), (2, Some("profile:0")));
        // Other devices under the same ids
        let mut other = menu();
        other[2] = device("profile:0", "Buds", false);
        other[3] = device("profile:1", "WH_1000", false);
        shown.set(view(other));
        assert!((1..=5).all(|old| shown.entry(old).is_none()));
        assert_eq!(shown.clicked(8, "clicked").as_deref(), Some("profile:0"));
        // The numbers do not run out
        shown.first = i32::MAX / 2;
        shown.set(view(menu()));
        assert_eq!(shown.first, 1);
        let tooltip = View { text: "LDAC".into(), ..view(menu()) };
        assert_eq!(shown.set(tooltip), Changes { tooltip: true, menu: false });
    }

    /// Stands in for the desktop's watcher
    struct Panel {
        bus: Connection,
        /// The items that registered
        items: Receiver<String>,
        shows: Arc<AtomicBool>,
    }

    impl Panel {
        fn start(on: &Bus, shows: bool) -> Panel {
            let (tx, items) = mpsc::channel();
            let shows = Arc::new(AtomicBool::new(shows));
            let its_shows = shows.clone();
            let bus = service(on, WATCHER, move |call| {
                Some(match member(call).as_str() {
                    "RegisterStatusNotifierItem" => {
                        tx.send(call.body().deserialize::<String>().unwrap()).unwrap();
                        answer(call, &())
                    }
                    "Get" => {
                        let property = call.body().deserialize::<(String, String)>().unwrap();
                        assert_eq!(property, (WATCHER.to_owned(), "IsStatusNotifierHostRegistered".to_owned()));
                        answer(call, &Variant::from(its_shows.load(Ordering::Acquire)))
                    }
                    _ => unknown(call),
                })
            });
            Panel { bus, items, shows }
        }

        fn host(&self, there: bool) {
            self.shows.store(there, Ordering::Release);
            let signal = if there { "StatusNotifierHostRegistered" } else { "StatusNotifierHostUnregistered" };
            zbus::block_on(self.bus.emit_signal(None::<&str>, WATCHER_PATH, WATCHER, signal, &())).unwrap();
        }

        fn leave(self) {
            zbus::block_on(self.bus.close()).unwrap();
        }
    }

    struct Started {
        tray: Tray,
        acts: Receiver<(Action, Option<String>)>,
        visible: Receiver<bool>,
    }

    fn start(bus: &Bus) -> Started {
        let (act, acts) = mpsc::channel();
        let (see, visible) = mpsc::channel();
        let icon = Icon { width: 1, height: 1, argb: vec![255, 1, 2, 3] };
        let act = move |a, token| act.send((a, token)).unwrap();
        let see = move |v| see.send(v).unwrap();
        let tray = Tray::on(bus.builder(), "BlueCaster", vec![icon], view(menu()), act, see).unwrap();
        Started { tray, acts, visible }
    }

    /// Asks the item as a desktop does
    fn ask<B, R>(bus: &Connection, item: &str, path: &str, interface: &str, method: &str, body: &B) -> zbus::Result<R>
    where
        B: Serialize + DynamicType,
        R: DeserializeOwned + Typed,
    {
        let answer = zbus::block_on(bus.call_method(Some(item), path, Some(interface), method, body))?;
        answer.body().deserialize()
    }

    #[test]
    fn a_desktop_reads_the_icon_and_its_menu() {
        let Some(bus) = Bus::start() else { return };
        let panel = Panel::start(&bus, true);
        let Started { tray, acts, visible } = start(&bus);
        assert_eq!(visible.recv_timeout(SOON), Ok(true));
        let name = panel.items.recv_timeout(SOON).unwrap();
        assert_eq!(name, format!("org.kde.StatusNotifierItem-{}-1", std::process::id()));

        let desktop = bus.connect();
        let all: HashMap<String, OwnedVariant> = ask(&desktop, &name, ITEM_PATH, PROPERTIES, "GetAll", &ITEM).unwrap();
        for (property, signature) in [
            ("Category", "s"),
            ("Id", "s"),
            ("Title", "s"),
            ("Status", "s"),
            ("WindowId", "i"),
            ("IconName", "s"),
            ("IconPixmap", "a(iiay)"),
            ("OverlayIconName", "s"),
            ("OverlayIconPixmap", "a(iiay)"),
            ("AttentionIconName", "s"),
            ("AttentionIconPixmap", "a(iiay)"),
            ("AttentionMovieName", "s"),
            ("ToolTip", "(sa(iiay)ss)"),
            ("ItemIsMenu", "b"),
            ("Menu", "o"),
        ] {
            assert_eq!(all[property].value_signature().to_string(), signature, "{property}");
        }
        assert_eq!(all["Status"], OwnedVariant::try_from(Variant::from("Active")).unwrap());
        let icon: Vec<Pixmap> = all["IconPixmap"].try_clone().unwrap().try_into().unwrap();
        assert_eq!(icon, [(1, 1, vec![255, 1, 2, 3])]);

        let everything = (0i32, -1i32, Vec::<String>::new());
        type Read = (u32, (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>));
        let read = |desktop| ask::<_, Read>(desktop, &name, MENU_PATH, MENU, "GetLayout", &everything).unwrap();
        let (revision, (root, _, entries)) = read(&desktop);
        assert_eq!((revision, root, entries.len()), (1, 0, 5));
        let version: OwnedVariant = ask(&desktop, &name, MENU_PATH, PROPERTIES, "Get", &(MENU, "Version")).unwrap();
        assert_eq!(version, OwnedVariant::from(3u32));
        type Group = Vec<(i32, HashMap<String, OwnedVariant>)>;
        let some = (vec![1i32, 3, 99], vec!["label"]);
        let group: Group = ask(&desktop, &name, MENU_PATH, MENU, "GetGroupProperties", &some).unwrap();
        assert_eq!(group.iter().map(|(n, p)| (*n, p.len())).collect::<Vec<_>>(), [(1, 1), (3, 1)]);
        let label: OwnedVariant = ask(&desktop, &name, MENU_PATH, MENU, "GetProperty", &(3i32, "label")).unwrap();
        assert_eq!(label, OwnedVariant::try_from(Variant::from("WH__1000")).unwrap());
        let update: bool = ask(&desktop, &name, MENU_PATH, MENU, "AboutToShow", &0i32).unwrap();
        assert!(!update);
        let layout = ask::<_, Read>(&desktop, &name, MENU_PATH, MENU, "GetLayout", &(99i32, -1i32, vec![""]));
        assert!(layout.is_err());

        // What the user does
        let _: () = ask(&desktop, &name, ITEM_PATH, ITEM, "Activate", &(5i32, 6i32)).unwrap();
        assert_eq!(acts.recv_timeout(SOON), Ok((Action::Click, None)));
        let click = |number: i32| (number, "clicked", Variant::from(0i32), 0u32);
        let _: () = ask(&desktop, &name, MENU_PATH, MENU, "Event", &click(4)).unwrap();
        assert_eq!(acts.recv_timeout(SOON), Ok((Action::Chosen("profile:1".into()), None)));
        let several = vec![click(1), click(99), click(5)];
        let unknown: Vec<i32> = ask(&desktop, &name, MENU_PATH, MENU, "EventGroup", &several).unwrap();
        assert_eq!(unknown, [99]);
        assert_eq!(acts.recv_timeout(SOON), Ok((Action::Chosen("open".into()), None)));
        assert!(acts.recv_timeout(SHORT).is_err());

        // A change is told, and only a change
        let rule = MatchRule::builder().msg_type(Type::Signal).path_namespace("/").interface(MENU).build().unwrap();
        let mut told = zbus::block_on(MessageStream::for_match_rule(rule, &desktop, None)).unwrap();
        tray.set(view(menu()));
        tray.set(View { title: "Connected".into(), text: "A & B".into(), menu: vec![item("open", "Open")] });
        let signal = zbus::block_on(poll_fn(|cx| Pin::new(&mut told).poll_next(cx))).unwrap().unwrap();
        assert_eq!(member(&signal), "LayoutUpdated");
        assert_eq!(signal.body().deserialize::<(u32, i32)>().unwrap(), (2, 0));
        assert_eq!(read(&desktop).1.2.len(), 1);
        let tip: OwnedVariant = ask(&desktop, &name, ITEM_PATH, PROPERTIES, "Get", &(ITEM, "ToolTip")).unwrap();
        let tip: (String, Vec<Pixmap>, String, String) = tip.try_into().unwrap();
        assert_eq!((tip.2.as_str(), tip.3.as_str()), ("Connected", "A &amp; B"));

        // Gone with the tray, which is not told to its owner
        drop(tray);
        assert!(ask::<_, bool>(&desktop, &name, MENU_PATH, MENU, "AboutToShow", &0i32).is_err());
        assert!(visible.recv_timeout(SHORT).is_err());
    }

    /// The desktop does not wait for an answer: the calls arrive together
    #[test]
    fn a_token_goes_with_the_click_after_it() {
        let Some(bus) = Bus::start() else { return };
        let panel = Panel::start(&bus, true);
        let Started { tray: _tray, acts, .. } = start(&bus);
        let name = panel.items.recv_timeout(SOON).unwrap();
        let desktop = bus.connect();
        let call = |path: &'static str, interface: &'static str, method: &'static str| {
            Message::method_call(path, method).destination(name.as_str()).interface(interface)
        };
        let send = |call: zbus::Result<Message>| zbus::block_on(desktop.send(&call.unwrap())).unwrap();
        let provide = |token: &str| send(call(ITEM_PATH, ITEM, "ProvideXdgActivationToken").build(&token));
        let click = || send(call(ITEM_PATH, ITEM, "Activate").build(&(0i32, 0i32)));
        let choose = |number: i32| {
            send(call(MENU_PATH, MENU, "Event").build(&(number, "clicked", Variant::from(0i32), 0u32)));
        };
        let open = || Action::Chosen("open".into());
        for i in 0..50 {
            let token = format!("token-{i}");
            provide(&token);
            click();
            provide(&token);
            choose(1);
            // Used up
            choose(1);
            for expected in [(Action::Click, Some(token.clone())), (open(), Some(token)), (open(), None)] {
                assert_eq!(acts.recv_timeout(SOON), Ok(expected));
            }
        }
        for none in ["", "a\nb", &"x".repeat(MAX_TOKEN + 1)] {
            provide("before");
            provide(none);
            click();
            assert_eq!(acts.recv_timeout(SOON), Ok((Action::Click, None)));
        }
    }

    #[test]
    fn the_tray_comes_and_goes() {
        let Some(bus) = Bus::start() else { return };
        let Started { tray, acts: _acts, visible } = start(&bus);
        assert!(visible.recv_timeout(SHORT).is_err(), "no tray, and nobody is told of one");
        // A watcher that nothing shows the icons for
        let panel = Panel::start(&bus, false);
        assert!(panel.items.recv_timeout(SOON).is_ok());
        assert!(visible.recv_timeout(SHORT).is_err());
        panel.host(true);
        assert_eq!(visible.recv_timeout(SOON), Ok(true));
        panel.host(false);
        assert_eq!(visible.recv_timeout(SOON), Ok(false));
        panel.host(true);
        assert_eq!(visible.recv_timeout(SOON), Ok(true));
        panel.leave();
        assert_eq!(visible.recv_timeout(SOON), Ok(false));
        // The next one gets the icon too
        let panel = Panel::start(&bus, true);
        assert!(panel.items.recv_timeout(SOON).is_ok());
        assert_eq!(visible.recv_timeout(SOON), Ok(true));
        // The end of the session
        drop(bus);
        assert_eq!(visible.recv_timeout(SOON), Ok(false));
        drop(tray);
    }

    #[test]
    fn without_a_bus_there_is_no_tray() {
        let nowhere = Builder::address("unix:path=/nonexistent/bus");
        let tray = Tray::on(nowhere, "BlueCaster", Vec::new(), View::default(), |_, _| (), |_| ());
        assert_eq!(tray.err(), Some(Refusal::NoBus));
    }
}
