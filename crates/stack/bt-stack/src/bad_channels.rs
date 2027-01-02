//! Takes a running stream off the channels that lose packets. Which ones
//! those are, [`bt_config::air`] finds out; this is what it takes to get the
//! link off them. The same as bt-host's `bad_channels.rs`, which has the
//! measurements: an RTL8761BU tells the headphones about a new map only in
//! the moment it takes the map in, and only with nothing to send. So the
//! media rests, the controller sends the packets it holds, gets the host
//! classification and some 20 ms more, and the media goes on.
//!
//! No I/O and no clock: the thread tells what happens on the stream's link
//! and does what [`BadChannels::next_step`] gives.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bt_config::afh::count;
use bt_config::air::{AirWatch, Known};
use bt_proto::BdAddr;

/// How long the controller is free before it gets the map, and after it
const STILL: Duration = Duration::from_millis(5);
const TELL: Duration = Duration::from_millis(15);
/// From the controller's answer to the question what it made of the map
const READ: Duration = Duration::from_millis(1);
/// The media goes on after this long in any case
const REST_MOST: Duration = Duration::from_millis(150);
/// An answer that takes longer does not come
const ANSWER_MOST: Duration = Duration::from_secs(1);
/// What a packet waits in a busy controller for each one ahead of it
const HELD_PACKET: Duration = Duration::from_millis(4);
/// The least time from one rest to the next. Twice as long each time the link
/// did not move, up to 80 s.
const AGAIN: Duration = Duration::from_secs(10);
/// How often the channels are looked at
const TICK: Duration = Duration::from_millis(2500);
/// Every channel usable; bit 79 is reserved
pub const ALL_CHANNELS: [u8; 10] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];

/// What the thread does for it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Do {
    /// Set AFH Host Channel Classification: [`BadChannels::answered`]
    Tell([u8; 10]),
    /// Read AFH Channel Map: [`BadChannels::map_reported`]
    ReadChannels,
    /// Read Clock: [`BadChannels::clock_read`]
    ReadClock,
}

/// The stream's link now
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    /// Packets the controller holds
    pub held: u32,
    /// This side is the central, whose channels count
    pub central: bool,
    pub plays: bool,
}

/// What the user's policy makes of the channels
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// None: it found nothing to avoid
    pub map: Option<[u8; 10]>,
    /// The controller is to decide alone
    pub off: bool,
}

#[derive(Debug, Clone, Copy)]
struct Asked {
    map: [u8; 10],
    since: Instant,
    step: Step,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The controller sends what it holds
    Drains,
    /// It holds nothing
    Still,
    /// It has the map
    Told,
    /// What it made of the map is read
    Read,
    /// It tells the headphones
    Tells,
}

#[derive(Default)]
pub struct BadChannels {
    /// The stream is one that has to get off bad channels, on a controller
    /// known to let it
    leaves: bool,
    /// None: not known yet
    policy: Option<Policy>,
    /// The device the stream goes to, while its link is up
    device: Option<BdAddr>,
    /// The map the controller last reported of it
    read: Option<[u8; 10]>,
    /// What its channels lose
    air: Option<AirWatch>,
    /// Packets completed on the link so far
    completed: u64,
    /// What the controller was told last, when it is not the policy's map:
    /// channels that lose packets are left out too
    told: Option<[u8; 10]>,
    /// The map the running stream moves to
    asked: Option<Asked>,
    /// The one it moved to last, until the tries have had time to object
    moved: Option<[u8; 10]>,
    /// No new map before that
    after: Option<Instant>,
    /// Maps in a row that did not come into force
    failed: u32,
    /// The media rests until then
    rests: Option<Instant>,
    /// Packets the controller held when it began to rest, until it holds as
    /// many again
    held_before: Option<u32>,
    /// The next step towards the map asked for
    timer: Option<Instant>,
    tick: Option<Instant>,
    ticks: u32,
    out: VecDeque<Do>,
}

/// How long after a map that did not come into force the next one is tried
fn wait_after(failed: u32) -> Duration {
    AGAIN * (1 << failed.min(3))
}

/// `map` has none but the channels `allowed`
fn within(map: &[u8; 10], allowed: &[u8; 10]) -> bool {
    map.iter().zip(allowed).all(|(map, allowed)| map & !allowed == 0)
}

