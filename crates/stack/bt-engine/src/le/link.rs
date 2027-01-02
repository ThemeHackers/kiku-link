//! LE links this side makes: one at a time, as controllers do. Their
//! parameters, encryption with a key of the layer above, and their end. And
//! the one a device makes to this side while it advertises.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::hci::le::{ConnectionParams, LeAddr, ScanTiming};
use bt_proto::hci::{Command, Event, LeCommand, LeEvent, Role, status};

use crate::Time;

/// A cancelled connect ends at once
const CANCEL_TIMEOUT: Duration = Duration::from_secs(2);
/// The link layer gives up after 40 s (Core Vol 6 Part B, 5.2)
const ENCRYPTION_TIMEOUT: Duration = Duration::from_secs(40);
/// Beyond the longest supervision timeout
const CLOSE_TIMEOUT: Duration = Duration::from_secs(33);

/// The identifiers of the LE signaling channel's messages used here (Core
/// Vol 3 Part A, 4)
const REJECT: u8 = 0x01;
const PARAMETER_REQUEST: u8 = 0x12;
const PARAMETER_RESPONSE: u8 = 0x13;

/// Why there is no link
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectFailure {
    /// The device was not heard in time
    Timeout,
    Cancelled,
    /// Another one is being made
    Busy,
    /// HCI status
    Status(u8),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Command(Command),
    /// `interval` in 1.25 ms
    Up {
        handle: u16,
        peer: LeAddr,
        interval: u16,
    },
    /// A device connected to `local`, the address advertised
    Accepted {
        handle: u16,
        peer: LeAddr,
        interval: u16,
        local: LeAddr,
    },
    /// The central of such a link encrypts it with the key of this name:
    /// [`LeLinks::reply_key`] answers
    KeyAsked {
        handle: u16,
        ediv: u16,
        rand: [u8; 8],
    },
    ConnectFailed {
        peer: LeAddr,
        failure: ConnectFailure,
    },
    Down {
        handle: u16,
        reason: u8,
    },
    /// Encryption with the key of [`LeLinks::encrypt`], or by the central of
    /// a link that was accepted, is on, or failed (HCI status)
    Encryption {
        handle: u16,
        result: Result<(), u8>,
    },
    Interval {
        handle: u16,
        status: u8,
        interval: u16,
    },
    /// An answer on the signaling channel
    Signal {
        handle: u16,
        payload: Vec<u8>,
    },
}

#[derive(Debug)]
struct Link {
    handle: u16,
    /// The device made it
    accepted: bool,
    encrypted: bool,
    /// Until when the encryption asked for may take
    encrypting: Option<Time>,
    closing: Option<Time>,
}

#[derive(Debug)]
struct Attempt {
    peer: LeAddr,
    deadline: Time,
    /// Cancelled, and why
    ended: Option<ConnectFailure>,
}

#[derive(Debug, Default)]
pub struct LeLinks {
    extended: bool,
    links: Vec<Link>,
    attempt: Option<Attempt>,
    /// What this side advertises as, until a device has connected to it
    accepts: Option<LeAddr>,
    out: VecDeque<Output>,
}

