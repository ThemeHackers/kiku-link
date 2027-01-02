//! Bluetooth LE, with this side as the central: advertisers around
//! ([`scan`]), links ([`link`]) and what devices offer on them ([`att`]),
//! with [`crate::smp`] for pairing. It is the peripheral of the links it
//! accepts only ([`Le::accept`]).
//!
//! Which device to connect to, which stored key to use and what to do when
//! one is refused is decided above: here every call is one step, and
//! [`Event`] tells how it went.

pub mod att;
pub mod coc;
pub mod link;
pub mod scan;

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::hci::le::opcode;
use bt_proto::hci::{Command, Event as HciEvent, LeEvent};
use bt_proto::l2cap::{frame, parse_frame};
use bt_proto::smp::BR_EDR_CHANNEL_BIT;
use bt_proto::{att as att_pdu, smp as smp_pdu};

use crate::Time;
use crate::smp::{self, Bond, Key, Passkey, Smp, Transport};
use att::{Answer, Att, Operation};
use coc::Coc;
use link::{ConnectFailure, LeLinks};
use scan::{Scan, Scanner};

pub use bt_proto::hci::le::{AdvReport, ConnectionParams, LeAddr, ScanTiming};

/// The signaling channel of an LE link
const CID_SIGNALING: u16 = 0x0005;
/// For the list of a device's fixed channels
const CHANNELS_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// An advertiser was heard, while the scan runs
    Report(AdvReport),
    /// Likewise, by the background scan ([`Le::set_background_scan`]) alone
    Heard(AdvReport),
    /// The user is to type this number on the device being paired
    Passkey {
        handle: u16,
        passkey: Passkey,
    },
    /// The controller does not scan (HCI status)
    ScanFailed(u8),
    /// A link is up; `interval` in 1.25 ms
    Connected {
        handle: u16,
        peer: LeAddr,
        interval: u16,
    },
    /// A device connected to this side ([`Le::accept`]). It may pair and
    /// encrypt the link: [`Event::Paired`], [`Event::Encrypted`].
    Accepted {
        handle: u16,
        peer: LeAddr,
        interval: u16,
    },
    /// That device encrypts the link with a stored key of this name:
    /// [`Le::reply_key`] is waited for
    KeyAsked {
        handle: u16,
        peer: LeAddr,
        ediv: u16,
        rand: [u8; 8],
    },
    ConnectFailed {
        peer: LeAddr,
        failure: ConnectFailure,
    },
    /// HCI reason
    Disconnected {
        handle: u16,
        reason: u8,
    },
    /// The end of [`Le::encrypt`] (HCI status), or the device's doing
    Encrypted {
        handle: u16,
        result: Result<(), u8>,
    },
    /// The end of [`Le::pair`], or of a pairing `by_device`
    Paired {
        handle: u16,
        by_device: bool,
        result: Result<Bond, smp::Failure>,
    },
    /// The device asks to be paired or encrypted
    SecurityAsked {
        handle: u16,
    },
    /// The link's interval, asked for by either side (HCI status)
    Interval {
        handle: u16,
        status: u8,
        interval: u16,
    },
    /// The end of the GATT operation `id`; else an ATT error code
    Gatt {
        id: u32,
        result: Result<Answer, u8>,
    },
    /// The device sent a value it was asked to tell of
    Value {
        handle: u16,
        value: u16,
        data: Vec<u8>,
    },
    /// The device asks this side's GATT server ([`Le::serve`]): a whole PDU
    Asked {
        handle: u16,
        pdu: Vec<u8>,
    },
    /// What the two agreed on, for that server
    Mtu {
        handle: u16,
        mtu: u16,
    },
    /// Of the credit based channels
    Channel(coc::Event),
    /// The LE keys of a device paired over BR/EDR
    CrossKeys {
        addr: BdAddr,
        by_device: bool,
        result: Result<Bond, CrossFailure>,
    },
}

