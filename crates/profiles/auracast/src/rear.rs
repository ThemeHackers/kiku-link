//! A layout sent as two broadcasts on two adapters (5.1 as
//! `single_5_1_pair`: the front on one, the rear and the subwoofer on the
//! other): how the rear's process is doing, what this adapter sends, and the
//! rear's configuration as it crosses the pipe to that process.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use le_audio::broadcast::{self, BroadcastConfig, BroadcastLayout};
use serde::{Deserialize, Serialize};

/// The log target this code had in bluecaster-core's surround_rear.rs,
/// which log filters match on
const LOG_TARGET: &str = "bluecaster_core::surround_rear";

/// How long the core waits for the rear before it sends the front: the
/// second adapter's stack comes first (a firmware download, then up to
/// its process's own wait)
pub const REAR_WAIT: Duration = Duration::from_secs(90);

/// The rear as the core sees it
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RearState {
    /// Asked of the second adapter's process, not up yet
    Starting,
    Up,
    /// It did not start, or it ended: why
    Failed(String),
}

/// The rear of the broadcast running, and the number of its start (a
/// process of a broadcast before may still be ending); None: no rear apart
/// (one adapter, or no 5.1 on two)
static REAR: Mutex<(u64, Option<RearState>)> = Mutex::new((0, None));

pub fn rear_state() -> Option<RearState> {
    REAR.lock().unwrap_or_else(|e| e.into_inner()).1.clone()
}

/// A broadcast starts with its rear on the second adapter (before its
/// session starts, which waits for it), or without one. Returns the
/// number of this start, for the process that sends the rear.
pub fn expect_rear(on: bool) -> u64 {
    *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let mut rear = REAR.lock().unwrap_or_else(|e| e.into_inner());
    rear.0 += 1;
    rear.1 = on.then_some(RearState::Starting);
    rear.0
}

/// The second adapter's process of start `start` says how the rear is;
/// nothing once another start came or no rear is expected
pub fn set_rear(start: u64, state: RearState) {
    let failed = {
        let mut guard = REAR.lock().unwrap_or_else(|e| e.into_inner());
        let current = guard.0 == start;
        let rear = &mut guard.1;
        let mut failed = false;
        if current && rear.is_some() {
            match &state {
                RearState::Up => {
                    tracing::info!(target: LOG_TARGET, "Auracast: the rear (5.1) is on the second adapter")
                }
                RearState::Failed(why) => {
                    tracing::warn!(target: LOG_TARGET, "Auracast: the rear (5.1) on the second adapter: {why}");
                    failed = true;
                }
                RearState::Starting => {}
            }
            *rear = Some(state);
        }
        failed
    };
    // The rear is gone for this start: the front has nothing to wait for
    if failed {
        clear_gate();
    }
}

/// The rear's configuration asked for while it runs (another quality or
/// latency), for its process; None: as it started
static WANTED: Mutex<Option<WireConfig>> = Mutex::new(None);

/// The running rear is to take `config` (the rear half of the new
/// configuration)
fn want_rear(config: &BroadcastConfig) {
    *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(WireConfig::new(config));
}

