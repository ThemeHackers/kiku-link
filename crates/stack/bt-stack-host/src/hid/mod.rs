//! The role `Hid`: keyboards and mice connected to BlueCaster's adapter,
//! their input passed on (experimental, developer mode).
//!
//! Dangerous by design: the input exists only while this process runs and
//! the stack is up. A device must be on the list the user made; any other
//! gets no channel and is never connected to. Every way out of a connection
//! (closed, switched off, the end of the stack) releases the keys and
//! buttons still held, or Windows would keep them pressed.
//!
//! | File | What |
//! |:--|:--|
//! | `engine.rs` | what both transports share: the list, the counters, the sink, the device being added |
//! | `classic.rs` | BR/EDR, and the virtual USB keyboard |
//! | `hogp.rs` | HID over GATT: what is known of each link |
//! | `le.rs` | waiting for LE devices, and setting a link up |
//!
//! Reports are decoded on the stack's thread, as they come. Nothing there
//! waits for the stack: a thread keeps the keyboard lights up to date, others
//! connect the LE devices.

mod classic;
mod engine;
mod hogp;
mod le;

use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bt_api::hid::Passkey;
use bt_api::{Hid, LeAddr};
use bt_config::HidConfig;
use bt_hci::capture::HciCapture;
use bt_stack::{BdAddr, Event, LeEvent, Stack, status};
use bt_store::saver::Saver;
use hid_types::{HidCounters, InputSink, StartVirtualKeyboard};

use self::classic::{Link, UsbKeyboard};
use self::engine::Engine;
use self::hogp::LeLink;
use crate::StackHost;
use crate::bonds::Bonds;
use crate::keys::Keys;
use crate::le::Devices;
use crate::state::{Addr, Shared, lock};

/// How often Windows' Num, Caps and Scroll Lock state is read, and the
/// keyboard lights brought up to date
const LEDS_TICK: Duration = Duration::from_millis(150);

/// Bluetooth's "Unsupported Feature or Parameter Value"
const UNSUPPORTED: u8 = 0x11;

struct State {
    engine: Engine,
    /// Classic devices
    links: Vec<Link>,
    usb: Option<UsbKeyboard>,
    /// The controller has LE, and this stack uses it
    has_le: bool,
    le_links: Vec<LeLink>,
    next_id: u32,
    /// An LE device that is away was heard: as listed, and its address now
    found: Option<(LeAddr, LeAddr)>,
    /// The LE connect that runs is to this one
    connecting: Option<(LeAddr, LeAddr)>,
    /// LE devices that refused pairing, not waited for
    blocked: Vec<Addr>,
    /// LE devices left alone until then
    later: Vec<(Addr, Instant)>,
    /// The stack ends
    closed: bool,
}

enum Wake {
    Leds,
    Virtual(Addr),
    /// The bridge has something for a device
    Bridge,
    End,
}

struct Inner {
    state: Mutex<State>,
    bonds: Bonds,
    keys: Keys,
    capture: HciCapture,
    /// LE Audio's devices, for the turn on the radio
    devices: Arc<Devices>,
    start_usb: Option<StartVirtualKeyboard>,
    leds: Sender<Wake>,
    le: Sender<()>,
    setups: Mutex<Vec<JoinHandle<()>>>,
}

