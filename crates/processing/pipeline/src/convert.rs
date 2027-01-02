//! Sample format conversion, TPDF dithering, and ITU-R BS.775 multichannel
//! downmix for the A2DP and LE Audio encode threads.
//!
//! - Exact bit-depth matches (`I16 -> I16`, `I32 -> I32`) on mono/stereo stay
//!   bit-exact with zero dither or float round-trip.
//! - Bit-depth reduction to 16-bit (`F32 -> I16`, `I32 -> I16`) uses proper
//!   round-to-nearest-even and optional TPDF (triangular PDF) dithering with
//!   digital-silence auto-black so correlated quantization distortion is
//!   eliminated while pure silence stays exact zero.
//! - Stereo -> mono properly sums `0.5 * (L + R)` instead of dropping R.
//! - Multichannel (> 2 ch) downmixes via ITU-R BS.775 (`FL/FR`, `FC` at -3 dB,
//!   surrounds/rears at -3 dB, `LFE` at -6 dB) with layout-aware handling for
//!   3.0, 4.0 (quad), 5.0, 5.1, 6.1, and 7.1 streams.

use std::f32::consts::FRAC_1_SQRT_2;

/// Sample type of captured audio
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleType {
    F32,
    I16,
    /// 32-bit signed (24-bit audio MSB-aligned)
    I32,
}

impl SampleType {
    pub fn bytes(self) -> usize {
        match self {
            SampleType::I16 => 2,
            SampleType::F32 | SampleType::I32 => 4,
        }
    }
}

/// Fast, allocation-free TPDF (Triangular Probability Density Function)
/// dither generator for 16-bit quantization.
///
/// Generates `u1 - u2` in `(-1.0, +1.0)` LSB (exact zero mean, variance
/// `1/6 LSB²`) via `xorshift64*`, decoupling quantization error from the
/// audio signal. Pure digital zero (`0.0`) bypasses dither ("auto-black") so
/// muted or silent streams remain exact zero.
#[derive(Debug, Clone)]
pub struct Dither {
    state: u64,
}

impl Default for Dither {
    fn default() -> Self {
        Self::new()
    }
}

impl Dither {
    pub fn new() -> Self {
        Self::with_seed(0x9E37_79B9_7F4A_7C15)
    }

    pub fn with_seed(seed: u64) -> Self {
        // xorshift64* requires a non-zero state
        Dither { state: if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed } }
    }

    /// One TPDF sample in `(-1.0, +1.0)` LSB.
    #[inline]
    pub fn next_tpdf(&mut self) -> f64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        let r = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        // Two independent 24-bit uniform draws in [0, 1)
        const INV_24: f64 = 1.0 / 16_777_216.0;
        let u1 = (r & 0x00FF_FFFF) as f64 * INV_24;
        let u2 = ((r >> 24) & 0x00FF_FFFF) as f64 * INV_24;
        u1 - u2
    }

    /// Converts float in `[-1.0, 1.0]` to 16-bit signed PCM with TPDF dither
    /// and round-to-nearest-even (auto-black on exact digital zero).
    #[inline]
    pub fn f32_to_i16(&mut self, s: f32) -> i16 {
        if s == 0.0 || !s.is_finite() {
            return 0;
        }
        let scaled = f64::from(s.clamp(-1.0, 1.0)) * 32767.0 + self.next_tpdf();
        scaled.round_ties_even().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
    }

    /// Converts 32-bit MSB-aligned signed PCM to 16-bit with TPDF dither.
    #[inline]
    pub fn i32_to_i16(&mut self, s: i32) -> i16 {
        if s == 0 {
            return 0;
        }
        let scaled = (f64::from(s) / 2_147_483_648.0) * 32767.0 + self.next_tpdf();
        scaled.round_ties_even().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
    }
}

