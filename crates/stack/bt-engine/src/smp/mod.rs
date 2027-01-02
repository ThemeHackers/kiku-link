//! Pairing (Security Manager, Core Vol 3 Part H): over LE links, and over
//! BR/EDR links for the LE keys of a device paired there. One pairing per
//! link; what comes of it is the layer above's to store.

pub mod crypto;
mod pairing;

use std::collections::VecDeque;

use bt_proto::hci::le::LeAddr;
use bt_proto::l2cap::frame;
use bt_proto::smp::{CID, CID_BR_EDR, Message, reason};

use crate::Time;
pub use crypto::{Key, Random};
use pairing::Pairing;
pub use pairing::{Bond, Failure, Transport};

/// Six digits the user reads here and types on the device being paired. A
/// secret: not in debug output.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Passkey(pub u32);

impl Passkey {
    pub fn random(fill: Random) -> Passkey {
        Passkey((u64::from_le_bytes(crypto::random(fill)) % 1_000_000) as u32)
    }

    pub fn digits(self) -> String {
        format!("{:06}", self.0)
    }

    /// The number as the 128 bits the Security Manager works with
    fn to_key(self) -> Key {
        u128::from(self.0).to_be_bytes()
    }
}

impl std::fmt::Debug for Passkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Passkey")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Frame {
        handle: u16,
        frame: Vec<u8>,
    },
    Encrypt {
        handle: u16,
        key: Key,
        ediv: u16,
        rand: [u8; 8],
    },
    /// The user is to type this number on the device
    Passkey {
        handle: u16,
        passkey: Passkey,
    },
    /// A pairing ended
    Paired {
        handle: u16,
        by_device: bool,
        result: Result<Bond, Failure>,
    },
    /// The device wants a pairing or encryption, and nothing is under way
    Asked {
        handle: u16,
    },
}

#[derive(Debug)]
struct Link {
    handle: u16,
    cid: u16,
    local: LeAddr,
    peer: LeAddr,
    pairing: Option<Pairing>,
    by_device: bool,
    /// A device that asks for security gets none
    refuses: bool,
    /// It has asked
    asked: bool,
}

#[derive(Debug)]
pub struct Smp {
    fill: Random,
    links: Vec<Link>,
    out: VecDeque<Output>,
}

impl Smp {
    pub fn new(fill: Random) -> Smp {
        Smp { fill, links: Vec::new(), out: VecDeque::new() }
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    pub fn is_idle(&self) -> bool {
        self.out.is_empty()
    }

    /// `le`: which of the two channels it has
    pub fn on_link_up(&mut self, handle: u16, le: bool, local: LeAddr, peer: LeAddr) {
        self.links.retain(|l| l.handle != handle);
        self.links.push(Link {
            handle,
            cid: if le { CID } else { CID_BR_EDR },
            local,
            peer,
            pairing: None,
            by_device: false,
            refuses: false,
            asked: false,
        });
    }

    pub fn on_link_down(&mut self, handle: u16, reason: u8) {
        self.drive(handle, |p| p.on_link_down(reason));
        self.links.retain(|l| l.handle != handle);
    }

    /// Pairs, as the central of the link; false when that is under way or
    /// there is no such link. `display`: the device may ask for a number,
    /// which [`Output::Passkey`] tells.
    pub fn pair(&mut self, now: Time, handle: u16, transport: Transport, display: bool) -> bool {
        let fill = self.fill;
        let Some(l) = self.links.iter_mut().find(|l| l.handle == handle && l.pairing.is_none()) else { return false };
        l.by_device = false;
        l.pairing = Some(Pairing::initiate(now, transport, display, l.local, l.peer, fill));
        self.drive(handle, |_| {});
        true
    }

    pub fn is_pairing(&self, handle: u16) -> bool {
        self.links.iter().any(|l| l.handle == handle && l.pairing.is_some())
    }

    /// The address the link's device was connected with
    pub fn peer(&self, handle: u16) -> Option<LeAddr> {
        self.links.iter().find(|l| l.handle == handle).map(|l| l.peer)
    }

    /// See [`Pairing::responder_key`]
    pub fn responder_key(&self, handle: u16) -> Option<Key> {
        self.links.iter().find(|l| l.handle == handle)?.pairing.as_ref()?.responder_key()
    }

    /// From now on a device that asks for security is told that there is
    /// none
    pub fn refuse(&mut self, handle: u16) {
        if let Some(l) = self.links.iter_mut().find(|l| l.handle == handle) {
            l.refuses = true;
            if l.asked {
                self.fail(handle, reason::PAIRING_NOT_SUPPORTED);
            }
        }
    }

    fn fail(&mut self, handle: u16, why: u8) {
        if let Some(l) = self.links.iter().find(|l| l.handle == handle) {
            let frame = frame(l.cid, &Message::Failed(why).encode());
            self.out.push_back(Output::Frame { handle, frame });
        }
    }

    /// A message. `respond`: how a Pairing Request of the device is
    /// answered; None: refused.
    pub fn on_message(&mut self, now: Time, handle: u16, pdu: &[u8], respond: Option<Transport>) {
        let fill = self.fill;
        let Some(l) = self.links.iter_mut().find(|l| l.handle == handle) else { return };
        if l.pairing.is_some() {
            return self.drive(handle, |p| p.on_message(now, pdu));
        }
        match (Message::parse(pdu), respond) {
            (Ok(Some(Message::Request(f))), Some(t)) => {
                l.by_device = true;
                l.pairing = Some(Pairing::respond(now, t, l.local, l.peer, fill, f));
                self.drive(handle, |_| {});
            }
            (Ok(Some(Message::Request(_))), None) => self.fail(handle, reason::PAIRING_NOT_SUPPORTED),
            (Ok(Some(Message::SecurityRequest { .. })), _) if l.cid == CID => {
                l.asked = true;
                if l.refuses {
                    self.fail(handle, reason::PAIRING_NOT_SUPPORTED);
                } else {
                    self.out.push_back(Output::Asked { handle });
                }
            }
            // Of a pairing that ended
            _ => {}
        }
    }

    /// The encryption of a link changed, or failed with an HCI status
    pub fn on_encrypted(&mut self, now: Time, handle: u16, result: Result<(), u8>) {
        self.drive(handle, |p| p.on_encrypted(now, result));
    }

    pub fn next_timeout(&self) -> Option<Time> {
        self.links.iter().filter_map(|l| l.pairing.as_ref()?.next_timeout()).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        for handle in self.links.iter().map(|l| l.handle).collect::<Vec<_>>() {
            self.drive(handle, |p| p.on_timeout(now));
        }
    }

    /// Does something with the link's pairing, and takes what comes of it
    fn drive(&mut self, handle: u16, what: impl FnOnce(&mut Pairing)) {
        let Some(l) = self.links.iter_mut().find(|l| l.handle == handle) else { return };
        let Some(p) = l.pairing.as_mut() else { return };
        what(p);
        while let Some(o) = p.next_output() {
            let o = match o {
                pairing::Output::Send(m) => Output::Frame { handle, frame: frame(l.cid, &m.encode()) },
                pairing::Output::Encrypt { key, ediv, rand } => Output::Encrypt { handle, key, ediv, rand },
                pairing::Output::Passkey(passkey) => Output::Passkey { handle, passkey },
                pairing::Output::Done(result) => {
                    l.pairing = None;
                    l.asked = false;
                    self.out.push_back(Output::Paired { handle, by_device: l.by_device, result });
                    return;
                }
            };
            self.out.push_back(o);
        }
    }
}

#[cfg(test)]
mod tests {
    use bt_proto::BdAddr;

