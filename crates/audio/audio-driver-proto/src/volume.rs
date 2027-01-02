//! The volume and the mute of a cable's speaker, as Windows sets them.
//!
//! The samples stay at full scale on their way to the app, and every
//! [`PacketHeader`](crate::PacketHeader) says how loud they are meant to be
//! ([`Control::levels`]). The app scales them itself ([`gain`], [`Ramp`]) or
//! hands the volume on to the headphones. The microphone end has nobody to
//! tell, so the driver scales what is recorded there, with the same functions.
//!
//! Integers only: the driver has no floating point.

/// Channels with a volume of their own
pub const CHANNELS: usize = 2;
/// One decibel: levels count in 1/65536 dB, as in KSPROPERTY_AUDIO_VOLUMELEVEL
pub const DECIBEL: i32 = 1 << 16;
/// The loudest level: the samples as they are
pub const MAX_LEVEL: i32 = 0;
/// The lowest level Windows can set. It is silence, as people expect of a
/// slider at its end.
pub const MIN_LEVEL: i32 = -96 * DECIBEL;
/// The step Windows is told
pub const LEVEL_STEP: u32 = DECIBEL as u32 / 8;
/// The level of a channel that is muted or all the way down
pub const SILENT: i32 = i32::MIN;
/// Windows' number for all channels at once (ALL_CHANNELS_ID)
pub const ALL_CHANNELS: u32 = u32::MAX;

/// [`gain`] of a level that changes nothing
pub const UNITY: u32 = 1 << 31;

/// What the volume and the mute element of a speaker are set to
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Control {
    level: [i32; CHANNELS],
    muted: [bool; CHANNELS],
}

/// The places a channel number stands for; None if there is no such channel
fn places(channel: u32) -> Option<core::ops::Range<usize>> {
    if channel == ALL_CHANNELS {
        return Some(0..CHANNELS);
    }
    let one = channel as usize;
    (one < CHANNELS).then_some(one..one + 1)
}

impl Control {
    /// False if there is no such channel. A level out of range becomes the
    /// nearest one in it, as Windows expects.
    pub fn set_level(&mut self, channel: u32, level: i32) -> bool {
        let Some(places) = places(channel) else { return false };
        self.level[places].fill(level.clamp(MIN_LEVEL, MAX_LEVEL));
        true
    }

    /// False if there is no such channel
    pub fn set_mute(&mut self, channel: u32, muted: bool) -> bool {
        let Some(places) = places(channel) else { return false };
        self.muted[places].fill(muted);
        true
    }

    /// The level of a channel, muted or not; for all at once, the first one's
    pub fn level(&self, channel: u32) -> Option<i32> {
        Some(self.level[places(channel)?.start])
    }

    pub fn muted(&self, channel: u32) -> Option<bool> {
        Some(self.muted[places(channel)?.start])
    }

    /// How loud each channel is meant to be: a level, or [`SILENT`]
    pub fn levels(&self) -> [i32; CHANNELS] {
        core::array::from_fn(|i| if self.muted[i] || self.level[i] <= MIN_LEVEL { SILENT } else { self.level[i] })
    }
}

/// log2(10) / 20, times 2^40: a decibel in powers of two
const DECIBEL_LOG2: u64 = 182_624_928_348;
/// 1.0 in the calculation of [`gain`]
const ONE: u128 = 1 << 62;
/// 2^-(1/2), 2^-(1/4), 2^-(1/8) ..., times [`ONE`]
const ROOTS: [u128; 32] = {
    let mut roots = [0; 32];
    let mut last = ONE / 2;
    let mut i = 0;
    while i < roots.len() {
        last = (last * ONE).isqrt();
        roots[i] = last;
        i += 1;
    }
    roots
};

/// What to multiply a sample with at `level`, where [`UNITY`] is 1. Levels
/// above [`MAX_LEVEL`] change nothing.
pub fn gain(level: i32) -> u32 {
    if level >= MAX_LEVEL {
        return UNITY;
    }
    if level <= MIN_LEVEL {
        return 0;
    }
    // The gain is 2^-x; x in units of 2^-40
    let x = (u64::from(level.unsigned_abs()) * DECIBEL_LOG2) >> 16;
    let mut value = ONE >> (x >> 40);
    for (i, root) in ROOTS.iter().enumerate() {
        if x & (1 << (39 - i)) != 0 {
            value = value * root / ONE;
        }
    }
    // From 2^62 to 2^31
    ((value + (1 << 30)) >> 31) as u32
}