impl LeLinks {
    /// As [`super::scan::Scanner::set_extended`]
    pub fn set_extended(&mut self, extended: bool) {
        self.extended = extended;
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    fn command(&mut self, c: LeCommand) {
        self.out.push_back(Output::Command(Command::Le(c)));
    }

    fn link(&mut self, handle: u16) -> Option<&mut Link> {
        self.links.iter_mut().find(|l| l.handle == handle)
    }

    pub fn has(&self, handle: u16) -> bool {
        self.links.iter().any(|l| l.handle == handle)
    }

    pub fn handles(&self) -> Vec<u16> {
        self.links.iter().map(|l| l.handle).collect()
    }

    pub fn is_encrypted(&self, handle: u16) -> bool {
        self.links.iter().any(|l| l.handle == handle && l.encrypted)
    }

    /// Whether the device made it
    pub fn is_accepted(&self, handle: u16) -> bool {
        self.links.iter().any(|l| l.handle == handle && l.accepted)
    }

    /// Takes one link a device makes to this address: [`Output::Accepted`].
    /// Any other is ended.
    pub fn accept(&mut self, local: Option<LeAddr>) {
        self.accepts = local;
    }

    /// Answers [`Output::KeyAsked`]; None: there is no such key
    pub fn reply_key(&mut self, handle: u16, key: Option<[u8; 16]>) {
        self.command(match key {
            Some(key) => LeCommand::LongTermKeyReply { handle, key },
            None => LeCommand::LongTermKeyNegativeReply { handle },
        });
    }

    /// Makes a link as soon as the device advertises, within a time
    pub fn connect(&mut self, now: Time, peer: LeAddr, scan: ScanTiming, params: ConnectionParams, within: Duration) {
        if self.attempt.is_some() {
            self.out.push_back(Output::ConnectFailed { peer, failure: ConnectFailure::Busy });
            return;
        }
        self.attempt = Some(Attempt { peer, deadline: now + within, ended: None });
        self.command(if self.extended {
            LeCommand::ExtendedCreateConnection { peer, scan, params }
        } else {
            LeCommand::CreateConnection { peer, scan, params }
        });
    }

    pub fn cancel(&mut self, now: Time) {
        self.give_up(now, ConnectFailure::Cancelled);
    }

    fn give_up(&mut self, now: Time, why: ConnectFailure) {
        if let Some(a) = self.attempt.as_mut().filter(|a| a.ended.is_none()) {
            a.ended = Some(why);
            a.deadline = now + CANCEL_TIMEOUT;
            self.command(LeCommand::CreateConnectionCancel);
        }
    }

    fn failed(&mut self, status: u8) {
        if let Some(a) = self.attempt.take() {
            let failure = a.ended.unwrap_or(ConnectFailure::Status(status));
            self.out.push_back(Output::ConnectFailed { peer: a.peer, failure });
        }
    }

    pub fn disconnect(&mut self, now: Time, handle: u16, reason: u8) {
        if let Some(l) = self.link(handle).filter(|l| l.closing.is_none()) {
            l.closing = Some(now + CLOSE_TIMEOUT);
            self.out.push_back(Output::Command(Command::Disconnect { handle, reason }));
        }
    }

    /// Encrypts the link: [`Output::Encryption`] follows, or its end
    pub fn encrypt(&mut self, now: Time, handle: u16, key: [u8; 16], ediv: u16, rand: [u8; 8]) {
        match self.link(handle) {
            Some(l) => {
                l.encrypting = Some(now + ENCRYPTION_TIMEOUT);
                self.command(LeCommand::EnableEncryption { handle, rand, ediv, key });
            }
            None => {
                self.out.push_back(Output::Encryption { handle, result: Err(status::UNKNOWN_CONNECTION) });
            }
        }
    }

    fn encrypted(&mut self, handle: u16, result: Result<(), u8>) {
        if let Some(l) = self.link(handle) {
            l.encrypted = result.is_ok();
            if l.encrypting.take().is_some() || l.accepted || result.is_err() {
                self.out.push_back(Output::Encryption { handle, result });
            }
        }
    }

    /// Asks for other parameters: [`Output::Interval`] follows
    pub fn update(&mut self, handle: u16, params: ConnectionParams) {
        if self.has(handle) && params.is_valid() {
            self.command(LeCommand::ConnectionUpdate { handle, params });
        } else {
            let status = if self.has(handle) { status::UNSUPPORTED_PARAMETER } else { status::UNKNOWN_CONNECTION };
            self.out.push_back(Output::Interval { handle, status, interval: 0 });
        }
    }

    pub fn on_event(&mut self, now: Time, event: &Event) {
        match *event {
            Event::Le(LeEvent::ConnectionComplete { status, handle, role, peer, interval }) => {
                if status != status::SUCCESS {
                    return self.failed(status);
                }
                self.links.retain(|l| l.handle != handle);
                let local = self.accepts.take_if(|_| role == Role::Peripheral);
                let accepted = local.is_some();
                self.links.push(Link { handle, accepted, encrypted: false, encrypting: None, closing: None });
                if let Some(local) = local {
                    return self.out.push_back(Output::Accepted { handle, peer, interval, local });
                }
                let attempt = self.attempt.take_if(|_| role == Role::Central);
                match attempt.map(|a| (a.ended, a.peer)) {
                    // An identity the controller resolved: ours to name
                    Some((None, asked)) => self.out.push_back(Output::Up { handle, peer: asked, interval }),
                    // Up before the cancel reached it, or not made here
                    ended => {
                        if let Some((Some(failure), _)) = ended {
                            self.out.push_back(Output::ConnectFailed { peer, failure });
                        }
                        self.disconnect(now, handle, status::REMOTE_USER_TERMINATED);
                    }
                }
            }
            Event::Le(LeEvent::ConnectionUpdate { status, handle, interval }) if self.has(handle) => {
                self.out.push_back(Output::Interval { handle, status, interval });
            }
            Event::Le(LeEvent::LongTermKeyRequest { handle, rand, ediv }) => {
                if self.is_accepted(handle) {
                    self.out.push_back(Output::KeyAsked { handle, ediv, rand });
                } else {
                    self.reply_key(handle, None);
                }
            }
            // The device knows best what it can do
            Event::Le(LeEvent::ParameterRequest { handle, params }) => {
                self.command(LeCommand::ConnectionParameterReply { handle, params });
            }
            Event::DisconnectionComplete { status: status::SUCCESS, handle, reason } => self.on_down(handle, reason),
            Event::EncryptionChange { status: status::SUCCESS, handle, on, .. } => {
                self.encrypted(handle, if on { Ok(()) } else { Err(status::AUTHENTICATION_FAILURE) });
            }
            Event::EncryptionChange { status, handle, .. } => self.encrypted(handle, Err(status)),
            Event::KeyRefresh { status, handle } => {
                self.encrypted(handle, if status == status::SUCCESS { Ok(()) } else { Err(status) });
            }
            _ => {}
        }
    }

    fn on_down(&mut self, handle: u16, reason: u8) {
        if let Some(i) = self.links.iter().position(|l| l.handle == handle) {
            self.links.remove(i);
            self.out.push_back(Output::Down { handle, reason });
        }
    }

    pub fn on_refused(&mut self, command: &Command, status: u8) {
        match *command {
            Command::Le(LeCommand::CreateConnection { .. } | LeCommand::ExtendedCreateConnection { .. }) => {
                self.failed(status);
            }
            Command::Le(LeCommand::EnableEncryption { handle, .. }) => self.encrypted(handle, Err(status)),
            Command::Le(LeCommand::ConnectionUpdate { handle, .. }) => {
                self.out.push_back(Output::Interval { handle, status, interval: 0 });
            }
            Command::Disconnect { handle, .. } if status == status::UNKNOWN_CONNECTION => {
                self.on_down(handle, status::LOCAL_HOST_TERMINATED);
            }
            _ => {}
        }
    }

    /// The signaling channel of an LE link: a device asks for other
    /// parameters, which it gets if a link can have them. It gets no
    /// channels.
    pub fn on_signal(&mut self, handle: u16, payload: &[u8]) {
        let [code, id, l0, l1, data @ ..] = payload else { return };
        if usize::from(u16::from_le_bytes([*l0, *l1])) != data.len() || !self.has(handle) {
            return;
        }
        let answer = match (*code, data) {
            (PARAMETER_REQUEST, &[a, b, c, d, e, f, g, h]) => {
                let params = ConnectionParams {
                    interval_min: u16::from_le_bytes([a, b]),
                    interval_max: u16::from_le_bytes([c, d]),
                    latency: u16::from_le_bytes([e, f]),
                    timeout: u16::from_le_bytes([g, h]),
                };
                let taken = params.is_valid();
                if taken {
                    self.command(LeCommand::ConnectionUpdate { handle, params });
                }
                vec![PARAMETER_RESPONSE, *id, 2, 0, u8::from(!taken), 0]
            }
            // Answers are odd, requests even, up to the last pair of the
            // credit based channels; its credits (0x16) want none
            (0x14 | 0x17 | 0x19 | 0x06 | PARAMETER_REQUEST, _) => vec![REJECT, *id, 2, 0, 0, 0],
            _ => return,
        };
        self.out.push_back(Output::Signal { handle, payload: answer });
    }

    pub fn next_timeout(&self) -> Option<Time> {
        let links = self.links.iter().flat_map(|l| [l.encrypting, l.closing]).flatten();
        links.chain(self.attempt.as_ref().map(|a| a.deadline)).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        if let Some(a) = self.attempt.as_ref().filter(|a| a.deadline <= now) {
            if a.ended.is_none() {
                self.give_up(now, ConnectFailure::Timeout);
            } else {
                // The controller never told the end of it
                self.failed(status::CONNECTION_TIMEOUT);
            }
        }
        while let Some(l) = self.links.iter().find(|l| l.encrypting.is_some_and(|t| t <= now)) {
            self.encrypted(l.handle, Err(status::CONNECTION_TIMEOUT));
        }
        while let Some(l) = self.links.iter().find(|l| l.closing.is_some_and(|t| t <= now)) {
            self.on_down(l.handle, status::CONNECTION_TIMEOUT);
        }
    }
}

#[cfg(test)]
mod tests {
    use bt_proto::BdAddr;

