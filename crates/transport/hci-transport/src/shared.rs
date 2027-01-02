//! The shared radio (experimental): one adapter for this host's classic
//! audio and Windows' BLE peripherals.
//!
//! This backend opens the adapter itself ([`shared_usb_backend`], through the link
//! the adapter is bound to: WinUSB or BlueCaster's own driver) and puts a
//! [`broker::Broker`] between it, BTstack and Windows: this host's packets
//! go straight to the adapter (on BTstack's thread), and Windows' come from a
//! virtual controller this process serves over USB/IP ([`usbip`]), which
//! usbip-win2's client attaches for Windows' inbox driver. What the broker
//! does not pass to the adapter, the virtual controller answers itself
//! ([`vhci`]). All of it builds on every OS. Windows and Linux can be handed
//! the virtual controller ([`presenter`]); elsewhere just the emulator's
//! shared radio opens. On Linux the adapter may also be one the system's own
//! driver runs ([`crate::hci_socket`]), and what is called Windows here is
//! Linux' own Bluetooth stack. Whether Windows attached is told as [`SharedRadioStatus`] (the
//! Adapter screen and Diagnostics > Sharing).
mod broker;
mod capability;
mod presenter;
mod status;
mod trace;
// Only an emulated radio is served off Windows, in debug builds
#[cfg_attr(not(any(windows, debug_assertions)), allow(dead_code))]
mod usbip;
mod vhci;
mod voice_pipe;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bt_hci::consts::{HCI_EVENT_PACKET, HCI_EVENT_SCO_CAN_SEND_NOW, HCI_SCO_DATA_PACKET};
use bt_hci::{ControlRequest, HciBackend, Upstream, UpstreamTap, UsbDescriptors};

use crate::hci_socket::{HciSocketTransport, is_controller_name};
#[cfg(debug_assertions)]
use crate::source::EmulatedShare;
use crate::usb::{OpenFailure, UsbSelector, last_open_failure, last_opened, shared_usb_backend};
use crate::usb_link::LinkMethod;
use broker::{Broker, Io, Way};
use capability::Capabilities;
#[cfg(windows)]
pub(crate) use presenter::windows::{IMPORTERS, attach_bus, client_owner, may_import, usbip_exe};
use presenter::{Presenter, Session};
pub use status::{
    DeviceBook, HostDevices, SharedPeerLink, SharedRadioHook, SharedRadioState, SharedRadioStatus, Transit,
    VIRTUAL_CONTROLLER_USB_ID,
};
use trace::Trace;
use usbip::{Radio, ToRadio};
use voice_pipe::VoicePipe;

/// Diagnostics' report (peripherals, transit times) and RSSI reads
const TICK: Duration = Duration::from_secs(1);
/// Transit times kept for one report
const TRANSIT_SAMPLES: usize = 4096;
/// An adapter this process had open a moment ago (for its firmware) and that
/// is gone from USB has this long to come back
const COMEBACK_WAIT: Duration = Duration::from_secs(2);
const COMEBACK_POLL: Duration = Duration::from_millis(100);
/// The virtual controller's thread sleeps this long at most while voice data
/// moves (a USB frame is 1 ms, and requests wait meanwhile)
const FRAME_SLEEP: Duration = Duration::from_millis(1);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The status, told to the hook when it changes
struct StatusCell {
    status: Mutex<SharedRadioStatus>,
    hook: Option<SharedRadioHook>,
}

impl StatusCell {
    fn new(hook: Option<SharedRadioHook>) -> Self {
        Self { status: Mutex::new(SharedRadioStatus::new(SharedRadioState::Starting, None)), hook }
    }

    fn tell(&self) {
        if let Some(hook) = &self.hook {
            hook(&lock(&self.status));
        }
    }

    fn update(&self, f: impl FnOnce(&mut SharedRadioStatus)) {
        let mut s = lock(&self.status);
        let before = s.clone();
        f(&mut s);
        if *s != before
            && let Some(hook) = &self.hook
        {
            hook(&s);
        }
    }
}

/// Transit times of one report (microseconds)
#[derive(Default)]
struct Samples(Vec<u32>);

impl Samples {
    fn add(&mut self, since: Instant) {
        if self.0.len() < TRANSIT_SAMPLES {
            self.0.push(u32::try_from(since.elapsed().as_micros()).unwrap_or(u32::MAX));
        }
    }

    /// Median, 99th percentile and count since the last take
    fn take(&mut self) -> Option<Transit> {
        if self.0.is_empty() {
            return None;
        }
        self.0.sort_unstable();
        let n = self.0.len();
        let t = Transit { median_us: self.0[n / 2], p99_us: self.0[(n * 99 / 100).min(n - 1)], packets: n as u32 };
        self.0.clear();
        Some(t)
    }
}

/// Opens the adapter the selector names, through its link
pub type AdapterOpener = Box<dyn FnMut(UsbSelector) -> Box<dyn HciBackend> + Send>;

