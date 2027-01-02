//! The network side: statistics over TCP, one JSON object for each line, and
//! discovery over UDP on the same port. BlueCaster's part is in
//! `crates/app/core/src/receiver.rs`.

use std::collections::BTreeSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};

use crate::report::log;

/// A client that takes nothing for this long is let go
const SEND_TIMEOUT: Duration = Duration::from_secs(2);
/// No client sends a longer line
const LONGEST_LINE: u64 = 65536;

/// What the server tells of, and tells
pub trait Receiver: Send + Sync + 'static {
    /// What a search for receivers and each new client is told: everything
    /// but the type
    fn about(&self) -> Value;
    /// A client sent this
    fn on_message(&self, message: &Value);
}

pub struct Server {
    clients: Arc<Mutex<Vec<(TcpStream, SocketAddr)>>>,
}

fn typed(kind: &str, mut about: Value) -> Value {
    about["type"] = kind.into();
    about
}

fn line(value: &Value) -> Vec<u8> {
    format!("{value}\n").into_bytes()
}

fn lock(clients: &Mutex<Vec<(TcpStream, SocketAddr)>>) -> MutexGuard<'_, Vec<(TcpStream, SocketAddr)>> {
    clients.lock().expect("no thread panicked with the clients")
}

/// The sockets for both, on the same port. Port 0: any that is free
pub fn listen(address: &str, port: u16) -> io::Result<(TcpListener, UdpSocket)> {
    let at = |port| -> io::Result<Vec<SocketAddr>> { Ok((address, port).to_socket_addrs()?.collect()) };
    let tcp_first = || {
        let statistics = TcpListener::bind(&at(port)?[..])?;
        let discovery = UdpSocket::bind(statistics.local_addr()?)?;
        Ok((statistics, discovery))
    };
    let udp_first = || {
        let discovery = UdpSocket::bind(&at(port)?[..])?;
        Ok((TcpListener::bind(discovery.local_addr()?)?, discovery))
    };
    if port != 0 {
        return tcp_first();
    }
    // A port that is free for one may not be for the other: Windows keeps
    // whole ranges of them back, not the same for both
    let mut last = tcp_first();
    for _ in 0..20 {
        if last.is_ok() {
            break;
        }
        last = udp_first().or_else(|_: io::Error| tcp_first());
    }
    last
}

impl Server {
    pub fn start((statistics, discovery): (TcpListener, UdpSocket), receiver: Arc<dyn Receiver>) -> Server {
        let clients = Arc::new(Mutex::new(Vec::new()));
        let (list, about) = (clients.clone(), receiver.clone());
        std::thread::spawn(move || accept(&statistics, &list, &about));
        std::thread::spawn(move || answer_searches(&discovery, &*receiver));
        Server { clients }
    }

    /// To every client
    pub fn send(&self, message: &Value) {
        let line = line(message);
        lock(&self.clients).retain_mut(|(client, from)| {
            let sent = client.write_all(&line).is_ok();
            if !sent {
                log(&format!("stats client disconnected: {from}"));
            }
            sent
        });
    }
}

fn accept(statistics: &TcpListener, clients: &Mutex<Vec<(TcpStream, SocketAddr)>>, receiver: &Arc<dyn Receiver>) {
    loop {
        let Ok((mut client, from)) = statistics.accept() else {
            // Out of files, for example: it may pass
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let hello = line(&typed("hello", receiver.about()));
        let ready = client
            .set_nodelay(true)
            .and_then(|()| client.set_write_timeout(Some(SEND_TIMEOUT)))
            .and_then(|()| client.write_all(&hello))
            .and_then(|()| client.try_clone());
        let Ok(reads) = ready else { continue };
        log(&format!("stats client connected: {from}"));
        lock(clients).push((client, from));
        let receiver = receiver.clone();
        std::thread::spawn(move || read_messages(reads, &*receiver));
    }
}

fn read_messages(client: TcpStream, receiver: &dyn Receiver) {
    let mut client = BufReader::new(client);
    let mut line = Vec::new();
    while matches!(client.by_ref().take(LONGEST_LINE).read_until(b'\n', &mut line), Ok(n) if n > 0) {
        if line.last() != Some(&b'\n') {
            return; // too long, or cut short
        }
        if let Ok(message @ Value::Object(_)) = serde_json::from_slice(&line) {
            receiver.on_message(&message);
        }
        line.clear();
    }
}

fn answer_searches(discovery: &UdpSocket, receiver: &dyn Receiver) {
    let mut known: BTreeSet<IpAddr> = BTreeSet::new();
    let mut buffer = [0; 4096];
    loop {
        // An error is one of an answer before, whose asker is gone
        let Ok((length, from)) = discovery.recv_from(&mut buffer) else { continue };
        let asks = |m: Value| m["type"] == json!("discover");
        if !serde_json::from_slice(&buffer[..length]).is_ok_and(asks) {
            continue;
        }
        let _ = discovery.send_to(typed("announce", receiver.about()).to_string().as_bytes(), from);
        if known.insert(from.ip()) {
            log(&format!("discovered by {}", from.ip()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Told(Mutex<Vec<Value>>);

    impl Receiver for Told {
        fn about(&self) -> Value {
            json!({ "tool": "test" })
        }

        fn on_message(&self, message: &Value) {
            self.0.lock().unwrap().push(message.clone());
        }
    }

    #[test]
    fn clients_are_told_and_heard() {
        let sockets = listen("127.0.0.1", 0).unwrap();
        let address = sockets.0.local_addr().unwrap();
        assert_eq!(address, sockets.1.local_addr().unwrap());
        let told = Arc::new(Told::default());
        let server = Server::start(sockets, told.clone());

        let search = UdpSocket::bind("127.0.0.1:0").unwrap();
        search.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        for text in ["nonsense", "[1]", r#"{"type":"other"}"#, r#"{"type":"discover","version":1}"#] {
            search.send_to(text.as_bytes(), address).unwrap();
        }
        let mut buffer = [0; 100];
        let length = search.recv(&mut buffer).unwrap();
        assert_eq!(&buffer[..length], br#"{"tool":"test","type":"announce"}"#);

        let mut client = BufReader::new(TcpStream::connect(address).unwrap());
        let mut read = || {
            let mut line = String::new();
            client.read_line(&mut line).unwrap();
            line
        };
        assert_eq!(read(), "{\"tool\":\"test\",\"type\":\"hello\"}\n");
        while lock(&server.clients).is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        server.send(&json!({ "a": 1 }));
        assert_eq!(read(), "{\"a\":1}\n");
        client.get_mut().write_all(b"7\nnonsense\n{\"mtu\":1}\n{\"mtu\":").unwrap();
        client.get_mut().write_all(b"2}\n").unwrap();
        while told.0.lock().unwrap().len() < 2 {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*told.0.lock().unwrap(), [json!({ "mtu": 1 }), json!({ "mtu": 2 })]);
    }
}
