//! For tests: a D-Bus of the test's own, and stand-ins for the services on
//! it. Nothing here reaches the bus of the system or of the user.

use std::future::poll_fn;
use std::io::{BufRead as _, BufReader, ErrorKind};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};

use zbus::connection::{Builder, Connection};
use zbus::export::futures_core::Stream as _;
use zbus::message::Type;
use zbus::{Message, MessageStream};

/// A dbus-daemon that ends with this value
pub struct Bus {
    daemon: Child,
    address: String,
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

impl Bus {
    /// None where dbus-daemon is not installed: nothing to test with
    pub fn start() -> Option<Bus> {
        let daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address", "--address=unix:tmpdir=/tmp"])
            .stdout(Stdio::piped())
            .spawn();
        let mut daemon = match daemon {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                println!("no dbus-daemon here: nothing is checked");
                return None;
            }
            daemon => daemon.unwrap(),
        };
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
        Some(Bus { daemon, address: address.trim().to_owned() })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn builder(&self) -> Builder<'static> {
        Builder::address(self.address.as_str())
    }

    pub fn connect(&self) -> Connection {
        zbus::block_on(self.builder().build()).unwrap()
    }
}

/// Stands in for a service: has `name`, and sends what `answer` makes of each
/// call it gets. None: the caller gets no answer. It has left the bus once the
/// connection this returns is closed, or the bus ends.
pub fn service(on: &Bus, name: &str, answer: impl Fn(&Message) -> Option<Message> + Send + 'static) -> Connection {
    let bus = on.connect();
    let mut messages = MessageStream::from(&bus);
    let its_bus = bus.clone();
    // Answers before it has the name: whoever sees the name may call
    std::thread::spawn(move || {
        zbus::block_on(async {
            while let Some(Ok(call)) = poll_fn(|cx| Pin::new(&mut messages).poll_next(cx)).await {
                if call.message_type() != Type::MethodCall {
                    continue;
                }
                if let Some(answer) = answer(&call) {
                    let _ = its_bus.send(&answer).await;
                }
            }
        });
    });
    zbus::block_on(bus.request_name(name)).unwrap();
    bus
}

/// The error a service answers to a call it does not know
pub fn unknown(call: &Message) -> Message {
    let name = "org.freedesktop.DBus.Error.UnknownMethod";
    Message::error(&call.header(), name).build(&"not here").unwrap()
}

/// The answer to `call` with `body`
pub fn answer<B: zbus::export::serde::Serialize + zbus::DynamicType>(call: &Message, body: &B) -> Message {
    Message::method_return(&call.header()).build(body).unwrap()
}

/// The name of the method that `call` is for
pub fn member(call: &Message) -> String {
    call.header().member().map(|m| m.to_string()).unwrap_or_default()
}