/// Opens a USB adapter through its link, or a controller of the system's
/// driver ("hci0") through that driver
/// (`voice`: with its isochronous interface)
fn adapter_opener(adapter: &str, voice: bool) -> AdapterOpener {
    if is_controller_name(adapter) {
        let name = adapter.to_owned();
        return Box::new(move |_| Box::new(HciSocketTransport::new(name.clone())));
    }
    Box::new(move |selector| shared_usb_backend(selector, voice))
}

/// Where the broker's packets go
struct Wires {
    usb: Option<Box<dyn HciBackend>>,
    /// An adapter whose isochronous interface is open: what is between the
    /// broker's voice data and it
    pipe: Option<VoicePipe>,
    /// To BTstack
    upstream: Option<Upstream>,
    /// To Windows' virtual controller (its thread)
    radio: Option<Sender<ToRadio>>,
    /// What the adapter can do, by its own answers
    capabilities: Capabilities,
    has_address: bool,
    /// The adapter can be shared and its address is known: Windows may
    /// attach
    addressed: Arc<AtomicBool>,
    status: Arc<StatusCell>,
    trace: Trace,
}

impl Wires {
    fn to_radio(&self, m: ToRadio) {
        if let Some(r) = &self.radio {
            let _ = r.send(m);
        }
    }

    /// Lets Windows attach once the adapter proved able to share and its
    /// address is known; an adapter that is not able ends the sharing, and
    /// this host's audio goes on
    fn admit(&mut self) {
        // Without a virtual controller there is nothing to hand out, and the
        // status says why already
        if self.radio.is_none() || self.addressed.load(Ordering::Acquire) {
            return;
        }
        match self.capabilities.le() {
            None => {}
            Some(Ok(())) if !self.has_address => {}
            Some(Ok(())) => {
                tracing::info!(target: "shared_radio", "the adapter can be shared: {:?}", self.capabilities);
                if !self.capabilities.classic() {
                    tracing::warn!(target: "shared_radio", "classic devices are not shared: the adapter has too few buffers for them");
                }
                self.status.update(|s| {
                    s.state = SharedRadioState::Waiting;
                    s.error = None;
                });
                self.addressed.store(true, Ordering::Release);
            }
            Some(Err(why)) => {
                let (refused, seen) = (Some(why.text().to_owned()), self.capabilities);
                self.status.update(|s| {
                    if s.error != refused {
                        tracing::warn!(target: "shared_radio", "not shared: {} ({seen:?})", why.text());
                    }
                    s.state = SharedRadioState::Stopped;
                    s.error = refused;
                });
            }
        }
    }
}

impl Io for Wires {
    fn physical(&mut self, p: &[u8]) {
        self.trace.out("controller", p);
        let Some(usb) = &mut self.usb else { return };
        if let Some(pipe) = &mut self.pipe {
            if p[0] == HCI_SCO_DATA_PACKET {
                pipe.send(&mut **usb, p);
                return;
            }
            pipe.command(&mut **usb, p);
        }
        if !usb.send(p[0], &p[1..]) {
            tracing::debug!(target: "shared_radio", "adapter refused a packet of type {}", p[0]);
        }
    }

    fn primary(&mut self, p: &[u8]) {
        self.trace.out("bluecaster", p);
        if let Some(u) = &self.upstream {
            u.deliver(p[0], &p[1..]);
        }
    }

    fn guest(&mut self, p: &[u8]) {
        self.trace.out("windows", p);
        self.to_radio(ToRadio::Guest(p.to_vec()));
    }

    fn advertisement(&mut self, event: &[u8]) {
        // Windows' scan, if one runs
        self.trace.out("windows scan", &[]);
        self.to_radio(ToRadio::Advertisement(event.to_vec()));
    }

    fn bd_addr(&mut self, addr: [u8; 6]) {
        self.to_radio(ToRadio::BdAddr(addr));
        self.has_address = true;
        self.admit();
    }

    fn windows_devices(&mut self, addresses: Vec<String>) {
        self.to_radio(ToRadio::WindowsDevices(addresses));
    }

    fn decided(&mut self, what: &'static str) {
        self.trace.decided(what);
    }

    fn links_changed(&mut self, any: bool) {
        self.status.update(|s| {
            if any {
                s.state = SharedRadioState::Connected;
            } else if s.state == SharedRadioState::Connected {
                s.state = SharedRadioState::Attached;
            }
        });
    }
}

struct Core {
    broker: Broker,
    wires: Wires,
    audio: Samples,
    guest: Samples,
}

/// Voice data of an isochronous interface, and which packets it sent; None:
/// the radio closes
type VoiceData = Option<(u8, Vec<u8>)>;

/// The adapter's packets, before BTstack sees them (on the USB threads)
struct Tap {
    core: Weak<Mutex<Core>>,
    devices: Option<Arc<dyn DeviceBook>>,
    /// To the voice thread ([`run_voice`]), if the isochronous interface is
    /// open. Its USB thread must not wait for the core here: whoever holds
    /// that may be waiting for the thread, to change the pipes
    voice: Arc<OnceLock<Sender<VoiceData>>>,
}

