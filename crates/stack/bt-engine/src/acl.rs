//! ACL data: L2CAP frames cut into packets the controller has room for, and
//! received packets put together to frames.
//!
//! The controller's buffers are shared by all links of a kind (BR/EDR, LE),
//! or by all; Number Of Completed Packets gives them back. Each link has two queues, so that signaling
//! never waits behind audio, and the links take turns packet by packet. A
//! frame's packets always go out together on their link.

use std::collections::VecDeque;

use bt_proto::ParseError;
use bt_proto::hci::{AclHeader, Boundary};
use bt_proto::l2cap::HEADER_SIZE;

/// How a frame goes out
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Never dropped, before any audio
    Control,
    /// Audio: the controller drops it after the link's flush timeout
    Media,
}

#[derive(Debug)]
struct LinkTx {
    handle: u16,
    le: bool,
    control: VecDeque<Vec<u8>>,
    media: VecDeque<Vec<u8>>,
    /// The frame going out, how much of it has, and its class
    current: Option<(Vec<u8>, usize, Class)>,
    /// Packets the controller has not reported completed
    in_controller: u16,
    /// Packets it has
    completed: u64,
}

/// What the controller has room for
#[derive(Debug, Default)]
struct Buffers {
    packet_len: usize,
    free: u16,
}

/// The sending side of all links
#[derive(Debug, Default)]
pub struct AclTx {
    buffers: Buffers,
    /// Those for LE links alone; None: they use the others
    le_buffers: Option<Buffers>,
    /// The controller knows non-flushable packets
    non_flushable: bool,
    links: Vec<LinkTx>,
    /// The link whose turn it is
    turn: usize,
}

impl AclTx {
    /// The controller's buffers, from Read Buffer Size
    pub fn set_buffers(&mut self, packet_len: u16, packets: u16, non_flushable: bool) {
        self.buffers = Buffers { packet_len: packet_len.into(), free: packets };
        self.le_buffers = None;
        self.non_flushable = non_flushable;
        self.links.clear();
    }

    /// Buffers for LE links alone, from LE Read Buffer Size; after
    /// [`AclTx::set_buffers`]
    pub fn set_le_buffers(&mut self, packet_len: u16, packets: u16) {
        self.le_buffers = Some(Buffers { packet_len: packet_len.into(), free: packets });
    }

    fn buffers(&mut self, le: bool) -> &mut Buffers {
        match &mut self.le_buffers {
            Some(b) if le => b,
            _ => &mut self.buffers,
        }
    }

    fn free(&self, le: bool) -> u16 {
        self.le_buffers.as_ref().filter(|_| le).unwrap_or(&self.buffers).free
    }

    pub fn link_up(&mut self, handle: u16, le: bool) {
        self.link_down(handle);
        self.links.push(LinkTx {
            handle,
            le,
            control: VecDeque::new(),
            media: VecDeque::new(),
            current: None,
            in_controller: 0,
            completed: 0,
        });
    }

    /// The controller drops a closed link's packets without reporting them
    pub fn link_down(&mut self, handle: u16) {
        if let Some(i) = self.links.iter().position(|l| l.handle == handle) {
            let link = self.links.remove(i);
            self.buffers(link.le).free += link.in_controller;
        }
    }

    fn link(&mut self, handle: u16) -> Option<&mut LinkTx> {
        self.links.iter_mut().find(|l| l.handle == handle)
    }

    /// Queues a whole L2CAP frame. False without such a link.
    pub fn queue(&mut self, handle: u16, frame: Vec<u8>, class: Class) -> bool {
        let Some(link) = self.link(handle) else { return false };
        match class {
            Class::Control => link.control.push_back(frame),
            Class::Media => link.media.push_back(frame),
        }
        true
    }

    /// Whether audio queued now would go to the controller at once
    pub fn media_ready(&self, handle: u16) -> bool {
        self.free(false) > 0
            && self
                .links
                .iter()
                .any(|l| l.handle == handle && l.media.is_empty() && l.control.is_empty() && l.current.is_none())
    }

    /// Frames other than audio that wait in front of the controller
    pub fn control_waiting(&self, handle: u16) -> usize {
        self.links.iter().find(|l| l.handle == handle).map_or(0, |l| l.control.len())
    }

    /// No audio waits in front of the controller
    pub fn media_sent(&self, handle: u16) -> bool {
        self.links
            .iter()
            .filter(|l| l.handle == handle)
            .all(|l| l.media.is_empty() && !matches!(l.current, Some((_, _, Class::Media))))
    }

    /// The controller has sent all there was for the link
    pub fn all_sent(&self, handle: u16) -> bool {
        self.links
            .iter()
            .filter(|l| l.handle == handle)
            .all(|l| l.control.is_empty() && l.media.is_empty() && l.current.is_none() && l.in_controller == 0)
    }

    pub fn drop_media(&mut self, handle: u16) {
        if let Some(l) = self.link(handle) {
            l.media.clear();
        }
    }

    /// Packets of the link the controller holds
    pub fn in_controller(&self, handle: u16) -> u16 {
        self.links.iter().find(|l| l.handle == handle).map_or(0, |l| l.in_controller)
    }

