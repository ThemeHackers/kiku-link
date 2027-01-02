//! Ties the link to its hosts, its control clients and the clock. One
//! thread owns the link; the others only read or write a socket.

use std::collections::BTreeMap;
use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use bt_hci::capture::{HciCapture, Keep};
use bt_virtual_controller::{Config, ControllerId, Link};
use serde_json::{Value, json};

use crate::args::{Args, Place};
use crate::impairment::{Impairment, Radio};
use crate::outlet::Outlet;
use crate::ticker::Ticker;
use crate::{commands, control, host};

/// While streams carry data, the loop runs at least this often
const HEARTBEAT: Duration = Duration::from_millis(2);
/// One that comes this much later was held up. Windows' timers are up to
/// about 1.5 ms late
const STALL: Duration = Duration::from_millis(3);

pub enum Input {
    HostArrived(ControllerId, Outlet),
    FromHost(ControllerId, Vec<u8>),
    /// With what it did wrong, if it was thrown out
    HostLeft(ControllerId, Option<String>),
    ClientArrived(usize, Outlet),
    ClientLeft(usize),
    Command(usize, control::Message),
    /// Words of the control channel itself
    Say(usize, Value),
    /// Something of the link is due
    Tick,
}

pub struct Emulator {
    link: Link,
    ports: Vec<Port>,
    control: Option<SocketAddr>,
    clients: BTreeMap<usize, Client>,
    inputs: Receiver<Input>,
    ticker: Ticker,
    began: Instant,
    events: u64,
}

struct Port {
    id: ControllerId,
    /// The address hosts connect to, or the system's name for the adapter
    address: String,
    host: Option<Outlet>,
    capture: Option<HciCapture>,
    impairment: Option<Impairment>,
}

struct Client {
    outlet: Outlet,
    subscribed: bool,
}

/// Other packets get lost every time
fn seed() -> u64 {
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    time.map_or(1, |t| t.as_nanos() as u64)
}

fn listen(address: SocketAddr) -> Result<(TcpListener, SocketAddr), String> {
    let listener = TcpListener::bind(address).map_err(|e| format!("cannot listen on {address}: {e}"))?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    Ok((listener, address))
}

