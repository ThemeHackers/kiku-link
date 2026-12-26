//! The program as a test uses it: two hosts and a control client over TCP.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

struct Emulator {
    process: Child,
    /// The controllers' ports, then the control channel's
    ports: Vec<String>,
}

impl Drop for Emulator {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn start(more: &[&str]) -> Emulator {
    let mut process = Command::new(env!("CARGO_BIN_EXE_bluecaster-emu"))
        .args(["--controller", "0", "00:A2:D0:00:00:01"])
        .args(["--controller", "0", "00:A2:D0:00:00:02"])
        .args(["--control", "0"])
        .args(more)
        .env_remove("BLUECASTER_EMU_TOKEN")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(process.stdout.take().unwrap()).read_line(&mut ready).unwrap();
    let mut words = ready.split_whitespace();
    assert_eq!(words.next(), Some("READY"));
    let ports = words.map(|w| w.trim_start_matches("control=").to_owned()).collect();
    Emulator { process, ports }
}

fn connect(address: &str) -> TcpStream {
    let stream = TcpStream::connect(address).unwrap();
    // A test that waits for nothing fails instead of hanging
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    stream
}

/// The next event of a host: code and parameters
fn event(host: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut head = [0; 3];
    host.read_exact(&mut head).unwrap();
    assert_eq!(head[0], 4);
    let mut params = vec![0; head[2].into()];
    host.read_exact(&mut params).unwrap();
    (head[1], params)
}

struct Control(BufReader<TcpStream>);

impl Control {
    fn say(&mut self, message: &Value) -> Value {
        self.0.get_mut().write_all(format!("{message}\n").as_bytes()).unwrap();
        self.next()
    }

