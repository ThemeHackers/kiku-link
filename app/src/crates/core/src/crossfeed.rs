//! Developer > Crossfeed (issue #699): one setting for every stereo
//! stream. The encode threads share one [`CrossfeedHandle`], so a change
//! applies to the stream running at once.

use std::sync::LazyLock;

use pipeline::crossfeed::{CrossfeedHandle, CrossfeedSettings};

static HANDLE: LazyLock<CrossfeedHandle> = LazyLock::new(CrossfeedHandle::default);

/// The crossfeed the encode threads read
pub fn handle() -> CrossfeedHandle {
    HANDLE.clone()
}

/// What the encode thread takes for `preset` (None: off)
pub fn settings(preset: ipc::Crossfeed) -> Option<CrossfeedSettings> {
    match preset {
        ipc::Crossfeed::Off => None,
        ipc::Crossfeed::Default => Some(CrossfeedSettings::DEFAULT),
        ipc::Crossfeed::ChuMoy => Some(CrossfeedSettings::CHU_MOY),
        ipc::Crossfeed::JanMeier => Some(CrossfeedSettings::JAN_MEIER),
    }
}

/// The crossfeed from now on ([`crate::settings::Settings::crossfeed`])
pub fn apply(preset: ipc::Crossfeed) {
    let settings = settings(preset);
    if HANDLE.get() != settings {
        tracing::info!("crossfeed: {preset:?}");
        HANDLE.set(settings);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets() {
        assert_eq!(settings(ipc::Crossfeed::Off), None);
        assert_eq!(settings(ipc::Crossfeed::JanMeier).map(|s| (s.cut_hz, s.feed_tenths_db)), Some((650, 95)));
        let s = crate::settings::Settings { crossfeed: ipc::Crossfeed::ChuMoy, ..Default::default() };
        // In force only in developer mode
        assert_eq!(s.crossfeed(), ipc::Crossfeed::Off);
        let dev = crate::settings::Settings { debug_mode: true, ..s };
        assert_eq!(dev.crossfeed(), ipc::Crossfeed::ChuMoy);
        let json = serde_json::to_string(&dev).unwrap();
        assert!(json.contains("\"crossfeed\":\"chu_moy\""), "{json}");
    }
}
