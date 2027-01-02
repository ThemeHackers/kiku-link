//! The commands of the peer: their arguments, and what they do step by step.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use bluecaster_emu_host::hci::error;
use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Address, Advertising, ChannelId, Failure, Link, OwnAddress, Reply, data};
use serde_json::{Map, Value, json};

use crate::arguments::{Arguments, parse_hex};
use crate::keys::InputState;
use crate::peer::{AddressKind, Peer, Role, hex, transport};
use crate::reports::{CONTROL_PSM, INTERRUPT_PSM};

/// What a command returns, or why it could not be done
pub type Outcome = Result<Value, String>;

const TEN_SECONDS: Duration = Duration::from_secs(10);
const PAIRING_TIMEOUT: Duration = Duration::from_secs(30);
/// Between two input reports
const GAP: Duration = Duration::from_millis(20);

pub struct Commands {
    pub runtime: Runtime<Peer>,
    /// The device under test, if the caller said which
    pub pc_address: Option<String>,
    /// The only directory files are received into and sent from
    pub files: PathBuf,
    pub trace: Option<PathBuf>,
    /// Stands in for the operating system on the shared adapter
    pub stand_in: bool,
}

/// A command with its arguments as `help` tells them, and what it does
struct Command {
    name: &'static str,
    arguments: &'static str,
    does: &'static str,
    turn: Turn,
    run: fn(&Commands, Arguments) -> Outcome,
}

/// When a command runs
#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// At once, beside all others
    Now,
    /// After the input commands before it
    Input,
    /// After the files before it
    File,
}