    /// Packets of the link the controller has sent since it came up
    pub fn completed(&self, handle: u16) -> u64 {
        self.links.iter().find(|l| l.handle == handle).map_or(0, |l| l.completed)
    }

    pub fn on_completed(&mut self, handle: u16, packets: u16) {
        // Never more than it was given: a wrong count must not make credits
        if let Some(l) = self.link(handle) {
            let n = packets.min(l.in_controller);
            l.in_controller -= n;
            l.completed += u64::from(n);
            let le = l.le;
            self.buffers(le).free += n;
        }
    }

    fn can_send(&self, l: &LinkTx) -> bool {
        l.has_data() && self.free(l.le) > 0
    }

    /// Whether [`AclTx::next_packet`] has one
    pub fn has_packet(&self) -> bool {
        self.links.iter().any(|l| self.can_send(l))
    }

    /// The next packet, if the controller has room
    pub fn next_packet(&mut self) -> Option<Vec<u8>> {
        let n = self.links.len();
        let i = (0..n).map(|i| (self.turn + i) % n).find(|&i| self.can_send(&self.links[i]))?;
        self.turn = (i + 1) % n;
        let le = self.links[i].le;
        let non_flushable = self.non_flushable || le;
        let buffers = self.buffers(le);
        buffers.free -= 1;
        let packet_len = buffers.packet_len;
        let link = &mut self.links[i];
        if link.current.is_none() {
            let control = link.control.pop_front().map(|f| (f, 0, Class::Control));
            link.current = control.or_else(|| link.media.pop_front().map(|f| (f, 0, Class::Media)));
        }
        let (frame, sent, class) = link.current.as_mut()?;
        let boundary = match class {
            _ if *sent > 0 => Boundary::Continuing,
            Class::Control if non_flushable => Boundary::FirstNonFlushable,
            _ => Boundary::FirstFlushable,
        };
        let part = &frame[*sent..frame.len().min(*sent + packet_len)];
        let mut packet = Vec::with_capacity(AclHeader::SIZE + part.len());
        packet.extend_from_slice(&AclHeader { handle: link.handle, boundary }.to_bytes(part.len() as u16));
        packet.extend_from_slice(part);
        *sent += part.len();
        if *sent >= frame.len() {
            link.current = None;
        }
        link.in_controller += 1;
        Some(packet)
    }
}

impl LinkTx {
    fn has_data(&self) -> bool {
        self.current.is_some() || !self.control.is_empty() || !self.media.is_empty()
    }
}

/// The receiving side of one link
#[derive(Debug, Default)]
pub struct AclRx {
    frame: Vec<u8>,
}

