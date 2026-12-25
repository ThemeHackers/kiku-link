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

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ipc::{
    ClientMessage, ErrorInfo, Event, EventMessage, FrameReader, Method, Msg, PROTOCOL_VERSION, ServerMessage,
    read_frame, write_frame,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{broadcast, mpsc};

use crate::state::CoreState;

/// The pipes or the socket
#[cfg_attr(windows, path = "windows/server.rs")]
#[cfg_attr(not(windows), path = "portable/server.rs")]
mod system;
pub(crate) use system::*;

const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

/// Service mode: reads who the client of a connection is, once its first
/// message arrived. The result takes the ticket from the client's hello and
/// gives the rules' view of the client, or why it may not connect.
pub(crate) type Identify<S> = fn(&S) -> Admission;
pub(crate) type Admission = Box<dyn FnOnce(Option<&str>) -> Result<crate::rules::Caller, &'static str> + Send>;

/// Service mode's version rule for a hello `name`: BlueCaster's own UI
/// ("bluecaster-ui/<version>") must be the service's `own` version. Other
/// clients (the elevated helper runs from the service folder itself, pipe
/// clients of other authors) are not asked.
fn ui_version_reject(name: &str, own: &str) -> Option<&'static str> {
    let version = name.strip_prefix("bluecaster-ui/")?;
    ipc::service_state::version_reject(own, version)
}

/// Serves the client on `pipe` until it leaves; `identify` in service mode
/// only
async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    state: Arc<CoreState>,
    mut pipe: S,
    identify: Option<Identify<S>>,
) -> Result<(), ipc::FrameError> {
    let hello = tokio::time::timeout(HELLO_TIMEOUT, read_frame::<_, ClientMessage>(&mut pipe)).await;
    // After the first read: Windows lets the server read the client's token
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
                return Ok(());
            }
            client
        }
        _ => {
            let reason = "expected hello".to_string();
            write_frame(&mut wr, &ServerMessage::Reject { reason }).await?;
            return Ok(());
        }
    };
    // The elevated helper's ticket is not part of its name
    let (name, ticket) = ipc::access::split_client_name(&client);
    let caller = match identity.map(|admit| admit(ticket)) {
        Some(Err(why)) => {
            tracing::info!("IPC: a client was refused: {why}");
            write_frame(&mut wr, &ServerMessage::Reject { reason: why.to_string() }).await?;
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
        return Ok(());
    }
    let client = name.to_string();
    match &caller {
        Some(c) => tracing::info!("IPC: {client} connected (elevated {})", c.is_elevated()),
        None => tracing::info!("IPC: {client} connected"),
    }
    lock_clients().push(client.clone());
    // Service mode: BlueCaster's window started again after an Exit brings
    // the tray icon back
    if caller.is_some() && client.starts_with("bluecaster-ui/") {
        crate::headless::user_returned();
    }
    write_frame(
        &mut wr,
        &ServerMessage::Welcome {
            protocol: PROTOCOL_VERSION,
            server: format!("bluecaster-core/{}", env!("CARGO_PKG_VERSION")),
            features: ipc::FEATURES.iter().map(|f| f.to_string()).collect(),
        },
    )
    .await?;
    // Subscribe before the snapshot so no change falls in between
    let mut events = state.subscribe();
    let (rev, snap) = state.snapshot();
    write_frame(&mut wr, &ServerMessage::Snapshot { rev, state: Box::new(snap) }).await?;

    // Responses come from request tasks through this channel
    let (resp_tx, mut resp_rx) = mpsc::channel::<ServerMessage>(32);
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
            msg = frames.read::<serde_json::Value>() => {
                // The request's method, for the log
                let mut method = String::new();
                let msg = match msg.map(|m| m.map(|v| parse(&client, v))) {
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
                        let (state, tx) = (state.clone(), resp_tx.clone());
                        let client = client.clone();
                        let ticket = caller.as_ref().and_then(|c| c.ticket());
                        tokio::spawn(async move {
                            tracing::trace!("IPC: {client} #{id} {call:?}");
                            let started = std::time::Instant::now();
                            let r = state.handle(call).await;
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
                            let m = EventMessage::new(rev, &event);
                            if let Err(e) = write_frame(&mut wr, &m).await { break Err(e); }
                        }
                        if matches!(&*event, Event::Bye) { break Ok(()); }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let (rev, snap) = state.snapshot();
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
    drop(log_sub);
    drop(rfcomm);
    drop(gatt);
    set_subscribed(&state.link_subscribers, &mut link, false);
    set_subscribed(&state.receiver_subscribers, &mut receiver, false);
    tracing::info!("IPC: {client} disconnected");
    {
        let mut clients = lock_clients();
        if let Some(i) = clients.iter().position(|c| *c == client) {
            clients.remove(i);
        }
    }
    result
}

/// The clients connected now, by their hello's name ("bluecaster-ui/2.0.2",
/// "encodeck/1.14.0"), for the diagnostics
static CLIENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn lock_clients() -> std::sync::MutexGuard<'static, Vec<String>> {
    CLIENTS.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn clients() -> Vec<String> {
    lock_clients().clone()
}

/// A client's frame after the hello
enum Frame {
    /// And its method as the client named it ("stream.start"). Boxed: a
    /// request is far larger than an answer
    Message(Box<ClientMessage>, String),
    /// A request this core cannot read: the answer to it
    Unreadable(ServerMessage),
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
        assert_eq!(ui_version_reject("bluecaster-ui/3.0.3", "3.0.3"), None);
        assert_eq!(ui_version_reject("bluecaster-ui/3.0.4", "3.0.3"), Some(SERVICE_NEEDS_UPDATE));
        assert_eq!(ui_version_reject("bluecaster-ui/3.0.2", "3.0.3"), Some(APP_OLDER_THAN_SERVICE));
        assert_eq!(ui_version_reject("bluecaster-ui/x", "3.0.3"), Some(APP_OLDER_THAN_SERVICE));
        // Not the UI: not asked
        assert_eq!(ui_version_reject("bluecaster-request/3.0.2", "3.0.3"), None);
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
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("bluecaster-server-{name}-{}", std::process::id()));
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = bluecaster_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let service = Arc::new(bluecaster_core::Service::new(options, tx));
        (CoreState::new(service, Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {})), dir)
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
            tokio::spawn(session(state.clone(), server, None));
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
}