#[cfg(feature = "blood-pcm")]
struct FloatConverter {
    bytes: fn(&[u8], &mut [i32]) -> bool,
    samples: fn(&[f32], &mut [i32]) -> bool,
}

#[cfg(feature = "blood-pcm")]
static CONVERTER: std::sync::OnceLock<FloatConverter> = std::sync::OnceLock::new();

/// Installed by the core before starting any audio threads. No DLL loading
/// or allocation on the capture or encoding path.
#[cfg(feature = "blood-pcm")]
pub fn set_float_converter(bytes: fn(&[u8], &mut [i32]) -> bool, samples: fn(&[f32], &mut [i32]) -> bool) {
    let _ = CONVERTER.set(FloatConverter { bytes, samples });
}

#[cfg(feature = "blood-pcm")]
fn try_append(out: &mut Vec<i32>, n: usize, write: impl FnOnce(&FloatConverter, &mut [i32]) -> bool) -> bool {
    let Some(converter) = CONVERTER.get() else { return false };
    let start = out.len();
    if n < 128 || n > out.capacity() - start {
        return false;
    }
    out.resize(start + n, 0);
    if write(converter, &mut out[start..]) {
        return true;
    }
    // Discard any partial write. Earlier encoder leftovers are still valid.
    out.truncate(start);
    false
}

/// The samples that are sent of `raw` (interleaved, `in_ch` channels of `B`
/// bytes a sample), whole frames only, each through `convert`: `out_ch`
/// channels, those beyond the input's from its last one (mono input sent as
/// stereo: the one channel on both). The sample type is known where this is
/// called, so that nothing is decided per sample.
#[inline]
fn append<const B: usize, T>(
    raw: &[u8],
    in_ch: usize,
    out_ch: usize,
    out: &mut Vec<T>,
    convert: impl Fn([u8; B]) -> T,
) {
    let frames = raw.as_chunks::<B>().0.chunks_exact(in_ch);
    if in_ch == out_ch {
        out.extend(frames.flatten().map(|&s| convert(s)));
        return;
    }
    for frame in frames {
        out.extend((0..out_ch).map(|c| convert(frame[c.min(in_ch - 1)])));
    }
}

#[inline]
fn f32_to_i16_round(s: f32) -> i16 {
    if !s.is_finite() {
        return 0;
    }
    (f64::from(s.clamp(-1.0, 1.0)) * 32767.0).round_ties_even().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

#[inline]
fn f32_to_i32_round(s: f32) -> i32 {
    if !s.is_finite() {
        return 0;
    }
    (f64::from(s.clamp(-1.0, 1.0)) * 2_147_483_647.0).round_ties_even().clamp(f64::from(i32::MIN), f64::from(i32::MAX))
        as i32
}

#[inline]
fn read_sample_f32(raw: &[u8], i: usize, t: SampleType) -> f32 {
    let b = t.bytes();
    let off = i * b;
    match t {
        SampleType::F32 => f32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]),
        SampleType::I16 => f32::from(i16::from_le_bytes([raw[off], raw[off + 1]])) / 32768.0,
        SampleType::I32 => {
            (f64::from(i32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]])) / 2_147_483_648.0)
                as f32
        }
    }
}

#[inline]
fn read_i16(raw: &[u8], i: usize) -> i16 {
    let off = i * 2;
    i16::from_le_bytes([raw[off], raw[off + 1]])
}

#[inline]
fn read_i32(raw: &[u8], i: usize) -> i32 {
    let off = i * 4;
    i32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]])
}

