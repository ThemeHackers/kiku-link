//! HID host (experimental, developer mode): keyboards and mice connected to
//! KikuLink's adapter, their input passed to Windows (issue #413).
//!
//! Dangerous by design: the input exists only while this process runs and
//! the stack is up. A device must be on the list the user made; anything
//! else that opens HID channels (classic) is refused, and an LE device that
//! is not on the list is never connected to. Every way out of a connection
//! (closed, switched off, stack exit) releases the keys and buttons still
//! held, or Windows would keep them pressed.
//!
//! [`HidEngine`] is what classic Bluetooth ([`HidHost`], BTstack's
//! hid_host) and LE ([`crate::le::modules::hogp`], HID over GATT) share: the
//! list, the counters, passing input to Windows or only counting it, the
//! connect / disconnect events and the report descriptors kept per device.
//!
//! Nothing here logs what was typed or moved, nor an address: counts only.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use btstack_sys::Stack;
use btstack_sys::consts::*;
use hid_input::sink::{DryRunSink, InputSink, StartVirtualKeyboard, VirtualKeyboard};
use hid_input::{Decoder, InputEvent, InputKind};
use hid_types::{DeviceId, InputBridge, ToDevice};

use crate::HostEvent;
use crate::events::{addr_at, le16, u8_at};
use crate::le::LeAddr;

use bt_store::hid_files;
pub(crate) use bt_store::hid_files::KeptReport;
pub use bt_store::hid_files::{descriptor_file, forget_descriptors, reports_file};
use bt_store::saver::Saver;

mod pairing;
pub use pairing::Passkey;
pub(crate) use pairing::{Pairing, next_pairing_generation};

pub use bt_config::HidConfig;

/// How often Windows' Num, Caps and Scroll Lock state is read, and the
/// keyboard lights brought up to date
pub(crate) const LEDS_TICK_MS: u32 = 150;
/// A device answers a feature request within this
const ANSWER_TIMEOUT: Duration = Duration::from_secs(3);
/// Reports for one device that wait for the ones before; past this the new
/// ones are dropped
const WAITING_MAX: usize = 32;

pub use bt_api::hid::{HidCounters, HidEvent};

/// The sink a stack with `config` passes input to: the one given, else
/// [`DryRunSink`]
pub fn sink_for(config: &HidConfig) -> Arc<dyn InputSink> {
    config.sink.clone().unwrap_or_else(|| Arc::new(DryRunSink::default()))
}

/// The decoder of a report descriptor; None (logged) when it is not usable
pub(crate) fn decoder_from(descriptor: &[u8]) -> Option<Decoder> {
    match Decoder::from_descriptor(descriptor) {
        Ok(d) => Some(d),
        Err(e) => {
            tracing::warn!("hid: the report descriptor ({} bytes) cannot be used: {e}", descriptor.len());
            None
        }
    }
}

/// A device's decoder and the descriptor it was made of
#[derive(Default)]
pub(crate) struct DeviceDecoder {
    descriptor: Vec<u8>,
    pub decoder: Option<Decoder>,
}

/// Snapshot of decoded HID input interval and rate metrics.
pub use bt_api::hid::HidProfilerSnapshot;

const PROFILER_WINDOW: usize = 256;
const PROFILER_MAX_ACTIVE_US: u128 = 250_000;

#[derive(Default)]
struct ProfilerState {
    reports: u64,
    last_at: Option<std::time::Instant>,
    intervals_us: std::collections::VecDeque<u32>,
    buckets: [u64; 4],
}

/// Tracks inter-report HID input intervals across Classic and BLE links.
#[derive(Default)]
pub struct HidProfiler {
    inner: std::sync::Mutex<ProfilerState>,
}

impl HidProfiler {
    pub fn record_now(&self) {
        self.record_at(std::time::Instant::now());
    }

    pub fn record_at(&self, now: std::time::Instant) {
        let mut s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        s.reports += 1;
        if let Some(prev) = s.last_at.replace(now) {
            let us = now.saturating_duration_since(prev).as_micros();
            if us <= PROFILER_MAX_ACTIVE_US {
                let us = us as u32;
                if s.intervals_us.len() >= PROFILER_WINDOW {
                    s.intervals_us.pop_front();
                }
                s.intervals_us.push_back(us);
                let bucket = match us {
                    0..=10_000 => 0,
                    10_001..=20_000 => 1,
                    20_001..=40_000 => 2,
                    _ => 3,
                };
                s.buckets[bucket] += 1;
            }
        }
    }

    pub fn snapshot(&self) -> HidProfilerSnapshot {
        self.snapshot_at(std::time::Instant::now())
    }

    pub fn snapshot_at(&self, now: std::time::Instant) -> HidProfilerSnapshot {
        let s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if s.intervals_us.is_empty() {
            return HidProfilerSnapshot { reports: s.reports, buckets: s.buckets, ..HidProfilerSnapshot::default() };
        }
        let mut sorted: Vec<u32> = s.intervals_us.iter().copied().collect();
        sorted.sort_unstable();
        let sum: u64 = sorted.iter().map(|&v| u64::from(v)).sum();
        let avg_ms = (sum as f64 / sorted.len() as f64 / 1000.0) as f32;
        let max_ms = (*sorted.last().unwrap_or(&0) as f64 / 1000.0) as f32;
        let p99_idx = ((sorted.len() * 99) / 100).min(sorted.len() - 1);
        let p99_ms = (sorted[p99_idx] as f64 / 1000.0) as f32;
        let active = s.last_at.is_some_and(|t| now.saturating_duration_since(t) <= std::time::Duration::from_secs(1));
        let rate_hz = if active && avg_ms > 0.0 { 1000.0 / avg_ms } else { 0.0 };
        HidProfilerSnapshot { reports: s.reports, rate_hz, avg_ms, p99_ms, max_ms, buckets: s.buckets }
    }

