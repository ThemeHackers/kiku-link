//! The matrix mixer (Auracast and TWS, developer mode), after MatrixMixer: the
//! output lanes (front left / right, rear left / right, centre, subwoofer)
//! are a matrix of the
//! input speakers, S' = M S, a column per input speaker and a row per
//! output. "Auto" computes the matrix from the input's speakers and a few
//! levels (centre, LFE, surround; optionally normalized so no row sums
//! above 1), else it is set cell by cell. Each output also has a delay (0
//! to [`MAX_DELAY_MS`], fractional: linear interpolation between samples)
//! and can be inverted. Auto sends the LFE to the outputs marked full range
//! (the fronts unless set). Solo and mute, per input and per output, are
//! for listening tests: the matrix stays as set, only what is heard
//! changes.
//!
//! A 2.1 broadcast ([`Outputs::Sub`]) sends the third and fourth outputs
//! to a subwoofer: auto gives them what the fronts get, and a crossover
//! (Linkwitz-Riley, 24 dB per octave: two Butterworth sections) low passes
//! them and high passes the fronts at [`MixSettings::crossover_hz`], each
//! side on its own (the subwoofer gets the low end of the left and of the
//! right, and may mix them itself). With a mono subwoofer
//! ([`Outputs::SubMono`], [`Outputs::Center`], [`Outputs::Surround`]) the
//! sixth output is the low end of all the speakers together; 3.1
//! ([`Outputs::Center`]) and 5.1 ([`Outputs::Surround`]) have the centre on
//! the fifth output, high passed as the fronts.
//!
//! The control side sets [`MixSettings`] on a [`MixHandle`]; the encode
//! thread's [`Mixer`] takes them from its next block, without stopping the
//! broadcast (as the playback EQ). Nothing on the encode thread allocates
//! once the mixer is built.
//!
//! # Its parts in the processing chain
//!
//! The mixer does the work of several stages of the chain (crate
//! chain-api), each a part of its own:
//!
//! - [`MatrixStage`], the matrix: the module of the spatial slot
//!   ([`chain_api::SpatialModule`]). Its coefficients ([`source_matrix`]) say
//!   nothing of the outputs' levels, solo or mute
//! - the output mapping ([`output_map`]): the outputs' levels, mono groups,
//!   solo, mute and polarity
//! - the outputs' delays (`delay`), a part of the output mapping too, but
//!   per lane and to a fraction of a sample, which the mapping's delay is
//!   not
//! - the outputs' equalizers, the crossover and the subwoofer's limiter:
//!   the outputs' calibration, which comes after the fan-out in the chain
//! - the stereo width, over a pair of lanes after the equalizers
//!
//! [`Mixer`] runs them in the order they have always had, on the encode
//! thread of each stream. The encode threads (crate pipeline) call its parts
//! themselves, since the crossfeed and the playback EQ work between them: the
//! module a block at a time, as any module of the slot, the others a frame
//! at a time.
//!
//! No settings file, no preset and no IPC type belongs here (they are the
//! core's, `matrix_mix`), and no LE Audio type: which outputs a stream has
//! is told as [`Outputs`].
//!
//! The log lines keep the target they had in the pipeline (`pipeline::mix`).

#![forbid(unsafe_code)]

mod delay;
mod lane_map;
mod matrix;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use chain_api::{ChannelLayout, OutputMap, ParamCell, SpatialModule, Stage, UNSEEN};
use dsp::biquad::{Biquad, Coeffs};
use dsp::eq::{EqHandle, EqProcessor, EqSettings};
use speaker_layout::speaker::*;
use speaker_layout::{CENTER_LANE, LANES, MAX_INPUT, MINUS_3DB, SUB_LANE, speakers};

use delay::Delays;
use lane_map::LaneMap;
pub use lane_map::output_map;
pub use matrix::MatrixStage;

/// The log target this code had in the pipeline's mix.rs, which log filters
/// match on
const LOG_TARGET: &str = "pipeline::mix";

/// The input columns: a speaker each
pub const INPUTS: usize = 8;
/// The speaker bits of the columns, in column order
pub const INPUT_SPEAKERS: [u32; INPUTS] =
    [FRONT_LEFT, FRONT_RIGHT, FRONT_CENTER, LOW_FREQUENCY, BACK_LEFT, BACK_RIGHT, SIDE_LEFT, SIDE_RIGHT];
/// Column names, as the UI shows them
pub const INPUT_NAMES: [&str; INPUTS] = ["FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR"];
/// Row names (the lanes)
pub const OUTPUT_NAMES: [&str; LANES] = ["FL", "FR", "RL", "RR", "C", "SUB"];
/// Longest delay of an output
pub const MAX_DELAY_MS: f32 = 500.0;
/// Largest shift between the earbuds set by ear, either way (us)
pub const PAIR_SHIFT_MAX_US: i32 = 100_000;
/// Largest balance between the earbuds set by ear, either way (mdB)
pub const PAIR_BALANCE_MAX_MDB: i32 = 12_000;
/// Highest gain of a cell, either sign (+12 dB)
pub const MAX_GAIN: f32 = 4.0;
/// The crossover of a 2.1 broadcast (Hz): its range and default
pub const CROSSOVER_MIN_HZ: f32 = 40.0;
pub const CROSSOVER_MAX_HZ: f32 = 500.0;
pub const CROSSOVER_DEFAULT_HZ: f32 = 80.0;
/// The centre into both fronts (dB) unless set
pub const CENTER_DEFAULT_DB: f32 = -3.0;
/// The LFE into both fronts (dB) unless set
pub const LFE_DEFAULT_DB: f32 = -6.0;
/// The outputs auto sends the LFE to unless set: the fronts
pub const FULL_RANGE_DEFAULT: [bool; LANES] = [true, true, false, false, false, false];
/// The rear's and the centre's equalizers are the front's unless set apart
pub const EQ_AS_FRONT_DEFAULT: [bool; 4] = [false, true, true, false];
/// Stereo width: at most twice the difference between the sides
pub const WIDTH_MAX: f32 = 2.0;
/// Stereo width: where the low width gives way to the high one (Hz)
pub const WIDTH_SPLIT_MIN_HZ: f32 = 100.0;
pub const WIDTH_SPLIT_MAX_HZ: f32 = 2000.0;
pub const WIDTH_SPLIT_DEFAULT_HZ: f32 = 300.0;

/// What the six outputs (lanes) of a broadcast feed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outputs {
    /// Only the fronts are sent: the rest folded into them
    Front,
    /// Front and rear speakers
    Rear,
    /// 2.1: the fronts, and the subwoofer's left and right on the third
    /// and fourth outputs
    Sub,
    /// 2.1, a mono subwoofer: the fronts, the subwoofer on the sixth
    /// output
    SubMono,
    /// 3.1: the fronts, the centre on the fifth output, a mono subwoofer
    /// on the sixth
    Center,
    /// 5.1: the fronts, the rear, the centre on the fifth output, a mono
    /// subwoofer on the sixth
    Surround,
}

/// The two outputs a stereo (A2DP) stream of a mixer takes
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StereoPart {
    /// The fronts, the rest folded into them
    #[default]
    Front,
    /// 4.0 over two stereo streams (classic surround): this one the
    /// fronts, the other the rear
    PairFront,
    /// 4.0 over two stereo streams: this one the rear
    PairRear,
}

impl StereoPart {
    /// The mixer's outputs for it
    pub fn outputs(self) -> Outputs {
        match self {
            StereoPart::Front => Outputs::Front,
            StereoPart::PairFront | StereoPart::PairRear => Outputs::Rear,
        }
    }

    /// The first of its two lanes
    pub fn first_lane(self) -> usize {
        if self == StereoPart::PairRear { 2 } else { 0 }
    }

    fn of(v: u8) -> StereoPart {
        match v {
            1 => StereoPart::PairFront,
            2 => StereoPart::PairRear,
            _ => StereoPart::Front,
        }
    }

    fn code(self) -> u8 {
        match self {
            StereoPart::Front => 0,
            StereoPart::PairFront => 1,
            StereoPart::PairRear => 2,
        }
    }
}

/// The equalizers of a broadcast's outputs: the fronts', the rear's, the
/// centre's (3.1) and the subwoofer's (2.1, 3.1)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqGroup {
    Front,
    Rear,
    Center,
    Sub,
}

impl EqGroup {
    pub const ALL: [EqGroup; 4] = [EqGroup::Front, EqGroup::Rear, EqGroup::Center, EqGroup::Sub];

    pub fn index(self) -> usize {
        self as usize
    }
}

/// What a lane is to the crossover
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Band {
    /// As it is (no subwoofer, or unused)
    Full,
    /// A main speaker: high passed (unless full range)
    Main,
    /// The subwoofer: low passed
    Low,
}

impl Outputs {
    /// A subwoofer layout (the crossover runs)
    pub fn has_sub(self) -> bool {
        matches!(self, Outputs::Sub | Outputs::SubMono | Outputs::Center | Outputs::Surround)
    }

    /// The rear outputs (RL RR) are rear speakers
    pub fn has_rear(self) -> bool {
        matches!(self, Outputs::Rear | Outputs::Surround)
    }

    /// The first so many lanes hold all that is sent: two outputs take
    /// only the fronts
    fn lanes_sent(self) -> usize {
        if self == Outputs::Front { 2 } else { LANES }
    }

    /// Each lane's equalizer (None: the lane is unused)
    pub fn eq_groups(self) -> [Option<EqGroup>; LANES] {
        use EqGroup::*;
        match self {
            Outputs::Front => [Some(Front), Some(Front), None, None, None, None],
            Outputs::Rear => [Some(Front), Some(Front), Some(Rear), Some(Rear), None, None],
            Outputs::Sub => [Some(Front), Some(Front), Some(Sub), Some(Sub), None, None],
            Outputs::SubMono => [Some(Front), Some(Front), None, None, None, Some(Sub)],
            Outputs::Center => [Some(Front), Some(Front), None, None, Some(Center), Some(Sub)],
            Outputs::Surround => [Some(Front), Some(Front), Some(Rear), Some(Rear), Some(Center), Some(Sub)],
        }
    }

    /// The speaker of each lane (0: the lane is unused)
    pub fn layout(self) -> ChannelLayout {
        const SUB: u32 = LOW_FREQUENCY;
        ChannelLayout::of(&match self {
            Outputs::Front => [FRONT_LEFT, FRONT_RIGHT, 0, 0, 0, 0],
            Outputs::Rear => [FRONT_LEFT, FRONT_RIGHT, BACK_LEFT, BACK_RIGHT, 0, 0],
            Outputs::Sub => [FRONT_LEFT, FRONT_RIGHT, SUB, SUB, 0, 0],
            Outputs::SubMono => [FRONT_LEFT, FRONT_RIGHT, 0, 0, 0, SUB],
            Outputs::Center => [FRONT_LEFT, FRONT_RIGHT, 0, 0, FRONT_CENTER, SUB],
            Outputs::Surround => [FRONT_LEFT, FRONT_RIGHT, BACK_LEFT, BACK_RIGHT, FRONT_CENTER, SUB],
        })
    }