fn is_voice(packet_type: u8, packet: &[u8]) -> bool {
    packet_type == HCI_SCO_DATA_PACKET
        || packet_type == HCI_EVENT_PACKET && packet.first() == Some(&HCI_EVENT_SCO_CAN_SEND_NOW)
}

/// What the isochronous interface tells, until the radio closes
fn run_voice(rx: Receiver<VoiceData>, core: Weak<Mutex<Core>>) {
    let _priority = crate::thread_priority("Shared voice thread");
    while let Ok(Some((packet_type, packet))) = rx.recv() {
        let Some(core) = core.upgrade() else { return };
        let mut c = lock(&core);
        let Core { broker, wires, .. } = &mut *c;
        let h4 = if packet_type == HCI_SCO_DATA_PACKET {
            Some([&[packet_type], &packet[..]].concat())
        } else {
            // One of the pipe's packets is out
            let handle = packet.get(2..4).map(|h| u16::from_le_bytes([h[0], h[1]]));
            handle.and_then(|h| wires.pipe.as_mut()?.out(h))
        };
        let Some(h4) = h4 else { continue };
        wires.trace.begin("controller", Some(&h4));
        broker.on_packet(wires, &h4);
        wires.trace.end(None);
    }
}

impl UpstreamTap for Tap {
    fn deliver(&self, packet_type: u8, packet: &[u8]) {
        if let Some(voice) = self.voice.get().filter(|_| is_voice(packet_type, packet)) {
            let _ = voice.send(Some((packet_type, packet.to_vec())));
            return;
        }
        let Some(core) = self.core.upgrade() else { return };
        let mut h4 = Vec::with_capacity(packet.len() + 1);
        h4.push(packet_type);
        h4.extend_from_slice(packet);
        // Asked outside the lock, which audio needs: it reads files
        let ours = self.devices.as_ref().filter(|_| broker::asks_for_owner(&h4)).map(|d| d.host());
        let mut c = lock(&core);
        let Core { broker, wires, .. } = &mut *c;
        if let Some(ours) = &ours {
            broker.set_host_devices(ours);
        }
        wires.trace.begin("controller", Some(&h4));
        if packet_type == 4 && packet.first() == Some(&0x3E) {
            broker.advertising(wires, &h4);
        }
        // The pipes of a voice link run before a host hears of the link
        let lost = match (&mut wires.pipe, &mut wires.usb) {
            (Some(pipe), Some(usb)) => pipe.event(&mut **usb, &h4),
            _ => None,
        };
        if let Some(lost) = lost {
            broker.on_packet(wires, &lost);
        }
        broker.on_packet(wires, &h4);
        // The adapter's own answer: the broker changes this host's
        if wires.capabilities.observe(packet_type, packet) {
            wires.admit();
        }
        wires.trace.end(None);
    }
}

pub struct SharedRadio {
    /// The adapter, "VID:PID"; Linux: also its instance ID, or the system's
    /// controller ("hci0")
    adapter: String,
    /// The LE peripherals Windows may connect to, "XX:XX:XX:XX:XX:XX"
    peers: Vec<String>,
    /// It may connect to any other one too ([`Self::with_all`])
    all: bool,
    /// Voice links ([`Self::with_voice`])
    voice: bool,
    on_status: Option<SharedRadioHook>,
    /// Whose device an address is ([`Self::with_devices`])
    devices: Option<Arc<dyn DeviceBook>>,
    /// MediaTek modules under their maker's VID ([`UsbSelector::mediatek`])
    mediatek: Vec<(u16, u16)>,
    /// How the adapter is reached ([`UsbSelector::link`])
    link: LinkMethod,
    opener: AdapterOpener,
    /// Hands the virtual controller to the system (None only in tests)
    presenter: Option<Box<dyn Presenter>>,
    /// Where the emulator wants the broker's trace (debug builds)
    #[cfg(debug_assertions)]
    trace: Option<std::path::PathBuf>,
    core: Option<Arc<Mutex<Core>>>,
    /// To the voice thread, if there is one
    voice_data: Option<Sender<VoiceData>>,
    threads: Vec<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    /// The H4 packet being sent (reused)
    packet: Vec<u8>,
}

impl SharedRadio {
    pub fn new(adapter: &str, peers: &[String], on_status: Option<SharedRadioHook>) -> Self {
        Self {
            adapter: adapter.into(),
            peers: peers.to_vec(),
            all: false,
            voice: false,
            on_status,
            devices: None,
            mediatek: Vec::new(),
            link: LinkMethod::WinUsb,
            opener: adapter_opener(adapter, false),
            presenter: Some(presenter::system()),
            #[cfg(debug_assertions)]
            trace: None,
            core: None,
            voice_data: None,
            threads: Vec::new(),
            stop: Arc::new(AtomicBool::new(false)),
            packet: Vec::new(),
        }
    }

