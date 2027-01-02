//! Which devices Windows sees as USB devices, and the reports between the
//! two.
//!
//! A device is shown once it is connected, its report descriptor is read and
//! its Device ID is known: as an Xbox 360 controller if it is a controller
//! [`crate::pads`] knows and that is on, as it is if that is on and it is a
//! game controller or a touch device. Everything else, keyboards and mice
//! among it, stays with the sink the stack has. A device with several HID
//! services (LE) is that many USB devices, each decided on its own.
//!
//! The stack's thread never waits here: a thread of the router's starts the
//! USB devices and paces the rumble.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use hid_input::{Decoder, InputKind};
use hid_types::{DeviceId, InputBridge, ToDevice};

use crate::pads::{Model, Pad, PadState, Rumble};
use crate::xbox360;

/// Games set the motors far more often than a controller's link carries it
const RUMBLE_APART: Duration = Duration::from_millis(20);
/// Reports waiting for the stack; past this the new ones are dropped
const OUT_MAX: usize = 128;
/// Of a device without a Device ID: no vendor has it
const NO_ID: DeviceId = DeviceId { source: 2, vendor: 0xFFFF, product: 0x0001, version: 0x0100 };
/// Companies whose Bluetooth id a Device ID may have instead of their USB id
const USB_VENDORS: [(u16, u16); 2] = [(0x004C, 0x05AC), (0x0006, 0x045E)];

type Address = [u8; 6];
/// A device, and which of its HID services
type Key = (Address, u16);

/// What kind of USB device to start
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spec {
    /// A HID device with this report descriptor
    Hid {
        id: DeviceId,
        descriptor: Vec<u8>,
    },
    Xbox360,
}

/// What Windows sends a USB device; reports have their ID first if there are
/// IDs
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromHost {
    Output(Vec<u8>),
    SetFeature(Vec<u8>),
    /// Answered with [`UsbDevice::feature`]
    GetFeature(u8),
}

/// Called on a thread of the USB device's, which holds no lock then
pub type OnHost = Box<dyn Fn(FromHost) + Send + Sync>;

/// A USB device Windows has. Dropping it unplugs it and never waits; neither
/// does any call.
pub trait UsbDevice: Send {
    /// Windows reads its reports
    fn live(&self) -> bool;
    /// An input report, its ID first if it has IDs. Before Windows reads
    /// them only the last one is kept.
    fn push(&self, report: &[u8]);
    /// The feature report asked for, in the same form; None: there is none
    fn feature(&self, id: u8, report: Option<&[u8]>);
}

/// Starts a USB device. None: it cannot run on this PC (the log says why),
/// and the device stays as it was.
pub type StartUsb = Box<dyn Fn(Spec, OnHost) -> Option<Box<dyn UsbDevice>> + Send + Sync>;

/// How a device is shown
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    AsIs,
    Xbox360(Model),
}

struct Service {
    descriptor: Vec<u8>,
    kind: InputKind,
    has_ids: bool,
    form: Option<Form>,
    /// Changes with `form` and with every connection: a USB device that was
    /// started for an earlier one is not wanted any more
    number: u64,
    /// The router's thread is to start it
    start: bool,
    usb: Option<Box<dyn UsbDevice>>,
    pad: Option<PadLink>,
}

/// A controller shown as another one
struct PadLink {
    pad: Pad,
    state: PadState,
    wanted: Rumble,
    sent: Rumble,
    sent_at: Option<Instant>,
}

impl PadLink {
    fn new(model: Model) -> PadLink {
        PadLink {
            pad: Pad::new(model),
            state: PadState::default(),
            wanted: Rumble::default(),
            sent: Rumble::default(),
            sent_at: None,
        }
    }

    /// When its motors are to be told something; None: nothing is open
    fn rumble_due(&self, now: Instant) -> Option<Instant> {
        let after = |d| self.sent_at.map_or(now, |at| at + d);
        if self.wanted != self.sent {
            Some(after(RUMBLE_APART))
        } else if self.wanted != Rumble::default() {
            self.pad.model.repeat().map(after)
        } else {
            None
        }
    }
}

