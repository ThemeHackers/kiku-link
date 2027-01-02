//! The IPC server: one task per connection ([`session`]). What the clients
//! connect to is the system's: Named Pipes on Windows (windows/server.rs), a
//! Unix domain socket elsewhere (portable/server.rs).
//!
//! Service mode (Windows only): every client is identified ([`Identify`])
//! and its requests checked against the rules (crate::rules).
//!
//! A connection says Hello, gets Welcome and a Snapshot, then the events of
//! every state change; requests run concurrently and their responses go out
//! through the same writer. A client that falls behind on events gets a new
//! snapshot instead (it sees the revision gap).
//!
//! The server runs before the core has started (crate::running::Starting):
//! Welcome goes out at once, the Snapshot and everything after it once the
//! core is ready.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ipc::{
    ClientMessage, ErrorInfo, Event, EventMessage, FrameReader, Method, Msg, PROTOCOL_VERSION, ServerMessage,
    read_frame, write_frame,
};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Semaphore, SemaphorePermit, broadcast, mpsc, oneshot};

use crate::running::Starting;
use crate::state::CoreState;

/// The pipes or the socket
#[cfg_attr(windows, path = "windows/server.rs")]
#[cfg_attr(not(windows), path = "portable/server.rs")]
mod system;
pub(crate) use system::*;

const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

/// At the end of a connection: how long the client is given to read the
/// last frame (a reject, a bye) before the pipe closes
const END_FLUSH: Duration = Duration::from_secs(5);

/// Per-connection caps: requests in flight, and how long a connection may
/// sit mid-frame before it is dropped.
const MAX_IN_FLIGHT: usize = 32;
const FRAME_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// Service mode: reads who the client of a connection is, once its first
/// message arrived. The result takes the ticket from the client's hello and
/// gives the rules' view of the client, or why it may not connect.
pub(crate) type Identify<S> = fn(&S) -> Admission;
pub(crate) type Admission = Box<dyn FnOnce(Option<&str>) -> Result<crate::rules::Caller, &'static str> + Send>;

/// Whether what leaves here must hide the stored LM Studio API key:
/// service mode serves every interactive user, so only an elevated
/// (ticketed) client sees the real one; per-user mode is the owner's
/// own pipe and keeps it
fn masks_secrets(service: bool, caller: &Option<crate::rules::Caller>) -> bool {
    service && caller.as_ref().is_some_and(|c| !c.is_elevated())
}

fn mask_settings(settings: &mut ipc::Settings) {
    settings.lm_studio_api_key = ipc::MASKED_LM_STUDIO_KEY.into();
}

/// The same masking inside a response value, wherever the settings sit
fn mask_response(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(key) = map.get_mut("lm_studio_api_key") {
                *key = serde_json::Value::String(ipc::MASKED_LM_STUDIO_KEY.into());
            }
            for child in map.values_mut() {
                mask_response(child);
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                mask_response(child);
            }
        }
        _ => {}
    }
}

/// Service mode's version rule for a hello `name`: KikuLink's own UI
/// ("kikulink-ui/<version>") must be the service's `own` version. Other
/// clients (the elevated helper runs from the service folder itself, pipe
/// clients of other authors) are not asked.
fn ui_version_reject(name: &str, own: &str) -> Option<&'static str> {
    let version = name.strip_prefix("kikulink-ui/")?;
    ipc::service_state::version_reject(own, version)
}