    fn bands(self) -> [Band; LANES] {
        use Band::*;
        match self {
            Outputs::Front | Outputs::Rear => [Full; LANES],
            Outputs::Sub => [Main, Main, Low, Low, Full, Full],
            Outputs::SubMono => [Main, Main, Full, Full, Full, Low],
            Outputs::Center => [Main, Main, Full, Full, Main, Low],
            Outputs::Surround => [Main, Main, Main, Main, Main, Low],
        }
    }
}

/// A matrix: per output lane, the gain of each input column
pub type Matrix = [[f32; INPUTS]; LANES];

/// What the user set
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MixSettings {
    /// The matrix computed from the levels below (else `matrix` as set)
    pub auto: bool,
    /// Auto: the centre into both fronts (dB)
    pub center_db: f32,
    /// Auto: the LFE into both fronts (dB); with a subwoofer, into it alone
    pub lfe_db: f32,
    /// Auto: the back and side speakers (dB): into the rear outputs, or
    /// (a stream without rear outputs) into the fronts at a further -3 dB
    pub surround_db: f32,
    /// Auto: each row scaled down so its gains sum to 1 at most (no
    /// overflow, everything a little quieter)
    pub normalize: bool,
    /// The matrix when not auto
    pub matrix: Matrix,
    /// Per output: its delay (ms)
    pub delay_ms: [f32; LANES],
    /// Per output: polarity inverted
    pub invert: [bool; LANES],
    /// 2.1: where the subwoofer takes over (Hz): the fronts' high pass,
    /// and the subwoofer's low pass unless `sub_crossover_hz`
    pub crossover_hz: f32,
    /// 2.1: the subwoofer's low pass apart from the fronts' high pass (Hz);
    /// None: at `crossover_hz` (the two sum flat only there)
    pub sub_crossover_hz: Option<f32>,
    /// The subwoofer's limiter: its ceiling (dBFS, [`SUB_LIMIT_MIN_DB`]
    /// to below 0), after its crossover and EQ (before the broadcast's
    /// volume), for a small speaker that rattles on peaks; None: off
    pub sub_limit_db: Option<f32>,
    /// 5.1: the rear's high pass apart from the fronts' (Hz; 0: the full
    /// range); None: the fronts'
    pub rear_crossover_hz: Option<f32>,
    /// 2.1: the fronts play the full range (no high pass), for speakers
    /// with a low end of their own
    pub mains_full_range: bool,
    /// Auto with a subwoofer: it plays the source's LFE alone, none of the
    /// other speakers' low end, and the fronts play the full range (no
    /// high pass: their low end is theirs). A source without an LFE leaves
    /// it silent.
    pub sub_lfe_only: bool,
    /// Auto without a subwoofer: per output, the LFE goes to it (at
    /// `lfe_db`)
    pub full_range: [bool; LANES],
    /// Stereo width of each pair of outputs (FL FR, and RL RR when they are
    /// the rear speakers) after the matrix, below and above
    /// `width_split_hz`: 1 as it is, 0 mono, up to [`WIDTH_MAX`] wider
    pub width: [f32; 2],
    /// The rear pair's (RL RR) width; None: as the front's
    pub width_rear: Option<[f32; 2]>,
    pub width_split_hz: f32,
    /// The rear pair's split while its width is its own; None: the front's
    pub width_rear_split_hz: Option<f32>,
    /// The outputs' equalizers by [`EqGroup`]; the rear's and the centre's
    /// are the front's while `eq_as_front` says so
    pub eq: [EqSettings; 4],
    pub eq_as_front: [bool; 4],
    /// Listening tests: only the soloed inputs (columns) and outputs (rows)
    /// are heard when any is, the muted ones never
    pub solo_in: [bool; INPUTS],
    pub mute_in: [bool; INPUTS],
    pub solo_out: [bool; LANES],
    pub mute_out: [bool; LANES],
    /// Each output's level (dB, after the matrix; 0: as it is)
    pub out_db: [f32; LANES],
    /// The front pair (FL FR), the rear pair (RL RR) or all four play the
    /// mean of their outputs
    pub mono_front: bool,
    pub mono_rear: bool,
    pub mono_all: bool,
    /// Tools > TWS, set by ear and applied on top of the matrix (not saved):
    /// the front pair's loudness balance (mdB, positive: lane 1 louder) and
    /// time shift (us, positive: lane 0 later), kept apart from the matrix's
    /// own levels and delays, and a Mono fold while setting them. Folded into
    /// the pair by [`MixSettings::with_pair_trim`] for a classic TWS stream.
    pub pair_balance_mdb: i32,
    pub pair_shift_us: i32,
    pub pair_mono: bool,
}

impl Default for MixSettings {
    fn default() -> Self {
        let mut s = MixSettings {
            auto: true,
            center_db: CENTER_DEFAULT_DB,
            lfe_db: LFE_DEFAULT_DB,
            surround_db: 0.0,
            normalize: false,
            matrix: [[0.0; INPUTS]; LANES],
            delay_ms: [0.0; LANES],
            invert: [false; LANES],
            crossover_hz: CROSSOVER_DEFAULT_HZ,
            sub_crossover_hz: None,
            sub_limit_db: None,
            rear_crossover_hz: None,
            mains_full_range: false,
            sub_lfe_only: false,
            full_range: FULL_RANGE_DEFAULT,
            width: [1.0; 2],
            width_rear: None,
            width_split_hz: WIDTH_SPLIT_DEFAULT_HZ,
            width_rear_split_hz: None,
            eq: [EqSettings::OFF; 4],
            eq_as_front: EQ_AS_FRONT_DEFAULT,
            solo_in: [false; INPUTS],
            mute_in: [false; INPUTS],
            solo_out: [false; LANES],
            mute_out: [false; LANES],
            out_db: [0.0; LANES],
            mono_front: false,
            mono_rear: false,
            mono_all: false,
            pair_balance_mdb: 0,
            pair_shift_us: 0,
            pair_mono: false,
        };
        s.matrix = auto_matrix(&[true; INPUTS], false, Outputs::Rear, &s);
        s
    }
}

impl MixSettings {
    /// Held to the ranges: gains within ±[`MAX_GAIN`], delays within 0 to
    /// [`MAX_DELAY_MS`], levels within -60 to +12 dB, the by-ear trim within
    /// [`PAIR_SHIFT_MAX_US`] and [`PAIR_BALANCE_MAX_MDB`], NaN as 0
    pub fn held(mut self) -> MixSettings {
        let fin = |x: f32, lo: f32, hi: f32, nan: f32| if x.is_finite() { x.clamp(lo, hi) } else { nan };
        self.center_db = fin(self.center_db, -60.0, 12.0, CENTER_DEFAULT_DB);
        self.lfe_db = fin(self.lfe_db, -60.0, 12.0, LFE_DEFAULT_DB);
        self.surround_db = fin(self.surround_db, -60.0, 12.0, 0.0);
        for row in &mut self.matrix {
            for g in row.iter_mut() {
                *g = fin(*g, -MAX_GAIN, MAX_GAIN, 0.0);
            }
        }
        for d in &mut self.delay_ms {
            *d = fin(*d, 0.0, MAX_DELAY_MS, 0.0);
        }
        self.crossover_hz = fin(self.crossover_hz, CROSSOVER_MIN_HZ, CROSSOVER_MAX_HZ, CROSSOVER_DEFAULT_HZ);
        self.sub_crossover_hz =
            self.sub_crossover_hz.map(|f| fin(f, CROSSOVER_MIN_HZ, CROSSOVER_MAX_HZ, self.crossover_hz));
        self.rear_crossover_hz = self.rear_crossover_hz.map(|f| {
            if f.is_finite() && f <= 0.0 { 0.0 } else { fin(f, CROSSOVER_MIN_HZ, CROSSOVER_MAX_HZ, self.crossover_hz) }
        });
        self.sub_limit_db = self.sub_limit_db.filter(|d| d.is_finite() && *d < 0.0).map(|d| d.max(SUB_LIMIT_MIN_DB));
        for w in self.width.iter_mut().chain(self.width_rear.iter_mut().flatten()) {
            *w = fin(*w, 0.0, WIDTH_MAX, 1.0);
        }
        self.width_split_hz = fin(self.width_split_hz, WIDTH_SPLIT_MIN_HZ, WIDTH_SPLIT_MAX_HZ, WIDTH_SPLIT_DEFAULT_HZ);
        self.width_rear_split_hz =
            self.width_rear_split_hz.map(|f| fin(f, WIDTH_SPLIT_MIN_HZ, WIDTH_SPLIT_MAX_HZ, self.width_split_hz));
        self.pair_shift_us = self.pair_shift_us.clamp(-PAIR_SHIFT_MAX_US, PAIR_SHIFT_MAX_US);
        self.pair_balance_mdb = self.pair_balance_mdb.clamp(-PAIR_BALANCE_MAX_MDB, PAIR_BALANCE_MAX_MDB);
        self
    }

    /// The stereo width is other than "as it is" (of either pair)
    pub fn width_set(&self) -> bool {
        self.width != [1.0; 2] || self.width_rear.is_some_and(|w| w != [1.0; 2])
    }

    /// The rear pair's width in force
    pub fn rear_width(&self) -> [f32; 2] {
        self.width_rear.unwrap_or(self.width)
    }

    /// The rear pair's split in force (Hz): its own only while its width
    /// is its own
    pub fn rear_split_hz(&self) -> f32 {
        self.width_rear.and(self.width_rear_split_hz).unwrap_or(self.width_split_hz)
    }

    /// The subwoofer's low pass in force (Hz)
    pub fn sub_cut_hz(&self) -> f32 {
        self.sub_crossover_hz.unwrap_or(self.crossover_hz)
    }

    /// The equalizer in force of `g`
    pub fn eq_of(&self, g: EqGroup) -> EqSettings {
        if self.eq_as_front[g.index()] { self.eq[EqGroup::Front.index()] } else { self.eq[g.index()] }
    }

    /// Any input or output soloed or muted
    pub fn monitoring(&self) -> bool {
        [&self.solo_in[..], &self.mute_in, &self.solo_out, &self.mute_out].iter().any(|v| v.contains(&true))
    }

    /// Without solo and mute (as saved)
    pub fn unmonitored(self) -> MixSettings {
        MixSettings {
            solo_in: [false; INPUTS],
            mute_in: [false; INPUTS],
            solo_out: [false; LANES],
            mute_out: [false; LANES],
            ..self
        }
    }

