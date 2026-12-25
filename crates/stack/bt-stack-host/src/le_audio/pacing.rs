//! When the next round of a broadcast may be given to the controller: once
//! every one of its streams has room, so that they stay on the same SDU.

/// A broadcast that is up
struct Big {
    handle: u8,
    /// Its streams, and how many SDUs of each the controller holds
    bis: Vec<(u16, u32)>,
    asked: bool,
}

#[derive(Default)]
pub struct Pacing {
    /// SDUs of a stream the controller may hold
    depth: u32,
    bigs: Vec<Big>,
}

impl Pacing {
    pub fn set_depth(&mut self, depth: u8) {
        self.depth = depth.into();
    }

    pub fn up(&mut self, handle: u8, bis: &[u16]) {
        self.down(handle);
        self.bigs.push(Big { handle, bis: bis.iter().map(|&h| (h, 0)).collect(), asked: false });
    }

    pub fn down(&mut self, handle: u8) {
        self.bigs.retain(|b| b.handle != handle);
    }

    /// [`Pacing::take_room`] gives this broadcast once it has room
    pub fn ask(&mut self, handle: u8) {
        for b in self.bigs.iter_mut().filter(|b| b.handle == handle) {
            b.asked = true;
        }
    }

    fn held(&mut self, stream: u16) -> Option<&mut u32> {
        self.bigs.iter_mut().flat_map(|b| &mut b.bis).find(|b| b.0 == stream).map(|b| &mut b.1)
    }

    pub fn sent(&mut self, stream: u16) {
        if let Some(n) = self.held(stream) {
            *n += 1;
        }
    }

    pub fn completed(&mut self, stream: u16, sdus: u16) {
        if let Some(n) = self.held(stream) {
            *n = n.saturating_sub(sdus.into());
        }
    }

    /// A broadcast that was asked for and has room, and how many streams it
    /// has
    pub fn take_room(&mut self) -> Option<(u8, usize)> {
        let depth = self.depth;
        let b = self.bigs.iter_mut().find(|b| b.asked && b.bis.iter().all(|s| s.1 < depth))?;
        b.asked = false;
        Some((b.handle, b.bis.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_round_waits_for_the_slowest_stream() {
        let mut p = Pacing::default();
        p.set_depth(2);
        p.up(0, &[0x10, 0x11]);
        p.up(1, &[0x20]);
        assert_eq!(p.take_room(), None, "not asked");
        p.ask(0);
        assert_eq!(p.take_room(), Some((0, 2)));
        assert_eq!(p.take_room(), None, "once");
        for _ in 0..2 {
            p.sent(0x10);
            p.sent(0x11);
        }
        p.ask(0);
        p.ask(1);
        assert_eq!(p.take_room(), Some((1, 1)));
        p.completed(0x10, 2);
        assert_eq!(p.take_room(), None);
        p.completed(0x11, 1);
        assert_eq!(p.take_room(), Some((0, 2)));
        // More than was sent, and streams nobody knows
        p.completed(0x11, 9);
        p.completed(0x99, 1);
        p.sent(0x99);
        // Up again: counted afresh
        p.sent(0x20);
        p.sent(0x20);
        p.up(1, &[0x20]);
        p.ask(1);
        assert_eq!(p.take_room(), Some((1, 1)));
        p.down(1);
        p.ask(1);
        assert_eq!(p.take_room(), None);
    }
}
