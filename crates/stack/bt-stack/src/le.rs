//! Bluetooth LE devices: the calls, and who waits for what comes of them.
//! Advertisers and values are told to the [`crate::Observer`]
//! ([`Event::Report`], [`Event::Heard`], [`Event::Value`]).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use bt_engine::iso::Connectable;
use bt_engine::le::att::{self, Answer, Operation};
use bt_engine::le::link::ConnectFailure;
use bt_engine::le::{ConnectionParams, Event, LeAddr, ScanTiming};
use bt_engine::smp::{self, Bond, Key};
use bt_engine::{Engine, Time};
use bt_proto::hci::status;

use crate::{Message, Stack};

/// Beyond the engine's own limits for the same: only so that no call can
/// wait for ever
const MARGIN: Duration = Duration::from_secs(10);
const ENCRYPT_TIMEOUT: Duration = Duration::from_secs(40);
/// Two steps of SMP's 30 s
const PAIR_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeError {
    /// HCI status
    Status(u8),
    /// The link went down (HCI reason)
    LinkDown(u8),
}

/// Takes the end of a GATT operation, on the stack's thread: it must not
/// wait
pub type OnGatt = Box<dyn FnOnce(Result<Answer, u8>) + Send>;

type Connected = Sender<Result<(u16, u16), ConnectFailure>>;

pub enum Request {
    Scan { active: bool, timing: ScanTiming },
    StopScan,
    BackgroundScan(Option<ScanTiming>),
    Connect { peer: LeAddr, scan: ScanTiming, params: ConnectionParams, within: Duration, reply: Connected },
    CancelConnect,
    Accept(Connectable),
    StopAccept { set: u8 },
    LeOnly(bool),
    Disconnect { handle: u16, reply: Sender<()> },
    Encrypt { handle: u16, key: Key, ediv: u16, rand: [u8; 8], reply: Sender<Result<(), LeError>> },
    Pair { handle: u16, display: bool, reply: Sender<Result<Bond, smp::Failure>> },
    RefuseSecurity { handle: u16 },
    Update { handle: u16, params: ConnectionParams, reply: Sender<Result<u16, LeError>> },
    Gatt { id: u32, handle: u16, operation: Operation, reply: OnGatt },
    CrossKeys(bool),
    Serve(bool),
    SendAtt { handle: u16, pdu: Vec<u8> },
    Prepare { handle: u16, params: ConnectionParams, event_len: u16, octets: u16 },
    OpenChannel { key: u16, handle: u16, psm: u16 },
    SendOn { key: u16, sdu: Vec<u8> },
    CloseChannel { key: u16 },
}

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

impl Stack {
    fn post_le(&self, request: Request) {
        let _ = self.messages.send(Message::Le(request));
    }

    /// Tells the observer of advertisers until [`Stack::le_stop_scan`]. A
    /// scan that runs goes on with these settings.
    pub fn le_scan(&self, active: bool, timing: ScanTiming) {
        self.post_le(Request::Scan { active, timing });
    }

    pub fn le_stop_scan(&self) {
        self.post_le(Request::StopScan);
    }

    /// Listens for devices that come back, whenever no other scan runs and no
    /// link is made: the observer is told of them ([`Event::Heard`]). None:
    /// not any more.
    pub fn le_background_scan(&self, timing: Option<ScanTiming>) {
        self.post_le(Request::BackgroundScan(timing));
    }

    /// Connects to a device once it is heard: the link's handle and its
    /// interval (1.25 ms). One at a time.
    pub fn le_connect(
        &self,
        peer: LeAddr,
        scan: ScanTiming,
        params: ConnectionParams,
        within: Duration,
    ) -> Result<(u16, u16), ConnectFailure> {
        self.connect_unless(&self.cancelled, peer, scan, params, within)
    }

    /// The same for a link nobody waits for: a [`crate::Canceller`] that is
    /// set does not keep it from being made
    pub fn le_connect_in_background(
        &self,
        peer: LeAddr,
        scan: ScanTiming,
        params: ConnectionParams,
        within: Duration,
    ) -> Result<(u16, u16), ConnectFailure> {
        self.connect_unless(&AtomicBool::new(false), peer, scan, params, within)
    }

