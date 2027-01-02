//! Notifications of the user's desktop, by freedesktop.org's Desktop
//! Notifications (org.freedesktop.Notifications on the session's D-Bus).
//!
//! Tested with a stand-in for the desktop on a bus of its own. Not yet seen
//! on a real one.

use std::collections::HashMap;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use zbus::connection::{Builder, Connection};
use zbus::export::futures_core::Stream;
use zbus::message::Type;
use zbus::{MatchRule, MessageStream, Variant};

use crate::realtime_kit::refusal;
use crate::thread_priority::Refusal;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// For one question. The first one may start the service.
const ANSWER: Duration = Duration::from_secs(3);
const START: Duration = Duration::from_secs(8);
/// The action that is a click on the notification itself
const CLICK: &str = "default";

/// What a notification says
#[derive(Clone, PartialEq, Eq)]
pub struct Notification {
    /// Empty: the text stands alone
    pub title: String,
    /// Plain text
    pub text: String,
    /// The web page that a click opens
    pub page: Option<String>,
}

/// The pages of the notifications that are shown, by the desktop's number
type Pages = Arc<Mutex<HashMap<u32, String>>>;

fn lock(pages: &Pages) -> MutexGuard<'_, HashMap<u32, String>> {
    pages.lock().unwrap_or_else(|e| e.into_inner())
}

