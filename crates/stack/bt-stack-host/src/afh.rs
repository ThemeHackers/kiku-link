//! The channels Bluetooth leaves to Wi-Fi. Which ones is for the caller to
//! choose, who knows the PC's Wi-Fi; this asks on a thread of its own, as
//! the answer may take a while, and hands changes to the controller. The
//! caller is shown what the controller itself makes of the channels: its
//! maps of the stream's link, read every 5 s (bt-engine's details.rs).
//!
//! On Realtek controllers, the first start of a stream that takes most of
//! the radio time ([`bt_api::BusyStart`]) waits until the link hops over the
//! channels chosen, as in bt-host (stream.rs), and page scan is off while it
//! plays (bt-engine).

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bt_config::afh::{ControllerHistory, Policy, in_force};
use bt_stack::Stack;

use crate::state::{Addr, Shared, lock};

/// The Wi-Fi in use changes without a word: asked again this often
const EVERY: Duration = Duration::from_secs(30);
/// Its company ID: other makers' controllers were not tried
pub const REALTEK: u16 = 0x005D;

/// What the controller is told
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelChoice {
    /// Bit n: Bluetooth channel n may be used
    pub map: [u8; 10],
    pub usable: u32,
    /// The Wi-Fi channels avoided, for the log and the UI
    pub avoided: String,
}

/// Chooses the channels for a policy (`Links::set_afh_policy`)
pub trait ChannelChooser: Send {
    /// None: leave it to the controller. `controller`: its recent maps of
    /// the stream's link.
    fn choose(&mut self, policy: &str, controller: &ControllerHistory) -> Option<ChannelChoice>;
}

impl<F: FnMut(&str, &ControllerHistory) -> Option<ChannelChoice> + Send> ChannelChooser for F {
    fn choose(&mut self, policy: &str, controller: &ControllerHistory) -> Option<ChannelChoice> {
        self(policy, controller)
    }
}

struct State {
    policy: String,
    changed: bool,
    end: bool,
    /// What the controller was told, unless it is to decide alone
    sent: Option<[u8; 10]>,
    /// The policy leaves the channels to it
    off: bool,
    /// What the stack told it instead, without the channels that lose
    /// packets, and what the packets tell of those in use
    told: Option<[u8; 10]>,
    by_tries: Option<[u8; 10]>,
    history: ControllerHistory,
    /// Whose link `history` is of
    link: Option<Addr>,
    /// When the channels are chosen next
    due: Instant,
    /// The controller was told what the policy now makes of the channels
    settled: bool,
}

/// What the thread does next
enum Next {
    /// The policy, and the maps so far
    Choose(String, ControllerHistory),
    End,
}

/// What the thread shares with the stack's, which tells of the link
pub struct Afh {
    state: Mutex<State>,
    wake: Condvar,
}

impl Default for Afh {
    fn default() -> Afh {
        let state = State {
            policy: "auto".into(),
            changed: true,
            end: false,
            sent: None,
            off: false,
            told: None,
            by_tries: None,
            history: ControllerHistory::default(),
            link: None,
            due: Instant::now(),
            settled: false,
        };
        Afh { state: Mutex::new(state), wake: Condvar::new() }
    }
}

impl Afh {
    /// The controller's map of the stream's link to `addr`; None: adaptive
    /// hopping is off, which says nothing about the channels. True: the link
    /// hops over them as asked for.
    pub fn on_map(&self, addr: Addr, map: Option<&[u8; 10]>) -> bool {
        let mut s = lock(&self.state);
        let s = &mut *s;
        if s.link != Some(addr) {
            s.history.clear();
            s.link = Some(addr);
        }
        let Some(map) = map else { return false };
        let asked = s.told.or(s.sent);
        s.history.record(map, asked.as_ref());
        s.settled && !s.changed && in_force(map, asked.as_ref())
    }

    /// See [`bt_stack::Observer::channels_known`]; before [`Afh::on_map`]
    pub fn on_channels_known(&self, told: Option<[u8; 10]>, in_use: Option<[u8; 10]>) {
        let mut s = lock(&self.state);
        s.by_tries = in_use;
        if std::mem::replace(&mut s.told, told) != told {
            // "Blend" must not take these for channels the controller rejects
            s.history.host_changed();
        }
    }

    pub fn by_tries(&self) -> Option<[u8; 10]> {
        lock(&self.state).by_tries
    }

    /// The stream's link is down: the next one may go through other air
    pub fn on_link_down(&self) {
        let mut s = lock(&self.state);
        s.history.clear();
        (s.link, s.by_tries) = (None, None);
    }

