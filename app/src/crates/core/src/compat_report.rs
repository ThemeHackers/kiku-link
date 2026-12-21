//! Opt-in anonymous hardware & codec compatibility reporting.
//!
//! Posts strictly allowlisted, zero-PII compatibility observations to the
//! `submit-compat` Supabase Edge Function (`nkmtfozqyohlzzrqjzwt`) only when
//! [`crate::settings::Settings::share_compat_data`] is explicitly enabled
//! (default: `false`).
//!
//! Privacy rules:
//! - Only the first 3 bytes (OUI) of a headphone MAC address are sent (never the full MAC).
//! - Device model names pass through identifier scrubbing and are dropped if they look
//!   like a MAC address, Windows user path, SID, email, or masked placeholder.
//! - Adapter USB serial numbers, adapter BD_ADDR, pairing keys, audio content, API keys,
//!   custom profile names, and Windows usernames/paths are never included.
//! - A local per-UTC-day dedup cache (`logs/compat_sent.json`) avoids sending repeated
//!   identical outcomes when reconnecting the same gear on the same day.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::diag::mask_identifiers;
use crate::paths;

/// Default Supabase Edge Function URL for opt-in compatibility reports.
/// Override at build time with `KIKULINK_COMPAT_URL` (HTTPS only).
pub const DEFAULT_COMPAT_URL: &str = "https://nkmtfozqyohlzzrqjzwt.supabase.co/functions/v1/submit-compat";

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_MODEL_LEN: usize = 80;
const MAX_VENDOR_LEN: usize = 40;
const MAX_CHIP_LEN: usize = 64;
const MAX_ERROR_CODE_LEN: usize = 80;
const MAX_OFFERED_CODECS: usize = 24;
const MAX_CACHE_KEYS: usize = 256;
const CACHE_FILE: &str = "compat_sent.json";

/// Active compatibility reporting endpoint URL (HTTPS only).
pub fn compat_url() -> &'static str {
    match option_env!("KIKULINK_COMPAT_URL") {
        Some(v) if v.trim().starts_with("https://") => v.trim().trim_end_matches('/'),
        _ => DEFAULT_COMPAT_URL,
    }
}

/// Allowed codec keys accepted by `submit-compat/logic.ts`.
pub const ALLOWED_CODECS: &[&str] = &[
    "auto",
    "sbc",
    "sbcxq",
    "aac",
    "aptx",
    "aptxhd",
    "aptxll",
    "aptxad",
    "ldac",
    "lhdcv5",
    "opus",
    "opus05",
    "faststream",
    "ssc",
    "lc3",
    "lc3_ll",
    "lc3_game",
];

/// Payload sent to `POST /functions/v1/submit-compat`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatReport {
    pub app_version: String,
    pub arch: String,
    pub channel: String,
    pub install_mode: String,
    pub windows_build: u32,

    pub adapter_vid: String,
    pub adapter_pid: String,
    pub adapter_vendor: String,
    pub adapter_chip: Option<String>,
    pub adapter_bt_version: Option<String>,
    pub adapter_le_audio: Option<bool>,
    pub adapter_driver: String,
    pub adapter_fw_status: String,

    pub device_oui: String,
    pub device_model: String,
    pub device_vendor: Option<String>,

    pub le_mode: String,
    pub transport: String,
    pub multi_adapter: bool,
    pub offered_codecs: Vec<String>,
    pub requested_codec: Option<String>,
    pub selected_codec: Option<String>,
    pub fallback_occurred: bool,
    pub sample_rate_hz: Option<u32>,
    pub bit_depth: Option<u8>,
    pub bitrate_kbps: Option<u32>,
    pub abr: Option<bool>,
    pub low_latency: Option<bool>,
    pub outcome: String,
    pub error_code: Option<String>,
    pub codec_stop_kind: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitStatus {
    Recorded,
    Duplicate,
}

