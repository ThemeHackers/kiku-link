//! What to stream for stream.start_custom and stream.start_broadcast: their
//! parameters checked and turned into the core's [`StreamRequest`]. The
//! command line's --auracast builds its broadcast here too. (The tests are
//! with those of the requests, in state.rs.)

use bluecaster_core::profiles::Profile as CoreProfile;
use bluecaster_core::{SourceRequest, StreamRequest};
use ipc::{ErrorInfo, Msg};

pub(crate) fn err(code: &str, key: &str) -> ErrorInfo {
    ErrorInfo { code: code.into(), message: Msg::new(key) }
}

pub(crate) fn bad_request(code: &str, method: &str, why: String) -> ErrorInfo {
    ErrorInfo {
        code: code.into(),
        message: Msg { key: "ipc.error.bad_request".into(), args: vec![method.into(), why] },
    }
}

/// The parameters of stream.start_custom
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomStream {
    pub device: String,
    pub device_name: Option<String>,
    pub codec: String,
    pub quality: String,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub source: String,
    pub source_id: Option<String>,
    pub source_name: Option<String>,
    pub max_media_payload: Option<u16>,
    pub abr: Option<bool>,
    pub lhdcv5_low_latency: Option<bool>,
    pub aptxad_source_timed: Option<bool>,
    pub codec_fallback: Option<bool>,
    /// "auto": follows the Windows volume; None: off
    pub volume_sync: Option<String>,
}

/// stream.start_broadcast's parameters
// The last four are read by the request in state.rs, Windows only so far
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Default)]
pub struct BroadcastStream {
    pub name: String,
    pub code: Option<String>,
    /// "hq" or "sq"
    pub quality: String,
    /// A matrix layout's rear, as `quality`; None: `quality`
    pub rear_quality: Option<String>,
    /// "normal", "low" or "lowest"; None: normal
    pub latency: Option<String>,
    pub mono: Option<bool>,
    /// Left and right as two broadcasts of their own (layout "split"
    /// when no `layout` is given)
    pub split: Option<bool>,
    /// The channels and broadcasts (`BroadcastLayout::as_str`); None:
    /// stereo (or split)
    pub layout: Option<String>,
    pub source: String,
    pub source_id: Option<String>,
    pub source_name: Option<String>,
    /// The broadcast's level 0..127; None: the last one
    pub volume: Option<u8>,
    /// The level follows the Windows volume; None: as before
    pub follow_volume: Option<bool>,
    /// Receivers an Auracast assistant tells to play it
    pub receivers: Vec<ipc::BroadcastReceiver>,
    /// The assistant closes its link to each once it plays
    pub leave_receivers: bool,
}

/// The source of a broadcast (stream.start_broadcast, auracast.set_source):
/// "tone", "loopback" (also empty), "output" / "virtual" (the loopback of
/// the output device `id`), "input" (the recording device `id`) or
/// "bluetooth" (what the A2DP sink tool receives) or "pc_link" (what the PC
/// audio link receives). None:
/// "app", which the broadcast refuses itself (error.le_audio_capture).
pub fn broadcast_source(
    kind: &str,
    id: Option<&str>,
    name: Option<&str>,
    method: &str,
) -> Result<Option<SourceRequest>, ErrorInfo> {
    let kind = kind.trim().to_ascii_lowercase();
    let id = id.map(str::trim).unwrap_or_default().to_string();
    let name = name.map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| id.clone(), str::to_string);
    let device = |what: &str| {
        if id.is_empty() {
            Err(bad_request("stream.bad_source", method, format!("source \"{kind}\" needs the {what}'s source_id")))
        } else {
            Ok(())
        }
    };
    Ok(Some(match kind.as_str() {
        "tone" => SourceRequest::TestTone,
        "bluetooth" => SourceRequest::Received,
        "pc_link" => SourceRequest::PcLink,
        "" | "loopback" => SourceRequest::SystemLoopback,
        "output" | "virtual" => {
            device("output device")?;
            SourceRequest::OutputDevice { id, name, auto_switch: false }
        }
        "input" => {
            device("recording device")?;
            SourceRequest::InputDevice { id, name }
        }
        "app" => return Ok(None),
        other => return Err(bad_request("stream.bad_source", method, format!("unknown source \"{other}\""))),
    }))
}