impl Emulator {
    pub fn start(args: Args) -> Result<Emulator, String> {
        let (sender, inputs): (Sender<Input>, _) = channel();
        let ticks = sender.clone();
        let ticker = Ticker::start(move || ticks.send(Input::Tick).is_ok());
        let mut link = Link::new();
        let mut ports = Vec::new();
        for c in args.controllers {
            let usual = Config::new(c.address);
            let config = Config {
                secure_connections: c.secure_connections,
                le: c.le,
                company: c.company.unwrap_or(usual.company),
                link_quality: c.link_quality.unwrap_or(usual.link_quality),
                sco: c.sco,
                sco_clock_ppm: c.sco_clock_ppm,
                first_answer_after: c.first_answer_after,
                ..usual
            };
            let id = link.add(config)?;
            let capture = c.capture.map(|path| {
                let capture = HciCapture::new();
                // The addresses and keys are the emulator's own inventions
                capture.set_keep(Keep { audio: true, private: true });
                capture.start(&path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                Ok::<_, String>(capture)
            });
            let capture = capture.transpose()?;
            let address = match c.place {
                Place::Tcp(address) => {
                    let (listener, address) = listen(address)?;
                    let sender = sender.clone();
                    std::thread::spawn(move || host::serve(&listener, id, &sender));
                    address.to_string()
                }
                Place::System => host::attach(id, &sender)?,
            };
            let impairment = (c.radio != Radio::default()).then(|| Impairment::new(c.radio, seed()));
            ports.push(Port { id, address, host: None, capture, impairment });
        }
        let control = match args.control {
            Some(address) => {
                let (listener, address) = listen(address)?;
                std::thread::spawn(move || control::serve(&listener, args.token.as_deref(), &sender));
                Some(address)
            }
            None => None,
        };
        let clients = BTreeMap::new();
        Ok(Emulator { link, ports, control, clients, inputs, ticker, began: Instant::now(), events: 0 })
    }

    pub fn ready_line(&self) -> String {
        let ports: String = self.ports.iter().map(|p| format!(" {}", p.address)).collect();
        let control = self.control.map(|c| format!(" control={c}")).unwrap_or_default();
        format!("READY{ports}{control}")
    }

    /// Until every thread that reads is gone, which is never: the process is
    /// ended from outside
    pub fn run(mut self) {
        loop {
            let bad = self.ports.iter().filter_map(|p| p.impairment.as_ref()?.next());
            let due = self.link.next_timeout().into_iter().chain(bad).min();
            let beat = self.link.carries_streams().then(|| self.began.elapsed() + HEARTBEAT);
            let wake = due.into_iter().chain(beat).min();
            let input = match wake {
                Some(at) => {
                    self.ticker.ask(self.began + at);
                    self.inputs.recv_timeout(at.saturating_sub(self.began.elapsed()))
                }
                None => self.inputs.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let now = self.began.elapsed();
            // Nothing ran in between: the machine was busy with something else
            if let Some(beat) = beat.filter(|&beat| now > beat + STALL) {
                self.link.stood_still(beat, now);
            }
            // What was due before it comes first
            self.link.advance(now);
            match input {
                Ok(input) => self.take(input),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.deliver();
        }
    }

    fn take(&mut self, input: Input) {
        match input {
            Input::HostArrived(id, outlet) => {
                self.ports[id.0].host = Some(outlet);
                self.link.connect_host(id);
                self.event("host_connected", json!({"controller": id.0}));
            }
            Input::FromHost(id, packet) => {
                if let Some(capture) = &self.ports[id.0].capture {
                    capture.log_packet(packet[0], false, &packet[1..]);
                }
                if let Some(impairment) = &mut self.ports[id.0].impairment {
                    impairment.see_sent(&packet);
                }
                if let Err(e) = self.link.from_host(id, &packet) {
                    // Voice for a controller without SCO, for example
                    self.event("host_error", json!({"controller": id.0, "error": e.to_string()}));
                }
            }
            Input::HostLeft(id, error) => {
                self.ports[id.0].host = None;
                self.link.disconnect_host(id);
                self.event("host_disconnected", json!({"controller": id.0, "error": error}));
            }
            Input::ClientArrived(client, outlet) => {
                self.clients.insert(client, Client { outlet, subscribed: false });
            }
            Input::ClientLeft(client) => _ = self.clients.remove(&client),
            Input::Tick => {}
            Input::Say(client, words) => self.say(client, &words),
            Input::Command(client, message) => {
                let result = match message.get("cmd").and_then(Value::as_str) {
                    Some(cmd @ ("subscribe" | "unsubscribe")) => {
                        let subscribed = cmd == "subscribe";
                        if let Some(client) = self.clients.get_mut(&client) {
                            client.subscribed = subscribed;
                        }
                        Ok(json!({"subscribed": subscribed}))
                    }
                    Some(cmd) => commands::run(&mut self.link, cmd, &message),
                    None => Err("no command (\"cmd\")".into()),
                };
                self.say(client, &control::reply(message.get("id"), result));
            }
        }
    }

    /// Hands out what the link has for the hosts and the clients
    fn deliver(&mut self) {
        let now = self.began.elapsed();
        for port in &mut self.ports {
            let ending = port.impairment.as_mut().and_then(|i| i.link_to_end(now));
            if let Some(peer) = ending {
                self.link.end_unnoticed_by(port.id, peer);
            }
        }
        for port in &mut self.ports {
            let packets: Vec<_> = match &mut port.impairment {
                Some(impairment) => {
                    let mut packets = impairment.released(now);
                    packets.extend(self.link.to_host(port.id).flat_map(|p| impairment.let_through(p, now)));
                    packets
                }
                None => self.link.to_host(port.id).collect(),
            };
            for packet in packets {
                if let Some(capture) = &port.capture {
                    capture.log_packet(packet[0], true, &packet[1..]);
                }
                if let Some(host) = &port.host {
                    host.send(packet);
                }
            }
        }
        let notes: Vec<_> = self.link.notes().collect();
        for note in notes {
            self.event(note.what.name(), commands::note(&note));
        }
    }

    fn say(&self, client: usize, words: &Value) {
        if let Some(client) = self.clients.get(&client) {
            client.outlet.send(control::line(words));
        }
    }

    fn event(&mut self, name: &str, mut fields: Value) {
        self.events += 1;
        fields["event"] = name.into();
        fields["seq"] = self.events.into();
        if fields.get("time").is_none() {
            fields["time"] = commands::seconds(self.link.now());
        }
        let line = control::line(&fields);
        for client in self.clients.values().filter(|c| c.subscribed) {
            client.outlet.send(line.clone());
        }
    }
}
