//! What keyboards and mice of both transports share: the list, the counters,
//! passing input on or only counting it, what the core is told, the report
//! descriptors kept per device, and the device being added. The rules are
//! bt-host's.
//!
//! Nothing here logs what was typed or moved, nor an address: counts only.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use bt_api::hid::Passkey;
use bt_api::{HidEvent, HostEvent, LeAddr};
use bt_config::HidConfig;
use bt_store::hid_files::{self, KeptReport};
use bt_store::saver::Saver;
use hid_input::{Decoder, InputEvent, InputKind};
use hid_types::{DeviceId, DryRunSink, HidCounters, InputBridge, InputSink};

use crate::state::{Addr, Shared};

static GENERATION: AtomicU32 = AtomicU32::new(1);

/// A device's decoder and the descriptor it was made of
#[derive(Default)]
pub struct DeviceDecoder {
    descriptor: Vec<u8>,
    pub decoder: Option<Decoder>,
}

/// The device the user adds
pub struct Target {
    addr: Addr,
    pub le: bool,
    generation: u32,
    /// A number was shown (the UI is told when it goes away)
    shown: bool,
}

pub struct Engine {
    pub dry_run: bool,
    /// Devices allowed
    pub classic: Vec<Addr>,
    pub le: Vec<LeAddr>,
    pub counters: Arc<HidCounters>,
    shared: Arc<Shared>,
    descriptor_dir: Option<PathBuf>,
    /// Writes the files there: the stack's thread asks, or waits for the lock
    /// this is in
    saver: Option<Arc<Saver>>,
    /// Connected now, both kinds
    pub connected: Vec<Addr>,
    adding: Option<Target>,
    /// The keyboard lights to show (a `hid_input::leds` mask); None: none
    /// known yet, nothing is sent
    pub leds: Option<u8>,
    /// The lights follow Windows' lock keys (input goes to Windows)
    leds_from_windows: bool,
    /// Where the input goes
    pub sink: Arc<dyn InputSink>,
    /// [`HidConfig::bridge`]
    pub bridge: Option<Arc<dyn InputBridge>>,
}

/// The decoder of a report descriptor; None (logged) when it is not usable
fn decoder_from(descriptor: &[u8]) -> Option<Decoder> {
    Decoder::from_descriptor(descriptor)
        .inspect_err(|e| {
            tracing::warn!("hid: the report descriptor ({} bytes) cannot be used: {e}", descriptor.len());
        })
        .ok()
}

impl Engine {
    pub fn new(c: HidConfig, counters: Arc<HidCounters>, shared: Arc<Shared>, saver: Option<Arc<Saver>>) -> Engine {
        Engine {
            dry_run: c.dry_run,
            classic: c.devices,
            le: c.le_devices,
            counters,
            shared,
            descriptor_dir: c.descriptor_dir,
            saver,
            connected: Vec::new(),
            adding: None,
            leds: c.leds.filter(|_| c.dry_run).map(|m| m & hid_input::leds::ALL),
            leds_from_windows: !c.dry_run,
            sink: c.sink.unwrap_or_else(|| Arc::new(DryRunSink::default())),
            bridge: c.bridge,
        }
    }

    fn tell(&self, event: HidEvent) {
        self.shared.send(HostEvent::Hid(event));
    }

    // ---- the keyboard lights ----

    /// Reads Windows' lock keys from the sink, when the lights follow them
    pub fn poll_leds(&mut self) {
        if self.leds_from_windows
            && let Some(now) = self.sink.lock_keys()
        {
            self.leds = Some(now & hid_input::leds::ALL);
        }
    }

    /// `n` light reports went out
    pub fn leds_sent(&self, n: usize) {
        if n > 0 {
            self.counters.leds.fetch_add(n as u64, Ordering::Relaxed);
            tracing::debug!("hid: keyboard lights sent to {n} keyboard(s)");
        }
    }

    // ---- the devices ----

    /// An LE device on the list: the one it is listed as
    pub fn le_listed(&self, addr: &Addr) -> Option<LeAddr> {
        self.le.iter().find(|a| a.addr == *addr).copied()
    }