/// A broadcast's preset, its rear's (None: the same) and its latency from
/// `quality`, `rear_quality` and `latency` as stream.start_broadcast and
/// auracast.set_quality take them; errors stream.bad_quality,
/// stream.bad_latency
pub fn broadcast_quality(
    quality: &str,
    rear_quality: Option<&str>,
    latency: Option<&str>,
    method: &str,
) -> Result<(&'static str, Option<&'static str>, le_audio::broadcast::BroadcastLatency), ErrorInfo> {
    let preset_of = |q: &str| match q.trim().to_ascii_lowercase().as_str() {
        "" | "hq" => Ok(bluecaster_core::BROADCAST_PRESET_HQ),
        "mq" => Ok(bluecaster_core::BROADCAST_PRESET_MQ),
        "sq" => Ok(bluecaster_core::BROADCAST_PRESET_SQ),
        // the other broadcast settings by name (48 kHz at 124 or 80 kbps
        // per channel, 16 kHz)
        "48_6" => Ok("48_6_2"),
        "48_2" => Ok("48_2_2"),
        "16_2" => Ok("16_2_2"),
        other => Err(bad_request("stream.bad_quality", method, format!("unknown quality \"{other}\""))),
    };
    let preset = preset_of(quality)?;
    // A rear at another sample rate than the front's is left to the
    // broadcast (bluecaster_core::broadcast_config): one audio stream for
    // both takes the front's, 5.1 on two adapters each its own
    let rear_preset = rear_quality.map(preset_of).transpose()?;
    let latency = match latency {
        None => le_audio::broadcast::BroadcastLatency::Normal,
        Some(l) => le_audio::broadcast::BroadcastLatency::parse(l).ok_or_else(|| {
            bad_request(
                "stream.bad_latency",
                method,
                format!("unknown latency \"{l}\" (one of {})", le_audio::broadcast::BroadcastLatency::NAMES),
            )
        })?,
    };
    Ok((preset, rear_preset, latency))
}

/// What to broadcast for stream.start_broadcast: the source as for
/// stream.start_custom, no device, LE Audio with the broadcast
pub fn broadcast_request(b: &BroadcastStream, legacy_max_media_payload: u16) -> Result<StreamRequest, ErrorInfo> {
    const METHOD: &str = "stream.start_broadcast";
    let (preset, rear_preset, latency) =
        broadcast_quality(&b.quality, b.rear_quality.as_deref(), b.latency.as_deref(), METHOD)?;
    let layout = match b.layout.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        None if b.split == Some(true) => le_audio::broadcast::BroadcastLayout::Split,
        None => le_audio::broadcast::BroadcastLayout::Stereo,
        Some(l) => le_audio::broadcast::BroadcastLayout::parse(l).ok_or_else(|| {
            bad_request(
                "stream.bad_layout",
                METHOD,
                format!("unknown layout \"{l}\" (one of {})", le_audio::broadcast::BroadcastLayout::NAMES),
            )
        })?,
    };
    // One mono channel, or left and right as broadcasts of their own (or
    // any layout of more than one channel): not both
    let one_channel =
        matches!(layout, le_audio::broadcast::BroadcastLayout::Stereo | le_audio::broadcast::BroadcastLayout::Mono);
    if b.mono == Some(true) && !one_channel {
        return Err(bad_request("stream.bad_channels", METHOD, "mono and split cannot be used together".into()));
    }
    let source = broadcast_source(&b.source, b.source_id.as_deref(), b.source_name.as_deref(), METHOD)?;
    let c = CustomStream {
        device: "00:00:00:00:00:00".into(),
        device_name: Some(b.name.clone()),
        codec: "auto".into(),
        quality: "hq".into(),
        // "app" as the stream refuses it, the others set below
        source: if source.is_some() { "loopback".into() } else { b.source.clone() },
        source_id: b.source_id.clone(),
        source_name: b.source_name.clone(),
        ..CustomStream::default()
    };
    let mut req = custom_request(&c, legacy_max_media_payload)?;
    if let Some(source) = source {
        req.source = source;
    }
    req.le = Some(bluecaster_core::le_request::LeRequest {
        preset: Some(preset.into()),
        broadcast: Some(bluecaster_core::le_request::LeBroadcast {
            name: b.name.clone(),
            code: b.code.clone(),
            mono: b.mono.unwrap_or(false),
            layout,
            rear_preset: rear_preset.map(Into::into),
            latency,
        }),
        ..bluecaster_core::le_request::LeRequest::default()
    });
    Ok(req)
}

