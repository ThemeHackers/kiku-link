//! LE Audio: streams to devices, broadcasts and the profiles around them.
//!
//! All of it runs on a thread of its own, which owns [`core::LeCore`] and is
//! told everything as an [`Input`]: what the stack tells, the ends of GATT
//! operations, and the calls of the core (`roles.rs`). It never waits for
//! the stack. The modules here are bt-host's, on this stack:
//!
//! | File | What |
//! |:--|:--|
//! | `core.rs` | the devices, the setup of a link, timers |
//! | `io.rs`, `pacing.rs` | what is asked of the stack |
//! | `gatt_client.rs`, `server.rs` | GATT, both sides |
//! | `bap.rs` | a stream: ASCS and the connected streams |
//! | `broadcast.rs` | a broadcast |
//! | `iso_send.rs`, `iso_recv.rs` | the audio data |
//! | `module.rs`, `modules/` | CSIP, VCP, MCP, CCP, TMAP, GMAP, BAS, the PC as a speaker |

mod bap;
mod broadcast;
pub(crate) mod core;
mod gatt_client;
mod io;
mod iso_recv;
mod iso_send;
mod module;
pub(crate) mod modules;
mod pacing;
mod roles;
pub(crate) mod server;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

pub(crate) use bt_api::le::{LeAddr, LeDeviceId, LeDeviceInfo, LeScanResult};
pub(crate) use bt_api::le_stream::{LeStreamRequest, LeStreamStarted, LeStreamStats, LeStreamStatus};
use bt_chips::mtk_command;
use bt_hci::capture::HciCapture;
use bt_stack::{Bond, GattAnswer, IsoEvent, LeChannelEvent, Stack, ThreadPriority};
use bt_store::saver::Saver;
use media_queue::LinkStats;

pub(crate) use self::core::LePoster;
use self::core::{CoreSetup, LeCore, LeCtx, LeShared};
use crate::bonds::Bonds;
use crate::config::LeAudio;

pub use iso_send::set_debug_depth;
pub(crate) use roles::RUN_TIMEOUT;

/// What the thread is told
pub(crate) enum Input {
    Iso(IsoEvent),
    Link(LinkEvent),
    /// The end of a GATT operation
    Gatt {
        con: u16,
        id: u32,
        result: Result<GattAnswer, u8>,
    },
    Job(Box<dyn FnOnce(&mut LeCtx<'_>) + Send>),
    /// Something is due
    Tick,
    End,
}

/// What the stack tells of a link
pub(crate) enum LinkEvent {
    Encrypted(u16),
    /// A device connected to the sink tool
    Accepted(u16, LeAddr),
    /// and paired
    Bonded(u16, Box<Bond>),
    /// HCI reason
    Down(u16, u8),
    /// Handle and value
    Value(u16, u16, Vec<u8>),
    /// A PDU for the PC's GATT server
    Asked(u16, Vec<u8>),
    Mtu(u16, u16),
    Channel(LeChannelEvent),
}

/// What the thread is started with
pub(crate) struct Start {
    pub stack: Arc<Stack>,
    pub bonds: Bonds,
    /// Writes the coordinated sets and the devices' GATT services
    pub saver: Option<Arc<Saver>>,
    pub capture: HciCapture,
    pub local_name: String,
    pub media_keys: Arc<AtomicBool>,
    pub link_stats: Arc<LinkStats>,
    pub priority: Option<ThreadPriority>,
    /// None: hearing aids, or keyboards and mice, which only need the PC's
    /// GATT server
    pub setup: Option<LeAudio>,
    pub asha: bool,
    pub hid: bool,
    pub battery: bool,
    pub events: Sender<bt_api::HostEvent>,
}

/// The LE Audio thread, for the calls
pub(crate) struct Profiles {
    pub poster: LePoster,
    pub shared: Arc<LeShared>,
    inputs: Sender<Input>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Profiles {
    /// `inputs` and `told` are the two ends of one channel
    pub fn start(s: Start, inputs: Sender<Input>, told: Receiver<Input>) -> std::io::Result<Profiles> {
        let shared = Arc::<LeShared>::default();
        let poster = LePoster::new(inputs.clone());
        let audio = s.setup.is_some();
        let setup = s.setup.unwrap_or_default();
        let core = CoreSetup {
            local_name: s.local_name,
            shared: shared.clone(),
            media_keys: s.media_keys,
            link_stats: s.link_stats,
            modules: module::LeModuleSetup {
                bond_dir: setup.bond_dir,
                saver: s.saver,
                media: setup.media,
                ccp_sim: setup.ccp_sim,
                ccp_console: setup.ccp_console,
                poster: poster.clone(),
                events: s.events,
                battery: s.battery,
                audio,
                asha: s.asha,
                hid: s.hid,
            },
        };
        let c = s.stack.controller();
        iso_send::depth_for_controller(c.manufacturer == mtk_command::COMPANY_ID);
        let iso = c.le.as_ref().map_or((0, 0), |le| (le.iso_len, le.iso_packets));
        shared.iso_len.store(iso.0.into(), Ordering::Release);
        shared.iso_count.store(iso.1.into(), Ordering::Release);
        // Windows ends a wait up to 15 ms late, a sleep it does not
        let ticker = if cfg!(windows) { Some(start_ticker(inputs.clone(), s.priority)?) } else { None };
        let io = io::Io::new(s.stack, s.bonds, s.capture, inputs.clone(), ticker);
        let priority = s.priority;
        let thread = std::thread::Builder::new().name("le-audio".into()).spawn(move || {
            let _raised = priority.map(|raise| raise());
            run(&io, core, &told);
        })?;
        Ok(Profiles { poster, shared, inputs, thread: Mutex::new(Some(thread)) })
    }

    pub fn end(&self) {
        let _ = self.inputs.send(Input::End);
        let thread = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if thread.is_some_and(|t| t.join().is_err()) {
            tracing::error!("LE Audio: the thread ended in a panic");
        }
    }
}

fn run(io: &io::Io, setup: CoreSetup, told: &Receiver<Input>) {
    let mut core = LeCore::start(io, setup);
    io.serve();
    loop {
        let due = [core.next_timer(io), io.iso_due().map(|d| d.saturating_duration_since(Instant::now()))];
        let input = match due.into_iter().flatten().min() {
            Some(left) => told.recv_timeout(left),
            None => told.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match input {
            Ok(Input::End) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(input) => core.on_input(io, input),
            Err(RecvTimeoutError::Timeout) => {}
        }
        core.on_time(io);
    }
    core.end(io);
}

/// A thread that sends a [`Input::Tick`] at each time it is given, the
/// latest one only
fn start_ticker(inputs: Sender<Input>, priority: Option<ThreadPriority>) -> std::io::Result<Sender<Instant>> {
    let (times, given) = mpsc::channel::<Instant>();
    std::thread::Builder::new().name("le-audio-ticks".into()).spawn(move || {
        let _raised = priority.map(|raise| raise());
        while let Ok(first) = given.recv() {
            let due = given.try_iter().last().unwrap_or(first);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            if inputs.send(Input::Tick).is_err() {
                return;
            }
        }
    })?;
    Ok(times)
}