#[derive(Debug, thiserror::Error)]
pub enum CompatError {
    #[error("invalid endpoint URL")]
    InvalidUrl,
    #[error("rate limited (HTTP 429)")]
    RateLimited,
    #[error("HTTP status {0}")]
    Status(u16),
    #[error("HTTP error: {0}")]
    Http(String),
    #[error("JSON error: {0}")]
    Json(String),
}

/// Today's UTC date formatted as `YYYY-MM-DD`.
pub fn utc_today() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!("{:04}-{:02}-{:02}", now.year(), u8::from(now.month()), now.day())
}

/// Current CPU architecture string matching the Edge Function schema.
pub fn detect_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => "other",
    }
}

/// Release channel derived from the running semver version string.
pub fn detect_channel(version: &str) -> &'static str {
    let lower = version.trim().to_ascii_lowercase();
    if let Some((_, pre)) = lower.split_once('-') {
        if pre.contains("alpha") {
            "alpha"
        } else if pre.contains("beta") || pre.contains("rc") {
            "beta"
        } else {
            "dev"
        }
    } else if version.trim().is_empty() {
        "dev"
    } else {
        "stable"
    }
}

/// Install mode derived from service flag and presence of Inno Setup's `unins000.exe`.
pub fn detect_install_mode(service_mode: bool, exe_path: Option<&Path>) -> &'static str {
    if service_mode {
        return "service";
    }
    let Some(dir) = exe_path.and_then(Path::parent) else {
        return "unknown";
    };
    if dir.join("unins000.exe").is_file() { "installer" } else { "portable" }
}

/// Maps `ipc::DriverKind` into the Edge Function enum value.
pub fn driver_kind_key(driver: ipc::DriverKind) -> &'static str {
    match driver {
        ipc::DriverKind::Winusb => "winusb",
        ipc::DriverKind::OwnDriver => "own_driver",
        ipc::DriverKind::Bluetooth => "bluetooth",
        ipc::DriverKind::Other => "other",
        ipc::DriverKind::None => "none",
    }
}

/// Maps `ipc::CodecStopKind` into the Edge Function enum value.
pub fn codec_stop_kind_key(kind: ipc::CodecStopKind) -> &'static str {
    match kind {
        ipc::CodecStopKind::Unsupported => "unsupported",
        ipc::CodecStopKind::SettingsUnsupported => "settings_unsupported",
        ipc::CodecStopKind::InUse => "in_use",
        ipc::CodecStopKind::Refused => "refused",
    }
}

/// Derives adapter firmware status from `AdapterInfo` and runtime ROM flag.
pub fn firmware_status(adapter: Option<&ipc::AdapterInfo>, rom_firmware: bool) -> &'static str {
    if rom_firmware {
        return "rom";
    }
    let Some(a) = adapter else {
        return "unknown";
    };
    if a.firmware_invalid.is_some() {
        "invalid"
    } else if a.firmware_from_driver {
        "from_driver"
    } else {
        match a.firmware_present {
            Some(true) => "present",
            Some(false) => "missing",
            None => "not_needed",
        }
    }
}

/// Extracts only the first 3 bytes (OUI) from a Bluetooth address as `"AA:BB:CC"`.
/// Returns `""` when the input is not a valid 6-byte address.
pub fn extract_oui(address: &str) -> String {
    let parts: Vec<&str> = address.trim().split(':').collect();
    if parts.len() != 6 || parts.iter().any(|p| p.len() != 2 || !p.bytes().all(|b| b.is_ascii_hexdigit())) {
        return String::new();
    }
    format!("{}:{}:{}", parts[0].to_ascii_uppercase(), parts[1].to_ascii_uppercase(), parts[2].to_ascii_uppercase())
}

/// Formats a USB VID or PID as a 4-digit uppercase hex string.
pub fn format_hex_id(id: u16) -> String {
    format!("{id:04X}")
}