/// Why a device paired over BR/EDR gave no LE keys
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrossFailure {
    /// The link is not encrypted with Secure Connections, or not ours to
    /// ask on
    NotSecure,
    /// It does not have the channel for it
    NoChannel,
    Pairing(smp::Failure),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Command(Command),
    Frame {
        handle: u16,
        frame: Vec<u8>,
    },
    /// Data of this link is to be passed here from now on
    Up {
        handle: u16,
    },
    Down {
        handle: u16,
    },
    /// Ask for the fixed channels of this BR/EDR link:
    /// [`Le::on_fixed_channels`] takes the answer
    AskChannels {
        handle: u16,
    },
    Event(Event),
}

/// A BR/EDR link whose device is asked for its LE keys
struct Cross {
    handle: u16,
    addr: BdAddr,
    key: Key,
    /// The list of its channels is awaited until then
    listing: Option<Time>,
}

/// Without the key
impl std::fmt::Debug for Cross {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cross(0x{:04X})", self.handle)
    }
}

#[derive(Debug)]
pub struct Le {
    local: LeAddr,
    links: LeLinks,
    scanner: Scanner,
    att: Att,
    smp: Smp,
    coc: Coc,
    cross: Vec<Cross>,
    /// LE pairing also gives a BR/EDR link key
    cross_keys: bool,
    out: VecDeque<Output>,
}

impl Le {
    pub fn new(random: smp::Random) -> Le {
        Le {
            local: LeAddr { random: false, addr: BdAddr([0; 6]) },
            links: LeLinks::default(),
            scanner: Scanner::default(),
            att: Att::default(),
            smp: Smp::new(random),
            coc: Coc::default(),
            cross: Vec::new(),
            cross_keys: false,
            out: VecDeque::new(),
        }
    }

    /// The controller is set up
    pub fn on_ready(&mut self, local: BdAddr, extended: bool) {
        self.local.addr = local;
        self.links.set_extended(extended);
        self.scanner.set_extended(extended);
    }

    pub fn set_cross_keys(&mut self, on: bool) {
        self.cross_keys = on;
    }

    pub fn has(&self, handle: u16) -> bool {
        self.links.has(handle)
    }

    pub fn handles(&self) -> Vec<u16> {
        self.links.handles()
    }

    // ---- commands ----

    pub fn scan(&mut self, active: bool, timing: ScanTiming) {
        self.scanner.start(active, timing);
    }

    pub fn stop_scan(&mut self) {
        self.scanner.stop();
    }

    /// Listens for devices that come back whenever no other scan runs:
    /// [`Event::Heard`] tells of them. None: not any more.
    pub fn set_background_scan(&mut self, timing: Option<ScanTiming>) {
        self.scanner.set_background(timing);
    }

    pub fn connect(&mut self, now: Time, peer: LeAddr, scan: ScanTiming, params: ConnectionParams, within: Duration) {
        self.scanner.pause(true);
        self.links.connect(now, peer, scan, params, within);
    }

    pub fn cancel_connect(&mut self, now: Time) {
        self.links.cancel(now);
    }

    pub fn disconnect(&mut self, now: Time, handle: u16, reason: u8) {
        self.links.disconnect(now, handle, reason);
    }

    /// Encrypts the link with a stored key
    pub fn encrypt(&mut self, now: Time, handle: u16, key: Key, ediv: u16, rand: [u8; 8]) {
        self.links.encrypt(now, handle, key, ediv, rand);
    }

    /// Pairs with the device: [`Event::Paired`] follows. `display`: it may
    /// ask for a number that the user is shown ([`Event::Passkey`]).
    pub fn pair(&mut self, now: Time, handle: u16, display: bool) {
        if !self.smp.pair(now, handle, Transport::Le { cross: self.cross_keys }, display) {
            let result = Err(smp::Failure::LinkDown(bt_proto::hci::status::UNKNOWN_CONNECTION));
            self.event(Event::Paired { handle, by_device: false, result });
        }
    }

    /// Takes one link a device makes to this address, which is advertised:
    /// [`Event::Accepted`]. None: no more.
    pub fn accept(&mut self, local: Option<LeAddr>) {
        self.links.accept(local);
    }

    /// Answers [`Event::KeyAsked`]; None: there is no such key, and the
    /// device may pair again
    pub fn reply_key(&mut self, handle: u16, key: Option<Key>) {
        self.links.reply_key(handle, key);
    }

    /// The link stays without security, and the device is told if it asks
    pub fn refuse_security(&mut self, handle: u16) {
        self.smp.refuse(handle);
    }

