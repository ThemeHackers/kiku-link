//! Takes a running stream off the channels that lose packets. Which ones
//! those are, [`bt_config::air`] finds out; this is what it takes to get the
//! link off them.
//!
//! An RTL8761BU tells the headphones about a new map only in the moment it
//! takes the map in, and only with nothing to send. So the media rests, the
//! controller sends the packets it holds, gets the host classification and
//! some 20 ms more, and the media goes on: 57 ms in the middle of 184 such
//! rests, 134 ms at most. The packets of that time wait in the send queue.
//! None is dropped for it: what a packet waits less in the controller it may
//! wait longer in the queue.

use bt_config::air::{AirWatch, Known};

use super::*;

/// The RTL8761BU in the chip table, whatever firmware it runs (LMP 0xC761 and
/// 0x4BE5 were tried). What a packet's report tells of its tries, and when a
/// map comes into force, was measured on no other chip.
const RTL8761BU: u16 = 0x8771;
/// How long the controller is free before it gets the map, and after it. Maps
/// came into force with 1 ms before and 20 after, and with 10 and 4.
const STILL_MS: u32 = 5;
const TELL_MS: u32 = 15;
/// The media goes on after this long in any case
const REST_MOST: Duration = Duration::from_millis(150);
/// What a packet waits in a busy controller for each one ahead of it: a try
/// takes 3.75 ms, and some need another
const HELD_PACKET: Duration = Duration::from_millis(4);
/// The least time from one rest to the next, so there are six a minute at
/// most. Twice as long each time the link did not move, up to 80 s. In 24
/// orders of the recordings played over, 5 s between them saved no audio that
/// 10 s did not.
const AGAIN: Duration = Duration::from_secs(10);
/// Every channel usable; bit 79 is reserved
const ALL_CHANNELS: [u8; 10] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];

#[derive(Default)]
pub(super) struct BadChannels {
    /// The link the stream runs on, and what its channels lose
    air: Option<(u16, AirWatch)>,
    /// What the controller was told last, when it is not the classification
    /// of the policy: channels that lose packets are left out too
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
}

#[derive(Clone, Copy)]
struct Asked {
    map: [u8; 10],
    since: Instant,
    step: Step,
}

#[derive(Debug, Clone, Copy, PartialEq)]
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

impl BadChannels {
    pub fn rests(&self) -> bool {
        self.rests.is_some_and(|until| Instant::now() < until)
    }

    /// The media rests until then at the latest, or until [`Self::rest_over`].
    /// The controller holds `held` packets now.
    pub fn rest(&mut self, held: u32, until: Instant) {
        self.held_before = Some(held);
        self.rests = Some(until);
    }

    pub fn rest_over(&mut self) {
        self.rests = None;
    }

    /// The link is about to get a map, and the media rests for it
    pub fn needs_rest(&self) -> bool {
        self.asked.is_some() || self.rests()
    }

    /// How much longer than usual a packet may wait in the queue: the
    /// controller, which held `before` packets, now holds `held`. It still
    /// reaches the headphones no later than others do.
    pub fn spared_wait(&mut self, held: u32) -> Duration {
        let Some(before) = self.held_before else { return Duration::ZERO };
        if self.rests.is_none() && held >= before {
            self.held_before = None;
        }
        HELD_PACKET * before.saturating_sub(held)
    }

    /// The controller took a packet
    pub fn handed(&mut self, stack: &Stack) {
        if let Some((acl, air)) = &mut self.air
            && let Some(held) = stack.acl_packets_in_controller(*acl)
        {
            air.handed(Instant::now(), held);
        }
    }

    /// The link is gone
    pub fn link_over(&mut self) {
        self.air = None;
    }

    /// The map the tries show the link `handle` on
    pub fn map(&self, handle: u16) -> Option<[u8; 10]> {
        self.air.as_ref().filter(|(acl, _)| *acl == handle).and_then(|(_, air)| air.map())
    }
}

/// How long after a map that did not come into force the next one is tried
fn wait_after(failed: u32) -> Duration {
    AGAIN * (1 << failed.min(3))
}

impl HostApp {
    /// The stream is one that has to get off bad channels, on a controller
    /// known to let it
    fn leaves_bad_channels(&self) -> bool {
        self.setup.realtek_pid == RTL8761BU && self.controls.leave_bad_channels.load(Ordering::Acquire)
    }

    /// The controller knows the policy in force now
    pub(super) fn policy_known(&self) -> bool {
        self.afh_policy_version_seen == Some(self.controls.afh_version.load(Ordering::Acquire))
    }

