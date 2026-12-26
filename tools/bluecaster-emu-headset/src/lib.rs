//! Emulated headphones: an A2DP sink with the codecs, Bluetooth LE side and
//! maker's own settings a [`description::Description`] names, and the faults
//! it asks for.
//!
//! They do not decode the audio. They count the packets and record all
//! traffic; `bluecaster_decode` checks the audio in that capture.
//!
//! - [`description`]: what the headphones are, as data
//! - [`codecs`]: what they list for each codec
//! - [`avdtp`]: their side of AVDTP; [`media`]: the packets that arrive
//! - [`records`]: their SDP records; [`low_energy`]: their LE side
//! - [`earbuds`]: the protocols of the makers' apps
//! - [`headset`]: all of it on a host; [`jobs`]: what happens later
//!
//! Written from the specifications (AVDTP 1.3, A2DP 1.3, BAP, PACS, ASCS).
//! Only the makers' protocols are those of `tools/emu/emu_sink.py`.

#![forbid(unsafe_code)]

pub mod avdtp;
pub mod codecs;
pub mod description;
pub mod earbuds;
pub mod headset;
pub mod jobs;
pub mod low_energy;
pub mod media;
pub mod records;
