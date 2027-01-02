//! Which Bluetooth channels lose packets, worked out from when the
//! controller reports each one sent (Number Of Completed Packets).
//!
//! A 2-DH5 and its answer take 6 slots, 3.75 ms. An RTL8761BU with the next
//! packet at hand sends back to back, so the time between two reports says
//! how many tries the packet took. The piconet clock (Read Clock) and the
//! hop sequence (Core 5.4, Vol 2 Part B 2.6) give the channel of each try.
//!
//! LHDC V5 at 900 or 1000 kbps needs 200 packets a second of the 267 that
//! fit, so it only stands about one failed try in four. A wireless keyboard
//! failed 58 to 66 % of the tries in three spots 3 MHz wide, a mouse 85 % in
//! one that moved now and then, and a Wi-Fi network covers 20 MHz.
//!
//! [`AirWatch::better`] finds a map without such channels. Getting the link
//! to use it is another matter. An RTL8761BU (LMP 0xC761) works out a new map
//! within 40 ms of the host's classification and answers Read AFH Channel Map
//! with it, but tells the headphones only in that moment, and hardly ever
//! with packets waiting. A 1000 kbps stream asked for 48 and then 33 channels
//! ten times and went on over 56 for six minutes. With the media at rest until
//! the controller had sent all it held, and the command only then, 7 of 7 maps
//! came into force; with the command first, 1 of 3; with the rest 1.5 s after
//! it, none of 3. [`AirWatch::moved`] takes the new map as in force, and the
//! tries tell when it is not ([`Next`]).

use std::collections::VecDeque;
use std::f64::consts::TAU;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::afh::{CHANNELS, MIN_CHANNELS, count};

/// Two slots in µs: a central starts to send in even slots only
const PAIR_US: f64 = 1250.0;
/// A 2-DH5 and its answer, in pairs of slots
const TRY_PAIRS: i64 = 3;
/// CLK[27:2] counts pairs of slots
const CLOCK_MASK: u32 = 0x03FF_FFFF;
/// Handed over this long before the report of the packet ahead of it, a
/// packet goes out right behind that one. A later one may find the
/// controller idle, and its wait says nothing about tries.
const READY: Duration = Duration::from_micros(1600);
/// More tries than this is a link that stood still
const MAX_TRIES: i64 = 20;
/// How well the reports must come in whole tries, on average over the last 500
/// or so: 1 when none is off, 0 when they come at just any time. On an
/// RTL8761BU it stayed at 0.5 or more in 40 recordings. In one more, made while
/// the PC was compiling, the reports were read late and it fell to 0.15.
const FITS_LEAST: f32 = 0.35;
const FITS_LAST: f32 = 500.0;
/// Reports until the grid of slots is known: one second
const SETTLE: u32 = 200;
/// Read Clock's answer comes this many pairs of slots after the clock it
/// tells, compared with the packet reports: half a pair for the rounding
/// down, and the USB as good as cancels out. In 22 recordings the first four
/// answers were 0.10 to 0.81 behind on average, in 655 all together 0.45.
const CLOCK_BEHIND: f64 = 0.45;
/// Answers that make a clock, and as many as count
const READS_LEAST: u32 = 4;
const READS_MOST: u32 = 8;
/// Packet reports from one Read Clock to the next
const READ_EVERY: u32 = 40;
/// The clock is checked against this many pairs of slots on each side
const REACH: i64 = 1;
/// Half of what was counted this long ago still counts
const HALF_LIFE_S: f64 = 12.0;

/// Tries on a channel before it is judged (3 s of a busy stream)
const ENOUGH: f32 = 12.0;
/// Tries that the middle channel's share counts for in what a channel is
/// expected to lose. With 6, a few seconds of a link that lost the same on
/// every channel already made some look bad.
const DOUBT: f32 = 20.0;
/// Channels judged before any is left out
const JUDGED_LEAST: usize = 15;
/// What the middle channel lost on most days
const USUAL: f32 = 0.17;
/// A channel leaves when it loses this much more than the mean of the rest
const WORSE: f32 = 0.08;
/// Channels asked for at least. The controller leaves out up to five more by
/// itself, and never goes below the 20 the specification allows.
const KEEP: usize = 22;
/// With 8 channels or more to leave, the controller worked out a new map at
/// once every time; with 3 to 6 it often kept the old one for seconds
const LEAVE_LEAST: usize = 8;
/// A map is worth some 50 ms without media from this share of the tries
/// saved: 5 packets a second
const GAIN_LEAST: f32 = 0.02;
/// The middle channel loses this much only when the whole band is bad: the
/// headphones are far away, or noise covers most of it. Under the second one
/// that is over.
const ALL_OVER: f32 = 0.28;
const OVER: f32 = 0.24;
/// Maps the controller reported last that the link may have moved to
const CANDIDATES: usize = 4;
/// How sure the tries must make a new map, as the logarithm of the odds
const PROOF: f32 = 14.0;
/// By then the tries would have told that the link had not moved. Left as a
/// candidate, the map of before was taken for the one in use after three
/// minutes, in a noisy spell.
const SETTLED: Duration = Duration::from_secs(15);
/// What is left of a try's weight in [`Level`] after the next one: about the
/// last 200 count, 0.8 s
const LATELY: f32 = 0.995;
/// What a channel lost counts half this long after the link left it: at
/// first, and at most. A mouse moved to other channels every minute or so and
/// Wi-Fi came in bursts of 40 s, but a keyboard kept its channels for hours
/// and used them only while somebody typed.
const LASTS_FIRST: Duration = Duration::from_secs(10 * 60);
const LASTS_MOST: Duration = Duration::from_secs(80 * 60);
/// A channel the link leaves again this soon after it came back stays out
/// three times as long
const AGAIN: Duration = Duration::from_secs(90);
/// What all the tries on a channel say of it counts half after this long: a
/// keyboard is on the same channels tomorrow, a mouse is not
const LONG_LASTS: Duration = Duration::from_secs(6 * 60 * 60);
/// Tries on a channel that the average counts for in that: 90 s of use
const LONG_DOUBT: f32 = 1000.0;
/// The order in which channels come back ([`AirWatch::turns`]). In a day's
/// use, 47 of 378 channels brought back failed 40 % of the tries or more
/// within half a minute. What the last visit had told of them, half forgotten
/// after ten minutes, was no better than chance at telling which. With the
/// hours before and the channels beside counted in like this, 3 % of the
/// better half failed and 22 % of the other.
const LONG_WEIGHT: f32 = 2.0;
const NEXT_WEIGHT: f32 = 0.5;
const SECOND_WEIGHT: f32 = 0.3;
/// A stream starts on the map of the last one for this long, and after that on
/// all channels allowed. Those out of it may be free by now, but nothing says
/// so, and the keyboard's are free only until the next key.
const LAST_MAP: Duration = Duration::from_secs(60 * 60);

fn channels(map: &[u8; 10]) -> impl Iterator<Item = usize> + '_ {
    (0..CHANNELS).filter(|&n| bit(map, n))
}

fn bit(map: &[u8; 10], n: usize) -> bool {
    map[n / 8] & (1 << (n % 8)) != 0
}

// ======================================================================
// Hop sequence
// ======================================================================

