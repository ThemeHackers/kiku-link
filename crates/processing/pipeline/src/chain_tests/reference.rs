//! The matrix mixer as it was while the outputs' levels, mono groups, solo
//! and mute were part of the matrix's gains (commit 2ff863e26), a frame at a
//! time and without the parts the tests do not need (the log, the handles).
//! What [`super`] compares the chain with; it does not follow later changes.

use dsp::biquad::{Biquad, Coeffs};
use dsp::eq::{EqHandle, EqProcessor};
use speaker_layout::{LANES, MAX_INPUT, MINUS_3DB};

use crate::mix::{
    INPUTS, MAX_DELAY_MS, Matrix, MixSettings, Outputs, back_center_inputs, effective_matrix, input_columns,
};

type Lanes = [f32; LANES];

fn mean_of(m: &mut Matrix, rows: std::ops::Range<usize>) {
    let n = rows.len() as f32;
    let mean: [f32; INPUTS] = std::array::from_fn(|c| rows.clone().map(|r| m[r][c]).sum::<f32>() / n);
    for r in rows {
        m[r] = mean;
    }
}

/// The matrix with the mono groups, the levels, solo and mute in it
fn folded(mut m: Matrix, outputs: Outputs, s: &MixSettings) -> Matrix {
    let four = outputs.has_rear();
    if s.mono_all {
        mean_of(&mut m, if four { 0..4 } else { 0..2 });
    } else {
        if s.mono_front {
            mean_of(&mut m, 0..2);
        }
        if s.mono_rear && four {
            mean_of(&mut m, 2..4);
        }
    }
    for (row, db) in m.iter_mut().zip(s.out_db) {
        if db != 0.0 {
            let g = 10f32.powf(db / 20.0);
            row.iter_mut().for_each(|x| *x *= g);
        }
    }
    std::array::from_fn(|l| std::array::from_fn(|c| if s.output_heard(l) && s.input_heard(c) { m[l][c] } else { 0.0 }))
}

pub(super) struct Reference {
    s: MixSettings,
    channels: usize,
    mask: u32,
    outputs: Outputs,
    rate: f32,
    gains: [[f32; MAX_INPUT]; LANES],
    delay: Lanes,
    lines: [Vec<f32>; LANES],
    pos: usize,
    cap: usize,
    crossover: [Option<[Biquad; 2]>; LANES],
    width_gain: [f32; 2],
    width_a: [f32; 2],
    width_low: [f32; 2],
    limit: [f32; 3],
    limit_env: f32,
    eq: Vec<(crate::mix::EqGroup, usize, EqHandle, EqProcessor)>,
    bypassed: bool,
}

impl Reference {
    pub(super) fn new(s: MixSettings, channels: usize, mask: u32, outputs: Outputs, rate: u32) -> Reference {
        let cap = (f64::from(MAX_DELAY_MS) / 1000.0 * f64::from(rate)).ceil() as usize + 2;
        let eq = outputs.eq_groups().into_iter().enumerate().filter_map(|(l, g)| {
            let h = EqHandle::default();
            g.map(|g| (g, l, h.clone(), EqProcessor::new(h, rate, 1)))
        });
        let mut r = Reference {
            s,
            channels,
            mask,
            outputs,
            rate: rate as f32,
            gains: [[0.0; MAX_INPUT]; LANES],
            delay: [0.0; LANES],
            lines: std::array::from_fn(|_| vec![0.0; cap]),
            pos: 0,
            cap,
            crossover: [None; LANES],
            width_gain: [1.0; 2],
            width_a: [0.0; 2],
            width_low: [0.0; 2],
            limit: [0.0; 3],
            limit_env: 0.0,
            eq: eq.collect(),
            bypassed: false,
        };
        r.set(s);
        r
    }

    pub(super) fn set(&mut self, s: MixSettings) {
        let s = s.held();
        self.s = s;
        let m = folded(effective_matrix(self.channels, self.mask, self.outputs, &s), self.outputs, &s);
        let (columns, back) = (input_columns(self.channels, self.mask), back_center_inputs(self.channels, self.mask));
        for (lane, row) in self.gains.iter_mut().zip(&m) {
            for (i, g) in lane.iter_mut().enumerate() {
                *g = if back[i] { MINUS_3DB * (row[4] + row[5]) } else { columns[i].map_or(0.0, |c| row[c]) };
            }
        }
        for (d, ms) in self.delay.iter_mut().zip(s.delay_ms) {
            *d = (ms / 1000.0 * self.rate).min((self.cap - 2) as f32);
        }
        self.set_crossover(&s);
        let db = s.sub_limit_db.filter(|_| self.outputs.has_sub());
        let coef = |t: f32| 1.0 - (-1.0 / (t * self.rate)).exp();
        self.limit = [db.map_or(0.0, |db| 10f32.powf(db / 20.0)), coef(0.002), coef(0.25)];
        if db.is_none() {
            self.limit_env = 0.0;
        }
        if s.width_set() {
            for (g, w) in self.width_gain.iter_mut().zip([s.width, s.rear_width()]) {
                let widest = w[0].max(w[1]);
                *g = if widest > 1.0 { 2.0 / (1.0 + widest) } else { 1.0 };
            }
            let coef = |hz: f32| 1.0 - (-2.0 * std::f32::consts::PI * hz / self.rate).exp();
            self.width_a = [coef(s.width_split_hz), coef(s.rear_split_hz())];
        } else {
            self.width_low = [0.0; 2];
        }
        for (g, _, h, _) in &self.eq {
            h.set(s.eq_of(*g));
        }
    }