#[rustfmt::skip]
const COMMANDS: &[Command] = &[
    Command { name: "help", arguments: "", turn: Turn::Now, run: Commands::help,
        does: "The commands with their arguments" },
    Command { name: "state", arguments: "", turn: Turn::Now, run: Commands::state,
        does: "What runs, what is connected and what is held down" },
    Command { name: "log", arguments: "since=0, dir=null, kind=null, limit=null", turn: Turn::Now, run: Commands::log,
        does: "Everything sent, received and noticed after entry `since`" },
    Command { name: "received", arguments: "since=0", turn: Turn::Now, run: Commands::received,
        does: "Only what the peer received" },
    Command { name: "start_role", arguments: "role, le_address=\"public\"", turn: Turn::Now, run: Commands::start_role,
        does: "Becomes a keyboard and mouse, \"hid\" (classic) or \"hogp\" (LE), or a \"gamepad\" (classic) or \"le-gamepad\"" },
    Command { name: "stop_role", arguments: "role", turn: Turn::Now, run: Commands::stop_role,
        does: "Stops being one, and closes its channels or link" },
    Command { name: "crowd", arguments: "devices=200, seconds=5", turn: Turn::Now, run: Commands::crowd,
        does: "Advertises as that many LE devices in turn, as fast as it can, and tells with the event crowd_done" },
    Command { name: "set_scan", arguments: "connectable=null, discoverable=null", turn: Turn::Now, run: Commands::set_scan,
        does: "Takes classic connections, and can be found by an inquiry; nothing given: while a role or serve needs it" },
    Command { name: "connect", arguments: "address=null, encrypt=null, connect_timeout=20", turn: Turn::Now, run: Commands::connect,
        does: "Connects the classic device to a PC, as one that wakes up; pairs and encrypts first (encrypt=true: or fails)" },
    Command { name: "disconnect", arguments: "address=null, transport=null, may_be_gone=false", turn: Turn::Now, run: Commands::disconnect,
        does: "Closes the channels, then the link (default: every link); may_be_gone: no link left is no error" },
    Command { name: "drop", arguments: "address=null, transport=null, stay_away=false, reason=21", turn: Turn::Now, run: Commands::drop_link,
        does: "Ends the link at once with keys still held, as a device switched off" },
    Command { name: "enter_passkey", arguments: "passkey=null", turn: Turn::Now, run: Commands::enter_passkey,
        does: "Types the passkey the PC shows (null: none, the pairing fails)" },
    Command { name: "type", arguments: "text=null, keys=null, role=null, gap=0.02", turn: Turn::Input, run: Commands::type_keys,
        does: "Presses and releases each character of a text, or each key of a list" },
    Command { name: "key_down", arguments: "key, role=null", turn: Turn::Input, run: Commands::key_down,
        does: "Presses a key and holds it" },
    Command { name: "key_up", arguments: "key=null, role=null", turn: Turn::Input, run: Commands::key_up,
        does: "Releases a key (default: all of them)" },
    Command { name: "mouse_move", arguments: "dx=0, dy=0, steps=1, role=null, gap=0.02", turn: Turn::Input, run: Commands::mouse_move,
        does: "Moves the pointer, in one report or spread over several" },
    Command { name: "mouse_button", arguments: "button=\"left\", action=\"click\", role=null, gap=0.02", turn: Turn::Input, run: Commands::mouse_button,
        does: "A mouse button: click, down or up" },
    Command { name: "mouse_wheel", arguments: "delta, role=null", turn: Turn::Input, run: Commands::mouse_wheel,
        does: "Turns the wheel, positive away from the user" },
    Command { name: "consumer", arguments: "key, action=\"click\", role=null, gap=0.02", turn: Turn::Input, run: Commands::consumer,
        does: "A media key: volume_up, volume_down, mute or play_pause" },
    Command { name: "gamepad", arguments: "buttons=[], hat=null, left=[0, 0], right=[0, 0], triggers=[0, 0]", turn: Turn::Input, run: Commands::gamepad,
        does: "Everything a gamepad holds: buttons 1 to 16, hat 0 (up) to 7 clockwise, sticks -127 to 127, triggers 0 to 255" },
    Command { name: "report", arguments: "hex, role=null", turn: Turn::Input, run: Commands::report,
        does: "Sends an input report as given in hex, report ID first" },
    Command { name: "reports", arguments: "reports, role=null, gap=0.1", turn: Turn::Input, run: Commands::reports,
        does: "Sends a list of such reports; stops if the link goes down" },
    Command { name: "early_report", arguments: "hex=null", turn: Turn::Now, run: Commands::early_report,
        does: "A report the LE keyboard sends as soon as a later link is encrypted" },
    Command { name: "serve", arguments: "dir=\"received\", max_size=67108864, max_packet=8192", turn: Turn::Now, run: Commands::serve,
        does: "Receives files (Object Push) into a directory below --files" },
    Command { name: "stop_serve", arguments: "", turn: Turn::Now, run: Commands::stop_serve,
        does: "Takes no more files" },
    Command { name: "files", arguments: "", turn: Turn::Now, run: Commands::received_files,
        does: "The files received since the last serve, with size and SHA-256" },
    Command { name: "push", arguments: "address=null, name=null, path=null, text=null, base64=null, size=null, type=null, \
        abort_after=null, max_packet=8192, encrypt=true, channel=null, connect_timeout=20", turn: Turn::File, run: Commands::push,
        does: "Sends a file (Object Push): one below --files, a text, or made-up data" },
    Command { name: "scan", arguments: "seconds=3, legacy=false", turn: Turn::Now, run: Commands::scan,
        does: "Lists the LE devices that advertise" },
    Command { name: "set_resolving", arguments: "on", turn: Turn::Now, run: Commands::set_resolving,
        does: "Has the controller recognize paired LE devices that change their address, or not (then the peer does)" },
    Command { name: "inquire", arguments: "seconds=5", turn: Turn::Now, run: Commands::inquire,
        does: "Lists the classic devices that answer an inquiry" },
    Command { name: "open_classic_hid", arguments: "address, connect_timeout=20", turn: Turn::Now, run: Commands::open_classic_hid,
        does: "Connects to a classic keyboard or mouse, pairs, and opens its HID channels" },
    Command { name: "le_connect", arguments: "address, accept_list=false, address_type=\"public\", connect_timeout=20", turn: Turn::Now, run: Commands::le_connect,
        does: "Connects to an LE device, directly or, as a PC waits for a paired one, through the accept list" },
    Command { name: "pair", arguments: "address, pair_timeout=30", turn: Turn::Now, run: Commands::pair,
        does: "Pairs with an LE device, and encrypts the link" },
    Command { name: "encrypt", arguments: "address", turn: Turn::Now, run: Commands::encrypt,
        does: "Encrypts the link to an LE device paired before" },
    Command { name: "open_hid", arguments: "address", turn: Turn::Now, run: Commands::open_hid,
        does: "Reads the HID service of an LE device and turns on its reports" },
    Command { name: "set_lights", arguments: "address, lights", turn: Turn::Now, run: Commands::set_lights,
        does: "Sets the lights of a keyboard, for example [\"caps_lock\"]" },
    Command { name: "services", arguments: "address", turn: Turn::Now, run: Commands::services,
        does: "The GATT services the other side of an LE link offers" },
    Command { name: "hci", arguments: "hex, answer_timeout=2", turn: Turn::Now, run: Commands::hci,
        does: "Sends an HCI command as given in hex (opcode first) to the virtual controller" },
    Command { name: "broker", arguments: "since=0, source=null, opcode=null, limit=null, count_only=false", turn: Turn::Now, run: Commands::broker,
        does: "What BlueCaster's broker did with each packet (needs --broker-trace)" },
    Command { name: "broker_wait", arguments: "to=null, event=null, opcode=null, status=null, count=1, seconds=10", turn: Turn::Now, run: Commands::broker_wait,
        does: "Waits until that many such packets went from the broker to \"windows\", \"bluecaster\" or the \"controller\"" },
    Command { name: "voice_take", arguments: "on=true, tone=1000", turn: Turn::Now, run: Commands::voice_take,
        does: "Takes voice links other devices open, and sends them a tone" },
    Command { name: "voice_open", arguments: "address=null, tone=1000, connect_timeout=20", turn: Turn::Now, run: Commands::voice_open,
        does: "Opens a voice link and sends a tone; connects to the classic device and pairs first if needed" },
    Command { name: "voice_close", arguments: "", turn: Turn::Now, run: Commands::voice_close,
        does: "Ends the voice link; the classic link stays" },
    Command { name: "voice_listen", arguments: "tone=1000, seconds=3", turn: Turn::Now, run: Commands::voice_listen,
        does: "Listens to the voice link that long and tells whether this tone came in" },
];

