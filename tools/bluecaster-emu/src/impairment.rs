//! Bad radio on the way to an adapter's host: media packets that get lost or
//! come late and all at once, links that carry nothing, and a link that ends
//! while only the sender hears of it. The host's own packets always arrive,
//! and signaling is only held up on links that carry nothing. Also a link
//! that is slow for what the host sends, if the peer opened it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use bt_virtual_controller::BdAddr;

const ACL: u8 = 2;
const EVENT: u8 = 4;
const CONNECTION_COMPLETE: u8 = 0x03;
const CONNECTION_REQUESTED: u8 = 0x04;
const DISCONNECTION_COMPLETE: u8 = 0x05;
const COMPLETED_PACKETS: u8 = 0x13;
const LINK_TYPE_ACL: u8 = 1;
/// L2CAP: the signaling channel, its codes, and AVDTP's service number
const SIGNALING: u16 = 1;
const CONNECTION_REQUEST: u8 = 2;
const CONNECTION_RESPONSE: u8 = 3;
const DISCONNECTION_REQUEST: u8 = 6;
const PENDING: u16 = 1;
const AVDTP: u16 = 0x0019;

/// What is wrong with the radio
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Radio {
    /// The share of the media packets that gets lost, 0 to 1
    pub drop: f64,
    /// Media packets wait this long, at the end of every one of these periods
    pub stall: Option<(Duration, Duration)>,
    /// The first links carry nothing
    pub silent_links: u32,
    /// The first link with media ends after this much of it
    pub detach_after: Option<Duration>,
    /// On a link the peer opened, the host's packets leave this far apart
    pub incoming_pace: Option<Duration>,
}

#[derive(Default)]
struct Link {
    silent: bool,
    /// The host's channels to AVDTP: the first is for signaling, the others
    /// are for media
    avdtp: Vec<u16>,
    /// Channels being opened, by whether the host asked and the identifier
    asked: BTreeMap<(bool, u8), u16>,
    /// The packet that comes in parts is media
    media: bool,
    /// ... and was lost
    lost: bool,
    peer: Option<BdAddr>,
}

pub struct Impairment {
    radio: Radio,
    random: u64,
    links: BTreeMap<u16, Link>,
    seen: u32,
    /// The time of the first media packet
    began: Option<Duration>,
    held: Vec<Vec<u8>>,
    release: Option<Duration>,
    detach: Option<(Duration, BdAddr)>,
    detached: bool,
    dropped: u64,
    delayed: u64,
    /// Peers that asked for a link, as the events have their addresses
    asking: BTreeSet<[u8; 6]>,
    /// Links those opened, and when the next packet of each may leave
    incoming: BTreeMap<u16, Duration>,
    /// When the host is told that a packet has left, and its link
    leaving: VecDeque<(Duration, u16)>,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]))
}

/// Handle, whether an L2CAP frame begins, and the data of an ACL packet
fn acl(packet: &[u8]) -> Option<(u16, bool, &[u8])> {
    let head = u16_at(packet, 1).filter(|_| packet[0] == ACL)?;
    Some((head & 0x0FFF, head >> 12 & 3 != 1, packet.get(5..)?))
}

impl Link {
    /// Follows which channels are AVDTP's
    fn signaling(&mut self, mut commands: &[u8], from_host: bool) {
        while let (Some(&code), Some(&identifier), Some(length)) =
            (commands.first(), commands.get(1), u16_at(commands, 2))
        {
            let Some(body) = commands.get(4..4 + usize::from(length)) else { return };
            commands = &commands[4 + usize::from(length)..];
            let (first, second) = (u16_at(body, 0), u16_at(body, 2));
            let (Some(first), Some(second)) = (first, second) else { continue };
            match code {
                CONNECTION_REQUEST => _ = self.asked.insert((from_host, identifier), first),
                CONNECTION_RESPONSE if u16_at(body, 4) != Some(PENDING) => {
                    let service = self.asked.remove(&(!from_host, identifier));
                    if service == Some(AVDTP) && u16_at(body, 4) == Some(0) {
                        // Destination, then source: of who asked, the source
                        self.avdtp.push(if from_host { first } else { second });
                    }
                }
                DISCONNECTION_REQUEST => {
                    let own = if from_host { second } else { first };
                    self.avdtp.retain(|&channel| channel != own);
                }
                _ => {}
            }
        }
    }

