//! Update check: the newest release on Supabase Storage (`kikulink-releases`).
//!
//! Layout on the public bucket (`DEFAULT_UPDATE_BASE_URL`, overridable at build
//! time with `KIKULINK_UPDATE_BASE_URL`):
//!
//!   channels/stable.json   latest stable release
//!   channels/beta.json     latest beta (or newer stable) release, alphas excluded
//!   channels/alpha.json    latest release of any kind (developer mode)
//!   v<ver>/latest.json     Tauri-compatible updater manifest (x64 & arm64 + minisign)
//!   v<ver>/KikuLink-<ver>-<arch>-setup.exe
//!
//! If a pre-release channel file (`beta.json` / `alpha.json`) has not been
//! uploaded yet (HTTP 404 or Supabase's 400 not-found), the check falls back
//! cleanly to the next lower channel (`alpha` -> `beta` -> `stable`).
//!
//! Versions compare with semver precedence, so 2.0.0-beta.1 < 2.0.0-beta.10 <
//! 2.0.0-rc.1 < 2.0.0. An alpha is a version with an `alpha` identifier in its
//! pre-release part ([`is_alpha`]).
//!
//! Blocking (ureq with rustls; the system proxy as v1's WinHTTP): call from a
//! worker thread. The automatic check runs at most once a day
//! ([`automatic_check_due`] with Settings.last_update_check).

use std::cmp::Ordering;
use std::time::Duration;

use semver::Version;
use serde::Serialize;
use serde_json::Value;

use crate::settings::Settings;

/// Default Supabase Storage Public Bucket base URL for KikuLink releases.
/// Override at build time with `KIKULINK_UPDATE_BASE_URL` (e.g. a custom domain).
pub const DEFAULT_UPDATE_BASE_URL: &str =
    "https://nkmtfozqyohlzzrqjzwt.supabase.co/storage/v1/object/public/kikulink-releases";

/// Channel JSONs are ~1 kB; 1 MB leaves ample headroom
const MAX_RESPONSE: u64 = 1 << 20;
const TIMEOUT: Duration = Duration::from_secs(20);

/// Active update storage base URL without trailing slash
pub fn update_base_url() -> &'static str {
    match option_env!("KIKULINK_UPDATE_BASE_URL") {
        // HTTPS only: a plain-http base would fetch the (unsigned)
        // channel JSON without TLS
        Some(v) if v.trim().starts_with("https://") => v.trim().trim_end_matches('/'),
        _ => DEFAULT_UPDATE_BASE_URL,
    }
}

/// Which releases an update check offers
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Stable releases only (`channels/stable.json`)
    Stable,
    /// Pre-releases too, alphas excluded (`channels/beta.json`, fallback `stable.json`)
    Beta,
    /// Everything, alphas too (developer mode: `channels/alpha.json`, fallback `beta.json` -> `stable.json`)
    Alpha,
}

impl Channel {
    pub fn file_name(self) -> &'static str {
        match self {
            Channel::Stable => "stable.json",
            Channel::Beta => "beta.json",
            Channel::Alpha => "alpha.json",
        }
    }
}

/// A published release
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Release {
    /// e.g. "3.0.6" (the tag without its leading 'v')
    pub version: String,
    /// The tag as published, e.g. "v3.0.6"
    pub tag: String,
    /// Its human-readable release/download page
    pub url: String,
    pub prerelease: bool,
    /// Short release notes shown in the app; empty without
    pub notes: String,
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("HTTP status {0}")]
    Status(u16),
    #[error("request failed: {0}")]
    Http(String),
    #[error("unexpected response: {0}")]
    Response(String),
}

/// Parses a version leniently: a leading 'v'/'V', and a core of one or two
/// numbers ("1.2" = 1.2.0), as tags are sometimes written. Build metadata is
/// kept but does not count for comparisons ([`compare_versions`]).
pub fn parse_version(s: &str) -> Option<Version> {
    let s = s.trim();
    let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
    if let Ok(v) = Version::parse(s) {
        return Some(v);
    }
    // Pad a short core: "1.2-beta.1+x" -> "1.2.0-beta.1+x"
    let core_end = s.find(['-', '+']).unwrap_or(s.len());
    let (core, rest) = s.split_at(core_end);
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty()
        || parts.len() > 3
        || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let mut padded = parts.join(".");
    for _ in parts.len()..3 {
        padded.push_str(".0");
    }
    Version::parse(&format!("{padded}{rest}")).ok()
}