/// The hop selection kernel in the connection state, for what the central
/// sends (CLK1 = 0). The answer comes on the same channel under AFH.
#[derive(Debug, Clone, Copy)]
struct Kernel {
    a: u32,
    b: u32,
    c: u32,
    d: u32,
    e: u32,
}

/// The channels a link hops over, in the order the kernel numbers them: the
/// even ones, then the odd ones
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Used {
    map: [u8; 10],
    order: [u8; CHANNELS],
    len: usize,
}

impl Used {
    fn new(map: [u8; 10]) -> Used {
        let mut used = Used { map, order: [0; CHANNELS], len: 0 };
        for n in (0..CHANNELS).step_by(2).chain((1..CHANNELS).step_by(2)).filter(|&n| bit(&map, n)) {
            used.order[used.len] = n as u8;
            used.len += 1;
        }
        used
    }
}

/// The 14 exchanges of PERM5: with control bit n set, these two bits of Z
/// trade places, from the last to the first
const EXCHANGES: [(u32, u32); 14] =
    [(0, 1), (2, 3), (1, 2), (3, 4), (0, 4), (1, 3), (0, 2), (3, 4), (1, 4), (0, 3), (2, 4), (1, 3), (0, 3), (1, 2)];

fn permute(mut z: u32, control: u32) -> u32 {
    for (n, (i, j)) in EXCHANGES.iter().enumerate().rev() {
        if (control >> n) & 1 == 1 && ((z >> i) ^ (z >> j)) & 1 == 1 {
            z ^= (1 << i) | (1 << j);
        }
    }
    z
}

impl Kernel {
    /// `central`: its address, most significant byte first
    fn new(central: [u8; 6]) -> Kernel {
        let x = u32::from_be_bytes([central[2] & 0x0F, central[3], central[4], central[5]]);
        let pick = |bits: &[u32]| bits.iter().fold(0, |v, b| (v << 1) | ((x >> b) & 1));
        Kernel {
            a: (x >> 23) & 0x1F,
            b: (x >> 19) & 0x0F,
            c: pick(&[8, 6, 4, 2, 0]),
            d: (x >> 10) & 0x1FF,
            e: pick(&[13, 11, 9, 7, 5, 3, 1]),
        }
    }

    /// The channel of a packet the central starts at `pair` (CLK[27:2])
    fn channel(&self, pair: u32, used: &Used) -> usize {
        let bits = |from: u32, mask: u32| (pair >> from) & mask;
        let z = ((pair + (self.a ^ bits(19, 0x1F))) & 0x1F) ^ self.b;
        let control = ((self.c ^ bits(14, 0x1F)) << 9) | (self.d ^ bits(5, 0x1FF));
        let n = permute(z, control) + self.e + 16 * bits(5, 0x1F_FFFF);
        let hop = (2 * n % 79) as usize;
        match used.len as u32 {
            len if len > 0 && !bit(&used.map, hop) => usize::from(used.order[(n % len) as usize]),
            _ => hop,
        }
    }
}

// ======================================================================
// Slot grid
// ======================================================================

/// Follows the link's pairs of slots by the packet reports. Each one comes
/// with the next USB frame, up to 1 ms late, which still leaves 0.25 ms
/// between one pair and the next.
#[derive(Debug, Clone, Copy)]
struct Slots {
    epoch: Instant,
    /// Where pair 0 is reported, on average, after `epoch`
    phase_us: f64,
    seen: u32,
    /// The first reports as directions on a circle one pair round, added up
    circle: (f64, f64),
    /// Reports in a row off to the same side
    off: i32,
}

impl Slots {
    fn new(epoch: Instant) -> Slots {
        Slots { epoch, phase_us: 0.0, seen: 0, circle: (0.0, 0.0), off: 0 }
    }

    /// Pairs of slots since pair 0
    fn position(&self, t: Instant) -> f64 {
        (t.saturating_duration_since(self.epoch).as_secs_f64() * 1e6 - self.phase_us) / PAIR_US
    }

    /// The pair a report belongs to: `expected` if the packet went out right
    /// behind the one before, or else the nearest.
    ///
    /// A report waits for the next 1 ms USB frame, so it may be 0.4 pairs off
    /// as it is. Rounded each by itself, those that came a little later still
    /// counted as the next pair, and after two to four minutes the whole
    /// count was a pair off. The grid follows the reports slowly: the clocks
    /// of the PC and the link drift apart by some millionths.
    fn pair(&mut self, t: Instant, expected: Option<i64>) -> i64 {
        let x = self.position(t);
        if !self.settled() {
            let (sin, cos) = (x * TAU).sin_cos();
            self.circle = (self.circle.0 + sin, self.circle.1 + cos);
            self.seen += 1;
            if self.settled() {
                self.phase_us += self.circle.0.atan2(self.circle.1) / TAU * PAIR_US;
            }
            return self.position(t).round() as i64;
        }
        let mut pair = expected.unwrap_or(x.round() as i64);
        let mut late = x - pair as f64;
        if late.abs() > 0.5 {
            let side = if late > 0.0 { 1 } else { -1 };
            self.off = if self.off == side { 2 * side } else { side };
            // One is a late report. Two are a link that goes on a pair later:
            // the headphones sent more than their answer.
            if self.off == 2 * side {
                pair += i64::from(side);
                late -= f64::from(side);
                self.off = 0;
            }
        } else {
            self.off = 0;
        }
        self.phase_us += late.clamp(-0.5, 0.5) * PAIR_US / 256.0;
        pair
    }

    fn settled(&self) -> bool {
        self.seen >= SETTLE
    }
}

// ======================================================================
// Channel counts
// ======================================================================

/// Tries and failed tries per channel, older ones counting less
#[derive(Debug, Clone, Copy)]
struct Table {
    tries: [f32; CHANNELS],
    failed: [f32; CHANNELS],
}

impl Table {
    const EMPTY: Table = Table { tries: [0.0; CHANNELS], failed: [0.0; CHANNELS] };

    fn add(&mut self, channel: usize, failed: bool) {
        self.tries[channel] += 1.0;
        self.failed[channel] += f32::from(u8::from(failed));
    }

    fn rate(&self, channel: usize) -> f32 {
        self.failed[channel] / self.tries[channel].max(1.0)
    }

    /// How likely a try on a channel fails, `middle` for one not known
    fn likely(&self, channel: usize, middle: f32) -> f32 {
        ((self.failed[channel] + DOUBT * middle) / (self.tries[channel] + DOUBT)).clamp(0.03, 0.95)
    }

    /// Chi-square of the failed tries against the same rate on every
    /// channel, and its degrees of freedom. With the wrong clock the
    /// channels come out alike.
    fn unevenness(&self) -> (f32, f32) {
        let known = || (0..CHANNELS).filter(|&n| self.tries[n] >= 5.0);
        let (tries, failed) = known().fold((0.0, 0.0), |s, n| (s.0 + self.tries[n], s.1 + self.failed[n]));
        let p = failed / f32::max(tries, 1.0);
        if p <= 0.0 || p >= 1.0 {
            return (0.0, 0.0);
        }
        let sum: f32 =
            known().map(|n| (self.failed[n] - self.tries[n] * p).powi(2) / (self.tries[n] * p * (1.0 - p))).sum();
        (sum, known().count() as f32 - 1.0)
    }
}

/// Failed tries of late, counted and as the channels alone would have it.
/// Interference on the whole band fails tries over any map; without this a
/// quiet second spoke for the map with fewer bad channels, and three times in
/// one stream the link seemed to have moved to it.
#[derive(Debug, Clone, Copy, Default)]
struct Level {
    due: f32,
    failed: f32,
}

