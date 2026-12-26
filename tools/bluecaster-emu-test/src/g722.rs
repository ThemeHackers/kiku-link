//! A decoder for G.722 at 64 kbit/s, enough to tell which tone a hearing aid
//! got. The same steps as `tools/emu/g722.py`: the lower band is rebuilt from
//! the four top bits of its code.

const ILB: [i32; 32] = [
    2048, 2093, 2139, 2186, 2233, 2282, 2332, 2383, 2435, 2489, 2543, 2599, 2656, 2714, 2774, 2834, 2896, 2960, 3025,
    3091, 3158, 3228, 3298, 3371, 3444, 3520, 3597, 3676, 3756, 3838, 3922, 4008,
];
const WL: [i32; 8] = [-60, -30, 58, 172, 334, 538, 1198, 3042];
const RL42: [usize; 16] = [0, 7, 6, 5, 4, 3, 2, 1, 7, 6, 5, 4, 3, 2, 1, 0];
const QM4: [i32; 16] =
    [0, -20456, -12896, -8968, -6288, -4240, -2584, -1200, 20456, 12896, 8968, 6288, 4240, 2584, 1200, 0];
const QM2: [i32; 4] = [-7408, -1616, 7408, 1616];
const QMF: [i32; 12] = [3, -11, 12, 32, -210, 951, 3876, -805, 362, -156, 53, -11];
const WH: [i32; 3] = [0, -214, 798];
const RH2: [usize; 4] = [2, 1, 2, 1];

fn saturate(v: i32) -> i32 {
    v.clamp(-32768, 32767)
}

/// One of the two bands: its predictor and the size of its steps
#[derive(Default)]
struct Band {
    s: i32,
    sz: i32,
    nb: i32,
    det: i32,
    r: [i32; 3],
    a: [i32; 3],
    ap: [i32; 3],
    p: [i32; 3],
    d: [i32; 7],
    b: [i32; 7],
}

impl Band {
    fn scale(&mut self, shift: i32) {
        let wd1 = ILB[(self.nb >> 6 & 31) as usize];
        let wd2 = shift - (self.nb >> 11);
        self.det = if wd2 < 0 { wd1 << -wd2 } else { wd1 >> wd2 } << 2;
    }

    /// Takes the difference `d` and predicts the next sample
    fn adapt(&mut self, d: i32) {
        self.d[0] = d;
        self.r[0] = saturate(self.s + d);
        self.p[0] = saturate(self.sz + d);
        let sign = self.p.map(|p| p >> 15);
        let wd1 = saturate(self.a[1] << 2);
        let wd2 = if sign[0] == sign[1] { -wd1 } else { wd1 }.min(32767);
        let ap2 = (wd2 >> 7) + if sign[0] == sign[2] { 128 } else { -128 } + ((self.a[2] * 32512) >> 15);
        self.ap[2] = ap2.clamp(-12288, 12288);
        let wd1 = if sign[0] == sign[1] { 192 } else { -192 };
        let limit = saturate(15360 - self.ap[2]);
        self.ap[1] = saturate(wd1 + ((self.a[1] * 32640) >> 15)).clamp(-limit, limit);
        let step = if d == 0 { 0 } else { 128 };
        let of_zeros: [i32; 7] = std::array::from_fn(|i| {
            let step = if self.d[i] >> 15 == d >> 15 { step } else { -step };
            saturate(step + ((self.b[i] * 32640) >> 15))
        });
        self.sz = 0;
        for i in (1..7).rev() {
            self.d[i] = self.d[i - 1];
            self.b[i] = of_zeros[i];
            self.sz += (self.b[i] * saturate(2 * self.d[i])) >> 15;
        }
        for i in (1..3).rev() {
            self.r[i] = self.r[i - 1];
            self.p[i] = self.p[i - 1];
            self.a[i] = self.ap[i];
        }
        let of_poles = |i: usize| (self.a[i] * saturate(2 * self.r[i])) >> 15;
        self.s = saturate(saturate(of_poles(1) + of_poles(2)) + self.sz);
    }
}

/// Samples at 16 kHz, two for each byte
pub fn decode(data: &[u8]) -> Vec<i16> {
    let (mut low, mut high) = (Band { det: 32, ..Band::default() }, Band { det: 8, ..Band::default() });
    let mut x = [0; 24];
    let mut samples = Vec::with_capacity(2 * data.len());
    for &code in data {
        let (lower, upper) = (usize::from(code >> 2 & 15), usize::from(code >> 6));
        let step = (low.det * QM4[lower]) >> 15;
        let from_low = (low.s + step).clamp(-16384, 16383);
        low.nb = (((low.nb * 127) >> 7) + WL[RL42[lower]]).clamp(0, 18432);
        low.scale(8);
        low.adapt(step);
        let step = (high.det * QM2[upper]) >> 15;
        let from_high = (high.s + step).clamp(-16384, 16383);
        high.nb = (((high.nb * 127) >> 7) + WH[RH2[upper]]).clamp(0, 22528);
        high.scale(10);
        high.adapt(step);
        x.rotate_left(2);
        (x[22], x[23]) = (from_low + from_high, from_low - from_high);
        let odd: i32 = (0..12).map(|i| x[2 * i + 1] * QMF[11 - i]).sum();
        let even: i32 = (0..12).map(|i| x[2 * i] * QMF[i]).sum();
        samples.extend([odd >> 11, even >> 11].map(|v| saturate(v) as i16));
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What g722.py makes of the same bytes
    #[test]
    fn samples_are_those_of_the_python_decoder() {
        let data: Vec<u8> = (0..400u32).map(|i| (i * i * 7 + i * 13) as u8).collect();
        let samples = decode(&data);
        assert_eq!(samples.len(), 800);
        let sum = samples.iter().fold(0u32, |sum, &s| sum.wrapping_mul(31).wrapping_add(s as u16 as u32));
        assert_eq!((samples[700], sum), (PYTHON_SAMPLE, PYTHON_SUM));
    }

    const PYTHON_SAMPLE: i16 = 5604;
    const PYTHON_SUM: u32 = 4_232_284_567;
}
