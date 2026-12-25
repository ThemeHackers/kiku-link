//! The control channel: one JSON object per line over TCP.
//!
//! -> {"id": 1, "cmd": "type", "text": "hello"}
//! <- {"id": 1, "ok": true, "result": {...}}
//! <- {"id": 1, "ok": false, "error": "..."}
//! <- {"event": "connected", "seq": 12, "time": 1766534400.123, ...}
//!
//! With a token, the first line has to be
//! {"id": 0, "cmd": "auth", "token": "..."}.

use std::hint::black_box;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::commands::Outcome;

const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const MIN_TOKEN: usize = 12;
const MAX_LINE: u64 = 1 << 20;

/// What runs the commands of the clients, and tells them of events
pub trait Service: Send + Sync + 'static {
    /// `answer` gets the outcome, now or later
    fn run(&self, name: &str, arguments: Map<String, Value>, answer: Box<dyn FnOnce(Outcome) + Send>);

    /// Sends every event to a client from now on, one line each without its
    /// end. Returns a number for [`Service::stop_listening`].
    fn listen(&self, client: Sender<String>) -> u64;

    fn stop_listening(&self, number: u64);
}

/// Why the channel must not be opened on this address. Only one of this PC
/// itself does without a token.
pub fn check_listen(host: &str, token: Option<&str>) -> Result<(), String> {
    let loopback = host == "localhost" || host.parse().is_ok_and(|ip: IpAddr| ip.is_loopback());
    match token {
        Some(token) if token.len() < MIN_TOKEN => {
            Err(format!("the token is too short: use {MIN_TOKEN} characters or more"))
        }
        None if !loopback => {
            Err(format!("listening on {host} needs a token (--token or {})", crate::args::TOKEN_VARIABLE))
        }
        _ => Ok(()),
    }
}

/// Serves any number of clients, until the program ends
pub fn serve(listener: &TcpListener, token: Option<&str>, service: &Arc<impl Service>) {
    for stream in listener.incoming().filter_map(Result::ok) {
        let (token, service) = (token.map(str::to_owned), service.clone());
        std::thread::spawn(move || {
            // A client that is gone needs no answer
            let _ = serve_client(&stream, token.as_deref(), &*service);
        });
    }
}

fn reply(id: Option<&Value>, outcome: Outcome) -> String {
    let id = id.unwrap_or(&Value::Null);
    match outcome {
        Ok(result) => json!({"id": id, "ok": true, "result": result}),
        Err(error) => json!({"id": id, "ok": false, "error": error}),
    }
    .to_string()
}

/// Lines are written on a thread of their own: a client that does not read
/// never holds up the others. The connection closes once nobody has the
/// sender any more, so the answers to the last commands still go out.
fn writer(mut stream: TcpStream) -> Sender<String> {
    let (sender, lines) = channel::<String>();
    std::thread::spawn(move || {
        for line in lines {
            if stream.write_all((line + "\n").as_bytes()).is_err() {
                break;
            }
        }
        let _ = stream.shutdown(Shutdown::Both);
    });
    sender
}

fn serve_client(stream: &TcpStream, token: Option<&str>, service: &impl Service) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let client = writer(stream.try_clone()?);
    let mut reader = BufReader::new(stream.try_clone()?);
    let say = |line: String| _ = client.send(line);
    if let Some(token) = token {
        stream.set_read_timeout(Some(AUTH_TIMEOUT))?;
        let message = match next_message(&mut reader) {
            Some(Ok(message)) => message,
            Some(Err(())) => Map::new(),
            None => return Ok(()),
        };
        let given = message.get("token").and_then(Value::as_str);
        let is_auth = message.get("cmd").and_then(Value::as_str) == Some("auth");
        if !is_auth || !given.is_some_and(|g| same(g.as_bytes(), token.as_bytes())) {
            say(reply(message.get("id"), Err("wrong or missing token".into())));
            return Ok(());
        }
        say(reply(message.get("id"), Ok(json!({}))));
        stream.set_read_timeout(None)?;
    }
    let listening = service.listen(client.clone());
    while let Some(message) = next_message(&mut reader) {
        let Ok(mut message) = message else {
            // Not a client of ours. Closing keeps a web page from smuggling
            // commands in the body of an HTTP request.
            say(reply(None, Err("expected one JSON object per line".into())));
            break;
        };
        let (id, name) = (message.remove("id"), message.remove("cmd"));
        let name = name.as_ref().and_then(Value::as_str).unwrap_or_default();
        if token.is_none() && name == "auth" {
            // Nothing to check
            say(reply(id.as_ref(), Ok(json!({}))));
            continue;
        }
        let client = client.clone();
        service.run(name, message, Box::new(move |outcome| _ = client.send(reply(id.as_ref(), outcome))));
    }
    service.stop_listening(listening);
    Ok(())
}

