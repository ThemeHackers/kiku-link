//! The GATT client of the profiles: one operation after another on each
//! link, whose ends run callbacks with an [`LeCtx`] ([`Completion::run`]).
//! The operations themselves are the stack's.

use std::collections::{HashMap, VecDeque};

pub use bt_api::le::{LeGattChar as GattChar, LeGattService as GattService};
use bt_stack::{GattAnswer, NO_ANSWER, Operation};

use super::core::LeCtx;
use crate::le::service;

/// Status of the operations still queued or running when a link goes down
pub const ATT_ERROR_HCI_DISCONNECT_RECEIVED: u8 = 0x1F;

/// Properties of a characteristic
pub const PROPERTY_NOTIFY: u16 = 0x10;
pub const PROPERTY_INDICATE: u16 = 0x20;

/// End of a write or subscription: the status
pub type GattDone = Box<dyn FnOnce(&mut LeCtx<'_>, u8)>;
/// End of a read: the status and the whole value
pub type GattValue = Box<dyn FnOnce(&mut LeCtx<'_>, u8, &[u8])>;
/// A value the device sent
pub type GattNotify = Box<dyn FnMut(&mut LeCtx<'_>, &[u8])>;
/// End of a discovery: the status and the services
pub type GattDiscovered = Box<dyn FnOnce(&mut LeCtx<'_>, u8, Vec<GattService>)>;

enum Done {
    Status(Option<GattDone>),
    Value(GattValue),
    Services(GattDiscovered),
}

struct Op {
    /// None: only waits for those before it
    operation: Option<Operation>,
    done: Done,
}

impl Op {
    /// What it asks for, for the log
    fn describe(&self) -> String {
        match &self.operation {
            Some(Operation::Read { value }) => format!("read of 0x{value:04X}"),
            Some(Operation::Write { value, .. } | Operation::WriteCommand { value, .. }) => {
                format!("write to 0x{value:04X}")
            }
            Some(Operation::ReadByType { uuid, .. }) => format!("read of type 0x{uuid:04X}"),
            Some(Operation::Subscribe { value, .. }) => format!("subscription to 0x{value:04X}"),
            Some(Operation::Discover) => "discovery of the primary services".into(),
            None => "barrier".into(),
        }
    }
}

#[derive(Default)]
struct Conn {
    queue: VecDeque<Op>,
    /// The first of the queue was given to the stack, with this id
    running: Option<u32>,
    /// The first operation the device did not answer, in time or before its
    /// link went. The stack sends nothing more on this link.
    unanswered: Option<String>,
    listeners: HashMap<u16, Vec<GattNotify>>,
}

/// A callback to run
pub enum Completion {
    Status(GattDone, u8),
    Value(GattValue, u8, Vec<u8>),
    Services(GattDiscovered, u8, Vec<GattService>),
    Notify { con: u16, handle: u16, value: Vec<u8> },
}

impl Completion {
    pub fn run(self, ctx: &mut LeCtx<'_>) {
        match self {
            Completion::Status(done, status) => done(ctx, status),
            Completion::Value(done, status, value) => done(ctx, status, &value),
            Completion::Services(done, status, services) => done(ctx, status, services),
            Completion::Notify { con, handle, value } => {
                // Taken out while they run: one may add another
                let Some(mut listeners) = ctx.gatt().take_listeners(con, handle) else { return };
                for l in &mut listeners {
                    l(ctx, &value);
                }
                ctx.gatt().restore_listeners(con, handle, listeners);
            }
        }
    }
}

fn finish(done: Done, result: Result<GattAnswer, u8>) -> Option<Completion> {
    let status = result.as_ref().err().copied().unwrap_or(0);
    match (done, result) {
        (Done::Status(done), _) => done.map(|d| Completion::Status(d, status)),
        (Done::Value(done), Ok(GattAnswer::Value(v))) => Some(Completion::Value(done, 0, v)),
        (Done::Value(done), _) => Some(Completion::Value(done, status, Vec::new())),
        (Done::Services(done), Ok(GattAnswer::Services(s))) => {
            Some(Completion::Services(done, 0, s.iter().map(service).collect()))
        }
        (Done::Services(done), _) => Some(Completion::Services(done, status, Vec::new())),
    }
}

/// The operations of all links
#[derive(Default)]
pub struct GattClient {
    conns: HashMap<u16, Conn>,
    ready: Vec<Completion>,
    last_id: u32,
}

impl GattClient {
    pub fn read(&mut self, con: u16, value_handle: u16, done: GattValue) {
        self.enqueue(con, Some(Operation::Read { value: value_handle }), Done::Value(done));
    }

    pub fn write(&mut self, con: u16, value_handle: u16, value: Vec<u8>, done: Option<GattDone>) {
        self.enqueue(con, Some(Operation::Write { value: value_handle, data: value }), Done::Status(done));
    }

    /// Values then come to those who [`GattClient::listen`]
    pub fn subscribe(&mut self, con: u16, chr: &GattChar, indicate: bool, done: Option<GattDone>) {
        let operation = Operation::Subscribe { value: chr.value_handle, end: chr.end_handle, indicate };
        self.enqueue(con, Some(operation), Done::Status(done));
    }

    /// All services with their characteristics
    pub fn discover_all(&mut self, con: u16, done: GattDiscovered) {
        self.enqueue(con, Some(Operation::Discover), Done::Services(done));
    }

    /// `done(0)` once everything queued before has ended
    pub fn barrier(&mut self, con: u16, done: GattDone) {
        self.enqueue(con, None, Done::Status(Some(done)));
    }

    /// The values the device sends of this characteristic, until the link
    /// goes down
    pub fn listen(&mut self, con: u16, value_handle: u16, cb: GattNotify) {
        if let Some(c) = self.conns.get_mut(&con) {
            c.listeners.entry(value_handle).or_default().push(cb);
        }
    }

    /// For the log: what `con` waits for, or what the device never answered
    pub fn waiting_for(&self, con: u16) -> Option<String> {
        let c = self.conns.get(&con)?;
        if let Some(what) = &c.unanswered {
            return Some(format!("{what} (sent, no answer), {} queued", c.queue.len()));
        }
        let what = c.queue.front()?.describe();
        let state = if c.running.is_some() { "sent, no answer" } else { "not sent yet" };
        Some(format!("{what} ({state}), {} queued", c.queue.len()))
    }

    fn enqueue(&mut self, con: u16, operation: Option<Operation>, done: Done) {
        match self.conns.get_mut(&con) {
            Some(c) => c.queue.push_back(Op { operation, done }),
            None => self.ready.extend(finish(done, Err(ATT_ERROR_HCI_DISCONNECT_RECEIVED))),
        }
    }

    /// A new link
    pub fn attach(&mut self, con: u16) {
        self.detach(con);
        self.conns.insert(con, Conn::default());
    }

    /// The link went down: what is queued ends with
    /// [`ATT_ERROR_HCI_DISCONNECT_RECEIVED`]
    pub fn detach(&mut self, con: u16) {
        let Some(c) = self.conns.remove(&con) else { return };
        tracing::debug!("LE Audio: GATT client detached from 0x{con:04X}, {} operation(s) cut short", c.queue.len());
        let ends = c.queue.into_iter().filter_map(|op| finish(op.done, Err(ATT_ERROR_HCI_DISCONNECT_RECEIVED)));
        self.ready.extend(ends);
    }

    pub fn detach_all(&mut self) {
        let cons: Vec<u16> = self.conns.keys().copied().collect();
        cons.into_iter().for_each(|con| self.detach(con));
    }

    pub fn take_ready(&mut self) -> Vec<Completion> {
        std::mem::take(&mut self.ready)
    }

    /// The operations to give to the stack now: link, id, operation
    pub fn take_starts(&mut self) -> Vec<(u16, u32, Operation)> {
        let mut starts = Vec::new();
        for (&con, c) in &mut self.conns {
            while c.running.is_none()
                && let Some(op) = c.queue.front()
            {
                if let Some(operation) = &op.operation {
                    self.last_id = self.last_id.wrapping_add(1);
                    c.running = Some(self.last_id);
                    starts.push((con, self.last_id, operation.clone()));
                } else if let Some(op) = c.queue.pop_front() {
                    self.ready.extend(finish(op.done, Ok(GattAnswer::Done)));
                }
            }
        }
        starts
    }

    /// The end of one of [`GattClient::take_starts`]
    pub fn on_done(&mut self, con: u16, id: u32, result: Result<GattAnswer, u8>) {
        // Of an earlier link with this handle
        let Some(c) = self.conns.get_mut(&con).filter(|c| c.running == Some(id)) else { return };
        c.running = None;
        if let Some(op) = c.queue.pop_front() {
            if matches!(result, Err(NO_ANSWER | ATT_ERROR_HCI_DISCONNECT_RECEIVED)) {
                c.unanswered.get_or_insert_with(|| op.describe());
            }
            self.ready.extend(finish(op.done, result));
        }
    }

    /// The device sent a value
    pub fn on_value(&mut self, con: u16, handle: u16, value: Vec<u8>) {
        if self.conns.get(&con).is_some_and(|c| c.listeners.contains_key(&handle)) {
            self.ready.push(Completion::Notify { con, handle, value });
        }
    }

    fn take_listeners(&mut self, con: u16, handle: u16) -> Option<Vec<GattNotify>> {
        self.conns.get_mut(&con)?.listeners.remove(&handle)
    }

    /// In front of any added meanwhile
    fn restore_listeners(&mut self, con: u16, handle: u16, mut listeners: Vec<GattNotify>) {
        let Some(c) = self.conns.get_mut(&con) else { return };
        let entry = c.listeners.entry(handle).or_default();
        listeners.append(entry);
        *entry = listeners;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(g: &mut GattClient) -> Vec<String> {
        let one = |c| match c {
            Completion::Status(_, s) => format!("done 0x{s:02X}"),
            Completion::Value(_, s, v) => format!("value 0x{s:02X} {v:?}"),
            Completion::Services(_, s, l) => format!("services 0x{s:02X} {}", l.len()),
            Completion::Notify { con, handle, value } => format!("notify {con:x} {handle:x} {value:?}"),
        };
        g.take_ready().into_iter().map(one).collect()
    }

    #[test]
    fn a_link_runs_one_operation_at_a_time() {
        let mut g = GattClient::default();
        g.attach(0x40);
        g.attach(0x41);
        g.read(0x40, 5, Box::new(|_, _, _| {}));
        g.write(0x40, 6, vec![1], None);
        g.barrier(0x40, Box::new(|_, _| {}));
        g.discover_all(0x41, Box::new(|_, _, _| {}));
        assert_eq!(g.waiting_for(0x40).unwrap(), "read of 0x0005 (not sent yet), 3 queued");
        let starts = g.take_starts();
        assert_eq!(starts.len(), 2);
        assert!(g.take_starts().is_empty());
        assert_eq!(g.waiting_for(0x41).unwrap(), "discovery of the primary services (sent, no answer), 1 queued");
        let id = |con| starts.iter().find(|s| s.0 == con).unwrap().1;
        g.on_done(0x40, id(0x40) + 9, Ok(GattAnswer::Done));
        assert!(summary(&mut g).is_empty(), "of nobody");
        g.on_done(0x40, id(0x40), Ok(GattAnswer::Value(vec![7])));
        g.on_done(0x41, id(0x41), Ok(GattAnswer::Services(Vec::new())));
        assert_eq!(summary(&mut g), ["value 0x00 [7]", "services 0x00 0"]);
        let next = g.take_starts();
        assert_eq!((next.len(), &next[0].2), (1, &Operation::Write { value: 6, data: vec![1] }));
        // A failed write without a callback, then the barrier
        g.on_done(0x40, next[0].1, Err(3));
        assert!(summary(&mut g).is_empty());
        assert!(g.take_starts().is_empty());
        assert_eq!(summary(&mut g), ["done 0x00"]);
        assert_eq!(g.waiting_for(0x40), None);
    }

    #[test]
    fn an_operation_without_an_answer_is_still_named() {
        let mut g = GattClient::default();
        g.attach(0x40);
        g.discover_all(0x40, Box::new(|_, _, _| {}));
        g.read(0x40, 5, Box::new(|_, _, _| {}));
        let id = g.take_starts()[0].1;
        g.on_done(0x40, id, Err(NO_ANSWER));
        let discovery = "discovery of the primary services (sent, no answer)";
        assert_eq!(g.waiting_for(0x40), Some(format!("{discovery}, 1 queued")));
        // Refused at once, as nothing is sent any more: not the cause
        let id = g.take_starts()[0].1;
        g.on_done(0x40, id, Err(NO_ANSWER));
        assert_eq!(g.waiting_for(0x40), Some(format!("{discovery}, 0 queued")));
        g.attach(0x40);
        assert_eq!(g.waiting_for(0x40), None);
        // The operation's end is told before that of its link
        g.read(0x40, 5, Box::new(|_, _, _| {}));
        let id = g.take_starts()[0].1;
        g.on_done(0x40, id, Err(ATT_ERROR_HCI_DISCONNECT_RECEIVED));
        assert_eq!(g.waiting_for(0x40).unwrap(), "read of 0x0005 (sent, no answer), 0 queued");
        g.attach(0x40);
        // Another error is an answer
        g.read(0x40, 5, Box::new(|_, _, _| {}));
        let id = g.take_starts()[0].1;
        g.on_done(0x40, id, Err(0x0A));
        assert_eq!(g.waiting_for(0x40), None);
    }

    #[test]
    fn a_link_that_goes_down_ends_its_operations() {
        let mut g = GattClient::default();
        g.attach(0x40);
        g.read(0x40, 5, Box::new(|_, _, _| {}));
        g.barrier(0x40, Box::new(|_, _| {}));
        let id = g.take_starts()[0].1;
        g.detach(0x40);
        assert_eq!(summary(&mut g), ["value 0x1F []", "done 0x1F"]);
        g.on_done(0x40, id, Ok(GattAnswer::Done));
        g.write(0x40, 5, Vec::new(), Some(Box::new(|_, _| {})));
        assert_eq!(summary(&mut g), ["done 0x1F"]);
        g.detach_all();
    }

    #[test]
    fn only_values_somebody_listens_to_are_passed_on() {
        let mut g = GattClient::default();
        g.attach(0x40);
        g.listen(0x40, 5, Box::new(|_, _| {}));
        g.listen(0x41, 5, Box::new(|_, _| {}));
        g.on_value(0x40, 6, vec![1]);
        g.on_value(0x41, 5, vec![1]);
        assert!(summary(&mut g).is_empty());
        g.on_value(0x40, 5, vec![2]);
        assert_eq!(summary(&mut g), ["notify 40 5 [2]"]);
        let l = g.take_listeners(0x40, 5).unwrap();
        g.listen(0x40, 5, Box::new(|_, _| {}));
        g.restore_listeners(0x40, 5, l);
        assert_eq!(g.take_listeners(0x40, 5).unwrap().len(), 2);
    }
}
