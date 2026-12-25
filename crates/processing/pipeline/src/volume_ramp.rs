//! Lock-free smooth volume fade-in after extended silence or initial headphone
//! connect. Applied on the encode thread without altering the system/AVRCP
//! volume slider so there are zero initial audio spikes and zero slider jumps.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::convert::SampleType;

pub const DEFAULT_IDLE_SECONDS: u16 = 30;
pub const DEFAULT_RAMP_MS: u16 = 3000;
pub const DEFAULT_START_PERCENT: u8 = 10;

/// Peak amplitude at or below which input audio counts as silent (~ -66 dBFS).
const SILENCE_PEAK: f32 = 0.0005;
/// Peak amplitude above which paused/armed audio is treated as playback resuming (~ -60 dBFS).
const WAKE_PEAK: f32 = 0.001;
/// Sustained non-silent audio duration required to begin ramping (prevents clicks from disarming).
const WAKE_CONFIRM_MS: u64 = 15;
/// Silence duration during a short (< 2 s) notification ping that re-arms immediately.
const REARM_SILENCE_SECONDS: u64 = 2;
const BRIEF_BURST_SECONDS: u64 = 2;
/// Exponential smoothing time constant (5 ms) for click-free transitions.
const SLEW_SECONDS: f32 = 0.005;
const SNAP: f32 = 1e-4;

/// User-facing soft volume ramp configuration per device profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeRampSettings {
    pub enabled: bool,
    /// Continuous silence (seconds, 5..=3600) before arming.
    pub idle_seconds: u16,
    /// Fade-in duration (milliseconds, 500..=30000) to return to full level.
    pub ramp_ms: u16,
    /// Perceived starting volume percent (0..=90) when resuming playback.
    pub start_percent: u8,
    /// Arm once on fresh headphone connection.
    pub arm_on_connect: bool,
}

impl Default for VolumeRampSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            idle_seconds: DEFAULT_IDLE_SECONDS,
            ramp_ms: DEFAULT_RAMP_MS,
            start_percent: DEFAULT_START_PERCENT,
            arm_on_connect: true,
        }
    }
}

impl VolumeRampSettings {
    pub fn clamped(mut self) -> Self {
        self.idle_seconds = self.idle_seconds.clamp(5, 3600);
        self.ramp_ms = self.ramp_ms.clamp(500, 30000);
        self.start_percent = self.start_percent.min(90);
        self
    }

    fn pack(self) -> u64 {
        let s = self.clamped();
        u64::from(s.idle_seconds)
            | (u64::from(s.ramp_ms) << 16)
            | (u64::from(s.start_percent) << 32)
            | (u64::from(s.enabled) << 40)
            | (u64::from(s.arm_on_connect) << 41)
    }

    fn unpack(raw: u64) -> Self {
        Self {
            idle_seconds: (raw as u16).clamp(5, 3600),
            ramp_ms: ((raw >> 16) as u16).clamp(500, 30000),
            start_percent: ((raw >> 32) as u8).min(90),
            enabled: ((raw >> 40) & 1) != 0,
            arm_on_connect: ((raw >> 41) & 1) != 0,
        }
    }
}

/// Shared lock-free handle updated from control threads and read on encode threads.
#[derive(Clone, Debug)]
pub struct VolumeRampHandle {
    raw: Arc<AtomicU64>,
    bypass: Arc<AtomicBool>,
    arm_pending: Arc<AtomicBool>,
}