impl Level {
    /// How likely a try fails now on a channel that loses `usual`
    fn now(&self, usual: f32) -> f32 {
        let odds = usual / (1.0 - usual) * (self.failed + 4.0) / (self.due + 4.0);
        (odds / (1.0 + odds)).clamp(0.02, 0.97)
    }

    fn add(&mut self, usual: f32, failed: bool) {
        self.due = self.due * LATELY + usual;
        self.failed = self.failed * LATELY + f32::from(u8::from(failed));
    }
}

/// What a channel lost when the link last used it
#[derive(Debug, Clone, Copy, PartialEq)]
struct Seen {
    lost: f32,
    at: Instant,
    /// Half of what sets it apart from the rest still counts after this long
    lasts: Duration,
}

/// All tries on a channel, those of hours ago counting less
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Long {
    tries: f32,
    failed: f32,
}

/// What is known of the channels
#[derive(Debug, Clone, Copy)]
pub struct Known {
    seen: [Option<Seen>; CHANNELS],
    long: [Long; CHANNELS],
    /// `long` has faded up to then
    long_at: Option<Instant>,
    /// The map the link used last, and when
    used: Option<([u8; 10], Instant)>,
}

/// From the last link: whatever sends on a channel does not stop because the
/// headphones connected again. BTstack and its app start over in between.
static LAST: Mutex<Known> = Mutex::new(Known::NOTHING);

impl Known {
    const NOTHING: Known =
        Known { seen: [None; CHANNELS], long: [Long { tries: 0.0, failed: 0.0 }; CHANNELS], long_at: None, used: None };

    pub fn last() -> Known {
        *LAST.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn keep(self) {
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = self;
    }

    /// The share of its tries channel `n` should lose, with `middle` for the
    /// middle one
    fn expects(&self, n: usize, now: Instant, middle: f32) -> f32 {
        self.seen[n].map_or(middle, |seen| {
            let half_lives = now.saturating_duration_since(seen.at).as_secs_f32() / seen.lasts.as_secs_f32();
            middle + (seen.lost - middle) * 0.5f32.powf(half_lives)
        })
    }

    fn fade_long(&mut self, now: Instant) {
        let then = self.long_at.replace(now).unwrap_or(now);
        let k = 0.5f32.powf(now.saturating_duration_since(then).as_secs_f32() / LONG_LASTS.as_secs_f32());
        for long in &mut self.long {
            (long.tries, long.failed) = (long.tries * k, long.failed * k);
        }
    }

    /// How much more of its tries each channel lost over the last hours than
    /// all of them together
    fn long_more(&self) -> [f32; CHANNELS] {
        let (tries, failed) = self.long.iter().fold((0.0, 0.0), |s, l| (s.0 + l.tries, s.1 + l.failed));
        let usual = failed / f32::max(tries, 1.0);
        self.long.map(|l| (l.failed + LONG_DOUBT * usual) / (l.tries + LONG_DOUBT) - usual)
    }

    /// The map for a stream about to start: the last one in use, or after a
    /// while all channels `allowed`, without those that should lose clearly
    /// more than usual
    pub fn map(&self, allowed: &[u8; 10], now: Instant) -> [u8; 10] {
        let used = self
            .used
            .filter(|(_, at)| now.saturating_duration_since(*at) < LAST_MAP)
            .map(|(used, _)| std::array::from_fn(|n| allowed[n] & used[n]))
            // Unless the user has excluded others since then
            .filter(|map| count(map) >= MIN_CHANNELS);
        let mut map: [u8; 10] = used.unwrap_or(*allowed);
        let mut worst: Vec<(f32, usize)> = channels(&map).map(|n| (self.expects(n, now, USUAL), n)).collect();
        worst.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (lost, n) in worst {
            if count(&map) <= KEEP || lost < USUAL + WORSE {
                break;
            }
            map[n / 8] &= !(1 << (n % 8));
        }
        map
    }
}

/// Another map the link may hop over by now
#[derive(Debug, Clone, Copy)]
struct Next {
    used: Used,
    level: Level,
    /// Logarithm of the odds that it does
    evidence: f32,
}

impl Next {
    fn new(used: Used) -> Next {
        Next { used, level: Level::default(), evidence: 0.0 }
    }
}

/// A map that should lose less than the one in use
#[derive(Debug, Clone, PartialEq)]
pub struct Better {
    pub map: [u8; 10],
    /// The share of all tries it should save
    pub gain: f32,
    /// The channels that leave, with the share of tries each loses, and those
    /// that come in
    pub out: Vec<(usize, f32)>,
    pub back: Vec<usize>,
    /// The share the middle channel loses
    pub middle: f32,
}

pub struct AirWatch {
    kernel: Kernel,
    slots: Slots,
    /// When each packet the controller holds was handed to it
    held: VecDeque<Instant>,
    /// The last report and its pair of slots
    last: Option<(Instant, i64)>,
    /// CLK[27:2] at pair 0
    clock: Option<i64>,
    /// The same on average over the answers to Read Clock, and how many
    read: f64,
    reads: u32,
    /// Packet reports so far
    reports: u32,
    /// How well the last ones came in whole tries, and whether that is enough
    /// to go by
    fits: f32,
    tells: bool,
    /// The map the link hops over
    used: Option<Used>,
    level: Level,
    next: Vec<Next>,
    /// One table per place the clock may have, from -REACH to REACH
    tables: Vec<Table>,
    /// The table with the right clock
    found: Option<usize>,
    known: Known,
    /// What was known when the whole band went bad, until that is over
    calm: Option<Known>,
    /// When the link moved, while the map of before still counts
    moved: Option<Instant>,
    /// The tries spoke for the map of before since [`AirWatch::taken_back`]
    /// was last asked
    back: bool,
    /// When a channel the link had left came in again
    came: [Option<Instant>; CHANNELS],
    /// The share of tries the middle channel loses
    middle: f32,
    faded: Instant,
}

impl AirWatch {
    /// `central`: the adapter's address, `map`: what the link hops over as its
    /// stream starts, `known`: what the links before it left behind
    pub fn new(central: [u8; 6], now: Instant, map: Option<[u8; 10]>, known: Known) -> AirWatch {
        AirWatch {
            kernel: Kernel::new(central),
            slots: Slots::new(now),
            held: VecDeque::with_capacity(16),
            last: None,
            clock: None,
            read: 0.0,
            reads: 0,
            reports: 0,
            fits: 1.0,
            tells: true,
            used: map.map(Used::new),
            level: Level::default(),
            next: Vec::with_capacity(CANDIDATES),
            tables: vec![Table::EMPTY; 2 * REACH as usize + 1],
            found: None,
            known,
            calm: None,
            moved: None,
            back: false,
            came: [None; CHANNELS],
            middle: USUAL,
            faded: now,
        }
    }

    /// The stream starts again on the same link. What is known of the
    /// channels stays; after a few seconds without packets the slots have to
    /// be found again.
    pub fn resume(&mut self, now: Instant) {
        self.held.clear();
        if self.last.take().is_none_or(|(then, _)| now.saturating_duration_since(then) > Duration::from_secs(5)) {
            self.slots = Slots::new(now);
            self.clock = None;
            self.reads = 0;
            self.start_over();
        }
    }