fn contains_placeholder_or_email(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("<addr-")
        || lower.contains("<adapter>")
        || lower.contains("<device-")
        || lower.contains("<path>")
        || lower.contains("<sid>")
        || lower.contains("<computer>")
    {
        return true;
    }
    lower.split_whitespace().any(|tok| {
        if let Some((left, right)) = tok.split_once('@') {
            !left.is_empty() && right.contains('.') && !right.ends_with('.')
        } else {
            false
        }
    })
}

fn clean_text(raw: &str, max_len: usize) -> String {
    let collapsed: String =
        raw.chars().filter(|c| !c.is_control()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let masked = mask_identifiers(trimmed);
    if contains_placeholder_or_email(&masked) {
        return String::new();
    }
    masked.chars().take(max_len).collect::<String>().trim().to_owned()
}

/// Scrubs a headphone/speaker advertised model name; returns `""` if it looks sensitive.
pub fn sanitize_device_model(name: &str) -> String {
    clean_text(name, MAX_MODEL_LEN)
}

/// Scrubs an adapter vendor string, defaulting to `"Unknown"`.
pub fn sanitize_adapter_vendor(vendor: &str) -> String {
    let cleaned = clean_text(vendor, MAX_VENDOR_LEN);
    if cleaned.is_empty() { "Unknown".into() } else { cleaned }
}

/// Scrubs an optional adapter chip label.
pub fn sanitize_adapter_chip(chip: Option<&str>) -> Option<String> {
    chip.map(|c| clean_text(c, MAX_CHIP_LEN)).filter(|s| !s.is_empty())
}

/// Normalizes a Bluetooth core version string like `"5.3"`.
pub fn normalize_bt_version(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() || s.len() > 16 {
        return None;
    }
    let mut parts = s.split('.');
    let count = parts.clone().count();
    if (1..=3).contains(&count) && parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
        Some(s.to_owned())
    } else {
        None
    }
}

/// Filters and deduplicates codec keys against [`ALLOWED_CODECS`].
pub fn normalize_offered_codecs<S: AsRef<str>>(codecs: &[S]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for c in codecs {
        let key = c.as_ref().trim().to_ascii_lowercase();
        if ALLOWED_CODECS.contains(&key.as_str()) {
            set.insert(key);
        }
    }
    set.into_iter().take(MAX_OFFERED_CODECS).collect()
}

/// Normalizes a single codec key, mapping aliases (e.g., `"lc3 ll"`, `"lc3-game"`) when recognized.
pub fn normalize_codec_key(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    let mapped = match lower.as_str() {
        "" => return None,
        "sbc_xq" => "sbcxq",
        "aptx_hd" => "aptxhd",
        "aptx_ll" => "aptxll",
        "aptx_adaptive" | "aptx_ad" => "aptxad",
        "lhdc_v5" => "lhdcv5",
        "opus_05" => "opus05",
        "lc3ll" => "lc3_ll",
        "lc3game" => "lc3_game",
        other => other,
    };
    ALLOWED_CODECS.contains(&mapped).then(|| mapped.to_owned())
}

/// Normalizes an `le_mode` setting into the schema enum.
pub fn normalize_le_mode(mode: &str) -> &'static str {
    match mode.trim().to_ascii_lowercase().as_str() {
        "classic" => "classic",
        "le" => "le",
        "both" => "both",
        "asha" => "asha",
        _ => "unknown",
    }
}

/// Normalizes an error/message key to lowercase `[a-z0-9._-]` up to 80 chars.
pub fn normalize_error_code(raw: Option<&str>) -> Option<String> {
    let code = raw?.trim().to_ascii_lowercase();
    if code.is_empty() || code.len() > MAX_ERROR_CODE_LEN {
        return None;
    }
    code.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
        .then_some(code)
}

