//! A link in the air for tests, here and in the stacks: packets always
//! waiting, reports with the next USB frame, channels that lose a given share
//! of the tries

use super::*;

pub struct Link {
    kernel: Kernel,
    pub(super) used: Used,
    pub(super) start: Instant,
    /// CLK[27:2] now, and at `start`
    pub(super) pair: u32,
    first: u32,
    pub(super) seed: u32,
    pub(super) lose: fn(usize) -> u32,
    /// Reports 1 ms late, in %
    pub(super) late: u32,
    /// Packets after which the link goes on a pair of slots later, in %
    pub(super) strays: u32,
    /// Tries and failed tries as counted
    #[cfg(test)]
    pub(super) counted: (u32, u32),
}

impl Link {
    pub const CENTRAL: [u8; 6] = [0x02, 0x00, 0x5E, 0x1C, 0x35, 0x79];

    /// It hops over `map`, and `lose` gives the share of tries a channel
    /// loses, in %
    pub fn new(map: [u8; 10], lose: fn(usize) -> u32) -> Link {
        let first = 7_654_321;
        Link {
            kernel: Kernel::new(Link::CENTRAL),
            used: Used::new(map),
            start: Instant::now(),
            pair: first,
            first,
            seed: 42,
            lose,
            late: 0,
            strays: 0,
            #[cfg(test)]
            counted: (0, 0),
        }
    }

    pub fn start(&self) -> Instant {
        self.start
    }

    pub(super) fn random(&mut self) -> u32 {
        self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.seed >> 16
    }

    /// When what happens in the air `into` µs from now is reported: 12 ppm
    /// off the PC's clock, 0.4 ms in the controller, then the next 1 ms frame
    fn reported(&self, into: u32) -> Instant {
        let us = f64::from(self.pair - self.first) * PAIR_US * 1.000_012 + f64::from(into) + 400.0;
        self.start + Duration::from_micros(((us + 130.0) / 1000.0).ceil() as u64 * 1000)
    }

    /// The report of a packet done by now
    pub fn report(&self) -> Instant {
        self.reported(0)
    }

    /// The next packet goes out, in as many tries as it takes; when it is
    /// reported
    pub fn packet(&mut self) -> Instant {
        loop {
            let lost = (self.lose)(self.kernel.channel(self.pair & CLOCK_MASK, &self.used));
            self.pair += TRY_PAIRS as u32;
            if self.random() % 100 >= lost {
                break;
            }
        }
        let late = u64::from(self.random() % 100 < self.late);
        let at = self.report() + Duration::from_millis(late);
        self.pair += u32::from(self.random() % 100 < self.strays);
        at
    }

    /// Nothing is sent until `then`
    pub fn idle(&mut self, then: Instant) {
        while self.report() < then {
            self.pair += 1;
        }
    }

    /// Read Clock somewhere in the pair of slots under way: when it is
    /// answered, the way the reports come, and with what
    pub fn clock(&mut self) -> (Instant, u32) {
        let into = self.random() % 1250;
        (self.reported(into), (self.pair << 2) | (into / 313))
    }

    pub fn hop_over(&mut self, map: [u8; 10]) {
        self.used = Used::new(map);
    }

    /// The channels it hops over
    pub fn map(&self) -> [u8; 10] {
        self.used.map
    }
}

/// For the tests of [`AirWatch`]
#[cfg(test)]
impl Link {
    pub(super) fn run(&mut self, watch: &mut AirWatch, packets: usize) {
        for _ in 0..packets {
            let at = self.packet();
            let tries = watch.completed(at, 1, 5);
            self.counted.0 += tries;
            self.counted.1 += tries.saturating_sub(1);
            watch.handed(at, 6);
        }
    }

    pub(super) fn read_clock(&mut self, watch: &mut AirWatch) {
        let (at, clock) = self.clock();
        watch.clock_read(at, clock);
    }

    pub(super) fn watched(&mut self) -> AirWatch {
        let mut watch = AirWatch::new(Link::CENTRAL, self.start, Some(self.used.map), Known::NOTHING);
        self.run(&mut watch, SETTLE as usize - 1);
        assert!(!watch.wants_clock());
        while watch.reads < READS_MOST {
            self.run(&mut watch, 1);
            if watch.wants_clock() {
                self.read_clock(&mut watch);
            }
        }
        watch
    }

    /// `ticks` times the 2.5 s between two looks at the channels
    pub(super) fn ticks(&mut self, watch: &mut AirWatch, ticks: usize) {
        for _ in 0..ticks {
            self.run(watch, 500);
            watch.learn(self.report());
        }
    }

    /// The link takes over a map
    pub(super) fn moves(&mut self, watch: &mut AirWatch, map: [u8; 10]) {
        watch.moved(self.report(), map);
        self.hop_over(map);
    }
}