    /// The controller holds `count` packets of the link now, the last ones
    /// just handed over
    pub fn handed(&mut self, now: Instant, count: u32) {
        let count = count as usize;
        while self.held.len() > count {
            self.held.pop_front();
        }
        self.held.resize(count, now);
    }

    /// The controller reported `sent` packets and holds `left`. How many
    /// times it sent the packet, 0 if the time does not tell.
    pub fn completed(&mut self, now: Instant, sent: u32, left: u32) -> u32 {
        let entered = self.held.front().copied();
        self.held.drain(..(sent as usize).min(self.held.len()));
        self.handed(now, left);
        let mut tries = 0;
        if let (Some(entered), Some((then, _))) = (entered, self.last)
            && then.saturating_duration_since(entered) >= READY
        {
            let took = (now - then).as_secs_f64() * 1e6 / (TRY_PAIRS as f64 * PAIR_US);
            let fits = if sent == 1 && took >= 0.5 { (took * TAU).cos() as f32 } else { 0.0 };
            self.fits += (fits - self.fits) / FITS_LAST;
            if sent == 1 {
                tries = took.round() as i64;
            }
        }
        if !(1..=MAX_TRIES).contains(&tries) {
            tries = 0;
        }
        let expected = self.last.filter(|_| tries > 0).map(|(_, pair)| pair + TRY_PAIRS * tries);
        let pair = self.slots.pair(now, expected);
        self.last = Some((now, pair));
        self.reports = self.reports.wrapping_add(1);
        let (Some(clock), Some(used)) = (self.clock, self.used) else { return tries as u32 };
        for back in 1..=tries {
            let failed = back > 1;
            let at = clock + pair - TRY_PAIRS * back;
            if let Some(found) = self.found {
                let pair = (at + found as i64 - REACH) as u32 & CLOCK_MASK;
                let long = &mut self.known.long[self.kernel.channel(pair, &used)];
                long.tries += 1.0;
                long.failed += f32::from(u8::from(failed));
                let odds = |used: &Used, level: &mut Level| {
                    let usual = self.tables[found].likely(self.kernel.channel(pair, used), self.middle);
                    let fails = level.now(usual);
                    level.add(usual, failed);
                    if failed { fails } else { 1.0 - fails }
                };
                let old = odds(&used, &mut self.level);
                for next in &mut self.next {
                    let more = (odds(&next.used, &mut next.level) / old).ln();
                    next.evidence = (next.evidence + more).max(0.0);
                }
            }
            for (n, table) in self.tables.iter_mut().enumerate() {
                let pair = (at + n as i64 - REACH) as u32 & CLOCK_MASK;
                table.add(self.kernel.channel(pair, &used), failed);
            }
        }
        if let Some(n) = self.next.iter().position(|next| next.evidence > PROOF) {
            let next = self.next.swap_remove(n);
            tracing::info!("AFH: by its tries the link hops over {} channels", next.used.len);
            self.used = Some(next.used);
            self.level = next.level;
            self.next.clear();
            self.back |= self.moved.take().is_some();
        }
        tries as u32
    }

    /// Whether to send Read Clock now: five times a second until there are
    /// enough answers
    pub fn wants_clock(&self) -> bool {
        self.slots.settled() && self.reads < READS_MOST && self.reports.is_multiple_of(READ_EVERY)
    }

    /// Read Clock's answer: CLK in 312.5 µs ticks
    pub fn clock_read(&mut self, now: Instant, clk: u32) {
        if !self.slots.settled() {
            return;
        }
        let read = f64::from(clk >> 2) - self.slots.position(now) + CLOCK_BEHIND;
        let span = f64::from(CLOCK_MASK) + 1.0;
        let mut off = (read - self.read + span / 2.0).rem_euclid(span) - span / 2.0;
        if self.reads == 0 || off.abs() > 3.0 {
            // The first one, or another clock altogether
            (self.read, self.reads, off) = (read, 0, 0.0);
        }
        self.reads = (self.reads + 1).min(READS_MOST);
        self.read += off / f64::from(self.reads);
        if self.reads < READS_LEAST || self.clock.is_some_and(|clock| (self.read - clock as f64).abs() < 0.7) {
            return;
        }
        if self.clock.is_some() {
            tracing::debug!("AFH: the link's clock moved, the channel counts start over");
        }
        self.clock = Some(self.read.round() as i64);
        self.start_over();
    }

    fn start_over(&mut self) {
        self.tables.fill(Table::EMPTY);
        self.found = self.clock.map(|_| REACH as usize);
    }

    /// The map the controller reports (AFH off: all channels)
    pub fn map_read(&mut self, map: [u8; 10]) {
        match &self.used {
            None => self.used = Some(Used::new(map)),
            Some(used) if used.map == map || self.next.iter().any(|n| n.used.map == map) => {}
            Some(_) => {
                if self.next.len() == CANDIDATES {
                    self.next.remove(0);
                }
                self.next.push(Next::new(Used::new(map)));
            }
        }
    }

    /// The controller took in a new map with nothing to send, and `map` is
    /// what it made of it: the headphones know. Should the tries speak for
    /// the map of before, the link never moved.
    pub fn moved(&mut self, now: Instant, map: [u8; 10]) {
        let old = self.used.as_ref().map_or(map, |used| used.map);
        if old == map && self.used.is_some() {
            return;
        }
        for n in 0..CHANNELS {
            if bit(&old, n) && !bit(&map, n) {
                let again = self.came[n].take().is_some_and(|then| now.saturating_duration_since(then) < AGAIN);
                if let Some(seen) = self.known.seen[n].as_mut().filter(|_| again) {
                    seen.lasts = (seen.lasts * 3).min(LASTS_MOST);
                }
            } else if !bit(&old, n) && bit(&map, n) {
                self.came[n] = Some(now);
                // What it lost before it went out no longer counts
                for t in &mut self.tables {
                    (t.tries[n], t.failed[n]) = (0.0, 0.0);
                }
            }
        }
        self.moved = Some(now);
        self.next.clear();
        self.next.extend(self.used.replace(Used::new(map)).map(Next::new));
        self.level = Level::default();
    }

    /// Whether the tries have shown since the last time that the link was
    /// still on the map of before
    pub fn taken_back(&mut self) -> bool {
        std::mem::take(&mut self.back)
    }

    /// The map in force, once the tries tell
    pub fn map(&self) -> Option<[u8; 10]> {
        self.found.and(self.used.as_ref()).map(|used| used.map)
    }

    fn fade(&mut self, now: Instant) {
        let k = 0.5f64.powf(now.saturating_duration_since(self.faded).as_secs_f64() / HALF_LIFE_S) as f32;
        self.faded = now;
        for t in &mut self.tables {
            t.tries.iter_mut().chain(&mut t.failed).for_each(|v| *v *= k);
        }
    }

    /// The right clock is the one under which the channels differ most. Another
    /// than the one read is taken only when chance cannot explain it.
    fn check_clock(&mut self) {
        let Some(found) = self.found else { return };
        let sums: Vec<(f32, f32)> = self.tables.iter().map(Table::unevenness).collect();
        let best = (0..sums.len()).max_by(|&a, &b| sums[a].0.total_cmp(&sums[b].0)).unwrap_or(found);
        let (sum, free) = sums[best];
        let spread = (2.0 * free).sqrt();
        if best != found && free >= 10.0 && sum > free + 6.0 * spread && sum > sums[found].0 + 4.0 * spread {
            tracing::debug!(
                "AFH: the clock is {:+} pairs of slots off the one read (chi-square {sum:.0}, {:.0} there)",
                best as i64 - REACH,
                sums[found].0
            );
            self.found = Some(best);
        }
    }

