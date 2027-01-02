//! Voice data between the broker and an adapter on USB.
//!
//! USB carries voice over isochronous pipes of a fixed bandwidth. They run
//! only while a voice link is up, and an alternate setting is made for one
//! voice format and a number of links ([`HciBackend::set_sco_config`]). Each
//! link's packets must fill 3 ms of it (Core Vol 4 Part B, 2.1.1), whatever
//! size the hosts send. So this module
//!
//! - follows the voice links in what passes between the broker and the
//!   adapter, and has the pipes started, changed and stopped for them
//! - cuts what the hosts send into packets of the right size
//! - counts the hosts' packets as the adapter's flow control would: USB tells
//!   when one of the cut packets is out, and [`VoicePipe::out`] which of the
//!   hosts' packets are gone with it
//!
//! Only an adapter on USB with an isochronous interface has one. Others
//! (the emulator's) take whole packets, and count them by themselves.

use std::collections::VecDeque;

use bt_hci::HciBackend;

use super::broker::{completed, u16_at};

const CMD: u8 = 1;
const SCO: u8 = 3;
const EVENT: u8 = 4;
const OP_RESET: u16 = 0x0C03;
const OP_SETUP: u16 = 0x0428;
const OP_ACCEPT: u16 = 0x0429;
/// Air mode in Synchronous Connection Complete: the host's own coding (mSBC)
const TRANSPARENT: u8 = 3;
/// Voice settings that differ in what the pipes go by: 16-bit samples, and a
/// byte stream at half that rate
const SETTING_WIDE: u16 = 0x0060;
const SETTING_NARROW: u16 = 0x0043;
const SAMPLES_16_BIT: u16 = 0x0020;
/// 3 ms of audio for one link, as 16-bit samples and as bytes
const PAYLOAD_WIDE: usize = 48;
const PAYLOAD_NARROW: usize = 24;

#[derive(Debug)]
struct Link {
    handle: u16,
    /// 16 bits a sample
    wide: bool,
    /// The start of a packet that is not full yet
    partial: Vec<u8>,
    /// Lengths of the hosts' packets that are not gone, oldest first
    owed: VecDeque<usize>,
    /// Bytes of the oldest one that are gone
    gone: usize,
}

impl Link {
    fn payload(&self) -> usize {
        if self.wide { PAYLOAD_WIDE } else { PAYLOAD_NARROW }
    }

    /// `bytes` more are gone: how many of the hosts' packets with them
    fn sent(&mut self, bytes: usize) -> u16 {
        self.gone += bytes;
        let mut packets = 0;
        while let Some(&first) = self.owed.front()
            && first <= self.gone
        {
            self.gone -= first;
            self.owed.pop_front();
            packets += 1;
        }
        packets
    }
}

#[derive(Debug, Default)]
pub(super) struct VoicePipe {
    links: Vec<Link>,
    /// The voice setting of the setup or the answer that went to the adapter
    /// last. One host at a time has voice, so it is that of the next link
    asked: Option<u16>,
}

impl VoicePipe {
    pub fn any_link(&self) -> bool {
        !self.links.is_empty()
    }

    /// A command that goes to the adapter
    pub fn command(&mut self, usb: &mut dyn HciBackend, h4: &[u8]) {
        if h4.first() != Some(&CMD) || h4.len() < 4 {
            return;
        }
        let setting = match u16_at(h4, 1) {
            // Handle, two bandwidths, latency
            OP_SETUP if h4.len() >= 4 + 14 => 4 + 12,
            // Address, two bandwidths, latency
            OP_ACCEPT if h4.len() >= 4 + 18 => 4 + 16,
            OP_RESET => {
                self.asked = None;
                if self.any_link() {
                    self.links.clear();
                    self.configure(usb);
                }
                return;
            }
            _ => return,
        };
        self.asked = Some(u16_at(h4, setting));
    }

