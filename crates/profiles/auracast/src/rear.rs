//! A layout sent as two broadcasts on two adapters (5.1 as
//! `single_5_1_pair`: the front on one, the rear and the subwoofer on the
//! other): how the rear's process is doing, what this adapter sends, and the
//! rear's configuration as it crosses the pipe to that process.

use std::sync::Mutex;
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
    let mut guard = REAR.lock().unwrap_or_else(|e| e.into_inner());
    let current = guard.0 == start;
    let rear = &mut guard.1;
    if current && rear.is_some() {
        match &state {
            RearState::Up => tracing::info!(target: LOG_TARGET, "Auracast: the rear (5.1) is on the second adapter"),
            RearState::Failed(why) => {
                tracing::warn!(target: LOG_TARGET, "Auracast: the rear (5.1) on the second adapter: {why}")
            }
            RearState::Starting => {}
        }
        *rear = Some(state);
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

/// The process of start `start` ended: a rear starting or up is gone
pub fn rear_ended(start: u64) {
    let mut rear = REAR.lock().unwrap_or_else(|e| e.into_inner());
    if rear.0 == start && matches!(rear.1, Some(RearState::Starting | RearState::Up)) {
        rear.1 = Some(RearState::Failed("the second adapter's process ended".into()));
    }
}

/// What this adapter broadcasts of `config`: with the rear apart, the
/// front once the rear is up (waits for it, at most [`REAR_WAIT`], while
/// `stopped` says no); `config` as it is otherwise. Err: the rear did not
/// come up (why).
pub fn own_part(config: &BroadcastConfig, stopped: &dyn Fn() -> bool) -> Result<BroadcastConfig, String> {
    let Some(front) = config.half(1) else { return Ok(config.clone()) };
    let one = || one_stream(config);
    if rear_state().is_none() {
        return Ok(one());
    }
    let until = Instant::now() + REAR_WAIT;
    loop {
        match rear_state() {
            None => return Ok(one()),
            Some(RearState::Up) => return Ok(front),
            Some(RearState::Failed(why)) => return Err(format!("the rear on the second adapter: {why}")),
            Some(RearState::Starting) => {}
        }
        if stopped() {
            return Ok(front);
        }
        if Instant::now() > until {
            return Err("the rear on the second adapter did not start in time".into());
        }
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
        let asked = LeBroadcast {
            name: "Room".into(),
            layout: BroadcastLayout::Single(SingleMode::SurroundPair),
            ..Default::default()
        };
        let whole = broadcast_config(None, &asked).unwrap();
        let never = || false;
        // One adapter: both
        expect_rear(false);
        assert_eq!(own_part(&whole, &never), Ok(whole.clone()));
        // The rear up: the front alone
        let start = expect_rear(true);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            // The process of a broadcast before is not heard
            rear_ended(start - 1);
            set_rear(start, RearState::Up);
        });
        assert_eq!(own_part(&whole, &never), Ok(whole.half(1).unwrap()));
        t.join().unwrap();
        // Another configuration: the front here, the rear's half for its process
        assert_eq!(wanted_rear(), None);
        assert_eq!(own_part_of_change(&whole, true), whole.half(1).unwrap());
        assert_eq!(wanted_rear().map(|w| w.config()), Some(Ok(whole.half(0).unwrap())));
        // It ended: not started
        rear_ended(start);
        assert!(own_part(&whole, &never).is_err());
        expect_rear(false);
    }
}