impl Default for VolumeRampHandle {
    fn default() -> Self {
        Self {
            raw: Arc::new(AtomicU64::new(VolumeRampSettings::default().pack())),
            bypass: Arc::new(AtomicBool::new(false)),
            arm_pending: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl VolumeRampHandle {
    pub fn set(&self, settings: VolumeRampSettings) {
        self.raw.store(settings.pack(), Ordering::Relaxed);
    }

    pub fn get(&self) -> VolumeRampSettings {
        VolumeRampSettings::unpack(self.raw.load(Ordering::Relaxed))
    }

    /// Bypasses ramping temporarily (e.g. while playing measurement test tones).
    pub fn set_bypass(&self, bypass: bool) {
        self.bypass.store(bypass, Ordering::Relaxed);
    }

    pub fn bypass(&self) -> bool {
        self.bypass.load(Ordering::Relaxed)
    }

    /// Marks the next fresh stream session to start armed (when enabled + `arm_on_connect`).
    pub fn arm(&self) {
        self.arm_pending.store(true, Ordering::Release);
    }

    pub fn clear_arm(&self) {
        self.arm_pending.store(false, Ordering::Release);
    }

    fn take_arm(&self) -> bool {
        self.arm_pending.swap(false, Ordering::AcqRel)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RampStage {
    /// Disabled or bypassed (unity pass-through).
    Off,
    /// Playing at full level while counting continuous silence until `idle_seconds`.
    Monitoring,
    /// Extended silence reached (or fresh connect): attenuating output down to `start_percent`.
    Armed,
    /// Playback resumed: smoothly fading from `start_percent` up to 100%.
    Ramping,
}

#[inline]
fn start_gain(start_percent: u8) -> f32 {
    let p = f32::from(start_percent.min(90)) / 100.0;
    p * p
}

#[inline]
fn curve_gain(start_percent: u8, pos: u64, total: u64) -> f32 {
    let p0 = f32::from(start_percent.min(90)) / 100.0;
    let t = if total == 0 { 1.0 } else { (pos as f32 / total as f32).clamp(0.0, 1.0) };
    let s = p0 + (1.0 - p0) * t;
    s * s
}

#[inline]
fn read_sample_abs(raw: &[u8], idx: usize, sample: SampleType) -> f32 {
    let b = sample.bytes();
    let at = idx * b;
    match sample {
        SampleType::F32 => f32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]).abs(),
        SampleType::I16 => (f32::from(i16::from_le_bytes([raw[at], raw[at + 1]])) / 32768.0).abs(),
        SampleType::I32 => {
            (i32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]) as f32 / 2_147_483_648.0).abs()
        }
    }
}

/// Encode-thread soft volume ramp processor.
#[derive(Debug)]
pub struct VolumeRampProcessor {
    handle: VolumeRampHandle,
    sample_rate: u32,
    settings: VolumeRampSettings,
    bypass: bool,
    stage: RampStage,
    silent_frames: u64,
    wake_frames: u64,
    active_frames: u64,
    ramp_pos: u64,
    current_gain: f32,
    slew_step: f32,
}

impl VolumeRampProcessor {
    pub fn new(handle: VolumeRampHandle, sample_rate: u32) -> Self {
        let rate = sample_rate.max(1);
        let settings = handle.get();
        let bypass = handle.bypass();
        let pending = handle.take_arm();
        let armed = settings.enabled && !bypass && settings.arm_on_connect && pending;
        let (stage, current_gain) = if !settings.enabled || bypass {
            (RampStage::Off, 1.0)
        } else if armed {
            (RampStage::Armed, start_gain(settings.start_percent))
        } else {
            (RampStage::Monitoring, 1.0)
        };
        let slew_frames = (rate as f32 * SLEW_SECONDS).max(1.0);
        Self {
            handle,
            sample_rate: rate,
            settings,
            bypass,
            stage,
            silent_frames: 0,
            wake_frames: 0,
            active_frames: 0,
            ramp_pos: 0,
            current_gain,
            slew_step: 1.0 - (-1.0 / slew_frames).exp(),
        }
    }

    pub fn stage(&self) -> RampStage {
        self.stage
    }

    pub fn current_gain(&self) -> f32 {
        self.current_gain
    }

    /// True when the audio samples can bypass float gain multiplication without losing state.
    pub fn is_passthrough(&self) -> bool {
        matches!(self.stage, RampStage::Off | RampStage::Monitoring) && self.current_gain == 1.0
    }

    /// Refreshes settings and bypass/arm signals once per audio block; returns true while enabled or slewing.
    pub fn refresh(&mut self) -> bool {
        let next = self.handle.get();
        let bypass = self.handle.bypass();
        let pending = self.handle.take_arm();
        if !next.enabled || bypass {
            self.stage = RampStage::Off;
            self.silent_frames = 0;
            self.wake_frames = 0;
            self.active_frames = 0;
            self.ramp_pos = 0;
        } else if pending && next.arm_on_connect {
            self.stage = RampStage::Armed;
            self.silent_frames = 0;
            self.wake_frames = 0;
            self.active_frames = 0;
            self.ramp_pos = 0;
        } else if self.stage == RampStage::Off {
            self.stage = RampStage::Monitoring;
            self.silent_frames = 0;
            self.wake_frames = 0;
            self.active_frames = 0;
            self.ramp_pos = 0;
        }
        self.settings = next;
        self.bypass = bypass;
        !self.is_passthrough() || self.stage == RampStage::Monitoring
    }