#[derive(Default)]
struct Device {
    connected: bool,
    services: HashMap<u16, Service>,
}

#[derive(Default)]
struct State {
    as_is: bool,
    xbox360: bool,
    devices: HashMap<Address, Device>,
    /// Kept over connections; None: it has no Device ID
    ids: HashMap<Address, Option<DeviceId>>,
    out: VecDeque<(Address, u16, ToDevice)>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    number: u64,
    closed: bool,
}

struct Inner {
    state: Mutex<State>,
    changed: Condvar,
    start: StartUsb,
}

/// The bridge of this process
pub struct Router {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Router {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Router")
    }
}

impl State {
    /// What each of a device's services should be now. Starts are left to
    /// the router's thread.
    fn decide(&mut self, address: Address) {
        let (as_is, xbox360) = (self.as_is, self.xbox360);
        let id = self.ids.get(&address).copied();
        let Some(device) = self.devices.get_mut(&address) else { return };
        for s in device.services.values_mut() {
            let form = match id {
                Some(id) if device.connected => {
                    let model = id.and_then(|i| Model::of(usb_vendor(i), i.product));
                    match model {
                        Some(m) if xbox360 && s.kind.game_controller => Some(Form::Xbox360(m)),
                        _ if as_is && (s.kind.game_controller || s.kind.touch) => Some(Form::AsIs),
                        _ => None,
                    }
                }
                _ => None,
            };
            if form == s.form {
                continue;
            }
            self.number += 1;
            (s.form, s.number, s.start) = (form, self.number, form.is_some());
            if s.usb.take().is_some() {
                tracing::info!("hid: a virtual USB device was removed");
            }
            s.pad = match form {
                Some(Form::Xbox360(model)) => Some(PadLink::new(model)),
                _ => None,
            };
        }
    }

    fn service(&mut self, (address, service): Key) -> Option<&mut Service> {
        self.devices.get_mut(&address)?.services.get_mut(&service)
    }

    fn send(&mut self, (address, service): Key, report: ToDevice) {
        if self.out.len() < OUT_MAX {
            self.out.push_back((address, service, report));
        } else {
            tracing::debug!("hid: a report for an input device was dropped: too many wait");
        }
    }

    /// Queues the rumble that is due. Whether there was any, and the time of
    /// the next one.
    fn rumble(&mut self, now: Instant) -> (bool, Option<Instant>) {
        let mut next: Option<Instant> = None;
        let mut reports = Vec::new();
        for (address, device) in &mut self.devices {
            for (service, s) in &mut device.services {
                let Some(link) = s.pad.as_mut().filter(|_| s.usb.is_some()) else { continue };
                if link.rumble_due(now).is_some_and(|due| due <= now) {
                    let (id, data) = link.pad.rumble(link.wanted);
                    (link.sent, link.sent_at) = (link.wanted, Some(now));
                    reports.push(((*address, *service), ToDevice::Output { id, data }));
                }
                next = [next, link.rumble_due(now)].into_iter().flatten().min();
            }
        }
        let any = !reports.is_empty();
        for (key, report) in reports {
            self.send(key, report);
        }
        (any, next)
    }
}

/// The USB vendor id of a Device ID
fn usb_vendor(id: DeviceId) -> u16 {
    let known = USB_VENDORS.iter().find(|v| id.source == 1 && v.0 == id.vendor);
    known.map_or(id.vendor, |v| v.1)
}

