//! What happened on the way that no caller has to act on, but whoever reads
//! the log wants to know: why a connection took longer, or another way

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// The link is authenticated and encrypted before anything is asked
    SecuresFirst,
    /// Our authentication or encryption met the device's own (HCI status),
    /// which is waited for now
    Collision { encryption: bool, status: u8 },
    /// ... and came
    DeviceSecured,
    /// ... and did not: the connection fails with the collision's status
    DeviceDidNotSecure { encryption: bool },
    /// The device was paging us: its link is waited for
    CrossedPage,
    /// ... and is up
    CrossedLink,
    /// The device wants a channel on a link that is not encrypted yet
    ChannelWaits,
    /// ... which it is now: so many channels go on
    ChannelsGoOn(usize),
    /// The device accepted a channel and never configured it
    ConfigStalled { cid: u16, after: Duration },
    /// The device opened the signaling channel during our SDP query, whose
    /// answer is not needed any more
    QueryDropped,
    /// The device confirmed nothing as the connection was released: the link
    /// is dropped
    Silent,
}