    use super::*;

    const T0: Time = Time::ZERO;
    const S: Duration = Duration::from_secs(1);
    const PEER: LeAddr = LeAddr { random: true, addr: BdAddr([0xC3, 1, 2, 3, 4, 5]) };
    const SCAN: ScanTiming = ScanTiming { interval: 0x60, window: 0x30 };
    const PARAMS: ConnectionParams = ConnectionParams { interval_min: 8, interval_max: 24, latency: 0, timeout: 500 };

    fn out(l: &mut LeLinks) -> Vec<Output> {
        std::iter::from_fn(|| l.next_output()).collect()
    }

    fn command(c: LeCommand) -> Output {
        Output::Command(Command::Le(c))
    }

    fn complete(status: u8, role: Role) -> Event {
        Event::Le(LeEvent::ConnectionComplete { status, handle: 0x40, role, peer: PEER, interval: 24 })
    }

    fn failed(failure: ConnectFailure) -> Output {
        Output::ConnectFailed { peer: PEER, failure }
    }

    fn connecting() -> LeLinks {
        let mut l = LeLinks::default();
        l.connect(T0, PEER, SCAN, PARAMS, 8 * S);
        assert_eq!(out(&mut l), [command(LeCommand::CreateConnection { peer: PEER, scan: SCAN, params: PARAMS })]);
        l
    }