    fn connect_unless(
        &self,
        cancelled: &AtomicBool,
        peer: LeAddr,
        scan: ScanTiming,
        params: ConnectionParams,
        within: Duration,
    ) -> Result<(u16, u16), ConnectFailure> {
        let (reply, result) = mpsc::channel();
        self.post_le(Request::Connect { peer, scan, params, within, reply });
        // A cancel before this call did not see the request
        if cancelled.load(Ordering::Acquire) {
            self.le_cancel_connect();
        }
        result.recv_timeout(within + MARGIN).unwrap_or_else(|e| {
            if e == RecvTimeoutError::Disconnected {
                return Err(ConnectFailure::Cancelled);
            }
            self.le_cancel_connect();
            Err(ConnectFailure::Timeout)
        })
    }

    pub fn le_cancel_connect(&self) {
        self.post_le(Request::CancelConnect);
    }

    /// Advertises, so that one device may connect to this side: the observer
    /// is told of it ([`Event::Accepted`]) and of what it does then. After
    /// that this is to be called again for another.
    pub fn le_accept(&self, advertising: Connectable) {
        self.post_le(Request::Accept(advertising));
    }

    pub fn le_stop_accept(&self, set: u8) {
        self.post_le(Request::StopAccept { set });
    }

    /// Whether BR/EDR devices find this side not at all, as they are to see
    /// an LE device
    pub fn set_le_only(&self, on: bool) {
        self.post_le(Request::LeOnly(on));
    }

    /// Whether the link is down, `within` at most
    pub fn le_disconnect(&self, handle: u16, within: Duration) -> bool {
        let (reply, result) = mpsc::channel();
        self.post_le(Request::Disconnect { handle, reply });
        result.recv_timeout(within) != Err(RecvTimeoutError::Timeout)
    }

    /// Encrypts the link with a stored key; `ediv` and `rand` are 0 for one
    /// of LE Secure Connections
    pub fn le_encrypt(&self, handle: u16, key: Key, ediv: u16, rand: [u8; 8]) -> Result<(), LeError> {
        let (reply, result) = mpsc::channel();
        self.post_le(Request::Encrypt { handle, key, ediv, rand, reply });
        result.recv_timeout(ENCRYPT_TIMEOUT).unwrap_or(Err(LeError::Status(status::CONNECTION_TIMEOUT)))
    }

    /// Pairs (Just Works) and gives the keys, on an encrypted link. With
    /// `display` a device that wants it gets a number, which the observer is
    /// told ([`Event::Passkey`]).
    pub fn le_pair(&self, handle: u16, display: bool) -> Result<Bond, smp::Failure> {
        let (reply, result) = mpsc::channel();
        self.post_le(Request::Pair { handle, display, reply });
        result.recv_timeout(PAIR_TIMEOUT).unwrap_or(Err(smp::Failure::Timeout))
    }

    /// Tells a device that asks for security that there will be none. Not
    /// for one that is being paired.
    pub fn le_refuse_security(&self, handle: u16) {
        self.post_le(Request::RefuseSecurity { handle });
    }

    /// Changes the link's parameters: its interval after that
    pub fn le_update(&self, handle: u16, params: ConnectionParams, within: Duration) -> Result<u16, LeError> {
        let (reply, result) = mpsc::channel();
        self.post_le(Request::Update { handle, params, reply });
        result.recv_timeout(within).unwrap_or(Err(LeError::Status(status::CONNECTION_TIMEOUT)))
    }

    /// Reads, writes, or lists the services of a device; else an ATT error
    /// code
    pub fn le_gatt(&self, handle: u16, operation: Operation, within: Duration) -> Result<Answer, u8> {
        let (reply, result) = mpsc::channel();
        self.le_gatt_then(handle, operation, move |r| {
            let _ = reply.send(r);
        });
        result.recv_timeout(within).unwrap_or(Err(att::NO_ANSWER))
    }

    /// The same without waiting: `then` is told on the stack's thread, and
    /// never if the stack ends first
    pub fn le_gatt_then(
        &self,
        handle: u16,
        operation: Operation,
        then: impl FnOnce(Result<Answer, u8>) + Send + 'static,
    ) {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        self.post_le(Request::Gatt { id, handle, operation, reply: Box::new(then) });
    }