    /// The matrix with the earbud by-ear trim folded into the front pair and
    /// the trim cleared: lane 0 and lane 1 take the shift (us) as a delay and
    /// the balance (mdB) as a lower level of the quieter one (raising the
    /// louder one could clip), on top of the matrix's own, and Mono folds the
    /// pair. For a classic TWS stream, so the matrix's own delays and
    /// levels stay untouched (the trim is set by ear, not part of the matrix).
    pub fn with_pair_trim(mut self) -> MixSettings {
        let shift_ms = self.pair_shift_us as f32 / 1000.0;
        let (l, r) = if shift_ms >= 0.0 { (shift_ms, 0.0) } else { (0.0, -shift_ms) };
        self.delay_ms[0] = (self.delay_ms[0] + l).clamp(0.0, MAX_DELAY_MS);
        self.delay_ms[1] = (self.delay_ms[1] + r).clamp(0.0, MAX_DELAY_MS);
        let db = self.pair_balance_mdb as f32 / 1000.0;
        self.out_db[0] -= db.max(0.0);
        self.out_db[1] += db.min(0.0);
        self.mono_front |= self.pair_mono;
        self.without_pair_trim()
    }

    /// Without the earbud by-ear trim (as saved: it is set by ear, not kept)
    pub fn without_pair_trim(mut self) -> MixSettings {
        self.pair_balance_mdb = 0;
        self.pair_shift_us = 0;
        self.pair_mono = false;
        self
    }

    /// Input column `c` is heard (not muted, soloed if any is)
    pub fn input_heard(&self, c: usize) -> bool {
        heard(&self.solo_in, &self.mute_in, c)
    }

    /// Output `l` is heard (not muted, soloed if any is)
    pub fn output_heard(&self, l: usize) -> bool {
        heard(&self.solo_out, &self.mute_out, l)
    }
}

fn heard(solo: &[bool], mute: &[bool], i: usize) -> bool {
    let soloed = !solo.contains(&true) || solo.get(i).copied().unwrap_or(false);
    soloed && !mute.get(i).copied().unwrap_or(false)
}

/// The lowest ceiling of the subwoofer's limiter (dBFS)
pub const SUB_LIMIT_MIN_DB: f32 = -30.0;
/// The limiter's attack and release
const LIMIT_ATTACK_S: f32 = 0.002;
const LIMIT_RELEASE_S: f32 = 0.25;

/// A peak limiter over the subwoofer's outputs (one gain for all, so a
/// stereo subwoofer keeps its balance): the peaks followed fast and let go
/// slowly, the gain brought down so that they stay at the ceiling; what
/// the attack lets through is clipped there
#[derive(Clone, Copy, Debug, Default)]
struct Limiter {
    /// Linear; 0: off
    ceiling: f32,
    env: f32,
    attack: f32,
    release: f32,
}

impl Limiter {
    fn set(&mut self, db: Option<f32>, rate: f32) {
        self.ceiling = db.map_or(0.0, db_to_lin);
        let coef = |s: f32| 1.0 - (-1.0 / (s * rate)).exp();
        (self.attack, self.release) = (coef(LIMIT_ATTACK_S), coef(LIMIT_RELEASE_S));
        if self.ceiling == 0.0 {
            self.env = 0.0;
        }
    }

    /// The gain for a frame whose loudest sample is `peak`
    #[inline]
    fn gain(&mut self, peak: f32) -> f32 {
        if self.ceiling == 0.0 {
            return 1.0;
        }
        if !self.env.is_finite() {
            self.env = 0.0;
        }
        let peak = if peak.is_finite() { peak } else { self.ceiling };
        let k = if peak > self.env { self.attack } else { self.release };
        self.env += k * (peak - self.env);
        if self.env > self.ceiling { self.ceiling / self.env } else { 1.0 }
    }
}

fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// The column of a speaker bit (the front left / right of centre count as
/// front left / right); None for one without a column
pub fn speaker_column(bit: u32) -> Option<usize> {
    match bit {
        FRONT_LEFT_OF_CENTER => Some(0),
        FRONT_RIGHT_OF_CENTER => Some(1),
        b => INPUT_SPEAKERS.iter().position(|&s| s == b),
    }
}

/// The column of each interleaved input channel of a source of `channels`
/// with the speakers of `mask` (0: the usual ones of the count)
pub fn input_columns(channels: usize, mask: u32) -> [Option<usize>; MAX_INPUT] {
    let sp = speakers(channels, mask);
    std::array::from_fn(|i| if i < channels { speaker_column(sp[i]) } else { None })
}

/// The interleaved input channels that are the back centre speaker (6.1):
/// it has no column of its own and plays as the back left and right, at
/// -3 dB in each (as the LE encode thread without a mixer sends it to both
/// rears)
pub fn back_center_inputs(channels: usize, mask: u32) -> [bool; MAX_INPUT] {
    let sp = speakers(channels, mask);
    std::array::from_fn(|i| i < channels && sp[i] == BACK_CENTER)
}

/// The speakers of the source that no column takes (they are not heard):
/// their mask bits
pub fn unused_speakers(channels: usize, mask: u32) -> u32 {
    let sp = speakers(channels, mask);
    sp.iter()
        .take(channels)
        .filter(|&&bit| bit != 0 && bit != BACK_CENTER && speaker_column(bit).is_none())
        .fold(0, |all, bit| all | bit)
}

/// Whether two masks name the same speakers for a source of `channels`
/// (0, or a mask with too few bits, is the usual one of the count)
pub fn same_speakers(channels: usize, a: u32, b: u32) -> bool {
    speakers(channels, a) == speakers(channels, b)
}

/// The columns the source has (a back centre speaker counts as the back
/// left and right)
pub fn present_columns(channels: usize, mask: u32) -> [bool; INPUTS] {
    let mut present = [false; INPUTS];
    for c in input_columns(channels, mask).into_iter().flatten() {
        present[c] = true;
    }
    if back_center_inputs(channels, mask).contains(&true) {
        (present[4], present[5]) = (true, true);
    }
    present
}

/// The auto matrix for a source with the columns `present` (`mono`: a
/// single channel, played on every output) and the stream's outputs.
/// Fronts: front left / right as they are, the centre and the LFE into
/// both. Rear outputs: back and side make the rear (-3 dB each when a
/// source has both), a source without them plays its front on the rear
/// too. No rear outputs: back and side folded into the fronts at -3 dB
/// (ITU-R BS.775, as the stereo downmix). The LFE goes to the outputs
/// marked full range. 2.1: the subwoofer outputs get what the fronts get
/// (the crossover keeps their low end), and the LFE goes to the subwoofer
/// alone.
pub fn auto_matrix(present: &[bool; INPUTS], mono: bool, outputs: Outputs, s: &MixSettings) -> Matrix {
    let half = |a: &[f32; INPUTS], b: &[f32; INPUTS]| -> [f32; INPUTS] { std::array::from_fn(|c| 0.5 * (a[c] + b[c])) };
    // With a subwoofer the LFE is its alone, not the other speakers': as
    // loud as the source has it at the default LFE level, louder or quieter
    // with that level. The rows changed are normalized again.
    let lfe_to_sub = |m: &mut Matrix, subs: &[usize]| {
        let lfe = !mono && present[3];
        if s.sub_lfe_only {
            for (l, row) in m.iter_mut().enumerate() {
                if subs.contains(&l) {
                    *row = [0.0; INPUTS];
                    if lfe {
                        row[3] = db_to_lin(s.lfe_db - LFE_DEFAULT_DB).min(MAX_GAIN);
                    }
                } else if lfe {
                    row[3] = 0.0;
                }
            }
            return;
        }
        if !lfe {
            return;
        }
        for (l, row) in m.iter_mut().enumerate() {
            let sub = subs.contains(&l);
            row[3] = if sub { db_to_lin(s.lfe_db - LFE_DEFAULT_DB).min(MAX_GAIN) } else { 0.0 };
            let sum: f32 = row.iter().map(|g| g.abs()).sum();
            if sub && s.normalize && sum > 1.0 {
                row.iter_mut().for_each(|g| *g /= sum);
            }
        }
    };
    match outputs {
        Outputs::Sub => {
            let mut m = auto_matrix(present, mono, Outputs::Front, s);
            (m[2], m[3]) = (m[0], m[1]);
            lfe_to_sub(&mut m, &[2, 3]);
            return m;
        }
        // The subwoofer: half of each front (a sound on both at once as
        // loud as on each)
        Outputs::SubMono => {
            let mut m = auto_matrix(present, mono, Outputs::Front, s);
            m[SUB_LANE] = half(&m[0], &m[1]);
            lfe_to_sub(&mut m, &[SUB_LANE]);
            return m;
        }
        // The centre speaker on its own output (not in the fronts), as
        // loud as the source has it at the default centre level and
        // louder or quieter with that level; a source without one: half
        // of each front. The subwoofer gets everything the fronts and the
        // centre get.
        // 5.1 as 3.1, with the rear on its own outputs (out of the fronts)
        // and the subwoofer still getting everything
        Outputs::Center | Outputs::Surround => {
            let mut m = auto_matrix(present, mono, Outputs::Front, s);
            let sub = half(&m[0], &m[1]);
            if outputs == Outputs::Surround {
                let rear = auto_matrix(present, mono, Outputs::Rear, s);
                (m[0], m[1], m[2], m[3]) = (rear[0], rear[1], rear[2], rear[3]);
            }
            if !mono && present[2] {
                (m[0][2], m[1][2]) = (0.0, 0.0);
                m[CENTER_LANE] = [0.0; INPUTS];
                m[CENTER_LANE][2] = db_to_lin(s.center_db - CENTER_DEFAULT_DB).min(MAX_GAIN);
            } else {
                m[CENTER_LANE] = half(&m[0], &m[1]);
            }
            m[SUB_LANE] = sub;
            lfe_to_sub(&mut m, &[SUB_LANE]);
            return m;
        }
        Outputs::Front | Outputs::Rear => {}
    }
    let rear_out = outputs == Outputs::Rear;
    let mut m = [[0.0f32; INPUTS]; LANES];
    if mono {
        // The single channel's column is the centre's (the usual mask of
        // one channel); any present column plays everywhere
        for (c, _) in present.iter().enumerate().filter(|(_, p)| **p) {
            for lane in &mut m {
                lane[c] = 1.0;
            }
        }
        return m;
    }
    let (c, lfe, sur) = (db_to_lin(s.center_db), db_to_lin(s.lfe_db), db_to_lin(s.surround_db));
    m[0][0] = 1.0;
    m[1][1] = 1.0;
    (m[0][2], m[1][2]) = (c, c);
    (m[0][3], m[1][3]) = (lfe, lfe);
    let (bl, br, sl, sr) = (present[4], present[5], present[6], present[7]);
    if rear_out {
        let kl = if bl && sl { MINUS_3DB } else { 1.0 };
        let kr = if br && sr { MINUS_3DB } else { 1.0 };
        (m[2][4], m[2][6]) = (sur * kl, sur * kl);
        (m[3][5], m[3][7]) = (sur * kr, sur * kr);
        if !(bl || br || sl || sr) {
            (m[2], m[3]) = (m[0], m[1]);
        }
    } else {
        let k = MINUS_3DB * sur;
        (m[0][4], m[0][6]) = (k, k);
        (m[1][5], m[1][7]) = (k, k);
    }
    // The LFE to the outputs marked full range (the rear ones only when
    // sent)
    for (l, row) in m.iter_mut().enumerate() {
        row[3] = if s.full_range[l] && (l < 2 || (rear_out && l < 4)) { lfe } else { 0.0 };
    }
    for row in &mut m {
        for (g, p) in row.iter_mut().zip(present) {
            if !p {
                *g = 0.0;
            }
        }
        if s.normalize {
            let sum: f32 = row.iter().map(|g| g.abs()).sum();
            if sum > 1.0 {
                row.iter_mut().for_each(|g| *g /= sum);
            }
        }
    }
    m
}

