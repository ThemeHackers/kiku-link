//! A client of the core's IPC (docs/integration.md): frames of a length and
//! JSON, over a named pipe on Windows and a Unix domain socket elsewhere.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::os;

/// How long the core may take until it serves its IPC
const START: Duration = Duration::from_secs(30);
const ANSWER: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(20);
/// No message is longer: something else came
const LONGEST: usize = 16 << 20;

pub struct Client {
    connection: os::Connection,
    /// Received, and not yet a whole message
    partial: Vec<u8>,
    last_id: u64,
    /// Those that came while something else was waited for
    events: VecDeque<Value>,
    pub welcome: Value,
    pub snapshot: Value,
    /// Requests and events, for the case's folder
    pub log: String,
}

/// An error the core answered a request with
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} ({})", self.code, self.message)
    }
}

/// Takes the next whole message from what arrived
fn take_message(partial: &mut Vec<u8>) -> Result<Option<Value>, String> {
    let Some(head) = partial.first_chunk::<4>() else { return Ok(None) };
    let length = u32::from_le_bytes(*head) as usize;
    if length > LONGEST {
        return Err(format!("IPC: a message of {length} bytes"));
    }
    if partial.len() < 4 + length {
        return Ok(None);
    }
    let message = serde_json::from_slice(&partial[4..4 + length]).map_err(|e| format!("IPC: no JSON: {e}"))?;
    partial.drain(..4 + length);
    Ok(Some(message))
}

impl Client {
    /// Connects to the core of a test instance; `socket` is its socket, which
    /// Windows' pipes do not need. Gives up once `over` is true
    pub fn connect(instance: &str, socket: &Path, name: &str, over: impl Fn() -> bool) -> Result<Client, String> {
        let deadline = Instant::now() + START;
        let connection = loop {
            match os::Connection::open(instance, socket) {
                Ok(connection) => break connection,
                Err(e) if over() || Instant::now() > deadline => {
                    return Err(format!("the core never served its IPC: {e}"));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        };
        let mut client = Client {
            connection,
            partial: Vec::new(),
            last_id: 0,
            events: VecDeque::new(),
            welcome: Value::Null,
            snapshot: Value::Null,
            log: String::new(),
        };
        client.send(&json!({"type": "hello", "protocol": 1, "client": name}))?;
        let first = |client: &mut Client| client.receive(ANSWER)?.ok_or("IPC: no greeting".to_string());
        client.welcome = first(&mut client)?;
        client.snapshot = first(&mut client)?;
        Ok(client)
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        let text = message.to_string();
        let frame = [&(text.len() as u32).to_le_bytes()[..], text.as_bytes()].concat();
        self.connection.write(&frame).map_err(|e| format!("IPC: {e}"))
    }

    /// The next message; None after `limit`
    fn receive(&mut self, limit: Duration) -> Result<Option<Value>, String> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(message) = take_message(&mut self.partial)? {
                return Ok(Some(message));
            }
            let arrived = self.connection.read_waiting().map_err(|e| format!("IPC: the core closed it ({e})"))?;
            if arrived.is_empty() {
                if Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(POLL);
            }
            self.partial.extend(arrived);
        }
    }

    fn note(&mut self, line: std::fmt::Arguments) {
        let _ = writeln!(self.log, "{line}");
    }

    /// The outer error: the connection or the core failed
    pub fn request(&mut self, method: &str, parameters: Value) -> Result<Result<Value, Refusal>, String> {
        self.last_id += 1;
        let id = self.last_id;
        let mut request = json!({"type": "request", "id": id, "method": method});
        // The core refuses parameters where a method has none
        if !parameters.is_null() {
            request["params"] = parameters.clone();
        }
        self.send(&request)?;
        let deadline = Instant::now() + ANSWER;
        while let Some(message) = self.receive(deadline.saturating_duration_since(Instant::now()))? {
            if message["type"] == "event" {
                self.events.push_back(message["event"].clone());
            } else if message["type"] == "response" && message["id"] == id {
                let (result, error) = (&message["result"], &message["error"]);
                self.note(format_args!("{method} {parameters} -> {result} {error}"));
                if error.is_null() {
                    return Ok(Ok(result.clone()));
                }
                let text = |key: &str| error[key].as_str().unwrap_or_default().to_string();
                return Ok(Err(Refusal { code: text("code"), message: text("message") }));
            }
        }
        Err(format!("{method}: no answer"))
    }

    /// The events nobody asked for yet, and those that still come until it is
    /// quiet for this long
    pub fn take_events(&mut self, quiet: Duration) -> Result<Vec<Value>, String> {
        while let Some(message) = self.receive(quiet)? {
            if message["type"] == "event" {
                self.events.push_back(message["event"].clone());
            }
        }
        Ok(self.events.drain(..).collect())
    }

    /// The value of the first event of this kind that fits, also of one that
    /// came before; None after `limit`
    pub fn event(
        &mut self,
        kind: &str,
        limit: Duration,
        fits: impl Fn(&Value) -> bool,
    ) -> Result<Option<Value>, String> {
        let wanted = |e: &Value| e["kind"] == kind && fits(&e["value"]);
        let deadline = Instant::now() + limit;
        let found = match self.events.iter().position(wanted).and_then(|i| self.events.remove(i)) {
            Some(event) => event,
            None => loop {
                let left = deadline.saturating_duration_since(Instant::now());
                let Some(message) = self.receive(left)? else { return Ok(None) };
                if message["type"] != "event" {
                    continue;
                }
                if wanted(&message["event"]) {
                    break message["event"].clone();
                }
                self.events.push_back(message["event"].clone());
            },
        };
        self.note(format_args!("{found}"));
        Ok(Some(found["value"].clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_come_in_pieces() {
        let text = br#"{"type":"event"}"#;
        let frame = [&(text.len() as u32).to_le_bytes()[..], text, &[1, 0]].concat();
        let mut partial = frame[..10].to_vec();
        assert_eq!(take_message(&mut partial), Ok(None));
        partial.extend(&frame[10..]);
        assert_eq!(take_message(&mut partial), Ok(Some(json!({"type": "event"}))));
        assert_eq!(partial, [1, 0]);
        assert!(take_message(&mut vec![0xFF; 8]).is_err());
        assert!(take_message(&mut vec![1, 0, 0, 0, b'{']).is_err());
    }
}