    /// With "Avoid Wi-Fi channels" off the controller decides alone
    fn policy_off(&self) -> bool {
        crate::afh::Policy::parse(&self.controls.afh_policy()) == crate::afh::Policy::Off
    }

    /// The channels to choose from: those the user's policy leaves, all 79 if
    /// it found nothing to avoid
    fn channels_allowed(&self) -> Option<[u8; 10]> {
        (self.leaves_bad_channels() && !self.policy_off()).then(|| self.afh_sent_map.unwrap_or(ALL_CHANNELS))
    }

    /// The map the controller was told last (None: none)
    pub(super) fn map_told(&self) -> Option<[u8; 10]> {
        self.bad.told.or(self.afh_sent_map)
    }

    /// Before a busy stream starts, its link gets the map the last one was on;
    /// true when the command slot was used
    pub(super) fn start_off_bad_channels(&mut self, stack: &Stack) -> bool {
        let Some(allowed) = self.channels_allowed().filter(|_| !self.streaming && self.policy_known()) else {
            return false;
        };
        let map = Known::last().map(&allowed, Instant::now());
        map != self.bad.told.unwrap_or(allowed) && self.tell_channels(stack, map)
    }

    /// The stream started: its packets' tries are counted. Only for those of
    /// a central, whose hops the kernel gives.
    pub(super) fn watch_air(&mut self, stack: &Stack) {
        let acl = self.media_acl.filter(|&acl| stack.acl_role_central(acl) == Some(true));
        let central = self.shared.lock().local_address.as_deref().and_then(crate::parse_addr);
        let (Some(acl), Some(central), true) = (acl, central, self.leaves_bad_channels()) else {
            self.bad.air = None;
            return;
        };
        let now = Instant::now();
        match &mut self.bad.air {
            Some((link, air)) if *link == acl => air.resume(now),
            air => *air = Some((acl, AirWatch::new(central, now, self.stats.radio().afh_map, Known::last()))),
        }
        self.link.piconet_clock_wanted(acl);
    }

    /// The controller reported packets sent; `sent` of them on `handle`
    pub(super) fn count_tries(&mut self, stack: &Stack, now: Instant, handle: u16, sent: u32) {
        let Some((acl, air)) = self.bad.air.as_mut().filter(|(acl, _)| *acl == handle) else { return };
        air.completed(now, sent, stack.acl_packets_in_controller(*acl).unwrap_or(0));
        // The piconet clock a few times as a stream starts, not in the slots
        // a new map needs free
        if self.bad.asked.is_none() && air.wants_clock() {
            self.link.piconet_clock_wanted(handle);
            self.send_link_reads(stack);
        }
    }

    /// Read Clock's answer for `handle`, in 312.5 µs ticks
    pub(super) fn clock_read(&mut self, handle: u16, clock: u32) {
        if let Some((_, air)) = self.bad.air.as_mut().filter(|(acl, _)| *acl == handle) {
            air.clock_read(Instant::now(), clock);
        }
    }

    /// The controller's map of `handle`, as it reports it
    pub(super) fn map_reported(&mut self, stack: &Stack, handle: u16, map: [u8; 10]) {
        // Also for a stream whose tries are not counted: its media rests too
        let asked = self.bad.asked.filter(|asked| asked.step == Step::Read && self.media_acl == Some(handle));
        if let Some(asked) = asked {
            let count = |map| crate::afh::count(map);
            tracing::info!("AFH: the link moves to {} channels, {} asked for", count(&map), count(&asked.map));
            self.next_step(Step::Tells);
            stack.timer_start(TIMER_BAD_CHANNELS, TELL_MS);
        }
        if let Some((_, air)) = self.bad.air.as_mut().filter(|(acl, _)| *acl == handle) {
            if asked.is_some() {
                air.moved(Instant::now(), map);
            }
            air.map_read(map);
        }
    }

