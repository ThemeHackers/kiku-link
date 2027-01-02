//! Sleep and resume, as systemd-logind (org.freedesktop.login1, also
//! provided by elogind) tells of them on the system's D-Bus.
//!
//! logind sends PrepareForSleep(true) before the system sleeps and
//! PrepareForSleep(false) after it woke, or when it did not sleep after all.
//! It does not wait for anyone by itself. A "delay" lock makes it wait until
//! the lock is let go of, 5 seconds at most unless the system says
//! otherwise.
//!
//! Tested with a stand-in for logind on a bus of its own. Not yet run on a
//! computer that really went to sleep.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use zbus::connection::{Builder, Connection};
use zbus::export::futures_core::Stream;
use zbus::message::Type;
use zbus::{MatchRule, MessageStream, OwnedFd};

use crate::realtime_kit::refusal;
use crate::thread_priority::Refusal;

const NAME: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
/// For one question
const ANSWER: Duration = Duration::from_secs(1);
/// For all of the start, which the core waits for
const START: Duration = Duration::from_secs(3);

/// What the system does
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sleep {
    /// It is about to sleep
    Starts,
    /// It woke, or stayed awake after all
    Ended,
}

/// Calls back when the system goes to sleep and when it wakes, until it is
/// dropped. A thread of its own waits for the messages.
///
/// The system sleeps only once the callback has returned from
/// [`Sleep::Starts`], within logind's limit.
pub struct SleepWatch {
    bus: Connection,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl SleepWatch {
    /// `callback` runs on the watch's thread. It should return quickly, and
    /// must not drop the watch, which waits for that thread.
    pub fn new(callback: impl Fn(Sleep) + Send + 'static) -> Result<SleepWatch, Refusal> {
        SleepWatch::on(Builder::system(), callback)
    }

    fn on(bus: Builder<'static>, callback: impl Fn(Sleep) + Send + 'static) -> Result<SleepWatch, Refusal> {
        // No room in the channel: a start that nobody waits for any more
        // fails to send, and the thread ends
        let (started, start) = mpsc::sync_channel(0);
        let stopping = Arc::new(AtomicBool::new(false));
        let stops = stopping.clone();
        let thread = std::thread::Builder::new()
            .name("sleep-watch".into())
            .spawn(move || {
                zbus::block_on(async {
                    let mut messages = match Messages::start(bus).await {
                        Ok(messages) => messages,
                        Err(e) => {
                            let _ = started.send(Err(e));
                            return;
                        }
                    };
                    if started.send(Ok(messages.bus.clone())).is_err() {
                        return;
                    }
                    messages.hand_out(callback).await;
                    if !stops.load(Ordering::Acquire) {
                        tracing::warn!("no more sleep / resume notifications: the D-Bus connection ended");
                    }
                });
            })
            .map_err(|_| Refusal::NoAnswer)?;
        let bus = start.recv_timeout(START).unwrap_or(Err(Refusal::NoAnswer))?;
        Ok(SleepWatch { bus, stopping, thread: Some(thread) })
    }
}

impl Drop for SleepWatch {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        // Ends the thread's stream
        let _ = zbus::block_on(self.bus.clone().close());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// logind's messages, and the lock that makes it wait
struct Messages {
    bus: Connection,
    stream: MessageStream,
    lock: Option<OwnedFd>,
}

impl Messages {
    async fn start(bus: Builder<'static>) -> Result<Messages, Refusal> {
        let bus = bus.method_timeout(ANSWER).build().await.map_err(|_| Refusal::NoBus)?;
        // Heard before the lock is asked for, so that no sleep falls between
        let stream = async {
            let rule = MatchRule::builder()
                .msg_type(Type::Signal)
                .sender(NAME)
                .path(PATH)
                .interface(MANAGER)
                .member("PrepareForSleep")
                .build()?;
            MessageStream::for_match_rule(rule, &bus, None).await
        };
        let stream = stream.await.map_err(|e| refusal(&e))?;
        let lock = match delay_lock(&bus).await {
            Ok(lock) => Some(lock),
            Err(e @ (Refusal::NoBus | Refusal::NotInstalled)) => return Err(e),
            Err(e) => {
                without_lock(e);
                None
            }
        };
        Ok(Messages { bus, stream, lock })
    }

