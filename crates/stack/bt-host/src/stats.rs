//! Link statistics ([`media_queue::stats`], shared with the encode
//! threads) and the media flush setting (btstack-sys
//! `Stack::enable_media_flush` sets it).

pub(crate) use bt_config::media_flush::set_media_flush_applied;
pub use bt_config::media_flush::{MEDIA_FLUSH_MS, configured_media_flush_ms, media_flush_ms};
pub use media_queue::stats::*;
