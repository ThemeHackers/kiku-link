//! The adapter's ACL buffers, split between this host and Windows.
//!
//! The invariant, for each pool of buffers the adapter has:
//!
//! - Windows' packets at the adapter are never more than its share of the
//!   pool ([`share`]), and
//! - this host was told `total - share` buffers, and keeps to them.
//!
//! So both together never have more packets at the adapter than it has
//! buffers, and audio always finds its own ones free, whatever Windows
//! sends. Windows is told more buffers than its share: the rest of its
//! packets wait here, in the order it sent them.
//!
//! A pool of fewer than two buffers cannot be split: this host keeps it, and
//! Windows gets no connection ([`Credits::room`]).

use std::collections::VecDeque;

/// What Windows is told of the BR/EDR pool: so many buffers...
pub(super) const WINDOWS_BUFFERS: u16 = 4;
/// ...of the adapter's length, but at most this (a 3-DH5 packet's payload)
const WINDOWS_LENGTH: u16 = 1021;
/// Windows' share of a pool at most
const SHARE_MAX: u16 = 3;

/// Windows' share of `total` buffers: a quarter, at least one
fn share(total: u16) -> u16 {
    if total < 2 { 0 } else { (total / 4).clamp(1, SHARE_MAX) }
}

#[derive(Debug, Default)]
struct Pool {
    /// Windows' share; None: the adapter has not told its buffers yet
    share: Option<u16>,
    /// Windows' packets at the adapter, by handle
    out: Vec<(u16, u16)>,
    /// Windows' packets that wait for a buffer
    waiting: VecDeque<(u16, Vec<u8>)>,
}

impl Pool {
    fn at_adapter(&self) -> u16 {
        self.out.iter().map(|&(_, n)| n).sum()
    }

    /// The next packet for the adapter, if Windows may have one more there
    fn next(&mut self) -> Option<Vec<u8>> {
        if self.at_adapter() >= self.share.unwrap_or(1) {
            return None;
        }
        let (handle, packet) = self.waiting.pop_front()?;
        match self.out.iter_mut().find(|(h, _)| *h == handle) {
            Some((_, n)) => *n += 1,
            None => self.out.push((handle, 1)),
        }
        Some(packet)
    }

    fn completed(&mut self, handle: u16, count: u16) {
        if let Some((_, n)) = self.out.iter_mut().find(|(h, _)| *h == handle) {
            *n = n.saturating_sub(count);
        }
    }

    fn link_down(&mut self, handle: u16) {
        self.out.retain(|&(h, _)| h != handle);
        self.waiting.retain(|(h, _)| *h != handle);
    }
}

#[derive(Debug, Default)]
pub(super) struct Credits {
    /// BR/EDR, and LE too on an adapter without LE buffers (Intel)
    main: Pool,
    /// The adapter's own LE pool (MediaTek)
    le: Option<Pool>,
    /// The length of the adapter's BR/EDR buffers
    length: Option<u16>,
}

impl Credits {
    /// The adapter's BR/EDR buffers. Returns how many this host is told
    pub(super) fn adapter(&mut self, length: u16, total: u16) -> u16 {
        self.length = Some(length);
        let share = share(total);
        self.main.share = Some(share);
        total - share
    }

    /// The adapter's LE buffers (0: it has none of its own). Returns how
    /// many this host is told. One is enough for Windows: it is told of one
    /// LE buffer
    pub(super) fn adapter_le(&mut self, total: u8) -> u8 {
        let share = u8::from(total >= 2);
        self.le = (total > 0).then(|| Pool { share: Some(share.into()), ..Pool::default() });
        total - share
    }

    /// Length and count of the BR/EDR buffers Windows is told of, once the
    /// adapter's are known
    pub(super) fn for_windows(&self) -> Option<(u16, u16)> {
        Some((self.length?.min(WINDOWS_LENGTH), WINDOWS_BUFFERS))
    }

    fn pool(&mut self, le: bool) -> &mut Pool {
        match &mut self.le {
            Some(pool) if le => pool,
            _ => &mut self.main,
        }
    }

    /// Whether Windows has a buffer for a connection's data at all
    pub(super) fn room(&self, le: bool) -> bool {
        self.le.as_ref().filter(|_| le).unwrap_or(&self.main).share != Some(0)
    }