    fn connected() -> LeLinks {
        let mut l = connecting();
        l.on_event(T0, &complete(0, Role::Central));
        assert_eq!(out(&mut l), [Output::Up { handle: 0x40, peer: PEER, interval: 24 }]);
        l
    }

    #[test]
    fn a_link_comes_up_or_is_given_up_in_time() {
        let mut l = connecting();
        l.connect(T0, PEER, SCAN, PARAMS, S);
        assert_eq!(out(&mut l), [failed(ConnectFailure::Busy)]);
        l.on_timeout(l.next_timeout().unwrap());
        assert_eq!(out(&mut l), [command(LeCommand::CreateConnectionCancel)]);
        l.on_event(T0, &complete(2, Role::Central));
        assert_eq!(out(&mut l), [failed(ConnectFailure::Timeout)]);
        // The controller says nothing of a cancelled one
        let mut l = connecting();
        l.cancel(T0);
        l.cancel(T0);
        l.on_timeout(CANCEL_TIMEOUT);
        assert_eq!(out(&mut l), [command(LeCommand::CreateConnectionCancel), failed(ConnectFailure::Cancelled)]);
        assert_eq!(l.next_timeout(), None);
    }

    #[test]
    fn what_a_controller_refuses_or_brings_too_late() {
        let mut l = connecting();
        l.on_refused(&Command::Le(LeCommand::CreateConnection { peer: PEER, scan: SCAN, params: PARAMS }), 0x0C);
        assert_eq!(out(&mut l), [failed(ConnectFailure::Status(0x0C))]);
        let mut l = connecting();
        l.on_event(T0, &complete(0x3E, Role::Central));
        assert_eq!(out(&mut l), [failed(ConnectFailure::Status(0x3E))]);
        let mut l = connecting();
        l.cancel(T0);
        l.on_event(T0, &complete(0, Role::Central));
        let bye = Output::Command(Command::Disconnect { handle: 0x40, reason: 0x13 });
        assert_eq!(out(&mut l)[1..], [failed(ConnectFailure::Cancelled), bye]);
        // Nothing is advertised, so nobody connects to us; and the attempt
        // goes on
        let mut l = connecting();
        l.on_event(T0, &complete(0, Role::Peripheral));
        assert_eq!(out(&mut l).len(), 1);
        assert!(l.attempt.is_some());
    }