    /// Brings what is known of the channels in use up to date; false while
    /// the tries do not tell yet, and for a controller whose reports never do
    pub fn learn(&mut self, now: Instant) -> bool {
        self.fade(now);
        self.known.fade_long(now);
        self.check_clock();
        if self.moved.is_some_and(|then| now.saturating_duration_since(then) >= SETTLED) {
            self.moved = None;
            self.next.clear();
        }
        let tells = self.fits >= FITS_LEAST;
        if tells != self.tells {
            self.tells = tells;
            tracing::info!(
                "AFH: the packet reports {} ({:.2})",
                if tells { "come in whole tries again" } else { "do not tell how many tries each took" },
                self.fits
            );
        }
        if !tells {
            return false;
        }
        let (Some(found), Some(used)) = (self.found, self.used) else { return false };
        let table = &self.tables[found];
        let judged: Vec<usize> = channels(&used.map).filter(|&n| table.tries[n] >= ENOUGH).collect();
        if judged.len() < JUDGED_LEAST {
            return false;
        }
        let mut rates: Vec<f32> = judged.iter().map(|&n| table.rate(n)).collect();
        rates.sort_by(f32::total_cmp);
        self.middle = rates[rates.len() / 2];
        if self.middle >= ALL_OVER {
            self.calm.get_or_insert(self.known);
        } else if self.middle < OVER && self.calm.is_some() {
            self.known = self.known();
            self.calm = None;
        }
        self.known.used = Some((used.map, now));
        for n in judged {
            let mut lasts = self.known.seen[n].map_or(LASTS_FIRST, |seen| seen.lasts);
            if self.came[n].is_some_and(|then| now.saturating_duration_since(then) >= AGAIN) {
                self.came[n] = None;
                lasts = (lasts / 2).max(LASTS_FIRST);
            }
            self.known.seen[n] = Some(Seen { lost: table.likely(n, self.middle), at: now, lasts });
        }
        true
    }

    /// Who comes back first, the least of these first: what each channel
    /// should lose (`lost`), and on top of it what it lost over the last hours
    /// compared with the rest and what the two channels on each side of it
    /// lose more than the middle one. A keyboard's channels lose nothing until
    /// the next key, and interference is wider than a channel.
    ///
    /// Only the order: counted in what a new map should lose, the same doubts
    /// kept the link on bad channels for longer, and more was lost.
    fn turns(&self, lost: &[f32; CHANNELS]) -> [f32; CHANNELS] {
        let long = self.known.long_more();
        let more = |n: Option<usize>| n.and_then(|n| lost.get(n)).map_or(0.0, |lost| lost - self.middle);
        std::array::from_fn(|n| {
            let next = more(n.checked_sub(1)).max(more(Some(n + 1)));
            let second = more(n.checked_sub(2)).max(more(Some(n + 2)));
            lost[n] + LONG_WEIGHT * long[n] + (NEXT_WEIGHT * next).max(SECOND_WEIGHT * second).max(0.0)
        })
    }

    /// A map of the channels `allowed` that should lose clearly less than the
    /// one in use, if there is one. The 8 worst channels leave, and any more
    /// that lose clearly more than the rest. If too few are left, others come
    /// in ([`AirWatch::turns`]). No more than that: once 28 came back
    /// together, the keyboard's among them, and 10 packets were lost before
    /// these had left again.
    ///
    /// The link may still hop over channels not allowed (any more): they leave
    /// first, whatever they lose.
    pub fn better(&self, now: Instant, allowed: &[u8; 10]) -> Option<Better> {
        if !self.tells {
            return None;
        }
        let (table, used) = (&self.tables[self.found?], self.used.as_ref()?.map);
        let lost: [f32; CHANNELS] = std::array::from_fn(|n| {
            if bit(&used, n) { table.likely(n, self.middle) } else { self.known.expects(n, now, self.middle) }
        });
        let mean = |map: &[u8; 10]| channels(map).map(|n| lost[n]).sum::<f32>() / count(map).max(1) as f32;
        let mut map: [u8; 10] = std::array::from_fn(|i| used[i] & allowed[i]);
        let barred = count(&used) - count(&map);
        let mut worst: Vec<usize> = channels(&map).collect();
        worst.sort_by(|&a, &b| lost[b].total_cmp(&lost[a]));
        let mut left = Vec::new();
        for n in worst {
            if barred + left.len() >= LEAVE_LEAST && lost[n] < mean(&map) + WORSE {
                break;
            }
            map[n / 8] &= !(1 << (n % 8));
            left.push(n);
        }
        let turns = self.turns(&lost);
        let mut best: Vec<usize> = channels(allowed).filter(|&n| !bit(&used, n)).collect();
        best.sort_by(|&a, &b| turns[a].total_cmp(&turns[b]));
        for n in best {
            if count(&map) >= KEEP {
                break;
            }
            map[n / 8] |= 1 << (n % 8);
        }
        // Too few without them: the least bad ones stay
        while count(&map) < KEEP && barred + left.len() > LEAVE_LEAST {
            let n = left.pop()?;
            map[n / 8] |= 1 << (n % 8);
        }
        let gain = mean(&used) - mean(&map);
        (count(&map) >= KEEP && gain >= GAIN_LEAST).then(|| Better {
            map,
            gain,
            out: channels(&used).filter(|&n| !bit(&map, n)).map(|n| (n, lost[n])).collect(),
            back: channels(&map).filter(|&n| !bit(&used, n)).collect(),
            middle: self.middle,
        })
    }

    /// Whether the link keeps off every channel `map` leaves out
    pub fn follows(&self, map: &[u8; 10]) -> bool {
        self.used.as_ref().is_some_and(|used| used.map.iter().zip(map).all(|(used, map)| used & !map == 0))
    }

    /// Whether the tries show the link on channels that are not `allowed`
    pub fn strays(&self, allowed: &[u8; 10]) -> bool {
        self.map().is_some() && !self.follows(allowed)
    }

    /// What is worth keeping: without what the channels lost while the whole
    /// band was bad. From another room some fail nearly always and others
    /// hardly ever, and back at the desk none of that holds. Three and a half
    /// minutes away had once put down 30 channels as bad, for up to 80 minutes.
    /// When noise came to six of the 22 left, the link had nowhere to go.
    pub fn known(&self) -> Known {
        self.calm.unwrap_or(self.known)
    }

    /// "0:17 1:20 10:47": the share of tries each channel lost, in %
    pub fn rates(&self) -> Option<String> {
        let table = &self.tables[self.found?];
        let known = (0..CHANNELS).filter(|&n| table.tries[n] >= ENOUGH);
        Some(known.map(|n| format!("{n}:{:.0}", 100.0 * table.rate(n))).collect::<Vec<_>>().join(" "))
    }
}

#[cfg(any(test, feature = "simulated-link"))]
pub mod simulated;

#[cfg(test)]
mod tests {
    use super::simulated::Link;
    use super::*;

    const ALL: [u8; 10] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];