/// An alpha: an `alpha` identifier in the pre-release part
/// ("3.0.0-beta.2.alpha.1", "3.0.1-alpha.1")
pub fn is_alpha(version: &str) -> bool {
    parse_version(version).is_some_and(|v| v.pre.split('.').any(|i| i.eq_ignore_ascii_case("alpha")))
}

/// Semver precedence (build metadata ignored); a version that does not
/// parse ranks below every one that does
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    match (parse_version(a), parse_version(b)) {
        (Some(a), Some(b)) => a.cmp_precedence(&b),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

/// `candidate` is a newer version than `current`
pub fn is_newer(candidate: &str, current: &str) -> bool {
    parse_version(candidate).is_some() && compare_versions(candidate, current) == Ordering::Greater
}

fn trim_notes(text: &str) -> String {
    let notes = text.replace("\r\n", "\n");
    let notes = notes.trim();
    match notes.char_indices().nth(IN_APP_NOTES_MAX) {
        Some((cut, _)) => format!("{}…", notes[..cut].trim_end()),
        None => notes.to_string(),
    }
}

/// Parses a release entry. When the channel entry has no `url`, the object URL
/// is filled from `manifest_url` (never from GitHub).
fn release_of(j: &Value) -> Option<Release> {
    let raw_tag =
        j.get("tag").or_else(|| j.get("tag_name")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let raw_version = j.get("version").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());

    let (tag, version) = match (raw_tag, raw_version) {
        // Both present: they must agree ('v3.0.6' with '3.0.6'). A
        // channel entry pairing one version with another version's tag
        // would smuggle that other (signed) release onto this channel
        (Some(t), Some(v)) => {
            let clean_tag = t.strip_prefix(['v', 'V']).unwrap_or(t);
            let clean_ver = v.strip_prefix(['v', 'V']).unwrap_or(v);
            if clean_tag != clean_ver {
                return None;
            }
            (t.to_string(), clean_ver.to_string())
        }
        (Some(t), None) => (t.to_string(), t.strip_prefix(['v', 'V']).unwrap_or(t).to_string()),
        (None, Some(v)) => {
            let clean = v.strip_prefix(['v', 'V']).unwrap_or(v);
            (format!("v{clean}"), clean.to_string())
        }
        (None, None) => return None,
    };

    let parsed = parse_version(&version)?;
    let fallback_url = manifest_url(&tag);
    let url = j
        .get("manifest_url")
        .or_else(|| j.get("url"))
        .or_else(|| j.get("html_url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .filter(|u| u.strip_prefix(update_base_url()).is_some_and(|r| r.starts_with('/')) && !u.contains(".."))
        .unwrap_or(&fallback_url)
        .to_string();
    // Derived from the version itself, never from the JSON: a channel
    // file claiming `prerelease: false` for a beta must not reach a
    // stable user (the Edge Function writes the flag from its version
    // anyway, so ours agree by construction)
    let prerelease = !parsed.pre.is_empty();

    let notes = if let Some(n) = j.get("notes").and_then(Value::as_str) {
        if n.contains(IN_APP_NOTES_START) { in_app_notes(n) } else { trim_notes(n) }
    } else if let Some(b) = j.get("body").and_then(Value::as_str) {
        in_app_notes(b)
    } else {
        String::new()
    };

    Some(Release { version, tag, url, prerelease, notes })
}

/// Marks the part of a release's notes the app shows with its update
/// (issue #86: a few lines, the rest on the release page). HTML comments, so
/// the page shows the text as part of the notes.
pub const IN_APP_NOTES_START: &str = "<!-- in-app -->";
pub const IN_APP_NOTES_END: &str = "<!-- /in-app -->";
/// The longest notes shown in the app (characters); longer ones are cut
const IN_APP_NOTES_MAX: usize = 1000;

/// The part of a release body between [`IN_APP_NOTES_START`] and
/// [`IN_APP_NOTES_END`] (trimmed, CRLF as LF, cut at [`IN_APP_NOTES_MAX`]);
/// empty when the body has none
pub fn in_app_notes(body: &str) -> String {
    let Some((_, rest)) = body.split_once(IN_APP_NOTES_START) else { return String::new() };
    let notes = rest.split_once(IN_APP_NOTES_END).map_or(rest, |(n, _)| n);
    trim_notes(notes)
}

/// Channel JSON URL on Supabase Storage (`<base>/channels/<channel>.json`)
pub fn channel_url(channel: Channel) -> String {
    format!("{}/channels/{}", update_base_url(), channel.file_name())
}

/// The updater manifest of a release on Supabase Storage: every release
/// carries its own `<tag>/latest.json`, so channels stay cleanly separated
pub fn manifest_url(tag: &str) -> String {
    format!("{}/{tag}/latest.json", update_base_url())
}

/// Parses a single release entry from a Supabase channel JSON
/// (`channels/stable.json`, `beta.json`, `alpha.json`)
pub fn parse_channel(json: &str) -> Result<Release, UpdateError> {
    let j: Value = serde_json::from_str(json).map_err(|e| UpdateError::Response(format!("JSON: {e}")))?;
    release_of(&j).ok_or_else(|| UpdateError::Response("no valid version/tag".into()))
}

/// Parses an array of releases (highest version matching `alphas`, drafts skipped)
pub fn parse_list(json: &str, alphas: bool) -> Result<Release, UpdateError> {
    let j: Value = serde_json::from_str(json).map_err(|e| UpdateError::Response(format!("JSON: {e}")))?;
    let list = j.as_array().ok_or_else(|| UpdateError::Response("not a list".into()))?;
    list.iter()
        .filter(|r| !r.get("draft").and_then(Value::as_bool).unwrap_or(false))
        .filter_map(release_of)
        .filter(|r| alphas || !is_alpha(&r.version))
        .filter_map(|r| parse_version(&r.version).map(|v| (v, r)))
        .max_by(|(a, _), (b, _)| a.cmp_precedence(b))
        .map(|(_, r)| r)
        .ok_or_else(|| UpdateError::Response("no releases".into()))
}

fn get(url: &str) -> Result<String, UpdateError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .https_only(true)
        .max_redirects(5)
        .user_agent(concat!("KikuLink/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let started = std::time::Instant::now();
    tracing::debug!("update check: GET {url}");
    let mut response = agent.get(url).header("Accept", "application/json").call().map_err(|e| {
        tracing::debug!("update check: request failed after {} ms: {e}", started.elapsed().as_millis());
        match e {
            ureq::Error::StatusCode(code) => UpdateError::Status(code),
            e => UpdateError::Http(e.to_string()),
        }
    })?;
    tracing::debug!("update check: status {} in {} ms", response.status(), started.elapsed().as_millis());
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_string()
        .map_err(|e| UpdateError::Http(e.to_string()));
    tracing::debug!("update check: body {:?}", body.as_ref().map(String::len));
    body
}

/// Supabase Storage public object endpoints return HTTP 404 (or 400 with
/// `{"statusCode":"404","error":"not_found"}`) when a channel file has not
/// been published yet.
fn is_not_found(err: &UpdateError) -> bool {
    matches!(err, UpdateError::Status(400 | 404))
}

fn fetch_channel(channel: Channel) -> Result<Release, UpdateError> {
    let body = get(&channel_url(channel))?;
    parse_channel(&body)
}

/// The newest release of the channel (blocking); `None`: the channel offers
/// nothing to update to (a stable channel that points at a pre-release).
///
/// Falls back cleanly when a pre-release channel manifest does not exist yet
/// (`Alpha` -> `Beta` -> `Stable`; `Beta` -> `Stable`).
pub fn latest_release(channel: Channel) -> Result<Option<Release>, UpdateError> {
    let chain: &[Channel] = match channel {
        Channel::Stable => &[Channel::Stable],
        Channel::Beta => &[Channel::Beta, Channel::Stable],
        Channel::Alpha => &[Channel::Alpha, Channel::Beta, Channel::Stable],
    };
    let mut last_err = None;
    for &ch in chain {
        match fetch_channel(ch) {
            Ok(release) => {
                if channel == Channel::Beta && is_alpha(&release.version) {
                    tracing::debug!("update check: skipping alpha {} on beta channel", release.version);
                    continue;
                }
                if channel == Channel::Stable && release.prerelease {
                    // No update to offer, not a failed check
                    tracing::warn!(
                        "update check: the stable channel points to pre-release {}; no update offered",
                        release.version
                    );
                    return Ok(None);
                }
                return Ok(Some(release));
            }
            Err(e) if is_not_found(&e) => {
                tracing::debug!("update check: {} not published yet ({e}), trying fallback", ch.file_name());
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| UpdateError::Response("no releases".into())))
}

/// A release newer than `current_version`, if there is one (blocking)
pub fn check(current_version: &str, channel: Channel) -> Result<Option<Release>, UpdateError> {
    tracing::debug!("update check: running {current_version}, channel {channel:?}");
    let Some(latest) = latest_release(channel)? else { return Ok(None) };
    tracing::info!(
        "update check: latest {}{} (running {current_version})",
        latest.version,
        if latest.prerelease { " (pre-release)" } else { "" }
    );
    tracing::debug!(
        "update check: {} ({}) vs {current_version}: {:?}, newer {}",
        latest.tag,
        latest.url,
        compare_versions(&latest.version, current_version),
        is_newer(&latest.version, current_version)
    );
    Ok(is_newer(&latest.version, current_version).then_some(latest))
}

/// The running version (the workspace's)
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Today's local date, ISO ("2026-10-17"), as v1 kept it in
/// Settings.last_update_check
pub fn today() -> String {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format!("{:04}-{:02}-{:02}", now.year(), u8::from(now.month()), now.day())
}

/// The automatic check is on and has not run today. The caller then sets
/// `last_update_check = today` and saves before checking, so a failing
/// check is not retried at every start either (as v1).
pub fn automatic_check_due(settings: &Settings, today: &str) -> bool {
    settings.check_updates_on_startup && settings.last_update_check != today
}

#[cfg(test)]
mod tests {
    use super::*;
    use semver::BuildMetadata;

    #[test]
    fn version_order() {
        let ordered = [
            "0.9",
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "v1.0.0",
            "1.0.2",
            "1.1.0-beta.2",
            "1.1.0",
            "1.10.0",
            "2.0.0-alpha.1",
            "2.0.0-beta.1",
            "2.0.0-beta.10",
            "2.0.0",
        ];
        for w in ordered.windows(2) {
            assert_eq!(compare_versions(w[0], w[1]), Ordering::Less, "{} < {}", w[0], w[1]);
            assert_eq!(compare_versions(w[1], w[0]), Ordering::Greater, "{} > {}", w[1], w[0]);
        }
        assert_eq!(compare_versions("v1.1.0", "1.1.0"), Ordering::Equal);
        assert_eq!(compare_versions("1.1.0+abc", "1.1.0+def"), Ordering::Equal);
        assert_eq!(compare_versions("1.2", "1.2.0"), Ordering::Equal);
        assert_eq!(compare_versions("1", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("nightly", "0.0.1"), Ordering::Less);
        assert!(is_newer("2.0.0", "2.0.0-beta.1"));
        assert!(is_newer("v2.0.0-beta.2", "2.0.0-beta.1"));
        assert!(!is_newer("2.0.0-beta.1", "2.0.0"));
        assert!(!is_newer("2.0.0", "2.0.0"));
        assert!(!is_newer("garbage", "1.0.0"));
        assert!(parse_version("1.2.3.4").is_none());
        assert!(parse_version("1..2").is_none());
    }

    #[test]
    fn parses_supabase_channel_manifest_and_builds_urls() {
        let json = r#"{
            "version": "3.0.6",
            "tag": "v3.0.6",
            "manifest_url": "https://nkmtfozqyohlzzrqjzwt.supabase.co/storage/v1/object/public/kikulink-releases/v3.0.6/latest.json",
            "prerelease": false,
            "notes": "- Real-time Wireless Guard\r\n- Faster AFH switching"
        }"#;
        let r = parse_channel(json).unwrap();
        assert_eq!(
            r,
            Release {
                version: "3.0.6".into(),
                tag: "v3.0.6".into(),
                url: "https://nkmtfozqyohlzzrqjzwt.supabase.co/storage/v1/object/public/kikulink-releases/v3.0.6/latest.json".into(),
                prerelease: false,
                notes: "- Real-time Wireless Guard\n- Faster AFH switching".into(),
            }
        );
        assert_eq!(channel_url(Channel::Stable), format!("{}/channels/stable.json", update_base_url()));
        assert_eq!(channel_url(Channel::Beta), format!("{}/channels/beta.json", update_base_url()));
        assert_eq!(channel_url(Channel::Alpha), format!("{}/channels/alpha.json", update_base_url()));
        assert_eq!(manifest_url(&r.tag), format!("{}/v3.0.6/latest.json", update_base_url()));
        assert!(manifest_url(&r.tag).starts_with(DEFAULT_UPDATE_BASE_URL));
        // Version only (no tag, no url): tag derived as v<version>, url falls back to the S3 manifest
        let minimal = parse_channel(r#"{"version":"3.0.7"}"#).unwrap();
        assert_eq!(minimal.tag, "v3.0.7");
        assert_eq!(minimal.url, manifest_url(&minimal.tag));
        assert!(!minimal.prerelease);
        // Invalid payloads rejected
        assert!(parse_channel(r#"{"message":"Not Found"}"#).is_err());
        assert!(parse_channel(r#"{"tag":"not-a-version"}"#).is_err());
        assert!(parse_channel("<html>").is_err());
    }

    #[test]
    fn parses_list_with_prereleases() {
        let json = r#"[
            {"tag_name":"v2.0.0-beta.10","html_url":"u10","draft":false,"prerelease":true},
            {"tag_name":"v2.1.0","html_url":"draft","draft":true,"prerelease":false},
            {"tag_name":"v2.0.0-beta.2","html_url":"u2","draft":false,"prerelease":true},
            {"tag_name":"le-audio-preview","html_url":"x","draft":false,"prerelease":true},
            {"tag_name":"v1.1.0","html_url":"u110","draft":false,"prerelease":false}
        ]"#;
        let r = parse_list(json, false).unwrap();
        assert_eq!(
            (r.version.as_str(), r.url.as_str(), r.prerelease),
            (
                "2.0.0-beta.10",
                "https://nkmtfozqyohlzzrqjzwt.supabase.co/storage/v1/object/public/kikulink-releases/v2.0.0-beta.10/latest.json",
                true
            )
        );

        // The release outranks its pre-releases
        let json = r#"[{"tag_name":"v2.0.0-rc.1","prerelease":true},{"tag_name":"v2.0.0","prerelease":false}]"#;
        let r = parse_list(json, false).unwrap();
        assert_eq!((r.version.as_str(), r.prerelease), ("2.0.0", false));

        assert!(parse_list("[]", false).is_err());
        assert!(parse_list(r#"{"tag_name":"v1.0.0"}"#, false).is_err());
    }

    #[test]
    fn alphas_only_on_the_alpha_channel() {
        assert!(is_alpha("3.0.0-beta.2.alpha.1"));
        assert!(is_alpha("v3.0.1-alpha.1"));
        assert!(is_alpha("3.0.1-alpha"));
        assert!(!is_alpha("3.0.0-beta.2"));
        assert!(!is_alpha("3.0.0"));
        assert!(!is_alpha("3.0.0-alphabet.1"));
        assert!(!is_alpha("garbage"));
        // Between two betas, and before the next ones after a release
        assert!(is_newer("3.0.0-beta.2.alpha.1", "3.0.0-beta.2"));
        assert!(is_newer("3.0.0-beta.3", "3.0.0-beta.2.alpha.9"));
        assert!(is_newer("3.0.0-beta.2.alpha.10", "3.0.0-beta.2.alpha.9"));
        assert!(is_newer("3.0.1-alpha.1", "3.0.0"));
        assert!(is_newer("3.0.1-beta.1", "3.0.1-alpha.3"));

        let json = r#"[
            {"tag_name":"v3.0.0-beta.2.alpha.2","prerelease":true},
            {"tag_name":"v3.0.0-beta.2.alpha.1","prerelease":true},
            {"tag_name":"v3.0.0-beta.2","prerelease":true}
        ]"#;
        assert_eq!(parse_list(json, true).unwrap().version, "3.0.0-beta.2.alpha.2");
        assert_eq!(parse_list(json, false).unwrap().version, "3.0.0-beta.2");
        // Only alphas listed: nothing for the beta channel
        assert!(parse_list(r#"[{"tag_name":"v3.0.1-alpha.1","prerelease":true}]"#, false).is_err());
    }

    #[test]
    fn in_app_notes_are_the_marked_part() {
        let body = "Intro\r\n\r\n<!-- in-app -->\r\n- Faster scan\r\n- A toast when it connects\r\n<!-- /in-app -->\r\n\r\n## Changes\r\n- more";
        assert_eq!(in_app_notes(body), "- Faster scan\n- A toast when it connects");
        let r = parse_channel(&serde_json::json!({ "tag": "v2.0.3", "body": body }).to_string()).unwrap();
        assert_eq!(r.notes, "- Faster scan\n- A toast when it connects");
        // Also works if markers are inside `notes`
        let r2 = parse_channel(&serde_json::json!({ "tag": "v2.0.3", "notes": body }).to_string()).unwrap();
        assert_eq!(r2.notes, "- Faster scan\n- A toast when it connects");
        // None marked: no notes; no end: to the end of the body
        assert_eq!(in_app_notes("## Changes\n- a"), "");
        assert_eq!(in_app_notes("<!-- in-app -->\nonly this"), "only this");
        // Cut at 1000 characters
        let long = format!("{IN_APP_NOTES_START}{}{IN_APP_NOTES_END}", "é".repeat(1200));
        assert_eq!(in_app_notes(&long).chars().count(), 1001);
    }

    #[test]
    fn prerelease_flag_falls_back_to_the_version() {
        assert!(parse_channel(r#"{"tag":"v2.0.0-beta.1"}"#).unwrap().prerelease);
        assert!(!parse_channel(r#"{"tag":"v2.0.0"}"#).unwrap().prerelease);
    }

    #[test]
    fn prerelease_comes_from_the_version_never_the_json() {
        // A channel file claiming "not a prerelease" for a beta must
        // still read as one, or the stable channel would offer it
        let r = parse_channel(r#"{"version":"2.0.0-beta.1","tag":"v2.0.0-beta.1","prerelease":false}"#).unwrap();
        assert!(r.prerelease);
    }

    #[test]
    fn a_tag_that_disagrees_with_the_version_is_refused() {
        // The stable-smuggle: a stable version wearing a beta's tag
        assert!(parse_channel(r#"{"version":"3.0.7","tag":"v3.0.7-beta.1"}"#).is_err());
        assert!(parse_channel(r#"{"version":"3.0.7-beta.1","tag":"v3.0.7"}"#).is_err());
        assert!(parse_channel(r#"{"version":"3.0.7","tag":"v3.0.7"}"#).is_ok());
    }

    #[test]
    fn daily_check() {
        let mut s = Settings::default();
        let today = today();
        assert_eq!(today.len(), 10);
        assert_eq!(&today[4..5], "-");
        assert!(automatic_check_due(&s, &today));
        s.last_update_check = today.clone();
        assert!(!automatic_check_due(&s, &today));
        assert!(automatic_check_due(&s, "2099-01-01"));
        s.check_updates_on_startup = false;
        assert!(!automatic_check_due(&s, "2099-01-01"));
    }

    #[test]
    fn build_metadata_is_not_precedence() {
        let mut v = parse_version("1.0.0+1").unwrap();
        assert_ne!(v.build, BuildMetadata::EMPTY);
        v.build = BuildMetadata::EMPTY;
        assert_eq!(v, parse_version("1.0.0").unwrap());
    }
}