    /// Waits until there is something to do
    fn next(&self) -> Next {
        let mut s = lock(&self.state);
        loop {
            let left = s.due.saturating_duration_since(Instant::now());
            if s.end {
                return Next::End;
            }
            if s.changed || left.is_zero() {
                s.changed = false;
                s.due = Instant::now() + EVERY;
                return Next::Choose(s.policy.clone(), s.history.clone());
            }
            s = self.wake.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Notes what the controller is to be told. The first: the stack is told,
    /// the second: the controller too.
    fn tells(&self, map: Option<[u8; 10]>, off: bool) -> (bool, bool) {
        let mut s = lock(&self.state);
        let (first, changed) = (!std::mem::replace(&mut s.settled, true), s.sent != map);
        let turned = std::mem::replace(&mut s.off, off) != off;
        if changed {
            s.sent = map;
            s.history.host_changed();
        }
        (first || turned || changed, changed)
    }
}

/// Hands on what was chosen, if it is new to the controller
fn tell(stack: &Stack, shared: &Shared, policy: &str, choice: Option<&ChannelChoice>) {
    shared.stats.with_radio(|r| {
        r.afh_usable = choice.map(|c| c.usable);
        r.afh_avoided = choice.map(|c| c.avoided.clone()).unwrap_or_default();
    });
    let map = choice.map(|c| c.map);
    let off = Policy::parse(policy) == Policy::Off;
    let (stack_told, controller_told) = shared.afh.tells(map, off);
    if stack_told {
        stack.set_afh_channels(map, off);
    }
    if controller_told {
        tracing::info!(
            "AFH host classification: {}",
            match choice {
                Some(c) => format!("avoid Wi-Fi {} ({} of 79 channels usable)", c.avoided, c.usable),
                None => "cleared".into(),
            }
        );
    }
}

pub struct Worker {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Worker {
    pub fn start(mut chooser: Box<dyn ChannelChooser>, stack: Arc<Stack>, shared: Arc<Shared>) -> Worker {
        let ours = shared.clone();
        let run = move || {
            loop {
                match shared.afh.next() {
                    Next::End => return,
                    Next::Choose(policy, history) => {
                        let choice = chooser.choose(&policy, &history);
                        tell(&stack, &shared, &policy, choice.as_ref());
                    }
                }
            }
        };
        let thread = std::thread::Builder::new().name("bt-afh".into()).spawn(run);
        if let Err(e) = &thread {
            tracing::warn!("AFH: no thread ({e}), the controller decides alone");
        }
        Worker { shared: ours, thread: Mutex::new(thread.ok()) }
    }

    pub fn set_policy(&self, policy: &str) {
        let afh = &self.shared.afh;
        let mut s = lock(&afh.state);
        if s.policy != policy {
            tracing::debug!("AFH policy: {:?} -> {policy:?}", s.policy);
            s.policy = policy.into();
            s.changed = true;
            afh.wake.notify_all();
        }
    }

    /// Ends the thread, without waiting for a choice under way
    pub fn stop(&self) {
        let afh = &self.shared.afh;
        lock(&afh.state).end = true;
        afh.wake.notify_all();
        drop(lock(&self.thread).take());
    }
}

#[cfg(test)]
mod tests {
    use bt_config::afh::{MIN_OBSERVATIONS, SETTLE_READINGS};

    use super::*;

    const A: Addr = [1; 6];
    const ALL: [u8; 10] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];

    /// All but channel 0
    fn without_0() -> [u8; 10] {
        let mut map = ALL;
        map[0] = 0xFE;
        map
    }

    fn read(afh: &Afh, addr: Addr, times: usize) {
        for _ in 0..times {
            afh.on_map(addr, Some(&without_0()));
        }
    }

    fn left_out(afh: &Afh) -> [Option<f32>; 2] {
        let s = lock(&afh.state);
        [s.history.left_out(0), s.history.left_out(1)]
    }

    #[test]
    fn the_maps_are_those_of_one_link() {
        let afh = Afh::default();
        read(&afh, A, MIN_OBSERVATIONS);
        assert_eq!(left_out(&afh), [Some(1.0), Some(0.0)]);
        // Other headphones
        read(&afh, [2; 6], 1);
        assert_eq!(left_out(&afh), [None, None]);
        read(&afh, [2; 6], MIN_OBSERVATIONS);
        assert_eq!(left_out(&afh), [Some(1.0), Some(0.0)]);
        afh.on_link_down();
        assert_eq!(left_out(&afh), [None, None]);
    }

    #[test]
    fn what_the_host_left_out_is_not_the_controllers_finding() {
        let afh = Afh::default();
        assert_eq!(afh.tells(None, false), (true, false));
        assert_eq!(afh.tells(None, true), (true, false));
        // From here on it is this link's
        read(&afh, A, 1);
        assert_eq!(afh.tells(Some(without_0()), false), (true, true));
        assert_eq!(afh.tells(Some(without_0()), false), (false, false));
        // The controller takes a moment to go by it
        read(&afh, A, SETTLE_READINGS as usize);
        assert_eq!(lock(&afh.state).history.left_out(1), None);
        read(&afh, A, MIN_OBSERVATIONS);
        assert_eq!(left_out(&afh), [None, Some(0.0)]);
    }

    #[test]
    fn a_map_is_as_asked_for_once_the_channels_are_chosen() {
        let afh = Afh::default();
        assert!(!afh.on_map(A, Some(&without_0())));
        lock(&afh.state).changed = false;
        afh.tells(Some(without_0()), false);
        // AFH off, or not yet over them
        assert!(!afh.on_map(A, None) && !afh.on_map(A, Some(&ALL)));
        assert!(afh.on_map(A, Some(&without_0())));
        // Told to leave out more, which are not the controller's finding
        let mut fewer = without_0();
        fewer[1] = 0;
        afh.on_channels_known(Some(fewer), None);
        assert!(!afh.on_map(A, Some(&without_0())) && afh.on_map(A, Some(&fewer)));
        read(&afh, A, SETTLE_READINGS as usize + MIN_OBSERVATIONS);
        assert_eq!(lock(&afh.state).history.left_out(8), None);
    }
}