    pub fn reset(&self) {
        let mut s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        *s = ProfilerState::default();
    }
}

/// The engine both HID transports share (on the BTstack thread)
pub(crate) type SharedHid = Rc<RefCell<HidEngine>>;

pub(crate) struct HidEngine {
    dry_run: bool,
    /// Classic devices allowed
    pub classic: Vec<[u8; 6]>,
    /// LE devices allowed
    pub le: Vec<LeAddr>,
    counters: Arc<HidCounters>,
    profiler: Arc<HidProfiler>,
    events: Sender<HostEvent>,
    descriptor_dir: Option<PathBuf>,
    /// Writes the files there; None: the BTstack thread does
    saver: Option<Arc<Saver>>,
    /// Connected now, both kinds
    connected: Vec<[u8; 6]>,
    /// The device the user adds, which may show a passkey (pairing.rs)
    pairing: Pairing,
    /// The keyboard lights to show (a hid_input::leds mask); None: none
    /// known yet, nothing is sent
    leds: Option<u8>,
    /// The lights follow Windows' lock keys (input goes to Windows)
    leds_from_windows: bool,
    /// Where the input goes ([`InputSink`])
    sink: Arc<dyn InputSink>,
    /// [`HidConfig::bridge`]
    bridge: Option<Arc<dyn InputBridge>>,
    /// Has the run loop look at what waits for the devices, later
    kick: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl HidEngine {
    pub fn new(
        config: Option<&HidConfig>,
        counters: Arc<HidCounters>,
        events: Sender<HostEvent>,
        saver: Option<Arc<Saver>>,
    ) -> SharedHid {
        Self::new_shared(config, counters, Arc::default(), events, saver)
    }

    pub fn new_shared(
        config: Option<&HidConfig>,
        counters: Arc<HidCounters>,
        profiler: Arc<HidProfiler>,
        events: Sender<HostEvent>,
        saver: Option<Arc<Saver>>,
    ) -> SharedHid {
        let c = config.cloned().unwrap_or_default();
        let sink = sink_for(&c);
        Rc::new(RefCell::new(HidEngine {
            dry_run: c.dry_run,
            classic: c.devices,
            le: c.le_devices,
            counters,
            profiler,
            events,
            descriptor_dir: c.descriptor_dir,
            saver,
            connected: Vec::new(),
            pairing: Pairing::default(),
            leds: if c.dry_run { c.leds.map(|m| m & hid_input::leds::ALL) } else { None },
            leds_from_windows: !c.dry_run,
            sink,
            bridge: c.bridge,
            kick: None,
        }))
    }

    /// The keyboard lights to show; None: nothing to send
    pub fn leds(&self) -> Option<u8> {
        self.leds
    }

    /// Reads Windows' lock keys from the sink (when the lights follow
    /// them; the input helper reports them, the local sink reads them):
    /// true when the lights changed
    pub fn poll_leds(&mut self) -> bool {
        if !self.leds_from_windows {
            return false;
        }
        let Some(now) = self.sink.lock_keys().map(|m| m & hid_input::leds::ALL) else { return false };
        self.leds.replace(now) != Some(now)
    }

    /// `n` light reports went out
    pub fn leds_sent(&self, n: usize) {
        if n > 0 {
            self.counters.leds.fetch_add(n as u64, Ordering::Relaxed);
            tracing::debug!("hid: keyboard lights sent to {n} keyboard(s)");
        }
    }

    /// The stack starts: `kick` has its run loop send what waits for devices
    pub fn start_bridge(&mut self, kick: impl Fn() + Send + Sync + 'static) {
        let Some(bridge) = &self.bridge else { return };
        let kick = Arc::new(kick);
        self.kick = Some(kick.clone());
        bridge.start(Box::new(move || kick()));
    }

    pub fn bridge(&self) -> Option<Arc<dyn InputBridge>> {
        self.bridge.clone()
    }

    pub fn counters(&self) -> &HidCounters {
        &self.counters
    }

    pub fn dry_run(&self) -> bool {
        self.dry_run
    }

    pub fn connected(&self) -> Vec<[u8; 6]> {
        self.connected.clone()
    }

    /// An LE device on the list: the one it is listed as
    pub fn le_listed(&self, addr: &[u8; 6]) -> Option<LeAddr> {
        self.le.iter().find(|a| a.addr == *addr).copied()
    }

    /// An LE device on the list as `listed` (a resolvable private address)
    /// has `identity`: listed with that from now on, here and (the event)
    /// in the saved list. Its kept report descriptors move along.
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
        let _ = self.events.send(HostEvent::Hid(HidEvent::Identity { listed, identity }));
    }

    /// A device is connected and its input is taken from now on
    pub fn on_connected(&mut self, addr: [u8; 6]) {
        if !self.connected.contains(&addr) {
            self.connected.push(addr);
        }
        if let Some(b) = &self.bridge {
            b.connected(addr);
        }
        let _ = self.events.send(HostEvent::Hid(HidEvent::Connected(addr)));
    }