    /// Whether this side has a GATT server: the observer is told what
    /// devices ask it ([`Event::Asked`]), and answers with
    /// [`Stack::le_send_att`]
    pub fn le_serve(&self, on: bool) {
        self.post_le(Request::Serve(on));
    }

    pub fn le_send_att(&self, handle: u16, pdu: Vec<u8>) {
        self.post_le(Request::SendAtt { handle, pdu });
    }

    /// Asks for a link fit for a steady stream of audio: these parameters
    /// with connection events of this length (0.625 ms), the 2M PHY and data
    /// packets this long. [`Event::Interval`] tells of the parameters.
    pub fn le_prepare_stream(&self, handle: u16, params: ConnectionParams, event_len: u16, octets: u16) {
        self.post_le(Request::Prepare { handle, params, event_len, octets });
    }

    /// Asks for a credit based channel to send on: [`Event::Channel`] tells
    /// of it by `key`, which no other one has
    pub fn le_open_channel(&self, key: u16, handle: u16, psm: u16) {
        self.post_le(Request::OpenChannel { key, handle, psm });
    }

    /// One SDU, after the last one was told as sent
    pub fn le_send_on(&self, key: u16, sdu: Vec<u8>) {
        self.post_le(Request::SendOn { key, sdu });
    }

    pub fn le_close_channel(&self, key: u16) {
        self.post_le(Request::CloseChannel { key });
    }

    /// Whether pairing gives keys for both transports
    pub fn set_cross_keys(&self, on: bool) {
        self.post_le(Request::CrossKeys(on));
    }
}

enum Waiter {
    Down(Sender<()>),
    Encrypt(Sender<Result<(), LeError>>),
    Pair(Sender<Result<Bond, smp::Failure>>),
    Update(Sender<Result<u16, LeError>>),
}

/// The callers that wait, on the stack's thread. One that has given up is
/// told all the same, which does nothing.
#[derive(Default)]
pub struct Le {
    connecting: Vec<Connected>,
    waiters: Vec<(u16, Waiter)>,
    gatt: Vec<(u32, OnGatt)>,
}

impl Le {
    pub fn on_request(&mut self, now: Time, engine: &mut Engine, request: Request) {
        match request {
            Request::Scan { active, timing } => engine.le_scan(now, active, timing),
            Request::StopScan => engine.le_stop_scan(now),
            Request::BackgroundScan(timing) => engine.le_background_scan(now, timing),
            Request::Connect { peer, scan, params, within, reply } => {
                if self.connecting.is_empty() {
                    self.connecting.push(reply);
                    engine.le_connect(now, peer, scan, params, within);
                } else {
                    let _ = reply.send(Err(ConnectFailure::Busy));
                }
            }
            Request::CancelConnect => engine.le_cancel_connect(now),
            Request::Accept(advertising) => engine.le_accept(now, advertising),
            Request::StopAccept { set } => engine.le_stop_accept(now, set),
            Request::LeOnly(on) => engine.set_le_only(on),
            Request::Disconnect { handle, reply } => {
                // Without such a link there is nothing to wait for
                if engine.le_links().contains(&handle) {
                    self.waiters.push((handle, Waiter::Down(reply)));
                    engine.le_disconnect(now, handle);
                }
            }
            Request::Encrypt { handle, key, ediv, rand, reply } => {
                if engine.le_links().contains(&handle) {
                    self.waiters.push((handle, Waiter::Encrypt(reply)));
                    engine.le_encrypt(now, handle, key, ediv, rand);
                } else {
                    let _ = reply.send(Err(LeError::LinkDown(status::UNKNOWN_CONNECTION)));
                }
            }
            Request::Pair { handle, display, reply } => {
                self.waiters.push((handle, Waiter::Pair(reply)));
                engine.le_pair(now, handle, display);
            }
            Request::RefuseSecurity { handle } => engine.le_refuse_security(now, handle),
            Request::Update { handle, params, reply } => {
                if engine.le_links().contains(&handle) {
                    self.waiters.push((handle, Waiter::Update(reply)));
                    engine.le_update(now, handle, params);
                } else {
                    let _ = reply.send(Err(LeError::Status(status::UNKNOWN_CONNECTION)));
                }
            }
            Request::Gatt { id, handle, operation, reply } => {
                self.gatt.push((id, reply));
                engine.le_gatt(now, handle, id, operation);
            }
            Request::CrossKeys(on) => engine.set_cross_keys(on),
            Request::Serve(on) => engine.le_serve(on),
            Request::SendAtt { handle, pdu } => engine.le_send_att(now, handle, &pdu),
            Request::Prepare { handle, params, event_len, octets } => {
                engine.le_channels(now, |le| le.prepare_stream(handle, params, event_len, octets));
            }
            Request::OpenChannel { key, handle, psm } => {
                engine.le_channels(now, |le| le.open_channel(now, key, handle, psm));
            }
            Request::SendOn { key, sdu } => {
                if !engine.le_channels(now, |le| le.send_on(key, &sdu)) {
                    tracing::debug!("LE channel {key}: an SDU was not taken");
                }
            }
            Request::CloseChannel { key } => engine.le_channels(now, |le| le.close_channel(now, key)),
        }
    }