/// Serves the client on `pipe` until it leaves; `identify` in service mode
/// only
async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    state: Starting,
    mut pipe: S,
    identify: Option<Identify<S>>,
) -> Result<(), ipc::FrameError> {
    let hello = tokio::time::timeout(HELLO_TIMEOUT, read_frame::<_, ClientMessage>(&mut pipe)).await;
    // After the first read: Windows lets the server read the client's token
    let service = identify.is_some();
    let identity = identify.map(|of| of(&pipe));
    let (rd, mut wr) = tokio::io::split(pipe);
    // Keeps a request that arrived in part when an event or answer goes out
    // first
    let mut frames = FrameReader::new(rd);
    let client = match hello {
        Ok(Ok(Some(ClientMessage::Hello { protocol, client }))) => {
            if protocol != PROTOCOL_VERSION {
                let reason = format!("protocol {protocol} not supported (core speaks {PROTOCOL_VERSION})");
                write_frame(&mut wr, &ServerMessage::Reject { reason }).await?;
                flush_end(&mut wr).await;
                return Ok(());
            }
            client
        }
        _ => {
            let reason = "expected hello".to_string();
            write_frame(&mut wr, &ServerMessage::Reject { reason }).await?;
            flush_end(&mut wr).await;
            return Ok(());
        }
    };
    // The elevated helper's ticket is not part of its name
    let (name, ticket) = ipc::access::split_client_name(&client);
    let caller = match identity.map(|admit| admit(ticket)) {
        Some(Err(why)) => {
            tracing::info!("IPC: a client was refused: {why}");
            write_frame(&mut wr, &ServerMessage::Reject { reason: why.to_string() }).await?;
            flush_end(&mut wr).await;
            return Ok(());
        }
        Some(Ok(c)) => Some(c),
        None => None,
    };
    // Service mode: the app and the service are one version; another
    // version is told which side needs the update (the UI reads it from the
    // reason, ipc::service_state::version_reject_code)
    if caller.is_some()
        && let Some(why) = ui_version_reject(name, env!("CARGO_PKG_VERSION"))
    {
        tracing::info!("IPC: a client was refused: {why}");
        write_frame(&mut wr, &ServerMessage::Reject { reason: why.to_string() }).await?;
        flush_end(&mut wr).await;
        return Ok(());
    }
    let client = name.to_string();
    match &caller {
        Some(c) => tracing::info!("IPC: {client} connected (elevated {})", c.is_elevated()),
        None => tracing::info!("IPC: {client} connected"),
    }
    let _listed = Listed::new(&client);
    // Service mode: KikuLink's window started again after an Exit brings
    // the tray icon back
    if caller.is_some() && client.starts_with("kikulink-ui/") {
        crate::headless::user_returned();
    }
    write_frame(
        &mut wr,
        &ServerMessage::Welcome {
            protocol: PROTOCOL_VERSION,
            server: format!("kikulink-core/{}", env!("CARGO_PKG_VERSION")),
            features: ipc::FEATURES.iter().map(|f| f.to_string()).collect(),
        },
    )
    .await?;
    // What this client may see of the stored secrets (service mode and
    // not an administrator: the API key rides masked, see mask_settings)
    let mask_secrets = masks_secrets(service, &caller);
    // Responses come from request tasks through this channel
    let (resp_tx, mut resp_rx) = mpsc::channel::<ServerMessage>(32);
    let mut early = Early::default();
    // Service mode: the rules refuse app.quit, as any other request
    let quit = caller.is_none().then_some(&resp_tx);
    let Some(state) = while_starting(&state, &mut frames, &mut wr, &mut early, quit).await else {
        tracing::info!("IPC: {client} disconnected while the core started");
        return Ok(());
    };
    // Subscribe before the snapshot so no change falls in between
    let mut events = state.subscribe();
    // An app.quit during the start may have been carried out first. Without
    // its Bye the window would start the core again.
    if state.said_bye() {
        tracing::info!("IPC: {client} came while the core ends");
        return write_frame(&mut wr, &EventMessage::new(state.rev(), &Event::Bye)).await;
    }
    let (rev, mut snap) = state.snapshot();
    if mask_secrets {
        mask_settings(&mut snap.settings);
    }
    write_frame(&mut wr, &ServerMessage::Snapshot { rev, state: Box::new(snap) }).await?;

    let mut link = false;
    let mut receiver = false;
    // Log lines while subscribed; the sender stays alive for the session so
    // recv never ends
    let (log_tx, mut log_rx) = mpsc::channel::<ipc::LogLine>(1024);
    let mut log_sub: Option<crate::logging::Subscription> = None;
    // RFCOMM channels this client opened: their events and the answers to
    // its rfcomm requests, in order
    let (rfcomm_tx, mut rfcomm_rx) = mpsc::unbounded_channel::<crate::rfcomm::Queued>();
    let rfcomm = crate::rfcomm::Channels::new(state.clone(), client.clone(), rfcomm_tx);
    // GATT sessions of this client: the same, for LE devices
    let (gatt_tx, mut gatt_rx) = mpsc::unbounded_channel::<crate::gatt::Queued>();
    let gatt = crate::gatt::Sessions::new(state.clone(), client.clone(), gatt_tx);
    let result = loop {
        tokio::select! {
            msg = tokio::time::timeout(FRAME_IDLE_TIMEOUT, next_message(&mut early, &mut frames)) => {
                // The request's method, for the log
                let mut method = String::new();
                let msg = match msg {
                    // No complete frame for a while: a stuck or hostile
                    // client holding a half-read frame; the UI reconnects
                    Err(_) => break Ok(()),
                    Ok(inner) => match inner.map(|m| m.map(|v| parse(&client, v))) {
                        Ok(Some(Ok(Frame::Message(m, name)))) => {
                            method = name;
                            Ok(Some(*m))
                        }
                        Ok(Some(Ok(Frame::Unreadable(answer)))) => {
                            if let Err(e) = write_frame(&mut wr, &answer).await { break Err(e); }
                            continue;
                        }
                        Ok(Some(Err(e))) => Err(e.into()),
                        Ok(None) => Ok(None),
                        Err(e) => Err(e),
                    },
                };
                // Service mode: the request rules first
                let msg = match (msg, &caller) {
                    (Ok(Some(ClientMessage::Request { id, call })), Some(c)) => {
                        match crate::rules::check(c, &call, &*state) {
                            Ok(()) => Ok(Some(ClientMessage::Request { id, call })),
                            Err(e) => {
                                tracing::info!("IPC: {client} #{id} {method} refused: {}", e.code);
                                let m = ServerMessage::Response { id, result: None, error: Some(e) };
                                if let Err(e) = write_frame(&mut wr, &m).await { break Err(e); }
                                continue;
                            }
                        }
                    }
                    (msg, _) => msg,
                };
                match msg {
                    Ok(Some(ClientMessage::Request { id, call })) if rfcomm.request(id, &call) => {}
                    Ok(Some(ClientMessage::Request { id, call })) if gatt.request(id, &call) => {}
                    Ok(Some(ClientMessage::Request { id, call })) => {
                        if let Method::DiagSubscribe { logs: l, link: k, receiver: r } = &call {
                            log_sub = l.map(|level| {
                                let tx = log_tx.clone();
                                crate::logging::hub().subscribe_with(level, move |line| {
                                    !matches!(tx.try_send(line.clone()), Err(mpsc::error::TrySendError::Closed(_)))
                                })
                            });
                            set_subscribed(&state.link_subscribers, &mut link, *k);
                            let r = r.unwrap_or(false);
                            if set_subscribed(&state.receiver_subscribers, &mut receiver, r) && r {
                                // The state now, not only at the next tick
                                state.publish_receiver();
                            }
                        }
                        let permit = match permits.clone().try_acquire_owned() {
                            Ok(p) => p,
                            Err(_) => {
                                let m = ServerMessage::Response {
                                    id,
                                    result: None,
                                    error: Some(ErrorInfo {
                                        code: "ipc.busy".into(),
                                        message: Msg { key: "error.busy".into(), args: Vec::new() },
                                    }),
                                };
                                if let Err(e) = write_frame(&mut wr, &m).await { break Err(e); }
                                continue;
                            }
                        };
                        let (state, tx) = (state.clone(), resp_tx.clone());
                        let client = client.clone();
                        let ticket = caller.as_ref().and_then(|c| c.ticket());
                        let service_elevated = caller.as_ref().map(|c| c.is_elevated());
                        tokio::spawn(async move {
                            let _permit = permit;
                            // The name only: the arguments hold codes, keys
                            // (including the LM Studio key) and addresses, and
                            // any client can read the log
                            tracing::trace!("IPC: {client} #{id} {method}");
                            let started = std::time::Instant::now();
                            let mut r = state.handle_with_caller(call, service_elevated).await;
                            if mask_secrets && let Ok(v) = &mut r {
                                mask_response(v);
                            }
                            // The elevated helper's call: its result goes to
                            // the client that asked (app.run_as_admin) too
                            if let Some(t) = &ticket {
                                crate::rules::finish(t, &r);
                            }
                            let ms = started.elapsed().as_millis();
                            let msg = match r {
                                Ok(v) => {
                                    tracing::debug!("IPC: {client} #{id} {method} ok in {ms} ms");
                                    ServerMessage::Response { id, result: Some(v), error: None }
                                }
                                Err(e) => {
                                    tracing::info!("IPC: {client} #{id} {method} failed in {ms} ms: {} ({})", e.code, e.message.key);
                                    ServerMessage::Response { id, result: None, error: Some(e) }
                                }
                            };
                            let _ = tx.send(msg).await;
                        });
                    }
                    Ok(Some(ClientMessage::Hello { .. })) => {}
                    Ok(None) => break Ok(()),
                    Err(e) => break Err(e),
                }
            }
            Some(resp) = resp_rx.recv() => {
                if let Err(e) = write_frame(&mut wr, &resp).await { break Err(e); }
            }
            ev = events.recv() => {
                match ev {
                    Ok((rev, event)) => {
                        let wanted = match &*event {
                            Event::Link(_) => link,
                            Event::Receiver(_) => receiver,
                            Event::Log(_) => false, // logs come from the log hub
                            _ => true,
                        };
                        if wanted {
                            // Serialized from the Arc the state published: the
                            // message would deep-clone the event for every client
                            // (except a settings event to a masked client,
                            // which is cloned to hide the API key)
                            let mut masked;
                            let shown = if mask_secrets {
                                match &*event {
                                    Event::Settings(_) => {
                                        masked = (*event).clone();
                                        if let Event::Settings(s) = &mut masked {
                                            mask_settings(s);
                                        }
                                        &masked
                                    }
                                    _ => &event,
                                }
                            } else {
                                &event
                            };
                            let m = EventMessage::new(rev, shown);
                            if let Err(e) = write_frame(&mut wr, &m).await { break Err(e); }
                        }
                        if matches!(&*event, Event::Bye) { break Ok(()); }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let (rev, mut snap) = state.snapshot();
                        if mask_secrets {
                            mask_settings(&mut snap.settings);
                        }
                        let m = ServerMessage::Snapshot { rev, state: Box::new(snap) };
                        if let Err(e) = write_frame(&mut wr, &m).await { break Err(e); }
                    }
                    Err(broadcast::error::RecvError::Closed) => break Ok(()),
                }
            }
            Some(q) = rfcomm_rx.recv() => {
                if let Err(e) = write_frame(&mut wr, &q.msg).await { break Err(e); }
                rfcomm.written(&q);
            }
            Some(q) = gatt_rx.recv() => {
                if let Err(e) = write_frame(&mut wr, &q.msg).await { break Err(e); }
                gatt.written(&q);
            }
            Some(line) = log_rx.recv() => {
                let event = Event::Log(line);
                let m = EventMessage::new(state.rev(), &event);
                if let Err(e) = write_frame(&mut wr, &m).await { break Err(e); }
            }
        }
    };
    // The client reads the last frame (a bye) before the pipe closes
    flush_end(&mut wr).await;
    drop(log_sub);
    drop(rfcomm);
    drop(gatt);
    set_subscribed(&state.link_subscribers, &mut link, false);
    set_subscribed(&state.receiver_subscribers, &mut receiver, false);
    tracing::info!("IPC: {client} disconnected");
    result
}

