//! Channels of the application's own to a device's services, and its SDP
//! queries: the calls, and who is told what comes of them

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use bt_engine::app::SendError;
use bt_engine::channels::{AppEvent, End, Target};
use bt_engine::sdp::QueryError;
use bt_engine::{Engine, Time};
use bt_proto::BdAddr;
use bt_proto::sdp::{Record, Uuid};

use crate::{Message, Stack};

/// What a channel's owner is told, on the stack's thread
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelEvent {
    /// A channel the device opened is open: it takes so many bytes at once.
    /// Not told for one of [`Stack::open_channel`].
    Opened {
        mtu: u16,
    },
    Data(Vec<u8>),
    /// Its last event
    Closed(ChannelEnd),
}

/// Why an open channel ended
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelEnd {
    /// The device closed it, or the link broke
    Remote,
    /// The connection to the device was closed
    Disconnected,
    /// The stack stopped
    Stopped,
}

/// Takes a channel's events with its number: it must not wait, and not call
/// the [`Stack`]. False: close the channel, without another event.
pub type ChannelSink = Box<dyn FnMut(u32, ChannelEvent) -> bool + Send>;
/// Asked when the device opens a channel to a PSM listened on: whose it is
/// (it would have this number), or None to refuse it
pub type Accept = Box<dyn FnMut(u32) -> Option<ChannelSink> + Send>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelError {
    /// It did not open
    Closed(End),
    Send(SendError),
    /// No such channel or listener
    Unknown,
    /// The PSM is the stack's own
    Taken,
    /// No result in time; a channel that opens later is closed
    Timeout,
    Stopped,
}

/// Told the result of a call that does not wait, on the stack's thread.
/// Dropped without a word when the stack stops.
pub type Done = Box<dyn FnOnce(Result<(), ChannelError>) + Send>;

type Opened = Sender<Result<u16, ChannelError>>;
type Records = Sender<Result<Vec<Record>, QueryError>>;

pub enum Request {
    Open { id: u32, addr: BdAddr, to: Target, sink: ChannelSink, reply: Opened },
    Send { id: u32, data: Vec<u8>, done: Done },
    Close { id: u32, done: Done },
    Listen { id: u32, addr: BdAddr, psm: u16, accept: Accept, done: Done },
    Unlisten { id: u32, done: Done },
    Query { addr: BdAddr, uuid: Uuid, ranges: Vec<(u16, u16)>, reply: Records },
}

/// Numbers are used once, also across restarts of the stack
static NEXT_ID: AtomicU32 = AtomicU32::new(1);

/// The number for the next channel or listener
pub fn next_channel_id() -> u32 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

impl Stack {
    fn post_channel(&self, request: Request) {
        let _ = self.messages.send(Message::Channel(request));
    }

    /// Opens a channel to a service of a device there is a link to, under a
    /// number of [`next_channel_id`]; gives the bytes it takes at once. Its
    /// events can come before this returns.
    pub fn open_channel(
        &self,
        id: u32,
        addr: BdAddr,
        to: Target,
        sink: ChannelSink,
        within: Duration,
    ) -> Result<u16, ChannelError> {
        let (reply, result) = mpsc::channel();
        self.post_channel(Request::Open { id, addr, to, sink, reply });
        result.recv_timeout(within).unwrap_or_else(|e| {
            if e == RecvTimeoutError::Disconnected {
                return Err(ChannelError::Stopped);
            }
            self.close_channel(id, Box::new(|_| {}));
            Err(ChannelError::Timeout)
        })
    }

    /// Queues data; `done` is told whether it was taken
    pub fn send_channel(&self, id: u32, data: Vec<u8>, done: Done) {
        self.post_channel(Request::Send { id, data, done });
    }

    /// Closes a channel once what was queued is sent. It has no further
    /// event.
    pub fn close_channel(&self, id: u32, done: Done) {
        self.post_channel(Request::Close { id, done });
    }

    /// Offers the channels a device opens to `psm` to `accept`, until
    /// [`Stack::unlisten`] or the end of its connection
    pub fn listen(&self, id: u32, addr: BdAddr, psm: u16, accept: Accept, done: Done) {
        self.post_channel(Request::Listen { id, addr, psm, accept, done });
    }

    pub fn unlisten(&self, id: u32, done: Done) {
        self.post_channel(Request::Unlisten { id, done });
    }

    /// Asks a device there is a link to for its service records with `uuid`
    /// in them, their attributes within `ranges`
    pub fn query(&self, addr: BdAddr, uuid: Uuid, ranges: Vec<(u16, u16)>) -> Result<Vec<Record>, QueryError> {
        let (reply, result) = mpsc::channel();
        self.post_channel(Request::Query { addr, uuid, ranges, reply });
        // The engine's own limits end it; a stack that stops drops it
        result.recv().unwrap_or(Err(QueryError::Lost))
    }
}

struct Channel {
    id: u32,
    sink: ChannelSink,
    /// The caller that waits for it to open
    opening: Option<Opened>,
}