impl Inner {
    fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut lock(&self.state))
    }

    fn wake_le(&self) {
        let _ = self.le.send(());
    }

    fn wake_leds(&self) {
        let _ = self.leds.send(Wake::Leds);
    }

    fn run_leds(&self, stack: &Stack, told: &Receiver<Wake>) {
        loop {
            match told.recv_timeout(LEDS_TICK) {
                Ok(Wake::End) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(Wake::Virtual(addr)) => self.start_virtual_keyboard(addr),
                Ok(Wake::Leds) => {}
                Ok(Wake::Bridge) => {
                    self.update(|s| s.flush_bridge(stack));
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => self.update(|s| {
                    s.engine.poll_leds();
                    s.flush_usb_output(stack);
                }),
            }
            self.update(|s| {
                let sent = s.sync_classic_leds(stack) + s.sync_le_leds(stack);
                s.engine.leds_sent(sent);
            });
        }
    }

    /// One keyboard at a time, never in dry run. Where it cannot start the
    /// keyboard stays with the sink.
    fn start_virtual_keyboard(&self, addr: Addr) {
        let fits = |s: &mut State| {
            let up = s.links.iter().any(|l| l.addr == addr && l.opened);
            up && s.usb.is_none() && !s.engine.dry_run && !s.closed
        };
        if !self.update(fits) {
            return;
        }
        // Not under the lock: input goes on meanwhile
        let Some(bridge) = self.start_usb.and_then(|start| start()) else { return };
        self.update(|s| {
            if fits(s) {
                s.usb = Some(UsbKeyboard { addr, bridge, released: false });
            }
        });
    }

    /// Nothing may stay pressed, and nobody is connected any more (the core
    /// learns that from the stack's end)
    fn close(&self) {
        self.update(|s| {
            if std::mem::replace(&mut s.closed, true) {
                return;
            }
            for l in &mut std::mem::take(&mut s.links) {
                l.release(&s.engine);
            }
            for l in &mut std::mem::take(&mut s.le_links) {
                s.release_le(l);
            }
            s.usb = None;
            let connected = std::mem::take(&mut s.engine.connected);
            s.engine.bridge.iter().for_each(|b| connected.iter().for_each(|a| b.disconnected(*a)));
            s.engine.sink.release_all();
            s.engine.counters.active.store(false, Ordering::Release);
        });
        let _ = self.leds.send(Wake::End);
        self.wake_le();
    }
}

/// The part of the stack's observer
#[derive(Clone)]
pub struct HidWatcher(Arc<Inner>);

impl HidWatcher {
    /// Whether the event is nobody else's
    pub fn on_event(&self, event: &Event) -> bool {
        let inner = &self.0;
        match event {
            Event::Hid { addr, event } => {
                inner.update(|s| s.on_classic(addr.0, event));
                if matches!(event, bt_stack::HidEvent::Connected | bt_stack::HidEvent::Descriptor(_)) {
                    inner.wake_leds();
                }
                true
            }
            Event::Passkey { addr, passkey, legacy } => {
                if *legacy {
                    tracing::info!("hid: legacy pairing of the new device, answering with the number shown");
                }
                inner.update(|s| s.engine.passkey_shown(&[addr.0], Passkey::new(passkey.0)));
                true
            }
            // The engine took the display back
            Event::DisplayEnded { addr } => {
                inner.update(|s| s.engine.pairing_end(Some(&addr.0), None));
                true
            }
            Event::Le(LeEvent::Heard(r)) => {
                inner.on_heard(r);
                true
            }
            Event::Le(LeEvent::Report(r)) => {
                inner.on_heard(r);
                false
            }
            Event::Le(event) => {
                let only_ours = inner.update(|s| s.on_le(event));
                if matches!(event, LeEvent::Disconnected { .. }) {
                    inner.wake_le();
                }
                only_ours
            }
            _ => false,
        }
    }

    pub fn ended(&self) {
        self.0.close();
    }
}

/// The two ends that wait for the threads
pub struct Told {
    leds: Receiver<Wake>,
    le: Receiver<()>,
}