/// A report's ID and the rest
fn split(report: &[u8], has_ids: bool) -> Option<(u8, &[u8])> {
    if has_ids { report.split_first().map(|(id, data)| (*id, data)) } else { Some((0, report)) }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The state changed by `f`; then the stack and the router's thread look
    /// at what there is
    fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let (r, wake) = {
            let mut s = self.lock();
            let r = f(&mut s);
            (r, s.wake.clone().filter(|_| !s.out.is_empty()))
        };
        self.changed.notify_all();
        if let Some(wake) = wake {
            wake();
        }
        r
    }

    /// Windows sent the USB device of `key` something
    fn on_host(&self, key: Key, number: u64, sent: FromHost) {
        self.update(|state| {
            let Some(s) = state.service(key).filter(|s| s.number == number) else { return };
            let has_ids = s.has_ids;
            if let Some(link) = &mut s.pad {
                if let FromHost::Output(report) = &sent
                    && let Some(r) = xbox360::rumble(report)
                {
                    link.wanted = r;
                }
                return;
            }
            let parts = |r: &[u8]| split(r, has_ids).map(|(id, data)| (id, data.to_vec()));
            let report = match &sent {
                FromHost::Output(r) => parts(r).map(|(id, data)| ToDevice::Output { id, data }),
                FromHost::SetFeature(r) => parts(r).map(|(id, data)| ToDevice::SetFeature { id, data }),
                FromHost::GetFeature(id) => Some(ToDevice::GetFeature { id: *id }),
            };
            if let Some(report) = report {
                state.send(key, report);
            }
        });
    }

    fn start_one(self: &Arc<Self>, key: Key, number: u64, spec: Spec) {
        let weak: Weak<Inner> = Arc::downgrade(self);
        let on_host: OnHost = Box::new(move |sent| {
            if let Some(inner) = weak.upgrade() {
                inner.on_host(key, number, sent);
            }
        });
        let Some(usb) = (self.start)(spec, on_host) else { return };
        let unwanted = self.update(|state| {
            let Some(s) = state.service(key).filter(|s| s.number == number) else { return Some(usb) };
            s.usb = Some(usb);
            let greeting = s.pad.as_mut().map(|l| l.pad.greeting()).unwrap_or_default();
            for (id, data) in greeting {
                state.send(key, ToDevice::Output { id, data });
            }
            None
        });
        drop(unwanted);
    }

    fn run(self: &Arc<Self>) {
        let mut state = self.lock();
        while !state.closed {
            let mut found = None;
            for (address, device) in &mut state.devices {
                if let Some((service, s)) = device.services.iter_mut().find(|(_, s)| s.start) {
                    s.start = false;
                    found = Some(((*address, *service), s.number, s.form, s.descriptor.clone()));
                    break;
                }
            }
            if let Some((key, number, form, descriptor)) = found {
                let spec = match form {
                    Some(Form::Xbox360(model)) => {
                        tracing::info!("hid: a {} controller is shown as an Xbox 360 controller", model.name());
                        Spec::Xbox360
                    }
                    _ => {
                        tracing::info!("hid: an input device is shown in Windows as a USB device");
                        let id = state.ids.get(&key.0).copied().flatten().unwrap_or(NO_ID);
                        Spec::Hid { id: DeviceId { source: 2, vendor: usb_vendor(id), ..id }, descriptor }
                    }
                };
                drop(state);
                self.start_one(key, number, spec);
                state = self.lock();
                continue;
            }
            let (any, next) = state.rumble(Instant::now());
            if any && let Some(wake) = state.wake.clone() {
                // The stack may take it at once, on this thread
                drop(state);
                wake();
                // Changes meanwhile told nobody who waited
                state = self.lock();
                continue;
            }
            state = match next {
                Some(at) => {
                    let wait = at.saturating_duration_since(Instant::now());
                    self.changed.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner()).0
                }
                None => self.changed.wait(state).unwrap_or_else(|e| e.into_inner()),
            };
        }
    }
}

impl Router {
    pub fn new(start: StartUsb) -> std::io::Result<Router> {
        let inner = Arc::new(Inner { state: Mutex::default(), changed: Condvar::new(), start });
        let i = inner.clone();
        thread::Builder::new().name("hid-bridge".into()).spawn(move || i.run())?;
        Ok(Router { inner })
    }

    /// Which devices are shown: game controllers and touch devices as they
    /// are, and the controllers it knows as Xbox 360 controllers. Takes
    /// effect at once.
    pub fn set_modes(&self, as_is: bool, xbox360: bool) {
        self.inner.update(|s| {
            (s.as_is, s.xbox360) = (as_is, xbox360);
            for address in s.devices.keys().copied().collect::<Vec<_>>() {
                s.decide(address);
            }
        });
    }