    /// Those of `handle` that wait for what `which` picks
    fn take(&mut self, handle: u16, which: impl Fn(&Waiter) -> bool) -> Vec<Waiter> {
        let (taken, kept) = std::mem::take(&mut self.waiters).into_iter().partition(|w| w.0 == handle && which(&w.1));
        self.waiters = kept;
        taken.into_iter().map(|w| w.1).collect()
    }

    pub fn on_event(&mut self, event: &Event) {
        match event {
            Event::Connected { handle, interval, .. } => {
                for c in self.connecting.drain(..) {
                    let _ = c.send(Ok((*handle, *interval)));
                }
            }
            Event::ConnectFailed { failure, .. } => {
                for c in self.connecting.drain(..) {
                    let _ = c.send(Err(*failure));
                }
            }
            Event::Encrypted { handle, result } => {
                for w in self.take(*handle, |w| matches!(w, Waiter::Encrypt(_))) {
                    if let Waiter::Encrypt(reply) = w {
                        let _ = reply.send(result.map_err(LeError::Status));
                    }
                }
            }
            Event::Paired { handle, by_device: false, result } => {
                for w in self.take(*handle, |w| matches!(w, Waiter::Pair(_))) {
                    if let Waiter::Pair(reply) = w {
                        let _ = reply.send(result.clone());
                    }
                }
            }
            // The device's own wishes change it too
            Event::Interval { handle, status: s, interval } => {
                for w in self.take(*handle, |w| matches!(w, Waiter::Update(_))) {
                    if let Waiter::Update(reply) = w {
                        let result = if *s == status::SUCCESS { Ok(*interval) } else { Err(LeError::Status(*s)) };
                        let _ = reply.send(result);
                    }
                }
            }
            Event::Gatt { id, result } => {
                if let Some(i) = self.gatt.iter().position(|g| g.0 == *id) {
                    (self.gatt.remove(i).1)(result.clone());
                }
            }
            Event::Disconnected { handle, reason } => {
                for w in self.take(*handle, |_| true) {
                    let _ = match w {
                        Waiter::Down(reply) => reply.send(()).is_ok(),
                        Waiter::Encrypt(reply) => reply.send(Err(LeError::LinkDown(*reason))).is_ok(),
                        Waiter::Pair(reply) => reply.send(Err(smp::Failure::LinkDown(*reason))).is_ok(),
                        Waiter::Update(reply) => reply.send(Err(LeError::LinkDown(*reason))).is_ok(),
                    };
                }
            }
            Event::Accepted { .. }
            | Event::KeyAsked { .. }
            | Event::Paired { .. }
            | Event::Report(_)
            | Event::Heard(_)
            | Event::Passkey { .. }
            | Event::ScanFailed(_)
            | Event::SecurityAsked { .. }
            | Event::Value { .. }
            | Event::Asked { .. }
            | Event::Mtu { .. }
            | Event::Channel(_)
            | Event::CrossKeys { .. } => {}
        }
    }

    /// Whether a connect is under way
    pub fn is_connecting(&self) -> bool {
        !self.connecting.is_empty()
    }

    /// The stack ends
    pub fn stop(&mut self) {
        *self = Le::default();
    }
}