    #[test]
    fn one_device_may_connect_while_this_side_advertises() {
        let local = LeAddr { random: true, addr: BdAddr([0xDA, 5, 4, 3, 2, 1]) };
        let accepted = Output::Accepted { handle: 0x40, peer: PEER, interval: 24, local };
        let bye = Output::Command(Command::Disconnect { handle: 0x40, reason: 0x13 });
        // The attempt of this side goes on
        let mut l = connecting();
        l.accept(Some(local));
        l.on_event(T0, &complete(0, Role::Peripheral));
        assert_eq!(out(&mut l), [accepted]);
        assert!(l.attempt.is_some() && l.is_accepted(0x40));
        // Its central encrypts the link
        l.on_event(T0, &Event::Le(LeEvent::LongTermKeyRequest { handle: 0x40, rand: [1; 8], ediv: 2 }));
        assert_eq!(out(&mut l), [Output::KeyAsked { handle: 0x40, ediv: 2, rand: [1; 8] }]);
        l.reply_key(0x40, Some([3; 16]));
        assert_eq!(out(&mut l), [command(LeCommand::LongTermKeyReply { handle: 0x40, key: [3; 16] })]);
        l.on_event(T0, &Event::EncryptionChange { status: 0, handle: 0x40, on: true, aes_ccm: true, key_size: None });
        assert_eq!(out(&mut l), [Output::Encryption { handle: 0x40, result: Ok(()) }]);
        // Another one is not taken, nor one after the advertising ended
        l.on_event(T0, &complete(0, Role::Peripheral));
        assert_eq!(out(&mut l), [bye]);
        let mut l = LeLinks::default();
        l.accept(Some(local));
        l.accept(None);
        l.on_event(T0, &complete(0, Role::Peripheral));
        assert_eq!(out(&mut l).len(), 1);
        assert!(!l.is_accepted(0x40));
    }

    #[test]
    fn encryption_and_its_failures() {
        let on = |status, on| Event::EncryptionChange { status, handle: 0x40, on, aes_ccm: false, key_size: None };
        let told = |result| vec![Output::Encryption { handle: 0x40, result }];
        let mut l = connected();
        let encrypt = |l: &mut LeLinks| {
            l.encrypt(T0, 0x40, [1; 16], 2, [3; 8]);
            assert_eq!(out(l).len(), 1);
        };
        encrypt(&mut l);
        l.on_event(T0, &on(0, true));
        assert_eq!(out(&mut l), told(Ok(())));
        assert!(l.is_encrypted(0x40));
        // A second key on an encrypted link
        encrypt(&mut l);
        l.on_event(T0, &Event::KeyRefresh { status: 0, handle: 0x40 });
        assert_eq!(out(&mut l), told(Ok(())));
        encrypt(&mut l);
        l.on_event(T0, &on(6, false));
        assert_eq!(out(&mut l), told(Err(6)));
        assert!(!l.is_encrypted(0x40));
        encrypt(&mut l);
        l.on_timeout(ENCRYPTION_TIMEOUT);
        assert_eq!(out(&mut l), told(Err(status::CONNECTION_TIMEOUT)));
        l.encrypt(T0, 0x41, [1; 16], 2, [3; 8]);
        assert_eq!(out(&mut l), [Output::Encryption { handle: 0x41, result: Err(2) }]);
    }