    pub fn on_disconnected(&mut self, addr: [u8; 6]) {
        self.connected.retain(|a| *a != addr);
        if let Some(b) = &self.bridge {
            b.disconnected(addr);
        }
        let _ = self.events.send(HostEvent::Hid(HidEvent::Disconnected(addr)));
    }

    /// A device is ready for input (see [`HidEvent::Ready`])
    pub fn on_ready(&self, addr: [u8; 6], kind: InputKind) {
        tracing::info!("hid: ready for input ({kind})");
        let _ = self.events.send(HostEvent::Hid(HidEvent::Ready(addr, kind)));
    }

    pub fn on_connect_failed(&self, addr: [u8; 6], status: u8) {
        let _ = self.events.send(HostEvent::Hid(HidEvent::ConnectFailed(addr, status)));
    }

    /// The stack stops: nobody is connected any more (the service learns it
    /// from the stack stopping)
    pub fn clear_connected(&mut self) {
        for addr in self.connected.drain(..) {
            self.bridge.iter().for_each(|b| b.disconnected(addr));
        }
        self.sink.release_all();
    }

    /// Input of `from` reached Windows through a virtual USB device
    pub fn note_delivery(&self, from: [u8; 6]) {
        self.counters.reports.fetch_add(1, Ordering::Relaxed);
        self.counters.injected.fetch_add(1, Ordering::Relaxed);
        self.sink.note_delivery(from);
    }

    /// An input report of `from`, its ID first if it has IDs: whether the
    /// bridge took it. Nothing stays held through the sink then.
    pub fn bridged(&self, from: [u8; 6], instance: usize, decoder: Option<&mut Decoder>, report: &[u8]) -> bool {
        let taken = self.bridge.as_ref().is_some_and(|b| b.report(from, instance as u16, report));
        if taken {
            self.release(decoder.filter(|d| d.any_held()));
            self.note_delivery(from);
        }
        taken
    }

    /// The Device ID of a device, read from it over LE
    pub fn identified(&self, addr: [u8; 6], id: Option<DeviceId>) {
        if let Some(b) = &self.bridge {
            b.identify(addr, id);
        }
    }

    /// An input report of `from`: decoded and passed on, or counted as
    /// undecoded
    pub fn input(
        &self,
        from: [u8; 6],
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
            self.profiler.record_now();
            self.pass(Some(from), &events);
        }
    }

    /// Lets go of everything a decoder still holds
    pub fn release(&self, decoder: Option<&mut Decoder>) {
        let events = decoder.map(|d| d.release_all()).unwrap_or_default();
        if !events.is_empty() {
            tracing::debug!("hid: releasing {} held key(s) or button(s)", events.len());
            self.pass(None, &events);
        }
    }

    pub fn refused(&self) {
        self.counters.refused.fetch_add(1, Ordering::Relaxed);
    }

    /// Windows gets the events through the sink (or they are only counted);
    /// `from`: the device whose report they were (None: a release)
    pub fn pass(&self, from: Option<[u8; 6]>, events: &[InputEvent]) {
        self.counters.events.fetch_add(events.len() as u64, Ordering::Relaxed);
        let injects = hid_input::inject::to_injects(events);
        if !injects.is_empty() {
            self.sink.pass(from, &injects, &self.counters);
        }
    }

    /// The decoder of the descriptor kept from an earlier connection
    pub fn stored(&self, addr: &[u8; 6], instance: usize) -> DeviceDecoder {
        let Some(file) = self.descriptor_dir.as_ref().map(|d| descriptor_file(d, addr, instance)) else {
            return DeviceDecoder::default();
        };
        let Some(descriptor) = hid_files::read_descriptor(&file) else { return DeviceDecoder::default() };
        let decoder = decoder_from(&descriptor);
        tracing::debug!(
            "hid: kept report descriptor ({} bytes) {}",
            descriptor.len(),
            if decoder.is_some() { "used until the device sends its own" } else { "not usable" }
        );
        self.describe(addr, instance, &descriptor);
        DeviceDecoder { descriptor, decoder }
    }

    fn describe(&self, addr: &[u8; 6], instance: usize, descriptor: &[u8]) {
        if let Some(b) = &self.bridge {
            b.descriptor(*addr, instance as u16, descriptor);
        }
    }

    /// The device's report descriptor as it sent it: a new decoder when it
    /// differs from the one in use (whose held keys are released first), and
    /// kept for the next connection
    pub fn learn(&self, addr: &[u8; 6], instance: usize, current: &mut DeviceDecoder, descriptor: &[u8]) {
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

    /// The report handles kept from the device's last connection; empty
    /// when none are
    pub(crate) fn kept_reports(&self, addr: &[u8; 6]) -> Vec<KeptReport> {
        self.descriptor_dir.as_ref().map(|d| hid_files::read_reports(d, addr)).unwrap_or_default()
    }

    /// Keeps the device's report handles for its next connection (unless
    /// they are kept already)
    pub(crate) fn keep_reports(&self, addr: &[u8; 6], reports: &[KeptReport]) {
        let Some(dir) = &self.descriptor_dir else { return };
        if self.kept_reports(addr) == reports {
            return;
        }
        tracing::debug!("hid: keeping {} report handle(s)", reports.len());
        hid_files::save_reports(dir, addr, reports, self.saver.as_ref());
    }
}

