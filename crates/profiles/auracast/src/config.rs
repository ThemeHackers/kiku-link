//! The configuration of a broadcast from what was asked for.

use le_audio::broadcast::{self, BroadcastConfig, BroadcastLatency, BroadcastLayout};

/// The log target this code had in bluecaster-core's le_stream.rs, which
/// log filters match on
const LOG_TARGET: &str = "bluecaster_core::le_stream";

/// What a broadcast was asked for (`stream.start_broadcast`, `--auracast`)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LeBroadcast {
    /// Broadcast Name
    pub name: String,
    /// Broadcast Code as typed; None or empty: open
    pub code: Option<String>,
    /// One mono BIS instead of left and right
    pub mono: bool,
    /// The channels and broadcasts (Mono when `mono`)
    pub layout: BroadcastLayout,
    /// A matrix layout's rear at another preset (same frame duration);
    /// None: the request's
    pub rear_preset: Option<String>,
    /// Presentation delay, transport latency and retransmissions
    pub latency: BroadcastLatency,
}

/// The broadcast configuration of a request: name and code checked, the
/// preset (`preset`, else [`le_audio::broadcast::DEFAULT_PRESET`]), the
/// Broadcast_ID of [`broadcast_id_of`]. Err: why, for the user.
pub fn broadcast_config(preset: Option<&str>, b: &LeBroadcast) -> Result<BroadcastConfig, String> {
    let name = broadcast::check_name(&b.name)?;
    let code = match b.code.as_deref().filter(|c| !c.is_empty()) {
        Some(c) => Some(broadcast::broadcast_code(c)?),
        None => None,
    };
    let preset_name = preset.unwrap_or(broadcast::DEFAULT_PRESET);
    let mut preset = broadcast::find_preset(preset_name).ok_or_else(|| {
        let names: Vec<String> = broadcast::presets().into_iter().map(|p| p.name).collect();
        format!("no broadcast configuration \"{preset_name}\" (one of {})", names.join(", "))
    })?;
    b.latency.apply(&mut preset);
    let rear_preset = match b.rear_preset.as_deref() {
        Some(n) => {
            let mut r = broadcast::find_preset(n).ok_or_else(|| format!("no broadcast configuration \"{n}\""))?;
            b.latency.apply(&mut r);
            if r.frame_us != preset.frame_us {
                return Err(format!("the rear's {n} has another frame duration than {}", preset.name));
            }
            Some(r)
        }
        None => None,
    };
    let layout = if b.mono { broadcast::BroadcastLayout::Mono } else { b.layout };
    // One audio stream feeds front and rear: a rear at another sample rate
    // stopped the broadcast ("LC3 32000 Hz next to 48000 Hz in one
    // stream"); it takes the front's quality then. 5.1 on two adapters
    // keeps it (each adapter's process encodes its own; on one adapter
    // see rear::own_part).
    let two_streams = layout.two_halves();
    let rear_preset = match rear_preset {
        Some(r) if r.sampling_hz != preset.sampling_hz && !two_streams => {
            tracing::warn!(
                target: LOG_TARGET,
                "Auracast: rear quality {} at another sample rate than the front's {}: the front's used",
                r.name,
                preset.name
            );
            None
        }
        other => other,
    };
    let computer = std::env::var("COMPUTERNAME").unwrap_or_default();
    let broadcast_id = broadcast_id_of(&computer, &name, b.code.as_deref().unwrap_or_default(), layout);
    Ok(BroadcastConfig { name, code, preset, rear_preset, layout, broadcast_id })
}

/// The Broadcast_ID of a broadcast: the same as long as the PC, the name,
/// the code and the layout are (quality and latency may change), so that
/// receivers and phone assistants that know it find it again after a
/// restart; another PC broadcasting the same name gets another
pub fn broadcast_id_of(computer: &str, name: &str, code: &str, layout: broadcast::BroadcastLayout) -> u32 {
    broadcast::stable_broadcast_id(&format!("BlueCaster\0{computer}\0{name}\0{code}\0{}", layout.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broadcast_keeps_its_id_until_its_name_code_or_layout_change() {
        use BroadcastLayout::{Split, Stereo};
        let id = broadcast_id_of("PC", "Speakers", "", Stereo);
        assert_eq!(id, broadcast_id_of("PC", "Speakers", "", Stereo));
        for other in [
            broadcast_id_of("PC2", "Speakers", "", Stereo),
            broadcast_id_of("PC", "Speaker", "", Stereo),
            broadcast_id_of("PC", "Speakers", "12345678", Stereo),
            broadcast_id_of("PC", "Speakers", "", Split),
        ] {
            assert_ne!(id, other);
        }
        // Another quality or latency: the same broadcast
        let id_of = |preset: &str, latency| {
            let asked = LeBroadcast { name: "Speakers".into(), latency, ..Default::default() };
            broadcast_config(Some(preset), &asked).unwrap().broadcast_id
        };
        assert_eq!(id_of("48_2_2", BroadcastLatency::Normal), id_of("24_2_2", BroadcastLatency::Lowest));
    }
}