struct Listener {
    id: u32,
    addr: BdAddr,
    psm: u16,
    accept: Accept,
}

/// The owners, on the stack's thread
#[derive(Default)]
pub struct Channels {
    list: Vec<Channel>,
    listeners: Vec<Listener>,
    queries: Vec<(u32, Records)>,
}

fn found(yes: bool) -> Result<(), ChannelError> {
    if yes { Ok(()) } else { Err(ChannelError::Unknown) }
}

impl Channels {
    pub fn on_request(&mut self, now: Time, engine: &mut Engine, request: Request) {
        match request {
            Request::Open { id, addr, to, sink, reply } => {
                self.list.push(Channel { id, sink, opening: Some(reply) });
                engine.open_channel(now, id, addr, to);
            }
            Request::Send { id, data, done } => {
                done(engine.send_channel(now, id, &data).map_err(ChannelError::Send));
            }
            Request::Close { id, done } => {
                self.list.retain(|c| c.id != id);
                done(found(engine.close_channel(now, id)));
            }
            Request::Listen { id, addr, psm, accept, done } => {
                let free = engine.listen(psm);
                if free {
                    self.listeners.push(Listener { id, addr, psm, accept });
                }
                done(if free { Ok(()) } else { Err(ChannelError::Taken) });
            }
            Request::Unlisten { id, done } => done(found(self.drop_listeners(engine, |l| l.id == id))),
            Request::Query { addr, uuid, ranges, reply } => {
                let id = next_channel_id();
                self.queries.push((id, reply));
                engine.query(now, id, addr, uuid, ranges);
            }
        }
    }

    pub fn on_records(&mut self, id: u32, result: &Result<Vec<Record>, QueryError>) {
        if let Some(i) = self.queries.iter().position(|q| q.0 == id) {
            let _ = self.queries.remove(i).1.send(result.clone());
        }
    }

    pub fn on_event(&mut self, now: Time, engine: &mut Engine, event: &AppEvent) {
        let at = |list: &[Channel], id| list.iter().position(|c| c.id == id);
        match event {
            AppEvent::Incoming { cid, handle, psm } => {
                let addr = engine.address(*handle);
                let id = next_channel_id();
                let listener = self.listeners.iter_mut().find(|l| l.psm == *psm && Some(l.addr) == addr);
                let sink = listener.and_then(|l| (l.accept)(id));
                let taken = sink.is_some();
                self.list.extend(sink.map(|sink| Channel { id, sink, opening: None }));
                engine.answer_channel(now, *handle, *cid, taken.then_some(id));
            }
            // The engine's own
            AppEvent::Accepted { .. } => {}
            AppEvent::Open { id, mtu } => {
                let Some(i) = at(&self.list, *id) else { return };
                let c = &mut self.list[i];
                let taken = match c.opening.take() {
                    Some(reply) => reply.send(Ok(*mtu)).is_ok(),
                    None => (c.sink)(*id, ChannelEvent::Opened { mtu: *mtu }),
                };
                if !taken {
                    self.refused(now, engine, i);
                }
            }
            AppEvent::Data { id, data } => {
                let Some(i) = at(&self.list, *id) else { return };
                if !(self.list[i].sink)(*id, ChannelEvent::Data(data.clone())) {
                    self.refused(now, engine, i);
                }
            }
            AppEvent::Closed { id, end } => {
                let Some(i) = at(&self.list, *id) else { return };
                let mut c = self.list.remove(i);
                if let Some(reply) = c.opening.take() {
                    let _ = reply.send(Err(ChannelError::Closed(*end)));
                } else {
                    let end = if *end == End::Disconnected { ChannelEnd::Disconnected } else { ChannelEnd::Remote };
                    (c.sink)(*id, ChannelEvent::Closed(end));
                }
            }
        }
    }

    /// Its owner does not want it any more
    fn refused(&mut self, now: Time, engine: &mut Engine, i: usize) {
        engine.close_channel(now, self.list.remove(i).id);
    }

    fn drop_listeners(&mut self, engine: &mut Engine, which: impl Fn(&Listener) -> bool) -> bool {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.listeners).into_iter().partition(which);
        self.listeners = kept;
        for l in &gone {
            if self.listeners.iter().all(|k| k.psm != l.psm) {
                engine.unlisten(l.psm);
            }
        }
        !gone.is_empty()
    }

    /// The connection to a device ended
    pub fn on_disconnected(&mut self, engine: &mut Engine, addr: BdAddr) {
        self.drop_listeners(engine, |l| l.addr == addr);
    }

    /// The stack ends
    pub fn stop(&mut self) {
        self.listeners.clear();
        self.queries.clear();
        for mut c in self.list.drain(..) {
            match c.opening.take() {
                Some(reply) => {
                    let _ = reply.send(Err(ChannelError::Stopped));
                }
                None => {
                    (c.sink)(c.id, ChannelEvent::Closed(ChannelEnd::Stopped));
                }
            }
        }
    }
}