    pub fn update(&mut self, handle: u16, params: ConnectionParams) {
        self.links.update(handle, params);
    }

    pub fn gatt(&mut self, now: Time, handle: u16, id: u32, operation: Operation) {
        self.att.start(now, handle, id, operation);
    }

    /// Whether there is a GATT server above: [`Event::Asked`] tells what
    /// devices ask it, and [`Le::send_att`] takes its answers
    pub fn serve(&mut self, on: bool) {
        self.att.serve(on);
    }

    pub fn send_att(&mut self, handle: u16, pdu: &[u8]) {
        self.att.send_pdu(handle, pdu);
    }

    /// Asks for what a steady stream of audio wants: these parameters with
    /// connection events of this length (0.625 ms), the 2M PHY and data
    /// packets this long. Each may be refused: the link goes on as it is.
    pub fn prepare_stream(&mut self, handle: u16, params: ConnectionParams, event_len: u16, octets: u16) {
        let fields = |f: &[u16]| f.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        let ConnectionParams { interval_min, interval_max, latency, timeout } = params;
        let update = fields(&[handle, interval_min, interval_max, latency, timeout, event_len, event_len]);
        // Both directions on 2M, no wish for a coding
        let phy = [&handle.to_le_bytes()[..], &[0, 2, 2, 0, 0]].concat();
        // On air at 1M: preamble, address, header, MIC and CRC beside it
        let length = fields(&[handle, octets, (octets + 14) * 8]);
        for (opcode, params) in
            [(opcode::CONNECTION_UPDATE, update), (opcode::SET_PHY, phy), (opcode::SET_DATA_LENGTH, length)]
        {
            self.out.push_back(Output::Command(Command::Raw { opcode, params }));
        }
    }

    /// Asks for a channel on `psm`: [`Event::Channel`] tells of it by `key`
    pub fn open_channel(&mut self, now: Time, key: u16, handle: u16, psm: u16) {
        let up = self.links.has(handle);
        self.coc.open(now, key, handle, psm, up);
    }

    /// See [`Coc::send`]
    pub fn send_on(&mut self, key: u16, sdu: &[u8]) -> bool {
        self.coc.send(key, sdu)
    }

    pub fn close_channel(&mut self, now: Time, key: u16) {
        self.coc.close(now, key);
    }

    /// The channels' next frame, on a link `ready` says has room
    pub fn next_data(&mut self, ready: impl Fn(u16) -> bool) -> Option<(u16, Vec<u8>)> {
        self.coc.next_data(ready)
    }

    /// Asks the device of a BR/EDR link, encrypted with Secure Connections
    /// and this key, for its LE keys: [`Event::CrossKeys`] follows
    pub fn ask_cross_keys(&mut self, now: Time, handle: u16, addr: BdAddr, key: Key) {
        if self.cross.iter().all(|c| c.handle != handle) {
            self.cross.push(Cross { handle, addr, key, listing: Some(now + CHANNELS_TIMEOUT) });
            self.out.push_back(Output::AskChannels { handle });
        }
    }

    /// The answer to [`Output::AskChannels`]: the first eight of them
    pub fn on_fixed_channels(&mut self, now: Time, handle: u16, channels: u8) {
        let Some(c) = self.cross.iter_mut().find(|c| c.handle == handle && c.listing.is_some()) else { return };
        c.listing = None;
        let (addr, link_key) = (c.addr, c.key);
        if channels & BR_EDR_CHANNEL_BIT != 0 {
            self.smp.on_link_up(handle, false, self.local, LeAddr { random: false, addr });
            self.smp.pair(now, handle, Transport::BrEdr { link_key }, false);
        } else {
            self.cross_ended(handle, false, Err(CrossFailure::NoChannel));
        }
    }

