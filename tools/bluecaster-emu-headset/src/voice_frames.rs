//! The microphone of the hands-free unit for the codecs that have frames: a
//! tone of 1500 Hz with an amplitude of 8000 of 32767, as four frames that
//! repeat without a seam (45 periods). They are data, not made here: this
//! program has no voice codec. The H2 header is left out, and with mSBC also
//! the last byte, which is always 0.
//!
//! They come from `cargo run -p voice-link --example emu_voice_frames`. Its
//! test `emu_frames.rs` checks that they decode to the tone.

/// 120 samples at 16 kHz each
pub const MSBC: [&str; 4] = [
    "ad00006d2c200000a7fa770d26174570578b299e4aa7fa770d26174570578b299e4aa7fa770d26174570578b299e4aa7fa770d261745705788",
    "ad00006d2c200000ca6792a9fe9dc34985d15c15e2ca6792a9fe9dc34985d15c15e2ca6792a9fe9dc34985d15c15e2ca6792a9fe9dc34985d0",
    "ad00006d2c200000570578b299e4aa7fa770d26174570578b299e4aa7fa770d26174570578b299e4aa7fa770d26174570578b299e4aa7fa770",
    "ad00006d2c20000034985d15c15e2ca6792a9fe9dc34985d15c15e2ca6792a9fe9dc34985d15c15e2ca6792a9fe9dc34985d15c15e2ca67928",
];

/// 240 samples at 32 kHz each
pub const LC3_SWB: [&str; 4] = [
    "c495fa61d205173fb4778235151268e712b405bf0ebea3bfcee83f34a5f4cba22124f08b1ceb57e97541d527ce9602684cc099182f4a669e6c6f",
    "0088444241d6188d01fccd85680027068c792c3d874c143eeae52036f94df6059e1f91f8930317e4ff72aed28d02807e1ea098864f7b669261d3",
    "c495fa61d205173fb4778235151268e712b405bf0ebea3bfcee83f34da0b3762e128f04b10eb67e97941e5270e568409d3c099182f4a669e6c6f",
    "0088444241d6188d01fccd85680027068c792c3d874c143eeae52036f94c09fa61d35d0b93c31be4f372a2d24d32a01f2da098864f7b669261d3",
];