    /// Whether a device may be shown once its Device ID is known, which is
    /// still to be found out
    pub fn wants_id(&self, device: [u8; 6]) -> bool {
        let s = self.inner.lock();
        let fits = |k: InputKind| k.game_controller || (s.as_is && k.touch);
        let fitting = s.devices.get(&device).is_some_and(|d| d.services.values().any(|v| fits(v.kind)));
        (s.as_is || s.xbox360) && fitting && !matches!(s.ids.get(&device), Some(Some(_)))
    }
}

impl Drop for Router {
    fn drop(&mut self) {
        self.inner.update(|s| {
            s.closed = true;
            s.devices.clear();
        });
    }
}

impl InputBridge for Router {
    fn start(&self, wake: Box<dyn Fn() + Send + Sync>) {
        self.inner.update(|s| {
            s.devices.clear();
            s.out.clear();
            s.wake = Some(wake.into());
        });
    }

    fn connected(&self, device: [u8; 6]) {
        self.inner.update(|s| {
            s.devices.entry(device).or_default().connected = true;
            s.decide(device);
        });
    }

    fn disconnected(&self, device: [u8; 6]) {
        self.inner.update(|s| {
            s.devices.remove(&device);
            s.out.retain(|o| o.0 != device);
        });
    }

    fn descriptor(&self, device: [u8; 6], service: u16, descriptor: &[u8]) {
        self.inner.update(|s| {
            let services = &mut s.devices.entry(device).or_default().services;
            if services.get(&service).is_some_and(|s| s.descriptor == descriptor) {
                return;
            }
            // One that cannot be read says nothing of the device
            let decoder = Decoder::from_descriptor(descriptor).ok();
            let new = Service {
                descriptor: descriptor.to_vec(),
                kind: decoder.as_ref().map(Decoder::kind).unwrap_or_default(),
                has_ids: decoder.is_some_and(|d| d.uses_report_ids()),
                form: None,
                number: 0,
                start: false,
                usb: None,
                pad: None,
            };
            services.insert(service, new);
            s.decide(device);
        });
    }

    fn identify(&self, device: [u8; 6], id: Option<DeviceId>) {
        self.inner.update(|s| {
            let known = s.ids.entry(device).or_insert(id);
            if id.is_some() {
                *known = id;
            }
            s.decide(device);
        });
    }

    fn report(&self, device: [u8; 6], service: u16, report: &[u8]) -> bool {
        let mut state = self.inner.lock();
        let Some(s) = state.service((device, service)) else { return false };
        let Some(usb) = &s.usb else { return false };
        match &mut s.pad {
            None => {
                if !usb.live() {
                    return false;
                }
                usb.push(report);
            }
            Some(link) => {
                let now = split(report, s.has_ids).and_then(|(id, data)| link.pad.read(id, data));
                // Some say the same hundreds of times a second
                if let Some(now) = now.filter(|now| *now != link.state) {
                    link.state = now;
                    usb.push(&xbox360::input(&now));
                }
                if !usb.live() {
                    return false;
                }
            }
        }
        true
    }

    fn take(&self) -> Option<([u8; 6], u16, ToDevice)> {
        self.inner.lock().out.pop_front()
    }

