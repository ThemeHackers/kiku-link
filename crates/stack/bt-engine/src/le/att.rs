//! The GATT client (Core Vol 3 Part F and G): one request at a time on each
//! link, the others wait. What a device asks of this side goes to the server
//! above ([`Att::serve`]); without one the answer is "none".

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::att::{self, Pdu, Request, Uuid, error, uuid};
use bt_proto::l2cap::frame;

use crate::Time;

/// A server that does not answer in this time never will: the bearer is of
/// no use any more (Vol 3 Part F, 3.3.3)
const TIMEOUT: Duration = Duration::from_secs(30);
/// What this side takes: a whole value with the header of any PDU
const MTU: u16 = 517;
/// More than any device has: a server that never comes to an end
const MAX_SERVICES: usize = 256;
const MAX_CHARACTERISTICS: usize = 2048;

/// The operation ended with its link, or there is no such link
pub const LINK_GONE: u8 = 0x1F;
/// The server stopped answering
pub const NO_ANSWER: u8 = 0x7F;

pub mod property {
    pub const WRITE_WITHOUT_RESPONSE: u8 = 0x04;
    pub const WRITE: u8 = 0x08;
    pub const NOTIFY: u8 = 0x10;
    pub const INDICATE: u8 = 0x20;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Characteristic {
    pub uuid: Uuid,
    pub declaration: u16,
    pub value: u16,
    /// The last handle of its descriptors
    pub end: u16,
    pub properties: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub uuid: Uuid,
    pub start: u16,
    pub end: u16,
    /// Of a service found only because another one includes it: that one's
    /// first handle
    pub included_by: Option<u16>,
    pub characteristics: Vec<Characteristic>,
}

/// What to do
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    /// All services and their characteristics
    Discover,
    Read {
        value: u16,
    },
    /// Every attribute of a type in a range of handles
    ReadByType {
        start: u16,
        end: u16,
        uuid: u16,
    },
    Write {
        value: u16,
        data: Vec<u8>,
    },
    /// Without an answer of the device: done once it is on its way
    WriteCommand {
        value: u16,
        data: Vec<u8>,
    },
    /// Has the server send a value whenever it changes, with a confirmation
    /// or without
    Subscribe {
        value: u16,
        end: u16,
        indicate: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Services(Vec<Service>),
    Value(Vec<u8>),
    /// Handles with their values
    Values(Vec<(u16, Vec<u8>)>),
    Done,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Frame {
        handle: u16,
        frame: Vec<u8>,
    },
    /// The end of an operation; else an ATT error code
    Done {
        id: u32,
        result: Result<Answer, u8>,
    },
    /// The device sent a value
    Value {
        handle: u16,
        value: u16,
        data: Vec<u8>,
    },
    /// The device's client asks this side's server: a request, a write
    /// without an answer, or the confirmation of an indication
    Asked {
        handle: u16,
        pdu: Vec<u8>,
    },
    /// Told to the server as well: how long its answers may be
    Mtu {
        handle: u16,
        mtu: u16,
    },
}

/// How far a discovery is
#[derive(Debug, Default)]
struct Discovery {
    services: Vec<Service>,
    step: Step,
    /// The next handle to ask for, in the service at `index`
    next: u16,
    index: usize,
    /// Included services with long UUIDs, which are read one by one: the
    /// index of the including service, first and last handle
    unnamed: VecDeque<(usize, u16, u16)>,
    found: usize,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Step {
    #[default]
    Primary,
    Included,
    IncludedUuid,
    Characteristics,
}

#[derive(Debug)]
enum Work {
    Discover(Discovery),
    Read { value: u16, data: Vec<u8> },
    ReadByType { next: u16, end: u16, uuid: u16, found: Vec<(u16, Vec<u8>)> },
    Write { value: u16, data: Vec<u8>, sent: usize, failed: Option<u8> },
    Subscribe { value: u16, end: u16, indicate: bool, descriptor: Option<u16> },
}

#[derive(Debug)]
struct Link {
    handle: u16,
    mtu: u16,
    mtu_asked: bool,
    queue: VecDeque<(u32, Work)>,
    /// The request that awaits its answer, and until when
    asked: Option<(u8, Time)>,
    dead: bool,
}

#[derive(Debug, Default)]
pub struct Att {
    links: Vec<Link>,
    /// There is a server above
    serves: bool,
    out: VecDeque<Output>,
}

/// What a step of an operation leads to
enum Next {
    Ask(Request),
    End(Result<Answer, u8>),
}

impl Att {
    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    /// Whether what devices ask is passed on ([`Output::Asked`])
    pub fn serve(&mut self, on: bool) {
        self.serves = on;
    }

