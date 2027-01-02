//! RealtimeKit (org.freedesktop.RealtimeKit1): the system service that gives
//! a desktop user's threads a real-time priority, within its limits. The user
//! sets up nothing.
//!
//! Each question runs on a thread of its own and has [`ANSWER`] to end, so a
//! system bus that hangs does not hold up the audio. Without an answer nobody
//! asks again for [`RETRY`].

use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use zbus::DBusError;
use zbus::connection::{Builder, Connection};
use zbus::wire::OwnedVariant;

use crate::thread_priority::Refusal;

const NAME: &str = "org.freedesktop.RealtimeKit1";
const PATH: &str = "/org/freedesktop/RealtimeKit1";
/// For one question. The first one may start the service.
const ANSWER: Duration = Duration::from_secs(1);
/// How long a missing service counts as missing
const RETRY: Duration = Duration::from_secs(60);

/// What the service grants at most
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    pub max_priority: i32,
    pub min_nice: i32,
    /// RLIMIT_RTTIME must not be above it
    pub max_runtime: Duration,
}

pub(crate) fn limits() -> Result<Limits, Refusal> {
    static LIMITS: OnceLock<Limits> = OnceLock::new();
    if let Some(limits) = LIMITS.get() {
        return Ok(*limits);
    }
    let limits = ask(async |bus: &Connection| {
        let max_runtime = i64::try_from(property(bus, "RTTimeUSecMax").await?)?;
        Ok(Limits {
            max_priority: property(bus, "MaxRealtimePriority").await?.try_into()?,
            min_nice: property(bus, "MinNiceLevel").await?.try_into()?,
            max_runtime: Duration::from_micros(max_runtime.try_into().unwrap_or(0)),
        })
    })?;
    Ok(*LIMITS.get_or_init(|| limits))
}

/// Gives `thread` of this process a real-time priority
pub(crate) fn make_realtime(thread: i32, priority: u32) -> Result<(), Refusal> {
    let thread = u64::from(thread.unsigned_abs());
    ask(async move |bus: &Connection| {
        bus.call_method(Some(NAME), PATH, Some(NAME), "MakeThreadRealtime", &(thread, priority)).await.map(drop)
    })
}

/// Gives `thread` of this process a nice level below 0
pub(crate) fn make_high_priority(thread: i32, nice: i32) -> Result<(), Refusal> {
    let thread = u64::from(thread.unsigned_abs());
    ask(async move |bus: &Connection| {
        bus.call_method(Some(NAME), PATH, Some(NAME), "MakeThreadHighPriority", &(thread, nice)).await.map(drop)
    })
}

/// One property at a time: the service does not have GetAll, which zbus'
/// proxies call
async fn property(bus: &Connection, name: &str) -> zbus::Result<OwnedVariant> {
    let properties = "org.freedesktop.DBus.Properties";
    bus.call_method(Some(NAME), PATH, Some(properties), "Get", &(NAME, name)).await?.body().deserialize()
}

fn ask<T: Send + 'static>(
    question: impl AsyncFnOnce(&Connection) -> zbus::Result<T> + Send + 'static,
) -> Result<T, Refusal> {
    static MISSING: Mutex<Option<(Instant, Refusal)>> = Mutex::new(None);
    if let Some((since, why)) = *MISSING.lock().unwrap_or_else(|e| e.into_inner())
        && since.elapsed() < RETRY
    {
        return Err(why);
    }
    let answer = within(ANSWER, move || {
        zbus::block_on(async {
            let bus = Builder::system().method_timeout(ANSWER).build().await.map_err(|_| Refusal::NoBus)?;
            question(&bus).await.map_err(|e| refusal(&e))
        })
    });
    if let Err(why @ (Refusal::NoBus | Refusal::NotInstalled | Refusal::NoAnswer)) = answer {
        *MISSING.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), why));
    }
    answer
}

/// Runs `question` on a thread of its own. One that takes longer than `limit`
/// is left to end by itself.
fn within<T: Send + 'static>(
    limit: Duration,
    question: impl FnOnce() -> Result<T, Refusal> + Send + 'static,
) -> Result<T, Refusal> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("realtime-kit".into())
        .spawn(move || {
            let _ = tx.send(question());
        })
        .map_err(|_| Refusal::NoAnswer)?;
    rx.recv_timeout(limit).unwrap_or(Err(Refusal::NoAnswer))
}

/// Of any service on the bus, not only RealtimeKit
pub(crate) fn refusal(e: &zbus::Error) -> Refusal {
    match e {
        // The errors that D-Bus itself defines, and those of the service
        zbus::Error::FDO(e) => named(e.name().as_str()),
        zbus::Error::MethodError(name, ..) => named(name.as_str()),
        zbus::Error::InputOutput(_) => Refusal::NoAnswer,
        _ => Refusal::Refused,
    }
}

/// What a D-Bus error means: the bus says that nobody answers to the name, or
/// the service refuses
fn named(error: &str) -> Refusal {
    match error.strip_prefix("org.freedesktop.DBus.Error.") {
        Some("ServiceUnknown" | "NameHasNoOwner") => Refusal::NotInstalled,
        Some(e) if e.starts_with("Spawn.") => Refusal::NotInstalled,
        Some("NoReply" | "Timeout" | "TimedOut") => Refusal::NoAnswer,
        _ => Refusal::Refused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_service_is_told_from_a_refusal() {
        assert_eq!(named("org.freedesktop.DBus.Error.ServiceUnknown"), Refusal::NotInstalled);
        assert_eq!(named("org.freedesktop.DBus.Error.Spawn.ServiceNotFound"), Refusal::NotInstalled);
        assert_eq!(named("org.freedesktop.DBus.Error.NoReply"), Refusal::NoAnswer);
        assert_eq!(named("org.freedesktop.DBus.Error.AccessDenied"), Refusal::Refused);
        assert_eq!(named("org.freedesktop.PolicyKit1.Error.Failed"), Refusal::Refused);
    }

    /// As zbus reports an error reply with this name
    fn reply(name: &str) -> zbus::Error {
        let call = zbus::Message::method_call(PATH, "Get").build(&()).unwrap();
        zbus::Message::error(&call.header(), name).build(&"why").unwrap().into()
    }

    #[test]
    fn an_error_reply_keeps_its_meaning() {
        assert_eq!(refusal(&reply("org.freedesktop.DBus.Error.ServiceUnknown")), Refusal::NotInstalled);
        assert_eq!(refusal(&reply("org.freedesktop.DBus.Error.Spawn.ServiceNotFound")), Refusal::NotInstalled);
        assert_eq!(refusal(&reply("org.freedesktop.DBus.Error.NoReply")), Refusal::NoAnswer);
        assert_eq!(refusal(&reply("org.freedesktop.DBus.Error.AccessDenied")), Refusal::Refused);
        assert_eq!(refusal(&reply("org.freedesktop.PolicyKit1.Error.Failed")), Refusal::Refused);
    }

    #[test]
    fn a_question_without_an_answer_ends() {
        let started = Instant::now();
        let answer = within(Duration::from_millis(20), || {
            std::thread::sleep(Duration::from_secs(2));
            Ok(())
        });
        assert_eq!(answer, Err(Refusal::NoAnswer));
        assert!(started.elapsed() < Duration::from_secs(1));
        // One that panics is no answer either
        assert_eq!(
            within(Duration::from_secs(5), || -> Result<(), Refusal> { panic!("lost") }),
            Err(Refusal::NoAnswer)
        );
    }
}
