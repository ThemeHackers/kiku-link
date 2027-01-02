//! Runs the loader of an adapter's chip: carries out what it asks for, and
//! tells it what the adapter answers.
//!
//! Some chips leave USB once their firmware starts, and come back as a new
//! device. The adapter is opened again then, and the loader starts over: it
//! asks the chip first, and sends nothing to one whose firmware runs.

use std::collections::VecDeque;
use std::io::{self, ErrorKind};
use std::time::{Duration, Instant};

use bt_chips::bringup::{Action, ChipLoader, ControlRequest, HciEvent, LoadError, Outcome, hci_command, parse_event};

/// An adapter that is open. An error of the kind [`GONE`] means that it left
/// USB.
pub trait Adapter {
    /// Vendor and product
    fn id(&self) -> (u16, u16);
    /// On the control pipe
    fn command(&mut self, command: &[u8]) -> io::Result<()>;
    /// On the bulk pipe
    fn data(&mut self, data: &[u8]) -> io::Result<()>;
    fn control(&mut self, request: &ControlRequest) -> io::Result<Vec<u8>>;
    /// The next event, without its H4 type. None: none in time
    fn event(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>>;
    /// The bulk pipe carries events, too, while the chip runs its bootloader
    fn set_bootloader(&mut self, on: bool);
}

pub const GONE: ErrorKind = ErrorKind::NotConnected;

/// Where the adapter is
pub trait Bus {
    type Adapter: Adapter;
    /// Opens the adapter; after the first time, the same one again
    fn open(&mut self) -> io::Result<Self::Adapter>;
}

/// What an adapter needs before the host can use it
pub enum Need {
    Nothing,
    Loader(Box<dyn ChipLoader>),
    /// Firmware that nothing here can load; the chip's name
    NoLoader(&'static str),
}

#[derive(Debug, Clone, Copy)]
pub struct Waits {
    /// For a loader, beyond all of its own timers
    pub load: Duration,
    /// For an adapter that left USB
    pub back: Duration,
    /// For the word that it left, after something failed
    pub leave: Duration,
    /// For the answer to the first command after a download
    pub answer: Duration,
}

impl Default for Waits {
    fn default() -> Waits {
        Waits {
            load: Duration::from_secs(60),
            back: Duration::from_secs(15),
            leave: Duration::from_millis(500),
            answer: Duration::from_secs(2),
        }
    }
}

/// How often an adapter may leave USB: once for its firmware, and once more
/// if it was not quite there when it was opened again
const RETURNS: usize = 2;
const LOOK_AGAIN: Duration = Duration::from_millis(200);
const READ_LOCAL_VERSION: u16 = 0x1001;

enum Stop {
    Gone,
    Failed(String),
}

impl Stop {
    /// Of a transfer that failed
    fn of(e: &io::Error) -> Stop {
        if e.kind() == GONE {
            Stop::Gone
        } else {
            Stop::Failed(format!("could not send the firmware to the adapter: {e}"))
        }
    }
}

/// Opens the adapter and loads its firmware, if it needs any
pub fn bring_up<B: Bus>(
    bus: &mut B,
    need: &mut dyn FnMut((u16, u16)) -> Need,
    waits: Waits,
    tell: &mut dyn FnMut(&str),
) -> Result<B::Adapter, String> {
    let mut adapter = bus.open().map_err(|e| e.to_string())?;
    for _ in 0..=RETURNS {
        let mut loader = match need(adapter.id()) {
            Need::Nothing => return Ok(adapter),
            Need::NoLoader(chip) => {
                tell(&format!("cannot load firmware for this adapter ({chip}), so it may not work"));
                return Ok(adapter);
            }
            Need::Loader(loader) => loader,
        };
        match load(&mut *loader, &mut adapter, waits, tell) {
            Ok(()) => return Ok(adapter),
            // A transfer that fails as the adapter leaves need not say so
            Err(Stop::Failed(why)) if !leaves(&mut adapter, waits.leave) => return Err(why),
            Err(Stop::Failed(_)) => {}
            Err(Stop::Gone) => {}
        }
        tell("the adapter disconnected from USB, waiting for it to reconnect");
        // Nothing may hold the old one any more
        drop(adapter);
        adapter = back(bus, waits.back)?;
    }
    Err("the adapter keeps disconnecting from USB while its firmware is loading".into())
}

/// Whether the adapter turns out to be gone
fn leaves(adapter: &mut impl Adapter, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        match adapter.event(deadline.saturating_duration_since(Instant::now())) {
            Ok(Some(_)) if Instant::now() < deadline => {}
            Ok(_) => return false,
            Err(e) => return e.kind() == GONE,
        }
    }
}

/// Waits for the adapter that left. For a moment the system may still list
/// the old one, which does not open.
fn back<B: Bus>(bus: &mut B, limit: Duration) -> Result<B::Adapter, String> {
    let deadline = Instant::now() + limit;
    loop {
        std::thread::sleep(LOOK_AGAIN.min(limit));
        match bus.open() {
            Ok(adapter) => return Ok(adapter),
            Err(e) if Instant::now() >= deadline => {
                return Err(format!(
                    "the adapter disconnected from USB while its firmware was loading and could not be reopened: {e}"
                ));
            }
            Err(_) => {}
        }
    }
}

fn load(
    loader: &mut dyn ChipLoader,
    adapter: &mut impl Adapter,
    waits: Waits,
    tell: &mut dyn FnMut(&str),
) -> Result<(), Stop> {
    let vendor = loader.vendor();
    let mut step = "";
    match run(loader, adapter, waits.load, &mut step, tell)? {
        Ok(Outcome::AlreadyRunning) => tell(&format!("{vendor} firmware: already running")),
        Ok(Outcome::Loaded { firmware, .. }) => {
            tell(&format!("{vendor} firmware: {firmware} loaded"));
            // One that is about to leave USB does it now, not under the host
            settle(adapter, waits.answer)?;
        }
        Ok(Outcome::Rom | Outcome::Probed) => {
            tell(&format!("{vendor} firmware: not loaded, the chip uses its built-in firmware"))
        }
        Err(e) => return Err(Stop::Failed(why(loader, step, &e))),
    }
    Ok(())
}

/// Runs a loader to its end; `step`: the last one it had
fn run(
    loader: &mut dyn ChipLoader,
    adapter: &mut impl Adapter,
    limit: Duration,
    step: &mut &'static str,
    tell: &mut dyn FnMut(&str),
) -> Result<Result<Outcome, LoadError>, Stop> {
    let limit = Instant::now() + limit;
    let mut actions: VecDeque<Action> = loader.start().into();
    // Runs once everything before it is done
    let mut timer: Option<Instant> = None;
    loop {
        let current = loader.step();
        if !current.is_empty() && current != *step {
            tell(&format!("{} firmware: {current}", loader.vendor()));
            *step = current;
        }
        let now = Instant::now();
        if now >= limit {
            return Ok(Err(LoadError::Host("timed out while loading the firmware")));
        }
        let Some(action) = actions.pop_front() else {
            if timer.is_some_and(|at| at <= now) {
                timer = None;
                actions.extend(loader.on_timeout());
                continue;
            }
            let until = timer.map_or(limit, |at| at.min(limit));
            if let Some(event) = adapter.event(until - now).map_err(|e| Stop::of(&e))? {
                actions.extend(loader.on_event(&event));
            }
            continue;
        };
        match action {
            Action::Command(command) => adapter.command(&command).map_err(|e| Stop::of(&e))?,
            Action::BulkCommand(data) => adapter.data(&data).map_err(|e| Stop::of(&e))?,
            Action::Bootloader(on) => adapter.set_bootloader(on),
            Action::Timer(ms) => timer = Some(Instant::now() + Duration::from_millis(ms.into())),
            Action::UsbControl(request) => {
                let result = match adapter.control(&request) {
                    Err(e) if e.kind() == GONE => return Err(Stop::Gone),
                    result => result.map_err(|e| e.to_string()),
                };
                // Before what it had asked for already
                for action in loader.on_control(result).into_iter().rev() {
                    actions.push_front(action);
                }
            }
            Action::Done(result) => return Ok(result),
        }
    }
}

/// Asks the firmware for its version. No answer is no error: the host asks
/// again, and tells.
fn settle(adapter: &mut impl Adapter, limit: Duration) -> Result<(), Stop> {
    let of = |e: &io::Error| if e.kind() == GONE { Err(Stop::Gone) } else { Ok(()) };
    if let Err(e) = adapter.command(&hci_command(READ_LOCAL_VERSION, &[])) {
        return of(&e);
    }
    let deadline = Instant::now() + limit;
    loop {
        match adapter.event(deadline.saturating_duration_since(Instant::now())) {
            Ok(Some(event)) => {
                let answer = parse_event(&event);
                if matches!(answer, HciEvent::Complete { opcode: READ_LOCAL_VERSION, .. }) {
                    return Ok(());
                }
            }
            Ok(None) => return Ok(()),
            Err(e) => return of(&e),
        }
    }
}

fn why(loader: &dyn ChipLoader, step: &str, error: &LoadError) -> String {
    let vendor = loader.vendor();
    match error {
        LoadError::MissingFile(file) => {
            let files = loader.missing_file_hint(file);
            format!("{vendor} firmware: {file} is missing. Put {files} in the firmware folder (--firmware-dir)")
        }
        e if step.is_empty() => format!("{vendor} firmware: {e}"),
        e => format!("{vendor} firmware, step \"{step}\": {e}"),
    }
}