impl BadChannels {
    pub fn next_step(&mut self) -> Option<Do> {
        self.out.pop_front()
    }

    pub fn device(&self) -> Option<BdAddr> {
        self.device
    }

    pub fn rests(&self, now: Instant) -> bool {
        self.rests.is_some_and(|until| now < until)
    }

    /// How much longer than usual a packet may wait in the queue: the
    /// controller, which held some packets before the rest, now holds `held`.
    /// It still reaches the headphones no later than others do.
    pub fn spared_wait(&mut self, held: u32) -> Duration {
        let Some(before) = self.held_before else { return Duration::ZERO };
        if self.rests.is_none() && held >= before {
            self.held_before = None;
        }
        HELD_PACKET * before.saturating_sub(held)
    }

    /// The map the controller was told, when channels are left out beside the
    /// policy's
    pub fn told(&self) -> Option<[u8; 10]> {
        self.told
    }

    /// The map the tries show the link on
    pub fn map(&self) -> Option<[u8; 10]> {
        self.air.as_ref().and_then(AirWatch::map)
    }

    /// Whether the next streams get off bad channels
    pub fn set_leaves(&mut self, now: Instant, on: bool) {
        self.leaves = on;
        self.watch(now);
    }

    fn watch(&mut self, now: Instant) {
        if self.leaves || self.told.is_some() || self.asked.is_some() {
            self.tick.get_or_insert(now + TICK);
        }
    }

    fn policy_map(&self) -> Option<[u8; 10]> {
        self.policy.and_then(|p| p.map)
    }

    /// The channels to choose from: those the user's policy leaves, all 79 if
    /// it found nothing to avoid
    fn allowed(&self) -> Option<[u8; 10]> {
        let policy = self.policy.filter(|p| self.leaves && !p.off)?;
        Some(policy.map.unwrap_or(ALL_CHANNELS))
    }

    /// The controller is told what the policy leaves. While the stream plays
    /// that waits for a rest: between two packets the link would not take it
    /// over.
    pub fn set_policy(&mut self, now: Instant, policy: Policy, link: Link) {
        let before = self.policy.replace(policy).and_then(|p| p.map);
        if before == policy.map {
            return;
        }
        let allowed = policy.map.unwrap_or(ALL_CHANNELS);
        let Some(air) = self.air.as_ref().filter(|_| link.plays) else {
            self.told = None;
            return self.out.push_back(Do::Tell(allowed));
        };
        let map = if policy.off { allowed } else { air.known().map(&allowed, now) };
        // The controller still has the map of before, and in a bad moment it
        // may keep it: then the next look asks again
        self.told = Some(self.told.or(before).unwrap_or(ALL_CHANNELS));
        self.ask_map(now, map, link);
    }

    fn set_device(&mut self, addr: BdAddr) {
        if self.device.replace(addr) != Some(addr) {
            (self.air, self.read) = (None, None);
        }
    }

    /// Before a busy stream starts, its link gets the map the last one was
    /// on; true when the controller is told one
    pub fn start_off(&mut self, now: Instant, addr: BdAddr, link: Link) -> bool {
        let Some(allowed) = self.allowed().filter(|_| !link.plays) else { return false };
        self.set_device(addr);
        let map = Known::last().map(&allowed, now);
        let new = map != self.told.unwrap_or(allowed);
        if new {
            self.tell(map);
        }
        new
    }

    /// The stream started: its packets' tries are counted. Only for those of
    /// a central (`central`: this side's address), whose hops the kernel
    /// gives.
    pub fn started(&mut self, now: Instant, addr: BdAddr, central: Option<BdAddr>, completed: u64) {
        self.set_device(addr);
        self.completed = completed;
        let Some(central) = central.filter(|_| self.leaves) else {
            self.air = None;
            return;
        };
        match &mut self.air {
            Some(air) => air.resume(now),
            None => self.air = Some(AirWatch::new(central.0, now, self.read, Known::last())),
        }
        self.watch(now);
    }

    /// The link to a device is gone
    pub fn link_down(&mut self, addr: BdAddr) {
        if self.device == Some(addr) {
            (self.device, self.air, self.read) = (None, None, None);
            (self.asked, self.rests, self.timer) = (None, None, None);
        }
    }