    /// A message on the pairing channel of a BR/EDR link. `secure`: the key
    /// it is encrypted with, by Secure Connections; without, nothing is
    /// given or taken.
    pub fn on_cross_message(&mut self, now: Time, handle: u16, addr: BdAddr, pdu: &[u8], secure: Option<Key>) {
        if !self.smp.is_pairing(handle) {
            self.smp.on_link_up(handle, false, self.local, LeAddr { random: false, addr });
        }
        let key = secure.filter(|_| self.cross_keys);
        self.smp.on_message(now, handle, pdu, key.map(|link_key| Transport::BrEdr { link_key }));
        if let Some(key) = key.filter(|_| self.smp.is_pairing(handle))
            && self.cross.iter().all(|c| c.handle != handle)
        {
            self.cross.push(Cross { handle, addr, key, listing: None });
        }
    }

    /// A BR/EDR link ended
    pub fn on_other_link_down(&mut self, handle: u16, reason: u8) {
        self.smp.on_link_down(handle, reason);
        if self.cross.iter().any(|c| c.handle == handle && c.listing.is_some()) {
            self.cross_ended(handle, false, Err(CrossFailure::Pairing(smp::Failure::LinkDown(reason))));
        }
    }

    fn cross_ended(&mut self, handle: u16, by_device: bool, result: Result<Bond, CrossFailure>) {
        if let Some(i) = self.cross.iter().position(|c| c.handle == handle) {
            let addr = self.cross.remove(i).addr;
            self.event(Event::CrossKeys { addr, by_device, result });
        }
    }

    // ---- packets and time ----

    /// Events about LE; those of a handle that is not one of its links
    /// change nothing
    pub fn on_event(&mut self, now: Time, event: HciEvent) {
        match event {
            HciEvent::Le(LeEvent::Reports(reports)) => {
                // Some still come after the scan was stopped
                if let Some(scan) = self.scanner.running() {
                    let told = if scan == Scan::Asked { Event::Report } else { Event::Heard };
                    self.out.extend(reports.into_iter().map(|r| Output::Event(told(r))));
                }
            }
            event => self.links.on_event(now, &event),
        }
    }

    pub fn on_refused(&mut self, command: &Command, status: u8) {
        self.scanner.on_refused(command, status);
        self.links.on_refused(command, status);
    }

    /// A frame on one of its links
    pub fn on_frame(&mut self, now: Time, handle: u16, frame: &[u8]) {
        let Ok((cid, payload)) = parse_frame(frame) else { return };
        match cid {
            att_pdu::CID => self.att.on_pdu(now, handle, payload),
            CID_SIGNALING => {
                if !self.coc.on_signal(now, handle, payload) {
                    self.links.on_signal(handle, payload);
                }
            }
            // A central is asked for security, not for a pairing. The keys
            // are for the address advertised, so none are for BR/EDR.
            smp_pdu::CID => {
                let respond = self.links.is_accepted(handle).then_some(Transport::Le { cross: false });
                self.smp.on_message(now, handle, payload, respond);
            }
            _ => self.coc.on_data(handle, cid),
        }
    }

    pub fn next_timeout(&self) -> Option<Time> {
        let listing = self.cross.iter().filter_map(|c| c.listing);
        let all =
            [self.links.next_timeout(), self.att.next_timeout(), self.smp.next_timeout(), self.coc.next_timeout()];
        all.into_iter().flatten().chain(listing).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        self.links.on_timeout(now);
        self.att.on_timeout(now);
        self.smp.on_timeout(now);
        self.coc.on_timeout(now);
        while let Some(c) = self.cross.iter().find(|c| c.listing.is_some_and(|t| t <= now)) {
            self.cross_ended(c.handle, false, Err(CrossFailure::Pairing(smp::Failure::Timeout)));
        }
    }

    fn event(&mut self, e: Event) {
        self.out.push_back(Output::Event(e));
    }

    /// What is to be done outside, or told
    pub fn next_output(&mut self, now: Time) -> Option<Output> {
        loop {
            if let Some(o) = self.out.pop_front() {
                return Some(o);
            } else if let Some(o) = self.scanner.next_output() {
                // First: the background scan ends before a link is made
                self.out.push_back(match o {
                    scan::Output::Command(c) => Output::Command(c),
                    scan::Output::Failed(status) => Output::Event(Event::ScanFailed(status)),
                });
            } else if let Some(o) = self.links.next_output() {
                self.on_link(now, o);
            } else if let Some(o) = self.smp.next_output() {
                self.on_smp(now, o);
            } else if let Some(o) = self.coc.next_output() {
                self.out.push_back(match o {
                    coc::Output::Frame { handle, frame } => Output::Frame { handle, frame },
                    coc::Output::Event(e) => Output::Event(Event::Channel(e)),
                });
            } else {
                let o = self.att.next_output()?;
                self.on_att(o);
            }
        }
    }

