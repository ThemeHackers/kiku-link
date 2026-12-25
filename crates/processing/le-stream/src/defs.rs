//! The assigned numbers that a stream's plan and presets are written with.
//! All others are in le-audio's `defs`.

// ---- Audio locations (Assigned Numbers 6.12.1) ----
pub const LOCATION_MONO: u32 = 0x0000_0000;
pub const LOCATION_FRONT_LEFT: u32 = 0x0000_0001;
pub const LOCATION_FRONT_RIGHT: u32 = 0x0000_0002;
pub const LOCATION_BACK_LEFT: u32 = 0x0000_0010;
pub const LOCATION_BACK_RIGHT: u32 = 0x0000_0020;

// ---- Coding formats ----
pub const CODING_FORMAT_LC3: u8 = 0x06;

// ASCS Target_Latency (Config Codec)
pub const TARGET_LATENCY_LOW: u8 = 0x01;
pub const TARGET_LATENCY_BALANCED: u8 = 0x02;
pub const TARGET_LATENCY_HIGH_RELIABILITY: u8 = 0x03;
