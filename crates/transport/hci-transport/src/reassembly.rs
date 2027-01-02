//! Splits a byte stream of HCI packets of one type into whole packets.
//!
//! USB delivers events on the interrupt pipe and ACL data on the bulk pipe in
//! transfers that may hold part of a packet (a long event spans several
//! interrupt transfers) or, for ACL, more than one. The packet's own length
//! field tells where it ends.

use bt_hci::consts::{HCI_ACL_DATA_PACKET, HCI_EVENT_PACKET, HCI_ISO_DATA_PACKET, HCI_SCO_DATA_PACKET};

/// Header length and payload length of an HCI packet of `packet_type`, once
/// enough of the header is there
pub fn packet_length(packet_type: u8, data: &[u8]) -> Option<usize> {
    match packet_type {
        HCI_EVENT_PACKET if data.len() >= 2 => Some(2 + data[1] as usize),
        HCI_ACL_DATA_PACKET if data.len() >= 4 => Some(4 + u16::from_le_bytes([data[2], data[3]]) as usize),
        HCI_SCO_DATA_PACKET if data.len() >= 3 => Some(3 + data[2] as usize),
        HCI_ISO_DATA_PACKET if data.len() >= 4 => Some(4 + (u16::from_le_bytes([data[2], data[3]]) & 0x3FFF) as usize),
        _ => None,
    }
}

/// A SCO packet's header: its handle (the first two octets, without the
/// flags) and its data length
type ScoHeader = ([u8; 2], u8);

/// SCO payloads as BTstack sizes them over USB: 3 ms of transparent data
/// (mSBC, LC3-SWB) or of 16-bit CVSD
const SCO_PAYLOADS: [u8; 2] = [24, 48];
/// Without a SCO packet's start within this many bytes, what arrived is not
/// looked at as packets: dropped, and what comes next starts afresh
const SCO_SYNC_LIMIT: usize = 4 * (3 + 48);

/// The SCO header at `at`, once its three octets are there
fn sco_header_at(data: &[u8], at: usize) -> Option<ScoHeader> {
    let h = data.get(at..at + 3)?;
    Some(([h[0], h[1] & 0x0F], h[2]))
}

/// Whether the header could be a SCO packet's: a length BTstack sizes (the
/// flags are not looked at: the controller marks packets that may hold
/// errors)
fn sco_header_plausible(h: ScoHeader) -> bool {
    SCO_PAYLOADS.contains(&h.1)
}

/// Collects one packet type's data and hands out whole packets
pub struct Reassembler {
    packet_type: u8,
    buffer: Vec<u8>,
    /// SCO only: the header of the packet parsed last
    sco_last: Option<ScoHeader>,
    /// SCO only: the header of two packets parsed one after the other: the
    /// link's own
    sco_known: Option<ScoHeader>,
    /// SCO only: a transfer failed inside a packet, so the bytes that
    /// follow start inside one ([`Reassembler::resync_sco`])
    unsynced: bool,
}

impl Reassembler {
    pub fn new(packet_type: u8) -> Reassembler {
        Reassembler { packet_type, buffer: Vec::with_capacity(4096), sco_last: None, sco_known: None, unsynced: false }
    }

    /// Adds received bytes; calls `deliver` for each packet completed
    pub fn push(&mut self, data: &[u8], mut deliver: impl FnMut(&[u8])) {
        self.buffer.extend_from_slice(data);
        let mut start = 0;
        if self.unsynced && !self.resync_sco() {
            return;
        }
        while let Some(len) = packet_length(self.packet_type, &self.buffer[start..]) {
            if self.buffer.len() - start < len {
                break;
            }
            if self.packet_type == HCI_SCO_DATA_PACKET
                && let Some(h) = sco_header_at(&self.buffer, start)
            {
                self.sco_parsed(h);
            }
            deliver(&self.buffer[start..start + len]);
            start += len;
        }
        self.buffer.drain(..start);
    }

    /// Drops a partial packet (after a transfer error: what follows cannot
    /// continue it). For SCO the next bytes may start inside the packet that
    /// was lost: the next packet's header is looked for before any is parsed
    pub fn reset(&mut self) {
        // What is left starts with the header of the packet that was lost:
        // that is the link's header, as two packets in a row would tell
        let had_stream = !self.buffer.is_empty() || self.sco_known.is_some() || self.sco_last.is_some();
        if self.packet_type == HCI_SCO_DATA_PACKET {
            self.sco_known = sco_header_at(&self.buffer, 0).filter(|h| sco_header_plausible(*h)).or(self.sco_known);
        }
        self.buffer.clear();
        self.sco_last = None;
        self.unsynced = self.packet_type == HCI_SCO_DATA_PACKET && had_stream;
    }

    /// Notes a parsed SCO packet's header: two in a row with one make it the
    /// link's header
    fn sco_parsed(&mut self, h: ScoHeader) {
        if self.sco_last == Some(h) {
            self.sco_known = Some(h);
        }
        self.sco_last = Some(h);
    }