type Job = Box<dyn FnOnce() + Send>;

/// Runs commands beside each other, but input after input and file after
/// file, in the order they came
pub struct Runner {
    commands: Arc<Commands>,
    input: Sender<Job>,
    files: Sender<Job>,
    finished: Sender<()>,
}

fn worker() -> Sender<Job> {
    let (sender, jobs) = channel::<Job>();
    std::thread::spawn(move || jobs.into_iter().for_each(|job| job()));
    sender
}

impl Runner {
    /// `finished` is told once the command `quit` came
    pub fn new(commands: Commands, finished: Sender<()>) -> Runner {
        Runner { commands: Arc::new(commands), input: worker(), files: worker(), finished }
    }

    /// `answer` gets the outcome, later and on another thread
    pub fn run(&self, name: &str, arguments: Map<String, Value>, answer: impl FnOnce(Outcome) + Send + 'static) {
        if name == "quit" {
            answer(Ok(json!({})));
            let _ = self.finished.send(());
            return;
        }
        let Some(command) = COMMANDS.iter().find(|c| c.name == name) else {
            answer(Err(format!("no command {name:?} (try \"help\")")));
            return;
        };
        let commands = self.commands.clone();
        let job: Job = Box::new(move || answer((command.run)(&commands, Arguments::new(arguments))));
        let _ = match command.turn {
            Turn::Input => self.input.send(job),
            Turn::File => self.files.send(job),
            Turn::Now => {
                std::thread::spawn(job);
                Ok(())
            }
        };
    }
}

impl Commands {
    fn help(&self, a: Arguments) -> Outcome {
        a.end()?;
        let quit = ("quit", json!({"arguments": "()", "does": "Ends the peer"}));
        let all = COMMANDS.iter().map(|c| (c.name, json!({"arguments": format!("({})", c.arguments), "does": c.does})));
        Ok(all.chain([quit]).map(|(name, about)| (name.to_string(), about)).collect::<Map<String, Value>>().into())
    }