    /// An event of the adapter, before the hosts hear of it: a new link's
    /// pipes run by then. Gives the events for the hosts that come of it
    pub fn event(&mut self, usb: &mut dyn HciBackend, h4: &[u8]) -> Option<Vec<u8>> {
        if h4.first() != Some(&EVENT) {
            return None;
        }
        match h4.get(1) {
            // Synchronous Connection Complete
            Some(0x2C) if h4.len() >= 20 && h4[3] == 0 => {
                let handle = u16_at(h4, 4) & 0x0FFF;
                let samples = self.asked.is_none_or(|s| s & SAMPLES_16_BIT != 0);
                let wide = h4[19] != TRANSPARENT && samples;
                self.links.retain(|l| l.handle != handle);
                self.links.push(Link { handle, wide, partial: Vec::new(), owed: VecDeque::new(), gone: 0 });
            }
            // Disconnection Complete
            Some(0x05) if h4.len() >= 7 && h4[3] == 0 => {
                let handle = u16_at(h4, 4) & 0x0FFF;
                let before = self.links.len();
                self.links.retain(|l| l.handle != handle);
                if self.links.len() == before {
                    return None;
                }
            }
            _ => return None,
        }
        self.configure(usb);
        self.lost()
    }

    fn configure(&self, usb: &mut dyn HciBackend) {
        let setting = if self.links.iter().any(|l| l.wide) { SETTING_WIDE } else { SETTING_NARROW };
        usb.set_sco_config(setting, self.links.len() as u8);
    }

    /// The pipes were set up anew, and what was on its way is lost: the
    /// hosts' packets count as gone
    fn lost(&mut self) -> Option<Vec<u8>> {
        let gone: Vec<(u16, u16)> = self
            .links
            .iter_mut()
            .filter(|l| !l.owed.is_empty())
            .map(|l| {
                (l.gone, l.partial) = (0, Vec::new());
                (l.handle, l.owed.drain(..).count() as u16)
            })
            .collect();
        (!gone.is_empty()).then(|| completed(&gone))
    }

    /// Voice data of a host's
    pub fn send(&mut self, usb: &mut dyn HciBackend, h4: &[u8]) {
        if h4.len() <= 4 {
            return;
        }
        let handle = u16_at(h4, 1) & 0x0FFF;
        let Some(link) = self.links.iter_mut().find(|l| l.handle == handle) else { return };
        let data = &h4[4..];
        link.owed.push_back(data.len());
        link.partial.extend_from_slice(data);
        let size = link.payload();
        let whole = link.partial.len() / size * size;
        let rest = link.partial.split_off(whole);
        for payload in link.partial.chunks(size) {
            let [lo, hi] = handle.to_le_bytes();
            let mut packet = vec![lo, hi, size as u8];
            packet.extend_from_slice(payload);
            usb.send(SCO, &packet);
        }
        link.partial = rest;
    }