    /// Every 2.5 s: gets a busy stream off the channels that lose packets;
    /// true when the command slot was used
    pub(super) fn leave_bad_channels(&mut self, stack: &Stack) -> bool {
        if self.bad.asked.is_some_and(|asked| asked.since.elapsed() > Duration::from_secs(1)) {
            self.map_found_no_moment(stack);
        }
        if self.lost.counting() || !stack.can_send_command_now() || !self.policy_known() {
            return false;
        }
        let allowed = self.channels_allowed();
        if !self.streaming || allowed.is_none() {
            return self.give_channels_back(stack);
        }
        let (Some(allowed), Some((acl, air))) = (allowed, &mut self.bad.air) else { return false };
        if stack.acl_role_central(*acl) != Some(true) {
            return false;
        }
        let now = Instant::now();
        if air.learn(now) {
            air.known().keep();
        }
        if self.afh_ticks.is_multiple_of(4)
            && let Some(rates) = air.rates()
        {
            tracing::debug!("AFH: tries that failed by channel, in %: {rates}");
        }
        if self.bad.asked.is_some() || self.bad.after.is_some_and(|after| after > now) {
            return false;
        }
        // The tries have had time to say otherwise, and may do so later still
        let (moved, back) = (self.bad.moved.take(), air.taken_back());
        if back || moved.is_some_and(|map| !air.follows(&map)) {
            self.bad.failed += 1;
            self.bad.after = Some(now + wait_after(self.bad.failed));
            tracing::info!("AFH: the link did not move to the map asked for ({} in a row)", self.bad.failed);
            return false;
        }
        if moved.is_some() {
            self.bad.failed = 0;
        }
        let told = self.bad.told.or(self.afh_sent_map).unwrap_or(ALL_CHANNELS);
        if told.iter().zip(&allowed).any(|(told, allowed)| told & !allowed != 0) || air.strays(&allowed) {
            // The user has excluded others since then, or the link did not
            // leave them when the controller was told
            let map = air.known().map(&allowed, now);
            self.ask_map(stack, map);
            return true;
        }
        let Some(better) = air.better(now, &allowed) else { return false };
        let share = |p: f32| format!("{:.0} %", 100.0 * p);
        let out: Vec<String> = better.out.iter().map(|&(n, p)| format!("{n} ({})", share(p))).collect();
        tracing::info!(
            "AFH: leaving channels [{}] for {:?}, to save {} of the tries; the middle one loses {}",
            out.join(", "),
            better.back,
            share(better.gain),
            share(better.middle)
        );
        self.ask_map(stack, better.map);
        true
    }

    /// The stream is over, or the user turned "Avoid Wi-Fi channels" off: the
    /// controller gets the channels back
    fn give_channels_back(&mut self, stack: &Stack) -> bool {
        if !self.streaming {
            if self.bad.asked.is_some() {
                self.media_goes_on(stack);
            }
            self.bad.moved = None;
        }
        let waits = self.bad.asked.is_some() || self.bad.after.is_some_and(|after| after > Instant::now());
        // A busy stream about to start keeps what its link was told. Without
        // the link the channels are free for the others: the next one gets
        // its map before it starts.
        let about_to_start =
            !self.streaming && self.leaves_bad_channels() && self.shared.lock().a2dp_con_handle.is_some();
        if self.bad.told.is_none() || (self.streaming && waits) || about_to_start {
            return false;
        }
        let all = self.afh_sent_map.unwrap_or(ALL_CHANNELS);
        // The media does not rest for a lighter stream or one at low latency,
        // whose queue is too short for it: fewer channels do them no harm
        // until the controller takes the others in
        if !self.streaming || self.bad.air.is_none() {
            return self.tell_channels(stack, all);
        }
        self.ask_map(stack, all);
        true
    }

    /// New exclusions of the user's, `sent`, while the stream runs: between two
    /// packets the link would not take them over. False: tell the controller
    /// at once.
    pub(super) fn exclusions_wait_for_a_rest(&mut self, stack: &Stack, sent: Option<[u8; 10]>) -> bool {
        if !self.streaming || self.bad.air.is_none() {
            self.bad.told = None;
            return false;
        }
        // The controller still has the map of before, and in a bad moment it
        // may keep it: then the next tick asks again
        self.bad.told = Some(self.map_told().unwrap_or(ALL_CHANNELS));
        let allowed = sent.unwrap_or(ALL_CHANNELS);
        let air = self.bad.air.as_ref().filter(|_| !self.policy_off());
        let map = air.map_or(allowed, |(_, air)| air.known().map(&allowed, Instant::now()));
        self.ask_map(stack, map);
        true
    }

    /// Host classification for the stream's link: the user's exclusions and
    /// the channels that lose packets
    fn tell_channels(&mut self, stack: &Stack, map: [u8; 10]) -> bool {
        if stack.cmd_set_afh_classification(&map) != ERROR_CODE_SUCCESS {
            return false;
        }
        tracing::info!("AFH: asking for {} channels", crate::afh::count(&map));
        self.bad.told = (map != self.afh_sent_map.unwrap_or(ALL_CHANNELS)).then_some(map);
        // "Blend" must not take these for channels the controller rejects
        self.afh_history.host_changed();
        true
    }