/// What one client may have waiting while the core starts: so many
/// requests, and so many bytes of them. More are answered with ipc.busy.
const EARLY_REQUESTS: usize = 16;
const EARLY_BYTES: usize = 256 << 10;

/// Bytes of requests that all clients together may have waiting
const EARLY_TOTAL: usize = 4 << 20;
static EARLY_ROOM: Semaphore = Semaphore::const_new(EARLY_TOTAL);

/// A frame up to this size is read while [`EARLY_ROOM`] is used up too:
/// app.quit gets through
const EARLY_SMALL: usize = 1 << 10;

/// How long app.quit waits for the client's requests before it to be taken
/// up: its client may not read what it is sent
const EARLY_QUIT_WAIT: Duration = Duration::from_secs(2);

/// What a client asked while the core starts
#[derive(Default)]
struct Early {
    /// Each request's JSON and its part of [`EARLY_ROOM`]
    requests: VecDeque<(Vec<u8>, SemaphorePermit<'static>)>,
    /// Bytes of them
    bytes: usize,
    /// app.quit came too: dropped once the requests are taken up, or with
    /// the session
    quit: Option<oneshot::Sender<()>>,
}

/// Waits for the core to start and keeps what the client asks meanwhile in
/// `early`, for as long as the client stays. None: the core ended, or the
/// client left.
///
/// Only app.quit outlives its client (`--quit` waits for seconds, not for
/// the start): it is carried out once the core has started, whatever else
/// the client sent. Its answer goes to `quit`; None: a request like others.
async fn while_starting<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    state: &Starting,
    frames: &mut FrameReader<R>,
    wr: &mut W,
    early: &mut Early,
    quit: Option<&mpsc::Sender<ServerMessage>>,
) -> Option<Arc<CoreState>> {
    /// What tells the requests apart, without the memory their parameters
    /// would take
    #[derive(Default, serde::Deserialize)]
    struct Head {
        id: Option<u64>,
        method: Option<String>,
    }
    let mut ready = std::pin::pin!(state.ready());
    let mut answers = true;
    loop {
        let (json, room) = tokio::select! {
            biased;
            state = &mut ready => return state,
            frame = early_frame(frames) => frame.ok()??,
        };
        // One that does not read is kept too: [`parse`] decides about it
        let head: Head = serde_json::from_slice(&json).unwrap_or_default();
        if let Some(quit) = quit
            && let (Some(id), Some("app.quit"), false) = (head.id, head.method.as_deref(), early.quit.is_some())
        {
            let (hold, taken) = oneshot::channel::<()>();
            early.quit = Some(hold);
            let (state, quit) = (state.clone(), quit.clone());
            tokio::spawn(async move {
                let Some(state) = state.ready().await else { return };
                let _ = tokio::time::timeout(EARLY_QUIT_WAIT, taken).await;
                let (result, error) = match state.handle(Method::AppQuit).await {
                    Ok(v) => (Some(v), None),
                    Err(e) => (None, Some(e)),
                };
                let _ = quit.send(ServerMessage::Response { id, result, error }).await;
            });
            continue;
        }
        if early.requests.len() < EARLY_REQUESTS
            && early.bytes + json.len() <= EARLY_BYTES
            && let Some(room) = room.or_else(|| EARLY_ROOM.try_acquire_many(json.len() as u32).ok())
        {
            early.bytes += json.len();
            early.requests.push_back((json, room));
            continue;
        }
        if let (Some(id), true) = (head.id, answers) {
            let error = ErrorInfo {
                code: "ipc.busy".into(),
                message: Msg { key: "ipc.error.services_busy".into(), args: Vec::new() },
            };
            let busy = ServerMessage::Response { id, result: None, error: Some(error) };
            // A client that left: its app.quit may still be in the pipe
            answers = write_frame(wr, &busy).await.is_ok();
        }
    }
}

