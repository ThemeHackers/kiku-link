//! An entry of the per-app volume mixer, on every system.

/// The key of the system sounds session
pub const SYSTEM_SOUNDS: &str = "*system";

/// An app in the mixer
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MixerApp {
    /// Lowercase executable name, or [`SYSTEM_SOUNDS`]
    pub key: String,
    /// Its description, or the executable name without one; empty for the
    /// system sounds
    pub name: String,
    /// 0-100
    pub volume: u8,
    pub muted: bool,
}
