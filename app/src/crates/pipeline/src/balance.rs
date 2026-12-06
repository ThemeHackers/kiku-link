//! Lock-free stereo channel balance, mono downmix, and L/R swap applied on
//! the encode thread before quantization/resampling.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// User-facing channel adjustment parameters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BalanceSettings {
    /// -100 (full Left, Right attenuated) .. 0 (center) .. 100 (full Right, Left attenuated).
    pub balance: i8,
    /// Sums stereo to `(L + R) / 2` on both channels.
    pub mono: bool,
    /// Swaps front-left and front-right before balance/mono.
    pub swap: bool,
}

impl BalanceSettings {
    pub fn clamped(mut self) -> Self {
        self.balance = self.balance.clamp(-100, 100);
        self
    }

    pub fn is_neutral(self) -> bool {
        self.balance == 0 && !self.mono && !self.swap
    }

    fn pack(self) -> u32 {
        let clamped = self.clamped();
        let b = (i16::from(clamped.balance) + 100) as u32;
        b | (u32::from(clamped.mono) << 8) | (u32::from(clamped.swap) << 9)
    }

    fn unpack(raw: u32) -> Self {
        let b = ((raw & 0xFF) as i16 - 100).clamp(-100, 100) as i8;
        BalanceSettings { balance: b, mono: (raw & (1 << 8)) != 0, swap: (raw & (1 << 9)) != 0 }
    }
}

/// Shared handle updated from control/UI threads and read without locks on the encode thread.
#[derive(Clone, Debug)]
pub struct BalanceHandle(Arc<AtomicU32>);

impl Default for BalanceHandle {
    fn default() -> Self {
        BalanceHandle(Arc::new(AtomicU32::new(BalanceSettings::default().pack())))
    }
}

impl BalanceHandle {
    pub fn set(&self, settings: BalanceSettings) {
        self.0.store(settings.pack(), Ordering::Relaxed);
    }

    pub fn get(&self) -> BalanceSettings {
        BalanceSettings::unpack(self.0.load(Ordering::Relaxed))
    }
}

#[inline]
pub(crate) fn apply_pair(l: &mut f32, r: &mut f32, s: BalanceSettings) {
    if s.swap {
        std::mem::swap(l, r);
    }
    if s.mono {
        let m = 0.5 * (*l + *r);
        *l = m;
        *r = m;
    }
    if s.balance > 0 {
        *l *= 1.0 - f32::from(s.balance) / 100.0;
    } else if s.balance < 0 {
        *r *= 1.0 + f32::from(s.balance) / 100.0;
    }
}

/// Encode-thread processor wrapping [`BalanceHandle`].
pub struct BalanceProcessor {
    handle: BalanceHandle,
    cached: BalanceSettings,
}

impl BalanceProcessor {
    pub fn new(handle: BalanceHandle) -> BalanceProcessor {
        let cached = handle.get();
        BalanceProcessor { handle, cached }
    }

    pub fn refresh(&mut self) -> bool {
        self.cached = self.handle.get();
        !self.cached.is_neutral()
    }

    pub fn active(&self) -> bool {
        !self.cached.is_neutral()
    }

    pub fn process_slice(&self, buf: &mut [f32], channels: usize) {
        let s = self.cached;
        if s.is_neutral() {
            return;
        }
        if channels == 2 {
            let (frames, _) = buf.as_chunks_mut::<2>();
            for [l, r] in frames {
                apply_pair(l, r, s);
            }
        } else {
            // Mono output path already mixed channels or takes single lane; apply attenuation if panned.
            let gain = if s.balance > 0 {
                1.0 - f32::from(s.balance) / 100.0
            } else if s.balance < 0 {
                1.0 + f32::from(s.balance) / 100.0
            } else {
                1.0
            };
            if gain != 1.0 {
                for v in buf.iter_mut() {
                    *v *= gain;
                }
            }
        }
    }

    pub fn apply_lanes(&self, lanes: &mut [f32]) {
        if self.cached.is_neutral() || lanes.len() < 2 {
            return;
        }
        let (mut l, mut r) = (lanes[0], lanes[1]);
        apply_pair(&mut l, &mut r, self.cached);
        lanes[0] = l;
        lanes[1] = r;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_round_trips_and_clamps() {
        let h = BalanceHandle::default();
        assert!(h.get().is_neutral());
        h.set(BalanceSettings { balance: -120, mono: true, swap: true });
        assert_eq!(h.get(), BalanceSettings { balance: -100, mono: true, swap: true });
        h.set(BalanceSettings { balance: 127, mono: false, swap: false });
        assert_eq!(h.get(), BalanceSettings { balance: 100, mono: false, swap: false });
    }

    #[test]
    fn swap_mono_and_balance_transform_stereo_pairs() {
        let h = BalanceHandle::default();
        let mut p = BalanceProcessor::new(h.clone());

        h.set(BalanceSettings { balance: 0, mono: false, swap: true });
        assert!(p.refresh());
        let mut s = [0.2, 0.8];
        p.process_slice(&mut s, 2);
        assert!((s[0] - 0.8).abs() < 1e-6 && (s[1] - 0.2).abs() < 1e-6);

        h.set(BalanceSettings { balance: 50, mono: true, swap: false });
        assert!(p.refresh());
        let mut m = [0.2, 0.8];
        p.process_slice(&mut m, 2);
        // Mono sum = 0.5 each; +50 balance halves left to 0.25, keeps right at 0.5
        assert!((m[0] - 0.25).abs() < 1e-6 && (m[1] - 0.5).abs() < 1e-6);
    }
}