    fn next(&mut self) -> Value {
        let mut line = String::new();
        self.0.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn event(&mut self, name: &str) -> Value {
        loop {
            let message = self.next();
            if message["event"] == name {
                return message;
            }
        }
    }

    fn closed(&mut self) -> bool {
        matches!(self.0.read_line(&mut String::new()), Ok(0) | Err(_))
    }
}

#[test]
fn hosts_and_a_control_client_use_it() {
    let capture = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("second.pklg");
    let emulator = start(&["--capture", capture.to_str().unwrap()]);
    let [a, b, control] = emulator.ports.as_slice() else { panic!("{:?}", emulator.ports) };
    let mut control = Control(BufReader::new(connect(control)));
    // Nothing to check, so any token will do
    assert_eq!(control.say(&json!({"id": 0, "cmd": "auth", "token": "x"}))["ok"], true);
    assert_eq!(control.say(&json!({"id": 1, "cmd": "subscribe"}))["result"], json!({"subscribed": true}));

    let (mut a, mut b) = (connect(a), connect(b));
    control.event("host_connected");
    control.event("host_connected");
    // Write Scan Enable, in two pieces, and a command after it
    b.write_all(&[1, 0x1A, 0x0C]).unwrap();
    b.flush().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    b.write_all(&[1, 3, 1, 0x09, 0x10, 0]).unwrap();
    assert_eq!(event(&mut b), (0x0E, vec![1, 0x1A, 0x0C, 0]));
    assert_eq!(event(&mut b), (0x0E, vec![1, 0x09, 0x10, 0, 2, 0, 0, 0xD0, 0xA2, 0]));

    // Create Connection: refused once by a rule, then heard by the other
    let page = [1, 0x05, 0x04, 13, 2, 0, 0, 0xD0, 0xA2, 0, 0x18, 0xCC, 1, 0, 0, 0, 1];
    let rule = json!({"id": 2, "cmd": "install", "controller": 0, "kind": "refused",
                      "opcode": "0x0405", "status": 0x0B, "times": 1});
    assert_eq!(control.say(&rule)["result"], json!({"fault": 1}));
    a.write_all(&page).unwrap();
    assert_eq!(event(&mut a), (0x0F, vec![0x0B, 1, 0x05, 0x04]));
    assert_eq!(control.event("fault")["kind"], "refused");
    a.write_all(&page).unwrap();
    assert_eq!(event(&mut a).1[0], 0);
    assert_eq!(event(&mut b).0, 0x04);
    b.write_all(&[1, 0x09, 0x04, 7, 1, 0, 0, 0xD0, 0xA2, 0, 1]).unwrap();
    let connected = control.event("connected");
    assert!(connected["seq"].as_u64() > Some(3) && connected["time"].is_number(), "{connected}");
    control.event("connected");
    let state = control.say(&json!({"id": 3, "cmd": "state", "controller": "00:A2:D0:00:00:02"}));
    assert_eq!(state["result"]["links"][0]["peer"], "00:A2:D0:00:00:01");
    assert_eq!(state["result"]["counters"]["commands"], 3);

    // A host that goes, and one that sends no HCI
    drop(a);
    assert_eq!(control.event("disconnected")["controller"], 1);
    assert_eq!(event(&mut b).0, 0x0F);
    assert_eq!(event(&mut b).0, 0x03);
    assert_eq!(event(&mut b), (0x05, vec![0, 1, 0, 8]));
    b.write_all(b"GET / HTTP/1.1").unwrap();
    while control.event("host_disconnected")["controller"] != 1 {}

    assert_eq!(control.say(&json!([1]))["error"], "expected one JSON object per line");
    assert!(control.closed());

    let capture = std::fs::read(&capture).unwrap();
    let packets = std::iter::successors(Some(0), |&at| {
        let length = u32::from_be_bytes(capture.get(at..at + 4)?.try_into().unwrap());
        Some(at + 4 + length as usize).filter(|&next| next < capture.len())
    });
    // Type byte: 0 a command, 1 an event
    let types: Vec<u8> = packets.map(|at| capture[at + 12]).filter(|&t| t < 2).collect();
    assert_eq!(types, [0, 1, 0, 1, 1, 0, 1, 1, 1]);
}

#[test]
fn a_token_is_asked_for() {
    let emulator = start(&["--token", "a-token-for-tests"]);
    let control = || Control(BufReader::new(connect(&emulator.ports[2])));
    for first in [json!({"id": 1, "cmd": "controllers"}), json!({"id": 1, "cmd": "auth", "token": "a-token-for-other"})]
    {
        let mut client = control();
        assert_eq!(client.say(&first), json!({"id": 1, "ok": false, "error": "wrong or missing token"}));
        assert!(client.closed());
    }
    let mut client = control();
    assert_eq!(client.say(&json!({"id": 0, "cmd": "auth", "token": "a-token-for-tests"}))["ok"], true);
    assert_eq!(client.say(&json!({"id": 1, "cmd": "controllers"}))["result"][0]["host"], false);
}

#[test]
fn le_hosts_connect_and_a_rule_ends_it() {
    // The option is for the controller before it, not for the one after it
    let emulator = start(&["--controller", "0", "00:A2:D0:00:00:03", "--le", "--controller", "0", "00:A2:D0:00:00:04"]);
    // Ports are in the order of the controllers, the control channel's last
    let mut control = Control(BufReader::new(connect(emulator.ports.last().unwrap())));
    let controllers = control.say(&json!({"id": 1, "cmd": "controllers"}));
    let idle = json!({"advertising": false, "scanning": false, "connecting": false, "links": [], "streams": []});
    assert_eq!((&controllers["result"][2]["le"], &controllers["result"][3]["le"]), (&idle, &Value::Null));
    drop(emulator);

    let emulator = start(&["--le", "--le-buffers", "27", "4", "--controller", "0", "00:A2:D0:00:00:03", "--le-legacy"]);
    let mut control = Control(BufReader::new(connect(emulator.ports.last().unwrap())));
    control.say(&json!({"id": 1, "cmd": "subscribe"}));
    let (mut central, mut keyboard) = (connect(&emulator.ports[1]), connect(&emulator.ports[2]));
    control.event("host_connected");
    control.event("host_connected");
    for host in [&mut central, &mut keyboard] {
        // Every event
        host.write_all(&[1, 0x01, 0x0C, 8, 255, 255, 255, 255, 255, 255, 255, 255]).unwrap();
        event(host);
    }
    central.write_all(&[1, 0x02, 0x20, 0]).unwrap();
    assert_eq!(event(&mut central).1[3..], [0, 27, 0, 4]);
    let rule = json!({"id": 2, "cmd": "install", "controller": 2, "kind": "le_connection_lost",
                      "after": 0.05, "reason": "0x3E", "times": 1});
    assert_eq!(control.say(&rule)["ok"], true);
    // LE Set Advertising Enable, and LE Create Connection
    keyboard.write_all(&[1, 0x0A, 0x20, 1, 1]).unwrap();
    assert_eq!(event(&mut keyboard).1[3], 0);
    let create = [0x60, 0, 0x30, 0, 0, 0, 3, 0, 0, 0xD0, 0xA2, 0, 0, 24, 0, 40, 0, 0, 0, 100, 0, 0, 0, 0, 0];
    central.write_all(&[&[1, 0x0D, 0x20, 25][..], &create].concat()).unwrap();
    assert_eq!(event(&mut central).0, 0x0F);
    assert_eq!(event(&mut central).1[..5], [1, 0, 1, 0, 0]);
    assert_eq!(control.event("le_connected")["role"], "peripheral");
    assert_eq!(control.event("le_disconnected")["reason"], 0x3E);
    assert_eq!(event(&mut central), (0x05, vec![0, 1, 0, 0x3E]));
}