/// The client's next frame while the core starts; with its part of
/// [`EARLY_ROOM`] unless it is small. One that is too large to be kept stays
/// in the pipe: the returned future then never ends.
async fn early_frame<R: AsyncRead + Unpin>(
    frames: &mut FrameReader<R>,
) -> Result<Option<(Vec<u8>, Option<SemaphorePermit<'static>>)>, ipc::FrameError> {
    let room = match frames.next_len().await? {
        None => return Ok(None),
        Some(len) if len <= EARLY_SMALL => None,
        Some(len) if len > EARLY_BYTES => return std::future::pending().await,
        // Fails only if closed, which nothing does
        Some(len) => EARLY_ROOM.acquire_many(len as u32).await.ok(),
    };
    Ok(frames.read_raw().await?.map(|json| (json, room)))
}

/// The client's next message, those kept in `early` first
async fn next_message<R: AsyncRead + Unpin>(
    early: &mut Early,
    frames: &mut FrameReader<R>,
) -> Result<Option<serde_json::Value>, ipc::FrameError> {
    if let Some((json, _room)) = early.requests.pop_front() {
        return Ok(Some(serde_json::from_slice(&json)?));
    }
    early.quit = None;
    frames.read().await
}

/// The clients connected now, by their hello's name ("kikulink-ui/2.0.2",
/// "encodeck/1.14.0"), for the diagnostics
static CLIENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn lock_clients() -> std::sync::MutexGuard<'static, Vec<String>> {
    CLIENTS.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn clients() -> Vec<String> {
    lock_clients().clone()
}

/// Waits (bounded) for the client to read what was written before the pipe
/// closes: a reject or a bye is the client's only sign of why the
/// connection ended
async fn flush_end<W: AsyncWrite + Unpin>(wr: &mut W) {
    let _ = tokio::time::timeout(END_FLUSH, wr.flush()).await;
}

/// A client's place in [`CLIENTS`], until its session ends in any way
struct Listed(String);

impl Listed {
    fn new(client: &str) -> Listed {
        lock_clients().push(client.to_owned());
        Listed(client.to_owned())
    }
}

impl Drop for Listed {
    fn drop(&mut self) {
        let mut clients = lock_clients();
        if let Some(i) = clients.iter().position(|c| *c == self.0) {
            clients.remove(i);
        }
    }
}

/// A client's frame after the hello
enum Frame {
    /// And its method as the client named it ("stream.start"). Boxed: a
    /// request is far larger than an answer
    Message(Box<ClientMessage>, String),
    /// A request this core cannot read: the answer to it
    Unreadable(ServerMessage),
}

/// A frame's bytes as a client's message: one traversal for one this core
/// knows, and the Value only for one it cannot read (to answer it)
#[allow(dead_code)]
fn parse_frame(client: &str, buf: &[u8]) -> Result<Frame, serde_json::Error> {
    match serde_json::from_slice::<serde_json::Value>(buf) {
        Ok(v) => parse(client, v),
        Err(e) => Err(e),
    }
}

