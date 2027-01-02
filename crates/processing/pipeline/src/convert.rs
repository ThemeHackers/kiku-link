//! Sample format conversion and downmix, as v1's encode thread did them:
//! float is clamped to [-1, 1] and scaled (truncating like a C cast), 16-bit
//! feeding a 24-bit encoder is shifted to the top of 32 bits, and channels
//! beyond the ones sent are dropped (stereo from multichannel = front L/R).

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

#[inline]
fn f32_to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0) as i16
}

#[inline]
fn f32_to_i32(s: f32) -> i32 {
    (s.clamp(-1.0, 1.0) as f64 * 2147483647.0) as i32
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

/// Appends `raw` (interleaved, `in_ch` channels of `t`) to `out` as 16-bit
/// with `out_ch` channels. `out` must have the capacity (no allocation).
pub fn append_i16(raw: &[u8], t: SampleType, in_ch: usize, out_ch: usize, out: &mut Vec<i16>) {
    match t {
        SampleType::F32 => append(raw, in_ch, out_ch, out, |s| f32_to_i16(f32::from_le_bytes(s))),
        SampleType::I16 => append(raw, in_ch, out_ch, out, i16::from_le_bytes),
        SampleType::I32 => append(raw, in_ch, out_ch, out, |s| (i32::from_le_bytes(s) >> 16) as i16),
    }
}

/// As [`append_i16`], to 32-bit MSB-aligned
pub fn append_i32(raw: &[u8], t: SampleType, in_ch: usize, out_ch: usize, out: &mut Vec<i32>) {
    #[cfg(feature = "blood-pcm")]
    if t == SampleType::F32 && in_ch == out_ch && in_ch != 0 {
        let n = raw.len() / 4 / in_ch * in_ch;
        if try_append(out, n, |c, dst| (c.bytes)(&raw[..n * 4], dst)) {
            return;
        }
    }
    match t {
        SampleType::F32 => append(raw, in_ch, out_ch, out, |s| f32_to_i32(f32::from_le_bytes(s))),
        SampleType::I16 => append(raw, in_ch, out_ch, out, |s| i32::from(i16::from_le_bytes(s)) * 65536),
        SampleType::I32 => append(raw, in_ch, out_ch, out, i32::from_le_bytes),
    }
}

/// `raw` (interleaved, `in_ch` channels of `t`) as float with `out_ch`
/// channels, the channels picked as [`append_i16`] does, into `out` (one
/// value per sample sent; frames beyond its length are left out). For the
/// playback EQ, which works on float.
pub fn to_f32(raw: &[u8], t: SampleType, in_ch: usize, out_ch: usize, out: &mut [f32]) {
    match t {
        SampleType::F32 => fill(raw, in_ch, out_ch, out, f32::from_le_bytes),
        SampleType::I16 => fill(raw, in_ch, out_ch, out, i16_to_f32),
        SampleType::I32 => fill(raw, in_ch, out_ch, out, i32_to_f32),
    }
}

#[inline]
fn i16_to_f32(s: [u8; 2]) -> f32 {
    f32::from(i16::from_le_bytes(s)) / 32768.0
}

#[inline]
fn i32_to_f32(s: [u8; 4]) -> f32 {
    i32::from_le_bytes(s) as f32 / 2_147_483_648.0
}

/// As [`append`], into `out` as far as both go
#[inline]
fn fill<const B: usize>(raw: &[u8], in_ch: usize, out_ch: usize, out: &mut [f32], convert: impl Fn([u8; B]) -> f32) {
    let samples = raw.as_chunks::<B>().0;
    if in_ch == out_ch {
        let n = (samples.len() / in_ch).min(out.len() / out_ch) * in_ch;
        out[..n].iter_mut().zip(samples).for_each(|(o, &s)| *o = convert(s));
        return;
    }
    for (frame, o) in samples.chunks_exact(in_ch).zip(out.chunks_exact_mut(out_ch)) {
        for (c, o) in o.iter_mut().enumerate() {
            *o = convert(frame[c.min(in_ch - 1)]);
        }
    }
}

/// Float samples appended as 16-bit, as float input is (clamped, truncated)
pub fn append_f32_as_i16(src: &[f32], out: &mut Vec<i16>) {
    out.extend(src.iter().map(|&s| f32_to_i16(s)));
}

/// Float samples appended as 32-bit MSB-aligned, as float input is
pub fn append_f32_as_i32(src: &[f32], out: &mut Vec<i32>) {
    #[cfg(feature = "blood-pcm")]
    if try_append(out, src.len(), |c, dst| (c.samples)(src, dst)) {
        return;
    }
    out.extend(src.iter().map(|&s| f32_to_i32(s)));
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// One sample at a time, the type looked at for each: what every
    /// conversion gives for every layout, also a frame that is not whole
    #[test]
    fn every_layout_gives_each_sample_by_itself() {
        let raw: Vec<u8> = (0..4 * 61u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .chain(f32_bytes(&[f32::NAN, f32::INFINITY, -0.0, 1.0, -1.0, 1e-40, 0.999_999_94]))
            .chain([7, 7, 7])
            .collect();
        for t in [SampleType::F32, SampleType::I16, SampleType::I32] {
            for (in_ch, out_ch) in [(1, 1), (1, 2), (2, 1), (2, 2), (3, 2), (6, 2), (8, 2), (2, 4)] {
                let b = t.bytes();
                let at = |i: usize| -> [u8; 4] { std::array::from_fn(|k| if k < b { raw[i * b + k] } else { 0 }) };
                let picked: Vec<[u8; 4]> = (0..raw.len() / (in_ch * b))
                    .flat_map(|f| (0..out_ch).map(move |c| f * in_ch + c.min(in_ch - 1)))
                    .map(at)
                    .collect();
                let short = |s: [u8; 4]| i16::from_le_bytes([s[0], s[1]]);
                let what = format!("{t:?}, {in_ch} to {out_ch}");

                let mut got = Vec::new();
                append_i16(&raw, t, in_ch, out_ch, &mut got);
                let want = picked.iter().map(|&s| match t {
                    SampleType::F32 => (f32::from_le_bytes(s).clamp(-1.0, 1.0) * 32767.0) as i16,
                    SampleType::I16 => short(s),
                    SampleType::I32 => (i32::from_le_bytes(s) >> 16) as i16,
                });
                assert!(got.iter().copied().eq(want), "{what}");

                let mut got = Vec::new();
                append_i32(&raw, t, in_ch, out_ch, &mut got);
                let want = picked.iter().map(|&s| match t {
                    SampleType::F32 => (f64::from(f32::from_le_bytes(s).clamp(-1.0, 1.0)) * 2147483647.0) as i32,
                    SampleType::I16 => i32::from(short(s)) * 65536,
                    SampleType::I32 => i32::from_le_bytes(s),
                });
                assert!(got.iter().copied().eq(want), "{what}");

                // Room for all, and for less
                for room in [picked.len(), picked.len() / 2] {
                    let mut got = vec![9.0f32; room];
                    to_f32(&raw, t, in_ch, out_ch, &mut got);
                    let whole = room / out_ch * out_ch;
                    let want = picked[..whole].iter().map(|&s| match t {
                        SampleType::F32 => f32::from_le_bytes(s),
                        SampleType::I16 => f32::from(short(s)) / 32768.0,
                        SampleType::I32 => (f64::from(i32::from_le_bytes(s)) / 2_147_483_648.0) as f32,
                    });
                    assert!(got[..whole].iter().map(|v| v.to_bits()).eq(want.map(f32::to_bits)), "{what}");
                    assert!(got[whole..].iter().all(|&v| v == 9.0), "{what}");
                }
            }
        }
    }

    fn f32_bytes(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn float_to_16_clamps_and_truncates() {
        let mut out = Vec::with_capacity(8);
        append_i16(&f32_bytes(&[0.5, -0.5, 2.0, -2.0]), SampleType::F32, 2, 2, &mut out);
        assert_eq!(out, vec![16383, -16383, 32767, -32767]);
    }

    #[test]
    fn multichannel_keeps_front_pair_and_mono_doubles() {
        let mut out = Vec::with_capacity(8);
        append_i16(&f32_bytes(&[0.5, -0.5, 0.25, 0.1]), SampleType::F32, 4, 2, &mut out);
        assert_eq!(out, vec![16383, -16383]);
        out.clear();
        let mono: Vec<u8> = [1000i16, 2000].iter().flat_map(|s| s.to_le_bytes()).collect();
        append_i16(&mono, SampleType::I16, 1, 2, &mut out);
        assert_eq!(out, vec![1000, 1000, 2000, 2000]);
    }

    #[test]
    fn sixteen_to_32_is_msb_aligned() {
        let mut out = Vec::with_capacity(2);
        let raw: Vec<u8> = [-1i16, 1].iter().flat_map(|s| s.to_le_bytes()).collect();
        append_i32(&raw, SampleType::I16, 2, 2, &mut out);
        assert_eq!(out, vec![-65536, 65536]);
    }
}