    /// Windows sent a packet on `handle`: it waits for its turn
    pub(super) fn push(&mut self, le: bool, handle: u16, packet: &[u8]) {
        self.pool(le).waiting.push_back((handle, packet.to_vec()));
    }

    /// The next packet of Windows' for the adapter
    pub(super) fn next(&mut self) -> Option<Vec<u8>> {
        self.main.next().or_else(|| self.le.as_mut()?.next())
    }

    /// The adapter sent `count` packets of a link of Windows'
    pub(super) fn completed(&mut self, handle: u16, count: u16) {
        self.main.completed(handle, count);
        if let Some(le) = &mut self.le {
            le.completed(handle, count);
        }
    }

    /// A link of Windows' ended: the adapter dropped its packets, and so
    /// does this
    pub(super) fn link_down(&mut self, handle: u16) {
        self.main.link_down(handle);
        if let Some(le) = &mut self.le {
            le.link_down(handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends what may go, as the broker does; returns how many went
    fn flush(c: &mut Credits) -> u16 {
        std::iter::from_fn(|| c.next()).count() as u16
    }

    #[test]
    fn windows_never_has_more_than_its_share() {
        for (total, windows) in [(1u16, 0u16), (2, 1), (4, 1), (8, 2), (12, 3), (40, 3)] {
            let mut c = Credits::default();
            let host = c.adapter(1021, total);
            assert_eq!(host + windows, total, "{total}");
            assert_eq!(c.room(false), windows > 0, "{total}");
            // Two links of Windows', many more packets than buffers
            for n in 0..20u16 {
                c.push(false, 0x40 + n % 2, &[n as u8]);
            }
            let mut sent = flush(&mut c);
            assert_eq!(c.main.at_adapter(), windows, "{total}");
            for n in 0..40 {
                c.completed(0x40 + n % 2, 1);
                sent += flush(&mut c);
                assert!(host + c.main.at_adapter() <= total, "{total}");
            }
            assert_eq!(sent, if windows == 0 { 0 } else { 20 }, "{total}");
        }
    }

    #[test]
    fn le_shares_the_pool_or_has_its_own() {
        // Intel: no LE buffers, one pool for both
        let mut c = Credits::default();
        assert_eq!(c.adapter(1021, 8), 6);
        assert_eq!(c.adapter_le(0), 0);
        for _ in 0..3 {
            c.push(false, 1, &[0]);
            c.push(true, 2, &[1]);
        }
        assert_eq!(flush(&mut c), 2);
        c.completed(2, 1);
        assert_eq!(flush(&mut c), 1);
        // MediaTek: a waiting file does not hold up a keyboard's lights
        for (le_total, host, windows) in [(1, 1, 0), (2, 1, 1), (8, 7, 1)] {
            let mut c = Credits::default();
            c.adapter(1021, 8);
            assert_eq!(c.adapter_le(le_total), host);
            assert_eq!(c.room(true), windows > 0);
            for _ in 0..3 {
                c.push(false, 1, &[0]);
                c.push(true, 2, &[1]);
            }
            assert_eq!(flush(&mut c), 2 + windows);
            c.completed(1, 2);
            assert_eq!(flush(&mut c), 1);
        }
    }

    #[test]
    fn a_link_that_ends_gives_its_buffers_back() {
        let mut c = Credits::default();
        c.adapter(1021, 4);
        c.push(false, 1, &[1]);
        c.push(false, 1, &[2]);
        c.push(false, 2, &[3]);
        assert_eq!(c.next(), Some(vec![1]));
        assert_eq!(c.next(), None);
        c.link_down(1);
        assert_eq!(c.next(), Some(vec![3]));
        // A completion that comes late changes nothing
        c.completed(1, 1);
        assert_eq!(c.next(), None);
    }

    #[test]
    fn what_windows_is_told() {
        let mut c = Credits::default();
        assert_eq!(c.for_windows(), None);
        c.adapter(1021, 4);
        assert_eq!(c.for_windows(), Some((1021, 4)));
        c.adapter(2048, 4);
        assert_eq!(c.for_windows(), Some((1021, 4)));
        c.adapter(310, 10);
        assert_eq!(c.for_windows(), Some((310, 4)));
    }
}