/// Computes a stable per-UTC-day deduplication key without any user/machine identifier.
pub fn dedup_key(report: &CompatReport, utc_day: &str) -> String {
    let mut h = Sha256::new();
    for field in [
        utc_day,
        &report.app_version,
        &report.adapter_vid,
        &report.adapter_pid,
        &report.device_oui,
        &report.le_mode,
        &report.transport,
        &report.outcome,
        report.requested_codec.as_deref().unwrap_or(""),
        report.selected_codec.as_deref().unwrap_or(""),
        &report.sample_rate_hz.map(|v| v.to_string()).unwrap_or_default(),
        &report.bit_depth.map(|v| v.to_string()).unwrap_or_default(),
        &report.bitrate_kbps.map(|v| v.to_string()).unwrap_or_default(),
        report.error_code.as_deref().unwrap_or(""),
    ] {
        h.update(field.as_bytes());
        h.update([0x1F]);
    }
    let digest = h.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Local per-UTC-day dedup cache (`logs/compat_sent.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CompatCache {
    pub utc_day: String,
    pub sent_keys: BTreeSet<String>,
}

impl CompatCache {
    pub fn cache_path(config_dir: &Path) -> PathBuf {
        paths::log_dir(config_dir).join(CACHE_FILE)
    }

    pub fn load(config_dir: &Path, utc_day: &str) -> CompatCache {
        let path = Self::cache_path(config_dir);
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return CompatCache { utc_day: utc_day.into(), sent_keys: BTreeSet::new() };
        };
        let Ok(cache) = serde_json::from_str::<CompatCache>(&raw) else {
            return CompatCache { utc_day: utc_day.into(), sent_keys: BTreeSet::new() };
        };
        if cache.utc_day != utc_day {
            CompatCache { utc_day: utc_day.into(), sent_keys: BTreeSet::new() }
        } else {
            cache
        }
    }

    pub fn contains(&self, utc_day: &str, key: &str) -> bool {
        self.utc_day == utc_day && self.sent_keys.contains(key)
    }

    pub fn mark(&mut self, utc_day: &str, key: String) {
        if self.utc_day != utc_day {
            self.utc_day = utc_day.to_owned();
            self.sent_keys.clear();
        }
        if self.sent_keys.len() >= MAX_CACHE_KEYS {
            return;
        }
        self.sent_keys.insert(key);
    }

    pub fn save(&self, config_dir: &Path) -> std::io::Result<()> {
        let path = Self::cache_path(config_dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, body)
    }
}

/// Posts a validated compatibility report to `url` (HTTPS only, no redirects).
pub fn submit_report(url: &str, report: &CompatReport) -> Result<SubmitStatus, CompatError> {
    if !url.starts_with("https://") {
        return Err(CompatError::InvalidUrl);
    }
    let body = serde_json::to_string(report).map_err(|e| CompatError::Json(e.to_string()))?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .https_only(true)
        .max_redirects(0)
        .user_agent(concat!("KikuLink/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let response = agent
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .send(body.as_str())
        .map_err(|e| match e {
            ureq::Error::StatusCode(429) => CompatError::RateLimited,
            ureq::Error::StatusCode(code) => CompatError::Status(code),
            other => CompatError::Http(other.to_string()),
        })?;
    match response.status().as_u16() {
        201 => Ok(SubmitStatus::Recorded),
        200 => Ok(SubmitStatus::Duplicate),
        code => Err(CompatError::Status(code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> CompatReport {
        CompatReport {
            app_version: "3.2.0-beta.1".into(),
            arch: "x64".into(),
            channel: "beta".into(),
            install_mode: "installer".into(),
            windows_build: 26200,
            adapter_vid: format_hex_id(0x2357),
            adapter_pid: format_hex_id(0x0604),
            adapter_vendor: "Realtek".into(),
            adapter_chip: Some("RTL8761BU".into()),
            adapter_bt_version: Some("5.3".into()),
            adapter_le_audio: Some(false),
            adapter_driver: "winusb".into(),
            adapter_fw_status: "present".into(),
            device_oui: extract_oui("ac:8e:bd:11:22:33"),
            device_model: sanitize_device_model("Sony WH-1000XM4"),
            device_vendor: Some("sony".into()),
            le_mode: "both".into(),
            transport: "a2dp".into(),
            multi_adapter: false,
            offered_codecs: normalize_offered_codecs(&["ldac", "aac", "sbc", "bogus", "ldac"]),
            requested_codec: normalize_codec_key("ldac"),
            selected_codec: normalize_codec_key("LDAC"),
            fallback_occurred: false,
            sample_rate_hz: Some(96000),
            bit_depth: Some(24),
            bitrate_kbps: Some(990),
            abr: Some(false),
            low_latency: Some(false),
            outcome: "connected".into(),
            error_code: None,
            codec_stop_kind: None,
        }
    }

    #[test]
    fn oui_keeps_only_first_three_bytes() {
        assert_eq!(extract_oui("ac:8e:bd:11:22:33"), "AC:8E:BD");
        assert_eq!(extract_oui("not-a-mac"), "");
        assert_eq!(extract_oui("AC:8E:BD"), "");
    }

    #[test]
    fn sanitizer_drops_sensitive_strings() {
        assert_eq!(sanitize_device_model("Sony WH-1000XM4"), "Sony WH-1000XM4");
        assert_eq!(sanitize_device_model("Headset AC:8E:BD:11:22:33"), "");
        assert_eq!(sanitize_device_model(r"C:\Users\Alice\audio"), "");
        assert_eq!(sanitize_device_model("user@example.com"), "");
        assert_eq!(sanitize_adapter_vendor(""), "Unknown");
        assert_eq!(sanitize_adapter_vendor("bob@example.com"), "Unknown");
    }

    #[test]
    fn normalizers_match_server_allowlist() {
        assert_eq!(normalize_offered_codecs(&["ldac", "unknown", "aac", "ldac"]), vec!["aac", "ldac"]);
        assert_eq!(normalize_codec_key("aptX Adaptive").as_deref(), Some("aptxad"));
        assert_eq!(normalize_codec_key("LC3 LL").as_deref(), Some("lc3_ll"));
        assert_eq!(normalize_codec_key("mp3"), None);
        assert_eq!(normalize_bt_version(Some("5.3")), Some("5.3".into()));
        assert_eq!(normalize_bt_version(Some("5.3-beta")), None);
        assert_eq!(normalize_error_code(Some("Stream.Error_1")), Some("stream.error_1".into()));
        assert_eq!(normalize_error_code(Some("bad error")), None);
        assert_eq!(detect_channel("3.2.0"), "stable");
        assert_eq!(detect_channel("3.2.0-beta.1"), "beta");
        assert_eq!(detect_channel("3.2.0-alpha.1"), "alpha");
    }

    #[test]
    fn dedup_key_and_cache_roll_over_by_day() {
        let r = sample();
        assert_eq!(r.device_oui, "AC:8E:BD");
        assert_eq!(r.offered_codecs, vec!["aac", "ldac", "sbc"]);
        let k1 = dedup_key(&r, "2026-12-21");
        let k2 = dedup_key(&r, "2026-12-21");
        let k3 = dedup_key(&r, "2026-12-22");
        assert_eq!(k1, k2);
        assert_ne!(k1, k3);

        let dir = std::env::temp_dir().join(format!("kikulink-compat-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cache = CompatCache::load(&dir, "2026-12-21");
        assert!(!cache.contains("2026-12-21", &k1));
        cache.mark("2026-12-21", k1.clone());
        cache.save(&dir).unwrap();

        let same_day = CompatCache::load(&dir, "2026-12-21");
        assert!(same_day.contains("2026-12-21", &k1));
        let next_day = CompatCache::load(&dir, "2026-12-22");
        assert!(!next_day.contains("2026-12-22", &k1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn submit_refuses_plain_http() {
        let err = submit_report("http://example.invalid/submit", &sample()).unwrap_err();
        assert!(matches!(err, CompatError::InvalidUrl));
    }
}
