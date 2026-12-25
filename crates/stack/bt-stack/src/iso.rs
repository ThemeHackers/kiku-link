//! Isochronous channels: what is asked of them goes to the stack's thread,
//! and the [`crate::Observer`] is told what came of it
//! ([`crate::Event::Iso`]). Nothing here waits.

use bt_engine::Time;
use bt_engine::iso::Iso;

use crate::{Message, Stack};

type Job = Box<dyn FnOnce(Time, &mut Iso) + Send>;

pub enum Request {
    Do(Job),
    Sdu { handle: u16, sequence: u16, data: Vec<u8> },
}

impl Stack {
    /// Has the stack's thread do `f`, which must not wait
    pub fn iso(&self, f: impl FnOnce(Time, &mut Iso) + Send + 'static) {
        let _ = self.messages.send(Message::Iso(Request::Do(Box::new(f))));
    }

    /// An SDU for a stream that is up, sent as soon as the controller has
    /// room. False: the stack has ended.
    pub fn send_sdu(&self, handle: u16, sequence: u16, data: Vec<u8>) -> bool {
        self.messages.send(Message::Iso(Request::Sdu { handle, sequence, data })).is_ok()
    }
}