/// The next line as a JSON object. None: the client is gone, was too slow or
/// sent too long a line. Err: it sent something else.
fn next_message(reader: &mut BufReader<TcpStream>) -> Option<Result<Map<String, Value>, ()>> {
    let mut line = Vec::new();
    let length = reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line).ok()?;
    if length == 0 || length as u64 == MAX_LINE && line.last() != Some(&b'\n') {
        return None;
    }
    match serde_json::from_slice(&line) {
        Ok(Value::Object(message)) => Some(Ok(message)),
        _ => Some(Err(())),
    }
}

/// Compares in a time that tells nothing but the length
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && black_box(a.iter().zip(b).fold(0, |different, (x, y)| black_box(different | (x ^ y)))) == 0
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Answers with what it was asked
    #[derive(Default)]
    struct Echo(Mutex<Vec<Sender<String>>>);

    impl Service for Echo {
        fn run(&self, name: &str, arguments: Map<String, Value>, answer: Box<dyn FnOnce(Outcome) + Send>) {
            answer(Ok(json!({"cmd": name, "arguments": arguments})));
        }

        fn listen(&self, client: Sender<String>) -> u64 {
            let _ = client.send(r#"{"event": "listening"}"#.into());
            self.0.lock().unwrap().push(client);
            0
        }

        fn stop_listening(&self, _number: u64) {
            self.0.lock().unwrap().clear();
        }
    }

    /// What the server answers to these lines
    fn talk(token: Option<&'static str>, lines: &[&str]) -> Vec<Value> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || serve(&listener, token, &Arc::new(Echo::default())));
        let mut stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all((lines.join("\n") + "\n").as_bytes()).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        // A refused client may be cut off with a reset after the answer
        let lines = BufReader::new(stream).lines().map_while(Result::ok);
        lines.map(|line| serde_json::from_str(&line).unwrap()).collect()
    }

    #[test]
    fn other_addresses_need_a_token() {
        for host in ["127.0.0.1", "::1", "localhost"] {
            assert!(check_listen(host, None).is_ok());
        }
        for host in ["0.0.0.0", "::", "192.168.1.5", "some-pc"] {
            assert!(check_listen(host, None).unwrap_err().contains("token"));
            assert!(check_listen(host, Some("xxxxxxxxxxxx")).is_ok());
        }
        assert!(check_listen("0.0.0.0", Some("")).unwrap_err().contains("short"));
    }

    #[test]
    fn nothing_is_told_before_the_token() {
        const TOKEN: &str = "correct horse";
        let auth = json!({"id": 0, "cmd": "auth", "token": TOKEN}).to_string();
        let answers = talk(Some(TOKEN), &[&auth, r#"{"id": 1, "cmd": "x", "y": 2}"#]);
        assert_eq!(answers[0]["ok"], json!(true));
        assert_eq!(answers[1]["event"], json!("listening"));
        assert_eq!(answers[2]["result"], json!({"cmd": "x", "arguments": {"y": 2}}));
        let wrong = auth.replace("horse", "house");
        for first in [r#"{"id": 1, "cmd": "x"}"#, &wrong, r#"{"cmd": "auth"}"#, "[]", r#"{"cmd": "auth", "token": 5}"#]
        {
            let answers = talk(Some(TOKEN), &[first, r#"{"id": 2, "cmd": "x"}"#]);
            assert_eq!(answers.len(), 1, "{first}");
            assert_eq!(answers[0]["ok"], json!(false));
        }
    }

    #[test]
    fn a_token_that_is_not_needed_is_fine() {
        let answers = talk(None, &[r#"{"id": 0, "cmd": "auth", "token": "x"}"#]);
        assert_eq!(answers[1], json!({"id": 0, "ok": true, "result": {}}));
    }

    #[test]
    fn an_http_request_runs_nothing() {
        let answers = talk(None, &["POST / HTTP/1.1", "", r#"{"id": 1, "cmd": "x"}"#]);
        assert_eq!(answers.iter().filter(|a| a.get("event").is_none()).count(), 1);
        assert_eq!(answers[1]["ok"], json!(false));
    }

    #[test]
    fn tokens_are_compared_whole() {
        assert!(same(b"abcdef", b"abcdef"));
        for other in [&b"abcdeg"[..], b"bbcdef", b"abcde", b"abcdefg", b""] {
            assert!(!same(other, b"abcdef"));
        }
    }
}