    fn up(&mut self, handle: u16, local: LeAddr, peer: LeAddr) {
        self.att.on_link_up(handle);
        self.smp.on_link_up(handle, true, local, peer);
        self.out.push_back(Output::Up { handle });
    }

    fn on_link(&mut self, now: Time, output: link::Output) {
        match output {
            link::Output::Command(c) => self.out.push_back(Output::Command(c)),
            link::Output::Up { handle, peer, interval } => {
                self.scanner.pause(false);
                self.up(handle, self.local, peer);
                self.event(Event::Connected { handle, peer, interval });
            }
            link::Output::Accepted { handle, peer, interval, local } => {
                self.up(handle, local, peer);
                self.event(Event::Accepted { handle, peer, interval });
            }
            link::Output::KeyAsked { handle, ediv, rand } => {
                if self.smp.is_pairing(handle) {
                    self.links.reply_key(handle, self.smp.responder_key(handle));
                } else if let Some(peer) = self.smp.peer(handle) {
                    self.event(Event::KeyAsked { handle, peer, ediv, rand });
                } else {
                    self.links.reply_key(handle, None);
                }
            }
            link::Output::ConnectFailed { peer, failure } => {
                // Another one still runs
                if failure != ConnectFailure::Busy {
                    self.scanner.pause(false);
                }
                self.event(Event::ConnectFailed { peer, failure });
            }
            link::Output::Down { handle, reason } => {
                self.att.on_link_down(handle);
                self.smp.on_link_down(handle, reason);
                self.coc.on_link_down(handle);
                self.out.push_back(Output::Down { handle });
                // Behind what the end of the link ends
                while let Some(o) = self.smp.next_output() {
                    self.on_smp(now, o);
                }
                while let Some(o) = self.att.next_output() {
                    self.on_att(o);
                }
                self.event(Event::Disconnected { handle, reason });
            }
            link::Output::Encryption { handle, result } => {
                if self.smp.is_pairing(handle) {
                    self.smp.on_encrypted(now, handle, result);
                } else {
                    if result.is_ok() {
                        self.att.on_secured(now, handle);
                    }
                    self.event(Event::Encrypted { handle, result });
                }
            }
            link::Output::Interval { handle, status, interval } => {
                self.event(Event::Interval { handle, status, interval });
            }
            link::Output::Signal { handle, payload } => {
                self.out.push_back(Output::Frame { handle, frame: frame(CID_SIGNALING, &payload) });
            }
        }
    }

    fn on_att(&mut self, output: att::Output) {
        self.out.push_back(match output {
            att::Output::Frame { handle, frame } => Output::Frame { handle, frame },
            att::Output::Done { id, result } => Output::Event(Event::Gatt { id, result }),
            att::Output::Value { handle, value, data } => Output::Event(Event::Value { handle, value, data }),
            att::Output::Asked { handle, pdu } => Output::Event(Event::Asked { handle, pdu }),
            att::Output::Mtu { handle, mtu } => Output::Event(Event::Mtu { handle, mtu }),
        });
    }

    fn on_smp(&mut self, now: Time, output: smp::Output) {
        match output {
            smp::Output::Frame { handle, frame } => self.out.push_back(Output::Frame { handle, frame }),
            smp::Output::Encrypt { handle, key, ediv, rand } => self.links.encrypt(now, handle, key, ediv, rand),
            smp::Output::Asked { handle } => self.event(Event::SecurityAsked { handle }),
            smp::Output::Passkey { handle, passkey } => self.event(Event::Passkey { handle, passkey }),
            smp::Output::Paired { handle, by_device, result } => {
                if self.cross.iter().any(|c| c.handle == handle) {
                    self.cross_ended(handle, by_device, result.map_err(CrossFailure::Pairing));
                } else {
                    if result.is_ok() {
                        self.att.on_secured(now, handle);
                    }
                    self.event(Event::Paired { handle, by_device, result });
                }
            }
        }
    }
}