    /// USB sent one of the packets made here: Number Of Completed Packets
    /// with what is gone of the hosts'
    pub fn out(&mut self, handle: u16) -> Option<Vec<u8>> {
        let link = self.links.iter_mut().find(|l| l.handle == handle)?;
        let packets = link.sent(link.payload());
        (packets > 0).then(|| completed(&[(handle, packets)]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bt_hci::Upstream;

    #[derive(Default)]
    struct Usb {
        configured: Vec<(u16, u8)>,
        sent: Vec<Vec<u8>>,
    }

    impl HciBackend for Usb {
        fn is_async(&self) -> bool {
            true
        }
        fn open(&mut self, _: Upstream) -> Result<(), String> {
            Ok(())
        }
        fn close(&mut self) {}
        fn send(&mut self, kind: u8, packet: &[u8]) -> bool {
            assert_eq!(kind, SCO);
            self.sent.push(packet.to_vec());
            true
        }
        fn set_sco_config(&mut self, setting: u16, links: u8) {
            self.configured.push((setting, links));
        }
    }

    fn setup(setting: u16) -> Vec<u8> {
        let mut p = vec![CMD, 0x28, 0x04, 17, 1, 0];
        p.resize(4 + 12, 0);
        p.extend_from_slice(&setting.to_le_bytes());
        p.resize(4 + 17, 0);
        p
    }

    fn accept(setting: u16) -> Vec<u8> {
        let mut p = vec![CMD, 0x29, 0x04, 21];
        p.resize(4 + 16, 0);
        p.extend_from_slice(&setting.to_le_bytes());
        p.resize(4 + 21, 0);
        p
    }

    fn up(handle: u8, air_mode: u8) -> Vec<u8> {
        let mut p = vec![EVENT, 0x2C, 17, 0, handle, 0];
        p.resize(19, 0);
        p.push(air_mode);
        p
    }

    fn down(handle: u8) -> Vec<u8> {
        vec![EVENT, 0x05, 4, 0, handle, 0, 0x13]
    }

    fn data(handle: u8, bytes: std::ops::Range<u8>) -> Vec<u8> {
        [vec![SCO, handle, 0, bytes.len() as u8], bytes.collect()].concat()
    }

    #[test]
    fn the_pipes_follow_the_links() {
        let (mut pipe, mut usb) = (VoicePipe::default(), Usb::default());
        pipe.command(&mut usb, &setup(0x0060));
        // The event for the hosts comes after the pipes run
        assert_eq!(pipe.event(&mut usb, &up(9, 2)), None);
        assert_eq!(usb.configured, [(SETTING_WIDE, 1)]);
        // Another data link's end is none of these
        assert_eq!(pipe.event(&mut usb, &down(1)), None);
        assert_eq!(usb.configured.len(), 1);
        pipe.event(&mut usb, &down(9));
        // mSBC, from a device that asked: also with 16-bit samples set
        pipe.command(&mut usb, &accept(0x0063));
        pipe.event(&mut usb, &up(10, 3));
        // One that failed
        let mut failed = up(11, 0);
        failed[3] = 0x0D;
        pipe.event(&mut usb, &failed);
        assert_eq!(usb.configured[1..], [(SETTING_NARROW, 0), (SETTING_NARROW, 1)]);
        // A second CVSD link needs more
        pipe.command(&mut usb, &setup(0x0060));
        pipe.event(&mut usb, &up(12, 2));
        assert_eq!(usb.configured[3..], [(SETTING_WIDE, 2)]);
        pipe.command(&mut usb, &[CMD, 3, 0x0C, 0]);
        assert_eq!(usb.configured[4..], [(SETTING_NARROW, 0)]);
        assert!(!pipe.any_link());
        // 8-bit samples of CVSD
        pipe.command(&mut usb, &setup(0x0000));
        pipe.event(&mut usb, &up(9, 2));
        assert_eq!(usb.configured[5..], [(SETTING_NARROW, 1)]);
    }

    #[test]
    fn packets_are_cut_and_counted() {
        let (mut pipe, mut usb) = (VoicePipe::default(), Usb::default());
        pipe.event(&mut usb, &up(9, 3));
        // 60 bytes, an mSBC frame: two packets of 3 ms, and 12 bytes kept
        pipe.send(&mut usb, &data(9, 0..60));
        assert_eq!(usb.sent, [&data(9, 0..24)[1..], &data(9, 24..48)[1..]]);
        pipe.send(&mut usb, &data(9, 60..120));
        assert_eq!(usb.sent.len(), 5);
        assert_eq!(usb.sent[2], data(9, 48..72)[1..]);
        // The first frame is gone with the third packet, the second one with
        // the fifth
        let told: Vec<_> = (0..5).map(|_| pipe.out(9)).collect();
        let one = Some(vec![EVENT, 0x13, 5, 1, 9, 0, 1, 0]);
        assert_eq!(told, [None, None, one.clone(), None, one]);
        // Not a link, and nothing in it
        pipe.send(&mut usb, &data(8, 0..24));
        pipe.send(&mut usb, &data(9, 0..0));
        assert_eq!((usb.sent.len(), pipe.out(8)), (5, None));
    }

    #[test]
    fn small_packets_are_put_together() {
        let (mut pipe, mut usb) = (VoicePipe::default(), Usb::default());
        pipe.event(&mut usb, &up(9, 2));
        for _ in 0..3 {
            pipe.send(&mut usb, &data(9, 0..16));
        }
        assert_eq!((usb.sent.len(), usb.sent[0].len()), (1, 51));
        assert_eq!(pipe.out(9), Some(vec![EVENT, 0x13, 5, 1, 9, 0, 3, 0]));
    }

    #[test]
    fn a_restart_of_the_pipes_loses_no_count() {
        let (mut pipe, mut usb) = (VoicePipe::default(), Usb::default());
        pipe.event(&mut usb, &up(9, 2));
        for _ in 0..3 {
            pipe.send(&mut usb, &data(9, 0..60));
        }
        assert_eq!(pipe.event(&mut usb, &up(10, 2)), Some(vec![EVENT, 0x13, 5, 1, 9, 0, 3, 0]));
        // Told by USB later on: of packets that count no more
        assert_eq!(pipe.out(9), None);
        pipe.send(&mut usb, &data(9, 0..48));
        assert_eq!(pipe.event(&mut usb, &down(9)), None);
    }
}