    fn state(&self, a: Arguments) -> Outcome {
        a.end()?;
        Ok(self.runtime.with(|peer, host| {
            let roles: Map<String, Value> = Role::ALL
                .into_iter()
                .map(|role| {
                    let (active, ready) = (peer.is_active(role), peer.is_ready(role));
                    let held = if active || !role.is_gamepad() { peer.input(role).held() } else { json!({}) };
                    (role.name().to_string(), json!({"active": active, "ready": ready, "held": held}))
                })
                .collect();
            let links: Vec<Value> = host
                .links()
                .map(|l| json!({"address": l.address.to_string(), "transport": transport(l), "encrypted": l.encrypted}))
                .collect();
            json!({
                "address": host.address().to_string(),
                "pc_address": self.pc_address,
                "roles": roles,
                "links": links,
                "voice": peer.voice.json(),
                "serving": peer.serving.as_ref().map(|s| s.json()),
                "files": peer.inbox.as_ref().map_or(0, |i| i.files.len()),
                "private_address": peer.le.next_private.to_string(),
                "last_seq": peer.record.last(),
            })
        }))
    }

    fn log(&self, mut a: Arguments) -> Outcome {
        let since = a.count("since")?.unwrap_or(0);
        let (direction, kind, limit) = (a.text("dir")?, a.text("kind")?, a.count("limit")?);
        a.end()?;
        Ok(self.entries(since, direction.as_deref(), kind.as_deref(), limit))
    }

    fn received(&self, mut a: Arguments) -> Outcome {
        let since = a.count("since")?.unwrap_or(0);
        a.end()?;
        Ok(self.entries(since, Some("received"), None, None))
    }

    fn entries(&self, since: usize, direction: Option<&str>, kind: Option<&str>, limit: Option<usize>) -> Value {
        self.runtime.with(|peer, _| {
            let entries = peer.record.select(since as u64, direction, kind, limit);
            json!({"entries": entries, "last_seq": peer.record.last()})
        })
    }

    // --- Roles and links

    fn start_role(&self, mut a: Arguments) -> Outcome {
        let role = Role::parse(&Arguments::required(a.text("role"), "role")?)?;
        let kind = AddressKind::parse(a.text("le_address")?.as_deref().unwrap_or("public"))?;
        a.end()?;
        let address = self.runtime.with(|peer, host| peer.start(host, role, kind))?;
        Ok(json!({"role": role.name(), "address": address.to_string()}))
    }

    fn stop_role(&self, mut a: Arguments) -> Outcome {
        let role = Role::parse(&Arguments::required(a.text("role"), "role")?)?;
        a.end()?;
        if self.runtime.with(|peer, _| peer.is_active(role)) {
            if !role.is_le() {
                self.close_hid_channels();
            }
            let link = self.runtime.with(|peer, host| {
                peer.stop(host, role);
                peer.le.link.filter(|_| role.is_le())
            });
            if let Some(link) = link {
                let _ = self.runtime.ask(TEN_SECONDS, |host| host.close_link(link));
            }
        }
        Ok(json!({"role": role.name()}))
    }

    fn crowd(&self, mut a: Arguments) -> Outcome {
        let devices = a.count("devices")?.unwrap_or(200);
        let seconds = a.seconds("seconds")?.unwrap_or(Duration::from_secs(5));
        a.end()?;
        let count = u32::try_from(devices).ok().filter(|n| *n > 0).ok_or("devices must be 1 or more")?;
        let member = move |n: u32| {
            let [a, b, c, d] = (n % count).to_be_bytes();
            Address::random([0xC1, 0, a, b, c, d])
        };
        self.runtime.with(|peer, host| {
            if let Some(role) = Role::ALL.into_iter().find(|r| r.is_le() && peer.is_active(*r)) {
                return Err(format!("stop the role {} first", role.name()));
            }
            if std::mem::replace(&mut peer.crowd, true) {
                return Err("wait for the event crowd_done first".into());
            }
            // Sets up what all of them say
            host.stop_advertising();
            let data = data::field(data::FLAGS, &[6]);
            let own = OwnAddress::Chosen(member(0));
            host.start_advertising(&Advertising { own, data, scan_response: Vec::new() });
            host.stop_advertising();
            Ok(())
        })?;
        let runtime = self.runtime.clone();
        std::thread::spawn(move || {
            let until = Instant::now() + seconds;
            let (mut sent, mut error) = (0_u32, None);
            while error.is_none() && Instant::now() < until {
                match runtime.ask(TEN_SECONDS, |host| host.advertise_once(member(sent))) {
                    Ok(_) => sent += 1,
                    Err(e) => error = Some(e.to_string()),
                }
            }
            runtime.with(|peer, _| {
                peer.crowd = false;
                let mut fields = json!({"devices": devices, "advertisements": sent});
                if let Some(error) = error {
                    fields["error"] = error.into();
                }
                peer.event("crowd_done", fields);
            });
        });
        Ok(json!({"devices": devices}))
    }