/// A request that does not parse (a method this core does not know, from a
/// newer client, or bad parameters) is answered with ipc.bad_request rather
/// than ending the connection. Anything else unreadable ends it.
fn parse(client: &str, v: serde_json::Value) -> Result<Frame, serde_json::Error> {
    let id = (v.get("type").and_then(|t| t.as_str()) == Some("request"))
        .then(|| v.get("id").and_then(|i| i.as_u64()))
        .flatten();
    let method = v.get("method").and_then(|m| m.as_str()).unwrap_or("?").to_owned();
    match serde_json::from_value::<ClientMessage>(v) {
        Ok(m) => Ok(Frame::Message(Box::new(m), method)),
        Err(e) => {
            let Some(id) = id else { return Err(e) };
            // serde lists every method it knows: not for the client
            let why =
                if e.to_string().starts_with("unknown variant") { "unknown method".into() } else { e.to_string() };
            tracing::info!("IPC: {client} #{id} {method} not understood: {why}");
            let error = ErrorInfo {
                code: "ipc.bad_request".into(),
                message: Msg { key: "ipc.error.bad_request".into(), args: vec![method, why] },
            };
            Ok(Frame::Unreadable(ServerMessage::Response { id, result: None, error: Some(error) }))
        }
    }
}

/// Counts this connection in or out of a subscription; true if it changed
fn set_subscribed(count: &AtomicUsize, current: &mut bool, wanted: bool) -> bool {
    if *current == wanted {
        return false;
    }
    *current = wanted;
    if wanted {
        count.fetch_add(1, Ordering::AcqRel);
    } else {
        count.fetch_sub(1, Ordering::AcqRel);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ui_of_another_version_is_told_which_side_is_older() {
        use ipc::service_state::{APP_OLDER_THAN_SERVICE, SERVICE_NEEDS_UPDATE};
        assert_eq!(ui_version_reject("kikulink-ui/3.0.3", "3.0.3"), None);
        assert_eq!(ui_version_reject("kikulink-ui/3.0.4", "3.0.3"), Some(SERVICE_NEEDS_UPDATE));
        assert_eq!(ui_version_reject("kikulink-ui/3.0.2", "3.0.3"), Some(APP_OLDER_THAN_SERVICE));
        assert_eq!(ui_version_reject("kikulink-ui/x", "3.0.3"), Some(APP_OLDER_THAN_SERVICE));
        // Not the UI: not asked
        assert_eq!(ui_version_reject("kikulink-request/3.0.2", "3.0.3"), None);
        assert_eq!(ui_version_reject("encodeck/1.14.0", "3.0.3"), None);
    }

    #[test]
    fn subscriptions_count_once_per_connection() {
        let count = AtomicUsize::new(0);
        let (mut a, mut b) = (false, false);
        assert!(set_subscribed(&count, &mut a, true));
        assert!(!set_subscribed(&count, &mut a, true));
        assert!(set_subscribed(&count, &mut b, true));
        assert_eq!(count.load(Ordering::Acquire), 2);
        assert!(set_subscribed(&count, &mut a, false));
        assert!(!set_subscribed(&count, &mut a, false));
        assert_eq!(count.load(Ordering::Acquire), 1);
    }

    /// A request of a method this core does not know is answered, not the
    /// end of the connection; other unreadable frames still end it
    #[test]
    fn unknown_requests_are_answered() {
        let v = serde_json::json!({"type": "request", "id": 7, "method": "future.thing", "params": {}});
        let Ok(Frame::Unreadable(ServerMessage::Response { id, result: None, error: Some(e) })) = parse("t", v) else {
            panic!("not answered");
        };
        assert_eq!(
            (id, e.code.as_str(), e.message.args.as_slice()),
            (7, "ipc.bad_request", ["future.thing".to_string(), "unknown method".to_string()].as_slice())
        );
        let v = serde_json::json!({"type": "request", "id": 8, "method": "rfcomm.close", "params": {}});
        assert!(matches!(parse("t", v), Ok(Frame::Unreadable(ServerMessage::Response { id: 8, .. }))));
        let v = serde_json::json!({"type": "request", "id": 9, "method": "state.snapshot"});
        let Ok(Frame::Message(m, method)) = parse("t", v) else { panic!("not read") };
        assert!(matches!(*m, ClientMessage::Request { id: 9, .. }));
        assert_eq!(method, "state.snapshot");
        assert!(parse("t", serde_json::json!({"type": "goodbye"})).is_err());
        assert!(parse("t", serde_json::json!({"type": "request", "method": "x"})).is_err());
    }

    fn state(name: &str) -> (Arc<CoreState>, std::path::PathBuf) {
        state_with(name, Box::new(|| {}))
    }

    fn state_with(name: &str, quit: Box<dyn Fn() + Send + Sync>) -> (Arc<CoreState>, std::path::PathBuf) {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-server-{name}-{}", std::process::id()));
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let service = Arc::new(kikulink_core::Service::new(options, tx));
        (CoreState::new(service, Box::new(|_| {}), quit, Box::new(|_| {})), dir)
    }

    /// An event that goes out while a request is still arriving (a large one
    /// comes in several reads) does not cost the client its request, nor the
    /// connection
    #[test]
    fn an_event_between_two_parts_of_a_request() {
        use tokio::io::AsyncWriteExt;
        let (state, dir) = state("partial");
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let talk = async {
            let (client, server) = tokio::io::duplex(1 << 20);
            tokio::spawn(session(state.clone().into(), server, None));
            let (mut rd, mut wr) = tokio::io::split(client);
            let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "test".into() };
            write_frame(&mut wr, &hello).await.unwrap();
            for kind in ["welcome", "snapshot"] {
                let m: serde_json::Value = read_frame(&mut rd).await.unwrap().unwrap();
                assert_eq!(m["type"], kind);
            }
            let mut request = Vec::new();
            write_frame(&mut request, &ClientMessage::Request { id: 5, call: Method::HidStatus }).await.unwrap();
            // Cut in the length, then in the JSON
            for (from, to) in [(0, 2), (2, 20)] {
                wr.write_all(&request[from..to]).await.unwrap();
                // Read by the session before the event
                tokio::time::sleep(Duration::from_millis(50)).await;
                state.publish(Event::Scanning(true));
                let m: serde_json::Value = read_frame(&mut rd).await.unwrap().unwrap();
                assert_eq!((&m["type"], &m["event"]["kind"]), (&"event".into(), &"scanning".into()));
            }
            wr.write_all(&request[20..]).await.unwrap();
            let m: serde_json::Value = read_frame(&mut rd).await.unwrap().expect("the connection stays");
            assert_eq!((&m["type"], &m["id"], &m["error"]), (&"response".into(), &5.into(), &serde_json::Value::Null));
        };
        rt.block_on(async { tokio::time::timeout(Duration::from_secs(20), talk).await.expect("an answer") });
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A client that connects while the core is still starting (it reads the
    /// adapters) is welcomed at once; its snapshot and the answer to its
    /// request come when the core is ready, and nothing before
    #[test]
    fn a_client_is_welcomed_before_the_core_is_ready() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let talk = async {
            let (start, starting) = Starting::new();
            let (client, server) = tokio::io::duplex(1 << 20);
            tokio::spawn(session(starting, server, None));
            let (rd, mut wr) = tokio::io::split(client);
            let mut frames = FrameReader::new(rd);
            let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "test".into() };
            write_frame(&mut wr, &hello).await.unwrap();
            write_frame(&mut wr, &ClientMessage::Request { id: 1, call: Method::StateSnapshot }).await.unwrap();
            let m: serde_json::Value = frames.read().await.unwrap().unwrap();
            assert_eq!(m["type"], "welcome");
            let early = tokio::time::timeout(Duration::from_millis(300), frames.read::<serde_json::Value>()).await;
            assert!(early.is_err(), "{early:?}");
            let (state, dir) = tokio::task::spawn_blocking(|| state("starting")).await.unwrap();
            start.done(&state);
            let m: serde_json::Value = frames.read().await.unwrap().unwrap();
            assert_eq!(m["type"], "snapshot");
            let answer = loop {
                let m: serde_json::Value = frames.read().await.unwrap().unwrap();
                if m["type"] == "response" {
                    break m;
                }
            };
            assert_eq!((&answer["id"], &answer["error"]), (&1.into(), &serde_json::Value::Null));
            dir
        };
        let dir = rt.block_on(async { tokio::time::timeout(Duration::from_secs(60), talk).await.expect("an answer") });
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Connects to a core that starts, says hello and takes the welcome
    async fn welcomed(starting: &Starting, buffer: usize) -> (tokio::io::DuplexStream, Served) {
        let (mut client, server) = tokio::io::duplex(buffer);
        let served = tokio::spawn(session(starting.clone(), server, None));
        let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "test".into() };
        write_frame(&mut client, &hello).await.unwrap();
        let m: serde_json::Value = read_frame(&mut client).await.unwrap().unwrap();
        assert_eq!(m["type"], "welcome");
        (client, served)
    }

    type Served = tokio::task::JoinHandle<Result<(), ipc::FrameError>>;

    /// A request of `size` bytes or a little more that changes nothing
    fn request_of(id: u64, size: usize) -> serde_json::Value {
        serde_json::json!({"type": "request", "id": id, "method": "hid.status", "more": "x".repeat(size)})
    }

    /// Runs `clients` against a core that is still starting. They leave,
    /// the core gets ready -> whether it quits then
    fn quits_after<F: Future<Output = ()>>(name: &'static str, clients: impl FnOnce(Starting) -> F) -> bool {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (start, starting) = Starting::new();
        let limit = Duration::from_secs(20);
        rt.block_on(async { tokio::time::timeout(limit, clients(starting)).await.expect("the sessions end") });
        let (quit_tx, quit) = std::sync::mpsc::channel();
        let (state, dir) = state_with(name, Box::new(move || quit_tx.send(()).unwrap()));
        assert!(quit.try_recv().is_err());
        start.done(&state);
        let quits = quit.recv_timeout(Duration::from_secs(3)).is_ok();
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
        quits
    }

    /// `--quit` gives up after seconds: the core that starts quits all the
    /// same, whatever the client sent before, once it has started
    #[test]
    fn a_quit_during_the_start_outlives_its_client() {
        // Below, at and above what is kept
        for before in [0, 15, 16, 40] {
            let quits = quits_after("quit", async |starting| {
                let (mut client, _served) = welcomed(&starting, 1 << 20).await;
                for id in 0..before {
                    write_frame(&mut client, &ClientMessage::Request { id, call: Method::HidStatus }).await.unwrap();
                }
                let unknown = serde_json::json!({"type": "request", "id": 98, "method": "future.thing"});
                write_frame(&mut client, &unknown).await.unwrap();
                write_frame(&mut client, &ClientMessage::Request { id: 99, call: Method::AppQuit }).await.unwrap();
                drop(client);
                tokio::time::sleep(Duration::from_millis(100)).await;
            });
            assert!(quits, "after {before} requests");
        }
    }

    /// Reads until the core closes the connection -> whether it said goodbye
    async fn hears_bye(mut client: tokio::io::DuplexStream) -> bool {
        let mut bye = false;
        while let Ok(Some(m)) = read_frame::<_, serde_json::Value>(&mut client).await {
            bye = m["event"]["kind"] == "bye";
        }
        bye
    }

    /// The clients that stay hear of a quit during the start, whichever of
    /// them and the quit is first once the core has started
    #[test]
    fn a_quit_during_the_start_says_goodbye_to_every_client() {
        for round in 0..10 {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            let (start, starting) = Starting::new();
            let (state, dir) = state("goodbye");
            let talk = async {
                let mut stay = Vec::new();
                for n in 0..8 {
                    // Before and after the one that quits
                    if n == 4 {
                        let (mut client, _served) = welcomed(&starting, 1 << 20).await;
                        let quit = ClientMessage::Request { id: 1, call: Method::AppQuit };
                        write_frame(&mut client, &quit).await.unwrap();
                    }
                    stay.push(tokio::spawn(hears_bye(welcomed(&starting, 1 << 20).await.0)));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                start.done(&state);
                let mut heard = 0;
                for client in stay {
                    heard += usize::from(client.await.unwrap());
                }
                assert_eq!(heard, 8, "round {round}");
            };
            rt.block_on(async { tokio::time::timeout(Duration::from_secs(20), talk).await.expect("they end") });
            rt.shutdown_background();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// The same without the race: the goodbye went out before the session
    /// could listen
    #[test]
    fn a_client_of_a_core_that_ends_is_told_so() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (state, dir) = state("late");
        state.quit();
        rt.block_on(async {
            let (client, _served) = welcomed(&state.clone().into(), 1 << 20).await;
            let heard = tokio::time::timeout(Duration::from_secs(10), hears_bye(client)).await;
            assert!(heard.expect("the connection ends"));
        });
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Everything else goes with the client that asked for it
    #[test]
    fn other_requests_during_the_start_go_with_their_client() {
        let quits = quits_after("dropped", async |starting| {
            let (mut client, _served) = welcomed(&starting, 1 << 20).await;
            write_frame(&mut client, &ClientMessage::Request { id: 1, call: Method::AppQuitForUpdate }).await.unwrap();
            drop(client);
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        assert!(!quits);
    }

    /// A client that stays: what it asked before app.quit is done first
    #[test]
    fn a_quit_during_the_start_comes_after_the_requests_before_it() {
        let quits = quits_after("order", async |starting| {
            let (mut client, served) = welcomed(&starting, 1 << 20).await;
            write_frame(&mut client, &ClientMessage::Request { id: 1, call: Method::HidStatus }).await.unwrap();
            write_frame(&mut client, &ClientMessage::Request { id: 2, call: Method::AppQuit }).await.unwrap();
            tokio::spawn(async move {
                let mut kinds = Vec::new();
                while let Ok(Some(m)) = read_frame::<_, serde_json::Value>(&mut client).await {
                    kinds.push(m["type"].as_str().unwrap().to_owned());
                }
                // The goodbye ends the session
                assert_eq!(kinds.first().map(String::as_str), Some("snapshot"));
                served.await.unwrap().unwrap();
            });
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        assert!(quits);
    }

    /// What one client may have waiting is limited in number and in bytes;
    /// the rest is answered at once
    #[test]
    fn requests_beyond_the_limit_are_answered_during_the_start() {
        for (size, sent, kept) in [(10, 20, EARLY_REQUESTS as u64), (100 << 10, 5, 2)] {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            let (start, starting) = Starting::new();
            let (state, dir) = state("limit");
            let talk = async {
                let (client, _served) = welcomed(&starting, 1 << 20).await;
                let (rd, mut wr) = tokio::io::split(client);
                let mut frames = FrameReader::new(rd);
                for id in 0..sent {
                    write_frame(&mut wr, &request_of(id, size)).await.unwrap();
                }
                for id in kept..sent {
                    let m: serde_json::Value = frames.read().await.unwrap().unwrap();
                    assert_eq!((&m["id"], &m["error"]["code"]), (&id.into(), &"ipc.busy".into()), "{m}");
                }
                start.done(&state);
                let mut answered = std::collections::BTreeSet::new();
                while answered.len() < kept as usize {
                    let m: serde_json::Value = frames.read().await.unwrap().unwrap();
                    if m["type"] == "response" {
                        assert_eq!(m["error"], serde_json::Value::Null, "{m}");
                        answered.insert(m["id"].as_u64().unwrap());
                    }
                }
                assert!(answered.into_iter().eq(0..kept));
            };
            rt.block_on(async { tokio::time::timeout(Duration::from_secs(20), talk).await.expect("the answers") });
            rt.shutdown_background();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Many clients with large requests: together they take no more than
    /// [`EARLY_TOTAL`], and the rest stays in their pipes. A small request
    /// of another client is still read, and in the end all are answered.
    #[test]
    fn all_clients_together_have_a_limit_during_the_start() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (start, starting) = Starting::new();
        let (state, dir) = state("total");
        let size = 200 << 10;
        let clients = 2 * EARLY_TOTAL / size;
        let taken = Arc::new(AtomicUsize::new(0));
        let talk = async {
            let mut asked = Vec::new();
            for id in 0..clients as u64 {
                // The pipe holds next to nothing: written means read
                let (client, _served) = welcomed(&starting, 1 << 10).await;
                let (mut rd, mut wr) = tokio::io::split(client);
                let taken = taken.clone();
                asked.push(tokio::spawn(async move {
                    // Written while the snapshot is read
                    let write = tokio::spawn(async move {
                        write_frame(&mut wr, &request_of(id, size)).await.unwrap();
                        taken.fetch_add(1, Ordering::AcqRel);
                        wr
                    });
                    loop {
                        let m: serde_json::Value = read_frame(&mut rd).await.unwrap().unwrap();
                        if m["type"] == "response" {
                            assert_eq!((&m["id"], &m["error"]), (&id.into(), &serde_json::Value::Null));
                            break;
                        }
                    }
                    write.await.unwrap();
                }));
            }
            while EARLY_ROOM.available_permits() > size {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let (mut small, served) = welcomed(&starting, 1 << 10).await;
            write_frame(&mut small, &ClientMessage::Request { id: 1, call: Method::HidStatus }).await.unwrap();
            drop(small);
            served.await.unwrap().unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(taken.load(Ordering::Acquire) <= EARLY_TOTAL / size);
            start.done(&state);
            for a in asked {
                a.await.unwrap();
            }
            assert_eq!(EARLY_ROOM.available_permits(), EARLY_TOTAL);
        };
        rt.block_on(async { tokio::time::timeout(Duration::from_secs(60), talk).await.expect("the answers") });
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A request too large to be kept waits in the pipe, and is answered
    /// once the core has started
    #[test]
    fn a_large_request_during_the_start_waits_in_the_pipe() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (start, starting) = Starting::new();
        let (state, dir) = state("large");
        let talk = async {
            let (mut client, _served) = welcomed(&starting, 2 << 20).await;
            write_frame(&mut client, &request_of(1, EARLY_BYTES)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(EARLY_ROOM.available_permits(), EARLY_TOTAL);
            start.done(&state);
            loop {
                let m: serde_json::Value = read_frame(&mut client).await.unwrap().unwrap();
                if m["type"] == "response" {
                    assert_eq!((&m["id"], &m["error"]), (&1.into(), &serde_json::Value::Null));
                    break;
                }
            }
        };
        rt.block_on(async { tokio::time::timeout(Duration::from_secs(20), talk).await.expect("an answer") });
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A request that does not read is answered after the start as at any
    /// other time, and the connection stays
    #[test]
    fn a_malformed_request_during_the_start_is_answered() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (start, starting) = Starting::new();
        let (state, dir) = state("malformed");
        let talk = async {
            let (mut client, _served) = welcomed(&starting, 1 << 20).await;
            let malformed = serde_json::json!({"type": "request", "id": 1, "method": 5});
            write_frame(&mut client, &malformed).await.unwrap();
            write_frame(&mut client, &ClientMessage::Request { id: 2, call: Method::HidStatus }).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            start.done(&state);
            let mut codes = std::collections::BTreeMap::new();
            while codes.len() < 2 {
                let m: serde_json::Value = read_frame(&mut client).await.unwrap().unwrap();
                if m["type"] == "response" {
                    codes.insert(m["id"].as_u64(), m["error"]["code"].as_str().map(str::to_owned));
                }
            }
            assert_eq!(codes.into_values().collect::<Vec<_>>(), [Some("ipc.bad_request".to_owned()), None]);
        };
        rt.block_on(async { tokio::time::timeout(Duration::from_secs(20), talk).await.expect("the answers") });
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Service mode: what a client asks during the start meets the rules
    /// like any other request, and app.quit is refused there
    #[cfg(windows)]
    #[test]
    fn requests_during_the_start_meet_the_service_rules() {
        use ipc::access::{NEEDS_ADMIN, NOT_IN_SERVICE};
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (start, starting) = Starting::new();
        let (quit_tx, quit) = std::sync::mpsc::channel();
        let (state, dir) = state_with("rules", Box::new(move || quit_tx.send(()).unwrap()));
        let talk = async {
            let (mut client, server) = tokio::io::duplex(1 << 20);
            let user: Identify<tokio::io::DuplexStream> =
                |_| Box::new(|_| Ok(crate::rules::Caller { elevated: false, ticket: None }));
            tokio::spawn(session(starting, server, Some(user)));
            let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "test".into() };
            write_frame(&mut client, &hello).await.unwrap();
            let calls = [
                (Method::AppQuit, NOT_IN_SERVICE),
                (Method::AppQuitForUpdate, NOT_IN_SERVICE),
                (Method::DiagCaptureStart, NEEDS_ADMIN),
                (Method::HidStatus, "ok"),
            ];
            for (id, (call, _)) in (0..).zip(&calls) {
                write_frame(&mut client, &ClientMessage::Request { id, call: call.clone() }).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            start.done(&state);
            let mut codes = calls.each_ref().map(|_| String::new());
            while codes.iter().any(String::is_empty) {
                let m: serde_json::Value = read_frame(&mut client).await.unwrap().unwrap();
                if m["type"] == "response" {
                    codes[m["id"].as_u64().unwrap() as usize] = m["error"]["code"].as_str().unwrap_or("ok").into();
                }
            }
            assert_eq!(codes, calls.map(|(_, code)| code.to_owned()));
        };
        rt.block_on(async { tokio::time::timeout(Duration::from_secs(20), talk).await.expect("the answers") });
        assert!(quit.try_recv().is_err());
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A client that leaves while the core starts is not listed any more
    /// (Linux: the window would never open when the desktop has no tray)
    #[test]
    fn a_client_that_leaves_during_the_start_is_not_listed() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let (_start, starting) = Starting::new();
            let (mut client, server) = tokio::io::duplex(1 << 16);
            let served = tokio::spawn(session(starting, server, None));
            let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "leaves/1".into() };
            write_frame(&mut client, &hello).await.unwrap();
            let m: serde_json::Value = read_frame(&mut client).await.unwrap().unwrap();
            assert_eq!(m["type"], "welcome");
            let listed = || clients().iter().any(|c| c == "leaves/1");
            assert!(listed());
            drop(client);
            let ended = tokio::time::timeout(Duration::from_secs(20), served).await;
            ended.expect("the session ends").unwrap().unwrap();
            assert!(!listed());
        });
    }

    /// A core that ends while it starts closes the connection of its clients
    #[test]
    fn a_core_that_never_gets_ready_closes_its_connections() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let (start, starting) = Starting::new();
            let (mut client, server) = tokio::io::duplex(1 << 16);
            let served = tokio::spawn(session(starting, server, None));
            let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "test".into() };
            write_frame(&mut client, &hello).await.unwrap();
            let m: serde_json::Value = read_frame(&mut client).await.unwrap().unwrap();
            assert_eq!(m["type"], "welcome");
            drop(start);
            assert!(read_frame::<_, serde_json::Value>(&mut client).await.unwrap().is_none());
            served.await.unwrap().unwrap();
        });
    }
}