    /// The shared radio of the emulator tests: the adapter is a controller
    /// over TCP, and a stand-in for Windows attaches the virtual controller.
    /// The system itself never gets it (on Windows, usbip.exe is not run),
    /// so this one works on every OS. Without a port, it is the system that
    /// gets it, as with a real adapter.
    #[cfg(debug_assertions)]
    pub fn emulated(share: &EmulatedShare, on_status: Option<SharedRadioHook>) -> Self {
        let controller = share.controller.clone();
        let mut radio = Self::new(&share.adapter, &share.peers, on_status).with_all(share.all).with_voice(share.voice);
        radio.opener = Box::new(move |_| Box::new(crate::TcpH4::new(controller.clone())));
        if let Some(stand_in) = share.stand_in {
            radio.presenter = Some(Box::new(presenter::Emulator::new(stand_in)));
        }
        radio.trace.clone_from(&share.trace);
        radio
    }

    /// MediaTek modules under their maker's VID: the transport takes the
    /// MediaTek path for them (ISO data, endpoint clears)
    pub fn with_mediatek(mut self, ids: Vec<(u16, u16)>) -> Self {
        self.mediatek = ids;
        self
    }

    /// Which devices are this host's and which Windows', asked for each time
    /// one of them connects
    pub fn with_devices(mut self, devices: Option<Arc<dyn DeviceBook>>) -> Self {
        self.devices = devices;
        self
    }

    /// Windows sees all LE devices nearby, not only the listed ones
    pub fn with_all(mut self, all: bool) -> Self {
        self.all = all;
        self
    }

    /// Voice links work for both hosts: the adapter is opened with its
    /// isochronous interface, and Windows gets voice links over USB/IP. Off
    /// by default: they are not tested on hardware yet. (A system that takes
    /// whole packets has them wherever the adapter's transport does.)
    pub fn with_voice(mut self, voice: bool) -> Self {
        self.voice = voice;
        self.opener = adapter_opener(&self.adapter, voice);
        self
    }

    /// The link the adapter is bound to (WinUSB by default)
    pub fn with_link(mut self, link: LinkMethod) -> Self {
        self.link = link;
        self
    }

    /// The adapter opened by `opener` instead of the link's transport (tests:
    /// a fake link), with no virtual controller for Windows
    #[cfg(any(all(test, windows), feature = "test-util"))]
    pub fn with_opener(mut self, opener: AdapterOpener) -> Self {
        self.opener = opener;
        self.presenter = None;
        self
    }
}

impl HciBackend for SharedRadio {
    fn is_async(&self) -> bool {
        false
    }

    /// As the way to the adapter does. A real one does if it was opened with
    /// its isochronous interface ([`SharedRadio::with_voice`]); one the
    /// system's driver runs never does. The emulator's does
    fn carries_sco(&self) -> bool {
        self.core.as_ref().is_some_and(|core| lock(core).wires.usb.as_ref().is_some_and(|usb| usb.carries_sco()))
    }

    /// A voice link's pipes may have failed to start
    fn sco_ready(&self) -> bool {
        self.core.as_ref().is_none_or(|core| {
            let c = lock(core);
            let pipe = c.wires.pipe.as_ref().filter(|p| p.any_link());
            pipe.is_none() || c.wires.usb.as_ref().is_some_and(|usb| usb.sco_ready())
        })
    }

    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        self.close();
        if let Some(why) = self.presenter.as_ref().and_then(|p| p.unsupported()) {
            tracing::warn!(target: "shared_radio", "{why}");
            if let Some(hook) = &self.on_status {
                hook(&SharedRadioStatus::new(SharedRadioState::Stopped, Some(why.into())));
            }
            return Err(why.into());
        }
        self.stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(StatusCell::new(self.on_status.clone()));
        status.tell();
        let opened = self.open_adapter(&upstream, &status);
        match opened {
            Ok(core) => {
                if let Err(e) = self.start_sharing(&core, &status) {
                    // Windows gets nothing; this host's audio goes on
                    tracing::warn!(target: "shared_radio", "{e}");
                    status.update(|s| {
                        s.state = SharedRadioState::Stopped;
                        s.error = Some(e);
                    });
                }
                self.start_ticker(&core, &status);
                self.core = Some(core);
                Ok(())
            }
            Err(e) => {
                status.update(|s| {
                    s.state = SharedRadioState::Stopped;
                    s.error = Some(e.clone());
                });
                Err(e)
            }
        }
    }

    fn send(&mut self, kind: u8, bytes: &[u8]) -> bool {
        let started = Instant::now();
        let Some(core) = &self.core else { return false };
        self.packet.clear();
        self.packet.push(kind);
        self.packet.extend_from_slice(bytes);
        let mut c = lock(core);
        let Core { broker, wires, audio, .. } = &mut *c;
        if wires.usb.is_none() {
            return false;
        }
        wires.trace.begin("bluecaster", Some(&self.packet));
        if broker.primary_packet(wires, &self.packet) && kind == 2 {
            audio.add(started);
        }
        wires.trace.end(None);
        true
    }

    fn set_bootloader(&mut self, on: bool) {
        if let Some(core) = &self.core
            && let Some(usb) = lock(core).wires.usb.as_mut()
        {
            usb.set_bootloader(on);
        }
    }

    fn control(&mut self, request: &ControlRequest) -> Result<Vec<u8>, String> {
        let core = self.core.as_ref().ok_or("shared radio: not open")?;
        let mut c = lock(core);
        c.wires.usb.as_mut().ok_or_else(|| "shared radio: not open".to_owned())?.control(request)
    }

    fn usb_descriptors(&mut self) -> Option<UsbDescriptors> {
        lock(self.core.as_ref()?).wires.usb.as_mut()?.usb_descriptors()
    }

    /// The adapter's: the system's driver takes less than a controller may
    fn max_acl_payload(&self) -> Option<u16> {
        lock(self.core.as_ref()?).wires.usb.as_ref()?.max_acl_payload()
    }

    /// Closes the adapter and lets Windows' virtual controller go (Windows
    /// sees it unplugged)
    fn close(&mut self) {
        self.stop.store(true, Ordering::Release);
        let status = if let Some(core) = self.core.take() {
            let (usb, status) = {
                let mut c = lock(&core);
                c.wires.to_radio(ToRadio::Stop);
                c.wires.radio = None;
                c.wires.upstream = None;
                (c.wires.usb.take(), c.wires.status.clone())
            };
            // Outside the lock: the USB threads may wait for it
            if let Some(mut usb) = usb {
                usb.close();
            }
            Some(status)
        } else {
            None
        };
        if let Some(voice) = self.voice_data.take() {
            let _ = voice.send(None);
        }
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        // Tell the UI that sharing is no longer running, keeping any error
        // that stopped it earlier
        if let Some(status) = status {
            status.update(|s| {
                s.state = SharedRadioState::Stopped;
                s.peers.clear();
                s.audio_transit = None;
                s.guest_transit = None;
            });
        }
    }
}