    fn map_of(channels: impl IntoIterator<Item = usize>) -> [u8; 10] {
        channels.into_iter().fold([0; 10], |mut m, n| {
            m[n / 8] |= 1 << (n % 8);
            m
        })
    }

    /// Core 5.4, Vol 2 Part G, "Hop sequence {k} for Connection state":
    /// what the central sends, from CLK 0x10
    #[test]
    fn hops_as_the_sample_data() {
        let a = Kernel::new([0, 0, 0x2A, 0x96, 0xEF, 0x25]);
        let b = Kernel::new([0, 0, 0x65, 0x87, 0xCB, 0xA9]);
        let cases: [(&Kernel, [u8; 10], &[usize]); 6] = [
            (&a, ALL, &[55, 19, 23, 53, 57, 21, 25, 27, 31, 74, 78, 29, 33, 76, 1, 35, 39, 3, 7, 37]),
            (&b, ALL, &[20, 53, 55, 6, 8, 57, 59, 10, 12, 69, 71, 22, 24, 73, 75, 26, 28, 45, 47, 77]),
            (&a, map_of(22..79), &[55, 50, 23, 53, 57, 52, 25, 27, 31, 74, 78, 29, 33, 76, 32, 35, 39, 34, 38, 37]),
            (&b, map_of(22..79), &[29, 53, 55, 72, 74, 57, 59, 76, 78, 69, 71, 22, 24, 73, 75, 26, 28, 45, 47, 77]),
            (
                &a,
                map_of((0..79).step_by(2)),
                &[52, 16, 20, 50, 54, 18, 22, 24, 28, 74, 78, 26, 30, 76, 78, 32, 36, 0, 4, 34],
            ),
            (
                &b,
                map_of((1..79).step_by(2)),
                &[23, 53, 55, 9, 11, 57, 59, 13, 15, 69, 71, 25, 27, 73, 75, 29, 31, 45, 47, 77],
            ),
        ];
        for (kernel, map, expected) in cases {
            let used = Used::new(map);
            let hops: Vec<usize> = (4..).take(expected.len()).map(|pair| kernel.channel(pair, &used)).collect();
            assert_eq!(hops, expected);
        }
    }

    fn without_11() -> [u8; 10] {
        map_of((0..49).chain(72..79))
    }

    #[test]
    fn counts_the_tries_of_each_packet() {
        let mut link = Link::new(ALL, |_| 25);
        let mut watch = link.watched();
        link.run(&mut watch, 4000);
        let (tries, failed) = link.counted;
        let share = f64::from(failed) / f64::from(tries);
        assert!((0.23..0.27).contains(&share), "{share}");
        // Every packet but the first two: what was held before is not known
        assert_eq!(tries - failed, watch.reports - 2);
    }

    #[test]
    fn a_packet_that_came_late_counts_no_tries() {
        let now = Instant::now();
        let mut watch = AirWatch::new(Link::CENTRAL, now, Some(ALL), Known::NOTHING);
        let ms = |n| now + Duration::from_millis(n);
        watch.handed(ms(0), 1);
        assert_eq!(watch.completed(ms(4), 1, 0), 0);
        // Handed over after the last report: the controller was idle
        watch.handed(ms(10), 1);
        assert_eq!(watch.completed(ms(18), 1, 0), 0);
        // Two at once: the second waited for the first
        watch.handed(ms(20), 2);
        assert_eq!(watch.completed(ms(24), 1, 1), 0);
        assert_eq!(watch.completed(ms(31), 1, 0), 2);
    }

    const NARROW: [usize; 5] = [10, 30, 39, 40, 41];

    fn narrow(n: usize) -> u32 {
        if NARROW.contains(&n) { 60 } else { 17 }
    }

    #[test]
    fn leaves_the_channels_that_lose_more() {
        let mut link = Link::new(without_11(), narrow);
        let mut watch = link.watched();
        link.ticks(&mut watch, 12);
        let better = watch.better(link.report(), &without_11()).unwrap();
        // With three more, so that the link takes the map over
        assert!(NARROW.iter().all(|&n| !bit(&better.map, n)));
        assert_eq!(count(&better.map), 56 - LEAVE_LEAST);
        assert_eq!((better.out.len(), better.back.len()), (LEAVE_LEAST, 0));
        assert!((0.03..0.06).contains(&better.gain), "{}", better.gain);
        assert!((0.12..0.22).contains(&better.middle), "{}", better.middle);
        assert!(watch.rates().unwrap().starts_with("0:"));
        assert!(!watch.follows(&better.map));

        // Off them nothing is left to gain
        link.moves(&mut watch, better.map);
        assert!(watch.follows(&better.map));
        for _ in 0..20 {
            link.ticks(&mut watch, 1);
            assert_eq!(watch.better(link.report(), &without_11()), None);
        }
        // The next link starts on that map, for an hour
        let known = watch.known();
        assert_eq!(known.map(&without_11(), link.report() + Duration::from_secs(3500)), better.map);
        // After that on all of them
        assert_eq!(known.map(&without_11(), link.report() + Duration::from_secs(9000)), without_11());
    }

    /// The user excludes Wi-Fi channel 11, and the link does not move
    #[test]
    fn channels_not_allowed_never_stay_in_a_map() {
        // Those of the Wi-Fi network lose no more than others do
        let mut link = Link::new(ALL, |n| if n < 12 { 60 } else { 15 });
        let mut watch = link.watched();
        link.ticks(&mut watch, 12);
        assert!(watch.strays(&without_11()) && !watch.strays(&ALL));
        let better = watch.better(link.report(), &without_11()).unwrap();
        assert!(better.map.iter().zip(&without_11()).all(|(map, allowed)| map & !allowed == 0));
        assert!((49..72).all(|n| better.out.iter().any(|&(out, _)| out == n)));
        assert!(count(&better.map) >= KEEP);
        link.moves(&mut watch, better.map);
        assert!(!watch.strays(&without_11()));

        // Nothing is said of a link whose tries do not tell yet
        let watch = AirWatch::new(Link::CENTRAL, link.start, Some(ALL), Known::NOTHING);
        assert!(!watch.strays(&without_11()));
    }

    #[test]
    fn the_tries_tell_which_map_is_in_force() {
        let mut link = Link::new(without_11(), narrow);
        let mut watch = link.watched();
        link.ticks(&mut watch, 12);
        // The controller reports the new map, the link stays on the old one
        let map = watch.better(link.report(), &without_11()).unwrap().map;
        watch.map_read(map);
        for _ in 0..20 {
            link.ticks(&mut watch, 1);
            assert_eq!(watch.map(), Some(without_11()));
        }
        // Then it moves
        link.used = Used::new(map);
        link.run(&mut watch, 1200);
        assert_eq!(watch.map(), Some(map));
        assert!(watch.follows(&map) && watch.next.is_empty());
        // A report of the old map changes nothing either
        watch.map_read(without_11());
        link.run(&mut watch, 3000);
        assert_eq!(watch.map(), Some(map));
    }

    /// The same channels as [`narrow`], with the whole band quiet or noisy
    fn quiet(n: usize) -> u32 {
        if NARROW.contains(&n) { 24 } else { 5 }
    }

    fn noisy(n: usize) -> u32 {
        if NARROW.contains(&n) { 77 } else { 34 }
    }