    fn set_scan(&self, mut a: Arguments) -> Outcome {
        let (connectable, discoverable) = (a.flag("connectable")?, a.flag("discoverable")?);
        a.end()?;
        if connectable.is_some() != discoverable.is_some() {
            return Err("give both, or none".into());
        }
        let ((connectable, discoverable), ticket) = self.runtime.with(|peer, host| {
            peer.scans = connectable.zip(discoverable);
            peer.tell_services(host);
            let (connectable, discoverable) = peer.visibility();
            ((connectable, discoverable), host.set_scan_and_tell(connectable, discoverable))
        });
        // Whoever is told next to connect must find it so
        self.runtime.wait(ticket, Duration::from_secs(5)).map_err(|e| format!("the scans were not set ({e})"))?;
        Ok(json!({"connectable": connectable, "discoverable": discoverable}))
    }

    /// In the order of the HID profile. What does not close goes down with
    /// the link.
    fn close_hid_channels(&self) {
        let (interrupt, control) = self.runtime.with(|peer, _| (peer.classic.interrupt, peer.classic.control));
        for channel in [interrupt, control].into_iter().flatten() {
            let _ = self.runtime.ask(Duration::from_secs(5), |host| host.close_channel(channel));
        }
    }

    /// The BR/EDR link to a device, and whether it is a new one. A device
    /// that does not answer yet is paged again until the time is over.
    pub fn connect_classic(&self, address: Option<&str>, timeout: Duration) -> Result<(u16, bool), String> {
        let address = address.or(self.pc_address.as_deref()).ok_or("the address of the other device is needed")?;
        let target: Address = address.parse()?;
        let existing =
            self.runtime.with(|_, host| host.links().find(|l| !l.le && l.address == target).map(|l| l.handle));
        if let Some(link) = existing {
            return Ok((link, false));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.runtime.ask(left, |host| host.connect(target)) {
                Ok(Reply::Link(link)) => return Ok((link, true)),
                Err(Failure::Status(error::PAGE_TIMEOUT)) if Instant::now() < deadline => {}
                Err(Failure::TimedOut) => {
                    self.runtime.with(|_, host| host.cancel_connect(target));
                    return Err(format!("no connection to {address} (no answer in {} s)", timeout.as_secs_f64()));
                }
                Err(e) => return Err(format!("no connection to {address} ({e})")),
                Ok(_) => return Err(format!("no connection to {address}")),
            }
        }
    }

    pub fn is_encrypted(&self, link: u16) -> bool {
        self.runtime.with(|_, host| host.link(link).is_some_and(|l| l.encrypted))
    }

    /// Pairs, or uses the key of before, and encrypts a BR/EDR link
    pub fn secure(&self, link: u16) -> Result<(), Failure> {
        if !self.is_encrypted(link) {
            self.runtime.ask(PAIRING_TIMEOUT, |host| host.authenticate(link))?;
            self.runtime.ask(TEN_SECONDS, |host| host.encrypt(link))?;
        }
        Ok(())
    }

    pub fn open_channel(&self, link: u16, psm: u16, name: &str) -> Result<ChannelId, String> {
        self.open_channel_and(link, psm, name, |_, _| {})
    }

