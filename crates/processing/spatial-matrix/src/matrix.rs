//! The matrix alone: the module of the spatial slot. It knows the source's
//! speakers and those it makes, and none of the outputs' levels, delays,
//! polarity, equalizers or crossover.

use chain_api::{ChannelLayout, SpatialModule, Stage, StageInfo};
use speaker_layout::{LANES, MAX_INPUT, MINUS_3DB};

use crate::lane_map::LaneMap;
use crate::{Matrix, Outputs, back_center_inputs, input_columns};

/// The matrix for one source format and the lanes it makes. Its parameters
/// are the coefficients ([`crate::source_matrix`]).
pub struct MatrixStage {
    channels: usize,
    mask: u32,
    outputs: Outputs,
    columns: [Option<usize>; MAX_INPUT],
    /// The input channels that are the back centre speaker
    back_center: [bool; MAX_INPUT],
    /// Per interleaved input channel, its gain in each lane: a frame adds up
    /// all lanes at once, a channel at a time
    gains: [[f32; LANES]; MAX_INPUT],
}

impl MatrixStage {
    /// For a source of `channels` with the speakers of `mask`. Silent until
    /// its first coefficients.
    pub fn new(channels: usize, mask: u32, outputs: Outputs) -> MatrixStage {
        MatrixStage {
            channels,
            mask,
            outputs,
            columns: input_columns(channels, mask),
            back_center: back_center_inputs(channels, mask),
            gains: [[0.0; LANES]; MAX_INPUT],
        }
    }

    /// The first lane is the first input and the second the second (a mono
    /// source's only one), after the outputs' gains (`map`)
    pub(crate) fn keeps_the_fronts(&self, map: &LaneMap) -> bool {
        let right = 1.min(self.channels.saturating_sub(1));
        let rows: [[f32; MAX_INPUT]; LANES] =
            std::array::from_fn(|lane| std::array::from_fn(|input| self.gains[input][lane]));
        [0, right]
            .iter()
            .zip(&map.over(&rows))
            .all(|(&from, lane)| lane.iter().enumerate().all(|(i, &g)| g == if i == from { 1.0 } else { 0.0 }))
    }

    /// The lanes of one input frame (its channels, interleaved order)
    #[inline]
    pub(crate) fn frame(&self, ch: &[f32]) -> [f32; LANES] {
        // (-0.0 is what adding nothing gives: a frame of silence keeps its sign)
        let mut lanes = [-0.0; LANES];
        for (x, gains) in ch.iter().zip(&self.gains) {
            for (lane, g) in lanes.iter_mut().zip(gains) {
                *lane += x * g;
            }
        }
        lanes
    }

    /// The lanes of the frames of `N` channels in `input`
    #[inline]
    fn block<const N: usize>(&self, input: &[f32], output: &mut [[f32; LANES]]) {
        for (ch, out) in input.as_chunks::<N>().0.iter().zip(output) {
            *out = self.frame(ch);
        }
    }
}

impl Stage for MatrixStage {
    type Params = Matrix;

    fn info(&self) -> StageInfo {
        StageInfo {
            input: ChannelLayout::from_mask(self.channels, self.mask),
            output: self.outputs.layout(),
            delay_us: 0,
        }
    }

    fn set(&mut self, m: &Matrix) {
        for ((gains, col), back_center) in self.gains.iter_mut().zip(self.columns).zip(self.back_center) {
            for (g, row) in gains.iter_mut().zip(m) {
                *g = if back_center { MINUS_3DB * (row[4] + row[5]) } else { col.map_or(0.0, |c| row[c]) };
            }
        }
    }

    /// It holds no audio
    fn reset(&mut self) {}
}

impl SpatialModule for MatrixStage {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        let output = output.as_chunks_mut::<LANES>().0;
        // The usual sources with their channels known when this is compiled
        match self.channels.clamp(1, MAX_INPUT) {
            2 => self.block::<2>(input, output),
            6 => self.block::<6>(input, output),
            8 => self.block::<8>(input, output),
            channels => {
                for (ch, out) in input.chunks_exact(channels).zip(output) {
                    *out = self.frame(ch);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MixHandle, MixSettings, Mixer, source_matrix};

    #[test]
    fn the_slot_gets_what_the_mixer_makes_frame_by_frame() {
        let mut s = MixSettings { surround_db: -2.0, ..MixSettings::default() };
        s.mute_in[1] = true;
        let mut stage = MatrixStage::new(6, 0x60f, Outputs::Surround);
        stage.set(&source_matrix(6, 0x60f, Outputs::Surround, &s));
        let handle = MixHandle::default();
        handle.set(s);
        let mixer = Mixer::new(handle, 6, 0x60f, Outputs::Surround, 48_000);
        let input: Vec<f32> = (0..6 * 64).map(|i| (i * 37 % 101) as f32 / 101.0 - 0.5).collect();
        let mut out = vec![9.0; LANES * 64];
        stage.process(&input, &mut out);
        for (ch, got) in input.as_chunks::<6>().0.iter().zip(out.as_chunks::<LANES>().0) {
            assert_eq!(*got, mixer.apply(ch));
        }
    }

    /// Each lane is the sum of its products in the channels' order, to the
    /// bit (the sign of silence too), for every number of channels
    #[test]
    fn a_lane_is_the_sum_of_its_products_to_the_bit() {
        let mut m = crate::Matrix::default();
        for (i, g) in m.iter_mut().flatten().enumerate() {
            *g = if i % 5 == 0 { 0.0 } else { (i * 29 % 83) as f32 / 41.0 - 1.0 };
        }
        for channels in 1..=MAX_INPUT {
            let mut stage = MatrixStage::new(channels, 0, Outputs::Surround);
            stage.set(&m);
            let input: Vec<f32> = (0..channels * 64)
                .map(|i| match i / channels {
                    0 => 0.0,
                    1 => -0.0,
                    _ => (i * 37 % 101) as f32 / 101.0 - 0.5,
                })
                .collect();
            let mut out = vec![9.0; LANES * 64];
            stage.process(&input, &mut out);
            let columns = input_columns(channels, 0);
            let back_center = back_center_inputs(channels, 0);
            for (ch, got) in input.chunks_exact(channels).zip(out.as_chunks::<LANES>().0) {
                for (row, got) in m.iter().zip(got) {
                    let gain = |i: usize| {
                        if back_center[i] { MINUS_3DB * (row[4] + row[5]) } else { columns[i].map_or(0.0, |c| row[c]) }
                    };
                    let want: f32 = ch.iter().enumerate().map(|(i, x)| x * gain(i)).sum();
                    assert_eq!(got.to_bits(), want.to_bits(), "{channels} channels: {got}, not {want}");
                }
            }
        }
    }

    #[test]
    fn it_names_its_channels() {
        use speaker_layout::speaker::*;
        let info = MatrixStage::new(6, 0x3f, Outputs::Surround).info();
        assert_eq!(info.input, ChannelLayout::from_mask(6, 0x3f));
        assert_eq!(
            info.output.speakers(),
            [FRONT_LEFT, FRONT_RIGHT, BACK_LEFT, BACK_RIGHT, FRONT_CENTER, LOW_FREQUENCY]
        );
        assert_eq!(info.delay_us, 0);
        // Two outputs: the other lanes play nowhere
        assert_eq!(Outputs::Front.layout().speakers(), [FRONT_LEFT, FRONT_RIGHT, 0, 0, 0, 0]);
    }
}
