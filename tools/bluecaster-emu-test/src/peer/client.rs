//! A client of a command channel: one JSON object per line over TCP, as
//! `tools/emu/peer/control.py` and `bluecaster-emu` serve it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

/// How long connecting and the first commands may take
const START_LIMIT: Duration = Duration::from_secs(10);
pub const COMMAND_LIMIT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct State {
    next_id: u64,
    replies: HashMap<u64, Value>,
    /// Events nobody waited for yet, by their number
    events: BTreeMap<u64, Value>,
    seen: BTreeSet<u64>,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn event(&self, message: Value) {
        let mut state = self.state();
        let number = message["seq"].as_u64().unwrap_or_default();
        if state.seen.insert(number) {
            state.events.insert(number, message);
            self.changed.notify_all();
        }
    }

    fn read(&self, stream: TcpStream) {
        for line in BufReader::new(stream).lines() {
            let Some(message) = line.ok().and_then(|l| serde_json::from_str::<Value>(&l).ok()) else { break };
            if message.get("event").is_some() {
                self.event(message);
            } else if let Some(id) = message["id"].as_u64() {
                self.state().replies.insert(id, message);
                self.changed.notify_all();
            }
        }
        self.state().closed = true;
        self.changed.notify_all();
    }
}

/// A connection to a command channel. Dropping it closes the connection
pub struct Client {
    stream: TcpStream,
    shared: Arc<Shared>,
}

impl Client {
    /// Connects, and takes over the events from before
    pub fn connect(address: &str) -> Result<Client, String> {
        Client::connect_with(address, "")
    }

    /// The same for a server that wants a token
    pub fn connect_with(address: &str, token: &str) -> Result<Client, String> {
        let failed = |e: std::io::Error| format!("no connection to {address}: {e}");
        let target = address.to_socket_addrs().map_err(failed)?.next().ok_or(format!("no address {address}"))?;
        let stream = TcpStream::connect_timeout(&target, START_LIMIT).map_err(failed)?;
        let shared = Arc::new(Shared::default());
        let (reader, copy) = (stream.try_clone().map_err(failed)?, shared.clone());
        std::thread::spawn(move || copy.read(reader));
        let client = Client { stream, shared };
        client.command("auth", object(json!({"token": token})), START_LIMIT)?;
        let log = client.command("log", Map::new(), START_LIMIT)?;
        for entry in log["entries"].as_array().into_iter().flatten().filter(|e| e["dir"] != "sent") {
            let mut event = object(entry.clone());
            event.remove("dir");
            if let Some(kind) = event.remove("kind") {
                event.insert("event".to_string(), kind);
            }
            client.shared.event(event.into());
        }
        Ok(client)
    }

    pub fn close(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    fn until(
        &self,
        limit: Duration,
        what: &str,
        mut take: impl FnMut(&mut State) -> Option<Value>,
    ) -> Result<Value, String> {
        let deadline = Instant::now() + limit;
        let mut state = self.shared.state();
        loop {
            if let Some(found) = take(&mut state) {
                return Ok(found);
            }
            if state.closed {
                return Err(format!("{what}: the peer closed the connection"));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("{what}: nothing in {} s", limit.as_secs_f64()));
            }
            state = self.shared.changed.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Runs a command and returns its result
    pub fn command(&self, name: &str, arguments: Map<String, Value>, limit: Duration) -> Result<Value, String> {
        let id = {
            let mut state = self.shared.state();
            state.next_id += 1;
            state.next_id
        };
        let mut message = arguments;
        message.insert("id".to_string(), id.into());
        message.insert("cmd".to_string(), name.into());
        let line = format!("{}\n", Value::from(message));
        (&self.stream).write_all(line.as_bytes()).map_err(|e| format!("{name}: {e}"))?;
        let mut reply = self.until(limit, name, |state| state.replies.remove(&id))?;
        if reply["ok"] != true {
            let error = reply["error"].as_str().map_or_else(|| reply["error"].to_string(), str::to_string);
            return Err(format!("{name}: {error}"));
        }
        Ok(reply["result"].take())
    }

    /// A command with the usual time limit; `arguments` is an object
    pub fn run(&self, name: &str, arguments: Value) -> Result<Value, String> {
        self.command(name, object(arguments), COMMAND_LIMIT)
    }

    /// The first event of this kind with these fields that no call returned
    /// yet, also one from before the call
    pub fn wait(&self, event: &str, fields: &Value, limit: Duration) -> Result<Value, String> {
        self.until(limit, &format!("waiting for {event}"), |state| {
            let fits = |e: &Value| e["event"] == event && matches(fields, e);
            let number = *state.events.iter().find(|(_, e)| fits(e))?.0;
            state.events.remove(&number)
        })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.close();
    }
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// Whether `actual` has everything `expected` names: objects may have more
/// keys, everything else must be equal
pub fn matches(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => e.iter().all(|(k, v)| a.get(k).is_some_and(|a| matches(v, a))),
        (Value::Array(e), Value::Array(a)) => e.len() == a.len() && e.iter().zip(a).all(|(e, a)| matches(e, a)),
        // 1 and 1.0 are the same number
        (Value::Number(e), Value::Number(a)) => e == a || e.as_f64() == a.as_f64(),
        _ => expected == actual,
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn objects_match_with_more_keys_and_lists_do_not() {
        assert!(matches(&json!({"a": [{"x": 1}]}), &json!({"a": [{"x": 1.0, "y": 2}], "b": 3})));
        assert!(!matches(&json!({"a": [1]}), &json!({"a": [1, 2]})));
        assert!(!matches(&json!({"a": null}), &json!({})));
    }

    /// Answers `lines` commands with their number, then sends what `after`
    /// says and closes
    fn server(commands: usize, log: Value, after: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = listener.local_addr().expect("its address").to_string();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("a client");
            let mut lines = BufReader::new(stream.try_clone().expect("a copy")).lines();
            for _ in 0..commands {
                let message: Value = serde_json::from_str(&lines.next().expect("a line").expect("read")).expect("JSON");
                let reply = match message["cmd"].as_str() {
                    Some("log") => json!({"id": message["id"], "ok": true, "result": {"entries": log}}),
                    Some("bad") => json!({"id": message["id"], "ok": false, "error": "no"}),
                    _ => json!({"id": message["id"], "ok": true, "result": message}),
                };
                writeln!(&stream, "{reply}").expect("sent");
            }
            (&stream).write_all(after.as_bytes()).expect("sent");
        });
        address
    }

    #[test]
    fn commands_events_and_the_end() {
        let log =
            json!([{"dir": "event", "kind": "ready", "seq": 1, "n": 1}, {"dir": "sent", "kind": "ready", "seq": 2}]);
        let after = "{\"event\": \"ready\", \"seq\": 1, \"n\": 1}\n{\"event\": \"ready\", \"seq\": 3, \"n\": 2}\n";
        let client = Client::connect(&server(4, log, after)).expect("connected");
        assert_eq!(client.run("x", json!({"y": 5})).expect("a result")["y"], 5);
        assert_eq!(client.run("bad", json!({})), Err("bad: no".to_string()));
        let limit = Duration::from_secs(5);
        assert_eq!(client.wait("ready", &json!({"n": 2}), limit).expect("the later one")["seq"], 3);
        assert_eq!(client.wait("ready", &json!({}), limit).expect("the earlier one")["seq"], 1);
        // The first one was sent twice: in the log and as an event
        let end = client.wait("ready", &json!({}), limit);
        assert_eq!(end, Err("waiting for ready: the peer closed the connection".to_string()));
    }
}
