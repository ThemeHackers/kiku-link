//! What the player does, as the headphones are told over AVRCP. They choose
//! between play and pause by it. Windows does not say, so it goes by the
//! captured audio: a loopback capture gets none while nothing plays.

use std::time::Duration;

use bt_engine::Time;
use bt_proto::avrcp::{PlaybackStatus, operation};

/// How often the audio is looked at
const TICK: Duration = Duration::from_secs(1);
/// Ticks without audio until the player counts as paused
const IDLE_TICKS: u32 = 2;
/// The player's time to react to a button, whose state is told at once
const HOLD: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub struct Playback {
    status: PlaybackStatus,
    /// While a device's AVRCP is up
    next_tick: Option<Time>,
    /// Frames captured at the last tick
    frames: u64,
    idle_ticks: u32,
    hold_until: Time,
}

fn name(s: PlaybackStatus) -> &'static str {
    match s {
        PlaybackStatus::Stopped => "stopped",
        PlaybackStatus::Playing => "playing",
        PlaybackStatus::Paused => "paused",
    }
}

impl Playback {
    /// AVRCP is up: nothing has played for this device yet
    pub fn start(&mut self, now: Time, frames: u64) {
        *self = Playback { next_tick: Some(now + TICK), frames, ..Playback::default() };
    }

    pub fn stop(&mut self) {
        self.next_tick = None;
    }

    pub fn next_tick(&self) -> Option<Time> {
        self.next_tick
    }

    fn set(&mut self, status: PlaybackStatus, why: &str) -> Option<PlaybackStatus> {
        let before = std::mem::replace(&mut self.status, status);
        (before != status).then(|| {
            tracing::info!("AVRCP playback status {} -> {} ({why})", name(before), name(status));
            status
        })
    }

    /// A button that was passed on to the player. Gives the new status.
    pub fn on_button(&mut self, now: Time, op: u8, frames: u64) -> Option<PlaybackStatus> {
        let status = match op {
            operation::PLAY => PlaybackStatus::Playing,
            operation::PAUSE => PlaybackStatus::Paused,
            operation::STOP => PlaybackStatus::Stopped,
            _ => return None,
        };
        self.hold_until = now + HOLD;
        self.idle_ticks = 0;
        self.frames = frames;
        self.set(status, "button")
    }

    /// Looks at the audio when it is time to. Gives the new status.
    pub fn on_timeout(&mut self, now: Time, frames: u64) -> Option<PlaybackStatus> {
        self.next_tick.take_if(|t| *t <= now)?;
        self.next_tick = Some(now + TICK);
        let audio = std::mem::replace(&mut self.frames, frames) != frames;
        self.idle_ticks = if audio { 0 } else { self.idle_ticks.saturating_add(1) };
        if now < self.hold_until {
            None
        } else if audio {
            self.set(PlaybackStatus::Playing, "audio")
        } else if self.idle_ticks >= IDLE_TICKS && self.status == PlaybackStatus::Playing {
            self.set(PlaybackStatus::Paused, "no audio")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_follows_the_audio_and_the_buttons() {
        use PlaybackStatus::{Paused, Playing};
        let mut p = Playback::default();
        assert_eq!(p.on_timeout(TICK, 5), None);
        p.start(Time::ZERO, 5);
        let mut now = Time::ZERO;
        let mut tick = |p: &mut Playback, frames| {
            now += TICK;
            p.on_timeout(now, frames)
        };
        assert_eq!(tick(&mut p, 5), None);
        assert_eq!(tick(&mut p, 6), Some(Playing));
        assert_eq!(tick(&mut p, 7), None);
        assert_eq!((tick(&mut p, 7), tick(&mut p, 7)), (None, Some(Paused)));
        // A button counts at once, and for a while more than the audio
        assert_eq!(p.on_button(5 * TICK, operation::PLAY, 7), Some(Playing));
        assert_eq!(p.on_button(5 * TICK, operation::FORWARD, 7), None);
        assert_eq!((tick(&mut p, 7), tick(&mut p, 7), tick(&mut p, 7)), (None, None, Some(Paused)));
        p.stop();
        assert_eq!((tick(&mut p, 9), p.next_tick()), (None, None));
    }
}
