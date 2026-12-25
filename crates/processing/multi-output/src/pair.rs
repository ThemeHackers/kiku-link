//! Two outputs as one pair: which one plays the left channel, which one the
//! right, and a shift between them. A special case of the output mapping
//! ([`Pair::outputs`]).

use chain_api::OutputMap;
use pipeline::channels::Pick;

/// A TWS pair's settings: the stream's own headphones on the left and the
/// one added on the right, unless swapped
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    /// The stream's own on the right, the one added on the left
    pub swap: bool,
    /// Both play both channels mixed
    pub mono: bool,
    /// us, -100 to 100 ms; positive: the left one later (the sound moves
    /// to the right), as Developer > TWS's shift
    pub shift_us: i32,
    /// The two volumes move together: one changed (here, on the device or
    /// by Windows) sets the other
    pub linked: bool,
}

impl Default for Pair {
    fn default() -> Pair {
        Pair { swap: false, mono: false, shift_us: 0, linked: true }
    }
}

/// A pair's shift at most, either way (us)
pub const MAX_SHIFT_US: i32 = 100_000;

impl Pair {
    /// The mapping of the stream's own headphones and of the one added. The
    /// shift is the added one's offset: later when it is the left one and
    /// the left is to be later. The stream's own has none.
    pub fn outputs(self) -> [OutputMap; 2] {
        let (own, added) = match (self.mono, self.swap) {
            (true, _) => (Pick::Mono, Pick::Mono),
            (false, false) => (Pick::Left, Pick::Right),
            (false, true) => (Pick::Right, Pick::Left),
        };
        let offset_us = if self.swap { self.shift_us } else { -self.shift_us };
        [own.into(), OutputMap::from(added).with_offset_us(offset_us)]
    }

    /// What the stream's own headphones and the one added play
    pub fn picks(self) -> (Pick, Pick) {
        // Made of picks, so each is one
        let [own, added] = self.outputs().map(|o| Pick::of(&o).unwrap_or_default());
        (own, added)
    }

    /// The offset of the one added (us)
    pub fn offset_us(self) -> i32 {
        self.outputs()[1].offset_us
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pair_is_left_and_right_swapped_or_both_mono() {
        let pair = Pair { shift_us: 2_500, ..Pair::default() };
        assert_eq!((pair.picks(), pair.offset_us()), ((Pick::Left, Pick::Right), -2_500));
        // Swapped: the one added is the left one, later
        let swapped = Pair { swap: true, ..pair };
        assert_eq!((swapped.picks(), swapped.offset_us()), ((Pick::Right, Pick::Left), 2_500));
        assert_eq!(Pair { mono: true, ..swapped }.picks(), (Pick::Mono, Pick::Mono));
    }

    #[test]
    fn a_pair_is_a_mapping_of_two_outputs() {
        use chain_api::ChannelFeed;
        let [own, added] = Pair { swap: true, shift_us: 2_500, ..Pair::default() }.outputs();
        assert_eq!((own.feeds(), own.offset_us), (&[ChannelFeed::of(1); 2][..], 0));
        assert_eq!((added.feeds(), added.offset_us), (&[ChannelFeed::of(0); 2][..], 2_500));
        // The delays come from the reports, not from the pair
        assert_eq!((own.delay_us, added.delay_us), (0, 0));
    }
}