    /// An LE device on the list as `listed` (a resolvable private address)
    /// has `identity`: listed with that from now on, here and (the event) in
    /// the saved list. What is kept of it moves along.
    pub fn on_identity(&mut self, listed: LeAddr, identity: LeAddr) {
        if listed.addr == identity.addr || self.le_listed(&listed.addr).is_none() {
            return;
        }
        let known = self.le_listed(&identity.addr).is_some();
        self.le.retain(|a| a.addr != listed.addr || !known);
        for a in self.le.iter_mut().filter(|a| a.addr == listed.addr) {
            *a = identity;
        }
        if let Some(dir) = &self.descriptor_dir {
            match &self.saver {
                Some(saver) => hid_files::move_kept_files_later(dir, &listed.addr, &identity.addr, saver),
                None => hid_files::move_kept_files(dir, &listed.addr, &identity.addr),
            }
        }
        tracing::info!("hid: an LE keyboard or mouse is listed with its identity address from now on");
        self.tell(HidEvent::Identity { listed, identity });
    }

    /// A device is connected and its input is taken from now on
    pub fn on_connected(&mut self, addr: Addr) {
        if !self.connected.contains(&addr) {
            self.connected.push(addr);
        }
        if let Some(b) = &self.bridge {
            b.connected(addr);
        }
        self.tell(HidEvent::Connected(addr));
    }

    pub fn on_disconnected(&mut self, addr: Addr) {
        self.connected.retain(|a| *a != addr);
        if let Some(b) = &self.bridge {
            b.disconnected(addr);
        }
        self.tell(HidEvent::Disconnected(addr));
    }

    pub fn on_ready(&self, addr: Addr, kind: InputKind) {
        tracing::info!("hid: ready for input ({kind})");
        self.tell(HidEvent::Ready(addr, kind));
    }

    pub fn on_connect_failed(&self, addr: Addr, status: u8) {
        self.tell(HidEvent::ConnectFailed(addr, status));
    }

    pub fn refused(&self) {
        self.counters.refused.fetch_add(1, Ordering::Relaxed);
    }

    // ---- input ----

    /// Input of `from` reached Windows through a virtual USB device
    pub fn note_delivery(&self, from: Addr) {
        self.counters.reports.fetch_add(1, Ordering::Relaxed);
        self.counters.injected.fetch_add(1, Ordering::Relaxed);
        self.sink.note_delivery(from);
    }

    /// An input report of `from`, its ID first if it has IDs: whether the
    /// bridge took it. Nothing stays held through the sink then.
    pub fn bridged(&self, from: Addr, instance: usize, decoder: Option<&mut Decoder>, report: &[u8]) -> bool {
        let taken = self.bridge.as_ref().is_some_and(|b| b.report(from, instance as u16, report));
        if taken {
            self.release(decoder.filter(|d| d.any_held()));
            self.note_delivery(from);
        }
        taken
    }

    /// The Device ID of a device, read from it over LE
    pub fn identified(&self, addr: Addr, id: Option<DeviceId>) {
        if let Some(b) = &self.bridge {
            b.identify(addr, id);
        }
    }

