//! Looking for devices: inquiries, and names asked of single devices. One of
//! each at a time; who asks decides when (a page during an inquiry stalls
//! many controllers).

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::hci::{Command, Event, Inquired, status};

use crate::Time;

/// Units of an inquiry's length
const UNIT: Duration = Duration::from_millis(1280);
/// Beyond its length: the controller lost it
const INQUIRY_GRACE: Duration = Duration::from_secs(5);
/// What was cancelled ends at once
const CANCEL_TIMEOUT: Duration = Duration::from_secs(2);
/// Results with the signal strength and the extended inquiry response, which
/// mostly has the name
const EXTENDED_RESULTS: u8 = 0x02;

/// A device's name, kept out of `Debug`
#[derive(Clone, PartialEq, Eq)]
pub struct Name(pub String);

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Name(..)")
    }
}

/// How a device is paged soonest, from its answer to an inquiry
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PagingHint {
    /// Page scan repetition mode
    pub repetition: u8,
    pub clock_offset: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InquiryEvent {
    /// A device answered; one may do so many times
    Found { addr: BdAddr, class: u32, rssi: Option<i8>, name: Option<Name>, hint: PagingHint },
    /// The inquiry is over (HCI status)
    Ended(u8),
    /// What a device said its name is, or why it did not (HCI status)
    Named { addr: BdAddr, result: Result<Name, u8> },
}

#[derive(Debug)]
struct Asked {
    addr: BdAddr,
    deadline: Time,
    cancelled: bool,
}

#[derive(Debug, Default)]
pub struct Inquiry {
    /// Until when the inquiry may take, while one runs
    running: Option<Time>,
    cancelled: bool,
    asked: Option<Asked>,
    commands: VecDeque<Command>,
    out: VecDeque<InquiryEvent>,
}

impl Inquiry {
    pub fn next_command(&mut self) -> Option<Command> {
        self.commands.pop_front()
    }

    pub fn next_event(&mut self) -> Option<InquiryEvent> {
        self.out.pop_front()
    }

    /// Looks for devices for `units` x 1.28 s. [`InquiryEvent::Ended`]
    /// follows in any case.
    pub fn start(&mut self, now: Time, units: u8) {
        if self.running.is_some() {
            return self.out.push_back(InquiryEvent::Ended(status::COMMAND_DISALLOWED));
        }
        // 0x30 is the most there is
        let units = units.clamp(1, 0x30);
        self.running = Some(now + UNIT * units.into() + INQUIRY_GRACE);
        self.cancelled = false;
        self.commands.push_back(Command::WriteInquiryMode { mode: EXTENDED_RESULTS });
        self.commands.push_back(Command::Inquiry { units });
    }

    pub fn cancel(&mut self, now: Time) {
        if self.running.is_some() && !std::mem::replace(&mut self.cancelled, true) {
            self.running = Some(now + CANCEL_TIMEOUT);
            self.commands.push_back(Command::InquiryCancel);
        }
    }

    /// Asks a device for its name; [`InquiryEvent::Named`] follows
    pub fn ask_name(&mut self, now: Time, addr: BdAddr, hint: PagingHint, within: Duration) {
        if self.asked.is_some() {
            let result = Err(status::COMMAND_DISALLOWED);
            return self.out.push_back(InquiryEvent::Named { addr, result });
        }
        self.asked = Some(Asked { addr, deadline: now + within, cancelled: false });
        let PagingHint { repetition, clock_offset } = hint;
        self.commands.push_back(Command::RemoteNameRequest { addr, repetition, clock_offset });
    }

    /// A device that does not answer would hold the controller for the page
    /// timeout
    pub fn cancel_name(&mut self, now: Time) {
        if let Some(a) = self.asked.as_mut().filter(|a| !a.cancelled) {
            a.cancelled = true;
            a.deadline = now + CANCEL_TIMEOUT;
            self.commands.push_back(Command::RemoteNameRequestCancel { addr: a.addr });
        }
    }

    fn ended(&mut self, status: u8) {
        if self.running.take().is_some() {
            self.out.push_back(InquiryEvent::Ended(status));
        }
    }

    fn named(&mut self, addr: BdAddr, result: Result<Name, u8>) {
        if self.asked.take_if(|a| a.addr == addr).is_some() {
            self.out.push_back(InquiryEvent::Named { addr, result });
        }
    }

    pub fn on_event(&mut self, event: Event) {
        match event {
            Event::InquiryResult { devices } if self.running.is_some() => {
                self.out.extend(devices.into_iter().map(|d| {
                    let Inquired { addr, class, rssi, name, repetition, clock_offset } = d;
                    let hint = PagingHint { repetition, clock_offset };
                    InquiryEvent::Found { addr, class, rssi, name: name.map(Name), hint }
                }));
            }
            Event::InquiryComplete { status } => self.ended(status),
            Event::RemoteName { status: status::SUCCESS, addr, name } => self.named(addr, Ok(Name(name))),
            Event::RemoteName { status, addr, .. } => self.named(addr, Err(status)),
            _ => {}
        }
    }

    pub fn on_answered(&mut self, command: &Command) {
        // No event tells the end of a cancelled inquiry
        if *command == Command::InquiryCancel {
            self.ended(status::SUCCESS);
        }
    }

    pub fn on_refused(&mut self, command: &Command, status: u8) {
        match *command {
            Command::Inquiry { .. } | Command::InquiryCancel => self.ended(status),
            Command::RemoteNameRequest { addr, .. } => self.named(addr, Err(status)),
            _ => {}
        }
    }

    pub fn next_timeout(&self) -> Option<Time> {
        self.running.into_iter().chain(self.asked.as_ref().map(|a| a.deadline)).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        if self.running.is_some_and(|t| t <= now) {
            if self.cancelled {
                self.ended(status::CONNECTION_TIMEOUT);
            } else {
                self.cancel(now);
            }
        }
        if let Some(&Asked { addr, cancelled, .. }) = self.asked.as_ref().filter(|a| a.deadline <= now) {
            if cancelled {
                self.named(addr, Err(status::PAGE_TIMEOUT));
            } else {
                self.cancel_name(now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: BdAddr = BdAddr([0, 1, 2, 3, 4, 5]);
    const B: BdAddr = BdAddr([9, 1, 2, 3, 4, 5]);
    const S: Duration = Duration::from_secs(1);
    const HINT: PagingHint = PagingHint { repetition: 1, clock_offset: 0x8123 };

    fn commands(i: &mut Inquiry) -> Vec<u16> {
        std::iter::from_fn(|| i.next_command()).map(|c| c.opcode()).collect()
    }

    #[test]
    fn an_inquiry_from_start_to_end() {
        let mut i = Inquiry::default();
        let found = || Inquired {
            addr: A,
            class: 0x240404,
            rssi: Some(-40),
            name: Some("X".into()),
            repetition: 1,
            clock_offset: 0x8123,
        };
        // Left over from the one before
        i.on_event(Event::InquiryResult { devices: vec![found()] });
        i.on_event(Event::InquiryComplete { status: 0 });
        assert_eq!(i.next_event(), None);
        i.start(Time::ZERO, 8);
        assert_eq!(commands(&mut i), [0x0C45, 0x0401]);
        // An old controller has one kind of result only
        i.on_refused(&Command::WriteInquiryMode { mode: 2 }, 1);
        i.on_event(Event::InquiryResult { devices: vec![found()] });
        let name = Some(Name("X".into()));
        let event = InquiryEvent::Found { addr: A, class: 0x240404, rssi: Some(-40), name, hint: HINT };
        assert_eq!(format!("{event:?}").find('X'), None);
        assert_eq!(i.next_event(), Some(event));
        // One at a time
        i.start(Time::ZERO, 8);
        assert_eq!(i.next_event(), Some(InquiryEvent::Ended(status::COMMAND_DISALLOWED)));
        i.on_event(Event::InquiryComplete { status: 0 });
        assert_eq!((i.next_event(), i.next_event()), (Some(InquiryEvent::Ended(0)), None));
        assert_eq!((commands(&mut i), i.next_timeout()), (vec![], None));
    }

    #[test]
    fn an_inquiry_always_ends() {
        let mut i = Inquiry::default();
        i.start(Time::ZERO, 2);
        i.on_refused(&Command::Inquiry { units: 2 }, 0x0C);
        assert_eq!(i.next_event(), Some(InquiryEvent::Ended(0x0C)));
        i.start(Time::ZERO, 2);
        commands(&mut i);
        i.cancel(S);
        i.cancel(S);
        assert_eq!(commands(&mut i), [0x0402]);
        i.on_answered(&Command::InquiryCancel);
        assert_eq!(i.next_event(), Some(InquiryEvent::Ended(0)));
        // The controller says nothing at all
        i.start(Time::ZERO, 2);
        for _ in 0..2 {
            assert_eq!(i.next_event(), None);
            let t = i.next_timeout().unwrap();
            i.on_timeout(t);
        }
        assert_eq!(i.next_event(), Some(InquiryEvent::Ended(status::CONNECTION_TIMEOUT)));
        assert_eq!(i.next_timeout(), None);
    }

    #[test]
    fn a_name_comes_or_is_given_up() {
        let mut i = Inquiry::default();
        i.ask_name(Time::ZERO, A, HINT, 5 * S);
        assert_eq!(commands(&mut i), [0x0419]);
        i.ask_name(Time::ZERO, B, HINT, 5 * S);
        let refused = InquiryEvent::Named { addr: B, result: Err(status::COMMAND_DISALLOWED) };
        assert_eq!(i.next_event(), Some(refused));
        // Another device's is not taken for it
        i.on_event(Event::RemoteName { status: 0, addr: B, name: "Y".into() });
        assert_eq!(i.next_event(), None);
        i.on_event(Event::RemoteName { status: 0, addr: A, name: "X".into() });
        assert_eq!(i.next_event(), Some(InquiryEvent::Named { addr: A, result: Ok(Name("X".into())) }));
        i.ask_name(Time::ZERO, A, HINT, 5 * S);
        commands(&mut i);
        i.on_timeout(5 * S);
        assert_eq!((commands(&mut i), i.next_timeout()), (vec![0x041A], Some(7 * S)));
        i.on_timeout(7 * S);
        assert_eq!(i.next_event(), Some(InquiryEvent::Named { addr: A, result: Err(status::PAGE_TIMEOUT) }));
        assert_eq!(i.next_timeout(), None);
        i.ask_name(Time::ZERO, A, HINT, 5 * S);
        i.on_refused(&Command::RemoteNameRequest { addr: A, repetition: 1, clock_offset: 0 }, 2);
        assert_eq!(i.next_event(), Some(InquiryEvent::Named { addr: A, result: Err(2) }));
    }
}