    /// After a failed transfer: drops the bytes up to the next SCO packet's
    /// header. With the link's header known, only that one counts (bytes of
    /// the lost packet's payload happen to look like a header too); without
    /// it, two packets in a row that look like SCO ones do. False: it may
    /// still be coming, so nothing is parsed until more has arrived
    fn resync_sco(&mut self) -> bool {
        let found = match self.sco_known {
            Some(known) => (0..self.buffer.len()).find(|&at| sco_header_at(&self.buffer, at) == Some(known)),
            None => (0..self.buffer.len()).find(|&at| self.sco_pair_plausible(at)),
        };
        match found {
            Some(at) => {
                self.buffer.drain(..at);
                self.unsynced = false;
                true
            }
            None if self.buffer.len() < SCO_SYNC_LIMIT => false,
            // No SCO packet starts anywhere in what arrived (the link
            // changed): dropped, so that what comes next starts a packet
            None => {
                self.buffer.clear();
                self.unsynced = false;
                true
            }
        }
    }

    /// Whether a SCO packet that looks right starts at `at`, and another
    /// with the same handle follows it where its length says
    fn sco_pair_plausible(&self, at: usize) -> bool {
        let Some(first) = sco_header_at(&self.buffer, at).filter(|h| sco_header_plausible(*h)) else {
            return false;
        };
        let next = at + 3 + usize::from(first.1);
        sco_header_at(&self.buffer, next).is_some_and(|h| h.0 == first.0 && sco_header_plausible(h))
    }

    /// Drops what is left when it is all zeros: the padding after the last
    /// packet of a transfer, not the start of another packet
    pub fn drop_zero_tail(&mut self) {
        if self.buffer.iter().all(|&b| b == 0) {
            self.buffer.clear();
        }
    }

    /// A SCO packet standing for audio time lost at the transport (an
    /// empty or failed isochronous packet, a gap between reads): the
    /// link's own header (handle and payload length, once known) with the
    /// packet status flags set to 2 (no data) and a zeroed payload. Every
    /// decoder conceals that for the packet's time; without it the loss
    /// would simply shorten the stream. None while the header is unknown.
    pub fn sco_no_data(&self) -> Option<Vec<u8>> {
        let (handle, len) = self.sco_known?;
        let mut p = Vec::with_capacity(3 + usize::from(len));
        p.extend_from_slice(&[handle[0], handle[1] | 0x20, len]);
        p.resize(3 + usize::from(len), 0);
        Some(p)
    }