/// The matrix in force for a source (`channels`, `mask`) and the stream's
/// outputs: auto, or the one set (its columns the source lacks at 0)
pub fn effective_matrix(channels: usize, mask: u32, outputs: Outputs, s: &MixSettings) -> Matrix {
    let present = present_columns(channels, mask);
    if s.auto {
        return auto_matrix(&present, channels == 1, outputs, s);
    }
    let mut m = s.matrix;
    for row in &mut m {
        for (g, p) in row.iter_mut().zip(&present) {
            if !p {
                *g = 0.0;
            }
        }
    }
    m
}

/// The coefficients of [`MatrixStage`]: [`effective_matrix`] with the inputs
/// that are not heard (solo, mute) at 0
pub fn source_matrix(channels: usize, mask: u32, outputs: Outputs, s: &MixSettings) -> Matrix {
    let m = effective_matrix(channels, mask, outputs, s);
    m.map(|row| std::array::from_fn(|c| if s.input_heard(c) { row[c] } else { 0.0 }))
}

struct Shared {
    settings: ParamCell<MixSettings>,
    /// Feeds a broadcast of 5.1 on two adapters: 5.1's outputs, whatever
    /// few of them it sends
    half: AtomicBool,
    /// [`StereoPart`]: what a stereo stream takes of it
    part: AtomicU8,
    /// For the log: "Auracast mixer", "TWS mixer"
    name: &'static str,
}

/// The mixer settings of the broadcast running, shared by the control side
/// (which sets them) and the encode thread (which reads them)
#[derive(Clone)]
pub struct MixHandle(Arc<Shared>, Option<StereoPart>);

impl Default for MixHandle {
    fn default() -> Self {
        MixHandle::named("Auracast mixer")
    }
}

impl std::fmt::Debug for MixHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("MixHandle").field(&self.get()).finish()
    }
}

impl MixHandle {
    /// Default settings, logged as `name`
    pub fn named(name: &'static str) -> MixHandle {
        MixHandle(
            Arc::new(Shared {
                settings: ParamCell::new(MixSettings::default()),
                half: AtomicBool::new(false),
                part: AtomicU8::new(0),
                name,
            }),
            None,
        )
    }

    /// The name it is logged with
    pub fn name(&self) -> &'static str {
        self.0.name
    }

    /// New settings (held to the ranges): the encode thread takes them from
    /// its next block
    pub fn set(&self, settings: MixSettings) {
        self.0.settings.set(settings.held());
    }

    pub fn get(&self) -> MixSettings {
        self.0.settings.get()
    }

    /// Whether the broadcast it feeds is a half of 5.1 on two adapters
    /// (before the encode thread starts)
    pub fn set_half(&self, half: bool) {
        self.0.half.store(half, Ordering::Release);
    }

    /// What a stereo stream started from now on takes of it
    pub fn set_stereo_part(&self, part: StereoPart) {
        self.0.part.store(part.code(), Ordering::Release);
    }

    pub fn stereo_part(&self) -> StereoPart {
        self.1.unwrap_or_else(|| StereoPart::of(self.0.part.load(Ordering::Acquire)))
    }

    /// The same mixer (its settings shared) for a stream that takes `part`
    /// whatever [`MixHandle::set_stereo_part`] says: classic surround's
    /// rear as a second stream of this process (one adapter for both)
    pub fn with_part(&self, part: StereoPart) -> MixHandle {
        MixHandle(self.0.clone(), Some(part))
    }

    /// See [`MixHandle::set_half`]
    pub fn is_half(&self) -> bool {
        self.0.half.load(Ordering::Acquire)
    }

    /// The settings if they changed since `seen` (the encode thread's side)
    fn changed(&self, seen: &mut u64) -> Option<MixSettings> {
        self.0.settings.changed(seen)
    }
}

/// The mixer on the encode thread, for one source format and stream
pub struct Mixer {
    handle: MixHandle,
    seen: u64,
    channels: usize,
    mask: u32,
    outputs: Outputs,
    rate: f32,
    matrix: MatrixStage,
    map: LaneMap,
    delays: Delays,
    /// 2.1: per lane, the crossover's two sections (none: the lane as it is)
    crossover: [Option<[Biquad; 2]>; LANES],
    /// Stereo width (see [`Width`])
    width: Width,
    /// The subwoofer's limiter, and the lanes it acts on
    limiter: Limiter,
    limited: [bool; LANES],
    /// Per lane: its group, the equalizer the settings go to and its
    /// processor (one channel)
    eq: [Option<(EqGroup, EqHandle, EqProcessor)>; LANES],
    /// One lane's samples at a time for its equalizer
    eq_scratch: Vec<f32>,
    /// The settings in force leave a stereo stream as the fronts are (see
    /// [`Mixer::transparent`])
    plain: bool,
    /// The caller left the mixer out of the last round
    bypassed: bool,
    /// See [`Mixer::delay_us`]
    delay_us: u32,
    /// Fold the earbud by-ear trim into the front pair ([`MixSettings::with_pair_trim`]):
    /// on for a classic TWS stream, off for LE (its own atomics) and broadcasts
    pair_trim: bool,
}

/// The samples a lane's equalizer takes at a time
const EQ_SCRATCH: usize = 256;

/// The stereo width of the pairs of lanes, after the matrix and before the
/// delays: the difference between the sides (S of M/S) is split by a
/// first-order low pass, each part scaled by its width, and the pair made
/// again. Mono content (S = 0) passes as it is; a pair wider than it was is
/// turned down by `gain` so that a side alone cannot go over full scale.
#[derive(Clone, Copy)]
struct Width {
    /// Per pair, below and above the split (1: as it is; both 1: the pair
    /// is not touched)
    w: [[f32; 2]; 2],
    /// Per pair: the level that keeps a wider pair under full scale
    gain: [f32; 2],
    /// Per pair: the low pass's coefficient
    a: [f32; 2],
    /// Per pair: the low pass's state
    low: [f32; 2],
    /// The pairs it applies to: FL FR, and RL RR when they are speakers
    pairs: usize,
}

impl Width {
    fn set(&mut self, s: &MixSettings, rate: f32, outputs: Outputs) {
        if !s.width_set() {
            // Off: as it is, bit for bit
            *self = Width { w: [[1.0; 2]; 2], gain: [1.0; 2], a: self.a, low: [0.0; 2], pairs: self.pairs };
            return;
        }
        self.w = [s.width, s.rear_width()];
        for (g, w) in self.gain.iter_mut().zip(&self.w) {
            let widest = w[0].max(w[1]);
            *g = if widest > 1.0 { 2.0 / (1.0 + widest) } else { 1.0 };
        }
        let coef = |hz: f32| 1.0 - (-2.0 * std::f32::consts::PI * hz / rate).exp();
        self.a = [coef(s.width_split_hz), coef(s.rear_split_hz())];
        self.pairs = if outputs.has_rear() { 2 } else { 1 };
    }

    #[inline]
    fn apply(&mut self, s: &mut [f32; LANES]) {
        for p in 0..self.pairs {
            if self.w[p] == [1.0; 2] {
                continue;
            }
            let (l, r) = (s[2 * p], s[2 * p + 1]);
            let l = if l.is_finite() { l } else { 0.0 };
            let r = if r.is_finite() { r } else { 0.0 };
            let (mid, side) = (0.5 * (l + r), 0.5 * (l - r));
            let low = &mut self.low[p];
            if !low.is_finite() {
                *low = 0.0;
            }
            *low += self.a[p] * (side - *low);
            let side = self.w[p][0] * *low + self.w[p][1] * (side - *low);
            s[2 * p] = (mid + side) * self.gain[p];
            s[2 * p + 1] = (mid - side) * self.gain[p];
        }
    }
}

/// A stereo, mono or split broadcast (no matrix): after the fixed downmix,
/// the fronts' EQ and stereo width of the broadcast's settings. The width
/// is left out for a mono broadcast (its side is gone anyway).
pub struct StereoPost {
    handle: MixHandle,
    seen: u64,
    rate: f32,
    with_width: bool,
    width: Width,
    eq_handle: EqHandle,
    eq: EqProcessor,
}

impl StereoPost {
    /// For two lanes at `rate` (Hz). Allocates.
    pub fn new(handle: MixHandle, rate: u32, with_width: bool) -> StereoPost {
        let eq_handle = EqHandle::default();
        let mut p = StereoPost {
            handle,
            seen: UNSEEN,
            rate: rate.max(1) as f32,
            with_width,
            width: Width { w: [[1.0; 2]; 2], gain: [1.0; 2], a: [0.0; 2], low: [0.0; 2], pairs: 1 },
            eq: EqProcessor::new(eq_handle.clone(), rate.max(1), 2),
            eq_handle,
        };
        p.refresh();
        p
    }

    /// Takes changed settings (unless the control side holds them now)
    pub fn refresh(&mut self) {
        let Some(s) = self.handle.changed(&mut self.seen) else { return };
        let s = MixSettings { width_rear: None, ..s };
        if self.with_width {
            self.width.set(&s, self.rate, Outputs::Front);
        }
        self.eq_handle.set(s.eq_of(EqGroup::Front));
        tracing::debug!(
            target: LOG_TARGET,
            "{} (no matrix): stereo width {:.0} % below {} Hz, {:.0} % above{}",
            self.handle.name(),
            s.width[0] * 100.0,
            s.width_split_hz,
            s.width[1] * 100.0,
            if self.with_width { "" } else { " (not used: mono)" }
        );
    }

    /// The EQ changes the audio now (the caller goes block by block then)
    pub fn eq_active(&mut self) -> bool {
        self.eq.active()
    }

    /// The EQ over a block of interleaved stereo, in place
    pub fn eq_block(&mut self, buf: &mut [f32]) {
        self.eq.process(buf);
    }

    /// The width of one frame (lanes 0 and 1)
    #[inline]
    pub fn post(&mut self, s: &mut [f32; LANES]) {
        if self.with_width {
            self.width.apply(s);
        }
    }

    /// Drops the width's filter state (an old stream's)
    pub fn reset(&mut self) {
        self.width.low = [0.0; 2];
    }
}