    /// The controller took a packet
    pub fn handed(&mut self, now: Instant, held: u32) {
        if let Some(air) = &mut self.air {
            air.handed(now, held);
        }
    }

    /// The controller reported packets sent, if `completed` of the link has
    /// grown
    pub fn on_controller(&mut self, now: Instant, completed: u64, held: u32) {
        let sent = completed.saturating_sub(self.completed);
        self.completed = completed;
        if sent == 0 {
            return;
        }
        if let Some(air) = &mut self.air {
            air.completed(now, u32::try_from(sent).unwrap_or(u32::MAX), held);
            // The piconet clock a few times as a stream starts, not in the
            // slots a new map needs free
            if self.asked.is_none() && air.wants_clock() {
                self.out.push_back(Do::ReadClock);
            }
        }
        self.wait_for_the_controller(now, held);
    }

    /// Read Clock's answer, in 312.5 µs ticks
    pub fn clock_read(&mut self, now: Instant, clock: u32) {
        if let Some(air) = &mut self.air {
            air.clock_read(now, clock);
        }
    }

    /// The controller's map of the link, as it reports it
    pub fn map_reported(&mut self, now: Instant, map: [u8; 10]) {
        self.read = Some(map);
        // Also for a stream whose tries are not counted: its media rests too
        let asked = self.asked.filter(|asked| asked.step == Step::Read);
        if let Some(asked) = asked {
            tracing::info!("AFH: the link moves to {} channels, {} asked for", count(&map), count(&asked.map));
            self.step(Step::Tells, Some(now + TELL));
        }
        if let Some(air) = &mut self.air {
            if asked.is_some() {
                air.moved(now, map);
            }
            air.map_read(map);
        }
    }

    /// The controller answered a classification. What it made of one it got
    /// with nothing to send is read before the media goes on: a command right
    /// behind a packet's turn to go would take its place.
    pub fn answered(&mut self, now: Instant) {
        if self.asked.is_some_and(|asked| asked.step == Step::Told) {
            self.step(Step::Read, Some(now + READ));
        }
    }

    pub fn next_timeout(&self, now: Instant) -> Option<Instant> {
        // The media goes on by itself then
        let rests = self.rests.filter(|until| *until > now);
        let gives_up = self.asked.map(|asked| asked.since + ANSWER_MOST);
        [self.timer, self.tick, rests, gives_up].into_iter().flatten().min()
    }

    pub fn on_timeout(&mut self, now: Instant, link: Link) {
        if self.asked.is_some_and(|asked| now >= asked.since + ANSWER_MOST) {
            self.found_no_moment(now, link);
        }
        if self.timer.take_if(|t| *t <= now).is_some() {
            self.on_timer(now, link);
        }
        if self.tick.take_if(|t| *t <= now).is_some() {
            self.ticks = self.ticks.wrapping_add(1);
            self.look(now, link);
            self.watch(now);
        }
    }

    fn on_timer(&mut self, now: Instant, link: Link) {
        let Some(asked) = self.asked else { return };
        match asked.step {
            Step::Still if !self.rests(now) => self.found_no_moment(now, link),
            // Something else went out on the link
            Step::Still if link.held > 0 => self.step(Step::Drains, None),
            Step::Still => {
                self.tell(asked.map);
                self.step(Step::Told, None);
            }
            Step::Read => self.out.push_back(Do::ReadChannels),
            Step::Tells => {
                tracing::debug!("AFH: the media goes on after {} ms", (now - asked.since).as_millis());
                self.moved = Some(asked.map);
                self.media_goes_on(now);
            }
            Step::Drains | Step::Told => {}
        }
    }