impl AclRx {
    /// Takes a packet's data; gives the frame it completes. A frame that
    /// breaks off is dropped when the next one starts.
    pub fn push(&mut self, boundary: Boundary, data: &[u8]) -> Result<Option<Vec<u8>>, ParseError> {
        let mut result = Ok(None);
        if boundary == Boundary::Continuing {
            if self.frame.is_empty() {
                return Err(ParseError::Invalid("fragment without a start"));
            }
        } else if !self.frame.is_empty() {
            self.frame.clear();
            result = Err(ParseError::Truncated);
        }
        self.frame.extend_from_slice(data);
        let Some((len, _)) = self.frame.split_first_chunk::<2>() else { return result };
        let whole = HEADER_SIZE + usize::from(u16::from_le_bytes(*len));
        match self.frame.len().cmp(&whole) {
            std::cmp::Ordering::Less => result,
            std::cmp::Ordering::Equal => Ok(Some(std::mem::take(&mut self.frame))),
            std::cmp::Ordering::Greater => {
                self.frame.clear();
                Err(ParseError::Invalid("frame longer than its header says"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tx(packet_len: u16, packets: u16) -> AclTx {
        let mut t = AclTx::default();
        t.set_buffers(packet_len, packets, true);
        t.link_up(1, false);
        t
    }

    #[test]
    fn a_frame_is_cut_and_put_together_again() {
        let mut t = tx(27, 10);
        let frame = bt_proto::l2cap::frame(0x40, &(0..60).collect::<Vec<u8>>());
        assert!(t.queue(1, frame.clone(), Class::Media));
        let packets: Vec<_> = std::iter::from_fn(|| t.next_packet()).collect();
        assert_eq!(packets.iter().map(Vec::len).collect::<Vec<_>>(), [31, 31, 14]);
        // Flushable start, then continuing
        assert_eq!(packets.iter().map(|p| p[1] >> 4).collect::<Vec<_>>(), [2, 1, 1]);
        let mut rx = AclRx::default();
        let mut got = None;
        for p in &packets {
            let (h, data) = AclHeader::parse(p).unwrap();
            got = rx.push(h.boundary, data).unwrap();
        }
        assert_eq!(got, Some(frame));
    }

    #[test]
    fn nothing_goes_out_without_credits() {
        let mut t = tx(100, 2);
        for i in 0..3 {
            t.queue(1, vec![i; 10], Class::Control);
        }
        assert!(t.next_packet().is_some());
        assert!(t.media_sent(1));
        assert!(t.next_packet().is_some());
        assert!(!t.has_packet());
        assert_eq!(t.next_packet(), None);
        assert_eq!(t.in_controller(1), 2);
        assert!(!t.media_ready(1));
        t.on_completed(1, 1);
        assert!(t.has_packet());
        assert_eq!(t.next_packet().unwrap()[4], 2);
        // More than it holds gives no extra credits; an unknown link neither
        t.on_completed(1, 50);
        t.on_completed(9, 50);
        assert_eq!(t.free(false), 2);
        assert!(t.media_ready(1));
    }

    #[test]
    fn a_closed_link_gives_its_credits_back() {
        let mut t = tx(100, 2);
        t.link_up(2, false);
        t.queue(1, vec![1; 10], Class::Media);
        t.queue(1, vec![1; 10], Class::Media);
        t.queue(1, vec![1; 10], Class::Media);
        t.next_packet();
        t.next_packet();
        t.queue(2, vec![2; 10], Class::Media);
        assert_eq!(t.next_packet(), None);
        t.link_down(1);
        assert_eq!(t.next_packet().unwrap()[0], 2);
        assert!(!t.queue(1, vec![1], Class::Control));
    }

    #[test]
    fn signaling_overtakes_audio_but_never_inside_a_frame() {
        let mut t = tx(10, 10);
        t.queue(1, vec![1; 15], Class::Media);
        t.queue(1, vec![2; 5], Class::Media);
        assert_eq!(t.next_packet().unwrap()[4], 1);
        t.queue(1, vec![3; 5], Class::Control);
        assert!(!t.media_ready(1) && !t.media_sent(1));
        let order: Vec<u8> = std::iter::from_fn(|| t.next_packet()).map(|p| p[4]).collect();
        assert_eq!(order, [1, 3, 2]);
    }

    #[test]
    fn links_take_turns() {
        let mut t = tx(10, 10);
        t.link_up(2, false);
        for h in [1, 2] {
            t.queue(h, vec![h as u8; 20], Class::Media);
        }
        let order: Vec<u8> = std::iter::from_fn(|| t.next_packet()).map(|p| p[4]).collect();
        assert_eq!(order, [1, 2, 1, 2]);
    }

    #[test]
    fn le_links_have_buffers_of_their_own_or_share() {
        let mut t = tx(100, 1);
        t.set_le_buffers(10, 1);
        t.link_up(2, true);
        t.queue(1, vec![1; 20], Class::Control);
        t.queue(2, vec![2; 20], Class::Control);
        // An LE link knows no flushable packets
        assert_eq!(t.next_packet().unwrap()[..4], [1, 0, 20, 0]);
        assert_eq!(t.next_packet().unwrap()[..4], [2, 0, 10, 0]);
        assert!(!t.has_packet());
        t.on_completed(1, 1);
        assert!(!t.has_packet());
        t.on_completed(2, 1);
        assert_eq!(t.next_packet().unwrap()[..4], [2, 0x10, 10, 0]);
        t.link_down(2);
        assert_eq!((t.free(true), t.free(false)), (1, 1));
        let mut t = AclTx::default();
        t.set_buffers(100, 1, false);
        t.link_up(2, true);
        t.queue(2, vec![2; 20], Class::Control);
        assert_eq!(t.next_packet().unwrap()[..4], [2, 0, 20, 0]);
        assert_eq!(t.free(false), 0);
    }

    #[test]
    fn without_the_feature_every_start_is_flushable() {
        let mut t = AclTx::default();
        t.set_buffers(100, 2, false);
        t.link_up(1, false);
        t.queue(1, vec![0; 5], Class::Control);
        assert_eq!(t.next_packet().unwrap()[1] >> 4, 2);
    }

    #[test]
    fn broken_reassembly_recovers_with_the_next_start() {
        let mut rx = AclRx::default();
        assert!(rx.push(Boundary::Continuing, &[1]).is_err());
        // A header split over packets
        assert_eq!(rx.push(Boundary::FirstFlushable, &[2]), Ok(None));
        assert_eq!(rx.push(Boundary::Continuing, &[0, 0x40, 0, 7]), Ok(None));
        assert_eq!(rx.push(Boundary::Continuing, &[8]), Ok(Some(vec![2, 0, 0x40, 0, 7, 8])));
        // Broken off, then a whole frame
        assert_eq!(rx.push(Boundary::FirstFlushable, &[9, 0, 0x40, 0]), Ok(None));
        assert_eq!(rx.push(Boundary::FirstFlushable, &[0, 0, 0x40, 0]), Ok(Some(vec![0, 0, 0x40, 0])));
        // Too long
        assert!(rx.push(Boundary::FirstFlushable, &[0, 0, 0x40, 0, 1]).is_err());
        assert_eq!(rx.push(Boundary::FirstFlushable, &[0, 0, 0x40, 0]), Ok(Some(vec![0, 0, 0x40, 0])));
    }
}