impl Mixer {
    /// For a source of `channels` with the speakers of `mask` at `rate`
    /// (Hz), a stream with those outputs. Allocates, and stays where it is
    /// built.
    pub fn new(handle: MixHandle, channels: usize, mask: u32, outputs: Outputs, rate: u32) -> Box<Mixer> {
        let unused = unused_speakers(channels, mask);
        if unused != 0 {
            tracing::warn!(target: LOG_TARGET, "{}: no column for the source's speakers 0x{unused:x}, they are not heard", handle.name());
        }
        let mut m = Box::new(Mixer {
            handle,
            seen: UNSEEN,
            channels,
            mask,
            outputs,
            rate: rate.max(1) as f32,
            matrix: MatrixStage::new(channels, mask, outputs),
            map: LaneMap::of(&OutputMap::through(LANES)),
            delays: Delays::new(rate, outputs),
            crossover: [None; LANES],
            width: Width { w: [[1.0; 2]; 2], gain: [1.0; 2], a: [0.0; 2], low: [0.0; 2], pairs: 1 },
            limiter: Limiter::default(),
            limited: if outputs.has_sub() { outputs.bands().map(|b| b == Band::Low) } else { [false; LANES] },
            eq: std::array::from_fn(|l| {
                outputs.eq_groups()[l].map(|g| {
                    let h = EqHandle::default();
                    (g, h.clone(), EqProcessor::new(h, rate.max(1), 1))
                })
            }),
            eq_scratch: vec![0.0; EQ_SCRATCH],
            plain: false,
            bypassed: false,
            delay_us: 0,
            pair_trim: false,
        });
        m.refresh();
        m
    }

    /// Fold the earbud by-ear trim ([`MixSettings::with_pair_trim`]) into the
    /// front pair from now on: a classic TWS stream sets its earbud shift and
    /// balance this way, kept apart from the matrix. Off by default.
    pub fn enable_pair_trim(&mut self) {
        self.pair_trim = true;
        self.seen = UNSEEN;
        self.refresh();
    }

    /// Takes changed settings (unless the control side holds them now)
    pub fn refresh(&mut self) {
        let Some(s) = self.handle.changed(&mut self.seen) else { return };
        // A classic TWS stream folds the earbud by-ear trim into the pair here,
        // so the matrix's own delays and levels stay as the user set them
        let s = if self.pair_trim { s.with_pair_trim() } else { s };
        let m = source_matrix(self.channels, self.mask, self.outputs, &s);
        self.matrix.set(&m);
        self.map = LaneMap::of(&output_map(self.outputs, &s));
        self.delay_us = self.matrix.info().delay_us;
        self.delays.set(&s);
        self.set_crossover(&s);
        self.limiter.set(s.sub_limit_db.filter(|_| self.outputs.has_sub()), self.rate);
        self.width.set(&s, self.rate, self.outputs);
        for (g, h, _) in self.eq.iter().flatten() {
            h.set(s.eq_of(*g));
        }
        // The first output is the first input and the second the second
        // (a mono source's only one), neither delayed, inverted or widened
        self.plain = self.outputs == Outputs::Front
            && self.matrix.keeps_the_fronts(&self.map)
            && self.map.keeps_the_fronts_polarity()
            && self.delays.keeps_the_fronts()
            && self.width.w[0] == [1.0; 2];
        tracing::debug!(
            target: LOG_TARGET,
            "{}: {} matrix {:?}{}, delays {:?} ms, inverted {:?}{}{}",
            self.handle.name(),
            if s.auto { "auto" } else { "manual" },
            self.map.over(&m),
            if s.monitoring() {
                format!(" (solo in {:?} out {:?}, mute in {:?} out {:?})", s.solo_in, s.solo_out, s.mute_in, s.mute_out)
            } else {
                String::new()
            },
            s.delay_ms,
            s.invert,
            if !self.outputs.has_sub() {
                String::new()
            } else if s.sub_lfe_only {
                format!(", the subwoofer the LFE alone (to {} Hz), the fronts full range", s.sub_cut_hz())
            } else if s.mains_full_range {
                format!(", crossover {} Hz (the subwoofer only, the fronts full range)", s.sub_cut_hz())
            } else if s.sub_cut_hz() != s.crossover_hz {
                format!(", crossover: the fronts from {} Hz, the subwoofer to {} Hz", s.crossover_hz, s.sub_cut_hz())
            } else {
                format!(", crossover {} Hz", s.crossover_hz)
            } + &match s.sub_limit_db.filter(|_| self.outputs.has_sub()) {
                Some(db) => format!(", the subwoofer limited to {db} dBFS"),
                None => String::new(),
            },
            if s.width_set() {
                format!(
                    ", stereo width {:.0} % below {} Hz, {:.0} % above (rear {:.0} % below {} Hz, {:.0} %)",
                    s.width[0] * 100.0,
                    s.width_split_hz,
                    s.width[1] * 100.0,
                    s.rear_width()[0] * 100.0,
                    s.rear_split_hz(),
                    s.rear_width()[1] * 100.0
                )
            } else {
                String::new()
            }
        );
    }

    /// 2.1: the crossover's sections, keeping their state when only the
    /// frequency changes (no click while it is moved)
    fn set_crossover(&mut self, s: &MixSettings) {
        if !self.outputs.has_sub() {
            return;
        }
        let rate = f64::from(self.rate);
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let low = Coeffs::low_pass(rate, f64::from(s.sub_cut_hz()), q);
        let high = Coeffs::high_pass(rate, f64::from(s.crossover_hz), q);
        // 5.1's rear: its own high pass (or none) when set
        let rear = match s.rear_crossover_hz {
            Some(hz) if hz > 0.0 => Some(Some(Coeffs::high_pass(rate, f64::from(hz), q))),
            Some(_) => Some(None),
            None => None,
        };
        let surround = self.outputs == Outputs::Surround;
        for (l, (x, band)) in self.crossover.iter_mut().zip(self.outputs.bands()).enumerate() {
            let c = match band {
                Band::Full => None,
                Band::Main if surround && (2..4).contains(&l) && rear.is_some() => rear.flatten(),
                Band::Main if s.mains_full_range || s.sub_lfe_only => None,
                Band::Main => Some(high),
                Band::Low => Some(low),
            };
            match (c, x.as_mut()) {
                (None, _) => *x = None,
                (Some(c), Some(sections)) => sections.iter_mut().for_each(|b| b.set(c)),
                (Some(c), None) => {
                    let mut b = Biquad::default();
                    b.set(c);
                    *x = Some([b; 2]);
                }
            }
        }
    }

    /// The module of the spatial slot: the lanes of a block of the source.
    /// [`Mixer::map_outputs`] comes next.
    #[inline]
    pub fn spatial(&mut self) -> &mut impl SpatialModule {
        &mut self.matrix
    }

    /// The outputs' levels, mono groups, solo and mute over one frame of
    /// lanes, in place (their polarity comes in [`Mixer::post`])
    #[inline]
    pub fn map_outputs(&self, s: &mut [f32; LANES]) {
        self.map.mix(s);
    }

    /// The slot and the outputs' levels for one input frame (its channels,
    /// interleaved order)
    #[cfg(test)]
    fn apply(&self, ch: &[f32]) -> [f32; LANES] {
        let mut s = self.matrix.frame(ch);
        self.map.mix(&mut s);
        s
    }

    /// Stereo width, delay, crossover and (when `polarity`) the outputs'
    /// polarity of one frame of lanes, in place. A device stream (earbuds)
    /// applies the polarity last of all, in its service tail after the shift,
    /// Mono and balance, so it passes `false` here; a broadcast has no such
    /// tail and keeps the polarity here.
    #[inline]
    pub fn post(&mut self, s: &mut [f32; LANES], polarity: bool) {
        self.width.apply(s);
        self.delays.apply(s);
        for (x, sections) in s.iter_mut().zip(&mut self.crossover) {
            if let Some([a, b]) = sections {
                *x = b.process(a.process(f64::from(*x))) as f32;
            }
        }
        if polarity {
            self.map.polarity(s);
        }
    }

    /// The two earbuds' polarity (lanes 0 and 1) as a sign per side, for the
    /// service tail of a device stream to apply last (−1.0: inverted)
    pub fn pair_sign(&self) -> [f32; 2] {
        [self.map.sign_of(0), self.map.sign_of(1)]
    }

    /// The subwoofer's limiter over a block of outputs, after the
    /// broadcast's volume (the level its speaker gets)
    #[inline]
    pub fn limit(&mut self, s: &mut [f32; LANES]) {
        if self.limiter.ceiling > 0.0 {
            let peak = s
                .iter()
                .zip(&self.limited)
                .filter(|(_, on)| **on)
                .fold(0.0f32, |p, (x, _)| if x.is_finite() { p.max(x.abs()) } else { p });
            let g = self.limiter.gain(peak);
            let c = self.limiter.ceiling;
            for (x, _) in s.iter_mut().zip(&self.limited).filter(|(_, on)| **on) {
                *x = if x.is_finite() { (*x * g).clamp(-c, c) } else { 0.0 };
            }
        }
    }

    /// How much later the audio comes out because of its modules (us), as
    /// they say themselves. The outputs' delays, which the user sets, are
    /// not in it.
    pub fn delay_us(&self) -> u32 {
        self.delay_us
    }

    /// What the outputs feed (two: a pair of headphones or earbuds)
    pub fn outputs(&self) -> Outputs {
        self.outputs
    }

    /// Whether the two outputs are the source's fronts untouched now (the
    /// matrix, the delays, the polarity and the width change nothing), so
    /// that a stereo stream's caller can leave the mixer out of this round
    /// and convert the samples directly (takes changed settings first: call
    /// [`Mixer::refresh`] before). The delay lines are not written while it
    /// is left out: they are emptied when it comes back in.
    pub fn transparent(&mut self) -> bool {
        if self.bypassed && !self.plain {
            self.reset();
        }
        self.bypassed = self.plain;
        self.plain
    }

    /// Whether an output's equalizer changes the audio now (takes changed
    /// settings first: call [`Mixer::refresh`] before)
    pub fn eq_active(&mut self) -> bool {
        let mut any = false;
        for (_, _, p) in self.eq.iter_mut().flatten() {
            any |= p.active();
        }
        any
    }

    /// The outputs' equalizers over a block of `lanes` interleaved lanes
    /// (as the mixer made them), in place
    pub fn eq_block(&mut self, buf: &mut [f32], lanes: usize) {
        self.eq_lanes(buf, lanes, 0);
    }

    /// The equalizers of outputs `first`.. over a block of `lanes`
    /// interleaved channels, the first of them output `first` (a stereo
    /// stream's part of 4.0), in place
    pub fn eq_lanes(&mut self, buf: &mut [f32], lanes: usize, first: usize) {
        let n = buf.len() / lanes.max(1);
        for (l, slot) in self.eq.iter_mut().skip(first).enumerate().take(lanes) {
            let Some((_, _, p)) = slot.as_mut() else { continue };
            if !p.active() {
                continue;
            }
            let mut f0 = 0;
            while f0 < n {
                let m = (n - f0).min(EQ_SCRATCH);
                let scratch = &mut self.eq_scratch[..m];
                for (i, x) in scratch.iter_mut().enumerate() {
                    *x = buf[(f0 + i) * lanes + l];
                }
                p.process(scratch);
                for (i, x) in scratch.iter().enumerate() {
                    buf[(f0 + i) * lanes + l] = *x;
                }
                f0 += m;
            }
        }
    }