impl SharedRadio {
    /// The adapter, with the broker in front of BTstack
    fn open_adapter(&mut self, upstream: &Upstream, status: &Arc<StatusCell>) -> Result<Arc<Mutex<Core>>, String> {
        let mut selector = if is_controller_name(&self.adapter) {
            UsbSelector::default()
        } else {
            UsbSelector::from_arg(&self.adapter)?
        };
        selector.mediatek = self.mediatek.clone();
        selector.link = self.link;
        let mut broker = Broker::new(&self.peers, Box::new(Instant::now));
        broker.share_all(self.all);
        if let Some(devices) = &self.devices {
            broker.set_windows_devices(&devices.windows());
            broker.set_host_devices(&devices.host());
        }
        let peers = broker.snapshot();
        status.update(|s| s.peers = peers);
        let trace = self.trace()?;
        let core = Arc::new(Mutex::new(Core {
            broker,
            wires: Wires {
                usb: None,
                pipe: None,
                upstream: Some(upstream.clone()),
                radio: None,
                capabilities: Capabilities::default(),
                has_address: false,
                addressed: Arc::new(AtomicBool::new(false)),
                status: status.clone(),
                trace,
            },
            audio: Samples::default(),
            guest: Samples::default(),
        }));
        let voice = Arc::new(OnceLock::new());
        let started = Instant::now();
        let usb = loop {
            let mut usb = (self.opener)(selector.clone());
            // Outside the lock: packets may arrive at once
            let tap = Tap { core: Arc::downgrade(&core), devices: self.devices.clone(), voice: voice.clone() };
            match usb.open(upstream.tapped(Arc::new(tap))) {
                Ok(()) => break usb,
                // Its loader closed it just now: an adapter that restarts
                // with its new firmware leaves USB for a moment
                Err(_) if left_usb(&selector) && started.elapsed() < COMEBACK_WAIT => thread::sleep(COMEBACK_POLL),
                Err(e) => return Err(e),
            }
        };
        let way = match (usb.carries_sco(), usb.is_h2()) {
            (false, _) => Way::None,
            (true, false) => Way::Packets,
            (true, true) => Way::Isochronous,
        };
        if way == Way::Isochronous {
            // Before the first command: no voice link is up yet
            let (tx, rx) = mpsc::channel();
            let _ = voice.set(tx.clone());
            self.voice_data = Some(tx);
            let core = Arc::downgrade(&core);
            self.threads.push(thread::spawn(move || run_voice(rx, core)));
        }
        let mut c = lock(&core);
        c.broker.carry_voice(way);
        c.wires.pipe = (way == Way::Isochronous).then(VoicePipe::default);
        c.wires.usb = Some(usb);
        drop(c);
        Ok(core)
    }

    /// Hands the virtual controller to the system: its thread, and what the
    /// presenter runs
    fn start_sharing(&mut self, core: &Arc<Mutex<Core>>, status: &Arc<StatusCell>) -> Result<(), String> {
        let Some(presenter) = &self.presenter else { return Ok(()) };
        let present = presenter.prepare()?;
        let (tx, rx) = mpsc::channel();
        status.update(|s| s.state = SharedRadioState::Waiting);
        let addressed = {
            let mut c = lock(core);
            c.wires.radio = Some(tx.clone());
            if let Some(addr) = c.broker.bd_addr {
                c.wires.bd_addr(addr);
            }
            c.wires.addressed.clone()
        };
        self.run_radio_thread(rx, core, status);
        let session = Session { radio: tx, addressed, stop: self.stop.clone(), status: status.clone() };
        self.threads.extend(present(session));
        Ok(())
    }