pub fn wanted_rear() -> Option<WireConfig> {
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Bumped to ask the rear's process to set its BIG up again in place: a
/// "restart both" that re-aligns the front and rear BIGs together (where
/// the plain restart sets only the front up again). The feed carries the
/// number; the process restarts the rear when it rises.
static REAR_RESTART: AtomicU64 = AtomicU64::new(0);

/// Ask the running rear to set its BIG up again (re-align with the front).
pub fn ask_rear_restart() {
    REAR_RESTART.fetch_add(1, Ordering::Relaxed);
}

/// The rear-restart number now, carried in the feed to the rear's process.
pub fn rear_restart_gen() -> u64 {
    REAR_RESTART.load(Ordering::Relaxed)
}

/// The process of start `start` ended: a rear starting or up is gone
pub fn rear_ended(start: u64) {
    let failed = {
        let mut rear = REAR.lock().unwrap_or_else(|e| e.into_inner());
        if rear.0 == start && matches!(rear.1, Some(RearState::Starting | RearState::Up)) {
            rear.1 = Some(RearState::Failed("the second adapter's process ended".into()));
            true
        } else {
            false
        }
    };
    // The rear's process is gone for this start: the front waits for nothing
    if failed {
        clear_gate();
    }
}

/// 5.1 on two adapters (e.g. 1.1 + 4.0, 2.1 + 3.0): rear channels ("SUB",
/// ...) whose speaker has no assistant and is tuned by hand, still to be
/// confirmed before the front (second) broadcast starts. The rear is up
/// first; holding the front until these are confirmed keeps a "dumb"
/// speaker on the rear's BIS instead of catching the front's.
static GATE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Arms the gate for a broadcast about to start: each of `channels` must be
/// confirmed (by hand) before the front starts. An empty list lets the
/// front start as soon as the rear is up (the behaviour without the gate).
pub fn arm_gate(channels: Vec<String>) {
    let mut g = GATE.lock().unwrap_or_else(|e| e.into_inner());
    if !channels.is_empty() {
        tracing::info!(target: LOG_TARGET, "Auracast: the front waits for {} hand-tuned channel(s)", channels.len());
    }
    *g = channels;
}

/// Drops the gate: the front waits for nothing. A separate lock from the
/// rear's, so callers take it after releasing theirs.
fn clear_gate() {
    *GATE.lock().unwrap_or_else(|e| e.into_inner()) = Vec::new();
}

/// The number of the last start ([`expect_rear`]), for [`drop_gate_of`]
pub fn current_start() -> u64 {
    REAR.lock().unwrap_or_else(|e| e.into_inner()).0
}

/// Start `start`'s session has stopped: its gate goes, unless another start
/// came meanwhile and armed its own. The rear's lock is held throughout, so
/// a new start's [`expect_rear`] and [`arm_gate`] come before or after.
pub fn drop_gate_of(start: u64) {
    let rear = REAR.lock().unwrap_or_else(|e| e.into_inner());
    if rear.0 == start {
        clear_gate();
    }
}

/// Sets the gate to `channels` as it is, without logging. The assistants'
/// process (the second adapter's) keeps its own gate in step with the
/// core's, which crosses the pipe every feed ([`crate::assist_child`]):
/// its waiting front assistants must see the real gate, but the arming is
/// logged once by the core, not on every feed.
pub fn sync_gate(channels: Vec<String>) {
    *GATE.lock().unwrap_or_else(|e| e.into_inner()) = channels;
}

/// A waited-for channel is confirmed by hand. Returns whether it was one.
pub fn confirm_gate(channel: &str) -> bool {
    let mut g = GATE.lock().unwrap_or_else(|e| e.into_inner());
    let before = g.len();
    g.retain(|c| !c.eq_ignore_ascii_case(channel));
    let was = before != g.len();
    if was {
        tracing::info!(target: LOG_TARGET, "Auracast: a hand-tuned channel is confirmed, {} left", g.len());
    }
    was
}

/// The channels still to be confirmed before the front starts (empty: none)
pub fn gate_pending() -> Vec<String> {
    GATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// No channel is left to confirm (the front may start). Also lets a front
/// assistant tell a held front from a broadcast that never started.
pub(crate) fn gate_ready() -> bool {
    GATE.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// What this adapter broadcasts of `config`: with the rear apart, the
/// front once the rear is up (waits for it, at most [`REAR_WAIT`], while
/// `stopped` says no); `config` as it is otherwise. Err: the rear did not
/// come up (why).
pub fn own_part(
    config: &BroadcastConfig,
    stopped: &dyn Fn() -> bool,
    tick: &mut dyn FnMut(),
) -> Result<BroadcastConfig, String> {
    let Some(front) = config.half(1) else { return Ok(config.clone()) };
    let one = || one_stream(config);
    if rear_state().is_none() {
        return Ok(one());
    }
    let until = Instant::now() + REAR_WAIT;
    loop {
        match rear_state() {
            None => return Ok(one()),
            // The rear is up: start the front once every hand-tuned channel
            // has been confirmed (gate_ready). No time limit on that wait —
            // it is the user's to answer — only on the rear coming up.
            Some(RearState::Up) if gate_ready() => return Ok(front),
            Some(RearState::Up) => {}
            Some(RearState::Failed(why)) => return Err(format!("the rear on the second adapter: {why}")),
            Some(RearState::Starting) => {
                if Instant::now() > until {
                    return Err("the rear on the second adapter did not start in time".into());
                }
            }
        }
        if stopped() {
            return Ok(front);
        }
        // The rear plays while the front waits: keep the broadcast's volume
        // live (its gain reaches the rear, and the Windows volume stays in
        // sync) through the wait, not only once the front starts.
        tick();
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// What this adapter broadcasts once the running broadcast takes `next`
/// (another quality or latency). `apart`: the rear is on the second adapter,
/// whose process is told its half.
pub fn own_part_of_change(next: &BroadcastConfig, apart: bool) -> BroadcastConfig {
    match next.half(1).filter(|_| apart) {
        Some(front) => {
            if let Some(rear) = next.half(0) {
                want_rear(&rear);
            }
            front
        }
        // One adapter sends both: one audio stream
        None => one_stream(next),
    }
}

/// `config` sent whole from one adapter: one audio stream feeds both
/// halves, so the rear takes the front's sample rate
pub fn one_stream(config: &BroadcastConfig) -> BroadcastConfig {
    let mut c = config.clone();
    if c.rear_preset.as_ref().is_some_and(|r| r.sampling_hz != c.preset.sampling_hz) {
        tracing::warn!(target: LOG_TARGET, "Auracast: 5.1 on one adapter: the rear at the front's sample rate");
        c.rear_preset = None;
    }
    c
}

/// The rear's configuration on the pipe ([`BroadcastConfig`] of its half)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireConfig {
    name: String,
    code: Option<[u8; 16]>,
    preset: String,
    presentation_delay_us: u32,
    max_transport_latency_ms: u16,
    rtn: u8,
    layout: String,
    broadcast_id: u32,
}

impl WireConfig {
    pub fn new(c: &BroadcastConfig) -> WireConfig {
        WireConfig {
            name: c.name.clone(),
            code: c.code,
            preset: c.preset.name.clone(),
            presentation_delay_us: c.preset.presentation_delay_us,
            max_transport_latency_ms: c.preset.max_transport_latency_ms,
            rtn: c.preset.rtn,
            layout: c.layout.as_str(),
            broadcast_id: c.broadcast_id,
        }
    }

    /// The preset's name
    pub fn preset(&self) -> &str {
        &self.preset
    }

    /// None: a layout this version does not know
    pub fn layout(&self) -> Option<BroadcastLayout> {
        BroadcastLayout::parse(&self.layout)
    }

    pub fn config(&self) -> Result<BroadcastConfig, String> {
        let mut preset =
            broadcast::find_preset(&self.preset).ok_or_else(|| format!("no configuration \"{}\"", self.preset))?;
        preset.presentation_delay_us = self.presentation_delay_us;
        preset.max_transport_latency_ms = self.max_transport_latency_ms;
        preset.rtn = self.rtn;
        let layout = BroadcastLayout::parse(&self.layout).ok_or_else(|| format!("no layout \"{}\"", self.layout))?;
        Ok(BroadcastConfig {
            name: self.name.clone(),
            code: self.code,
            preset,
            rear_preset: None,
            layout,
            broadcast_id: self.broadcast_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LeBroadcast, broadcast_config};
    use le_audio::broadcast::SingleMode;

    /// The rear ([`REAR`]) and gate ([`GATE`]) are process-wide, so the tests
    /// that touch them run one at a time, each leaving them reset.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn the_rear_crosses_the_pipe_whole() {
        let asked = LeBroadcast {
            name: "Room".into(),
            layout: BroadcastLayout::Single(SingleMode::SurroundPair),
            latency: broadcast::BroadcastLatency::Low,
            ..Default::default()
        };
        let whole = broadcast_config(Some("32_2_2"), &asked).unwrap();
        let rear = whole.half(0).unwrap();
        let wire = WireConfig::new(&rear);
        let back: WireConfig = serde_json::from_str(&serde_json::to_string(&wire).unwrap()).unwrap();
        assert_eq!(back.config().unwrap(), rear);
        assert_eq!(rear.layout, BroadcastLayout::Single(SingleMode::SurroundRear));
    }

    #[test]
    fn the_core_waits_for_the_rear_and_sends_the_front() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let asked = LeBroadcast {
            name: "Room".into(),
            layout: BroadcastLayout::Single(SingleMode::SurroundPair),
            ..Default::default()
        };
        let whole = broadcast_config(None, &asked).unwrap();
        let never = || false;
        // One adapter: both
        expect_rear(false);
        assert_eq!(own_part(&whole, &never, &mut || {}), Ok(whole.clone()));
        // The rear up: the front alone
        let start = expect_rear(true);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            // The process of a broadcast before is not heard
            rear_ended(start - 1);
            set_rear(start, RearState::Up);
        });
        assert_eq!(own_part(&whole, &never, &mut || {}), Ok(whole.half(1).unwrap()));
        t.join().unwrap();
        // Another configuration: the front here, the rear's half for its process
        assert_eq!(wanted_rear(), None);
        assert_eq!(own_part_of_change(&whole, true), whole.half(1).unwrap());
        assert_eq!(wanted_rear().map(|w| w.config()), Some(Ok(whole.half(0).unwrap())));
        // It ended: not started
        rear_ended(start);
        assert!(own_part(&whole, &never, &mut || {}).is_err());
        expect_rear(false);
    }

    #[test]
    fn the_gate_holds_the_front_until_confirmed() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let asked = LeBroadcast {
            name: "Room".into(),
            layout: BroadcastLayout::Single(SingleMode::SurroundPair),
            ..Default::default()
        };
        let whole = broadcast_config(None, &asked).unwrap();
        let start = expect_rear(true);
        // A hand-tuned channel to confirm: the rear is up, but the front is
        // held until it is confirmed (no time limit on that wait)
        arm_gate(vec!["SUB".into()]);
        set_rear(start, RearState::Up);
        assert!(!gate_ready());
        let ticks = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (w, tk) = (whole.clone(), ticks.clone());
        let t = std::thread::spawn(move || {
            let never = || false;
            own_part(&w, &never, &mut || {
                tk.fetch_add(1, Ordering::Relaxed);
            })
        });
        // It spins (ticking) while the gate is pending instead of returning
        std::thread::sleep(Duration::from_millis(250));
        assert!(!t.is_finished(), "the front must wait while the gate is pending");
        assert!(ticks.load(Ordering::Relaxed) > 0, "the broadcast's volume stays live through the wait");
        // Confirmed: the front starts
        assert!(confirm_gate("sub"));
        assert_eq!(t.join().unwrap(), Ok(whole.half(1).unwrap()));
        expect_rear(false);
        arm_gate(Vec::new());
    }

    #[test]
    fn a_late_teardown_leaves_the_next_start_its_gate() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        expect_rear(true);
        arm_gate(vec!["SUB".into()]);
        let old = current_start();
        // Started again while the first one is still being stopped
        expect_rear(true);
        arm_gate(vec!["RL".into()]);
        drop_gate_of(old);
        assert_eq!(gate_pending(), ["RL"]);
        drop_gate_of(current_start());
        assert!(gate_ready());
        expect_rear(false);
    }

    #[test]
    fn confirming_is_case_insensitive_and_a_failed_rear_drops_the_gate() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let start = expect_rear(true);
        arm_gate(vec!["SUB".into(), "RL".into()]);
        assert_eq!(gate_pending().len(), 2);
        assert!(confirm_gate("Sub")); // matches "SUB"
        assert!(!confirm_gate("sub")); // already gone
        assert!(!gate_ready());
        // The rear failing clears the rest: its "Connected" stops waiting for
        // a front that cannot come up
        set_rear(start, RearState::Failed("gone".into()));
        assert!(gate_ready());
        expect_rear(false);
        arm_gate(Vec::new());
    }
}