    /// Moves the running stream to `map`: the media rests while the controller
    /// sends the packets it holds, takes the map in and tells the headphones.
    ///
    /// A long queue does not put it off: bad channels are what fills one.
    /// Waiting up to 3 s for a short one kept the link on channels that
    /// failed 60 % of the tries, and lost more than the rest ever did.
    fn ask_map(&mut self, stack: &Stack, map: [u8; 10]) {
        let now = Instant::now();
        let held = self.media_held(stack);
        tracing::debug!("AFH: the media rests, {} packets queued and {held} in the controller", self.media.slots());
        self.lost.put_off();
        self.bad.rest(held, now + REST_MOST);
        self.bad.asked = Some(Asked { map, since: now, step: Step::Drains });
        self.map_waits_for_the_controller(stack);
    }

    /// Packets the controller holds for the stream's link
    pub(super) fn media_held(&self, stack: &Stack) -> u32 {
        self.media_acl.and_then(|acl| stack.acl_packets_in_controller(acl)).unwrap_or(0)
    }

    /// The controller sent some of what it held
    pub(super) fn map_waits_for_the_controller(&mut self, stack: &Stack) {
        if self.bad.asked.is_some_and(|asked| asked.step == Step::Drains) && self.media_held(stack) == 0 {
            self.next_step(Step::Still);
            stack.timer_start(TIMER_BAD_CHANNELS, STILL_MS);
        }
    }

    fn next_step(&mut self, step: Step) {
        if let Some(asked) = &mut self.bad.asked {
            asked.step = step;
        }
    }

    pub(super) fn bad_channels_timer(&mut self, stack: &Stack) {
        let Some(asked) = self.bad.asked else { return };
        match asked.step {
            Step::Still => {
                if !self.bad.rests() {
                    self.map_found_no_moment(stack);
                } else if self.media_held(stack) > 0 {
                    // Something else went out on the link
                    self.next_step(Step::Drains);
                } else if stack.can_send_command_now() && self.tell_channels(stack, asked.map) {
                    // The answer comes to `map_taken_in`
                    self.next_step(Step::Told);
                } else {
                    stack.timer_start(TIMER_BAD_CHANNELS, STILL_MS);
                }
            }
            Step::Read => {
                if let Some(acl) = self.media_acl.filter(|_| stack.can_send_command_now()) {
                    stack.cmd_read_afh_channel_map(acl);
                } else {
                    stack.timer_start(TIMER_BAD_CHANNELS, 2);
                }
            }
            Step::Tells => {
                tracing::debug!("AFH: the media goes on after {} ms", asked.since.elapsed().as_millis());
                self.bad.moved = Some(asked.map);
                self.media_goes_on(stack);
            }
            Step::Drains | Step::Told => {}
        }
    }

    /// The controller answered the classification it got with nothing to send.
    /// What it made of the map is read before the media goes on: a command
    /// right behind a packet's turn to go would take its place.
    pub(super) fn map_taken_in(&mut self, stack: &Stack) {
        if self.bad.asked.is_some_and(|asked| asked.step == Step::Told) {
            self.next_step(Step::Read);
            stack.timer_start(TIMER_BAD_CHANNELS, 1);
        }
    }

    /// The controller never ran empty, or did not answer. The rest may have
    /// cost audio, so each new try waits twice as long.
    fn map_found_no_moment(&mut self, stack: &Stack) {
        let held = self.media_held(stack);
        self.media_goes_on(stack);
        // A report may be lost
        self.lost.suspect(Instant::now());
        self.bad.failed += 1;
        let wait = wait_after(self.bad.failed);
        self.bad.after = Some(Instant::now() + wait);
        tracing::info!(
            "AFH: no moment to ask for the map, {held} packet(s) in the controller; again in {} s at the soonest",
            wait.as_secs()
        );
    }

    /// Whatever became of the map
    fn media_goes_on(&mut self, stack: &Stack) {
        self.bad.asked = None;
        self.bad.after = Some(Instant::now() + AGAIN);
        self.bad.rest_over();
        self.kick_media(stack);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_waits_longer_by_what_the_controller_no_longer_holds() {
        let mut bad = BadChannels::default();
        assert_eq!(bad.spared_wait(6), Duration::ZERO);
        (bad.held_before, bad.rests) = (Some(6), Some(Instant::now() + REST_MOST));
        assert!(bad.rests());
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