/// Downmixes one multichannel WASAPI frame (`in_ch >= 3`) to stereo `(L, R)`
/// following ITU-R BS.775 and WAVEFORMATEXTENSIBLE default speaker ordering:
/// - 3 ch: FL, FR, FC
/// - 4 ch (quad): FL, FR, BL, BR
/// - 5 ch: FL, FR, FC, BL, BR
/// - 6 ch (5.1): FL, FR, FC, LFE, BL, BR
/// - 7 ch (6.1): FL, FR, FC, LFE, BC, SL, SR
/// - 8 ch (7.1): FL, FR, FC, LFE, BL, BR, SL, SR
#[inline]
pub fn downmix_stereo_f32(ch: &[f32]) -> (f32, f32) {
    let c3 = FRAC_1_SQRT_2;
    match ch.len() {
        0 => (0.0, 0.0),
        1 => (ch[0], ch[0]),
        2 => (ch[0], ch[1]),
        3 => {
            let fc = c3 * ch[2];
            (ch[0] + fc, ch[1] + fc)
        }
        4 => {
            // Quadraphonic (0x33: FL, FR, BL, BR)
            (ch[0] + c3 * ch[2], ch[1] + c3 * ch[3])
        }
        5 => {
            // 5.0 (0x37: FL, FR, FC, BL, BR)
            let fc = c3 * ch[2];
            (ch[0] + fc + c3 * ch[3], ch[1] + fc + c3 * ch[4])
        }
        6 => {
            // 5.1 (0x3F: FL, FR, FC, LFE, BL, BR)
            let common = c3 * ch[2] + 0.5 * ch[3];
            (ch[0] + common + c3 * ch[4], ch[1] + common + c3 * ch[5])
        }
        7 => {
            // 6.1 (0x13F: FL, FR, FC, LFE, BC, SL, SR)
            let common = c3 * ch[2] + 0.5 * ch[3] + 0.5 * ch[4];
            (ch[0] + common + c3 * ch[5], ch[1] + common + c3 * ch[6])
        }
        _ => {
            // 7.1 (0x63F: FL, FR, FC, LFE, BL, BR, SL, SR)
            let common = c3 * ch[2] + 0.5 * ch[3];
            (ch[0] + common + c3 * (ch[4] + ch[6]), ch[1] + common + c3 * (ch[5] + ch[7]))
        }
    }
}

#[inline]
fn frame_to_stereo(raw: &[u8], f: usize, in_ch: usize, t: SampleType) -> (f32, f32) {
    let base = f * in_ch;
    match in_ch {
        0 => (0.0, 0.0),
        1 => {
            let s = read_sample_f32(raw, base, t);
            (s, s)
        }
        2 => (read_sample_f32(raw, base, t), read_sample_f32(raw, base + 1, t)),
        _ => {
            let mut ch = [0.0f32; 8];
            let n = in_ch.min(8);
            for (c, dst) in ch.iter_mut().enumerate().take(n) {
                *dst = read_sample_f32(raw, base + c, t);
            }
            downmix_stereo_f32(&ch[..n])
        }
    }
}

/// Appends `raw` (interleaved, `in_ch` channels of `t`) to `out` as 16-bit
/// with `out_ch` channels (1 or 2), using round-to-nearest-even (no dither).
pub fn append_i16(raw: &[u8], t: SampleType, in_ch: usize, out_ch: usize, out: &mut Vec<i16>) {
    append_i16_inner(raw, t, in_ch, out_ch, out, None);
}

/// Appends `raw` to `out` as 16-bit with TPDF dithering whenever bit depth or
/// channel mixing requires quantization. Exact `I16 -> I16` mono/stereo stays
/// bit-exact passthrough.
pub fn append_i16_dithered(
    raw: &[u8],
    t: SampleType,
    in_ch: usize,
    out_ch: usize,
    out: &mut Vec<i16>,
    dither: &mut Dither,
) {
    append_i16_inner(raw, t, in_ch, out_ch, out, Some(dither));
}

