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
//! - [`earbuds`]: the protocols of the makers' apps; [`tozo`]: the one over LE
//! - [`buttons`]: AVRCP; [`hands_free`]: HFP, and its [`voice`]
//! - [`headset`]: all of it on a host; [`jobs`]: what happens later
//! - [`links`]: what they do with links and A2DP by themselves
//!
//! [`phone`] is another device: a phone that plays to BlueCaster.
//!
//! Written from the specifications (AVDTP 1.3, A2DP 1.3, BAP, PACS, ASCS).
//! Only the makers' protocols have no public specification.

#![forbid(unsafe_code)]

pub mod avdtp;
pub mod buttons;
pub mod codecs;
pub mod description;
pub mod earbuds;
pub mod hands_free;
pub mod headset;
pub mod jobs;
pub mod links;
pub mod low_energy;
pub mod media;
pub mod phone;
pub mod records;
pub mod speech;
pub mod tozo;
pub mod voice;
mod voice_frames;
