//! Async AutoEq catalog & profile fetcher with local disk cache under
//! `<user_config_dir>/autoeq/`.
//!
//! Fetches `INDEX.md` and `ParametricEQ.txt` directly from `jaakkopasanen/AutoEq`
//! on `ui-host`'s Tokio runtime so the GPUI window stays responsive and works
//! offline once cached.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::oneshot;

/// Official AutoEq `results/INDEX.md` endpoint (MIT-licensed repository).
pub const AUTOEQ_INDEX_URL: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/INDEX.md";
const AUTOEQ_RESULTS_PREFIX: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/";
const AUTOEQ_HOST: &str = "raw.githubusercontent.com";
const USER_AGENT: &str = concat!("kikulink-ui/", env!("CARGO_PKG_VERSION"));
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);
const INDEX_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const INDEX_MAX_BYTES: usize = 8 << 20;
const PROFILE_MAX_BYTES: usize = 256 << 10;

fn cache_dir() -> PathBuf {
    crate::logging::paths::user_config_dir().join("autoeq")
}

fn cache_key(rel_path: &str) -> String {
    let clean: String =
        rel_path.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).collect();
    if clean.is_empty() { "profile".into() } else { clean }
}

fn is_fresh_file(path: &Path, max_age: Duration) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if meta.len() == 0 {
        return false;
    }
    meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age < max_age)
}

fn read_cached_limited(path: &Path, max_bytes: usize) -> Option<String> {
    use std::io::Read as _;
    let f = std::fs::File::open(path).ok()?;
    if f.metadata().ok()?.len() > max_bytes as u64 {
        return None;
    }
    let mut buf = Vec::new();
    f.take((max_bytes + 1) as u64).read_to_end(&mut buf).ok()?;
    if buf.len() > max_bytes {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn build_client() -> Result<reqwest::Client, String> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    reqwest::Client::builder()
        .https_only(true)
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(8))
        .timeout(FETCH_TIMEOUT)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let same_host = attempt.url().scheme() == "https" && attempt.url().host_str() == Some(AUTOEQ_HOST);
            if !same_host {
                attempt.error("refusing off-host AutoEq redirect")
            } else if attempt.previous().len() >= 3 {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| e.to_string())
}

async fn get_text(url: &str, max_bytes: usize) -> Result<String, String> {
    let client = build_client()?;
    let mut resp = client.get(url).send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    if resp.content_length().is_some_and(|n| n > max_bytes as u64) {
        return Err("AutoEq response exceeded size limit".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err("AutoEq response exceeded size limit".into());
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).map_err(|_| "AutoEq response is not valid UTF-8".into())
}

async fn fetch_index_async(force_refresh: bool) -> Result<String, String> {
    let dir = cache_dir();
    let index_path = dir.join("INDEX.md");
    if !force_refresh
        && is_fresh_file(&index_path, INDEX_MAX_AGE)
        && let Some(cached) = read_cached_limited(&index_path, INDEX_MAX_BYTES)
        && cached.contains("](./")
    {
        return Ok(cached);
    }
    match get_text(AUTOEQ_INDEX_URL, INDEX_MAX_BYTES).await {
        Ok(text) => {
            if !text.contains("](./") {
                return Err("unexpected AutoEq index format".into());
            }
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(&index_path, &text);
            Ok(text)
        }
        Err(err) => {
            // Fall back to stale cached index when offline.
            if let Some(cached) = read_cached_limited(&index_path, INDEX_MAX_BYTES)
                && cached.contains("](./")
            {
                return Ok(cached);
            }
            Err(err)
        }
    }
}

fn is_allowed_profile_url(url: &str) -> bool {
    if !url.starts_with(AUTOEQ_RESULTS_PREFIX) || url.contains("..") || url.contains('\\') {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    if lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(url) else { return false };
    parsed.scheme() == "https"
        && parsed.host_str() == Some(AUTOEQ_HOST)
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && parsed.path().starts_with("/jaakkopasanen/AutoEq/master/results/")
}

async fn fetch_profile_async(rel_path: String, url: String) -> Result<String, String> {
    if !is_allowed_profile_url(&url) {
        return Err("invalid AutoEq profile URL".into());
    }
    let dir = cache_dir().join("profiles");
    let path = dir.join(format!("{}.txt", cache_key(&rel_path)));
    if let Some(cached) = read_cached_limited(&path, PROFILE_MAX_BYTES)
        && !cached.trim().is_empty()
    {
        return Ok(cached);
    }
    let text = get_text(&url, PROFILE_MAX_BYTES).await?;
    if !text.contains("Filter") {
        return Err("downloaded AutoEq file contains no filters".into());
    }
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&path, &text);
    Ok(text)
}

/// Fetches (or loads from local cache) the AutoEq `results/INDEX.md` markdown.
pub fn fetch_index(force_refresh: bool) -> oneshot::Receiver<Result<String, String>> {
    let (tx, rx) = oneshot::channel();
    crate::connection::runtime_handle().spawn(async move {
        let _ = tx.send(fetch_index_async(force_refresh).await);
    });
    rx
}

/// Fetches (or loads from local cache) an AutoEq `ParametricEQ.txt` file.
pub fn fetch_profile(rel_path: String, url: String) -> oneshot::Receiver<Result<String, String>> {
    let (tx, rx) = oneshot::channel();
    crate::connection::runtime_handle().spawn(async move {
        let _ = tx.send(fetch_profile_async(rel_path, url).await);
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_url_validation_and_cache_key_are_safe() {
        assert!(is_allowed_profile_url(
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/oratory1990/over-ear/1MORE%20SonoFlow/1MORE%20SonoFlow%20ParametricEQ.txt"
        ));
        assert!(!is_allowed_profile_url("https://example.com/ParametricEQ.txt"));
        assert!(!is_allowed_profile_url(
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/../secret"
        ));
        assert_eq!(cache_key("oratory1990/over-ear/Sony WH-1000XM5"), "oratory1990_over-ear_Sony_WH-1000XM5");
    }
}