/// What to stream for stream.start_custom: built as a profile is (same
/// checks and defaults), with the test tone as a source of its own
pub fn custom_request(c: &CustomStream, legacy_max_media_payload: u16) -> Result<StreamRequest, ErrorInfo> {
    const METHOD: &str = "stream.start_custom";
    let codec = c.codec.trim().to_ascii_lowercase();
    let codec = if codec.is_empty() { "auto".to_string() } else { codec };
    if codec != "auto" && codec::CodecKind::from_key(&codec).is_none() {
        return Err(bad_request("stream.bad_codec", METHOD, format!("unknown codec \"{codec}\"")));
    }
    let source = c.source.trim().to_ascii_lowercase();
    let (mode, tone) = match source.as_str() {
        "tone" => ("loopback", true),
        "" | "loopback" => ("loopback", false),
        "virtual" => ("virtual", false),
        "app" => ("app", false),
        other => return Err(bad_request("stream.bad_source", METHOD, format!("unknown source \"{other}\""))),
    };
    let id = c.source_id.clone().unwrap_or_default();
    let name = c.source_name.clone().unwrap_or_default();
    let p = CoreProfile {
        name: String::new(),
        device_address: c.device.trim().to_uppercase(),
        device_name: c.device_name.clone().unwrap_or_default(),
        codec,
        quality: if c.quality.trim().is_empty() { "hq".into() } else { c.quality.trim().to_ascii_lowercase() },
        abr: c.abr.unwrap_or(false),
        lhdcv5_low_latency: c.lhdcv5_low_latency.unwrap_or(false),
        aptxad_source_timed: c.aptxad_source_timed.unwrap_or(false),
        codec_fallback: c.codec_fallback.unwrap_or(false),
        sample_rate: c.sample_rate.unwrap_or(0),
        bit_depth: c.bit_depth.unwrap_or(0),
        capture_mode: mode.into(),
        audio_device_id: if mode == "virtual" { id.clone() } else { String::new() },
        audio_device_name: if mode == "virtual" { name.clone() } else { String::new() },
        // A test leaves Windows' default device alone
        auto_switch_device: false,
        app_exe: if mode == "app" { id } else { String::new() },
        app_name: if mode == "app" { name } else { String::new() },
        volume_sync: c.volume_sync.clone().unwrap_or_else(|| "off".into()),
        max_media_payload: c.max_media_payload.map(|v| media_queue::media::clamp_media_payload_limit(v as u32)),
        ..CoreProfile::default()
    };
    let mut req = p
        .to_request(legacy_max_media_payload)
        .map_err(|_| err("profile.invalid_address", "error.invalid_address_format"))?;
    // A profile always falls back; a custom stream only when asked
    req.codec_fallback = c.codec_fallback.unwrap_or(false);
    if tone {
        req.source = SourceRequest::TestTone;
    }
    Ok(req)
}