    /// Opens a HID channel. `known` is told of it before any data comes in.
    pub fn open_channel_and(
        &self,
        link: u16,
        psm: u16,
        name: &str,
        known: impl FnOnce(&mut Peer, ChannelId),
    ) -> Result<ChannelId, String> {
        let ticket = self.runtime.with(|_, host| host.open_channel(link, psm));
        let mut known = Some(known);
        let result = self.runtime.wait_until(TEN_SECONDS, |peer, host| {
            let result = host.result(ticket)?;
            if let (Ok(Reply::Channel(channel)), Some(known)) = (&result, known.take()) {
                known(peer, *channel);
            }
            Some(result)
        });
        match result {
            Some(Ok(Reply::Channel(channel))) => Ok(channel),
            Some(Err(Failure::LinkDown)) => Err(format!("the {name} channel failed: the link went down")),
            Some(Err(e)) => Err(format!("the {name} channel was refused ({e})")),
            Some(Ok(_)) | None => {
                self.runtime.with(|_, host| host.forget(ticket));
                Err(format!("the {name} channel was not opened in 10 s"))
            }
        }
    }

    fn connect(&self, mut a: Arguments) -> Outcome {
        let address = a.text("address")?;
        let encrypt = a.flag("encrypt")?;
        let timeout = a.seconds("connect_timeout")?.unwrap_or(Duration::from_secs(20));
        a.end()?;
        if self.runtime.with(|peer, _| peer.classic.active.is_none()) {
            return Err("start the role \"hid\" first (an LE keyboard waits for the PC to connect)".into());
        }
        let (link, _) = self.connect_classic(address.as_deref(), timeout)?;
        // A device must have encrypted the link before it opens a channel (Core
        // Vol 3 Part C, 5.2.2.2). Unless told to insist, it goes on without:
        // how the PC refuses the channel then is the answer
        if encrypt != Some(false)
            && let Err(e) = self.secure(link)
            && encrypt == Some(true)
        {
            return Err(format!("pairing failed ({e})"));
        }
        for (psm, name) in [(CONTROL_PSM, "control"), (INTERRUPT_PSM, "interrupt")] {
            let open = self.runtime.with(|peer, _| {
                let channel = if psm == CONTROL_PSM { peer.classic.control } else { peer.classic.interrupt };
                channel.is_some()
            });
            if !open {
                self.open_channel_and(link, psm, name, |peer, channel| {
                    peer.hid_channel_opened(link, channel, psm);
                })?;
            }
        }
        let address = self.runtime.with(|_, host| host.link(link)).ok_or("the link went down")?.address;
        Ok(json!({"address": address.to_string()}))
    }

    fn links(&self, a: &mut Arguments) -> Result<Vec<Link>, String> {
        let (address, wanted) = (a.text("address")?, a.text("transport")?);
        let fits = |l: &&Link| {
            address.as_ref().is_none_or(|a| *a == l.address.to_string())
                && wanted.as_ref().is_none_or(|t| t == transport(l))
        };
        let links: Vec<Link> = self.runtime.with(|_, host| host.links().filter(fits).copied().collect());
        if links.is_empty() { Err("no such link".into()) } else { Ok(links) }
    }

    fn disconnect(&self, mut a: Arguments) -> Outcome {
        let may_be_gone = a.flag("may_be_gone")?.unwrap_or(false);
        let links = match self.links(&mut a) {
            Err(_) if may_be_gone && self.runtime.with(|_, host| host.links().next().is_none()) => Vec::new(),
            links => links?,
        };
        a.end()?;
        for link in &links {
            if self.runtime.with(|peer, _| peer.classic.link == Some(link.handle)) {
                self.close_hid_channels();
            }
            let _ = self.runtime.ask(Duration::from_secs(5), |host| host.close_link(link.handle));
        }
        Ok(json!({"links": links.len()}))
    }

    fn drop_link(&self, mut a: Arguments) -> Outcome {
        let links = self.links(&mut a)?;
        let stay_away = a.flag("stay_away")?.unwrap_or(false);
        let reason = a.count("reason")?.map_or(Ok(error::REMOTE_POWER_OFF), u8::try_from);
        let reason = reason.map_err(|_| "reason must be an HCI error code")?;
        a.end()?;
        if stay_away {
            self.runtime.with(|peer, host| {
                peer.stay_away = true;
                peer.update_visibility(host);
            });
        }
        for link in &links {
            let _ = self.runtime.ask(Duration::from_secs(5), |host| host.disconnect(link.handle, reason));
        }
        Ok(json!({"links": links.len()}))
    }

