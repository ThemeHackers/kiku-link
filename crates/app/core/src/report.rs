//! What a session tells the core about itself ([`SessionReport`]): its
//! state with a message for the user, and what the stream runs with. The
//! service implements it and passes each report on as an event. The A2DP,
//! LE Audio, broadcast and hearing aid sessions and the voice link use it.
//!
//! The sessions still take the whole service (`Inner`) for everything else:
//! the stack, the settings, a stop asked for, the voice link's status and
//! the LE stream's details.

use crate::messages::Msg;
use crate::stream::{StreamInfo, StreamState};

pub(crate) trait SessionReport {
    /// The state told last
    fn state(&self) -> StreamState;
    /// The session's state now, and what the user is told about it
    fn notify(&self, state: StreamState, msg: Msg);
    /// What the stream runs with, whenever that changed
    fn stream_info(&self, info: StreamInfo);
}
