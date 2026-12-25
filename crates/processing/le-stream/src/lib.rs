//! What an LE Audio stream consists of, for both sides of it: the encode
//! thread (crates pipeline and media-queue) and the protocol code (le-audio,
//! bt-host). Unicast and broadcast streams use the same types.
//!
//! - [`plan`]: the stream's configuration as data ([`plan::StreamPlan`])
//! - [`presets`]: the codec and QoS settings of a stream
//!   ([`presets::StreamPreset`])
//! - [`sdu_queue`]: the jitter buffer between the encode thread and the
//!   sender
//! - [`replay`]: captured frames sent in place of the encoder's (developer)
//! - [`defs`]: the assigned numbers these types are written with
//!
//! le-audio re-exports all of it at the paths it had there.
//!
//! What never belongs here: how a plan is chosen, the preset table, anything
//! that reads or writes a device's data (PACS, ASCS, LTVs), a codec, a type
//! of the stack or the operating system, and a dependency on a crate of
//! crates/profiles or crates/stack. All of that is le-audio's or bt-host's.
//! The queue is on the audio path: per SDU set no allocation, lock or wait
//! may be added.

#![forbid(unsafe_code)]

pub mod defs;
pub mod plan;
pub mod presets;
pub mod replay;
pub mod sdu_queue;
