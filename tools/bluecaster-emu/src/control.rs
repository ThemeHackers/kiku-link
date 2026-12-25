//! The control channel: one JSON object per line over TCP, as the debug
//! peer's (tools/emu/peer/control.py).
//!
//! -> {"id": 1, "cmd": "controllers"}
//! <- {"id": 1, "ok": true, "result": [...]}
//! <- {"id": 1, "ok": false, "error": "..."}
//! <- {"event": "connected", "seq": 12, "time": 3.5, ...}
//!
//! With a token, the first line has to be
//! {"id": 0, "cmd": "auth", "token": "..."}.

use std::hint::black_box;
use std::io::{BufRead, BufReader, Read};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::Sender;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::emulator::Input;
use crate::outlet::Outlet;

const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LINE: u64 = 1 << 20;

pub type Message = Map<String, Value>;

pub fn serve(listener: &TcpListener, token: Option<&str>, inputs: &Sender<Input>) {
    for (client, stream) in listener.incoming().filter_map(Result::ok).enumerate() {
        let (token, inputs) = (token.map(str::to_owned), inputs.clone());
        std::thread::spawn(move || {
            if let Some((reader, outlet)) = admit(stream, token.as_deref()) {
                let _ = inputs.send(Input::ClientArrived(client, outlet));
                read(reader, client, token.is_none(), &inputs);
                let _ = inputs.send(Input::ClientLeft(client));
            }
        });
    }
}

pub fn line(value: &Value) -> Vec<u8> {
    let mut line = value.to_string().into_bytes();
    line.push(b'\n');
    line
}

pub fn reply(id: Option<&Value>, result: Result<Value, String>) -> Value {
    let id = id.cloned().unwrap_or(Value::Null);
    match result {
        Ok(result) => json!({"id": id, "ok": true, "result": result}),
        Err(error) => json!({"id": id, "ok": false, "error": error}),
    }
}

/// The next line as a JSON object. Err: the client is gone, or it sent
/// something else
fn next_message(reader: &mut BufReader<TcpStream>) -> Result<Message, Option<Value>> {
    let mut line = Vec::new();
    let read = reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line);
    if !matches!(read, Ok(n) if n > 0) || line.last() != Some(&b'\n') {
        return Err(None);
    }
    match serde_json::from_slice(&line) {
        Ok(Value::Object(message)) => Ok(message),
        _ => Err(Some(reply(None, Err("expected one JSON object per line".into())))),
    }
}

/// Checks the token, if there is one
fn admit(stream: TcpStream, token: Option<&str>) -> Option<(BufReader<TcpStream>, Outlet)> {
    stream.set_nodelay(true).ok()?;
    let outlet = Outlet::new(stream.try_clone().ok()?);
    let timeouts = stream.try_clone().ok()?;
    let mut reader = BufReader::new(stream);
    if let Some(token) = token {
        timeouts.set_read_timeout(Some(AUTH_TIMEOUT)).ok()?;
        let message = next_message(&mut reader).unwrap_or_default();
        let given = message.get("token").and_then(Value::as_str);
        let is_auth = message.get("cmd").and_then(Value::as_str) == Some("auth");
        if !is_auth || !given.is_some_and(|g| same(g.as_bytes(), token.as_bytes())) {
            outlet.send(line(&reply(message.get("id"), Err("wrong or missing token".into()))));
            return None;
        }
        outlet.send(line(&reply(message.get("id"), Ok(json!({})))));
        timeouts.set_read_timeout(None).ok()?;
    }
    Some((reader, outlet))
}

/// Compares in a time that tells nothing but the length
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && black_box(a.iter().zip(b).fold(0, |different, (x, y)| black_box(different | (x ^ y)))) == 0
}

fn read(mut reader: BufReader<TcpStream>, client: usize, no_token: bool, inputs: &Sender<Input>) {
    loop {
        match next_message(&mut reader) {
            // Nothing to check
            Ok(m) if no_token && m.get("cmd").and_then(Value::as_str) == Some("auth") => {
                let _ = inputs.send(Input::Say(client, reply(m.get("id"), Ok(json!({})))));
            }
            Ok(message) => _ = inputs.send(Input::Command(client, message)),
            Err(None) => return,
            Err(Some(error)) => {
                // Not a client of ours. Closing keeps a web page from
                // smuggling commands in the body of an HTTP request.
                let _ = inputs.send(Input::Say(client, error));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::same;

    #[test]
    fn tokens_are_compared_whole() {
        assert!(same(b"abcdef", b"abcdef"));
        for other in [&b"abcdeg"[..], b"bbcdef", b"abcde", b"abcdefg", b""] {
            assert!(!same(other, b"abcdef"));
        }
    }
}
