//! The contract of the processing chain between the capture and the
//! encoders. Every mode uses the same chain (one pair of headphones, one
//! output per ear, several speakers, a broadcast); the mode decides which
//! stages do something:
//!
//! 1. the capture, in the source's channel layout
//! 2. the **spatial slot** ([`SpatialModule`]): once, before the fan-out
//! 3. the output mapping ([`OutputMap`]): which channels make up each
//!    output, with gain, polarity and the delay that keeps the outputs in
//!    step
//! 4. the fan-out: a branch per output
//! 5. the output's calibration (crossover, equalizer, limiter): built in
//! 6. the **output slot** ([`OutputModule`]): per output, before its encoder
//! 7. the encoder and 8. the transport, one of each per output
//!
//! A module is a crate of the processing layer that implements one of the
//! two traits, as a codec's crate implements `codec_api::Encoder`
//! (`spatial-matrix` is the first). What every module keeps to:
//!
//! - It is built for one format before the stream runs, and may allocate
//!   then. After that nothing in [`Stage`], [`SpatialModule`] or
//!   [`OutputModule`] allocates, takes a lock or waits: all of it runs on a
//!   thread of the audio path.
//! - It says which channels it takes and gives and how much later the audio
//!   comes out ([`StageInfo`]). It delays the audio only as far as its
//!   processing needs. Keeping the outputs in step is the output mapping's
//!   work, which counts the reported delay in.
//! - Its parameters change while the stream runs ([`Stage::set`]), without
//!   a restart. The control side hands them over in a [`ParamCell`].
//!
//! # Calls without indirection
//!
//! The traits are for static dispatch: [`Stage::Params`] is the module's own
//! type, so a chain holds the module itself (a generic parameter, or an enum
//! of the built-in modules once there are several), not a `Box<dyn ...>`.
//! With an enum, match once per block and run the block inside the arm.
//!
//! # What may never be added here
//!
//! Only the traits and plain data belong here. No processing, no thread, no
//! log line, no settings or their files, no IPC types, no operating system,
//! no Bluetooth stack, no codec and no transport. A spatial module is never
//! told about the outputs (how many, which devices, where they stand, their
//! codec), and an output module never about the other outputs. A parameter
//! or method that would tell them does not belong here either.

#![forbid(unsafe_code)]

mod mapping;
mod param;

pub use mapping::{ChannelFeed, OutputMap};
pub use param::{ParamCell, UNSEEN};
pub use speaker_layout::ChannelLayout;

/// What a stage says of itself. The chain can be seen as a graph of stages,
/// each a node with this description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StageInfo {
    /// The interleaved channels it takes
    pub input: ChannelLayout,
    /// The interleaved channels it gives
    pub output: ChannelLayout,
    /// How much later the audio comes out than it went in (us), as the
    /// outputs' own reports count it
    pub delay_us: u32,
}

impl StageInfo {
    /// A stage that keeps the channels and adds no delay
    pub const fn in_place(layout: ChannelLayout) -> StageInfo {
        StageInfo { input: layout, output: layout, delay_us: 0 }
    }

    pub const fn with_delay_us(self, delay_us: u32) -> StageInfo {
        StageInfo { delay_us, ..self }
    }
}

/// What the modules of both slots have in common
pub trait Stage: Send {
    /// Everything about it that can change while the stream runs
    type Params: Copy + PartialEq + Send;

    /// Its channels and delay. The channels stay the same for as long as it
    /// exists. The delay may change with [`Stage::set`], so read it again
    /// after that.
    fn info(&self) -> StageInfo;

    /// New parameters, between two blocks. Keeps the state of its filters,
    /// so that a value changed while audio plays does not click.
    fn set(&mut self, params: &Self::Params);

    /// Drops the audio it still holds (an old stream's)
    fn reset(&mut self);
}

/// A module of the spatial slot: makes the sound of the source into the
/// channels that the output mapping draws on. It runs once however many
/// outputs there are, and may change the number of channels and their
/// speakers.
pub trait SpatialModule: Stage {
    /// Whole interleaved frames of `info().input` in `input`, as many of
    /// `info().output` in `output`, which it fills completely. The number
    /// of frames may differ from call to call.
    fn process(&mut self, input: &[f32], output: &mut [f32]);
}

/// A module of an output's slot. It gets the channels of its own output and
/// changes them in place, so the output's layout stays as it is: the two
/// layouts of its [`StageInfo`] are the same.
pub trait OutputModule: Stage {
    /// Whole interleaved frames of `info().input`, in place. The number of
    /// frames may differ from call to call.
    fn process(&mut self, audio: &mut [f32]);
}