/// Brings the gains to new values little by little: a step in the volume is
/// a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ramp {
    now: [u32; CHANNELS],
    /// The most a gain changes from one frame to the next
    step: u32,
}

impl Ramp {
    /// Starts at the levels `levels`. From silence to full volume it takes
    /// 20 ms.
    pub fn new(sample_rate: u32, levels: [i32; CHANNELS]) -> Self {
        Self { now: levels.map(gain), step: UNITY / (sample_rate / 50).max(1) }
    }

    /// The gains of the next frame on the way to `target`
    pub fn next(&mut self, target: [u32; CHANNELS]) -> [u32; CHANNELS] {
        for (now, target) in self.now.iter_mut().zip(target) {
            *now = target.clamp(now.saturating_sub(self.step), now.saturating_add(self.step));
        }
        self.now
    }

    /// Whether every frame from now on stays as it is with this target
    pub fn passes(&self, target: [u32; CHANNELS]) -> bool {
        self.now == [UNITY; CHANNELS] && target == self.now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gain_is_the_decibels_it_stands_for() {
        assert_eq!((gain(0), gain(DECIBEL), gain(i32::MAX)), (UNITY, UNITY, UNITY));
        assert_eq!((gain(MIN_LEVEL), gain(SILENT)), (0, 0));
        for level in (MIN_LEVEL + 1..0).step_by(977) {
            let exact = 10f64.powf(f64::from(level) / 65536.0 / 20.0) * f64::from(UNITY);
            assert!((f64::from(gain(level)) - exact).abs() <= 1.0, "{level}: {} for {exact}", gain(level));
        }
    }

    #[test]
    fn a_louder_level_is_never_quieter() {
        let gains = (MIN_LEVEL..=0).step_by(LEVEL_STEP as usize).map(gain);
        assert!(gains.clone().zip(gains.skip(1)).all(|(a, b)| a < b));
    }

    #[test]
    fn one_channel_or_all_of_them() {
        let mut c = Control::default();
        assert_eq!(c.levels(), [0, 0]);
        assert!(c.set_level(1, -6 * DECIBEL));
        assert_eq!((c.level(0), c.level(1), c.level(ALL_CHANNELS)), (Some(0), Some(-6 * DECIBEL), Some(0)));
        assert!(c.set_level(ALL_CHANNELS, -3 * DECIBEL));
        assert_eq!(c.levels(), [-3 * DECIBEL; 2]);
        assert!(c.set_mute(0, true));
        assert_eq!(c.levels(), [SILENT, -3 * DECIBEL]);
        // The mute keeps the level
        assert_eq!((c.level(0), c.muted(0), c.muted(1)), (Some(-3 * DECIBEL), Some(true), Some(false)));
        assert!(c.set_mute(ALL_CHANNELS, false));
        assert_eq!(c.levels(), [-3 * DECIBEL; 2]);
        let before = c;
        assert!(!c.set_level(2, 0) && !c.set_mute(2, true));
        assert_eq!((c, c.level(2), c.muted(2)), (before, None, None));
    }

    #[test]
    fn levels_out_of_range() {
        let mut c = Control::default();
        assert!(c.set_level(0, 5 * DECIBEL) && c.set_level(1, i32::MIN));
        assert_eq!((c.level(0), c.level(1)), (Some(0), Some(MIN_LEVEL)));
        assert_eq!(c.levels(), [0, SILENT]);
    }

    #[test]
    fn a_ramp_reaches_its_target_and_stays() {
        let mut r = Ramp::new(48_000, [0, 0]);
        assert!(r.passes([UNITY; 2]));
        let target = [0, gain(-20 * DECIBEL)];
        assert!(!r.passes(target));
        let mut last = [UNITY; 2];
        for _ in 0..961 {
            let next = r.next(target);
            assert!(next[0] <= last[0] && next[1] <= last[1] && last[0] - next[0] <= UNITY / 960);
            last = next;
        }
        assert_eq!(last, target);
        (0..961).for_each(|_| _ = r.next([UNITY; 2]));
        assert!(r.passes([UNITY; 2]));
    }
}