fn append_i16_inner(
    raw: &[u8],
    t: SampleType,
    in_ch: usize,
    out_ch: usize,
    out: &mut Vec<i16>,
    mut dither: Option<&mut Dither>,
) {
    if in_ch == 0 || out_ch == 0 {
        return;
    }
    let frames = raw.len() / (in_ch * t.bytes());
    // Fast bit-exact path: I16 mono/stereo without downmix
    if t == SampleType::I16 && (in_ch == out_ch || (in_ch == 1 && out_ch == 2)) {
        for f in 0..frames {
            let base = f * in_ch;
            if in_ch == 1 && out_ch == 2 {
                let s = read_i16(raw, base);
                out.push(s);
                out.push(s);
            } else {
                for c in 0..out_ch {
                    out.push(read_i16(raw, base + c));
                }
            }
        }
        return;
    }
    // Direct I32 -> I16 mono/stereo without extra float rounding
    if t == SampleType::I32 && (in_ch == out_ch || (in_ch == 1 && out_ch == 2)) {
        for f in 0..frames {
            let base = f * in_ch;
            if in_ch == 1 && out_ch == 2 {
                let raw32 = read_i32(raw, base);
                let s = match dither.as_deref_mut() {
                    Some(d) => d.i32_to_i16(raw32),
                    None => f32_to_i16_round((f64::from(raw32) / 2_147_483_648.0) as f32),
                };
                out.push(s);
                out.push(s);
            } else {
                for c in 0..out_ch {
                    let raw32 = read_i32(raw, base + c);
                    let s = match dither.as_deref_mut() {
                        Some(d) => d.i32_to_i16(raw32),
                        None => f32_to_i16_round((f64::from(raw32) / 2_147_483_648.0) as f32),
                    };
                    out.push(s);
                }
            }
        }
        return;
    }
    // General float / downmix path
    for f in 0..frames {
        let (l, r) = frame_to_stereo(raw, f, in_ch, t);
        if out_ch == 1 {
            let m = if in_ch == 1 { l } else { 0.5 * (l + r) };
            let s = match dither.as_deref_mut() {
                Some(d) => d.f32_to_i16(m),
                None => f32_to_i16_round(m),
            };
            out.push(s);
        } else {
            let (sl, sr) = match dither.as_deref_mut() {
                Some(d) => (d.f32_to_i16(l), d.f32_to_i16(r)),
                None => (f32_to_i16_round(l), f32_to_i16_round(r)),
            };
            out.push(sl);
            out.push(sr);
        }
    }
}

/// As [`append_i16`], to 32-bit MSB-aligned signed PCM (24-bit/32-bit encoders).
pub fn append_i32(raw: &[u8], t: SampleType, in_ch: usize, out_ch: usize, out: &mut Vec<i32>) {
    if in_ch == 0 || out_ch == 0 {
        return;
    }
    #[cfg(feature = "blood-pcm")]
    if t == SampleType::F32 && in_ch == out_ch {
        let n = raw.len() / 4 / in_ch * in_ch;
        if try_append(out, n, |c, dst| (c.bytes)(&raw[..n * 4], dst)) {
            return;
        }
    }
    let frames = raw.len() / (in_ch * t.bytes());
    // Fast bit-exact integer paths when no downmix is needed
    if (t == SampleType::I32 || t == SampleType::I16) && (in_ch == out_ch || (in_ch == 1 && out_ch == 2)) {
        for f in 0..frames {
            let base = f * in_ch;
            if in_ch == 1 && out_ch == 2 {
                let s = match t {
                    SampleType::I16 => i32::from(read_i16(raw, base)) * 65536,
                    SampleType::I32 => read_i32(raw, base),
                    SampleType::F32 => unreachable!(),
                };
                out.push(s);
                out.push(s);
            } else {
                for c in 0..out_ch {
                    let s = match t {
                        SampleType::I16 => i32::from(read_i16(raw, base + c)) * 65536,
                        SampleType::I32 => read_i32(raw, base + c),
                        SampleType::F32 => unreachable!(),
                    };
                    out.push(s);
                }
            }
        }
        return;
    }
    for f in 0..frames {
        let (l, r) = frame_to_stereo(raw, f, in_ch, t);
        if out_ch == 1 {
            let m = if in_ch == 1 { l } else { 0.5 * (l + r) };
            out.push(f32_to_i32_round(m));
        } else {
            out.push(f32_to_i32_round(l));
            out.push(f32_to_i32_round(r));
        }
    }
}

