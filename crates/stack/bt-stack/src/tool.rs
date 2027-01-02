//! A chip tool (bt-chips) in place of a stack: its loader runs as one that
//! downloads firmware does, then the adapter is closed. The controller is
//! never set up, so it gets nothing but what the tool sends.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Duration;

use bt_chips::probe::ProbeReport;
use bt_chips::tool::{self, Tool};
use bt_engine::{Config, Event};
use bt_hci::capture::HciCapture;
use bt_hci::{TransportSource, UsbNeeds};
use bt_proto::BdAddr;

use crate::loader::ReportTo;
use crate::run::Runner;
use crate::{Inbox, KeyStore, LoaderSetup, Observer, Setup, Tuning, media_queue};

/// What a chip tool is run with
pub struct ToolSetup {
    pub tool: Tool,
    pub transport: Box<dyn TransportSource>,
    /// What a USB transport is told
    pub usb: UsbNeeds,
    pub capture: HciCapture,
    /// A script's uploads read their files here
    pub firmware_dir: PathBuf,
}

/// Nobody is told of anything: there is no device
struct Nobody;

impl KeyStore for Nobody {
    fn link_key(&mut self, _addr: BdAddr) -> Option<[u8; 16]> {
        None
    }
    fn store(&mut self, _addr: BdAddr, _key: [u8; 16], _key_type: u8) {}
}

impl Observer for Nobody {
    fn event(&mut self, _event: &Event) {}
    fn ended(&mut self, _why: &str, _asked: bool) {}
}

/// Runs a chip tool on the calling thread and closes the adapter. What went
/// wrong is in the report.
pub fn run_tool(setup: ToolSetup) -> ProbeReport {
    let ToolSetup { tool, transport, usb, capture, firmware_dir } = setup;
    tracing::debug!("chip tool on {transport:?}");
    let (messages, inbox) = mpsc::channel();
    let (ready, _not_waited_for) = mpsc::channel();
    let (to, report) = mpsc::channel();
    let report_to = ReportTo { to, limit: tool.limit() };
    let setup = Setup {
        // For an engine that is never started
        config: Config {
            local_name: String::new(),
            class_of_device: 0,
            page_timeout: Duration::ZERO,
            pair_incoming: false,
            media_flush: None,
            endpoints: vec![],
            le: false,
            battery: false,
            voice: false,
            hid: false,
            random: crate::random,
        },
        transport,
        usb,
        loader: Some(LoaderSetup {
            make: Box::new(move || tool.loader(&firmware_dir)),
            progress: None,
            report: Some(report_to),
        }),
        capture,
        keys: Box::new(Nobody),
        stats: Arc::default(),
        observer: Box::new(Nobody),
        tuning: Tuning::default,
        thread_priority: None,
    };
    let (_sink, media) = media_queue(&messages, Arc::default());
    let host = Arc::new(Inbox { messages, running: AtomicBool::new(true) });
    Runner::new(setup, media, ready).run(&host, &inbox);
    // None: the adapter did not open, which the log tells the reason of
    report.try_recv().unwrap_or_else(|_| tool::failed(tool::NOT_OPENED))
}