    pub fn pending(&self) -> usize {
        self.buffer.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_padding_after_an_iso_packet_is_dropped() {
        let mut r = Reassembler::new(HCI_ISO_DATA_PACKET);
        let mut data = vec![0x00, 0x04, 0x02, 0x00, 0xAA, 0xBB];
        data.extend_from_slice(&[0u8; 3]);
        let mut out = Vec::new();
        r.push(&data, |p| out.push(p.to_vec()));
        assert_eq!(out, vec![vec![0x00, 0x04, 0x02, 0x00, 0xAA, 0xBB]]);
        assert_eq!(r.pending(), 3);
        r.drop_zero_tail();
        assert_eq!(r.pending(), 0);
        // The start of a real packet stays
        r.push(&[0x00, 0x04], |_| {});
        r.drop_zero_tail();
        assert_eq!(r.pending(), 2);
    }

    #[test]
    fn event_split_over_transfers() {
        let mut r = Reassembler::new(HCI_EVENT_PACKET);
        let event: Vec<u8> = [0x0E, 20].into_iter().chain(0..20).collect();
        let mut out = Vec::new();
        r.push(&event[..16], |p| out.push(p.to_vec()));
        assert!(out.is_empty());
        r.push(&event[16..], |p| out.push(p.to_vec()));
        assert_eq!(out, vec![event]);
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn two_acl_packets_in_one_read() {
        let mut r = Reassembler::new(HCI_ACL_DATA_PACKET);
        let a = [0x01, 0x20, 0x02, 0x00, 0xAA, 0xBB];
        let b = [0x01, 0x20, 0x01, 0x00, 0xCC];
        let mut data = a.to_vec();
        data.extend_from_slice(&b);
        data.extend_from_slice(&[0x01, 0x20]); // start of a third
        let mut out = Vec::new();
        r.push(&data, |p| out.push(p.to_vec()));
        assert_eq!(out, vec![a.to_vec(), b.to_vec()]);
        assert_eq!(r.pending(), 2);
    }

    /// A SCO packet of handle 0x0102 whose payload is `fill`
    fn sco(fill: u8) -> Vec<u8> {
        let mut p = vec![0x02, 0x01, 24];
        p.resize(27, fill);
        p
    }

    /// What `r` delivers from `data`
    fn fed(r: &mut Reassembler, data: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        r.push(data, |p| out.push(p.to_vec()));
        out
    }

    #[test]
    fn sco_finds_the_next_packet_after_a_failed_transfer() {
        let (a, b, c) = (sco(1), sco(2), sco(3));
        let mut r = Reassembler::new(HCI_SCO_DATA_PACKET);
        // Two packets parsed: the link's header is known
        assert_eq!(fed(&mut r, &a), vec![a.clone()]);
        assert_eq!(fed(&mut r, &b), vec![b.clone()]);
        // The next packet starts, a failed isochronous packet takes its
        // middle, and what is left of it holds bytes that look like a
        // header: not the link's, so they do not count
        let mut lost = sco(4);
        lost[18..21].copy_from_slice(&[0x02, 0x03, 24]);
        assert!(fed(&mut r, &lost[..9]).is_empty());
        r.reset();
        assert!(fed(&mut r, &lost[18..]).is_empty());
        // c follows whole: its header is found and c goes out at once
        assert_eq!(fed(&mut r, &c), vec![c]);
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn sco_finds_a_packet_the_controller_marked_as_maybe_wrong() {
        // The controller marks a packet as possibly holding errors (a flag
        // in its header): still the link's packet
        let mut flagged = sco(2);
        flagged[1] |= 0x20;
        let mut r = Reassembler::new(HCI_SCO_DATA_PACKET);
        assert_eq!(fed(&mut r, &sco(1)).len(), 1);
        assert_eq!(fed(&mut r, &flagged).len(), 1);
        r.reset();
        assert!(fed(&mut r, &sco(4)[18..]).is_empty());
        assert_eq!(fed(&mut r, &flagged), vec![flagged]);
    }

    #[test]
    fn sco_finds_the_next_packet_by_the_lost_packets_header() {
        // The link's very first packet is lost in its middle: nothing was
        // parsed yet, but what arrived of it began with the link's header
        let b = sco(3);
        let mut r = Reassembler::new(HCI_SCO_DATA_PACKET);
        assert!(fed(&mut r, &sco(1)[..9]).is_empty());
        r.reset();
        assert!(fed(&mut r, &sco(1)[18..]).is_empty());
        // So the next packet goes out at once, on its own
        assert_eq!(fed(&mut r, &b), vec![b]);
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn sco_finds_the_next_packet_without_any_header() {
        let (b, c) = (sco(2), sco(3));
        let mut r = Reassembler::new(HCI_SCO_DATA_PACKET);
        // Less of the first packet than its header: nothing is known
        assert!(fed(&mut r, &sco(1)[..2]).is_empty());
        r.reset();
        // b alone does not make sure: two in a row do
        assert!(fed(&mut r, &b).is_empty());
        assert_eq!(fed(&mut r, &c), vec![b, c]);
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn sco_is_never_left_waiting_for_a_header() {
        for extra in [10, 11, 12] {
            let mut r = Reassembler::new(HCI_SCO_DATA_PACKET);
            assert_eq!(fed(&mut r, &sco(1)).len(), 1);
            assert_eq!(fed(&mut r, &sco(2)).len(), 1);
            r.reset();
            // Not SCO packets at all (the link changed): dropped whole
            let noise = vec![0xFF; SCO_SYNC_LIMIT + extra];
            assert!(fed(&mut r, &noise).is_empty());
            assert!(!r.unsynced);
            // And every packet after them is delivered
            let mut out = Vec::new();
            for _ in 0..200 {
                out.extend(fed(&mut r, &sco(7)));
            }
            assert_eq!(out.len(), 200, "noise of {SCO_SYNC_LIMIT} + {extra} bytes");
        }
    }

    mod fuzz {
        use proptest::collection::vec;
        use proptest::prelude::*;

        use super::*;

        proptest! {
            #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

            /// However the bytes are split, the same packets come out, none
            /// is lost, and less than one packet waits
            #[test]
            fn any_bytes_in_any_parts(
                packet_type in 0u8..7,
                parts in vec(vec(prop_oneof![3 => 0u8..6, 1 => any::<u8>()], 0..80), 0..12),
            ) {
                let (mut split, mut whole) = (Reassembler::new(packet_type), Reassembler::new(packet_type));
                let (mut a, mut b) = (Vec::new(), Vec::new());
                for p in &parts {
                    split.push(p, |p| a.push(p.to_vec()));
                }
                let all = parts.concat();
                whole.push(&all, |p| b.push(p.to_vec()));
                prop_assert_eq!(&a, &b);
                prop_assert_eq!(split.pending(), whole.pending());
                prop_assert_eq!(a.iter().map(Vec::len).sum::<usize>() + split.pending(), all.len());
                for p in &a {
                    prop_assert_eq!(packet_length(packet_type, p), Some(p.len()));
                }
                split.drop_zero_tail();
            }
        }
    }
}