    /// Observes raw PCM frames while in `Monitoring` (unity pass-through) so normal playback
    /// stays bit-exact; stops scanning as soon as silence arms the ramp.
    pub fn observe_raw(&mut self, raw: &[u8], sample: SampleType, channels: usize) {
        if self.stage != RampStage::Monitoring || self.current_gain != 1.0 || channels == 0 || sample.bytes() == 0 {
            return;
        }
        let frame_bytes = channels * sample.bytes();
        let frames = raw.len() / frame_bytes;
        for f in 0..frames {
            let mut peak = 0.0f32;
            let base = f * channels;
            for c in 0..channels {
                let v = read_sample_abs(raw, base + c, sample);
                if v > peak {
                    peak = v;
                }
            }
            self.step_frame(peak);
            if self.stage != RampStage::Monitoring {
                break;
            }
        }
    }

    fn step_frame(&mut self, peak: f32) -> f32 {
        let rate = u64::from(self.sample_rate.max(1));
        let idle_target = u64::from(self.settings.idle_seconds) * rate;
        let ramp_total = ((u64::from(self.settings.ramp_ms) * rate) / 1000).max(1);
        let wake_target = (rate * WAKE_CONFIRM_MS / 1000).max(1);
        let rearm_silence = rate * REARM_SILENCE_SECONDS;
        let brief_limit = rate * BRIEF_BURST_SECONDS;

        let target = match self.stage {
            RampStage::Off => 1.0,
            RampStage::Monitoring => {
                if peak <= SILENCE_PEAK {
                    self.silent_frames = self.silent_frames.saturating_add(1);
                    if self.silent_frames >= idle_target {
                        self.stage = RampStage::Armed;
                        let g = start_gain(self.settings.start_percent);
                        self.current_gain = g;
                        self.silent_frames = 0;
                        self.wake_frames = 0;
                        self.active_frames = 0;
                        self.ramp_pos = 0;
                        tracing::debug!(
                            "volume ramp: armed after {} s of continuous silence",
                            self.settings.idle_seconds
                        );
                        g
                    } else {
                        1.0
                    }
                } else {
                    self.silent_frames = 0;
                    1.0
                }
            }
            RampStage::Armed => {
                if peak > WAKE_PEAK {
                    self.wake_frames = self.wake_frames.saturating_add(1);
                    self.silent_frames = 0;
                    if self.wake_frames >= wake_target {
                        self.stage = RampStage::Ramping;
                        self.ramp_pos = 0;
                        self.active_frames = 0;
                        self.silent_frames = 0;
                        tracing::debug!(
                            "volume ramp: fading up from {}% over {} ms",
                            self.settings.start_percent,
                            self.settings.ramp_ms
                        );
                    }
                } else {
                    self.wake_frames = 0;
                }
                start_gain(self.settings.start_percent)
            }
            RampStage::Ramping => {
                self.ramp_pos = self.ramp_pos.saturating_add(1);
                self.active_frames = self.active_frames.saturating_add(1);
                if peak <= SILENCE_PEAK {
                    self.silent_frames = self.silent_frames.saturating_add(1);
                    if self.active_frames.saturating_sub(self.silent_frames) < brief_limit
                        && self.silent_frames >= rearm_silence
                    {
                        self.stage = RampStage::Armed;
                        self.current_gain = start_gain(self.settings.start_percent);
                        self.silent_frames = 0;
                        self.wake_frames = 0;
                        self.active_frames = 0;
                        self.ramp_pos = 0;
                        tracing::debug!("volume ramp: brief sound ended, re-armed");
                    }
                } else {
                    self.silent_frames = 0;
                }
                if self.stage == RampStage::Armed {
                    start_gain(self.settings.start_percent)
                } else if self.ramp_pos >= ramp_total {
                    self.stage = RampStage::Monitoring;
                    self.silent_frames = 0;
                    self.wake_frames = 0;
                    self.active_frames = 0;
                    self.ramp_pos = 0;
                    tracing::debug!("volume ramp: full volume reached");
                    1.0
                } else {
                    curve_gain(self.settings.start_percent, self.ramp_pos, ramp_total)
                }
            }
        };

        if self.current_gain != target {
            self.current_gain += (target - self.current_gain) * self.slew_step;
            if (target - self.current_gain).abs() < SNAP {
                self.current_gain = target;
            }
        }
        self.current_gain
    }