    fn run_radio_thread(&mut self, rx: Receiver<ToRadio>, core: &Arc<Mutex<Core>>, status: &Arc<StatusCell>) {
        let (core, status, devices) = (Arc::downgrade(core), status.clone(), self.devices.clone());
        let voice = self.voice;
        self.threads.push(thread::spawn(move || {
            // Voice data has a deadline
            let _priority = voice.then(|| crate::thread_priority("Shared radio thread"));
            run_radio(rx, core, status, devices, voice);
        }));
    }

    /// The broker's trace: the emulator's when it asks for one, else off
    fn trace(&self) -> Result<Trace, String> {
        #[cfg(debug_assertions)]
        if let Some(path) = &self.trace {
            return Trace::to_file(path).map_err(|e| format!("broker trace: {e}"));
        }
        Ok(Trace::default())
    }

    /// Once a second: the links' RSSI is read, Diagnostics gets the
    /// peripherals and transit times
    fn start_ticker(&mut self, core: &Arc<Mutex<Core>>, status: &Arc<StatusCell>) {
        let (core, status, stop) = (Arc::downgrade(core), status.clone(), self.stop.clone());
        self.threads.push(thread::spawn(move || {
            loop {
                for _ in 0..10 {
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(TICK / 10);
                }
                let Some(core) = core.upgrade() else { return };
                let (peers, audio, guest) = {
                    let mut c = lock(&core);
                    let Core { broker, wires, audio, guest } = &mut *c;
                    wires.trace.begin("broker", None);
                    broker.tick(wires);
                    wires.trace.end(None);
                    (broker.snapshot(), audio.take(), guest.take())
                };
                if stop.load(Ordering::Acquire) {
                    return;
                }
                status.update(|s| {
                    s.peers = peers;
                    s.audio_transit = audio;
                    s.guest_transit = guest;
                });
            }
        }));
    }
}

/// The last open found no such adapter, though this process had it open
/// before
fn left_usb(selector: &UsbSelector) -> bool {
    last_open_failure() == Some(OpenFailure::NoneFound)
        && selector.vid_pid.is_some()
        && last_opened() == selector.vid_pid
}