/// The HID host of a running stack
pub struct Keyboards {
    inner: Arc<Inner>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Keyboards {
    /// Before the stack starts, which needs the [`HidWatcher`]
    pub fn new(
        config: HidConfig,
        counters: Arc<HidCounters>,
        shared: Arc<Shared>,
        (bonds, keys): (Bonds, Keys),
        saver: Option<Arc<Saver>>,
        capture: HciCapture,
        devices: Arc<Devices>,
    ) -> (Keyboards, Told) {
        let (leds, leds_told) = mpsc::channel();
        let (le, le_told) = mpsc::channel();
        let start_usb = config.virtual_keyboard;
        let state = State {
            engine: Engine::new(config, counters, shared, saver),
            links: Vec::new(),
            usb: None,
            has_le: false,
            le_links: Vec::new(),
            next_id: 0,
            found: None,
            connecting: None,
            blocked: Vec::new(),
            later: Vec::new(),
            closed: false,
        };
        let state = Mutex::new(state);
        let setups = Mutex::default();
        let inner = Inner { state, bonds, keys, capture, devices, start_usb, leds, le, setups };
        (Keyboards { inner: Arc::new(inner), threads: Mutex::default() }, Told { leds: leds_told, le: le_told })
    }

    pub fn watcher(&self) -> HidWatcher {
        HidWatcher(self.inner.clone())
    }

    /// The stack runs; `has_le`: its controller has LE
    pub fn start(&self, stack: &Arc<Stack>, told: Told, has_le: bool) -> std::io::Result<()> {
        let inner = &self.inner;
        let classic = inner.update(|s| {
            s.has_le = has_le;
            let e = &s.engine;
            if let Some(b) = &e.bridge {
                let leds = inner.leds.clone();
                b.start(Box::new(move || drop(leds.send(Wake::Bridge))));
            }
            e.counters.active.store(true, Ordering::Release);
            tracing::warn!(
                "HID host is on (experimental): {} keyboard(s) or mice may connect ({} over LE), their input {}",
                e.classic.len() + e.le.len(),
                e.le.len(),
                if e.dry_run { "is only counted" } else { "goes to Windows" }
            );
            e.classic.clone()
        });
        if !has_le {
            tracing::warn!("LE: the adapter has no Bluetooth LE: LE keyboards and mice cannot connect");
        }
        stack.hid_set_devices(classic.into_iter().map(BdAddr).collect());
        let mut threads = lock(&self.threads);
        let (i, s) = (inner.clone(), stack.clone());
        threads.push(std::thread::Builder::new().name("hid".into()).spawn(move || i.run_leds(&s, &told.leds))?);
        let (i, s) = (inner.clone(), stack.clone());
        threads.push(std::thread::Builder::new().name("hid-le".into()).spawn(move || i.run_le(&s, &told.le))?);
        inner.wake_le();
        Ok(())
    }

    /// Before the stack stops: everything held is let go
    pub fn close(&self) {
        self.inner.close();
    }

    /// After the stack stopped, which ends whatever the threads wait for
    pub fn join(&self) {
        for t in std::mem::take(&mut *lock(&self.threads)) {
            if t.join().is_err() {
                tracing::error!("hid: a thread ended in a panic");
            }
        }
    }
}

impl State {
    /// What Windows sent the devices the bridge shows it
    fn flush_bridge(&mut self, stack: &Stack) {
        let Some(bridge) = self.engine.bridge.clone() else { return };
        while let Some((addr, service, report)) = bridge.take() {
            if !self.to_classic(stack, addr, &report) {
                self.to_le(stack, addr, service, report);
            }
        }
    }
}

impl StackHost {
    /// Of `f`, while the stack runs
    fn with_hid<R>(&self, f: impl FnOnce(&mut State) -> R) -> Option<R> {
        self.hid.as_ref()?.inner.update(|s| (!s.closed).then(|| f(s)))
    }

    fn end_pairing(&self, inner: &Inner, addr: Option<&Addr>, generation: Option<u32>) {
        if inner.update(|s| s.engine.pairing_end(addr, generation)).is_some_and(|t| !t.le) {
            self.stack.set_display(None);
        }
    }
}

impl Hid for StackHost {
    fn hid_enabled(&self) -> bool {
        self.hid.is_some()
    }

    fn hid_sink(&self) -> Option<Arc<dyn InputSink>> {
        self.hid.as_ref().map(|h| h.inner.update(|s| s.engine.sink.clone()))
    }

    fn hid_counters(&self) -> &Arc<HidCounters> {
        &self.hid_counters
    }