struct Link {
    addr: [u8; 6],
    opened: bool,
    decoder: DeviceDecoder,
    /// HidEvent::Ready went out for this connection
    ready: bool,
    /// Reports Windows sent it that wait for BTstack, which takes one at a
    /// time
    waiting: VecDeque<ToDevice>,
    /// A feature report was set, or asked for (its ID), and when
    asked: Option<(Option<u8>, Instant)>,
}

impl Link {
    fn new(addr: [u8; 6]) -> Link {
        Link {
            addr,
            opened: false,
            decoder: DeviceDecoder::default(),
            ready: false,
            waiting: VecDeque::new(),
            asked: None,
        }
    }

    /// Ready for input once its channels are open and its descriptor is
    /// known (or turned out to be unusable): told once
    fn ready_now(&mut self, engine: &HidEngine, descriptor_done: bool) {
        if self.ready || !self.opened || (self.decoder.decoder.is_none() && !descriptor_done) {
            return;
        }
        self.ready = true;
        engine.on_ready(self.addr, self.decoder.decoder.as_ref().map(Decoder::kind).unwrap_or_default());
    }
}

/// Classic Bluetooth keyboards and mice (BTstack's hid_host)
pub(crate) struct HidHost {
    /// hid_host_init ran on this stack
    initialized: bool,
    engine: SharedHid,
    /// By hid_cid
    links: HashMap<u16, Link>,
    /// The keyboard lights each link was sent last, by hid_cid
    leds_sent: HashMap<u16, u8>,
    /// The virtual USB keyboard ([`HidConfig::virtual_keyboard`], developer
    /// mode): Windows sees this one keyboard as a USB Magic Keyboard
    usb: Option<UsbKeyboard>,
    /// [`HidConfig::virtual_keyboard`]
    start_usb: Option<StartVirtualKeyboard>,
}

/// The keyboard Windows sees as a USB device, and that device
struct UsbKeyboard {
    addr: [u8; 6],
    bridge: Box<dyn VirtualKeyboard>,
    /// What the keyboard held through SendInput was let go when its input
    /// moved to the USB device
    released: bool,
}

impl HidHost {
    pub fn new(engine: SharedHid, start_usb: Option<StartVirtualKeyboard>) -> HidHost {
        engine.borrow().counters().active.store(false, Ordering::Release);
        HidHost { initialized: false, engine, links: HashMap::new(), leds_sent: HashMap::new(), usb: None, start_usb }
    }

    /// The connected keyboard `addr` is shown to Windows as a virtual USB
    /// keyboard from now on (None: no keyboard is). The core asks for it
    /// only for a model the virtual keyboard can stand for (by its Device ID
    /// record); one keyboard at a time, never in dry run. Without usbip-win2 the keyboard stays on SendInput.
    pub fn virtual_keyboard(&mut self, addr: Option<[u8; 6]>) {
        let Some(addr) = addr else {
            if self.usb.take().is_some() {
                tracing::info!("hid: virtual USB keyboard removed");
            }
            return;
        };
        if self.usb.is_some() || self.engine.borrow().dry_run() {
            return;
        }
        if !self.links.values().any(|l| l.addr == addr && l.opened) {
            return;
        }
        let Some(bridge) = self.start_usb.and_then(|start| start()) else { return };
        self.usb = Some(UsbKeyboard { addr, bridge, released: false });
    }

    /// Output reports Windows sent to the virtual keyboard (lights, Apple
    /// vendor reports): to that keyboard only
    pub fn flush_usb_output(&mut self, stack: &Stack) {
        let Some(usb) = &self.usb else { return };
        while let Some(report) = usb.bridge.take_output() {
            let (id, data) = match report.split_first() {
                Some((&id, rest)) if !rest.is_empty() => (Some(id), rest),
                Some(_) => (None, report.as_slice()),
                None => continue,
            };
            for (&cid, _) in self.links.iter().filter(|(_, l)| l.addr == usb.addr && l.opened) {
                let status = stack.hid_host_send_output(cid, id, data);
                if status != 0 {
                    tracing::debug!("hid: USB output report not sent (0x{status:02X})");
                }
            }
        }
    }

    /// A report Windows sent a device the bridge shows it; gives it back if
    /// that is not a classic one that is connected
    pub fn send_to(&mut self, stack: &Stack, addr: [u8; 6], report: ToDevice) -> Option<ToDevice> {
        let found = self.links.iter_mut().find(|(_, l)| l.addr == addr && l.opened);
        let Some((&cid, link)) = found else { return Some(report) };
        if link.waiting.len() < WAITING_MAX {
            link.waiting.push_back(report);
        } else {
            tracing::debug!("hid: a report for a device was dropped: too many wait");
        }
        self.send_waiting(stack, cid);
        None
    }

