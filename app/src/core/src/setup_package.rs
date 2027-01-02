//! Another project's setup, fetched when the user asks for it (VB-CABLE,
//! usbip-win2): pinned by SHA-256, so a file its server replaced is refused
//! rather than run, kept in the download cache, and put into a folder of
//! its own to be started from. BlueCaster ships none of them.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// A file to fetch
pub(crate) struct Package {
    /// For the log
    pub name: &'static str,
    pub url: &'static str,
    /// Its name in the cache
    pub file: &'static str,
    pub sha256: &'static str,
    pub max_bytes: u64,
    pub timeout: Duration,
}

/// Why a package was not fetched
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    Download,
    /// The server has another file than the pinned one: not to be run
    Changed,
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// The package: from the download cache when it is the pinned one there (a
/// second try needs no download), else from its server
pub(crate) fn fetch(p: &Package) -> Result<Vec<u8>, Refused> {
    let name = p.name;
    let cache = bluecaster_core::firmware::cache_dir().join(p.file);
    if let Ok(data) = std::fs::read(&cache)
        && sha256_hex(&data) == p.sha256
    {
        tracing::debug!("{name}: package from the cache");
        return Ok(data);
    }
    let failed = |e: ureq::Error| {
        tracing::warn!("{name}: download failed: {e}");
        Refused::Download
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(p.timeout))
        .user_agent(concat!("BlueCaster/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let started = Instant::now();
    let mut response = agent.get(p.url).call().map_err(failed)?;
    let data = response.body_mut().with_config().limit(p.max_bytes).read_to_vec().map_err(failed)?;
    let hash = sha256_hex(&data);
    tracing::info!("{name}: package downloaded, {} bytes in {} ms", data.len(), started.elapsed().as_millis());
    if hash != p.sha256 {
        tracing::warn!("{name}: the package is not the expected one (SHA-256 {hash})");
        return Err(Refused::Changed);
    }
    if let Some(dir) = cache.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&cache, &data);
    Ok(data)
}

/// A new folder in `temp` under a name nobody can know beforehand. The
/// signed-in user's agent starts the setup from there, as an administrator:
/// from the service, no user can change what is in the folder.
pub(crate) fn new_folder(temp: &Path, prefix: &str, service: bool) -> std::io::Result<PathBuf> {
    let dir = temp.join(format!("{prefix}-{}", win_sys::pipe_peer::random_hex(16)?));
    if service {
        win_sys::acl::create_read_only_dir(&dir)?;
    } else {
        std::fs::create_dir(&dir)?;
    }
    Ok(dir)
}