    /// Processes an interleaved float slice in-place.
    pub fn apply_slice(&mut self, buf: &mut [f32], channels: usize) {
        if channels == 0 || (self.stage == RampStage::Off && self.current_gain == 1.0) {
            return;
        }
        for frame in buf.chunks_exact_mut(channels) {
            self.apply_frame(frame);
        }
    }

    /// Processes a single float frame (all active channels share one smooth envelope gain).
    pub fn apply_frame(&mut self, frame: &mut [f32]) {
        if self.stage == RampStage::Off && self.current_gain == 1.0 {
            return;
        }
        let peak = frame.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
        let g = self.step_frame(peak);
        if g != 1.0 {
            for s in frame.iter_mut() {
                *s *= g;
            }
        }
    }

    /// Resets transient counters (e.g. after LE stream pause/reconfigure), returning to monitoring or armed.
    pub fn reset(&mut self) {
        self.refresh();
        self.silent_frames = 0;
        self.wake_frames = 0;
        self.active_frames = 0;
        self.ramp_pos = 0;
        self.current_gain = match self.stage {
            RampStage::Armed => start_gain(self.settings.start_percent),
            _ => 1.0,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_pack_clamps_and_round_trips() {
        let h = VolumeRampHandle::default();
        assert_eq!(
            h.get(),
            VolumeRampSettings {
                enabled: false,
                idle_seconds: 30,
                ramp_ms: 3000,
                start_percent: 10,
                arm_on_connect: true
            }
        );
        h.set(VolumeRampSettings {
            enabled: true,
            idle_seconds: 1,
            ramp_ms: 50,
            start_percent: 99,
            arm_on_connect: false,
        });
        assert_eq!(
            h.get(),
            VolumeRampSettings {
                enabled: true,
                idle_seconds: 5,
                ramp_ms: 500,
                start_percent: 90,
                arm_on_connect: false
            }
        );
        h.set(VolumeRampSettings {
            enabled: true,
            idle_seconds: 9999,
            ramp_ms: 60000,
            start_percent: 0,
            arm_on_connect: true,
        });
        assert_eq!(
            h.get(),
            VolumeRampSettings {
                enabled: true,
                idle_seconds: 3600,
                ramp_ms: 30000,
                start_percent: 0,
                arm_on_connect: true
            }
        );
    }

    #[test]
    fn silence_arms_then_playback_ramps_smoothly_to_unity() {
        let h = VolumeRampHandle::default();
        h.set(VolumeRampSettings {
            enabled: true,
            idle_seconds: 5,
            ramp_ms: 500,
            start_percent: 10,
            arm_on_connect: false,
        });
        let rate = 1000;
        let mut p = VolumeRampProcessor::new(h, rate);
        assert_eq!(p.stage(), RampStage::Monitoring);

        // 4 seconds of silence stays Monitoring (below 5 s threshold)
        let mut sil = vec![0.0f32; 4000 * 2];
        p.apply_slice(&mut sil, 2);
        assert_eq!(p.stage(), RampStage::Monitoring);

        // 1 more second of silence crosses 5 s and arms at start level (10% -> 0.01)
        let mut sil2 = vec![0.0f32; 1000 * 2];
        p.apply_slice(&mut sil2, 2);
        assert_eq!(p.stage(), RampStage::Armed);
        assert!((p.current_gain() - 0.01).abs() < 0.01, "{}", p.current_gain());

        // Single brief 2 ms click stays Armed
        let mut click = vec![0.5f32; 2 * 2];
        p.apply_slice(&mut click, 2);
        assert_eq!(p.stage(), RampStage::Armed);
        assert!(click[0] < 0.02, "first click attenuated: {}", click[0]);

        // Sustained audio (> 15 ms) begins smooth fade-in over 500 ms back to 1.0
        let mut music = vec![1.0f32; 600 * 2];
        p.apply_slice(&mut music, 2);
        assert_eq!(p.stage(), RampStage::Monitoring);
        assert!(music[0] < 0.05, "resumed gently: {}", music[0]);
        assert!(music[300 * 2] > music[0] && music[300 * 2] < 0.9, "mid-ramp rising: {}", music[300 * 2]);
        assert!((music.last().copied().unwrap() - 1.0).abs() < 0.02, "ended at unity: {}", music.last().unwrap());
    }

    #[test]
    fn arm_on_connect_starts_armed_once_and_does_not_repeat_on_rebuild() {
        let h = VolumeRampHandle::default();
        h.set(VolumeRampSettings {
            enabled: true,
            idle_seconds: 30,
            ramp_ms: 1000,
            start_percent: 20,
            arm_on_connect: true,
        });
        h.arm();

        let first = VolumeRampProcessor::new(h.clone(), 48_000);
        assert_eq!(first.stage(), RampStage::Armed);
        assert!((first.current_gain() - 0.04).abs() < 1e-6);

        let rebuilt = VolumeRampProcessor::new(h, 48_000);
        assert_eq!(rebuilt.stage(), RampStage::Monitoring);
        assert_eq!(rebuilt.current_gain(), 1.0);
    }

    #[test]
    fn short_notification_during_idle_rearms_after_two_seconds() {
        let h = VolumeRampHandle::default();
        h.set(VolumeRampSettings {
            enabled: true,
            idle_seconds: 30,
            ramp_ms: 5000,
            start_percent: 10,
            arm_on_connect: true,
        });
        h.arm();
        let rate = 1000;
        let mut p = VolumeRampProcessor::new(h, rate);
        assert_eq!(p.stage(), RampStage::Armed);

        // 300 ms chime enters Ramping slightly then stops
        let mut chime = vec![0.4f32; 300 * 2];
        p.apply_slice(&mut chime, 2);
        assert_eq!(p.stage(), RampStage::Ramping);

        // 2 s of silence re-arms immediately instead of waiting full 30 s
        let mut quiet = vec![0.0f32; 2100 * 2];
        p.apply_slice(&mut quiet, 2);
        assert_eq!(p.stage(), RampStage::Armed);
    }

    #[test]
    fn bypass_and_disabled_return_cleanly_to_unity_without_pop() {
        let h = VolumeRampHandle::default();
        h.set(VolumeRampSettings {
            enabled: true,
            idle_seconds: 30,
            ramp_ms: 3000,
            start_percent: 10,
            arm_on_connect: true,
        });
        h.arm();
        let mut p = VolumeRampProcessor::new(h.clone(), 1000);
        assert_eq!(p.stage(), RampStage::Armed);

        h.set_bypass(true);
        assert!(p.refresh());
        assert_eq!(p.stage(), RampStage::Off);

        let mut tone = vec![1.0f32; 60 * 2];
        p.apply_slice(&mut tone, 2);
        assert!(tone[0] < 0.5 && tone.last().copied().unwrap() > 0.99);
        assert!(p.is_passthrough());
    }

    #[test]
    fn observe_raw_triggers_armed_and_preserves_initial_attenuation() {
        let h = VolumeRampHandle::default();
        h.set(VolumeRampSettings {
            enabled: true,
            idle_seconds: 5,
            ramp_ms: 500,
            start_percent: 10,
            arm_on_connect: false,
        });
        let mut p = VolumeRampProcessor::new(h, 1000);
        assert!(p.is_passthrough());

        // 5000 silent stereo i16 frames -> observe_raw transitions Monitoring -> Armed
        let raw_sil = vec![0u8; 5000 * 2 * 2];
        p.observe_raw(&raw_sil, SampleType::I16, 2);
        assert_eq!(p.stage(), RampStage::Armed);
        assert!(!p.is_passthrough());
        assert!((p.current_gain() - 0.01).abs() < 1e-6);

        // Next music buffer is smoothed starting near start_gain
        let mut music = vec![1.0f32; 40 * 2];
        p.apply_slice(&mut music, 2);
        assert_eq!(p.stage(), RampStage::Ramping);
        assert!(music[0] < 0.02);
    }
}
