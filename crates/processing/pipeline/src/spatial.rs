//! The spatial slot of the processing chain (crate chain-api) in the encode
//! threads: a block of the capture as float through the slot's module.
//!
//! The slot runs once for everything that an encode thread feeds:
//!
//! - LE Audio ([`crate::le`]; headphones, earbuds, a broadcast with all its
//!   outputs): one encode thread makes the lanes, and the channels of all
//!   outputs draw on them. The slot comes before the outputs part.
//! - one A2DP stream: the same, with one output
//! - several A2DP streams (more headphones, classic surround): the outputs
//!   part on the capture thread (`multi_output::fanout`), so the slot runs in
//!   the encode thread of each. Each converts its audio to its own rate
//!   first, and the stream's own headphones get the capture's samples as
//!   they are while no stage changes them. A slot before that fan-out would
//!   have to come before both.
//!
//! The module is known when this is compiled ([`SpatialModule`] as a generic
//! parameter): the caller matches once per block, not per frame.

use chain_api::SpatialModule;

use crate::SampleType;
use crate::convert;
use crate::le::{LANES, MAX_INPUT};

/// Room for the slot's input and output
pub(crate) struct SpatialSlot {
    /// Channels of the capture that are used ([`MAX_INPUT`] at most) and
    /// those it has
    used: usize,
    channels: usize,
    sound: Vec<f32>,
    lanes: Vec<[f32; LANES]>,
}

impl SpatialSlot {
    /// For blocks of at most `frames` of a capture of `channels`. Allocates.
    pub(crate) fn new(channels: usize, frames: usize) -> SpatialSlot {
        let used = channels.clamp(1, MAX_INPUT);
        SpatialSlot { used, channels, sound: vec![0.0; used * frames], lanes: vec![[0.0; LANES]; frames] }
    }

    /// `frames` of the capture (`raw`, samples of `t`) from its frame `first`
    /// on through `module`: the lanes it makes of them. The module takes the
    /// capture's channels and gives [`LANES`].
    #[inline]
    pub(crate) fn run(
        &mut self,
        module: &mut impl SpatialModule,
        raw: &[u8],
        t: SampleType,
        first: usize,
        frames: usize,
    ) -> &mut [[f32; LANES]] {
        let sound = &mut self.sound[..self.used * frames];
        // (Exactly `frames` of them, or this panics: never the lanes of a
        // block before)
        let frame = self.channels * t.bytes();
        convert::to_f32(&raw[first * frame..(first + frames) * frame], t, self.channels, self.used, sound);
        let lanes = &mut self.lanes[..frames];
        module.process(sound, lanes.as_flattened_mut());
        lanes
    }
}