/// `raw` (interleaved, `in_ch` channels of `t`) as float with `out_ch`
/// channels:
/// - `out_ch == 1` or `2`: ITU-R BS.775 downmix when `in_ch > 2`, and
///   `0.5 * (L + R)` mono sum when `out_ch == 1`.
/// - `out_ch > 2`: preserves the individual channels in order (for
///   [`crate::spatial::SpatialSlot`] and surround matrix mixing), repeating
///   the last input channel if `out_ch > in_ch`.
pub fn to_f32(raw: &[u8], t: SampleType, in_ch: usize, out_ch: usize, out: &mut [f32]) {
    if in_ch == 0 || out_ch == 0 {
        return;
    }
    let frames = (raw.len() / (in_ch * t.bytes())).min(out.len() / out_ch);
    if out_ch > 2 {
        for f in 0..frames {
            let base = f * in_ch;
            let dst = &mut out[f * out_ch..(f + 1) * out_ch];
            for (c, slot) in dst.iter_mut().enumerate() {
                *slot = read_sample_f32(raw, base + c.min(in_ch - 1), t);
            }
        }
        return;
    }
    for f in 0..frames {
        let (l, r) = frame_to_stereo(raw, f, in_ch, t);
        if out_ch == 1 {
            out[f] = if in_ch == 1 { l } else { 0.5 * (l + r) };
        } else {
            out[f * 2] = l;
            out[f * 2 + 1] = r;
        }
    }
}

/// Float samples appended as 16-bit with round-to-nearest-even (no dither).
pub fn append_f32_as_i16(src: &[f32], out: &mut Vec<i16>) {
    out.extend(src.iter().map(|&s| f32_to_i16_round(s)));
}

/// Float samples appended as 16-bit with TPDF dithering (auto-black on exact zero).
pub fn append_f32_as_i16_dithered(src: &[f32], out: &mut Vec<i16>, dither: &mut Dither) {
    out.extend(src.iter().map(|&s| dither.f32_to_i16(s)));
}