    #[test]
    fn a_quiet_or_noisy_spell_is_no_change_of_map() {
        let mut link = Link::new(without_11(), narrow);
        let mut watch = link.watched();
        link.ticks(&mut watch, 12);
        let map = watch.better(link.report(), &without_11()).unwrap().map;
        watch.map_read(map);
        for lose in [quiet, noisy, narrow, noisy, quiet, narrow, quiet, noisy] {
            link.lose = lose;
            for _ in 0..4 {
                link.ticks(&mut watch, 1);
                assert_eq!(watch.map(), Some(without_11()));
            }
        }
    }

    #[test]
    fn a_map_the_link_never_moved_to_is_given_up() {
        let mut link = Link::new(without_11(), narrow);
        let mut watch = link.watched();
        link.ticks(&mut watch, 12);
        let map = watch.better(link.report(), &without_11()).unwrap().map;
        watch.moved(link.report(), map);
        assert!(watch.follows(&map) && !watch.taken_back());
        link.run(&mut watch, 1000);
        assert_eq!(watch.map(), Some(without_11()));
        assert!(watch.taken_back() && !watch.taken_back());

        // The second time it does
        link.ticks(&mut watch, 8);
        link.moves(&mut watch, map);
        for _ in 0..12 {
            link.ticks(&mut watch, 1);
            assert_eq!(watch.map(), Some(map));
        }
        assert!(!watch.taken_back());
    }

    #[test]
    fn a_controller_that_reports_when_it_likes_is_left_alone() {
        // Two packets at a time, or each some odd time after the one before
        for together in [true, false] {
            let mut link = Link::new(without_11(), narrow);
            let mut watch = link.watched();
            link.ticks(&mut watch, 12);
            assert!(watch.better(link.report(), &without_11()).is_some());
            let mut at = link.report();
            for _ in 0..1500 {
                at += Duration::from_micros(if together { 7500 } else { 3000 + u64::from(link.random() % 6000) });
                let sent = if together { 2 } else { 1 };
                watch.completed(at, sent, 6 - sent);
                watch.handed(at, 6);
            }
            assert!(!watch.learn(at), "{}", watch.fits);
            assert_eq!(watch.better(at, &without_11()), None);
        }
    }

    #[test]
    fn the_map_of_before_is_forgotten() {
        let mut link = Link::new(without_11(), narrow);
        let mut watch = link.watched();
        link.ticks(&mut watch, 12);
        let map = watch.better(link.report(), &without_11()).unwrap().map;
        link.moves(&mut watch, map);
        link.ticks(&mut watch, 4);
        assert_eq!(watch.next.len(), 1);
        link.ticks(&mut watch, 4);
        assert!(watch.next.is_empty());
        assert_eq!(watch.map(), Some(map));
    }

    #[test]
    fn leaves_an_even_link_alone() {
        for lose in [(|_| 8) as fn(usize) -> u32, |_| 35] {
            let mut link = Link::new(without_11(), lose);
            let mut watch = link.watched();
            for _ in 0..12 {
                link.ticks(&mut watch, 1);
                assert_eq!(watch.better(link.report(), &without_11()), None);
            }
        }
    }

    #[test]
    fn keeps_enough_channels() {
        let mut link = Link::new(ALL, |n| if n < 65 { 60 } else { 10 });
        let mut watch = link.watched();
        link.ticks(&mut watch, 8);
        let better = watch.better(link.report(), &ALL).unwrap();
        assert_eq!(count(&better.map), KEEP);
        assert!((65..CHANNELS).all(|n| bit(&better.map, n)));
    }

    /// A busy network on Wi-Fi channel 11
    fn wifi_11(n: usize) -> u32 {
        if (49..72).contains(&n) { 45 } else { 15 }
    }

    #[test]
    fn finds_a_wifi_network_nobody_told_of() {
        let mut link = Link::new(ALL, wifi_11);
        let mut watch = link.watched();
        let mut maps = 0;
        for _ in 0..16 {
            link.ticks(&mut watch, 2);
            if let Some(better) = watch.better(link.report(), &ALL) {
                link.moves(&mut watch, better.map);
                maps += 1;
            }
        }
        // Each one left costs 0.5 % of the tries, so a few are not worth a
        // change
        let left = (49..72).filter(|&n| bit(&link.used.map, n)).count();
        assert!(left <= 4, "{left} left: {:02X?}", link.used.map);
        assert!(count(&link.used.map) >= KEEP);
        assert!((1..=4).contains(&maps), "{maps}");
    }

    /// The mouse of [`narrow`] on other channels
    fn elsewhere(n: usize) -> u32 {
        if (60..66).contains(&n) { 85 } else { 17 }
    }

    #[test]
    fn follows_what_moves() {
        let mut link = Link::new(ALL, narrow);
        let mut watch = link.watched();
        link.ticks(&mut watch, 12);
        // Down to 24 channels, with the bad ones among those left out
        let map = map_of((0..18).map(|n| 3 * n + 1).filter(|n| !NARROW.contains(n)).chain(56..66));
        let few = count(&map);
        link.moves(&mut watch, map);
        link.ticks(&mut watch, 6);
        assert_eq!(watch.better(link.report(), &ALL), None);

        link.lose = elsewhere;
        link.ticks(&mut watch, 4);
        let better = watch.better(link.report(), &ALL).unwrap();
        assert!((60..66).all(|n| !bit(&better.map, n)));
        // As many come in as it takes, and none of those known to be bad
        assert_eq!(better.back.len(), KEEP + better.out.len() - few);
        assert!(better.back.iter().all(|n| !NARROW.contains(n)), "{:?}", better.back);
    }

    /// The headphones in another room
    fn far(n: usize) -> u32 {
        if (7..30).contains(&n) { 85 } else { 45 }
    }

    #[test]
    fn what_the_channels_lost_far_away_is_forgotten_on_return() {
        let mut link = Link::new(ALL, |_| 17);
        let mut watch = link.watched();
        link.ticks(&mut watch, 12);
        link.lose = far;
        link.ticks(&mut watch, 12);
        // It leaves the worst of them all the same
        let better = watch.better(link.report(), &ALL).unwrap();
        assert!((7..30).all(|n| !bit(&better.map, n)));
        link.moves(&mut watch, better.map);
        link.ticks(&mut watch, 12);
        let lost = |known: Known, link: &Link| known.expects(20, link.report(), 0.17);
        assert!(lost(watch.known, &link) > 0.6);
        // A link that ends out there leaves nothing of it to the next one
        assert!(lost(watch.known(), &link) < 0.45);
        link.lose = |_| 17;
        link.ticks(&mut watch, 24);
        assert!(watch.calm.is_none());
        assert!(lost(watch.known, &link) < 0.45);
    }

    /// Noise on a part of the band is no such spell: what it takes stays known
    #[test]
    fn noise_on_a_few_channels_is_remembered() {
        let mut link = Link::new(ALL, |_| 17);
        let mut watch = link.watched();
        link.ticks(&mut watch, 12);
        link.lose = elsewhere;
        link.ticks(&mut watch, 12);
        assert!(watch.calm.is_none());
        assert!(watch.known().expects(62, link.report(), 0.17) > 0.5);
    }