/// The desktop's notifications. While this is there, a thread waits for
/// clicks on them.
pub struct Notifier {
    bus: Connection,
    pages: Pages,
    /// The desktop reads the text as markup
    markup: bool,
    /// The desktop tells of clicks
    clicks: bool,
    ended: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Notifier {
    /// `open` gets the page of a notification that was clicked. It runs on
    /// the thread that waits for clicks, and must not drop the notifier.
    pub fn new(open: impl Fn(&str) + Send + 'static) -> Result<Notifier, Refusal> {
        Notifier::on(Builder::session(), open)
    }

    fn on(bus: Builder<'static>, open: impl Fn(&str) + Send + 'static) -> Result<Notifier, Refusal> {
        // No room in the channel: a start that nobody waits for any more
        // fails to send, and the thread ends
        let (started, start) = mpsc::sync_channel(0);
        let (pages, ended) = (Pages::default(), Arc::new(AtomicBool::new(false)));
        let (its_pages, its_end) = (pages.clone(), ended.clone());
        let thread = std::thread::Builder::new()
            .name("notifications".into())
            .spawn(move || {
                zbus::block_on(async {
                    let (stream, about) = match connect(bus).await {
                        Ok((stream, about)) => (stream, about),
                        Err(e) => {
                            let _ = started.send(Err(e));
                            return;
                        }
                    };
                    if started.send(Ok(about)).is_ok() {
                        wait_for_clicks(stream, &its_pages, open).await;
                    }
                    its_end.store(true, Ordering::Release);
                });
            })
            .map_err(|_| Refusal::NoAnswer)?;
        let (bus, capabilities) = start.recv_timeout(START).unwrap_or(Err(Refusal::NoAnswer))?;
        let can = |what: &str| capabilities.iter().any(|c| c == what);
        let (markup, clicks) = (can("body-markup"), can("actions"));
        Ok(Notifier { bus, pages, markup, clicks, ended, thread: Some(thread) })
    }

    /// The bus went away: nothing can be shown any more
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// Ok: the desktop took it. It may still keep it back ("do not disturb").
    pub fn show(&self, n: &Notification) -> Result<(), Refusal> {
        let (summary, mut body) =
            if n.title.is_empty() { (&n.text, String::new()) } else { (&n.title, n.text.clone()) };
        // A desktop that tells of no click shows where to go instead
        if let Some(page) = n.page.as_ref().filter(|_| !self.clicks) {
            body = if body.is_empty() { page.clone() } else { format!("{body}\n{page}") };
        }
        if self.markup {
            body = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        }
        let page = n.page.as_ref().filter(|_| self.clicks);
        let actions = if page.is_some() { vec![CLICK, ""] } else { Vec::new() };
        let hints = HashMap::<&str, Variant<'_>>::new();
        // No icon, replaces none, and the desktop decides how long it stays
        let call = ("BlueCaster", 0u32, "", summary, &body, actions, hints, -1i32);
        // Held until the number is known: a click waits for it
        let mut pages = lock(&self.pages);
        let id = zbus::block_on(self.bus.call_method(Some(NAME), PATH, Some(NAME), "Notify", &call));
        let id = id.and_then(|id| id.body().deserialize::<u32>()).map_err(|e| refusal(&e))?;
        if let Some(page) = page {
            pages.insert(id, page.clone());
        }
        Ok(())
    }
}

impl Drop for Notifier {
    fn drop(&mut self) {
        // Ends the thread's stream
        let _ = zbus::block_on(self.bus.clone().close());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The desktop's signals, and what it can do
async fn connect(bus: Builder<'static>) -> Result<(MessageStream, (Connection, Vec<String>)), Refusal> {
    let bus = bus.method_timeout(ANSWER).build().await.map_err(|_| Refusal::NoBus)?;
    let stream = async {
        let rule = MatchRule::builder().msg_type(Type::Signal).sender(NAME).path(PATH).interface(NAME).build()?;
        MessageStream::for_match_rule(rule, &bus, None).await
    };
    let stream = stream.await.map_err(|e| refusal(&e))?;
    let capabilities = bus.call_method(Some(NAME), PATH, Some(NAME), "GetCapabilities", &()).await;
    let capabilities = capabilities.and_then(|c| c.body().deserialize()).map_err(|e| refusal(&e))?;
    Ok((stream, (bus, capabilities)))
}

/// Until the connection ends
async fn wait_for_clicks(mut stream: MessageStream, pages: &Pages, open: impl Fn(&str)) {
    while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
        // An error is the connection's, and the last item
        let Ok(message) = message else { continue };
        let header = message.header();
        let body = message.body();
        match header.member().map(|m| m.as_str()) {
            Some("ActionInvoked") => {
                let Ok((id, CLICK)) = body.deserialize::<(u32, &str)>() else { continue };
                let page = lock(pages).remove(&id);
                if let Some(page) = page {
                    open(&page);
                }
            }
            Some("NotificationClosed") => {
                if let Ok((id, _why)) = body.deserialize::<(u32, u32)>() {
                    lock(pages).remove(&id);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use zbus::OwnedVariant;

    use super::*;
    use crate::test_bus::{Bus, answer, member, service, unknown};

    const SOON: Duration = Duration::from_secs(5);
    const SHORT: Duration = Duration::from_millis(300);

    type Notify = (String, u32, String, String, String, Vec<String>, HashMap<String, OwnedVariant>, i32);

    /// Stands in for the desktop; its notifications have the numbers 1, 2, ...
    struct Desktop {
        bus: Connection,
        /// Summary, body and actions of each
        shown: Receiver<(String, String, Vec<String>)>,
    }

    impl Desktop {
        fn start(on: &Bus, can: &'static [&'static str]) -> Desktop {
            let (tx, shown) = mpsc::channel();
            let count = std::sync::atomic::AtomicU32::new(0);
            let bus = service(on, NAME, move |call| {
                Some(match member(call).as_str() {
                    "GetCapabilities" => answer(call, &can),
                    "Notify" => {
                        let (app, replaces, _, summary, body, actions, _, expires) =
                            call.body().deserialize::<Notify>().unwrap();
                        assert_eq!((app.as_str(), replaces, expires), ("BlueCaster", 0, -1));
                        tx.send((summary, body, actions)).unwrap();
                        answer(call, &(count.fetch_add(1, Ordering::Relaxed) + 1))
                    }
                    _ => unknown(call),
                })
            });
            Desktop { bus, shown }
        }

        fn signal<B: zbus::export::serde::Serialize + zbus::DynamicType>(&self, name: &str, body: &B) {
            zbus::block_on(self.bus.emit_signal(None::<&str>, PATH, NAME, name, body)).unwrap();
        }

        fn shown(&self) -> (String, String, Vec<String>) {
            self.shown.recv_timeout(SOON).expect("a notification")
        }
    }

    fn notifier(bus: &Bus) -> (Result<Notifier, Refusal>, Receiver<String>) {
        let (tx, opened) = mpsc::channel();
        let open = move |page: &str| tx.send(page.to_owned()).unwrap();
        (Notifier::on(bus.builder(), open), opened)
    }

    fn with_page(page: &str) -> Notification {
        Notification { title: "Title".into(), text: "A <b> & C".into(), page: Some(page.into()) }
    }

    #[test]
    fn a_click_opens_the_page_once() {
        let Some(bus) = Bus::start() else { return };
        let desktop = Desktop::start(&bus, &["body", "actions", "body-markup"]);
        let (notifier, opened) = notifier(&bus);
        let notifier = notifier.unwrap();
        for page in ["https://one", "https://two", "https://three"] {
            notifier.show(&with_page(page)).unwrap();
            let click = vec!["default".to_owned(), String::new()];
            assert_eq!(desktop.shown(), ("Title".into(), "A &lt;b&gt; &amp; C".into(), click));
        }
        desktop.signal("NotificationClosed", &(1u32, 2u32));
        desktop.signal("ActionInvoked", &(1u32, "default"));
        desktop.signal("ActionInvoked", &(3u32, "other"));
        desktop.signal("ActionInvoked", &(2u32, "default"));
        assert_eq!(opened.recv_timeout(SOON).as_deref(), Ok("https://two"));
        desktop.signal("ActionInvoked", &(2u32, "default"));
        // Of another program's notification, or from another program
        desktop.signal("ActionInvoked", &(9u32, "default"));
        let other = bus.connect();
        let click = (3u32, "default");
        zbus::block_on(other.emit_signal(None::<&str>, PATH, NAME, "ActionInvoked", &click)).unwrap();
        assert!(opened.recv_timeout(SHORT).is_err());
    }

    #[test]
    fn a_plain_desktop_gets_plain_text() {
        let Some(bus) = Bus::start() else { return };
        let desktop = Desktop::start(&bus, &["body"]);
        let notifier = notifier(&bus).0.unwrap();
        notifier.show(&with_page("https://one")).unwrap();
        assert_eq!(desktop.shown(), ("Title".into(), "A <b> & C\nhttps://one".into(), Vec::new()));
        // No title: the text stands alone
        notifier.show(&Notification { title: String::new(), text: "X: 10%".into(), page: None }).unwrap();
        assert_eq!(desktop.shown(), ("X: 10%".into(), String::new(), Vec::new()));
    }

    #[test]
    fn a_session_without_a_desktop_says_so() {
        let Some(bus) = Bus::start() else { return };
        assert_eq!(notifier(&bus).0.err(), Some(Refusal::NotInstalled));
        let _desktop = Desktop::start(&bus, &[]);
        let notifier = notifier(&bus).0.unwrap();
        assert!(!notifier.ended());
        drop(bus);
        let deadline = std::time::Instant::now() + SOON;
        while !notifier.ended() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(notifier.show(&with_page("https://one")).is_err());
    }
}
