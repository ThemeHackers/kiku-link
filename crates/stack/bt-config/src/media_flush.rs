//! How long the controller keeps A2DP media it could not deliver: what is
//! asked for, and what the running stack set

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU16, Ordering};

/// How long the controller keeps trying to deliver an A2DP media packet
/// before it drops it. Audio a stall held back, delivered late in one go,
/// stays in some headphones' buffer as extra delay while sound plays (Realme
/// Buds Air 8 Pro: +450 ms after walking away from the PC with AAC, until
/// reconnecting); dropped, it costs a short gap instead.
pub const MEDIA_FLUSH_MS: u16 = 100;

/// [`MEDIA_FLUSH_MS`], or the environment variable
/// BLUECASTER_MEDIA_FLUSH_MS (ms, up to 1279; 0 turns media flush off, read
/// once)
pub fn chosen_media_flush_ms() -> u16 {
    static MS: OnceLock<u16> = OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("BLUECASTER_MEDIA_FLUSH_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .map_or(MEDIA_FLUSH_MS, |ms| ms.min(1279))
    })
}

/// The flush timeout the next ACL link gets: [`chosen_media_flush_ms`]; 0
/// while developer mode turns it off ([`bt_api::media_tuning`], #897)
pub fn configured_media_flush_ms() -> u16 {
    if bt_api::media_tuning::media_flush_off() { 0 } else { chosen_media_flush_ms() }
}

/// The flush timeout the stack set for its ACL links ([`set_media_flush_applied`])
static MEDIA_FLUSH_APPLIED: AtomicU16 = AtomicU16::new(MEDIA_FLUSH_MS);

/// The flush timeout the current ACL links have (ms; 0 = off): what
/// [`configured_media_flush_ms`] said when the stack last set it
pub fn media_flush_ms() -> u16 {
    MEDIA_FLUSH_APPLIED.load(Ordering::Relaxed)
}

/// For the running stack: what it set
pub fn set_media_flush_applied(ms: u16) {
    MEDIA_FLUSH_APPLIED.store(ms, Ordering::Relaxed);
}