    /// The server's answer, or a value it tells a device
    pub fn send_pdu(&mut self, handle: u16, pdu: &[u8]) {
        if self.links.iter().any(|l| l.handle == handle) {
            self.send(handle, pdu);
        }
    }

    fn agree(&mut self, i: usize, theirs: u16) {
        let l = &mut self.links[i];
        l.mtu = theirs.clamp(att::DEFAULT_MTU, MTU);
        if self.serves {
            self.out.push_back(Output::Mtu { handle: l.handle, mtu: l.mtu });
        }
    }

    pub fn on_link_up(&mut self, handle: u16) {
        self.on_link_down(handle);
        self.links.push(Link {
            handle,
            mtu: att::DEFAULT_MTU,
            mtu_asked: false,
            queue: VecDeque::new(),
            asked: None,
            dead: false,
        });
    }

    pub fn on_link_down(&mut self, handle: u16) {
        if let Some(i) = self.links.iter().position(|l| l.handle == handle) {
            for (id, _) in self.links.remove(i).queue {
                self.out.push_back(Output::Done { id, result: Err(LINK_GONE) });
            }
        }
    }

    /// Queues an operation: [`Output::Done`] with its `id` ends it
    pub fn start(&mut self, now: Time, handle: u16, id: u32, operation: Operation) {
        let gone = |code| Output::Done { id, result: Err(code) };
        let Some(i) = self.links.iter().position(|l| l.handle == handle) else {
            return self.out.push_back(gone(LINK_GONE));
        };
        let l = &mut self.links[i];
        if l.dead {
            return self.out.push_back(gone(NO_ANSWER));
        }
        let work = match operation {
            Operation::WriteCommand { value, data } => {
                let fits = data.len() + 3 <= l.mtu.into();
                if fits {
                    let frame = frame(att::CID, &att::write_command(value, &data));
                    self.out.push_back(Output::Frame { handle, frame });
                }
                // Invalid Attribute Value Length
                let result = if fits { Ok(Answer::Done) } else { Err(0x0D) };
                return self.out.push_back(Output::Done { id, result });
            }
            Operation::Discover => Work::Discover(Discovery { next: 1, ..Discovery::default() }),
            Operation::Read { value } => Work::Read { value, data: Vec::new() },
            Operation::ReadByType { start, end, uuid } => {
                Work::ReadByType { next: start, end, uuid, found: Vec::new() }
            }
            Operation::Write { value, data } => Work::Write { value, data, sent: 0, failed: None },
            Operation::Subscribe { value, end, indicate } => Work::Subscribe { value, end, indicate, descriptor: None },
        };
        l.queue.push_back((id, work));
        self.advance(now, i);
    }

    fn send(&mut self, handle: u16, pdu: &[u8]) {
        self.out.push_back(Output::Frame { handle, frame: frame(att::CID, pdu) });
    }

    /// The link is secured. With a server above, the device may ask it at
    /// once: the MTU is agreed on now, not with the first operation.
    pub fn on_secured(&mut self, now: Time, handle: u16) {
        let Some(l) = self.links.iter_mut().find(|l| l.handle == handle && !l.mtu_asked) else { return };
        if self.serves {
            let request = Request::ExchangeMtu(MTU);
            l.mtu_asked = true;
            l.asked = Some((request.opcode(), now + TIMEOUT));
            self.send(handle, &request.encode());
        }
    }