    fn set_crossover(&mut self, s: &MixSettings) {
        if !self.outputs.has_sub() {
            return;
        }
        let (rate, q) = (f64::from(self.rate), std::f64::consts::FRAC_1_SQRT_2);
        let low = Some(Coeffs::low_pass(rate, f64::from(s.sub_cut_hz()), q));
        let high = |hz: f32| Some(Coeffs::high_pass(rate, f64::from(hz), q));
        let main = if s.mains_full_range || s.sub_lfe_only { None } else { high(s.crossover_hz) };
        let rear = match s.rear_crossover_hz {
            Some(hz) if hz > 0.0 => high(hz),
            Some(_) => None,
            None => main,
        };
        let cuts = match self.outputs {
            Outputs::Front | Outputs::Rear => return,
            Outputs::Sub => [main, main, low, low, None, None],
            Outputs::SubMono => [main, main, None, None, None, low],
            Outputs::Center => [main, main, None, None, main, low],
            Outputs::Surround => [main, main, rear, rear, main, low],
        };
        for (x, c) in self.crossover.iter_mut().zip(cuts) {
            *x = c.map(|c| {
                let mut sections = x.unwrap_or_default();
                sections.iter_mut().for_each(|b| b.set(c));
                sections
            });
        }
    }

    pub(super) fn matrix(&self, ch: &[f32]) -> Lanes {
        std::array::from_fn(|lane| ch.iter().zip(&self.gains[lane]).map(|(x, g)| x * g).sum())
    }

    /// The equalizers of outputs `first`.. over interleaved `lanes`
    pub(super) fn eq(&mut self, buf: &mut [f32], lanes: usize, first: usize) {
        for (_, l, _, p) in self.eq.iter_mut().filter(|e| (first..first + lanes).contains(&e.1)) {
            if p.active() {
                let mut one: Vec<f32> = buf.chunks_exact(lanes).map(|f| f[*l - first]).collect();
                p.process(&mut one);
                for (f, x) in buf.chunks_exact_mut(lanes).zip(one) {
                    f[*l - first] = x;
                }
            }
        }
    }

    pub(super) fn post(&mut self, s: &mut Lanes) {
        let pairs = if self.s.width_set() && self.outputs.has_rear() { 2 } else { 1 };
        for (p, w) in [self.s.width, self.s.rear_width()].into_iter().enumerate().take(pairs) {
            if w == [1.0; 2] {
                continue;
            }
            let (l, r) = (s[2 * p], s[2 * p + 1]);
            let (mid, side) = (0.5 * (l + r), 0.5 * (l - r));
            self.width_low[p] += self.width_a[p] * (side - self.width_low[p]);
            let side = w[0] * self.width_low[p] + w[1] * (side - self.width_low[p]);
            s[2 * p] = (mid + side) * self.width_gain[p];
            s[2 * p + 1] = (mid - side) * self.width_gain[p];
        }
        let (pos, cap) = (self.pos, self.cap);
        for ((x, line), d) in s.iter_mut().zip(&mut self.lines).zip(self.delay) {
            line[pos] = *x;
            if d > 0.0 {
                let di = d as usize;
                let (a, b) = (line[(pos + cap - di) % cap], line[(pos + cap - di - 1) % cap]);
                *x = a + (b - a) * (d - di as f32);
            }
        }
        self.pos = (pos + 1) % cap;
        for ((x, sections), invert) in s.iter_mut().zip(&mut self.crossover).zip(self.s.invert) {
            if let Some([a, b]) = sections {
                *x = b.process(a.process(f64::from(*x))) as f32;
            }
            *x *= if invert { -1.0 } else { 1.0 };
        }
    }

    pub(super) fn limit(&mut self, s: &mut Lanes) {
        let [ceiling, attack, release] = self.limit;
        let limited: &[usize] = if self.outputs == Outputs::Sub { &[2, 3] } else { &[5] };
        if ceiling > 0.0 {
            let peak = limited.iter().fold(0.0f32, |p, &l| p.max(s[l].abs()));
            let k = if peak > self.limit_env { attack } else { release };
            self.limit_env += k * (peak - self.limit_env);
            let g = if self.limit_env > ceiling { ceiling / self.limit_env } else { 1.0 };
            limited.iter().for_each(|&l| s[l] = (s[l] * g).clamp(-ceiling, ceiling));
        }
    }

    /// A stereo stream leaves the mixer out: see `Mixer::transparent`
    pub(super) fn transparent(&mut self) -> bool {
        let right = 1.min(self.channels - 1);
        let fronts = [0, right]
            .iter()
            .zip(&self.gains)
            .all(|(&from, lane)| lane.iter().enumerate().all(|(i, &g)| g == if i == from { 1.0 } else { 0.0 }));
        let plain = self.outputs == Outputs::Front
            && fronts
            && self.delay[..2] == [0.0; 2]
            && self.s.invert[..2] == [false; 2]
            && self.s.width == [1.0; 2];
        if self.bypassed && !plain {
            self.lines.iter_mut().for_each(|l| l.fill(0.0));
            self.pos = 0;
            self.width_low = [0.0; 2];
        }
        self.bypassed = plain;
        plain
    }
}