    /// Drops the delayed audio (an old stream's)
    pub fn reset(&mut self) {
        self.delays.reset();
        for b in self.crossover.iter_mut().flatten().flatten() {
            b.reset();
        }
        self.width.low = [0.0; 2];
        self.limiter.env = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_with_its_own_part_shares_the_settings_but_not_the_part() {
        let h = MixHandle::default();
        h.set_stereo_part(StereoPart::PairFront);
        let rear = h.with_part(StereoPart::PairRear);
        assert_eq!(h.stereo_part(), StereoPart::PairFront);
        assert_eq!(rear.stereo_part(), StereoPart::PairRear);
        h.set(MixSettings { center_db: -3.0, ..MixSettings::default() });
        assert_eq!(rear.get(), h.get());
    }

    #[test]
    fn the_pair_trim_folds_into_the_front_pair_and_clears() {
        let s = MixSettings {
            delay_ms: [2.0, 2.0, 5.0, 0.0, 0.0, 0.0],
            out_db: [1.0, 1.0, -3.0, 0.0, 0.0, 0.0],
            pair_shift_us: 5_000,    // positive: lane 0 later
            pair_balance_mdb: 6_000, // positive: lane 1 louder
            pair_mono: true,
            ..MixSettings::default()
        };
        let t = s.with_pair_trim();
        // The shift adds to lane 0's delay; the balance lowers lane 0 alone
        assert!(close(t.delay_ms[0], 7.0) && close(t.delay_ms[1], 2.0));
        assert!(close(t.out_db[0], -5.0) && close(t.out_db[1], 1.0));
        // The other way: lane 1 alone
        let t = MixSettings { pair_balance_mdb: -6_000, ..s }.with_pair_trim();
        assert!(close(t.out_db[0], 1.0) && close(t.out_db[1], -5.0));
        assert!(t.mono_front);
        // The matrix's own other lanes, and the trim itself, are left out
        assert!(close(t.delay_ms[2], 5.0) && close(t.out_db[2], -3.0));
        assert_eq!((t.pair_shift_us, t.pair_balance_mdb, t.pair_mono), (0, 0, false));
        // without_pair_trim clears the trim without folding anything
        let w = s.without_pair_trim();
        assert_eq!((w.delay_ms, w.out_db), (s.delay_ms, s.out_db));
        assert_eq!((w.pair_shift_us, w.pair_balance_mdb, w.pair_mono), (0, 0, false));
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 2e-3
    }

    /// A stereo source through a stereo mixer with `width`: the lanes of
    /// `frames` (L, R) after `post`
    fn widened(width: [f32; 2], frames: &[(f32, f32)]) -> Vec<[f32; LANES]> {
        let h = MixHandle::named("test");
        h.set(MixSettings { width, ..MixSettings::default() });
        let mut m = Mixer::new(h, 2, 0x3, Outputs::Front, 48000);
        frames
            .iter()
            .map(|&(l, r)| {
                let mut s = m.apply(&[l, r]);
                m.post(&mut s, true);
                s
            })
            .collect()
    }

    #[test]
    fn stereo_width_narrows_widens_and_leaves_mono_alone() {
        let frames: Vec<(f32, f32)> = (0..48000).map(|i| ((i as f32 * 0.37).sin() * 0.5, 0.1)).collect();
        // As it is: bit for bit
        let same = widened([1.0, 1.0], &frames);
        assert!(same.iter().zip(&frames).all(|(s, &(l, r))| s[0] == l && s[1] == r));
        // 0: mono
        let mono = widened([0.0, 0.0], &frames);
        assert!(mono.iter().zip(&frames).all(|(s, &(l, r))| close(s[0], (l + r) / 2.0) && close(s[1], s[0])));
        // Mono content passes as it is when narrowed
        let centre: Vec<(f32, f32)> =
            (0..4800).map(|i| ((i as f32 * 0.1).sin() * 0.5, (i as f32 * 0.1).sin() * 0.5)).collect();
        let out = widened([0.5, 0.0], &centre);
        assert!(out.iter().zip(&centre).all(|(s, &(l, _))| close(s[0], l) && close(s[1], l)));
        // A steady difference (DC) is all below the split: the low width
        // takes it, the high one not
        let dc = vec![(0.3, -0.3); 48000];
        let low_only = widened([0.0, 2.0], &dc);
        let last = low_only.last().unwrap();
        assert!(close(last[0], 0.0) && close(last[1], 0.0), "{last:?}");
        // Wider: the difference grows, the level comes down so one side
        // alone stays within full scale
        let left = vec![(1.0, 0.0); 48000];
        let wide = widened([2.0, 2.0], &left);
        let last = wide.last().unwrap();
        assert!(close(last[0], 1.0) && close(last[1], -1.0 / 3.0), "{last:?}");
    }

    /// A stereo mixer that changes nothing says so, and no longer once a
    /// cell, a delay, the polarity or the width does; back in after having
    /// been left out, it plays nothing of the audio from before
    #[test]
    fn a_mixer_that_changes_nothing_is_transparent() {
        let h = MixHandle::default();
        let mut m = Mixer::new(h.clone(), 2, 0x3, Outputs::Front, 48_000);
        assert!(m.transparent());
        // 5.1 folds the centre in: not the fronts alone
        assert!(!Mixer::new(h.clone(), 6, 0x3f, Outputs::Front, 48_000).transparent());
        let changes = [
            MixSettings { width: [0.5, 1.0], ..MixSettings::default() },
            MixSettings { invert: [false, true, false, false, false, false], ..MixSettings::default() },
            MixSettings { delay_ms: [0.0, 1.0, 0.0, 0.0, 0.0, 0.0], ..MixSettings::default() },
            MixSettings { mute_in: [false, true, false, false, false, false, false, false], ..MixSettings::default() },
        ];
        for s in changes {
            h.set(s);
            m.refresh();
            assert!(!m.transparent(), "{s:?}");
        }
        // Delayed audio from before the mixer was left out is not heard
        h.set(MixSettings { delay_ms: [10.0, 0.0, 0.0, 0.0, 0.0, 0.0], ..MixSettings::default() });
        m.refresh();
        assert!(!m.transparent());
        for _ in 0..4800 {
            let mut s = m.apply(&[0.5, 0.5]);
            m.post(&mut s, true);
        }
        h.set(MixSettings::default());
        m.refresh();
        assert!(m.transparent());
        h.set(MixSettings { delay_ms: [10.0, 0.0, 0.0, 0.0, 0.0, 0.0], ..MixSettings::default() });
        m.refresh();
        assert!(!m.transparent());
        let mut s = m.apply(&[0.0, 0.0]);
        m.post(&mut s, true);
        assert_eq!(s[0], 0.0);
    }

    /// The rear pair takes a width of its own, the front as it is stays
    /// bit for bit
    #[test]
    fn the_rear_width_apart_from_the_front() {
        let h = MixHandle::default();
        let s = MixSettings { auto: false, matrix: [[0.0; INPUTS]; LANES], ..MixSettings::default() };
        let mut matrix = s.matrix;
        // FL FR to the fronts, BL BR (columns 4 and 5) to the rear
        for (row, col) in matrix.iter_mut().zip([0, 1, 4, 5]) {
            row[col] = 1.0;
        }
        h.set(MixSettings { matrix, width_rear: Some([0.0, 0.0]), ..s });
        let mut m = Mixer::new(h, 4, 0x33, Outputs::Rear, 48_000);
        for i in 0..4800 {
            let x = (i as f32 * 0.37).sin() * 0.5;
            let mut out = m.apply(&[x, 0.1, x, 0.1]);
            m.post(&mut out, true);
            assert_eq!((out[0], out[1]), (x, 0.1));
            assert!(close(out[2], (x + 0.1) / 2.0) && close(out[3], out[2]), "{out:?}");
        }
    }

    /// The rear pair splits at a frequency of its own only while its width
    /// is its own
    #[test]
    fn the_rear_split_apart_from_the_front() {
        let s = MixSettings { width_split_hz: 300.0, width_rear_split_hz: Some(800.0), ..MixSettings::default() };
        assert_eq!(s.rear_split_hz(), 300.0);
        let s = MixSettings { width_rear: Some([0.5, 1.5]), ..s };
        assert_eq!(s.rear_split_hz(), 800.0);
        let s = MixSettings { width_rear_split_hz: Some(1.0e6), ..s }.held();
        assert_eq!(s.rear_split_hz(), WIDTH_SPLIT_MAX_HZ);
        let mut w = Width { w: [[1.0; 2]; 2], gain: [1.0; 2], a: [0.0; 2], low: [0.0; 2], pairs: 1 };
        w.set(&MixSettings { width_rear_split_hz: Some(800.0), ..s }, 48_000.0, Outputs::Rear);
        assert!(w.a[1] > w.a[0] * 2.0, "{:?}", w.a);
    }

    /// No matrix: the width acts on the downmix's pair, bit for bit when
    /// "as it is", not at all for a mono broadcast; the fronts' EQ comes on
    #[test]
    fn the_stereo_post_widens_and_equalizes() {
        let h = MixHandle::default();
        let mut p = StereoPost::new(h.clone(), 48_000, true);
        assert!(!p.eq_active());
        let mut s = [0.5, 0.1, 0.0, 0.0, 0.0, 0.0];
        p.post(&mut s);
        assert_eq!(s, [0.5, 0.1, 0.0, 0.0, 0.0, 0.0]);
        h.set(MixSettings { width: [0.0, 0.0], ..MixSettings::default() });
        p.refresh();
        for _ in 0..4800 {
            let mut s = [0.5, 0.1, 0.0, 0.0, 0.0, 0.0];
            p.post(&mut s);
            assert!(close(s[0], 0.3) && close(s[1], 0.3), "{s:?}");
        }
        let mut mono = StereoPost::new(h.clone(), 48_000, false);
        let mut s = [0.5, 0.1, 0.0, 0.0, 0.0, 0.0];
        mono.post(&mut s);
        assert_eq!(s, [0.5, 0.1, 0.0, 0.0, 0.0, 0.0]);
        let mut eq = [EqSettings::OFF; 4];
        eq[EqGroup::Front.index()] = EqSettings::new(true, &[dsp::EqBand::peaking(1000.0, -6.0, 1.0)]);
        h.set(MixSettings { eq, ..MixSettings::default() });
        p.refresh();
        assert!(p.eq_active());
    }

    /// The subwoofer's low pass apart from the fronts' high pass
    #[test]
    fn the_subwoofer_cut_apart_from_the_fronts() {
        let s = MixSettings { crossover_hz: 80.0, sub_crossover_hz: Some(200.0), ..MixSettings::default() };
        assert_eq!(s.sub_cut_hz(), 200.0);
        assert_eq!(MixSettings::default().sub_cut_hz(), CROSSOVER_DEFAULT_HZ);
        // 150 Hz: under the sub's cut (passes), over the fronts' (passes)
        let tone = |hz: f32| -> [f32; LANES] {
            let h = MixHandle::default();
            h.set(s);
            let mut m = Mixer::new(h, 2, 0x3, Outputs::Sub, 48_000);
            let mut peak = [0.0f32; LANES];
            for i in 0..48_000 {
                let x = (2.0 * std::f32::consts::PI * hz * i as f32 / 48_000.0).sin() * 0.5;
                let mut out = m.apply(&[x, x]);
                m.post(&mut out, true);
                if i > 24_000 {
                    for (p, o) in peak.iter_mut().zip(out) {
                        *p = p.max(o.abs());
                    }
                }
            }
            peak
        };
        let p = tone(150.0);
        assert!(p[0] > 0.3 && p[2] > 0.15, "{p:?}");
        // 500 Hz: the sub well under it
        let p = tone(500.0);
        assert!(p[0] > 0.4 && p[2] < 0.05, "{p:?}");
    }

    /// Each output's equalizer acts on its lanes only: the rear's (set
    /// apart) leaves the fronts bit for bit; as the front, it follows it
    #[test]
    fn the_outputs_equalizers_by_group() {
        let band = [dsp::EqBand::peaking(1000.0, -12.0, 1.0)];
        let mut eq = [EqSettings::OFF; 4];
        eq[EqGroup::Rear.index()] = EqSettings::new(true, &band);
        let h = MixHandle::default();
        h.set(MixSettings { eq, eq_as_front: [false; 4], ..MixSettings::default() });
        let mut m = Mixer::new(h.clone(), 4, 0x33, Outputs::Rear, 48_000);
        m.refresh();
        assert!(m.eq_active());
        let tone: Vec<f32> = (0..4800)
            .flat_map(|i| {
                let x = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48_000.0).sin() * 0.5;
                [x; LANES]
            })
            .collect();
        let mut buf = tone.clone();
        m.eq_block(&mut buf, LANES);
        let peak =
            |b: &[f32], l: usize| b.as_chunks::<LANES>().0.iter().skip(2400).map(|f| f[l].abs()).fold(0.0, f32::max);
        assert_eq!(peak(&buf, 0), peak(&tone, 0));
        assert!(peak(&buf, 2) < 0.2, "{}", peak(&buf, 2));
        // A stereo stream of the rear (classic 4.0): its two channels are
        // the rear's outputs
        let pair: Vec<f32> = tone.as_chunks::<LANES>().0.iter().flat_map(|f| [f[2], f[3]]).collect();
        let mut rear = pair.clone();
        m.eq_lanes(&mut rear, 2, 2);
        assert!(rear[4800..].iter().fold(0.0f32, |a, x| a.max(x.abs())) < 0.2);
        let mut front = pair.clone();
        m.eq_lanes(&mut front, 2, 0);
        assert_eq!(front, pair);
        // The rear as the front (off): nothing runs
        h.set(MixSettings { eq, ..MixSettings::default() });
        m.refresh();
        assert!(!m.eq_active());
    }