    /// Sends the next request, if none is under way
    fn advance(&mut self, now: Time, i: usize) {
        loop {
            let l = &mut self.links[i];
            if l.asked.is_some() || l.dead {
                return;
            }
            let Some((id, work)) = l.queue.front_mut() else { return };
            let next = if l.mtu_asked { work.next(l.mtu) } else { Next::Ask(Request::ExchangeMtu(MTU)) };
            match next {
                Next::Ask(request) => {
                    l.mtu_asked = true;
                    l.asked = Some((request.opcode(), now + TIMEOUT));
                    let handle = l.handle;
                    return self.send(handle, &request.encode());
                }
                Next::End(result) => {
                    let id = *id;
                    l.queue.pop_front();
                    self.out.push_back(Output::Done { id, result });
                }
            }
        }
    }

    /// A PDU on the link's ATT channel
    pub fn on_pdu(&mut self, now: Time, handle: u16, pdu: &[u8]) {
        let Some(i) = self.links.iter().position(|l| l.handle == handle) else { return };
        let answers = |code: u8| {
            self.links[i].asked.is_some_and(|(asked, _)| {
                pdu.first() == Some(&code)
                    && (code != 0x01 || pdu.get(1) == Some(&asked))
                    && (code == 0x01 || code == asked + 1)
            })
        };
        let is_answer = pdu.first().is_some_and(|c| answers(*c));
        match Pdu::parse(pdu) {
            Ok(Pdu::Notification { handle: value, value: data }) => {
                self.out.push_back(Output::Value { handle, value, data });
            }
            Ok(Pdu::Indication { handle: value, value: data }) => {
                self.send(handle, &att::confirmation());
                self.out.push_back(Output::Value { handle, value, data });
            }
            Ok(Pdu::Request { opcode: 0x02, .. }) => {
                // The device's client speaks first: its size counts as well
                if let Some(Ok(mtu)) = pdu.get(1..3).map(<[u8; 2]>::try_from) {
                    self.agree(i, u16::from_le_bytes(mtu));
                }
                self.send(handle, &att::mtu_response(MTU));
            }
            // Write Command, confirmation
            Ok(Pdu::Request { .. }) if self.serves => self.out.push_back(Output::Asked { handle, pdu: pdu.to_vec() }),
            Ok(Pdu::Ignored) if self.serves && matches!(pdu.first(), Some(0x52 | 0x1E)) => {
                self.out.push_back(Output::Asked { handle, pdu: pdu.to_vec() });
            }
            Ok(Pdu::Request { opcode, handle: attribute }) => {
                let code = match opcode {
                    // Searches find nothing, everything else has no handle
                    0x04 | 0x06 | 0x08 | 0x10 => error::ATTRIBUTE_NOT_FOUND,
                    0x0A | 0x0C | 0x12 | 0x16 => error::INVALID_HANDLE,
                    _ => error::REQUEST_NOT_SUPPORTED,
                };
                self.send(handle, &att::error_response(opcode, attribute, code));
            }
            Ok(Pdu::Ignored) => {}
            Ok(answer) if is_answer => self.on_answer(now, i, answer),
            // Nobody asked
            Ok(_) => {}
            // An answer that cannot be read is one all the same
            Err(_) if is_answer => {
                let request = self.links[i].asked.map_or(0, |a| a.0);
                self.on_answer(now, i, Pdu::Error { request, handle: 0, code: error::UNLIKELY_ERROR });
            }
            Err(_) => {}
        }
    }