    #[test]
    fn a_link_ends_even_if_nothing_tells() {
        let mut l = connected();
        l.disconnect(T0, 0x40, 0x13);
        l.disconnect(T0, 0x40, 0x13);
        assert_eq!(out(&mut l).len(), 1);
        l.on_timeout(CLOSE_TIMEOUT);
        assert_eq!(out(&mut l), [Output::Down { handle: 0x40, reason: status::CONNECTION_TIMEOUT }]);
        let mut l = connected();
        l.on_event(T0, &Event::DisconnectionComplete { status: 0, handle: 0x40, reason: 0x3D });
        l.on_event(T0, &Event::DisconnectionComplete { status: 0, handle: 0x40, reason: 0x3D });
        assert_eq!(out(&mut l), [Output::Down { handle: 0x40, reason: 0x3D }]);
        assert!(!l.has(0x40));
    }

    #[test]
    fn a_device_asks_for_other_parameters() {
        let mut l = connected();
        let update = command(LeCommand::ConnectionUpdate { handle: 0x40, params: PARAMS });
        l.on_signal(0x40, &[0x12, 5, 8, 0, 8, 0, 24, 0, 0, 0, 0xF4, 1]);
        let answer = |payload: &[u8]| Output::Signal { handle: 0x40, payload: payload.to_vec() };
        assert_eq!(out(&mut l), [update, answer(&[0x13, 5, 2, 0, 0, 0])]);
        // Not what a link can have
        l.on_signal(0x40, &[0x12, 6, 8, 0, 0, 0, 24, 0, 0, 0, 0xF4, 1]);
        assert_eq!(out(&mut l), [answer(&[0x13, 6, 2, 0, 1, 0])]);
        // A channel, a request cut short, answers and rubbish
        l.on_signal(0x40, &[0x14, 7, 1, 0, 0]);
        l.on_signal(0x40, &[0x12, 8, 1, 0, 0]);
        assert_eq!(out(&mut l), [answer(&[1, 7, 2, 0, 0, 0]), answer(&[1, 8, 2, 0, 0, 0])]);
        for quiet in [&[][..], &[0x01, 1, 0, 0], &[0x13, 1, 2, 0, 0, 0], &[0x12, 1, 9, 0], &[0x55, 1, 0, 0]] {
            l.on_signal(0x40, quiet);
        }
        l.on_signal(0x41, &[0x14, 7, 1, 0, 0]);
        assert_eq!(out(&mut l), []);
        l.on_event(T0, &Event::Le(LeEvent::ParameterRequest { handle: 0x40, params: PARAMS }));
        l.on_event(T0, &Event::Le(LeEvent::LongTermKeyRequest { handle: 0x40, rand: [0; 8], ediv: 0 }));
        assert_eq!(
            out(&mut l),
            [
                command(LeCommand::ConnectionParameterReply { handle: 0x40, params: PARAMS }),
                command(LeCommand::LongTermKeyNegativeReply { handle: 0x40 })
            ]
        );
    }

    #[test]
    fn a_new_interval_is_told() {
        let mut l = connected();
        l.update(0x40, PARAMS);
        assert_eq!(out(&mut l).len(), 1);
        l.on_event(T0, &Event::Le(LeEvent::ConnectionUpdate { status: 0, handle: 0x40, interval: 12 }));
        l.update(0x40, ConnectionParams { latency: 500, ..PARAMS });
        l.update(0x41, PARAMS);
        let told = |handle, status, interval| Output::Interval { handle, status, interval };
        assert_eq!(out(&mut l), [told(0x40, 0, 12), told(0x40, 0x11, 0), told(0x41, 2, 0)]);
    }
}