/// Float samples appended as 32-bit MSB-aligned with round-to-nearest-even.
pub fn append_f32_as_i32(src: &[f32], out: &mut Vec<i32>) {
    #[cfg(feature = "blood-pcm")]
    if try_append(out, src.len(), |c, dst| (c.samples)(src, dst)) {
        return;
    }
    out.extend(src.iter().map(|&s| f32_to_i32_round(s)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f32_bytes(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn float_path_matches_the_direct_one_for_float_input() {
        let v = [0.5f32, -0.25, 1.5, -0.001, 0.75, 0.1];
        let raw = f32_bytes(&v);
        let mut direct = Vec::with_capacity(6);
        append_i16(&raw, SampleType::F32, 2, 2, &mut direct);
        let mut f = [0.0f32; 6];
        to_f32(&raw, SampleType::F32, 2, 2, &mut f);
        let mut via = Vec::with_capacity(6);
        append_f32_as_i16(&f, &mut via);
        assert_eq!(direct, via);
        // Mono doubled, and integers scaled to [-1, 1)
        let mono: Vec<u8> = [16384i16, -32768].iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut f = [0.0f32; 4];
        to_f32(&mono, SampleType::I16, 1, 2, &mut f);
        assert_eq!(f, [0.5, 0.5, -1.0, -1.0]);
    }

    #[test]
    fn float_to_16_clamps_and_rounds_to_nearest_even() {
        let mut out = Vec::with_capacity(8);
        append_i16(&f32_bytes(&[0.5, -0.5, 2.0, -2.0]), SampleType::F32, 2, 2, &mut out);
        // 0.5 * 32767.0 = 16383.5 -> round_ties_even = 16384
        assert_eq!(out, vec![16384, -16384, 32767, -32767]);
    }

    #[test]
    fn multichannel_downmixes_bs775_and_stereo_to_mono_averages() {
        // 5.1 with only Center channel active (ch[2] = 0.5): must fold into both L and R at -3 dB
        let mut f = [0.0f32; 2];
        to_f32(&f32_bytes(&[0.0, 0.0, 0.5, 0.0, 0.0, 0.0]), SampleType::F32, 6, 2, &mut f);
        assert!((f[0] - 0.5 * FRAC_1_SQRT_2).abs() < 1e-6);
        assert!((f[1] - 0.5 * FRAC_1_SQRT_2).abs() < 1e-6);

        // Quadraphonic (4 ch: FL, FR, BL, BR): BL folds to L only, BR folds to R only
        to_f32(&f32_bytes(&[0.2, 0.0, 0.4, 0.0]), SampleType::F32, 4, 2, &mut f);
        assert!((f[0] - (0.2 + 0.4 * FRAC_1_SQRT_2)).abs() < 1e-6);
        assert!(f[1].abs() < 1e-6);

        // Stereo -> Mono averages L and R instead of dropping R
        let mut m = [0.0f32; 1];
        to_f32(&f32_bytes(&[0.0, 0.8]), SampleType::F32, 2, 1, &mut m);
        assert!((m[0] - 0.4).abs() < 1e-6);

        // Mono doubled bit-exactly for I16
        let mut out = Vec::with_capacity(8);
        let mono: Vec<u8> = [1000i16, 2000].iter().flat_map(|s| s.to_le_bytes()).collect();
        append_i16(&mono, SampleType::I16, 1, 2, &mut out);
        assert_eq!(out, vec![1000, 1000, 2000, 2000]);
    }

    #[test]
    fn tpdf_dither_is_unbiased_bounded_and_auto_black_on_zero() {
        let mut d = Dither::new();
        // Exact silence stays exact zero
        assert_eq!(d.f32_to_i16(0.0), 0);
        assert_eq!(d.i32_to_i16(0), 0);
        // Mean of 100k draws is ~0 and variance is ~1/6
        let n = 100_000;
        let mut sum = 0.0;
        let mut sq = 0.0;
        for _ in 0..n {
            let v = d.next_tpdf();
            assert!((-1.0..=1.0).contains(&v));
            sum += v;
            sq += v * v;
        }
        let mean = sum / n as f64;
        let var = sq / n as f64 - mean * mean;
        assert!(mean.abs() < 0.01, "mean={mean}");
        assert!((var - 1.0 / 6.0).abs() < 0.01, "var={var}");

        // Constant fractional level (0.5 LSB) averages to 0.5 LSB instead of quantizing to 0 or 1
        let target = 100.5 / 32767.0;
        let avg: f64 = (0..50_000).map(|_| f64::from(d.f32_to_i16(target as f32))).sum::<f64>() / 50_000.0;
        assert!((avg - 100.5).abs() < 0.05, "dithered average={avg}");
    }

    #[test]
    fn i16_passthrough_is_bit_exact_even_with_dither() {
        let mut d = Dither::new();
        let src: Vec<i16> = vec![-32768, -1, 0, 1, 12345, 32767];
        let raw: Vec<u8> = src.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = Vec::new();
        append_i16_dithered(&raw, SampleType::I16, 2, 2, &mut out, &mut d);
        assert_eq!(out, src);
    }

    #[test]
    fn sixteen_to_32_is_msb_aligned() {
        let mut out = Vec::with_capacity(2);
        let raw: Vec<u8> = [-1i16, 1].iter().flat_map(|s| s.to_le_bytes()).collect();
        append_i32(&raw, SampleType::I16, 2, 2, &mut out);
        assert_eq!(out, vec![-65536, 65536]);
    }
}
