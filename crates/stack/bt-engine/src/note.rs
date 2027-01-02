//! What happened on the way that no caller has to act on, but whoever reads
//! the log wants to know: why a connection took longer, or another way

use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::hci::Event;

use crate::avdtp::Refusal;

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
    /// A command about the audio stream was refused
    StreamCommandRefused(Refusal),
    /// The device's part in a pairing: what it can show and type, and what it
    /// asks for
    PairingAnswer { io_capability: u8, oob_present: u8, auth_requirements: u8 },
    /// It pairs the old way, with a PIN
    PinAsked,
    /// The pairing ended (HCI status)
    Paired(u8),
    /// An authentication ended (HCI status), which shows the side that
    /// refused
    Authenticated(u8),
    /// The encryption changed, or did not (HCI status)
    Encryption { status: u8, on: bool },
}

/// Whose link an event of the controller is about
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose {
    Device(BdAddr),
    Handle(u16),
}

impl Note {
    /// A step of a link's pairing, authentication or encryption
    pub(crate) fn of(event: &Event) -> Option<(Whose, Note)> {
        Some(match *event {
            Event::IoCapabilityResponse { addr, io_capability, oob_present, auth_requirements } => {
                (Whose::Device(addr), Note::PairingAnswer { io_capability, oob_present, auth_requirements })
            }
            Event::PinCodeRequest { addr } => (Whose::Device(addr), Note::PinAsked),
            Event::SimplePairingComplete { status, addr } => (Whose::Device(addr), Note::Paired(status)),
            Event::AuthenticationComplete { status, handle } => (Whose::Handle(handle), Note::Authenticated(status)),
            Event::EncryptionChange { status, handle, on, .. } => {
                (Whose::Handle(handle), Note::Encryption { status, on })
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use bt_proto::hci::status;

    use super::*;

    #[test]
    fn the_steps_of_a_pairing() {
        let of = |packet: &[u8]| Note::of(&Event::parse(packet).unwrap());
        let device = Whose::Device(BdAddr([6, 5, 4, 3, 2, 1]));
        let answer = Note::PairingAnswer { io_capability: 3, oob_present: 0, auth_requirements: 4 };
        assert_eq!(of(&[0x32, 9, 1, 2, 3, 4, 5, 6, 3, 0, 4]), Some((device, answer)));
        assert_eq!(of(&[0x16, 6, 1, 2, 3, 4, 5, 6]), Some((device, Note::PinAsked)));
        assert_eq!(of(&[0x36, 7, 5, 1, 2, 3, 4, 5, 6]), Some((device, Note::Paired(status::AUTHENTICATION_FAILURE))));
        assert_eq!(of(&[0x06, 3, 0, 0x0B, 0]), Some((Whose::Handle(0x0B), Note::Authenticated(0))));
        let encryption = |status, on| Some((Whose::Handle(0x0B), Note::Encryption { status, on }));
        assert_eq!(of(&[0x08, 4, 0, 0x0B, 0, 1]), encryption(0, true));
        assert_eq!(of(&[0x08, 4, 6, 0x0B, 0, 0]), encryption(6, false));
        assert_eq!(of(&[0x31, 6, 1, 2, 3, 4, 5, 6]), None);
    }
}