    /// The reports that wait, as far as BTstack takes them now. It does not
    /// tell when one went out: this is tried again with every input report
    /// and at every tick of the lights.
    fn send_waiting(&mut self, stack: &Stack, cid: u16) {
        let Some(link) = self.links.get_mut(&cid) else { return };
        if link.asked.is_some_and(|(_, at)| at.elapsed() > ANSWER_TIMEOUT) {
            stack.hid_host_give_up(cid);
            self.answered(cid, None);
        }
        while let Some(link) = self.links.get_mut(&cid)
            && link.asked.is_none()
            && !link.waiting.is_empty()
            && stack.hid_host_idle(cid)
        {
            let Some(report) = link.waiting.pop_front() else { return };
            let some = |id: u8| (id != 0).then_some(id);
            let (status, asked) = match &report {
                ToDevice::Output { id, data } => (stack.hid_host_send_output(cid, some(*id), data), None),
                ToDevice::SetFeature { id, data } => (stack.hid_host_set_feature(cid, some(*id), data), Some(None)),
                ToDevice::GetFeature { id } => (stack.hid_host_get_feature(cid, some(*id)), Some(Some(*id))),
            };
            link.asked = asked.map(|get| (get, Instant::now()));
            if status != 0 {
                tracing::debug!("hid: a report was not sent to its device (0x{status:02X})");
                self.answered(cid, None);
            }
        }
    }

    /// The device answered what it was asked; `report`: the feature report,
    /// its ID first if it has IDs
    fn answered(&mut self, cid: u16, report: Option<&[u8]>) {
        let Some(link) = self.links.get_mut(&cid) else { return };
        let (asked, addr) = (link.asked.take(), link.addr);
        self.kick();
        let Some((Some(id), _)) = asked else { return };
        let data = report.and_then(|r| if id == 0 { Some(r) } else { r.strip_prefix(&[id]) });
        if let Some(b) = self.engine.borrow().bridge() {
            b.feature(addr, 0, id, data);
        }
    }

    /// BTstack takes the next report only once it is done with this event
    fn kick(&self) {
        if let Some(kick) = &self.engine.borrow().kick {
            kick();
        }
    }

    pub fn send_all_waiting(&mut self, stack: &Stack) {
        let waits = self.links.iter().filter(|(_, l)| !l.waiting.is_empty() || l.asked.is_some());
        for cid in waits.map(|(&cid, _)| cid).collect::<Vec<_>>() {
            self.send_waiting(stack, cid);
        }
    }

    /// Sends the keyboard lights to every connected keyboard that was not
    /// sent them yet (or other ones): once after it connects, and whenever
    /// they change
    pub fn sync_leds(&mut self, stack: &Stack) {
        let Some(mask) = self.engine.borrow().leds() else { return };
        let mut sent = 0;
        // Windows sends the virtual keyboard's lights itself
        let bridged = self.usb.as_ref().map(|u| u.addr);
        for (&cid, link) in self.links.iter().filter(|(_, l)| l.opened && Some(l.addr) != bridged) {
            if self.leds_sent.get(&cid) == Some(&mask) {
                continue;
            }
            let Some(out) = link.decoder.decoder.as_ref().and_then(|d| d.leds()) else { continue };
            let id = (out.report_id != 0).then_some(out.report_id);
            match stack.hid_host_send_output(cid, id, &out.report(mask)) {
                0 => {
                    self.leds_sent.insert(cid, mask);
                    sent += 1;
                }
                // Tried again at the next tick
                status => tracing::debug!("hid: the keyboard lights were not sent (0x{status:02X})"),
            }
        }
        self.engine.borrow().leds_sent(sent);
    }

    /// After l2cap_init and sdp_init
    pub fn stack_init(&mut self, stack: &Stack) {
        stack.hid_host_init();
        self.initialized = true;
        let e = self.engine.borrow();
        e.counters().active.store(true, Ordering::Release);
        tracing::warn!(
            "HID host is on (experimental): {} keyboard(s) or mice may connect ({} over LE), their input {}",
            e.classic.len() + e.le.len(),
            e.le.len(),
            if e.dry_run() { "is only counted" } else { "goes to Windows" }
        );
    }

    pub fn connected(&self) -> Vec<[u8; 6]> {
        self.engine.borrow().connected()
    }

    pub(crate) fn allowed(&self, addr: &[u8; 6]) -> bool {
        self.engine.borrow().classic.contains(addr)
    }

    /// The classic devices that may connect from now on; the links of the
    /// others are closed
    pub fn set_devices(&mut self, stack: &Stack, devices: Vec<[u8; 6]>) {
        self.engine.borrow_mut().classic = devices;
        let gone: Vec<u16> = self.links.iter().filter(|(_, l)| !self.allowed(&l.addr)).map(|(&cid, _)| cid).collect();
        tracing::debug!(
            "hid: {} classic device(s) allowed, closing {} link(s)",
            self.engine.borrow().classic.len(),
            gone.len()
        );
        for cid in gone {
            self.release(cid);
            stack.hid_host_disconnect(cid);
        }
    }

    /// Opens the channels to a device on the list
    pub fn connect(&mut self, stack: &Stack, addr: [u8; 6]) -> Result<(), u8> {
        if !self.initialized || !self.allowed(&addr) {
            return Err(ERROR_CODE_COMMAND_DISALLOWED);
        }
        if self.links.values().any(|l| l.addr == addr) {
            return Ok(());
        }
        let cid = stack.hid_host_connect(&addr)?;
        self.links.insert(cid, Link::new(addr));
        Ok(())
    }

    pub fn disconnect(&mut self, stack: &Stack, addr: [u8; 6]) {
        let cids: Vec<u16> = self.links.iter().filter(|(_, l)| l.addr == addr).map(|(&cid, _)| cid).collect();
        for cid in cids {
            self.release(cid);
            stack.hid_host_disconnect(cid);
        }
    }

