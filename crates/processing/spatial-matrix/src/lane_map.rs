//! The outputs' levels, mono groups, solo, mute and polarity: the output
//! mapping of the mixer's lanes (`chain_api::OutputMap`), which comes after
//! the spatial slot. [`output_map`] makes it of the settings, and
//! [`LaneMap`] carries it out.
//!
//! The mixer applies the gains right after the matrix, and the polarity
//! after the crossover, where it has always been: between the two the stereo
//! width and the crossfeed mix a pair of lanes, which would sound different
//! with one of them inverted.

use std::ops::Range;

use chain_api::{ChannelFeed, OutputMap};
use speaker_layout::LANES;

use crate::{MixSettings, Outputs, db_to_lin};

/// What each lane plays of the lanes that the matrix makes: itself or its
/// mono group's mean (all four FL FR RL RR, or the rear's two only when the
/// outputs have them) at its level, nothing when it is not heard (solo,
/// mute), and its polarity. A lane that is not heard still counts in its
/// group's mean.
pub fn output_map(outputs: Outputs, s: &MixSettings) -> OutputMap {
    let four = outputs.has_rear();
    let group = |lane: usize| -> Range<usize> {
        match lane {
            0..4 if s.mono_all && four => 0..4,
            0..2 if s.mono_all || s.mono_front => 0..2,
            2..4 if s.mono_rear && four => 2..4,
            _ => lane..lane + 1,
        }
    };
    let feeds: [ChannelFeed; LANES] = std::array::from_fn(|lane| {
        let mut feed = ChannelFeed { inverted: s.invert[lane], ..ChannelFeed::SILENT };
        if s.output_heard(lane) {
            let group = group(lane);
            let level = if s.out_db[lane] == 0.0 { 1.0 } else { db_to_lin(s.out_db[lane]) };
            let gain = level / group.len() as f32;
            feed.gains[group].fill(gain);
        }
        feed
    });
    OutputMap::new(&feeds)
}

/// An [`OutputMap`] of the lanes, ready for the audio
pub(crate) struct LaneMap {
    /// Per lane, the gain of each lane that the matrix makes
    gains: [[f32; LANES]; LANES],
    /// The gains leave the lanes as they are
    through: bool,
    sign: [f32; LANES],
}

impl LaneMap {
    pub(crate) fn of(map: &OutputMap) -> LaneMap {
        let feed = |lane: usize| map.feeds().get(lane).copied().unwrap_or(ChannelFeed::SILENT);
        let gains = std::array::from_fn(|lane| std::array::from_fn(|from| feed(lane).gains[from]));
        LaneMap {
            gains,
            through: gains == std::array::from_fn(|lane| std::array::from_fn(|from| f32::from(from == lane))),
            sign: std::array::from_fn(|lane| if feed(lane).inverted { -1.0 } else { 1.0 }),
        }
    }

    /// The gains over one frame of lanes, in place. Lanes left as they are
    /// stay so to the bit.
    #[inline]
    pub(crate) fn mix(&self, s: &mut [f32; LANES]) {
        if !self.through {
            let from = *s;
            *s = std::array::from_fn(|lane| from.iter().zip(&self.gains[lane]).map(|(x, g)| x * g).sum());
        }
    }

    /// The polarity of one frame of lanes, in place
    #[inline]
    pub(crate) fn polarity(&self, s: &mut [f32; LANES]) {
        for (x, sign) in s.iter_mut().zip(self.sign) {
            *x *= sign;
        }
    }

    /// The matrix `m` (a row per lane) with the gains in it: what is heard of
    /// each of its columns
    pub(crate) fn over<const N: usize>(&self, m: &[[f32; N]; LANES]) -> [[f32; N]; LANES] {
        std::array::from_fn(|lane| {
            std::array::from_fn(|col| m.iter().zip(&self.gains[lane]).map(|(row, g)| row[col] * g).sum())
        })
    }

    /// The first two lanes are not inverted
    pub(crate) fn keeps_the_fronts_polarity(&self) -> bool {
        self.sign[..2] == [1.0; 2]
    }

    /// A lane's polarity as a sign (−1.0 inverted, 1.0 not), for a service
    /// tail that applies it after everything else
    pub(crate) fn sign_of(&self, lane: usize) -> f32 {
        self.sign.get(lane).copied().unwrap_or(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The gains of `lane`
    fn gains(map: &OutputMap, lane: usize) -> [f32; LANES] {
        std::array::from_fn(|from| map.feeds()[lane].gains[from])
    }

    #[test]
    fn mono_groups_and_levels_are_gains_of_the_mapping() {
        let s = MixSettings { mono_rear: true, out_db: [-6.0, 0.0, 0.0, 0.0, 0.0, 0.0], ..MixSettings::default() };
        let map = output_map(Outputs::Rear, &s);
        assert!((gains(&map, 0)[0] - 0.501).abs() < 0.01);
        assert_eq!(gains(&map, 1), [0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
        for lane in [2, 3] {
            assert_eq!(gains(&map, lane), [0.0, 0.0, 0.5, 0.5, 0.0, 0.0]);
        }
        let all = MixSettings { mono_all: true, ..MixSettings::default() };
        let four = output_map(Outputs::Rear, &all);
        assert!((0..4).all(|lane| gains(&four, lane) == [0.25, 0.25, 0.25, 0.25, 0.0, 0.0]));
        assert_eq!(gains(&four, 5), [0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        // Two outputs: all of them is the front pair
        let two = output_map(Outputs::Front, &all);
        assert_eq!((gains(&two, 0), gains(&two, 2)), ([0.5, 0.5, 0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0, 0.0, 0.0]));
    }

    #[test]
    fn solo_mute_and_polarity_are_the_mappings_too() {
        let mut s = MixSettings { mono_front: true, ..MixSettings::default() };
        (s.mute_out[1], s.invert[0]) = (true, true);
        let map = output_map(Outputs::Rear, &s);
        // Muted, the right one still counts in the mean
        assert_eq!((gains(&map, 0), gains(&map, 1)), ([0.5, 0.5, 0.0, 0.0, 0.0, 0.0], [0.0; LANES]));
        assert_eq!(map.feeds().iter().map(|f| f.inverted).collect::<Vec<_>>(), s.invert);
        let mut frame = [0.5, 0.25, 0.1, 0.2, 0.3, 0.4];
        let lanes = LaneMap::of(&map);
        lanes.mix(&mut frame);
        assert_eq!(frame, [0.375, 0.0, 0.1, 0.2, 0.3, 0.4]);
        lanes.polarity(&mut frame);
        assert_eq!(frame, [-0.375, 0.0, 0.1, 0.2, 0.3, 0.4]);
        s.solo_out[3] = true;
        let map = output_map(Outputs::Rear, &s);
        assert!((0..LANES).all(|lane| (gains(&map, lane) == [0.0; LANES]) == (lane != 3)));
        // Nothing set: the lanes as they are, to the bit
        assert_eq!(output_map(Outputs::Surround, &MixSettings::default()), OutputMap::through(LANES));
        assert!(LaneMap::of(&OutputMap::through(LANES)).through);
    }
}
