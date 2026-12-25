//! The output mapping: which channels of the sound make up each output, with
//! gain and polarity, and how much later the output gets them. In the
//! processing chain it comes after the spatial slot and before the fan-out,
//! and holds the only delay the shared part has.
//!
//! Plain data; whoever holds the audio at that point carries it out. Today
//! these do:
//!
//! - the fan-out the delay (`multi_output::fanout`)
//! - an A2DP output's encode thread the channels, their gains and polarity
//!   (`pipeline::channels::MapHandle`), after its other stages
//! - the matrix mixer the gains and the polarity of its lanes
//!   (`spatial_matrix::output_map`), which are the channels of all its
//!   outputs together

use speaker_layout::MAX_INPUT;

/// One channel of an output: a mix of the sound's channels
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelFeed {
    /// The gain of each channel of the sound
    pub gains: [f32; MAX_INPUT],
    /// Polarity inverted
    pub inverted: bool,
}

impl ChannelFeed {
    pub const SILENT: ChannelFeed = ChannelFeed { gains: [0.0; MAX_INPUT], inverted: false };

    /// These channels of the sound, each at its gain (one past
    /// [`MAX_INPUT`] is ignored)
    pub fn mix(channels: &[(usize, f32)]) -> ChannelFeed {
        let mut feed = ChannelFeed::SILENT;
        for &(c, gain) in channels {
            if let Some(g) = feed.gains.get_mut(c) {
                *g = gain;
            }
        }
        feed
    }

    /// One channel of the sound as it is
    pub fn of(channel: usize) -> ChannelFeed {
        ChannelFeed::mix(&[(channel, 1.0)])
    }
}

/// What one output gets of the sound, and when
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputMap {
    feeds: [ChannelFeed; MAX_INPUT],
    channels: usize,
    /// It is to play this much later than the reported delays say (us;
    /// negative: sooner): a pair's shift, the developer offset
    pub offset_us: i32,
    /// The alignment delay (us): how much later it gets the audio, as
    /// `multi_output::added_delays` calculates it from the delays that all
    /// outputs report and their offsets
    pub delay_us: u32,
}

impl OutputMap {
    /// An output with these channels (at most [`MAX_INPUT`]), no offset and
    /// no delay
    pub fn new(feeds: &[ChannelFeed]) -> OutputMap {
        let channels = feeds.len().min(MAX_INPUT);
        let mut all = [ChannelFeed::SILENT; MAX_INPUT];
        all[..channels].copy_from_slice(&feeds[..channels]);
        OutputMap { feeds: all, channels, offset_us: 0, delay_us: 0 }
    }

    /// The first `channels` of the sound as they are
    pub fn through(channels: usize) -> OutputMap {
        let feeds: [ChannelFeed; MAX_INPUT] = std::array::from_fn(ChannelFeed::of);
        OutputMap::new(&feeds[..channels.min(MAX_INPUT)])
    }

    /// The same channels, `offset_us` later
    pub fn with_offset_us(self, offset_us: i32) -> OutputMap {
        OutputMap { offset_us, ..self }
    }

    /// What makes each of its channels
    pub fn feeds(&self) -> &[ChannelFeed] {
        &self.feeds[..self.channels]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mapping_has_the_channels_there_are() {
        assert_eq!(OutputMap::through(2).feeds(), [ChannelFeed::of(0), ChannelFeed::of(1)]);
        assert_eq!(OutputMap::through(2).with_offset_us(500).offset_us, 500);
        // Past the channels there are: silent, or left out
        assert_eq!(ChannelFeed::of(MAX_INPUT), ChannelFeed::SILENT);
        assert_eq!(OutputMap::through(MAX_INPUT + 1).feeds().len(), MAX_INPUT);
    }
}