    fn read(&mut self, data: &[u8], from_host: bool) {
        if u16_at(data, 2) == Some(SIGNALING) {
            self.signaling(&data[4..], from_host);
        }
    }
}

impl Impairment {
    pub fn new(radio: Radio, seed: u64) -> Impairment {
        Impairment {
            radio,
            random: seed | 1,
            links: BTreeMap::new(),
            seen: 0,
            began: None,
            held: Vec::new(),
            release: None,
            detach: None,
            detached: false,
            dropped: 0,
            delayed: 0,
            asking: BTreeSet::new(),
            incoming: BTreeMap::new(),
            leaving: VecDeque::new(),
        }
    }

    /// 0 to 1 (xorshift64*)
    fn chance(&mut self) -> f64 {
        self.random ^= self.random >> 12;
        self.random ^= self.random << 25;
        self.random ^= self.random >> 27;
        (self.random.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A packet the host sends
    pub fn see_sent(&mut self, packet: &[u8]) {
        if let Some((handle, true, data)) = acl(packet)
            && let Some(link) = self.links.get_mut(&handle)
        {
            link.read(data, true);
        }
    }

    /// What the host gets now of a packet for it
    pub fn let_through(&mut self, packet: Vec<u8>, now: Duration) -> Vec<Vec<u8>> {
        if packet[0] == EVENT {
            self.on_event(&packet);
            return if self.pace(&packet, now) { Vec::new() } else { vec![packet] };
        }
        let Some((handle, first, data)) = acl(&packet) else { return vec![packet] };
        let Some(link) = self.links.get_mut(&handle) else { return vec![packet] };
        if link.silent {
            return Vec::new();
        }
        if first {
            link.read(data, false);
            let channel = u16_at(data, 2);
            link.media = link.avdtp.iter().skip(1).any(|&c| Some(c) == channel);
            link.lost = false;
        }
        if !link.media {
            return vec![packet];
        }
        let (peer, lost) = (link.peer, link.lost);
        if let (Some(after), None, false, Some(peer)) = (self.radio.detach_after, self.detach, self.detached, peer) {
            self.detach = Some((now + after, peer));
        }
        let share = self.radio.drop;
        if lost || first && share > 0.0 && self.chance() < share {
            self.links.entry(handle).or_default().lost = true;
            self.dropped += u64::from(first);
            return Vec::new();
        }
        let Some((hold, period)) = self.radio.stall else { return vec![packet] };
        let phase = (now - *self.began.get_or_insert(now)).as_secs_f64() % period.as_secs_f64();
        let wait = period.as_secs_f64() - phase;
        if self.release.is_none() && wait <= hold.as_secs_f64() {
            self.release = Some(now + Duration::from_secs_f64(wait));
        }
        if self.release.is_none() {
            return vec![packet];
        }
        self.delayed += 1;
        self.held.push(packet);
        Vec::new()
    }

    /// Whether the host is told later that its packets have left
    fn pace(&mut self, packet: &[u8], now: Duration) -> bool {
        // The virtual adapter tells of one link at a time
        let &[EVENT, COMPLETED_PACKETS, _, 1, ref told @ ..] = packet else { return false };
        let (Some(handle), Some(count), Some(pace)) = (u16_at(told, 0), u16_at(told, 2), self.radio.incoming_pace)
        else {
            return false;
        };
        let Some(next) = self.incoming.get_mut(&handle) else { return false };
        for _ in 0..count {
            *next = now.max(*next + pace);
            self.leaving.push_back((*next, handle));
        }
        true
    }

    fn on_event(&mut self, packet: &[u8]) {
        let (Some(&code), Some(params)) = (packet.get(1), packet.get(3..)) else { return };
        if code == CONNECTION_REQUESTED && params.get(9) == Some(&LINK_TYPE_ACL) {
            self.asking.extend(params.first_chunk());
            return;
        }
        let Some(handle) = u16_at(params, 1).filter(|_| params[0] == 0) else { return };
        if code == CONNECTION_COMPLETE && params.get(9) == Some(&LINK_TYPE_ACL) {
            self.seen += 1;
            if params[3..].first_chunk().is_some_and(|peer| self.asking.remove(peer)) {
                self.incoming.insert(handle, Duration::ZERO);
            }
            let silent = self.seen <= self.radio.silent_links;
            if silent {
                println!("connection {}: silent", self.seen);
            }
            let peer = params[3..9].iter().rev().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":");
            self.links.insert(handle, Link { silent, peer: peer.parse().ok(), ..Link::default() });
        } else if code == DISCONNECTION_COMPLETE {
            self.links.remove(&handle);
            self.incoming.remove(&handle);
            self.leaving.retain(|l| l.1 != handle);
            if self.radio.drop > 0.0 || self.radio.stall.is_some() {
                println!("so far {} media packets lost, {} late", self.dropped, self.delayed);
            }
        }
    }

    /// When something is due
    pub fn next(&self) -> Option<Duration> {
        let leaves = self.leaving.iter().map(|l| l.0).min();
        self.release.into_iter().chain(self.detach.map(|d| d.0)).chain(leaves).min()
    }

    /// The held packets, once their time has come
    pub fn released(&mut self, now: Duration) -> Vec<Vec<u8>> {
        let mut due = Vec::new();
        self.leaving.retain(|&(at, handle)| {
            if at <= now {
                let [low, high] = handle.to_le_bytes();
                due.push(vec![EVENT, COMPLETED_PACKETS, 5, 1, low, high, 1, 0]);
            }
            at > now
        });
        if self.release.is_some_and(|at| at <= now) {
            self.release = None;
            due.append(&mut self.held);
        }
        due
    }

    /// The peer whose link ends now
    pub fn link_to_end(&mut self, now: Duration) -> Option<BdAddr> {
        let (_, peer) = self.detach.take_if(|d| d.0 <= now)?;
        self.detached = true;
        let stale = self.links.values_mut().find(|l| l.peer == Some(peer))?;
        stale.silent = true;
        println!("the link ends: its sender is told, this side is not");
        Some(peer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HANDLE: u16 = 5;
    const MS: Duration = Duration::from_millis(1);

    fn packet(first: bool, channel: u16, payload: &[u8]) -> Vec<u8> {
        let head = HANDLE | if first { 0x2000 } else { 0x1000 };
        let start = [(payload.len() as u16).to_le_bytes(), channel.to_le_bytes()].concat();
        let data = if first { [&start, payload].concat() } else { payload.to_vec() };
        [&[ACL][..], &head.to_le_bytes(), &(data.len() as u16).to_le_bytes(), &data].concat()
    }

    fn command(code: u8, identifier: u8, values: &[u16]) -> Vec<u8> {
        let body: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        packet(true, SIGNALING, &[&[code, identifier, body.len() as u8, 0][..], &body].concat())
    }

    fn connected() -> Vec<u8> {
        vec![EVENT, 3, 11, 0, HANDLE as u8, 0, 1, 0, 0, 0xD0, 0xA2, 0, LINK_TYPE_ACL, 0]
    }

    /// A link with a signaling channel 0x40 and a media channel 0x41 here
    fn streaming(radio: Radio) -> Impairment {
        let mut bad = Impairment::new(radio, 7);
        assert_eq!(bad.let_through(connected(), Duration::ZERO).len(), 1);
        for (identifier, own) in [(1, 0x40), (2, 0x41)] {
            assert_eq!(
                bad.let_through(command(CONNECTION_REQUEST, identifier, &[AVDTP, 0x50]), Duration::ZERO).len(),
                1
            );
            bad.see_sent(&command(CONNECTION_RESPONSE, identifier, &[own, 0x50, PENDING, 0]));
            bad.see_sent(&command(CONNECTION_RESPONSE, identifier, &[own, 0x50, 0, 0]));
        }
        bad
    }

    #[test]
    fn only_media_gets_lost() {
        let mut bad = streaming(Radio { drop: 1.0, ..Radio::default() });
        assert_eq!(bad.let_through(packet(true, 0x40, b"signal"), Duration::ZERO).len(), 1);
        assert_eq!(bad.let_through(packet(true, 0x41, b"media"), Duration::ZERO).len(), 0);
        assert_eq!(bad.let_through(packet(false, 0, b"its second part"), Duration::ZERO).len(), 0);
        assert_eq!(bad.dropped, 1);
        bad.see_sent(&command(DISCONNECTION_REQUEST, 3, &[0x50, 0x41]));
        assert_eq!(bad.let_through(packet(true, 0x41, b"another service"), Duration::ZERO).len(), 1);

        let mut bad = streaming(Radio { drop: 0.25, ..Radio::default() });
        let arrived: usize =
            (0..4000).map(|_| bad.let_through(packet(true, 0x41, b"media"), Duration::ZERO).len()).sum();
        assert!((2850..3150).contains(&arrived), "{arrived}");
        bad.let_through(vec![EVENT, 5, 4, 0, HANDLE as u8, 0, 0x13], Duration::ZERO);
        assert!(bad.links.is_empty());
    }

    #[test]
    fn media_is_held_back_and_comes_at_once() {
        let mut bad = streaming(Radio { stall: Some((300 * MS, 1000 * MS)), ..Radio::default() });
        let media = |n: u8| packet(true, 0x41, &[n]);
        assert_eq!(bad.let_through(media(0), 100 * MS).len(), 1);
        assert_eq!(bad.let_through(media(1), 750 * MS).len(), 1);
        assert_eq!(bad.let_through(media(2), 850 * MS).len(), 0);
        assert_eq!(bad.let_through(media(3), 1050 * MS).len(), 0);
        assert_eq!(bad.released(1090 * MS).len(), 0);
        let due = bad.next().unwrap();
        assert!(due > 1099 * MS && due < 1101 * MS, "{due:?}");
        assert_eq!(bad.released(1101 * MS), [media(2), media(3)]);
        assert_eq!(bad.let_through(media(4), 1102 * MS).len(), 1);
        assert_eq!((bad.next(), bad.delayed), (None, 2));
    }

    #[test]
    fn packets_leave_slowly_on_links_the_peer_opened() {
        let slow = || Impairment::new(Radio { incoming_pace: Some(10 * MS), ..Radio::default() }, 7);
        let completed = |n| vec![EVENT, COMPLETED_PACKETS, 5, 1, HANDLE as u8, 0, n, 0];
        // The host opened it
        let mut bad = slow();
        bad.let_through(connected(), Duration::ZERO);
        assert_eq!(bad.let_through(completed(3), 50 * MS), [completed(3)]);

        let mut bad = slow();
        let request = vec![EVENT, CONNECTION_REQUESTED, 10, 1, 0, 0, 0xD0, 0xA2, 0, 0, 0, 0, LINK_TYPE_ACL];
        assert_eq!(bad.let_through(request, Duration::ZERO).len(), 1);
        bad.let_through(connected(), Duration::ZERO);
        assert!(bad.let_through(completed(3), 50 * MS).is_empty());
        assert_eq!((bad.next(), bad.released(50 * MS)), (Some(50 * MS), vec![completed(1)]));
        assert_eq!((bad.next(), bad.released(59 * MS).len()), (Some(60 * MS), 0));
        assert_eq!(bad.released(70 * MS), [completed(1), completed(1)]);
        // Nothing of a link that is gone, and the next one is the host's
        bad.let_through(completed(2), 70 * MS);
        bad.let_through(vec![EVENT, 5, 4, 0, HANDLE as u8, 0, 0x13], 71 * MS);
        assert_eq!(bad.next(), None);
        bad.let_through(connected(), 72 * MS);
        assert_eq!(bad.let_through(completed(1), 73 * MS).len(), 1);
    }

    #[test]
    fn links_are_silent_or_end() {
        let mut bad = Impairment::new(Radio { silent_links: 1, ..Radio::default() }, 7);
        bad.let_through(connected(), Duration::ZERO);
        assert!(bad.let_through(packet(true, 0x40, b"x"), Duration::ZERO).is_empty());
        bad.let_through(connected(), Duration::ZERO);
        assert_eq!(bad.let_through(packet(true, 0x40, b"x"), Duration::ZERO).len(), 1);

        let mut bad = streaming(Radio { detach_after: Some(500 * MS), ..Radio::default() });
        assert_eq!(bad.next(), None);
        assert_eq!(bad.let_through(packet(true, 0x41, b"media"), 100 * MS).len(), 1);
        assert_eq!((bad.next(), bad.link_to_end(599 * MS)), (Some(600 * MS), None));
        assert_eq!(bad.link_to_end(600 * MS), Some("00:A2:D0:00:00:01".parse().unwrap()));
        assert!(bad.let_through(packet(true, 0x41, b"media"), 700 * MS).is_empty());
        // Only the first one
        bad.let_through(connected(), 800 * MS);
        assert_eq!(bad.next(), None);
    }
}