    fn enter_passkey(&self, mut a: Arguments) -> Outcome {
        let passkey = match a.value("passkey") {
            None => None,
            Some(value) => {
                let digits = value.as_str().filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_digit()));
                Some(digits.and_then(|d| d.parse().ok()).ok_or("passkey must be a text of six digits")?)
            }
        };
        a.end()?;
        // Only the link that asked for one takes it
        self.runtime.with(|_, host| {
            for link in host.links().map(|l| l.handle).collect::<Vec<u16>>() {
                host.enter_passkey(link, passkey);
            }
        });
        Ok(json!({}))
    }

    fn early_report(&self, mut a: Arguments) -> Outcome {
        let report = a.text("hex")?.map(|text| parse_hex(&text)).transpose()?;
        a.end()?;
        self.runtime.with(|peer, _| peer.le.early_report = report);
        Ok(json!({}))
    }

    // --- Input

    /// The role that is meant: the one given, or the only one that could be
    fn input_role(&self, role: Option<String>) -> Result<Role, String> {
        if let Some(name) = role {
            return Role::parse(&name);
        }
        self.runtime.with(|peer, _| {
            let active: Vec<Role> = Role::ALL.into_iter().filter(|r| peer.is_active(*r)).collect();
            let ready: Vec<Role> = active.iter().copied().filter(|r| peer.is_ready(*r)).collect();
            match (active.as_slice(), ready.as_slice()) {
                (_, [role]) | ([role], []) => Ok(*role),
                ([], _) => Err("no role is started".into()),
                _ => Err("say which role: \"hid\" or \"hogp\"".into()),
            }
        })
    }

    /// Sends the reports of an action, one every `gap`
    fn input(
        &self,
        role: Option<String>,
        gap: Duration,
        make: impl FnOnce(&mut InputState) -> Result<Vec<Vec<u8>>, String>,
    ) -> Outcome {
        let role = self.input_role(role)?;
        let reports = self.runtime.with(|peer, _| {
            if !peer.is_ready(role) {
                return Err(format!("{} is not ready: no PC listens to its reports yet", role.name()));
            }
            make(peer.input(role))
        })?;
        let sent = self.send(role, &reports, gap)?;
        if sent < reports.len() {
            return Err(format!("the link went down after {sent} of {} reports", reports.len()));
        }
        Ok(json!({"role": role.name(), "reports": reports.iter().map(|r| hex(r)).collect::<Vec<String>>()}))
    }

    /// Returns how many went out before the link went down
    fn send(&self, role: Role, reports: &[Vec<u8>], gap: Duration) -> Result<usize, String> {
        for (n, report) in reports.iter().enumerate() {
            let sent = self.runtime.with(|peer, host| {
                if peer.is_ready(role) { peer.send_report(host, role, report).map(|()| true) } else { Ok(false) }
            })?;
            if !sent {
                return Ok(n);
            }
            std::thread::sleep(gap);
        }
        Ok(reports.len())
    }

    fn type_keys(&self, mut a: Arguments) -> Outcome {
        let (text, keys, role) = (a.text("text")?, a.list("keys")?, a.text("role")?);
        let gap = a.seconds("gap")?.unwrap_or(GAP);
        a.end()?;
        self.input(role, gap, |input| match (text, keys) {
            (Some(text), None) => input.type_text(&text),
            (None, Some(keys)) => input.type_keys(&keys),
            _ => Err("give either text or keys".into()),
        })
    }

    fn key_down(&self, mut a: Arguments) -> Outcome {
        let (key, role) = (a.value("key").ok_or("the argument \"key\" is missing")?, a.text("role")?);
        a.end()?;
        self.input(role, Duration::ZERO, |input| input.key_down(&key))
    }

    fn key_up(&self, mut a: Arguments) -> Outcome {
        let (key, role) = (a.value("key"), a.text("role")?);
        a.end()?;
        self.input(role, Duration::ZERO, |input| input.key_up(key.as_ref()))
    }

    fn mouse_move(&self, mut a: Arguments) -> Outcome {
        let (dx, dy) = (a.whole("dx")?.unwrap_or(0), a.whole("dy")?.unwrap_or(0));
        let (steps, role) = (a.whole("steps")?.unwrap_or(1), a.text("role")?);
        let gap = a.seconds("gap")?.unwrap_or(GAP);
        a.end()?;
        self.input(role, gap, |input| input.move_by(dx, dy, steps))
    }

    fn mouse_button(&self, mut a: Arguments) -> Outcome {
        let (button, action, role) = (a.text("button")?, a.text("action")?, a.text("role")?);
        let gap = a.seconds("gap")?.unwrap_or(GAP);
        a.end()?;
        let (button, action) = (button.as_deref().unwrap_or("left"), action.as_deref().unwrap_or("click"));
        self.input(role, gap, |input| input.button(button, action))
    }

    fn mouse_wheel(&self, mut a: Arguments) -> Outcome {
        let (delta, role) = (Arguments::required(a.whole("delta"), "delta")?, a.text("role")?);
        a.end()?;
        self.input(role, Duration::ZERO, |input| input.wheel(delta))
    }

    fn consumer(&self, mut a: Arguments) -> Outcome {
        let key = Arguments::required(a.text("key"), "key")?;
        let (action, role) = (a.text("action")?, a.text("role")?);
        let gap = a.seconds("gap")?.unwrap_or(GAP);
        a.end()?;
        self.input(role, gap, |input| input.media_key(&key, action.as_deref().unwrap_or("click")))
    }

    fn gamepad(&self, mut a: Arguments) -> Outcome {
        let wrong = |name: &str, what: &str| format!("{name} must be {what}");
        let mut buttons = 0_u16;
        for button in a.list("buttons")?.unwrap_or_default() {
            let number = button.as_u64().filter(|n| (1..=16).contains(n));
            buttons |= 1 << (number.ok_or_else(|| wrong("buttons", "a list of numbers from 1 to 16"))? - 1);
        }
        const NO_DIRECTION: usize = 8;
        let hat = a.count("hat")?.unwrap_or(NO_DIRECTION);
        if hat > NO_DIRECTION {
            return Err(wrong("hat", "from 0 to 7"));
        }
        let mut pair = |name: &str, least: i64, most: i64| {
            let values = a.list(name)?.unwrap_or_else(|| vec![json!(0), json!(0)]);
            let values: Option<Vec<u8>> =
                values.iter().map(|v| v.as_i64().filter(|n| (least..=most).contains(n)).map(|n| n as u8)).collect();
            values.filter(|v| v.len() == 2).ok_or_else(|| wrong(name, &format!("two numbers from {least} to {most}")))
        };
        let (left, right, triggers) = (pair("left", -127, 127)?, pair("right", -127, 127)?, pair("triggers", 0, 255)?);
        a.end()?;
        let [low, high] = buttons.to_le_bytes();
        let report = [&[4, low, high, hat as u8][..], &left, &right, &triggers].concat();
        let le = self.runtime.with(|peer, _| peer.is_active(Role::LeGamepad));
        let role = if le { Role::LeGamepad } else { Role::Gamepad };
        self.input(Some(role.name().into()), Duration::ZERO, |_| Ok(vec![report]))
    }

    fn report(&self, mut a: Arguments) -> Outcome {
        let report = parse_hex(&Arguments::required(a.text("hex"), "hex")?)?;
        let role = a.text("role")?;
        a.end()?;
        if report.is_empty() {
            return Err("the report is empty".into());
        }
        self.input(role, Duration::ZERO, |_| Ok(vec![report]))
    }

    /// A link that goes down on the way is no error here: how many reports
    /// went out is the result
    fn reports(&self, mut a: Arguments) -> Outcome {
        let reports = Arguments::required(a.list("reports"), "reports")?;
        let role = a.text("role")?;
        let gap = a.seconds("gap")?.unwrap_or(Duration::from_millis(100));
        a.end()?;
        let read = |r: &Value| {
            parse_hex(r.as_str().unwrap_or("?"))
                .and_then(|r| if r.is_empty() { Err("a report is empty".into()) } else { Ok(r) })
        };
        let reports: Vec<Vec<u8>> = reports.iter().map(read).collect::<Result<_, String>>()?;
        let sent = self.send(self.input_role(role)?, &reports, gap)?;
        Ok(json!({"sent": sent, "of": reports.len()}))
    }
}