    /// Until the connection ends
    async fn hand_out(&mut self, callback: impl Fn(Sleep)) {
        while let Some(message) = poll_fn(|cx| Pin::new(&mut self.stream).poll_next(cx)).await {
            // An error is the connection's, and the last item
            let Ok(message) = message else { continue };
            match message.body().deserialize::<bool>() {
                Ok(true) => {
                    callback(Sleep::Starts);
                    // Closed: the system may sleep now
                    self.lock = None;
                }
                Ok(false) => {
                    callback(Sleep::Ended);
                    // A lock counts for one sleep
                    if self.lock.is_none() {
                        self.lock = delay_lock(&self.bus).await.inspect_err(|e| without_lock(*e)).ok();
                    }
                }
                Err(_) => tracing::debug!("a sleep notification that is not understood"),
            }
        }
    }
}

/// Sleep is still told of, but the system may be gone before it is dealt with
fn without_lock(why: Refusal) {
    tracing::debug!("the system will not wait for BlueCaster before it sleeps: {why}");
}

/// Makes logind wait before each sleep, until it is dropped. The two texts
/// are for `systemd-inhibit --list`.
async fn delay_lock(bus: &Connection) -> Result<OwnedFd, Refusal> {
    let lock = ("sleep", "BlueCaster", "Prepare Bluetooth for sleep", "delay");
    let reply = bus.call_method(Some(NAME), PATH, Some(MANAGER), "Inhibit", &lock).await.map_err(|e| refusal(&e))?;
    reply.body().deserialize().map_err(|e| refusal(&e))
}

#[cfg(test)]
mod tests {
    use std::io::{PipeReader, Read as _};
    use std::sync::mpsc::Receiver;

    use zbus::DBusError as _;

    use super::*;
    use crate::test_bus::Bus;

    const SOON: Duration = Duration::from_secs(5);
    const SHORT: Duration = Duration::from_millis(300);

    /// A watch, and what it told
    fn watch(bus: &Bus) -> (Result<SleepWatch, Refusal>, Receiver<Sleep>) {
        let (tx, told) = mpsc::channel();
        let watch = SleepWatch::on(bus.builder(), move |s| {
            let _ = tx.send(s);
        });
        (watch, told)
    }

    /// Stands in for logind
    struct Login1 {
        bus: Connection,
        /// The other end of each lock given out: it ends when the lock is
        /// let go of
        locks: Receiver<PipeReader>,
    }

    impl Login1 {
        fn start(on: &Bus, gives_locks: bool) -> Login1 {
            let bus = on.connect();
            let mut calls = MessageStream::from(&bus);
            zbus::block_on(bus.request_name(NAME)).unwrap();
            let (tx, locks) = mpsc::channel();
            let its_bus = bus.clone();
            std::thread::spawn(move || {
                zbus::block_on(async {
                    while let Some(Ok(call)) = poll_fn(|cx| Pin::new(&mut calls).poll_next(cx)).await {
                        let header = call.header();
                        if header.member().is_none_or(|m| m.as_str() != "Inhibit") {
                            continue;
                        }
                        let body = call.body();
                        let (what, who, _why, mode): (&str, &str, &str, &str) = body.deserialize().unwrap();
                        assert_eq!((what, who, mode), ("sleep", "BlueCaster", "delay"));
                        if gives_locks {
                            let (ours, theirs) = std::io::pipe().unwrap();
                            let theirs = zbus::Fd::from(std::os::fd::OwnedFd::from(theirs));
                            its_bus.reply(&header, &theirs).await.unwrap();
                            tx.send(ours).unwrap();
                        } else {
                            let no = zbus::fdo::Error::AccessDenied("no".into());
                            assert_eq!(no.name().as_str(), "org.freedesktop.DBus.Error.AccessDenied");
                            its_bus.reply_dbus_error(&header, no).await.unwrap();
                        }
                    }
                });
            });
            Login1 { bus, locks }
        }