    fn on_answer(&mut self, now: Time, i: usize, answer: Pdu) {
        let l = &mut self.links[i];
        l.asked = None;
        match answer {
            Pdu::Mtu(mtu) => self.agree(i, mtu),
            // A server that knows no other MTU says so
            Pdu::Error { request: 0x02, .. } => {}
            answer => {
                if let Some((id, work)) = l.queue.front_mut()
                    && let Some(result) = work.on_answer(answer, l.mtu)
                {
                    let id = *id;
                    l.queue.pop_front();
                    self.out.push_back(Output::Done { id, result });
                }
            }
        }
        self.advance(now, i);
    }

    pub fn next_timeout(&self) -> Option<Time> {
        self.links.iter().filter_map(|l| l.asked).map(|a| a.1).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        for l in self.links.iter_mut().filter(|l| l.asked.is_some_and(|a| a.1 <= now)) {
            l.asked = None;
            l.dead = true;
            for (id, _) in l.queue.drain(..) {
                self.out.push_back(Output::Done { id, result: Err(NO_ANSWER) });
            }
        }
    }
}

impl Work {
    /// The next request, or the end
    fn next(&mut self, mtu: u16) -> Next {
        let room = usize::from(mtu);
        match self {
            Work::Discover(d) => d.next(),
            Work::Read { value, data } if data.is_empty() => Next::Ask(Request::Read { handle: *value }),
            Work::Read { value, data } => Next::Ask(Request::ReadBlob { handle: *value, offset: data.len() as u16 }),
            Work::ReadByType { next, end, uuid, .. } => {
                Next::Ask(Request::ReadByType { start: *next, end: *end, uuid: *uuid })
            }
            Work::Write { value, data, sent: 0, .. } if data.len() + 3 <= room => {
                Next::Ask(Request::Write { handle: *value, value: data.clone() })
            }
            Work::Write { data, .. } if data.len() > att::MAX_VALUE => Next::End(Err(0x0D)),
            Work::Write { value, data, sent, failed } => {
                if *sent == data.len() || failed.is_some() {
                    return Next::Ask(Request::ExecuteWrite { write: failed.is_none() });
                }
                let part = &data[*sent..data.len().min(*sent + room - 5)];
                let request = Request::PrepareWrite { handle: *value, offset: *sent as u16, value: part.to_vec() };
                *sent += part.len();
                Next::Ask(request)
            }
            Work::Subscribe { value, end, indicate, descriptor } => {
                let Some(start) = value.checked_add(1).filter(|s| s <= end) else {
                    return Next::End(Err(error::ATTRIBUTE_NOT_FOUND));
                };
                match descriptor {
                    // Bit 0: notifications, bit 1: indications
                    Some(d) => Next::Ask(Request::Write { handle: *d, value: vec![if *indicate { 2 } else { 1 }, 0] }),
                    None => Next::Ask(Request::FindInformation { start, end: *end }),
                }
            }
        }
    }

