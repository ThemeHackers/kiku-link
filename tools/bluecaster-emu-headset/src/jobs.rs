//! What the headphones do later, or has to wait for something: each job has a
//! thread of its own. Restarts and lost LE links are faults of the virtual
//! adapters, asked for on the control channel of `bluecaster-emu`.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::sleep;
use std::time::Duration;

use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Address, Reply};
use serde_json::{Value, json};

use crate::earbuds::Act;
use crate::headset::{Headset, say};

/// How long headphones take to restart. BlueCaster's first tries to connect
/// again (three, a page timeout each) all fail in that time
const RESTART: Duration = Duration::from_secs(8);
/// How long the adapter that pages them waits before it gives up: shorter
/// than the 5.12 s of a real one, to keep the cases short
const PAGE_TIMEOUT_SECONDS: u32 = 1;
/// The other side ended the link
const USER_ENDED: u8 = 0x13;
const ANSWER: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum Job {
    /// Something on the maker's control channel, if that is still open then
    Later(Duration, Act),
    /// The earbuds open their channel: from two seconds after the link on, for
    /// it takes until the other side listens
    OpenChannel {
        link: u16,
        psm: u16,
    },
    Restart {
        after: Duration,
        link: u16,
        who: &'static str,
    },
    /// They connect to the PC, again and again until it answers
    PagePc {
        pc: Address,
        after: Duration,
    },
    /// The next LE link to this device ends while it is being encrypted
    DropLeLink {
        of: Address,
        reason: u8,
    },
}

/// The control channel of the virtual adapters
pub struct Control {
    stream: TcpStream,
    answers: Receiver<Value>,
}

impl Control {
    /// `faults`: gets the name of each fault that took effect
    pub fn connect(address: &str, faults: impl Fn(&str) + Send + 'static) -> Result<Control, String> {
        let failed = |e| format!("control channel {address}: {e}");
        let stream = TcpStream::connect(address).map_err(failed)?;
        let reader = BufReader::new(stream.try_clone().map_err(failed)?);
        let (sender, answers) = channel();
        std::thread::spawn(move || read(reader, &sender, faults));
        let mut control = Control { stream, answers };
        control.ask(&json!({"cmd": "subscribe"}))?;
        Ok(control)
    }

    fn ask(&mut self, command: &Value) -> Result<(), String> {
        self.stream.write_all(format!("{command}\n").as_bytes()).map_err(|e| format!("control channel: {e}"))?;
        let answer = self.answers.recv_timeout(ANSWER).map_err(|_| "control channel: no answer".to_string())?;
        if answer["ok"] == true { Ok(()) } else { Err(format!("control channel: {}", answer["error"])) }
    }
}

fn read(reader: BufReader<TcpStream>, answers: &Sender<Value>, faults: impl Fn(&str)) {
    for line in reader.lines() {
        let Ok(line) = line else { return };
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        if message["event"] == "fault" {
            faults(message["kind"].as_str().unwrap_or_default());
        } else if message.get("ok").is_some() && answers.send(message).is_err() {
            return;
        }
    }
}

/// Does the jobs until the headset is gone
pub fn run(jobs: Receiver<Job>, runtime: &Runtime<Headset>, control: Option<Control>) {
    let control = std::sync::Arc::new(std::sync::Mutex::new(control));
    for job in jobs {
        let (runtime, control) = (runtime.clone(), control.clone());
        std::thread::spawn(move || {
            let install = |rule: Value| {
                let mut control = control.lock().expect("no thread panicked with the control channel");
                let control = control.as_mut().ok_or("no --control given: the adapters cannot be told")?;
                control.ask(&rule)
            };
            if let Err(e) = work(job, &runtime, install) {
                say(&e);
            }
        });
    }
}

fn work(job: Job, runtime: &Runtime<Headset>, install: impl FnOnce(Value) -> Result<(), String>) -> Result<(), String> {
    match job {
        Job::Later(after, act) => {
            sleep(after);
            runtime.with(|headset, host| headset.act(host, act));
        }
        Job::OpenChannel { link, psm } => open_channel(runtime, link, psm),
        Job::PagePc { pc, after } => {
            sleep(after);
            page_pc(runtime, pc);
        }
        Job::Restart { after, link, who } => {
            sleep(after);
            let own = runtime.with(|_, host| host.address());
            install(json!({
                "cmd": "install", "controller": own.to_string(), "kind": "pages_unanswered",
                "reported_after": PAGE_TIMEOUT_SECONDS, "lasts": RESTART.as_secs(),
            }))?;
            runtime.with(|_, host| {
                let ticket = host.disconnect(link, USER_ENDED);
                host.forget(ticket);
            });
            sleep(RESTART);
            let refused = runtime.with(|headset, _| headset.pages_refused);
            say(&format!("{who} control: accepting connections again ({refused} pages refused)"));
        }
        Job::DropLeLink { of, reason } => install(json!({
            "cmd": "install", "controller": of.to_string(), "kind": "le_encryption_fails",
            "reason": reason, "ends_link": true, "times": 1,
        }))?,
    }
    Ok(())
}

fn page_pc(runtime: &Runtime<Headset>, pc: Address) {
    const AGAIN: Duration = Duration::from_secs(1);
    while runtime.lost().is_none() {
        match runtime.ask(ANSWER, |host| host.connect(pc)) {
            Ok(_) => return say("paged the PC by itself"),
            // The PC's Bluetooth is not up yet
            Err(_) => runtime.with(|_, host| host.cancel_connect(pc)),
        }
        sleep(AGAIN);
    }
}

fn open_channel(runtime: &Runtime<Headset>, link: u16, psm: u16) {
    const FIRST: Duration = Duration::from_secs(2);
    const AGAIN: Duration = Duration::from_millis(500);
    const TRIES: usize = 40;
    sleep(FIRST);
    for _ in 0..TRIES {
        if runtime.with(|headset, host| headset.has_control() || host.link(link).is_none()) {
            return;
        }
        match runtime.ask(ANSWER, |host| host.open_channel(link, psm)) {
            Ok(Reply::Channel(channel)) => {
                say("AirPods: opened the channel");
                return runtime.with(|headset, host| headset.own_channel_opened(host, link, channel));
            }
            Ok(other) => say(&format!("AirPods: open refused ({other:?})")),
            Err(e) => say(&format!("AirPods: open refused ({e})")),
        }
        sleep(AGAIN);
    }
}