/// Windows' virtual controller, until the radio closes: Windows' requests,
/// and what the broker has for Windows. `voice`: it carries voice data over
/// USB/IP too
fn run_radio(
    rx: Receiver<ToRadio>,
    core: Weak<Mutex<Core>>,
    status: Arc<StatusCell>,
    devices: Option<Arc<dyn DeviceBook>>,
    voice: bool,
) {
    let mut radio: Radio<std::net::TcpStream> = Radio::default();
    loop {
        let m = match radio.deadline() {
            None => match rx.recv() {
                Ok(m) => m,
                Err(_) => break,
            },
            // Voice data moves: with each frame, between the messages. A sleep
            // is exact to less than a frame, and waiting on the channel is not
            Some(at) => {
                let now = Instant::now();
                if at <= now {
                    let Some(core) = core.upgrade() else { break };
                    if let Err(e) = move_voice(&mut radio, &core, now) {
                        tracing::warn!(target: "shared_radio", "virtual controller: {e}");
                        radio.close();
                    }
                }
                match rx.try_recv() {
                    Ok(m) => m,
                    Err(mpsc::TryRecvError::Empty) => {
                        thread::sleep(at.saturating_duration_since(now).min(FRAME_SLEEP));
                        continue;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
        };
        let done = match m {
            ToRadio::Stop => break,
            m @ (ToRadio::Attached(_) | ToRadio::Taken(_)) => {
                match m {
                    ToRadio::Attached(stream) => radio.attach(stream),
                    ToRadio::Taken(link) => radio.attach_link(link),
                    _ => {}
                }
                if let Some(core) = core.upgrade() {
                    radio.vc.voice = lock(&core).broker.offer_voice(voice || radio.takes_packets());
                }
                status.update(|s| {
                    if s.state == SharedRadioState::Waiting {
                        s.state = SharedRadioState::Attached;
                    }
                });
                Ok(())
            }
            ToRadio::Detached => {
                radio.close();
                if let Some(core) = core.upgrade() {
                    let mut c = lock(&core);
                    let Core { broker, wires, .. } = &mut *c;
                    wires.trace.begin("broker", None);
                    broker.guest_closed(wires);
                    wires.trace.end(None);
                }
                status.update(|s| {
                    if s.state != SharedRadioState::Stopped {
                        s.state = SharedRadioState::Waiting;
                    }
                });
                Ok(())
            }
            ToRadio::Urb(u) => match radio.urb(&u) {
                Ok(Some(p)) => {
                    let Some(core) = core.upgrade() else { break };
                    // Asked outside the lock, which audio needs: it reads a file
                    let ours = devices.as_ref().filter(|_| broker::asks_for_owner(&p)).map(|d| d.host());
                    let answers = {
                        let mut c = lock(&core);
                        if let Some(ours) = &ours {
                            c.broker.set_host_devices(ours);
                        }
                        let Core { broker, wires, guest, .. } = &mut *c;
                        wires.trace.begin("windows", Some(&p));
                        if broker.guest_packet(wires, &p) {
                            wires.trace.end(None);
                            if p[0] == 2 {
                                guest.add(u.received);
                            }
                            Vec::new()
                        } else if p[0] == 1 {
                            let answers = radio.vc.command(&p);
                            for a in &answers {
                                wires.trace.out("windows", a);
                            }
                            wires.trace.end(Some(!answers.is_empty()));
                            answers
                        } else {
                            wires.trace.end(Some(false));
                            Vec::new()
                        }
                    };
                    answers.iter().try_for_each(|a| radio.deliver(a))
                }
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            },
            ToRadio::Guest(p) => radio.deliver(&p),
            ToRadio::Advertisement(event) => {
                match radio.vc.scanning.then(|| vhci::advertising_report(&event, radio.vc.extended_scan)).flatten() {
                    Some(report) => radio.deliver(&report),
                    None => Ok(()),
                }
            }
            ToRadio::WindowsDevices(addresses) => {
                if let Some(devices) = &devices {
                    devices.save_windows(&addresses);
                }
                Ok(())
            }
            ToRadio::BdAddr(addr) => {
                radio.vc.bd_addr = Some(addr);
                Ok(())
            }
        };
        if let Err(e) = done
            && radio.attached()
        {
            // Its connection ends: Windows sees the controller unplugged
            tracing::warn!(target: "shared_radio", "virtual controller: {e}");
            radio.close();
        }
    }
    radio.close();
}

/// The voice data of the USB frames that have passed
fn move_voice(radio: &mut Radio<std::net::TcpStream>, core: &Mutex<Core>, now: Instant) -> std::io::Result<()> {
    let queued = lock(core).broker.windows_voice_queue();
    let packets = radio.frames(now, queued)?;
    if packets.is_empty() {
        return Ok(());
    }
    let mut c = lock(core);
    let Core { broker, wires, .. } = &mut *c;
    for p in &packets {
        wires.trace.begin("windows", Some(p));
        broker.guest_packet(wires, p);
        wires.trace.end(None);
    }
    Ok(())
}

impl Drop for SharedRadio {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    #[cfg(debug_assertions)]
    use super::capability::fake::Controller;
    use super::*;
    #[cfg(debug_assertions)]
    use std::collections::HashMap;

    #[test]
    fn transit_times() {
        let mut s = Samples::default();
        assert_eq!(s.take(), None);
        s.0 = (1..=200).rev().collect();
        assert_eq!(s.take(), Some(Transit { median_us: 101, p99_us: 199, packets: 200 }));
        assert!(s.0.is_empty());
    }

    /// An adapter that answers what the capabilities are read from, and Read
    /// BD_ADDR
    #[cfg(debug_assertions)]
    struct Adapter(Controller, Option<Upstream>);

    #[cfg(debug_assertions)]
    impl HciBackend for Adapter {
        fn is_async(&self) -> bool {
            false
        }

        fn open(&mut self, upstream: Upstream) -> Result<(), String> {
            self.1 = Some(upstream);
            Ok(())
        }

        fn close(&mut self) {
            self.1 = None;
        }

        fn send(&mut self, kind: u8, packet: &[u8]) -> bool {
            assert_eq!(kind, 1);
            let answer = match u16::from_le_bytes([packet[0], packet[1]]) {
                0x1009 => vec![0x0E, 10, 1, 0x09, 0x10, 0, 1, 2, 3, 4, 5, 6],
                // The broker's own: count voice packets
                0x0C2F => vec![0x0E, 4, 1, 0x2F, 0x0C, 0],
                op => self.0.answer(op).unwrap(),
            };
            let up = self.1.clone().unwrap();
            // As the USB threads do: never on the sender's thread
            thread::spawn(move || up.deliver(4, &answer));
            true
        }
    }

    /// This host's stack: tells which events it got
    #[cfg(debug_assertions)]
    struct Host(Mutex<mpsc::Sender<Vec<u8>>>);

    #[cfg(debug_assertions)]
    impl UpstreamTap for Host {
        fn deliver(&self, _: u8, packet: &[u8]) {
            let _ = self.0.lock().unwrap().send(packet.to_vec());
        }
    }

    #[cfg(debug_assertions)]
    type States = Receiver<(SharedRadioState, Option<String>)>;

    /// An emulated shared radio on `controller`, started as a stack starts
    /// it, the port the stand-in may connect to, the states it tells, and the
    /// answers this host got by opcode
    #[cfg(debug_assertions)]
    fn started(controller: Controller) -> (SharedRadio, u16, States, HashMap<u16, Vec<u8>>) {
        let share = EmulatedShare {
            controller: String::new(),
            adapter: "1209:0001".into(),
            peers: vec!["00:A2:D0:00:00:20".into()],
            all: false,
            voice: false,
            stand_in: None,
            trace: None,
        };
        let (told, states) = mpsc::channel();
        let hook: SharedRadioHook = Arc::new(move |s| {
            let _ = told.send((s.state, s.error.clone()));
        });
        let mut radio = SharedRadio::emulated(&share, Some(hook));
        radio.opener = Box::new(move |_| Box::new(Adapter(controller, None)));
        // The radio picks its port itself. One picked here would be free until
        // then, and the system could give it to another program.
        let emulator = presenter::Emulator::new(crate::StandIn::UsbIp(0));
        let port = emulator.port.clone();
        radio.presenter = Some(Box::new(emulator));
        let (events, answers) = mpsc::channel();
        radio.open(Upstream::for_test(Arc::new(Host(Mutex::new(events))))).unwrap();
        let port = port.load(Ordering::Acquire);
        assert_ne!(port, 0);
        let mut told = HashMap::new();
        for op in [0x0C03u16, 0x1002, 0x1009, 0x1005, 0x1003, 0x2002] {
            if op == 0x2002 && !controller.le {
                break; // no stack asks for them
            }
            let [lo, hi] = op.to_le_bytes();
            assert!(radio.send(1, &[lo, hi, 0]));
            let answer = answers.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(answer[3..5], [lo, hi]);
            told.insert(op, answer);
        }
        (radio, port, states, told)
    }

    /// Waits for `state` (without an error, unless it is Stopped); gives the
    /// error
    #[cfg(debug_assertions)]
    fn wait_for(states: &States, state: SharedRadioState) -> Option<String> {
        loop {
            let (s, e) = states.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| panic!("never {state:?}"));
            if s == state && (e.is_none() || s == SharedRadioState::Stopped) {
                return e;
            }
        }
    }

    /// The capability check and the broker's split of the buffers
    /// (broker/credits.rs) agree on when Windows gets a buffer: this host is
    /// then told of fewer than the adapter has
    #[cfg(debug_assertions)]
    #[test]
    fn the_check_agrees_with_the_brokers_split() {
        for count in 1..=12u8 {
            let common = Controller { acl: count.into(), le_acl: (0, 0), ..Controller::USUAL };
            let own = Controller { acl: 8, le_acl: (27, count), ..Controller::USUAL };
            for controller in [common, own] {
                let (mut radio, _, _states, told) = started(controller);
                let (told_acl, told_le) = (u16::from(told[&0x1005][10 - 1]), told[&0x2002][8]);
                let core = radio.core.clone().unwrap();
                let seen = lock(&core).wires.capabilities;
                assert_eq!(seen.classic(), told_acl < controller.acl, "{controller:?}");
                let le_split = if controller.le_acl.1 == 0 { told_acl < controller.acl } else { told_le < count };
                assert_eq!(seen.le(), Some(if le_split { Ok(()) } else { Err(capability::Refusal::TooFewBuffers) }));
                radio.close();
            }
        }
    }

    /// Windows never attaches to an adapter that cannot share, the reason
    /// is told, and this host's packets still pass
    #[cfg(debug_assertions)]
    #[test]
    fn an_adapter_that_cannot_share_only_plays_audio() {
        let refused = [
            (Controller { le: false, ..Controller::USUAL }, capability::Refusal::NoLe),
            (Controller { le_acl: (27, 1), ..Controller::USUAL }, capability::Refusal::TooFewBuffers),
            (Controller { acl: 1, le_acl: (0, 0), ..Controller::USUAL }, capability::Refusal::TooFewBuffers),
        ];
        for (controller, why) in refused {
            let (mut radio, _, states, _) = started(controller);
            assert_eq!(wait_for(&states, SharedRadioState::Stopped).as_deref(), Some(why.text()));
            let core = radio.core.clone().unwrap();
            assert!(!lock(&core).wires.addressed.load(Ordering::Acquire));
            assert!(radio.send(1, &[0x03, 0x0C, 0]), "audio goes on");
            radio.close();
            // Kept for the user to read
            assert_eq!(lock(&lock(&core).wires.status.status).error.as_deref(), Some(why.text()));
        }
    }

    /// On every OS: an ordinary program imports the virtual controller from
    /// the emulator's port once the adapter's address is known
    #[cfg(debug_assertions)]
    #[test]
    fn the_emulated_radio_is_handed_to_any_program() {
        use std::io::{Read as _, Write as _};

        let (mut radio, port, states, _) = started(Controller::USUAL);
        let next = |state| assert_eq!(wait_for(&states, state), None);
        next(SharedRadioState::Waiting);

        let mut windows = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        // Import of bus 1-1
        let mut import = vec![0x01, 0x11, 0x80, 0x03, 0, 0, 0, 0];
        import.extend_from_slice(b"1-1");
        import.resize(8 + 32, 0);
        windows.write_all(&import).unwrap();
        let mut reply = [0u8; 8 + 312];
        windows.read_exact(&mut reply).unwrap();
        assert_eq!(reply[..8], [0x01, 0x11, 0, 3, 0, 0, 0, 0]);
        next(SharedRadioState::Attached);
        drop(windows);
        next(SharedRadioState::Waiting);
        radio.close();
        next(SharedRadioState::Stopped);
    }
}