    /// Takes the answer to that request; the result, once there is one
    fn on_answer(&mut self, answer: Pdu, mtu: u16) -> Option<Result<Answer, u8>> {
        match (self, answer) {
            (Work::Discover(d), answer) => d.on_answer(answer),
            (Work::Read { data, .. }, Pdu::Value { value, .. }) => {
                // A part as long as fits: there may be more
                let more = value.len() + 1 >= mtu.into() && data.len() + value.len() < att::MAX_VALUE;
                data.extend_from_slice(&value);
                (!more).then(|| Ok(Answer::Value(std::mem::take(data))))
            }
            // A server without Read Blob, or a value that just fits
            (Work::Read { data, .. }, Pdu::Error { request: 0x0C, .. }) => {
                Some(Ok(Answer::Value(std::mem::take(data))))
            }
            (Work::ReadByType { next, end, found, .. }, Pdu::Types(list)) => {
                let last = list.last().map_or(0, |l| l.0);
                found.extend(list);
                let more = last >= *next && last < *end && found.len() < MAX_CHARACTERISTICS;
                *next = last.saturating_add(1);
                (!more).then(|| Ok(Answer::Values(std::mem::take(found))))
            }
            // No more of them
            (Work::ReadByType { found, .. }, Pdu::Error { code: error::ATTRIBUTE_NOT_FOUND, .. })
                if !found.is_empty() =>
            {
                Some(Ok(Answer::Values(std::mem::take(found))))
            }
            (Work::Write { .. }, Pdu::Written) => Some(Ok(Answer::Done)),
            (Work::Write { failed, .. }, Pdu::Executed) => Some(failed.map_or(Ok(Answer::Done), Err)),
            (Work::Write { data, sent, failed, .. }, Pdu::Prepared { offset, value, .. }) => {
                // It must repeat what it was sent
                let start = usize::from(offset);
                if start + value.len() != *sent || data.get(start..*sent) != Some(&value[..]) {
                    *failed = Some(error::UNLIKELY_ERROR);
                }
                None
            }
            // What it took before is dropped by an Execute Write
            (Work::Write { failed, sent, .. }, Pdu::Error { request: 0x16, code, .. }) if *sent > 0 => {
                *failed = Some(code);
                None
            }
            (Work::Write { failed, .. }, Pdu::Error { request: 0x18, code, .. }) => Some(Err(failed.unwrap_or(code))),
            (Work::Subscribe { end, value, descriptor, .. }, Pdu::Information(found)) => {
                let config = found.iter().find(|f| f.1 == Some(uuid::CLIENT_CONFIGURATION) && f.0 > *value);
                match (config, found.last()) {
                    (Some((handle, _)), _) if handle <= end => {
                        *descriptor = Some(*handle);
                        None
                    }
                    // Further descriptors
                    (None, Some((last, _))) if *last > *value && last < end => {
                        *value = *last;
                        None
                    }
                    _ => Some(Err(error::ATTRIBUTE_NOT_FOUND)),
                }
            }
            (Work::Subscribe { descriptor: Some(_), .. }, Pdu::Written) => Some(Ok(Answer::Done)),
            (_, Pdu::Error { code, .. }) => Some(Err(code)),
            _ => Some(Err(error::UNLIKELY_ERROR)),
        }
    }
}

impl Discovery {
    fn next(&mut self) -> Next {
        loop {
            match self.step {
                Step::Primary => {
                    let uuid = uuid::PRIMARY_SERVICE;
                    return Next::Ask(Request::ReadByGroupType { start: self.next, end: 0xFFFF, uuid });
                }
                Step::IncludedUuid => match self.unnamed.front() {
                    Some(&(_, start, _)) => return Next::Ask(Request::Read { handle: start }),
                    None => self.go(Step::Characteristics, 0),
                },
                Step::Included | Step::Characteristics => {
                    // Included services are not searched for others
                    let s = self
                        .services
                        .get(self.index)
                        .filter(|s| self.step != Step::Included || s.included_by.is_none());
                    let Some((start, end)) = s.map(|s| (s.start, s.end)) else {
                        if self.step == Step::Characteristics {
                            self.close_characteristics();
                            return Next::End(Ok(Answer::Services(std::mem::take(&mut self.services))));
                        }
                        self.go(Step::IncludedUuid, 0);
                        continue;
                    };
                    let start = self.next.max(start);
                    if start == 0 || start > end {
                        self.go(self.step, self.index + 1);
                        continue;
                    }
                    let included = self.step == Step::Included;
                    let uuid = if included { uuid::INCLUDE } else { uuid::CHARACTERISTIC };
                    return Next::Ask(Request::ReadByType { start, end, uuid });
                }
            }
        }
    }

    fn go(&mut self, step: Step, index: usize) {
        (self.step, self.index, self.next) = (step, index, 0);
    }

    /// Goes on behind the last handle of an answer. False: the server went
    /// backwards, or that was the last one.
    fn behind(&mut self, last: u16) -> bool {
        match last.checked_add(1) {
            Some(next) if next > self.next => {
                self.next = next;
                true
            }
            _ => false,
        }
    }