    /// Gets a busy stream off the channels that lose packets
    fn look(&mut self, now: Instant, link: Link) {
        if self.policy.is_none() {
            return;
        }
        let Some(allowed) = self.allowed().filter(|_| link.plays) else {
            return self.give_channels_back(now, link);
        };
        let Some(air) = self.air.as_mut().filter(|_| link.central) else { return };
        if air.learn(now) {
            air.known().keep();
        }
        if self.ticks.is_multiple_of(4)
            && let Some(rates) = air.rates()
        {
            tracing::debug!("AFH: tries that failed by channel, in %: {rates}");
        }
        if self.asked.is_some() || self.after.is_some_and(|after| after > now) {
            return;
        }
        // The tries have had time to say otherwise, and may do so later still
        let (moved, back) = (self.moved.take(), air.taken_back());
        if back || moved.is_some_and(|map| !air.follows(&map)) {
            self.failed += 1;
            self.after = Some(now + wait_after(self.failed));
            tracing::info!("AFH: the link did not move to the map asked for ({} in a row)", self.failed);
            return;
        }
        if moved.is_some() {
            self.failed = 0;
        }
        let told = self.told.or(self.policy.and_then(|p| p.map)).unwrap_or(ALL_CHANNELS);
        if !within(&told, &allowed) || air.strays(&allowed) {
            // The user has excluded others since then, or the link did not
            // leave them when the controller was told
            let map = air.known().map(&allowed, now);
            return self.ask_map(now, map, link);
        }
        let Some(better) = air.better(now, &allowed) else { return };
        let share = |p: f32| format!("{:.0} %", 100.0 * p);
        let out: Vec<String> = better.out.iter().map(|&(n, p)| format!("{n} ({})", share(p))).collect();
        tracing::info!(
            "AFH: leaving channels [{}] for {:?}, to save {} of the tries; the middle one loses {}",
            out.join(", "),
            better.back,
            share(better.gain),
            share(better.middle)
        );
        self.ask_map(now, better.map, link);
    }

    /// The stream is over, or the user wants the controller to decide alone:
    /// it gets the channels back
    fn give_channels_back(&mut self, now: Instant, link: Link) {
        if !link.plays {
            if self.asked.is_some() {
                self.media_goes_on(now);
            }
            self.moved = None;
        }
        let waits = self.asked.is_some() || self.after.is_some_and(|after| after > now);
        // A busy stream about to start keeps what its link was told. Without
        // the link the channels are free for the others: the next one gets
        // its map before it starts.
        let about_to_start = !link.plays && self.leaves && self.device.is_some();
        if self.told.is_none() || (link.plays && waits) || about_to_start {
            return;
        }
        let all = self.policy_map().unwrap_or(ALL_CHANNELS);
        // The media does not rest for a lighter stream or one at low latency,
        // whose queue is too short for it: fewer channels do them no harm
        // until the controller takes the others in
        if link.plays && self.air.is_some() {
            self.ask_map(now, all, link);
        } else {
            self.tell(all);
        }
    }

    /// Host classification for the stream's link: the user's exclusions and
    /// the channels that lose packets
    fn tell(&mut self, map: [u8; 10]) {
        tracing::info!("AFH: asking for {} channels", count(&map));
        self.told = (map != self.policy_map().unwrap_or(ALL_CHANNELS)).then_some(map);
        self.out.push_back(Do::Tell(map));
    }

    /// Moves the running stream to `map`: the media rests while the
    /// controller sends the packets it holds, takes the map in and tells the
    /// headphones. A long queue does not put it off: bad channels are what
    /// fills one.
    fn ask_map(&mut self, now: Instant, map: [u8; 10], link: Link) {
        tracing::debug!("AFH: the media rests, {} packets in the controller", link.held);
        self.held_before = Some(link.held);
        self.rests = Some(now + REST_MOST);
        self.asked = Some(Asked { map, since: now, step: Step::Drains });
        self.timer = None;
        self.watch(now);
        self.wait_for_the_controller(now, link.held);
    }

    /// The controller may have sent what it held
    fn wait_for_the_controller(&mut self, now: Instant, held: u32) {
        if held == 0 && self.asked.is_some_and(|asked| asked.step == Step::Drains) {
            self.step(Step::Still, Some(now + STILL));
        }
    }

    fn step(&mut self, step: Step, timer: Option<Instant>) {
        if let Some(asked) = &mut self.asked {
            asked.step = step;
            self.timer = timer;
        }
    }

    /// The controller never ran empty, or did not answer. The rest may have
    /// cost audio, so each new try waits twice as long.
    fn found_no_moment(&mut self, now: Instant, link: Link) {
        self.media_goes_on(now);
        self.failed += 1;
        let wait = wait_after(self.failed);
        self.after = Some(now + wait);
        tracing::info!(
            "AFH: no moment to ask for the map, {} packet(s) in the controller; again in {} s at the soonest",
            link.held,
            wait.as_secs()
        );
    }