    /// The stack is going down: nothing may stay pressed
    pub fn stop(&mut self) {
        let cids: Vec<u16> = self.links.keys().copied().collect();
        for cid in cids {
            self.release(cid);
        }
        self.links.clear();
        self.leds_sent.clear();
        self.usb = None;
        let mut e = self.engine.borrow_mut();
        e.clear_connected();
        e.counters().active.store(false, Ordering::Release);
    }

    /// Lets go of everything the device at `cid` still holds
    fn release(&mut self, cid: u16) {
        if let Some(link) = self.links.get_mut(&cid) {
            self.engine.borrow().release(link.decoder.decoder.as_mut());
        }
    }

    /// HCI_EVENT_HID_META
    pub fn on_event(&mut self, stack: &Stack, p: &[u8]) {
        let (Some(sub), Some(cid)) = (u8_at(p, 2), le16(p, 3)) else { return };
        match sub {
            HID_SUBEVENT_REPORT => {
                self.on_report(cid, p);
                self.send_waiting(stack, cid);
            }
            HID_SUBEVENT_GET_REPORT_RESPONSE => {
                let ok = u8_at(p, 5) == Some(0);
                let report = le16(p, 6).and_then(|len| p.get(8..8 + usize::from(len))).filter(|_| ok);
                self.answered(cid, report);
            }
            HID_SUBEVENT_SET_REPORT_RESPONSE => self.answered(cid, None),
            HID_SUBEVENT_INCOMING_CONNECTION => {
                let Some(addr) = addr_at(p, 5) else { return };
                let known = self.allowed(&addr);
                if !known {
                    self.engine.borrow().refused();
                }
                tracing::info!(
                    "hid: a device opens its channels, {}",
                    if known { "accepted" } else { "refused (not on the list)" }
                );
                let status = stack.hid_host_accept(cid, known);
                if known && status == 0 {
                    self.links.insert(cid, Link::new(addr));
                } else if status != 0 {
                    tracing::warn!("hid: answering the device failed (0x{status:02X})");
                }
            }
            HID_SUBEVENT_CONNECTION_OPENED => {
                let (Some(status), Some(addr)) = (u8_at(p, 5), addr_at(p, 6)) else { return };
                if status != 0 {
                    tracing::warn!("hid: connection failed (0x{status:02X})");
                    self.links.remove(&cid);
                    self.engine.borrow().on_connect_failed(addr, status);
                    return;
                }
                // Refused devices never get here; one closed in between does
                if !self.allowed(&addr) {
                    stack.hid_host_disconnect(cid);
                    return;
                }
                let engine = self.engine.clone();
                let link = self.links.entry(cid).or_insert_with(|| Link::new(addr));
                link.opened = true;
                // The descriptor can be there before the channels are; else
                // the one kept from the last connection decodes until it is
                // (a device that connects by itself sends input at once)
                match stack.hid_host_descriptor(cid) {
                    Some(d) => engine.borrow().learn(&addr, 0, &mut link.decoder, &d),
                    None if link.decoder.decoder.is_none() => link.decoder = engine.borrow().stored(&addr, 0),
                    None => {}
                }
                let usable = link.decoder.decoder.is_some();
                tracing::info!(
                    "hid: connected ({} link(s)), report descriptor {}",
                    self.links.len(),
                    if usable { "known" } else { "not read yet" }
                );
                engine.borrow_mut().on_connected(addr);
                if let Some(link) = self.links.get_mut(&cid) {
                    link.ready_now(&engine.borrow(), false);
                }
                self.sync_leds(stack);
            }
            HID_SUBEVENT_DESCRIPTOR_AVAILABLE => {
                let status = u8_at(p, 5).unwrap_or(0xFF);
                let descriptor = if status == 0 { stack.hid_host_descriptor(cid) } else { None };
                let engine = self.engine.clone();
                if let Some(link) = self.links.get_mut(&cid) {
                    if let Some(d) = &descriptor {
                        engine.borrow().learn(&link.addr, 0, &mut link.decoder, d);
                    }
                    tracing::info!(
                        "hid: report descriptor status 0x{status:02X}, {}",
                        if link.decoder.decoder.is_some() {
                            "usable"
                        } else {
                            "not usable: input of this device is dropped"
                        }
                    );
                    link.ready_now(&engine.borrow(), true);
                }
                self.sync_leds(stack);
            }
            HID_SUBEVENT_CONNECTION_CLOSED => {
                self.release(cid);
                self.leds_sent.remove(&cid);
                stack.hid_host_output_closed(cid);
                if let Some(link) = self.links.remove(&cid) {
                    tracing::info!("hid: disconnected ({} link(s) left)", self.links.len());
                    // Windows sees the virtual keyboard unplugged too
                    if self.usb.as_ref().is_some_and(|u| u.addr == link.addr) {
                        self.virtual_keyboard(None);
                    }
                    if link.opened {
                        self.engine.borrow_mut().on_disconnected(link.addr);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_report(&mut self, cid: u16, p: &[u8]) {
        let Some(len) = le16(p, 5) else { return };
        let Some(report) = p.get(7..7 + len as usize) else { return };
        // The HID header: DATA, input report
        let Some((&0xA1, data)) = report.split_first() else { return };
        let Some(addr) = self.links.get(&cid).filter(|l| l.opened).map(|l| l.addr) else {
            self.engine.borrow().counters().reports.fetch_add(1, Ordering::Relaxed);
            return;
        };
        // The virtual USB keyboard takes this keyboard's reports once
        // Windows reads them; until then, and for every other device,
        // SendInput. If the bridge stops being live, reset `released` so a
        // future reattach releases any keys pressed meanwhile via SendInput.
        let usb_live = if let Some(u) = self.usb.as_mut().filter(|u| u.addr == addr) {
            if u.bridge.live() {
                let first = !u.released;
                u.released = true;
                Some(first)
            } else {
                u.released = false;
                None
            }
        } else {
            None
        };
        if let Some(first) = usb_live {
            // Nothing stays held through SendInput once the device has the keys
            if first {
                self.release(cid);
            }
            if let Some(usb) = self.usb.as_ref() {
                usb.bridge.push_report(data);
                self.engine.borrow().note_delivery(addr);
                return;
            }
        }
        let Some(link) = self.links.get_mut(&cid) else { return };
        let engine = self.engine.borrow();
        if !engine.bridged(addr, 0, link.decoder.decoder.as_mut(), data) {
            engine.input(addr, link.decoder.decoder.as_mut(), |d| d.decode(data));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors_are_kept_per_device_and_forgotten() {
        let dir = std::env::temp_dir().join(format!("bc-hid-desc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (tx, _rx) = std::sync::mpsc::channel();
        let config = HidConfig { dry_run: true, descriptor_dir: Some(dir.clone()), ..HidConfig::default() };
        let engine = HidEngine::new(Some(&config), Arc::default(), tx, None);
        let a = [0, 0x11, 0x22, 0x33, 0x44, 0x55];
        // A keyboard without report IDs: modifiers, reserved, 6 keys
        let keyboard = [
            0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01,
            0x95, 0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x26, 0xFF,
            0x00, 0x05, 0x07, 0x19, 0x00, 0x2A, 0xFF, 0x00, 0x81, 0x00, 0xC0,
        ];
        assert!(engine.borrow().stored(&a, 0).decoder.is_none());
        let mut d = DeviceDecoder::default();
        engine.borrow().learn(&a, 0, &mut d, &keyboard);
        assert!(d.decoder.is_some());
        engine.borrow().learn(&a, 1, &mut DeviceDecoder::default(), &keyboard);
        assert!(engine.borrow().stored(&a, 0).decoder.is_some());
        assert!(descriptor_file(&dir, &a, 1).exists());
        // A key held, then the same descriptor again: the decoder stays
        engine.borrow().input(a, d.decoder.as_mut(), |d| d.decode(&[0, 0, 4, 0, 0, 0, 0, 0]));
        engine.borrow().learn(&a, 0, &mut d, &keyboard);
        assert!(d.decoder.as_ref().is_some_and(|d| d.any_held()));
        // Garbage in the file is not used
        std::fs::write(descriptor_file(&dir, &a, 0), [0xFF; 3]).unwrap();
        assert!(engine.borrow().stored(&a, 0).decoder.is_none());
        forget_descriptors(&dir, &a);
        assert!(!descriptor_file(&dir, &a, 0).exists() && !descriptor_file(&dir, &a, 1).exists());
        let c = engine.borrow().counters().events.load(Ordering::Relaxed);
        assert_eq!(c, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn report_handles_are_kept_moved_to_the_identity_and_forgotten() {
        let dir = std::env::temp_dir().join(format!("bc-hid-reports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (tx, rx) = std::sync::mpsc::channel();
        let rpa = LeAddr { addr: [0x4A, 0x11, 0x22, 0x33, 0x44, 0x55], addr_type: LeAddr::RANDOM };
        let identity = LeAddr { addr: [0x00, 0xA2, 0xD0, 0, 0, 5], addr_type: LeAddr::PUBLIC };
        let config = HidConfig {
            dry_run: true,
            le_devices: vec![rpa],
            descriptor_dir: Some(dir.clone()),
            ..HidConfig::default()
        };
        let engine = HidEngine::new(Some(&config), Arc::default(), tx, None);
        assert!(engine.borrow().kept_reports(&rpa.addr).is_empty());
        let reports = [
            KeptReport { instance: 0, value_handle: 0x12, id: 1, kind: 1 },
            KeptReport { instance: 0, value_handle: 0x16, id: 1, kind: 2 },
            KeptReport { instance: 1, value_handle: 0x31, id: 0, kind: 1 },
        ];
        engine.borrow().keep_reports(&rpa.addr, &reports);
        assert_eq!(engine.borrow().kept_reports(&rpa.addr), reports);
        std::fs::write(descriptor_file(&dir, &rpa.addr, 0), [1, 2, 3]).unwrap();
        // Paired: listed with its identity, the files move along
        engine.borrow_mut().on_identity(rpa, identity);
        assert_eq!(engine.borrow().le, [identity]);
        assert!(matches!(rx.try_recv(), Ok(HostEvent::Hid(HidEvent::Identity { listed, identity: i }))
            if listed == rpa && i == identity));
        assert!(engine.borrow().kept_reports(&rpa.addr).is_empty());
        assert_eq!(engine.borrow().kept_reports(&identity.addr), reports);
        assert!(descriptor_file(&dir, &identity.addr, 0).exists());
        // Bad lines are dropped, good ones read
        std::fs::write(reports_file(&dir, &identity.addr), "0 18 1 1\nx\n0 0 1 1\n0 20 1 9\n1 49 0 1 7\n2 50 3 1\n")
            .unwrap();
        let read = engine.borrow().kept_reports(&identity.addr);
        assert_eq!(read, [reports[0], KeptReport { instance: 2, value_handle: 50, id: 3, kind: 1 }]);
        forget_descriptors(&dir, &identity.addr);
        assert!(!reports_file(&dir, &identity.addr).exists());
        assert!(!descriptor_file(&dir, &identity.addr, 0).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The engine tells the sink whose input a batch is: only that
    /// device's delivery is recorded; releases and undecoded reports are
    /// nobody's
    #[test]
    fn delivery_is_tracked_per_device() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let config = HidConfig { dry_run: true, ..HidConfig::default() };
        let sink = sink_for(&config);
        let config = HidConfig { sink: Some(sink.clone()), ..config };
        let engine = HidEngine::new(Some(&config), Arc::default(), tx, None);
        let (a, b) = ([0, 1, 2, 3, 4, 5], [0, 1, 2, 3, 4, 6]);
        let mut d = Decoder::boot_keyboard();
        engine.borrow().input(b, None, |d| d.decode(&[0, 0, 4, 0, 0, 0, 0, 0]));
        assert_eq!(sink.delivered(&b), None, "undecoded");
        engine.borrow().input(a, Some(&mut d), |d| d.decode(&[0, 0, 4, 0, 0, 0, 0, 0]));
        assert!(sink.delivered(&a).is_some());
        assert_eq!(sink.delivered(&b), None);
        engine.borrow().release(Some(&mut d));
        assert_eq!(sink.delivered(&b), None);
        // A report with no change passes nothing
        let before = sink.delivered(&a);
        engine.borrow().input(a, Some(&mut d), |d| d.decode(&[0, 0, 0, 0, 0, 0, 0, 0]));
        assert_eq!(sink.delivered(&a), before);
    }

    #[test]
    fn a_link_is_ready_once_with_the_kind_of_its_descriptor() {
        let (tx, rx) = std::sync::mpsc::channel();
        let engine =
            HidEngine::new(Some(&HidConfig { dry_run: true, ..HidConfig::default() }), Arc::default(), tx, None);
        let a = [0, 1, 2, 3, 4, 5];
        let mut link = Link::new(a);
        // Not open yet, then open without a descriptor: not ready
        link.ready_now(&engine.borrow(), true);
        link.opened = true;
        link.ready_now(&engine.borrow(), false);
        assert!(rx.try_recv().is_err());
        link.decoder.decoder = Some(Decoder::boot_mouse());
        link.ready_now(&engine.borrow(), false);
        link.ready_now(&engine.borrow(), true);
        let ready: Vec<_> = rx.try_iter().collect();
        assert!(matches!(&ready[..], [HostEvent::Hid(HidEvent::Ready(x, k))] if *x == a && k.pointer && !k.keyboard));
        // An unusable descriptor: ready, as neither
        let mut bad = Link::new(a);
        bad.opened = true;
        bad.ready_now(&engine.borrow(), true);
        assert!(matches!(rx.try_recv(), Ok(HostEvent::Hid(HidEvent::Ready(_, k))) if k == InputKind::default()));
    }

    #[test]
    fn dry_run_lights_come_from_the_test_hook() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let config = HidConfig { dry_run: true, leds: Some(0xFD), ..HidConfig::default() };
        let engine = HidEngine::new(Some(&config), Arc::default(), tx.clone(), None);
        // Only the lights there are
        assert_eq!(engine.borrow().leds(), Some(0x05));
        // Windows' lock keys are never read in dry run
        assert!(!engine.borrow_mut().poll_leds());
        assert_eq!(engine.borrow().leds(), Some(0x05));
        engine.borrow().pass(Some([1; 6]), &[InputEvent::Key { usage: 0x04, down: true }]);
        engine.borrow().leds_sent(2);
        assert_eq!(engine.borrow().counters().leds.load(Ordering::Relaxed), 2);
        // Without the hook nothing is sent
        let plain =
            HidEngine::new(Some(&HidConfig { dry_run: true, ..HidConfig::default() }), Arc::default(), tx, None);
        assert_eq!(plain.borrow().leds(), None);
    }

    #[test]
    fn hid_profiler_tracks_rate_p99_and_buckets() {
        use std::time::{Duration, Instant};
        let profiler = HidProfiler::default();
        let base = Instant::now();
        profiler.record_at(base);
        // 8 ms (<= 10 ms bucket) x3 + 15 ms (10..=20) + 30 ms (20..=40) + 55 ms (> 40)
        let offsets = [8, 16, 24, 39, 69, 124];
        for ms in offsets {
            profiler.record_at(base + Duration::from_millis(ms));
        }
        // Long idle pause (> 250 ms) is ignored in latency histogram/avg
        profiler.record_at(base + Duration::from_millis(124 + 500));
        let snap = profiler.snapshot_at(base + Duration::from_millis(650));
        assert_eq!(snap.reports, 8);
        assert_eq!(snap.buckets, [3, 1, 1, 1]);
        assert!((snap.max_ms - 55.0).abs() < 0.01);
        assert!(snap.avg_ms > 19.0 && snap.avg_ms < 22.0);
        assert!(snap.rate_hz > 40.0);
        profiler.reset();
        assert_eq!(profiler.snapshot_at(base), HidProfilerSnapshot::default());
    }
}