        fn prepare_for_sleep(&self, starts: bool) {
            signal(&self.bus, starts);
        }

        fn lock(&self) -> Lock {
            let mut end = self.locks.recv_timeout(SOON).expect("a lock is asked for");
            let (tx, gone) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(end.read(&mut [0]).unwrap());
            });
            Lock(gone)
        }
    }

    struct Lock(Receiver<usize>);

    impl Lock {
        fn held(&self) -> bool {
            self.0.recv_timeout(SHORT).is_err()
        }

        fn let_go(&self) -> bool {
            self.0.recv_timeout(SOON) == Ok(0)
        }
    }

    fn signal(bus: &Connection, starts: bool) {
        zbus::block_on(bus.emit_signal(None::<&str>, PATH, MANAGER, "PrepareForSleep", &starts)).unwrap();
    }

    #[test]
    fn each_sleep_waits_for_the_callback() {
        let Some(bus) = Bus::start() else { return };
        let logind = Login1::start(&bus, true);
        let (tx, told) = mpsc::channel();
        let (go_on, wait) = mpsc::channel::<()>();
        let watch = SleepWatch::on(bus.builder(), move |s| {
            tx.send(s).unwrap();
            if s == Sleep::Starts {
                wait.recv().unwrap();
            }
        })
        .unwrap();
        let mut lock = logind.lock();
        for _ in 0..3 {
            logind.prepare_for_sleep(true);
            assert_eq!(told.recv_timeout(SOON), Ok(Sleep::Starts));
            assert!(lock.held(), "while the callback runs");
            go_on.send(()).unwrap();
            assert!(lock.let_go());
            logind.prepare_for_sleep(false);
            assert_eq!(told.recv_timeout(SOON), Ok(Sleep::Ended));
            lock = logind.lock();
        }
        assert!(lock.held(), "for the next sleep");
        drop(watch);
        assert!(lock.let_go());
        logind.prepare_for_sleep(true);
        assert!(told.recv_timeout(SHORT).is_err());
    }

    #[test]
    fn sleep_is_told_of_without_a_lock_too() {
        let Some(bus) = Bus::start() else { return };
        let logind = Login1::start(&bus, false);
        let (watch, told) = watch(&bus);
        let _watch = watch.unwrap();
        for _ in 0..2 {
            logind.prepare_for_sleep(true);
            assert_eq!(told.recv_timeout(SOON), Ok(Sleep::Starts));
            logind.prepare_for_sleep(false);
            assert_eq!(told.recv_timeout(SOON), Ok(Sleep::Ended));
        }
    }

    #[test]
    fn only_logind_is_heard() {
        let Some(bus) = Bus::start() else { return };
        let logind = Login1::start(&bus, true);
        let (watch, told) = watch(&bus);
        let _watch = watch.unwrap();
        signal(&bus.connect(), true);
        assert!(told.recv_timeout(SHORT).is_err());
        logind.prepare_for_sleep(true);
        assert_eq!(told.recv_timeout(SOON), Ok(Sleep::Starts));
    }

    #[test]
    fn a_system_without_logind_says_so() {
        let Some(bus) = Bus::start() else { return };
        assert_eq!(watch(&bus).0.err(), Some(Refusal::NotInstalled));
        let nowhere = Builder::address("unix:path=/nonexistent/bluecaster-test");
        assert_eq!(SleepWatch::on(nowhere, |_| {}).err(), Some(Refusal::NoBus));
    }

    /// The bus ends: so does the watch, and it can still be dropped
    #[test]
    fn a_bus_that_ends_does_not_hold_the_watch() {
        let Some(bus) = Bus::start() else { return };
        let _logind = Login1::start(&bus, true);
        let watch = watch(&bus).0.unwrap();
        drop(bus);
        drop(watch);
    }
}