    use super::*;

    const T0: Time = Time::ZERO;
    const A: LeAddr = LeAddr { random: false, addr: BdAddr([1; 6]) };
    const LE: Transport = Transport::Le { cross: false };

    fn smp() -> Smp {
        let mut s = Smp::new(|b| b.fill(7));
        s.on_link_up(1, true, A, A);
        s.on_link_up(2, false, A, A);
        s
    }

    fn sent(s: &mut Smp) -> Vec<u8> {
        match s.next_output() {
            Some(Output::Frame { frame, .. }) => frame[2..].to_vec(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn one_pairing_at_a_time_on_the_links_own_channel() {
        let mut s = smp();
        assert!(s.pair(T0, 1, LE, false) && !s.pair(T0, 1, LE, false) && !s.pair(T0, 9, LE, false));
        assert_eq!(sent(&mut s)[..3], [6, 0, 1]);
        assert!(s.pair(T0, 2, Transport::BrEdr { link_key: [1; 16] }, false));
        assert_eq!(sent(&mut s)[..3], [7, 0, 1]);
        s.on_message(T0, 1, &[5, 8], None);
        let failed = |handle, f| Some(Output::Paired { handle, by_device: false, result: Err(f) });
        assert_eq!(s.next_output(), failed(1, Failure::Refused(8)));
        assert!(!s.is_pairing(1) && s.is_pairing(2));
        s.on_timeout(s.next_timeout().unwrap());
        assert_eq!(s.next_output(), failed(2, Failure::Timeout));
        assert_eq!(s.next_timeout(), None);
        assert!(s.pair(T0, 1, LE, true));
        // The IO capability
        assert_eq!(sent(&mut s)[2..4], [1, 0]);
        s.on_link_down(1, 0x13);
        assert_eq!(s.next_output(), failed(1, Failure::LinkDown(0x13)));
        assert!(!s.pair(T0, 1, LE, false));
    }

    #[test]
    fn what_devices_ask_for() {
        let mut s = smp();
        s.on_message(T0, 1, &[0x0B, 1], None);
        assert_eq!(s.next_output(), Some(Output::Asked { handle: 1 }));
        s.refuse(1);
        assert_eq!(sent(&mut s), [6, 0, 5, 5]);
        s.on_message(T0, 1, &[0x0B, 1], None);
        assert_eq!(sent(&mut s), [6, 0, 5, 5]);
        let request = [1, 3, 0, 9, 16, 3, 3];
        s.on_message(T0, 2, &request, None);
        assert_eq!(sent(&mut s), [7, 0, 5, 5]);
        s.on_message(T0, 2, &request, Some(Transport::BrEdr { link_key: [1; 16] }));
        assert_eq!(sent(&mut s)[..3], [7, 0, 2]);
        // Answers to nothing, and rubbish, are not answered
        let mut s = smp();
        for pdu in [&[5, 5][..], &[], &[4], &[0x20, 1]] {
            s.on_message(T0, 1, pdu, None);
        }
        assert!(s.is_idle());
    }
}
