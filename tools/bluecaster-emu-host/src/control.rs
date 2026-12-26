//! The control channel of `bluecaster-emu`, for devices that need a fault of
//! the virtual adapters or want to know what these do.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use serde_json::{Value, json};

const ANSWER: Duration = Duration::from_secs(5);

pub struct Control(Mutex<(TcpStream, Receiver<Value>)>);

impl Control {
    /// `on_event` gets each event, in a thread of its own
    pub fn connect(address: &str, on_event: impl FnMut(&Value) + Send + 'static) -> Result<Control, String> {
        let failed = |e| format!("control channel {address}: {e}");
        let stream = TcpStream::connect(address).map_err(failed)?;
        let reader = BufReader::new(stream.try_clone().map_err(failed)?);
        let (sender, answers) = channel();
        std::thread::spawn(move || read(reader, &sender, on_event));
        let control = Control(Mutex::new((stream, answers)));
        control.ask(&json!({"cmd": "subscribe"}))?;
        Ok(control)
    }

    /// Sends a command and waits for its answer
    pub fn ask(&self, command: &Value) -> Result<Value, String> {
        let mut channel = self.0.lock().expect("no thread panicked with the control channel");
        let (stream, answers) = &mut *channel;
        stream.write_all(format!("{command}\n").as_bytes()).map_err(|e| format!("control channel: {e}"))?;
        let answer = answers.recv_timeout(ANSWER).map_err(|_| "control channel: no answer".to_string())?;
        if answer["ok"] == true { Ok(answer) } else { Err(format!("control channel: {}", answer["error"])) }
    }
}

fn read(reader: BufReader<TcpStream>, answers: &Sender<Value>, mut on_event: impl FnMut(&Value)) {
    for line in reader.lines() {
        let Ok(line) = line else { return };
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        if message.get("event").is_some() {
            on_event(&message);
        } else if message.get("ok").is_some() && answers.send(message).is_err() {
            return;
        }
    }
}