    fn step_over(&mut self) {
        match self.step {
            Step::Primary => self.go(Step::Included, 0),
            Step::IncludedUuid => {
                self.unnamed.pop_front();
            }
            step => self.go(step, self.index + 1),
        }
    }

    fn on_answer(&mut self, answer: Pdu) -> Option<Result<Answer, u8>> {
        match (self.step, answer) {
            (_, Pdu::Error { code: error::ATTRIBUTE_NOT_FOUND, .. }) => self.step_over(),
            // Included services are of little use: without them then
            (Step::Included | Step::IncludedUuid, Pdu::Error { .. }) => self.step_over(),
            (_, Pdu::Error { code, .. }) => return Some(Err(code)),
            (Step::Primary, Pdu::Groups(groups)) => {
                let mut last = 0;
                for (start, end, uuid) in groups {
                    let (Ok(uuid), true) = (Uuid::parse(&uuid), start <= end) else { continue };
                    last = end;
                    if start >= self.next {
                        self.add_service(Service { uuid, start, end, included_by: None, characteristics: Vec::new() });
                    }
                }
                if self.services.len() >= MAX_SERVICES || !self.behind(last) {
                    self.step_over();
                }
            }
            (Step::Included, Pdu::Types(list)) => {
                let mut last = 0;
                for (handle, v) in list {
                    last = handle;
                    let [a, b, c, d, uuid @ ..] = &v[..] else { continue };
                    let (start, end) = (u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d]));
                    if start > end || self.services.iter().any(|s| s.start == start) {
                        continue;
                    }
                    if let Ok(uuid) = Uuid::parse(uuid) {
                        self.include(self.index, uuid, start, end);
                    } else if self.unnamed.len() < MAX_SERVICES {
                        self.unnamed.push_back((self.index, start, end));
                    }
                }
                if !self.behind(last) {
                    self.step_over();
                }
            }
            (Step::IncludedUuid, Pdu::Value { value, .. }) => {
                if let Some((by, start, end)) = self.unnamed.pop_front()
                    && let Ok(uuid) = Uuid::parse(&value)
                {
                    self.include(by, uuid, start, end);
                }
            }
            (Step::Characteristics, Pdu::Types(list)) => {
                let mut last = 0;
                for (declaration, v) in list {
                    last = declaration;
                    let [properties, a, b, uuid @ ..] = &v[..] else { continue };
                    let value = u16::from_le_bytes([*a, *b]);
                    let s = &mut self.services[self.index];
                    if let Ok(uuid) = Uuid::parse(uuid)
                        && (declaration..=s.end).contains(&value)
                        && declaration >= s.start
                    {
                        let properties = *properties;
                        let end = s.end;
                        s.characteristics.push(Characteristic { uuid, declaration, value, end, properties });
                        self.found += 1;
                    }
                }
                if self.found >= MAX_CHARACTERISTICS || !self.behind(last) {
                    self.step_over();
                }
            }
            _ => return Some(Err(error::UNLIKELY_ERROR)),
        }
        None
    }

    fn add_service(&mut self, service: Service) {
        if self.services.len() < MAX_SERVICES {
            self.services.push(service);
        }
    }

    fn include(&mut self, by: usize, uuid: Uuid, start: u16, end: u16) {
        let included_by = self.services.get(by).map(|s| s.start);
        if self.services.iter().all(|s| s.start != start) {
            self.add_service(Service { uuid, start, end, included_by, characteristics: Vec::new() });
        }
    }

    /// The descriptors of a characteristic end where the next one begins
    fn close_characteristics(&mut self) {
        for s in &mut self.services {
            for i in 1..s.characteristics.len() {
                let next = s.characteristics[i].declaration;
                let c = &mut s.characteristics[i - 1];
                c.end = next.saturating_sub(1).max(c.value);
            }
        }
    }
}

#[cfg(test)]
mod tests;
