//! A Bluetooth receiver that measures the stream BlueCaster sends. It runs on
//! a second PC with Linux, takes that PC's adapter from the system, and is an
//! A2DP sink for every codec BlueCaster has but the ones only one maker's
//! headphones use. It plays nothing. BlueCaster reads the statistics over the
//! network (tools/bluecaster-sink/README.md has the protocol).
//!
//! - `codecs.rs`: what is offered, and what a configuration says
//! - `stats.rs`: packets in, statistics out; no Bluetooth and no clock
//! - `decode.rs`: the system's decoder libraries; all unsafe code is there
//! - `sink.rs`: links, channels and streams on the Bluetooth host
//! - `server.rs`: statistics and discovery over the network
//! - `report.rs`: the lines, the summary and the CSV file

pub mod args;
pub mod codecs;
pub mod decode;
pub mod keys;
pub mod report;
pub mod server;
pub mod sink;
pub mod stats;
pub mod wav;
