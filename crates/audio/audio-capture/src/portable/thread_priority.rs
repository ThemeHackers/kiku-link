//! The priority of the threads that carry audio, where BlueCaster has no code
//! for it.

/// Nothing to hold; the audio threads keep their normal priority
pub fn register_mmcss() -> Option<()> {
    None
}