    /// Whatever became of the map
    fn media_goes_on(&mut self, now: Instant) {
        (self.asked, self.rests, self.timer) = (None, None, None);
        self.after = Some(now + AGAIN);
    }
}

#[cfg(test)]
mod tests {
    use bt_config::air::simulated;

    use super::*;

    const A: BdAddr = BdAddr([1; 6]);
    const NARROW: [usize; 5] = [10, 30, 39, 40, 41];
    /// Packets in the controller while the media goes on
    const HELD: u32 = 6;

    fn narrow(n: usize) -> u32 {
        if NARROW.contains(&n) { 60 } else { 17 }
    }

    fn has(map: &[u8; 10], n: usize) -> bool {
        map[n / 8] & (1 << (n % 8)) != 0
    }

    /// A stream on a simulated link, and the controller's part in it
    struct Sim {
        bad: BadChannels,
        air: simulated::Link,
        held: u32,
        completed: u64,
        /// Whether the link takes over a map it is told while nothing is held
        moves: bool,
        /// Whether the controller answers
        answers: bool,
        /// How much was held at each classification
        told: Vec<([u8; 10], u32)>,
        /// The longest time without a packet
        gap: Duration,
        last: Instant,
    }

    impl Sim {
        fn new(lose: fn(usize) -> u32) -> Sim {
            let air = simulated::Link::new(ALL_CHANNELS, lose);
            let mut sim = Sim {
                bad: BadChannels::default(),
                held: HELD,
                completed: 0,
                moves: true,
                answers: true,
                told: Vec::new(),
                gap: Duration::ZERO,
                last: air.start(),
                air,
            };
            let now = sim.air.start();
            sim.bad.set_policy(now, Policy { map: None, off: false }, sim.link());
            sim.bad.set_leaves(now, true);
            assert!(!sim.bad.start_off(now, A, Link { plays: false, ..sim.link() }));
            sim.bad.started(now, A, Some(BdAddr(simulated::Link::CENTRAL)), 0);
            sim.bad.map_reported(now, ALL_CHANNELS);
            sim
        }

        fn link(&self) -> Link {
            Link { held: self.held, central: true, plays: true }
        }

        fn act(&mut self, now: Instant) {
            while let Some(next) = self.bad.next_step() {
                match next {
                    Do::Tell(map) => {
                        self.told.push((map, self.held));
                        if self.moves && self.held == 0 {
                            self.air.hop_over(map);
                        }
                        if self.answers {
                            self.bad.answered(now + Duration::from_millis(1));
                        }
                    }
                    Do::ReadChannels => {
                        let map = self.told.last().unwrap().0;
                        self.bad.map_reported(now + Duration::from_millis(1), map);
                    }
                    Do::ReadClock => {
                        let (at, clock) = self.air.clock();
                        self.bad.clock_read(at, clock);
                    }
                }
            }
        }

        fn timers(&mut self, until: Instant) {
            while let Some(t) = self.bad.next_timeout(until).filter(|t| *t <= until) {
                self.bad.on_timeout(t, self.link());
                self.act(t);
            }
        }

        fn play(&mut self, secs: u64) {
            let end = self.air.report() + Duration::from_secs(secs);
            while self.air.report() < end {
                if self.held == 0 {
                    // Nothing goes out until the media goes on
                    let then = self.air.report() + Duration::from_millis(1);
                    self.air.idle(then);
                    self.timers(then);
                } else {
                    let at = self.air.packet();
                    self.timers(at);
                    self.held -= 1;
                    self.completed += 1;
                    self.gap = self.gap.max(at - self.last);
                    self.last = at;
                    self.bad.on_controller(at, self.completed, self.held);
                    self.act(at);
                }
                let now = self.air.report();
                if !self.bad.rests(now) && self.held < HELD {
                    self.held = HELD;
                    self.bad.handed(now, self.held);
                }
            }
        }
    }