    #[test]
    fn a_channel_that_fails_again_stays_out_longer() {
        let mut link = Link::new(ALL, |_| 17);
        let mut watch = link.watched();
        let without = map_of((0..CHANNELS).filter(|&n| n != 20));
        let seen = |watch: &AirWatch| watch.known.seen[20].unwrap();
        watch.known.seen[20] = Some(Seen { lost: 0.6, at: link.report(), lasts: LASTS_FIRST });
        link.moves(&mut watch, without);
        assert_eq!(seen(&watch).lasts, LASTS_FIRST);
        for lasts in [30, 80, 80] {
            link.moves(&mut watch, ALL);
            link.run(&mut watch, 1000);
            link.moves(&mut watch, without);
            assert_eq!(seen(&watch).lasts, Duration::from_secs(lasts * 60));
        }
    }

    #[test]
    fn what_a_channel_lost_fades() {
        let now = Instant::now();
        let mut known = Known::NOTHING;
        known.seen[40] = Some(Seen { lost: 0.57, at: now, lasts: LASTS_FIRST });
        let after = |half_lives: u32| known.expects(40, now + LASTS_FIRST * half_lives, 0.17);
        assert!((after(0) - 0.57).abs() < 0.001);
        assert!((after(1) - 0.37).abs() < 0.001);
        assert!((after(2) - 0.27).abs() < 0.001);
        assert_eq!(known.expects(41, now, 0.17), 0.17);
        // Better than the rest when these get worse
        assert!(known.expects(40, now, 0.8) < 0.8);
    }

    /// A link over 22 channels, eight of which lose half their tries from now
    /// on, and what it would bring in
    fn brought_back(known: Known, lose: fn(usize) -> u32) -> Vec<usize> {
        let used = map_of(0..22);
        let mut link = Link::new(used, lose);
        let mut watch = AirWatch::new(Link::CENTRAL, link.start, Some(used), known);
        link.run(&mut watch, 400);
        for _ in 0..READS_LEAST {
            link.read_clock(&mut watch);
        }
        link.ticks(&mut watch, 6);
        watch.better(link.report(), &ALL).expect("eight channels lose half their tries").back
    }

    #[test]
    fn a_channel_that_was_often_bad_comes_back_last() {
        let lose = |n: usize| if (2..10).contains(&n) { 50 } else { 12 };
        // Nothing known: the first ones
        assert_eq!(brought_back(Known::NOTHING, lose), (22..30).collect::<Vec<_>>());
        // Over the last hours three of them lost twice what others do
        let mut known = Known::NOTHING;
        for (n, long) in known.long.iter_mut().enumerate() {
            let bad = (24..27).contains(&n);
            *long = Long { tries: 5000.0, failed: if bad { 1800.0 } else { 900.0 } };
        }
        let back = brought_back(known, lose);
        assert_eq!(back.len(), 8);
        assert!(!back.iter().any(|n| (24..27).contains(n)), "{back:?}");
    }

    #[test]
    fn the_channels_beside_a_bad_one_wait() {
        // 14 to 21 lose half their tries, and 22 and 23 are next to them
        let back = brought_back(Known::NOTHING, |n| if (14..22).contains(&n) { 50 } else { 12 });
        assert_eq!(back, (24..32).collect::<Vec<_>>());
    }

    #[test]
    fn the_hours_before_fade() {
        let now = Instant::now();
        let mut known = Known::NOTHING;
        known.long[30] = Long { tries: 8000.0, failed: 4000.0 };
        known.long[50] = Long { tries: 8000.0, failed: 1200.0 };
        known.long_at = Some(now);
        let more = known.long_more();
        assert!(more[30] > 0.1 && more[50] < -0.1 && more[70] == 0.0, "{} {} {}", more[30], more[50], more[70]);
        known.fade_long(now + LONG_LASTS);
        assert!((known.long[30].tries - 4000.0).abs() < 1.0 && (known.long[30].failed - 2000.0).abs() < 1.0);
    }

    #[test]
    fn the_next_link_starts_without_the_bad_channels() {
        let now = Instant::now();
        let mut known = Known::NOTHING;
        known.seen[40] = Some(Seen { lost: 0.6, at: now, lasts: LASTS_FIRST });
        known.seen[10] = Some(Seen { lost: 0.2, at: now, lasts: LASTS_FIRST });
        known.keep();
        assert_eq!(Known::last().map(&ALL, now), map_of((0..79).filter(|&n| n != 40)));
        assert_eq!(Known::last().map(&ALL, now + Duration::from_secs(3600)), ALL);

        // The controller may have cut the last map down to 20
        let used = |map| Known { used: Some((map, now)), ..Known::NOTHING }.map(&ALL, now);
        assert_eq!(used(map_of(0..20)), map_of(0..20));
        assert_eq!(used(map_of(0..19)), ALL);

        // The worst ones first, and enough channels in any case
        for (n, seen) in known.seen.iter_mut().enumerate() {
            let lost = if n < 60 { 0.5 } else { 0.4 };
            *seen = Some(Seen { lost, at: now, lasts: LASTS_FIRST });
        }
        let map = known.map(&ALL, now);
        assert_eq!(count(&map), KEEP);
        assert!((60..CHANNELS).all(|n| bit(&map, n)));
    }

    #[test]
    fn a_new_clock_starts_the_counts_over() {
        let mut link = Link::new(ALL, |n| if n == 40 { 70 } else { 10 });
        let mut watch = link.watched();
        link.run(&mut watch, 500);
        let counted = |watch: &AirWatch| watch.tables[0].tries.iter().sum::<f32>() > 0.0;
        // One answer that took long, then the clock of another link
        watch.clock_read(link.report(), (link.pair + 2) << 2);
        assert!(counted(&watch));
        for _ in 1..READS_LEAST {
            watch.clock_read(link.report(), (link.pair + 4000) << 2);
            assert!(counted(&watch));
        }
        watch.clock_read(link.report(), (link.pair + 4000) << 2);
        assert!(!counted(&watch));
    }

    /// Mean share of the tries lost on the narrow channels and on the others
    fn told_apart(watch: &AirWatch) -> (f32, f32) {
        let table = watch.tables[watch.found.unwrap()];
        let mean = |narrow: bool| {
            let n: Vec<f32> =
                channels(&without_11()).filter(|n| NARROW.contains(n) == narrow).map(|n| table.rate(n)).collect();
            n.iter().sum::<f32>() / n.len() as f32
        };
        (mean(true), mean(false))
    }

    #[test]
    fn the_first_answers_give_the_clock() {
        // Whatever part of a pair of slots the link starts in
        for seed in 0..40 {
            let mut link = Link::new(without_11(), narrow);
            link.seed = seed * 7919;
            link.start += Duration::from_micros(u64::from(seed) * 31);
            let mut watch = link.watched();
            link.ticks(&mut watch, 3);
            let (narrow, others) = told_apart(&watch);
            assert!(narrow > 0.45 && others < 0.22 && watch.found == Some(REACH as usize), "{seed}: {narrow} {others}");
        }
    }

    #[test]
    fn late_reports_and_long_answers_do_not_throw_the_count_off() {
        let mut link = Link::new(without_11(), narrow);
        (link.late, link.strays) = (5, 2);
        let mut watch = link.watched();
        for _ in 0..150 {
            link.ticks(&mut watch, 1);
            link.read_clock(&mut watch);
        }
        let (narrow, others) = told_apart(&watch);
        assert!(narrow > 0.42 && others < 0.24, "{narrow} {others}");
        assert_eq!(watch.found, Some(REACH as usize));
    }
}
