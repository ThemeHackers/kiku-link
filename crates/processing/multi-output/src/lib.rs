//! One captured stream for several outputs at the same time, whatever the
//! profile that delivers each output:
//!
//! - [`fanout`]: the capture handed to each output's encode thread, at the
//!   output's sample rate and as much later as its delay asks ([`FanOut`])
//! - [`align`]: how much later each output gets the audio, from the delays
//!   the outputs report ([`added_delays`]), and the line that holds it back
//! - [`OutputMap`]: what each output gets of the sound: its channels with
//!   gain and polarity, and its delay (of crate chain-api, as the matrix
//!   mixer's outputs have one too)
//! - [`pair`]: two outputs as the left and the right one of a pair
//!   ([`Pair`]), a special case of the mapping
//! - [`budget`]: the bit rate the outputs share on one radio: the codec Auto
//!   takes for an output ([`auto_codec`]) and when it steps down
//!   ([`DropWatch`])
//!
//! Its inputs and outputs are plain data and the pipeline's
//! [`CaptureInput`](pipeline::CaptureInput). Whoever delivers an output (the
//! core's more headphones over A2DP today) connects it, configures its codec
//! and runs its encode thread. Nothing of that may be added here: no
//! connection, no device address, no Bluetooth stack (`bt-api`, `bt-host`),
//! no settings, no IPC types, no capture and no thread. [`fanout`] runs on
//! the capture thread: it may not wait, and once the outputs run it may not
//! allocate.
//!
//! The log lines keep the target they had in the core
//! (`bluecaster_core::multi_out`).

#![forbid(unsafe_code)]

pub mod align;
pub mod budget;
pub mod fanout;
pub mod pair;

pub use align::added_delays;
pub use chain_api::{ChannelFeed, OutputMap};

pub use budget::{Budget, DropWatch, auto_codec};
pub use fanout::{FanOut, Output};
pub use pair::{MAX_SHIFT_US, Pair};

/// The log target this code had in bluecaster-core's multi_out.rs, which log
/// filters match on
const LOG_TARGET: &str = "bluecaster_core::multi_out";