    #[test]
    fn a_stream_leaves_the_channels_that_lose_packets() {
        let mut s = Sim::new(narrow);
        s.play(60);
        // Told with nothing to send, and the link follows
        assert!(!s.told.is_empty() && s.told.iter().all(|(_, held)| *held == 0), "{:?}", s.told);
        assert!(NARROW.iter().all(|&n| !has(&s.air.map(), n)));
        assert_eq!((s.bad.map(), s.bad.told()), (Some(s.air.map()), Some(s.air.map())));
        assert!(s.gap < REST_MOST, "{:?}", s.gap);
        // Off them there is nothing more to gain
        let asked = s.told.len();
        s.play(60);
        assert_eq!((s.told.len(), s.bad.failed), (asked, 0));

        // The user excludes more while it plays
        let allowed = [0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];
        let now = s.air.report();
        s.bad.set_policy(now, Policy { map: Some(allowed), off: false }, s.link());
        assert!(s.bad.rests(now) && s.bad.next_step().is_none());
        s.play(1);
        assert!(within(&s.air.map(), &allowed) && NARROW.iter().all(|&n| !has(&s.air.map(), n)));

        // The next stream starts there; without a link the others are free
        let now = s.air.report();
        s.bad.link_down(A);
        s.held = 0;
        let idle = Link { held: 0, central: false, plays: false };
        s.bad.on_timeout(now + TICK, idle);
        assert_eq!((s.bad.next_step(), s.bad.told()), (Some(Do::Tell(allowed)), None));
        assert!(s.bad.start_off(now + TICK, A, idle));
        assert_eq!(s.bad.next_step(), Some(Do::Tell(s.air.map())));
        // One that is not busy gives them back
        s.bad.set_leaves(now, false);
        s.bad.on_timeout(now + TICK * 3, idle);
        assert_eq!((s.bad.next_step(), s.bad.next_timeout(now)), (Some(Do::Tell(allowed)), None));
    }

    #[test]
    fn an_even_link_is_left_alone() {
        let mut s = Sim::new(|_| 17);
        s.play(120);
        assert_eq!(s.told, []);
    }

    #[test]
    fn a_link_that_does_not_move_is_asked_ever_more_rarely() {
        let mut s = Sim::new(narrow);
        s.moves = false;
        s.play(300);
        assert!((2..=8).contains(&s.told.len()), "{}", s.told.len());
        assert!(s.bad.failed >= 2);
        assert_eq!(s.bad.map(), Some(ALL_CHANNELS));
    }

    #[test]
    fn the_media_goes_on_without_an_answer() {
        let mut s = Sim::new(narrow);
        s.answers = false;
        s.play(60);
        assert!(!s.told.is_empty() && s.bad.failed > 0);
        assert!(s.gap < REST_MOST + Duration::from_millis(20), "{:?}", s.gap);
    }

    #[test]
    fn a_policy_that_leaves_it_to_the_controller_is_kept_to() {
        let mut s = Sim::new(narrow);
        s.bad.set_policy(s.air.start(), Policy { map: None, off: true }, s.link());
        s.play(60);
        assert_eq!(s.told, []);
        // Only for a stream that needs it, on a link this side leads
        s.bad.set_policy(s.air.start(), Policy { map: None, off: false }, s.link());
        s.bad.started(s.air.report(), A, None, s.completed);
        s.play(60);
        assert_eq!(s.told, []);
    }

    #[test]
    fn a_packet_waits_longer_by_what_the_controller_no_longer_holds() {
        let now = Instant::now();
        let mut bad = BadChannels::default();
        assert_eq!(bad.spared_wait(6), Duration::ZERO);
        (bad.held_before, bad.rests) = (Some(6), Some(now + REST_MOST));
        assert!(bad.rests(now) && !bad.rests(now + REST_MOST));
        assert_eq!((bad.spared_wait(6), bad.spared_wait(0)), (Duration::ZERO, HELD_PACKET * 6));
        // The media goes on, and the controller fills up again
        bad.rests = None;
        assert_eq!(bad.spared_wait(2), HELD_PACKET * 4);
        assert_eq!(bad.spared_wait(6), Duration::ZERO);
        assert_eq!(bad.spared_wait(0), Duration::ZERO);
    }

    #[test]
    fn a_map_that_did_not_come_into_force_is_tried_again_ever_later() {
        let secs: Vec<u64> = (0..7).map(|failed| wait_after(failed).as_secs()).collect();
        assert_eq!(secs, [10, 20, 40, 80, 80, 80, 80]);
    }
}