    #[test]
    fn the_lfe_goes_to_the_outputs_marked_full_range() {
        // 5.1 on four outputs: the fronts by default
        let s = MixSettings::default();
        let m = effective_matrix(6, 0x3F, Outputs::Rear, &s);
        let lfe = db_to_lin(LFE_DEFAULT_DB);
        assert_eq!([m[0][3], m[1][3], m[2][3], m[3][3]], [lfe, lfe, 0.0, 0.0]);
        // The rears only
        let s = MixSettings { full_range: [false, false, true, true, false, false], ..s };
        let m = effective_matrix(6, 0x3F, Outputs::Rear, &s);
        assert_eq!([m[0][3], m[1][3], m[2][3], m[3][3]], [0.0, 0.0, lfe, lfe]);
        // Normalized: a rear row with the LFE sums to 1 at most
        let n = effective_matrix(6, 0x3F, Outputs::Rear, &MixSettings { normalize: true, ..s });
        assert!(n[2].iter().map(|g| g.abs()).sum::<f32>() <= 1.0 + 1e-6);
        assert!(n[2][3] > 0.0);
        // No rear outputs: the rear flags count for nothing
        let m = effective_matrix(6, 0x3F, Outputs::Front, &s);
        assert!(m.iter().all(|row| row[3] == 0.0));
        // A subwoofer takes the LFE whatever the flags
        let m = effective_matrix(6, 0x3F, Outputs::Sub, &s);
        assert_eq!((m[0][3], m[2][3]), (0.0, 1.0));
    }

    #[test]
    fn solo_and_mute_change_what_is_heard_only() {
        let s = MixSettings::default();
        let m = effective_matrix(6, 0x3F, Outputs::Rear, &s);
        // The matrix with the inputs' part, then the outputs' mapping
        let heard = |s: &MixSettings| {
            LaneMap::of(&output_map(Outputs::Rear, s)).over(&source_matrix(6, 0x3F, Outputs::Rear, s))
        };
        assert_eq!(heard(&s), m);
        assert!(!s.monitoring());
        // The centre soloed: only its column; the rear right muted
        let mut t = s;
        t.solo_in[2] = true;
        t.mute_out[3] = true;
        assert!(t.monitoring());
        let h = heard(&t);
        for (l, row) in h.iter().enumerate() {
            for (c, g) in row.iter().enumerate() {
                let want = if c == 2 && l != 3 { m[l][c] } else { 0.0 };
                assert_eq!(*g, want, "lane {l} column {c}");
            }
        }
        // A soloed output, a muted one wins over its solo
        let mut u = s;
        u.solo_out = [true, true, false, false, false, false];
        u.mute_out[1] = true;
        let h = heard(&u);
        assert_eq!((h[0], h[1], h[2]), (m[0], [0.0; INPUTS], [0.0; INPUTS]));
        // As saved: without them
        assert!(!t.unmonitored().monitoring());
        assert_eq!(t.unmonitored().matrix, t.matrix);
    }

    #[test]
    fn levels_normalize_and_manual() {
        let mut s = MixSettings { center_db: 0.0, lfe_db: -60.0, normalize: true, ..MixSettings::default() };
        let m = effective_matrix(6, 0x3F, Outputs::Rear, &s);
        // FL + FC at 0 dB + LFE at -60 dB, normalized
        let sum: f32 = m[0].iter().map(|g| g.abs()).sum();
        assert!(close(sum, 1.0));
        assert!(close(m[0][0], m[0][2]));
        // Manual: as set, columns the source lacks dropped
        s.auto = false;
        s.matrix = [[0.0; INPUTS]; LANES];
        s.matrix[0][1] = 1.0; // FR into the front left
        s.matrix[3][7] = 1.0; // SR into the rear right: a 5.1 back source lacks it
        let m = effective_matrix(6, 0x3F, Outputs::Rear, &s);
        assert_eq!(m[0][1], 1.0);
        assert_eq!(m[3][7], 0.0);
        assert_eq!(present_columns(6, 0x60F), [true, true, true, true, false, false, true, true]);
    }