    fn hid_set_devices(&self, devices: Vec<Addr>, le_devices: Vec<LeAddr>) {
        let Some(hid) = &self.hid else { return };
        let gone = hid.inner.update(|s| {
            // Their keys are let go at once, not when the link is down
            let mut closing = 0;
            for l in s.links.iter_mut().filter(|l| !devices.contains(&l.addr)) {
                l.release(&s.engine);
                closing += 1;
            }
            tracing::debug!("hid: {} classic device(s) allowed, closing {closing} link(s)", devices.len());
            s.engine.classic.clone_from(&devices);
            let mut le_links = std::mem::take(&mut s.le_links);
            let off = |l: &LeLink| !le_devices.iter().any(|a| l.addrs().contains(&a.addr));
            le_links.iter_mut().filter(|l| off(l)).for_each(|l| s.release_le(l));
            let gone: Vec<u16> = le_links.iter().filter(|l| off(l)).map(|l| l.handle).collect();
            tracing::debug!("hid: {} LE device(s) allowed, closing {} link(s)", le_devices.len(), gone.len());
            s.le_links = le_links;
            s.engine.le = le_devices;
            let State { blocked, engine, .. } = s;
            blocked.retain(|a| engine.le_listed(a).is_some());
            gone
        });
        self.stack.hid_set_devices(devices.into_iter().map(BdAddr).collect());
        for handle in gone {
            // Its end is told; nobody waits for it here
            self.stack.le_disconnect(handle, Duration::ZERO);
        }
        hid.inner.wake_le();
    }

    fn hid_le_ready(&self) -> bool {
        self.with_hid(|s| s.has_le) == Some(true)
    }

    fn hid_le_unavailable(&self) -> bool {
        self.with_hid(|s| s.has_le) == Some(false)
    }

    fn hid_le_connect(&self, addr: LeAddr) -> Result<(), u8> {
        let off = status::COMMAND_DISALLOWED;
        self.with_hid(|s| {
            s.engine.le_listed(&addr.addr).ok_or(off)?;
            s.has_le.then_some(()).ok_or(UNSUPPORTED)?;
            s.blocked.retain(|a| *a != addr.addr);
            s.later.retain(|l| l.0 != addr.addr);
            Ok(())
        })
        .unwrap_or(Err(off))?;
        self.hid.iter().for_each(|h| h.inner.wake_le());
        Ok(())
    }

    fn hid_connect(&self, addr: Addr) -> Result<(), u8> {
        let is_new = self.with_hid(|s| {
            let is_new = s.links.iter().all(|l| l.addr != addr);
            s.engine.classic.contains(&addr).then(|| {
                if is_new {
                    s.links.push(Link::new(addr));
                }
                is_new
            })
        });
        if is_new.flatten().ok_or(status::COMMAND_DISALLOWED)? {
            self.stack.hid_connect(BdAddr(addr));
        }
        Ok(())
    }

    fn hid_virtual_keyboard(&self, addr: Option<Addr>) {
        let Some(hid) = &self.hid else { return };
        match addr {
            Some(addr) => drop(hid.inner.leds.send(Wake::Virtual(addr))),
            None => hid.inner.update(State::remove_usb),
        }
    }

    fn hid_pairing_begin(&self, addr: Addr, le: bool) -> u32 {
        let Some(hid) = &self.hid else { return 0 };
        self.end_pairing(&hid.inner, None, None);
        let generation = hid.inner.update(|s| s.engine.pairing_begin(addr, le));
        if !le {
            self.stack.set_display(Some(BdAddr(addr)));
        }
        generation
    }

    fn hid_pairing_end(&self, addr: Addr, generation: Option<u32>) {
        if let Some(hid) = &self.hid {
            self.end_pairing(&hid.inner, Some(&addr), generation);
        }
    }

    fn hid_connected(&self) -> Vec<Addr> {
        self.hid.as_ref().map(|h| h.inner.update(|s| s.engine.connected.clone())).unwrap_or_default()
    }
}