    /// An input report of `from`: decoded and passed on, or counted as
    /// undecoded
    pub fn input(
        &self,
        from: Addr,
        decoder: Option<&mut Decoder>,
        report: impl FnOnce(&mut Decoder) -> Vec<InputEvent>,
    ) {
        self.counters.reports.fetch_add(1, Ordering::Relaxed);
        let Some(decoder) = decoder else {
            self.counters.undecoded.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let events = report(decoder);
        if !events.is_empty() {
            self.pass(Some(from), &events);
        }
    }

    /// Lets go of everything a decoder still holds
    pub fn release(&self, decoder: Option<&mut Decoder>) {
        let events = decoder.map(Decoder::release_all).unwrap_or_default();
        if !events.is_empty() {
            tracing::debug!("hid: releasing {} held key(s) or button(s)", events.len());
            self.pass(None, &events);
        }
    }

    /// Windows gets the events through the sink (or they are only counted);
    /// `from`: the device whose report they were (None: a release)
    fn pass(&self, from: Option<Addr>, events: &[InputEvent]) {
        self.counters.events.fetch_add(events.len() as u64, Ordering::Relaxed);
        let injects = hid_input::inject::to_injects(events);
        if !injects.is_empty() {
            self.sink.pass(from, &injects, &self.counters);
        }
    }

    // ---- what is kept of a device ----

    /// The decoder of the descriptor kept from an earlier connection
    pub fn stored(&self, addr: &Addr, instance: usize) -> DeviceDecoder {
        let file = self.descriptor_dir.as_ref().map(|d| hid_files::descriptor_file(d, addr, instance));
        let Some(descriptor) = file.and_then(|f| hid_files::read_descriptor(&f)) else {
            return DeviceDecoder::default();
        };
        let decoder = decoder_from(&descriptor);
        tracing::debug!(
            "hid: kept report descriptor ({} bytes) {}",
            descriptor.len(),
            if decoder.is_some() { "used until the device sends its own" } else { "not usable" }
        );
        self.describe(addr, instance, &descriptor);
        DeviceDecoder { descriptor, decoder }
    }

    fn describe(&self, addr: &Addr, instance: usize, descriptor: &[u8]) {
        if let Some(b) = &self.bridge {
            b.descriptor(*addr, instance as u16, descriptor);
        }
    }

    /// The device's report descriptor as it sent it: a new decoder when it
    /// differs from the one in use (whose held keys are released first), and
    /// kept for the next connection
    pub fn learn(&self, addr: &Addr, instance: usize, current: &mut DeviceDecoder, descriptor: &[u8]) {
        self.describe(addr, instance, descriptor);
        if current.decoder.is_some() && current.descriptor == descriptor {
            return;
        }
        self.release(current.decoder.as_mut());
        current.decoder = decoder_from(descriptor);
        current.descriptor = descriptor.to_vec();
        if let Some(dir) = &self.descriptor_dir
            && current.decoder.is_some()
        {
            hid_files::save_descriptor(dir, addr, instance, descriptor, self.saver.as_ref());
        }
    }

    /// The report handles kept from the device's last connection
    pub fn kept_reports(&self, addr: &Addr) -> Vec<KeptReport> {
        self.descriptor_dir.as_ref().map(|d| hid_files::read_reports(d, addr)).unwrap_or_default()
    }

    /// Keeps the device's report handles for its next connection
    pub fn keep_reports(&self, addr: &Addr, reports: &[KeptReport]) {
        let Some(dir) = &self.descriptor_dir else { return };
        if self.kept_reports(addr) == reports {
            return;
        }
        tracing::debug!("hid: keeping {} report handle(s)", reports.len());
        hid_files::save_reports(dir, addr, reports, self.saver.as_ref());
    }

    // ---- the device being added ----
    //
    // Its pairing may show a six-digit number, which the user types on it.
    // Every other device pairs without one. The number is never logged: it
    // goes to the UI only.

    /// The user adds `addr`. One device at a time; one before it ended.
    pub fn pairing_begin(&mut self, addr: Addr, le: bool) -> u32 {
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        self.adding = Some(Target { addr, le, generation, shown: false });
        tracing::info!("hid: pairing the new {} device may show a number", if le { "LE" } else { "classic" });
        generation
    }

    /// The device being added is one of `addrs` (as listed, or as connected)
    pub fn pairing_with(&self, addrs: &[Addr]) -> bool {
        self.adding.as_ref().is_some_and(|t| addrs.contains(&t.addr))
    }

    /// The stack has a number for the device being added: to the UI. False
    /// when it is not that device (nothing shown).
    pub fn passkey_shown(&mut self, addrs: &[Addr], passkey: Passkey) -> bool {
        let Some(t) = self.adding.as_mut().filter(|t| addrs.contains(&t.addr)) else { return false };
        t.shown = true;
        let addr = t.addr;
        tracing::info!("hid: showing the number to type on the new device");
        self.tell(HidEvent::Passkey(addr, passkey));
        true
    }

    /// The pairing with `addr` ended (None: whichever runs); with
    /// `generation`, only that window's. Gives the window that closed.
    pub fn pairing_end(&mut self, addr: Option<&Addr>, generation: Option<u32>) -> Option<Target> {
        let t = self
            .adding
            .take_if(|t| addr.is_none_or(|a| *a == t.addr) && generation.is_none_or(|g| g == t.generation))?;
        if t.shown {
            self.tell(HidEvent::PasskeyDone(t.addr));
        }
        tracing::debug!(
            "hid: pairing window of the new device closed (a number was {}shown)",
            if t.shown { "" } else { "not " }
        );
        Some(t)
    }
}