    #[test]
    fn a_back_center_speaker_plays_as_the_back_left_and_right() {
        // 6.1: FL FR FC LFE BC SL SR
        let mask = 0x70F;
        assert_eq!(present_columns(7, mask), [true, true, true, true, true, true, true, true]);
        assert_eq!(back_center_inputs(7, mask)[..7], [false, false, false, false, true, false, false]);
        assert_eq!(unused_speakers(7, mask), 0);
        let mx = Mixer::new(MixHandle::default(), 7, mask, Outputs::Rear, 48000);
        // The back centre alone: on both rears, -3 dB for being split and
        // -3 dB more beside the sides
        let out = mx.apply(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert_eq!((out[0], out[1]), (0.0, 0.0));
        assert!(close(out[2], 0.5) && close(out[3], 0.5), "{out:?}");
        // The side left: the rear left only
        let out = mx.apply(&[0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        assert!(close(out[2], MINUS_3DB) && out[3] == 0.0, "{out:?}");
        // Without rear outputs: folded into both fronts
        let mx = Mixer::new(MixHandle::default(), 7, mask, Outputs::Front, 48000);
        let out = mx.apply(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert!(close(out[0], 0.5) && close(out[1], 0.5) && out[2] == 0.0, "{out:?}");
        // A top speaker has no column
        assert_eq!(unused_speakers(3, 0x1003), 0x1000);
        // A mask not stated is the usual one of the count
        assert!(same_speakers(2, 0, 0x3) && same_speakers(6, 0, 0x3F));
        assert!(!same_speakers(6, 0x3F, 0x60F));
    }

    #[test]
    fn held_to_the_ranges() {
        let mut s = MixSettings::default();
        s.matrix[0][0] = 100.0;
        s.matrix[1][1] = f32::NAN;
        s.delay_ms = [-1.0, 1e6, f32::INFINITY, 2.5, 0.0, 0.0];
        (s.pair_shift_us, s.pair_balance_mdb) = (i32::MAX, i32::MIN);
        let h = s.held();
        assert_eq!((h.pair_shift_us, h.pair_balance_mdb), (PAIR_SHIFT_MAX_US, -PAIR_BALANCE_MAX_MDB));
        assert_eq!((h.matrix[0][0], h.matrix[1][1]), (MAX_GAIN, 0.0));
        assert_eq!(h.delay_ms, [0.0, MAX_DELAY_MS, 0.0, 2.5, 0.0, 0.0]);
    }

    #[test]
    fn mixer_follows_the_handle_and_delays_fractionally() {
        let handle = MixHandle::default();
        let mut mx = Mixer::new(handle.clone(), 4, 0x33, Outputs::Rear, 1000);
        // Quad, auto: the four speakers as they are
        assert_eq!(mx.apply(&[0.1, 0.2, 0.3, 0.4]), [0.1, 0.2, 0.3, 0.4, 0.0, 0.0]);
        // Swap left and right, delay the rear right 2.5 samples (2.5 ms at
        // 1 kHz), invert the front right
        let mut s = handle.get();
        s.auto = false;
        s.matrix = [[0.0; INPUTS]; LANES];
        (s.matrix[0][1], s.matrix[1][0], s.matrix[2][4], s.matrix[3][5]) = (1.0, 1.0, 1.0, 1.0);
        s.delay_ms[3] = 2.5;
        s.invert[1] = true;
        handle.set(s);
        mx.refresh();
        assert_eq!(mx.apply(&[0.1, 0.2, 0.3, 0.4]), [0.2, 0.1, 0.3, 0.4, 0.0, 0.0]);
        // An impulse on every lane, then silence
        let mut out = Vec::new();
        for n in 0..6 {
            let x = if n == 0 { 1.0 } else { 0.0 };
            let mut lanes = [x; LANES];
            mx.post(&mut lanes, true);
            out.push(lanes);
        }
        assert_eq!(out[0][..3], [1.0, -1.0, 1.0]);
        let rr: Vec<f32> = out.iter().map(|l| l[3]).collect();
        // 2.5 samples: half at 2, half at 3
        assert_eq!(rr, [0.0, 0.0, 0.5, 0.5, 0.0, 0.0]);
        mx.reset();
        let mut lanes = [0.0; LANES];
        mx.post(&mut lanes, true);
        assert_eq!(lanes, [0.0; LANES]);
        // The earbuds' polarity as a sign, for a device stream to apply last
        // in its service tail; with the polarity off, post leaves it alone
        // (the invert is deferred to the end).
        assert_eq!(mx.pair_sign(), [1.0, -1.0]);
        mx.reset();
        let mut lanes = [1.0; LANES];
        mx.post(&mut lanes, false);
        assert_eq!(lanes[1], 1.0);
    }

    /// The peak of a tone of `hz` through the mixer's post stage (after a
    /// second to settle), per lane
    fn tone_peaks(mx: &mut Mixer, hz: f32, rate: u32) -> [f32; LANES] {
        let mut peak = [0.0f32; LANES];
        for n in 0..rate * 2 {
            let x = (2.0 * std::f32::consts::PI * hz * n as f32 / rate as f32).sin();
            let mut lanes = [x; LANES];
            mx.post(&mut lanes, true);
            if n >= rate {
                for (p, v) in peak.iter_mut().zip(lanes) {
                    *p = p.max(v.abs());
                }
            }
        }
        peak
    }

    #[test]
    fn the_2_1_crossover_splits_the_low_end_to_the_subwoofer() {
        let rate = 48000;
        let handle = MixHandle::default();
        let mut mx = Mixer::new(handle.clone(), 2, 0x3, Outputs::Sub, rate);
        // Auto: the subwoofer gets the fronts
        assert_eq!(mx.apply(&[0.1, 0.2]), [0.1, 0.2, 0.1, 0.2, 0.0, 0.0]);
        // 80 Hz: a 30 Hz tone is the subwoofer's, 1 kHz the fronts'
        let low = tone_peaks(&mut mx, 30.0, rate);
        assert!(low[2] > 0.9 && low[3] > 0.9 && low[0] < 0.2, "{low:?}");
        mx.reset();
        let high = tone_peaks(&mut mx, 1000.0, rate);
        assert!(high[0] > 0.9 && high[1] > 0.9 && high[2] < 0.01, "{high:?}");
        // At the crossover each side is half (-6 dB)
        mx.reset();
        let at = tone_peaks(&mut mx, 80.0, rate);
        assert!((at[0] - 0.5).abs() < 0.05 && (at[2] - 0.5).abs() < 0.05, "{at:?}");
        // The fronts full range: no high pass
        let mut s = handle.get();
        s.mains_full_range = true;
        handle.set(s);
        mx.refresh();
        mx.reset();
        let low = tone_peaks(&mut mx, 30.0, rate);
        assert!(low[0] > 0.99 && low[2] > 0.9, "{low:?}");
        // The subwoofer the LFE alone: a stereo source leaves it silent,
        // the fronts full range
        let mut s = handle.get();
        (s.mains_full_range, s.sub_lfe_only) = (false, true);
        handle.set(s);
        mx.refresh();
        mx.reset();
        assert_eq!(mx.apply(&[0.1, 0.2]), [0.1, 0.2, 0.0, 0.0, 0.0, 0.0]);
        let low = tone_peaks(&mut mx, 30.0, rate);
        assert!(low[0] > 0.99, "{low:?}");
        // A 5.1 source: the LFE alone on the subwoofer, not in the fronts
        let six = Mixer::new(handle.clone(), 6, 0x3f, Outputs::SubMono, rate);
        assert_eq!(
            six.apply(&[0.1, 0.2, 0.3, 0.4, 0.0, 0.0]),
            [0.1 + 0.3 * db_to_lin(CENTER_DEFAULT_DB), 0.2 + 0.3 * db_to_lin(CENTER_DEFAULT_DB), 0.0, 0.0, 0.0, 0.4]
        );
        // A mono subwoofer: half of each front on the sixth output; 3.1:
        // a stereo source's centre (the fifth) is half of each front, high
        // passed
        let mut mono = Mixer::new(MixHandle::default(), 2, 0x3, Outputs::SubMono, rate);
        assert_eq!(mono.apply(&[0.2, 0.4]), [0.2, 0.4, 0.0, 0.0, 0.0, 0.3]);
        let low = tone_peaks(&mut mono, 30.0, rate);
        assert!(low[5] > 0.9 && low[0] < 0.2, "{low:?}");
        let mut center = Mixer::new(MixHandle::default(), 2, 0x3, Outputs::Center, rate);
        assert_eq!(center.apply(&[0.2, 0.4]), [0.2, 0.4, 0.0, 0.0, 0.3, 0.3]);
        let high = tone_peaks(&mut center, 1000.0, rate);
        assert!(high[4] > 0.9 && high[5] < 0.01, "{high:?}");
        // 5.1 source: the centre on its own output, not in the fronts
        let five = Mixer::new(MixHandle::default(), 6, 0x3f, Outputs::Center, rate);
        let lanes = five.apply(&[0.0, 0.0, 0.5, 0.0, 0.0, 0.0]);
        assert_eq!((lanes[0], lanes[1], lanes[4]), (0.0, 0.0, 0.5));
        assert!(lanes[5] > 0.0);
        // Its level follows the centre level: 6 dB down, half as loud
        let quiet = MixHandle::default();
        quiet.set(MixSettings { center_db: CENTER_DEFAULT_DB - 6.0, ..quiet.get() });
        let five = Mixer::new(quiet, 6, 0x3f, Outputs::Center, rate);
        let lanes = five.apply(&[0.0, 0.0, 0.5, 0.0, 0.0, 0.0]);
        assert!(lanes[0] == 0.0 && (lanes[4] - 0.25).abs() < 0.001, "{lanes:?}");
        // 5.1 outputs: each speaker on its own, the subwoofer gets all
        let mut full = Mixer::new(MixHandle::default(), 6, 0x3f, Outputs::Surround, rate);
        let lanes = full.apply(&[0.1, 0.2, 0.3, 0.0, 0.4, 0.5]);
        assert_eq!(lanes[..5], [0.1, 0.2, 0.4, 0.5, 0.3]);
        assert!(lanes[5] > 0.0);
        let high = tone_peaks(&mut full, 1000.0, rate);
        assert!(high[..5].iter().all(|p| *p > 0.9) && high[5] < 0.01, "{high:?}");
        // The LFE is the subwoofer's alone, as loud as the source has it;
        // its level follows the LFE level
        for (outputs, subs) in
            [(Outputs::Sub, &[2, 3][..]), (Outputs::SubMono, &[5]), (Outputs::Center, &[5]), (Outputs::Surround, &[5])]
        {
            let mx = Mixer::new(MixHandle::default(), 6, 0x3f, outputs, rate);
            let lanes = mx.apply(&[0.0, 0.0, 0.0, 0.5, 0.0, 0.0]);
            for (l, x) in lanes.iter().enumerate() {
                assert_eq!(*x, if subs.contains(&l) { 0.5 } else { 0.0 }, "{outputs:?} {lanes:?}");
            }
            let quiet = MixHandle::default();
            quiet.set(MixSettings { lfe_db: LFE_DEFAULT_DB - 6.0, ..quiet.get() });
            let lanes = Mixer::new(quiet, 6, 0x3f, outputs, rate).apply(&[0.0, 0.0, 0.0, 0.5, 0.0, 0.0]);
            assert!((lanes[subs[0]] - 0.25).abs() < 0.001 && lanes[0] == 0.0, "{outputs:?} {lanes:?}");
        }
        // Without a subwoofer no lane is filtered
        let mut rear = Mixer::new(MixHandle::default(), 4, 0x33, Outputs::Rear, rate);
        let low = tone_peaks(&mut rear, 30.0, rate);
        assert!(low.iter().all(|p| *p > 0.99), "{low:?}");
    }

    /// The limiter holds the subwoofer at its ceiling and leaves the
    /// other outputs alone
    #[test]
    fn the_subwoofer_limiter_holds_its_peaks() {
        let rate = 48_000;
        let run = |limit: Option<f32>| {
            let h = MixHandle::default();
            h.set(MixSettings { sub_limit_db: limit, ..MixSettings::default() });
            let mut m = Mixer::new(h, 6, 0x3f, Outputs::Surround, rate);
            let (mut sub, mut front) = (0.0f32, 0.0f32);
            for i in 0..rate as usize {
                // 50 Hz at full scale on the LFE and the front left
                let x = (2.0 * std::f32::consts::PI * 50.0 * i as f32 / rate as f32).sin();
                let mut out = m.apply(&[x, 0.0, 0.0, x, 0.0, 0.0]);
                m.post(&mut out, true);
                m.limit(&mut out);
                if i > rate as usize / 2 {
                    sub = sub.max(out[SUB_LANE].abs());
                    front = front.max(out[0].abs());
                }
            }
            (sub, front)
        };
        let ceiling = db_to_lin(-12.0);
        let (sub, front) = run(Some(-12.0));
        assert!(sub <= ceiling + 1e-6 && sub > 0.8 * ceiling, "{sub}");
        let (free, free_front) = run(None);
        assert!(free > 0.5, "{free}");
        assert_eq!(front, free_front);
        assert_eq!(MixSettings { sub_limit_db: Some(3.0), ..MixSettings::default() }.held().sub_limit_db, None);
    }

    /// 5.1's rear has a high pass of its own, or none
    #[test]
    fn the_rear_of_surround_has_its_own_crossover() {
        let rate = 48_000;
        // 60 Hz on the side channels: under the fronts' 80 Hz
        let level = |rear: Option<f32>| {
            let h = MixHandle::default();
            h.set(MixSettings { crossover_hz: 80.0, rear_crossover_hz: rear, ..MixSettings::default() });
            let mut m = Mixer::new(h, 6, 0x60f, Outputs::Surround, rate);
            let mut peak = 0.0f32;
            for i in 0..rate as usize {
                let x = (2.0 * std::f32::consts::PI * 60.0 * i as f32 / rate as f32).sin();
                let mut out = m.apply(&[0.0, 0.0, 0.0, 0.0, x, x]);
                m.post(&mut out, true);
                if i > rate as usize / 2 {
                    peak = peak.max(out[2].abs());
                }
            }
            peak
        };
        let (as_front, full, low) = (level(None), level(Some(0.0)), level(Some(40.0)));
        assert!(full > 0.95, "{full}");
        assert!(as_front < 0.6 && low > as_front, "{as_front} {low}");
    }
}