    fn feature(&self, device: [u8; 6], service: u16, id: u8, data: Option<&[u8]>) {
        let mut state = self.inner.lock();
        let Some(usb) = state.service((device, service)).and_then(|s| s.usb.as_ref()) else { return };
        let report = data.map(|d| if id == 0 { d.to_vec() } else { [&[id], d].concat() });
        usb.feature(id, report.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver, Sender};

    use super::*;
    use crate::xbox360::button;

    const A: Address = [1; 6];
    const WAIT: Duration = Duration::from_secs(5);
    const PS4: DeviceId = DeviceId { source: 2, vendor: 0x054C, product: 0x09CC, version: 0x0100 };
    const OTHER: DeviceId = DeviceId { source: 1, vendor: 0x0006, product: 0x1234, version: 0x0200 };
    /// A gamepad with one button; its report ID is 1
    const PAD: &[u8] = &[
        0x05, 0x01, 0x09, 0x05, 0xA1, 0x01, 0x85, 0x01, 0x05, 0x09, 0x09, 0x01, 0x15, 0x00, 0x25, 0x01, 0x75, 0x08,
        0x95, 0x01, 0x81, 0x02, 0xC0,
    ];
    const TOUCHPAD: &[u8] = &[
        0x05, 0x0D, 0x09, 0x05, 0xA1, 0x01, 0x05, 0x09, 0x09, 0x01, 0x15, 0x00, 0x25, 0x01, 0x75, 0x08, 0x95, 0x01,
        0x81, 0x02, 0xC0,
    ];
    const MOUSE: &[u8] = &[
        0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x05, 0x09, 0x09, 0x01, 0x15, 0x00, 0x25, 0x01, 0x75, 0x08, 0x95, 0x01,
        0x81, 0x02, 0xC0,
    ];

    #[derive(Debug, PartialEq)]
    enum Did {
        Push(Vec<u8>),
        Feature(u8, Option<Vec<u8>>),
        Gone,
    }

    struct Fake(Sender<Did>);

    impl UsbDevice for Fake {
        fn live(&self) -> bool {
            true
        }
        fn push(&self, report: &[u8]) {
            let _ = self.0.send(Did::Push(report.to_vec()));
        }
        fn feature(&self, id: u8, report: Option<&[u8]>) {
            let _ = self.0.send(Did::Feature(id, report.map(<[u8]>::to_vec)));
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = self.0.send(Did::Gone);
        }
    }

    struct Bench {
        router: Router,
        started: Receiver<(Spec, OnHost)>,
        did: Receiver<Did>,
        woken: Receiver<()>,
    }

    fn bench(as_is: bool, xbox360: bool) -> Bench {
        let (start, started) = mpsc::channel();
        let (tell, did) = mpsc::channel();
        let (wake, woken) = mpsc::channel();
        let router = Router::new(Box::new(move |spec, on_host| {
            start.send((spec, on_host)).ok()?;
            Some(Box::new(Fake(tell.clone())) as Box<dyn UsbDevice>)
        }))
        .unwrap();
        router.set_modes(as_is, xbox360);
        router.start(Box::new(move || {
            let _ = wake.send(());
        }));
        Bench { router, started, did, woken }
    }

    impl Bench {
        fn connect(&self, descriptor: &[u8], id: Option<DeviceId>) {
            self.router.descriptor(A, 0, descriptor);
            self.router.connected(A);
            self.router.identify(A, id);
        }

        /// Until the USB device that was started is the service's
        fn taken(&self, report: &[u8]) {
            let end = Instant::now() + WAIT;
            while !self.router.report(A, 0, report) {
                assert!(Instant::now() < end, "never shown");
                thread::sleep(Duration::from_millis(1));
            }
        }

        fn out(&self) -> ToDevice {
            let end = Instant::now() + WAIT;
            loop {
                if let Some((A, 0, report)) = self.router.take() {
                    return report;
                }
                assert!(Instant::now() < end, "nothing for the device");
                let _ = self.woken.recv_timeout(Duration::from_millis(100));
            }
        }

        fn not_started(&self) {
            assert!(self.started.recv_timeout(Duration::from_millis(100)).is_err());
        }
    }

    #[test]
    fn a_device_as_it_is() {
        let b = bench(true, false);
        b.router.descriptor(A, 0, PAD);
        b.router.connected(A);
        assert!(!b.router.report(A, 0, &[1, 1]));
        assert!(b.router.wants_id(A));
        b.not_started();
        b.router.identify(A, Some(OTHER));
        assert!(!b.router.wants_id(A));
        let (spec, host) = b.started.recv_timeout(WAIT).unwrap();
        // The Bluetooth company id became the USB one
        let id = DeviceId { source: 2, vendor: 0x045E, ..OTHER };
        assert_eq!(spec, Spec::Hid { id, descriptor: PAD.to_vec() });
        b.taken(&[1, 1]);
        assert_eq!(b.did.recv_timeout(WAIT), Ok(Did::Push(vec![1, 1])));
        host(FromHost::Output(vec![5, 6, 7]));
        assert_eq!(b.out(), ToDevice::Output { id: 5, data: vec![6, 7] });
        host(FromHost::GetFeature(9));
        assert_eq!(b.out(), ToDevice::GetFeature { id: 9 });
        b.router.feature(A, 0, 9, Some(&[1]));
        assert_eq!(b.did.recv_timeout(WAIT), Ok(Did::Feature(9, Some(vec![9, 1]))));
        // The same descriptor again changes nothing; the end unplugs it
        b.router.descriptor(A, 0, PAD);
        b.taken(&[1, 0]);
        b.router.disconnected(A);
        assert_eq!(b.did.recv_timeout(WAIT), Ok(Did::Push(vec![1, 0])));
        assert_eq!(b.did.recv_timeout(WAIT), Ok(Did::Gone));
        host(FromHost::Output(vec![5, 6, 7]));
        assert_eq!(b.router.take(), None);
    }

    #[test]
    fn a_controller_as_an_xbox_360_one() {
        let b = bench(true, true);
        b.connect(PAD, Some(PS4));
        let (spec, host) = b.started.recv_timeout(WAIT).unwrap();
        assert_eq!(spec, Spec::Xbox360);
        // Cross, and then the same again
        let report = [1, 0x80, 0x80, 0x80, 0x80, 0x28, 0, 0, 0, 0];
        b.taken(&report);
        b.taken(&report);
        let Ok(Did::Push(r)) = b.did.recv_timeout(WAIT) else { panic!() };
        assert_eq!(r[2..4], button::A.to_le_bytes());
        // A burst of rumble: the last one reaches the controller, which is
        // not sent them all
        for big in 1..=100 {
            host(FromHost::Output(vec![0, 8, 0, big, 0, 0, 0, 0]));
        }
        let mut sent = 0;
        loop {
            let ToDevice::Output { id: 0x11, data } = b.out() else { panic!() };
            sent += 1;
            if data[6] == 100 {
                break;
            }
        }
        assert!(sent < 50, "{sent} sent");
        // Off: it is shown as it is
        b.router.set_modes(true, false);
        assert_eq!(b.did.recv_timeout(WAIT), Ok(Did::Gone));
        assert!(matches!(b.started.recv_timeout(WAIT).unwrap().0, Spec::Hid { .. }));
    }

    /// A Switch controller stops rumbling unless it is told again
    #[test]
    fn rumble_is_repeated() {
        let b = bench(false, true);
        b.connect(PAD, Some(DeviceId { vendor: 0x057E, product: 0x2009, ..PS4 }));
        let (_, host) = b.started.recv_timeout(WAIT).unwrap();
        for _ in 0..2 {
            assert!(matches!(b.out(), ToDevice::Output { id: 1, .. }));
        }
        host(FromHost::Output(vec![0, 8, 0, 9, 9, 0, 0, 0]));
        for _ in 0..3 {
            assert!(matches!(b.out(), ToDevice::Output { id: 0x10, .. }));
        }
    }

    #[test]
    fn which_devices() {
        // Nothing on, or a device that is neither
        for (modes, descriptor) in [((false, false), PAD), ((true, true), MOUSE), ((false, true), PAD)] {
            let b = bench(modes.0, modes.1);
            b.connect(descriptor, Some(OTHER));
            b.not_started();
            assert!(!b.router.report(A, 0, &[1, 1]));
        }
        // A touchpad without a Device ID
        let b = bench(true, false);
        b.connect(TOUCHPAD, None);
        assert_eq!(b.started.recv_timeout(WAIT).unwrap().0, Spec::Hid { id: NO_ID, descriptor: TOUCHPAD.to_vec() });
    }
}
