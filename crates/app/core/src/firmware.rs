//! Realtek firmware download: the files of a chip in the table, fetched from
//! linux-firmware (kernel.org) when the user asks for them (issue #81).
//!
//! KikuLink does not ship or mirror the files: they are proprietary Realtek
//! binaries, redistributable under the terms in linux-firmware's WHENCE. The
//! user's PC fetches them from kernel.org itself, at a pinned linux-firmware
//! commit, and each file is checked against its SHA-256 before it is saved.
//!
//! linux-firmware names some files differently from BTstack (rtl8822b_fw.bin
//! for BTstack's rtl8822bu_fw.bin) and has no config file for most chips.
//! The files are saved under BTstack's names; a chip without a config file
//! gets an empty one, which BTstack takes as "use the efuse settings" (as it
//! does a missing one, but the firmware check wants the file there).
//! KikuLink's own stack does not start the RTL8723D without a config file:
//! it gets the RTL8821C's, which fits both.
//!
//! Blocking (ureq with rustls; the system proxy, as update.rs): call from a
//! worker thread.

use std::path::{Path, PathBuf};
use std::time::Duration;

use bt_chips::chips;
use sha2::{Digest, Sha256};

/// The linux-firmware commit the files and hashes are from
pub const LINUX_FIRMWARE_COMMIT: &str = "2f74cccbce855de867b985cb4add48390570ab9d";
const PLAIN: &str = "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/rtl_bt";
/// The firmware files are 40-200 kB
const MAX_FILE: u64 = 1 << 20;
const TIMEOUT: Duration = Duration::from_secs(30);

/// A file in linux-firmware's rtl_bt/
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Source {
    name: &'static str,
    sha256: &'static str,
}

/// Where a chip's files come from
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChipSource {
    /// Its PID in the chip table (bt_chips::chips::REALTEK_CHIPS)
    pid: u16,
    firmware: Source,
    /// None: linux-firmware has none, an empty file is saved
    config: Option<Source>,
}

const fn src(name: &'static str, sha256: &'static str) -> Source {
    Source { name, sha256 }
}

/// Every chip of the table but Custom (linux-firmware 2f74ccc)
const SOURCES: &[ChipSource] = &[
    ChipSource {
        pid: 0x8771, // RTL8761BU
        firmware: src("rtl8761bu_fw.bin", "1d7a9597349ad89344fa16c1913d3e39e9a12e966e417ca16871bc79bbe59edb"),
        config: Some(src("rtl8761bu_config.bin", "6c28a3f07c6a30ed208c4b64862a23f02b7d93543ea980edd24df16bab45095f")),
    },
    ChipSource {
        pid: 0xB82C, // RTL8822BU
        firmware: src("rtl8822b_fw.bin", "eecef2c3b2ff03c3a41292a93a25eca6f4ec38eb4a7491a3651b530be89a04fc"),
        config: Some(src("rtl8822b_config.bin", "ea082136d5285655372e3805cd50d961bd7d42085c6fc1058a115a7e844df9c1")),
    },
    ChipSource {
        pid: 0xC821, // RTL8821CU
        firmware: src("rtl8821c_fw.bin", "dfe7ef772d078ec09490c02190a32fcd40b3eaf3b040049d8930eb80e6d5743c"),
        config: Some(src("rtl8821c_config.bin", "292717b0610ce920f66b734c299d349ea59a4c4400044078d8fc65625f17e382")),
    },
    ChipSource {
        pid: 0xC82C, // RTL8822CU
        firmware: src("rtl8822cu_fw.bin", "bb8b1221b62749baebfa3e60271d6d90b1db5e3a480e3255be82c9fb58fe9577"),
        config: None,
    },
    ChipSource {
        pid: 0xD723, // RTL8723DU
        firmware: src("rtl8723d_fw.bin", "6b70723b2db9b658cd9535fe36f1494b4494699e1ad07920c9356f8bd90d9263"),
        config: None,
    },
    ChipSource {
        pid: 0xC852, // RTL8852AU
        firmware: src("rtl8852au_fw.bin", "fb52f72e986d4c96dbf7263650d3766abcbcf10c0a4f23a065ba2c388b19c125"),
        config: None,
    },
    ChipSource {
        pid: 0xB85B, // RTL8852BU
        firmware: src("rtl8852bu_fw.bin", "cab2be475f16080a8ac79f054f39b4bac1f95495b04a60a65d2986b9708f50fd"),
        config: None,
    },
    ChipSource {
        pid: 0xC85A, // RTL8852CU
        firmware: src("rtl8852cu_fw.bin", "9b8b27741a914c1cecc1ab9837194236890522101a57ba1898eb55f8d538dae0"),
        config: None,
    },
    ChipSource {
        pid: 0xB851, // RTL8851BU
        firmware: src("rtl8851bu_fw.bin", "7fcf88c00b2548a5ff157102a35722db5e4be655dab1ce8d9bddb6df85f88f24"),
        config: None,
    },
];

/// Whether `data` is one of the files of the download, by its SHA-256
pub fn is_download(data: &[u8]) -> bool {
    let hash: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
    SOURCES.iter().flat_map(|s| [Some(s.firmware), s.config]).flatten().any(|s| s.sha256 == hash)
}

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("no download for {0}")]
    Unknown(String),
    #[error("HTTP status {0}")]
    Status(u16),
    #[error("request failed: {0}")]
    Http(String),
    #[error("{0}: SHA-256 does not match")]
    Hash(&'static str),
    #[error("saving {0} failed: {1}")]
    Save(String, std::io::Error),
}

/// The RTL8723DU and the RTL8821CU in the chip table
const RTL8723DU: u16 = 0xD723;
const RTL8821CU: u16 = 0xC821;

/// The config file to fetch for a chip (`own_stack`: KikuLink's runs)
fn config_source(s: &ChipSource, own_stack: bool) -> Option<Source> {
    if own_stack && s.pid == RTL8723DU {
        return SOURCES.iter().find(|o| o.pid == RTL8821CU)?.config;
    }
    s.config
}

fn source_for(firmware_file: &str) -> Option<(&'static ChipSource, &'static chips::RealtekChip)> {
    SOURCES.iter().find_map(|s| {
        let chip = chips::realtek_chip(s.pid)?;
        firmware_file.eq_ignore_ascii_case(&format!("{}.bin", chip.fw_name)).then_some((s, chip))
    })
}

/// KikuLink can fetch the files of the chip whose firmware file this is
/// ("rtl8761bu_fw.bin", as AdapterInfo.firmware_files lists it)
pub fn available(firmware_file: &str) -> bool {
    source_for(firmware_file).is_some()
}

/// The page of a file at the pinned commit
fn url(name: &str) -> String {
    format!("{PLAIN}/{name}?id={LINUX_FIRMWARE_COMMIT}")
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Downloaded files are kept here and used again (checked by their SHA-256)
/// for a later download, also after a reinstall: kernel.org is asked once
/// per file and machine. Never removed by KikuLink; Windows' temp clean-up
/// may. In service mode the folder is in the service's protected data: other
/// accounts can make files in the temp folder a service gets.
pub fn cache_dir() -> PathBuf {
    cache_dir_of(crate::paths::service_data_dir())
}

fn cache_dir_of(service: Option<&Path>) -> PathBuf {
    match service {
        Some(data) => data.join("cache"),
        None => std::env::temp_dir().join("kikulink-cache"),
    }
}

/// The cache of 2.0.x (A2DPWB): read when a file is not in [`cache_dir`]
/// (a hit is copied there), never written or removed. None in service mode,
/// which 2.0.x did not have.
pub fn old_cache_dir() -> Option<PathBuf> {
    (!crate::paths::service_mode()).then(|| std::env::temp_dir().join(crate::compat::OLD_FIRMWARE_CACHE))
}

/// The file from the cache when its SHA-256 is the one expected
fn cached(cache: &Path, source: &Source) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let path = cache.join(source.name);
    if crate::os_hooks::os().is_reparse_point(&path).ok() == Some(true) {
        return None;
    }
    let f = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) => {
            tracing::debug!("firmware cache: {} not used: {e}", source.name);
            return None;
        }
    };
    if f.metadata().ok()?.len() > MAX_FILE {
        tracing::debug!("firmware cache: {} exceeds size cap, not used", path.display());
        return None;
    }
    let mut data = Vec::new();
    if f.take(MAX_FILE + 1).read_to_end(&mut data).is_err() || data.len() as u64 > MAX_FILE {
        return None;
    }
    let hash = sha256_hex(&data);
    if hash != source.sha256 {
        tracing::debug!(
            "firmware cache: {} ({} bytes) has SHA-256 {hash}, expected {}, not used",
            source.name,
            data.len(),
            source.sha256
        );
    }
    (hash == source.sha256).then_some(data)
}

/// A checked download into the cache (a failure only costs the next
/// download)
fn store(cache: &Path, source: &Source, data: &[u8]) {
    if let Err(e) = save(cache, source.name, data) {
        tracing::warn!("firmware cache: {e}");
    }
}

/// The file from `cache`, else from the old cache `old` (then also stored
/// in `cache`)
fn cached_or_old(cache: &Path, old: Option<&Path>, source: &Source) -> Option<Vec<u8>> {
    if let Some(data) = cached(cache, source) {
        tracing::info!("firmware: {} from the cache", source.name);
        return Some(data);
    }
    let data = cached(old?, source)?;
    tracing::info!("firmware: {} from the old cache", source.name);
    store(cache, source, &data);
    Some(data)
}

/// From the cache (or the old one), else downloaded (and then cached)
fn fetch_cached(
    agent: &ureq::Agent,
    cache: &Path,
    old: Option<&Path>,
    source: &Source,
) -> Result<Vec<u8>, DownloadError> {
    if let Some(data) = cached_or_old(cache, old, source) {
        return Ok(data);
    }
    let data = fetch(agent, source)?;
    store(cache, source, &data);
    Ok(data)
}

fn fetch(agent: &ureq::Agent, source: &Source) -> Result<Vec<u8>, DownloadError> {
    let started = std::time::Instant::now();
    tracing::debug!("firmware: GET {}", url(source.name));
    let mut response = agent.get(url(source.name)).call().map_err(|e| {
        tracing::debug!("firmware: {} request failed: {e}", source.name);
        match e {
            ureq::Error::StatusCode(code) => DownloadError::Status(code),
            e => DownloadError::Http(e.to_string()),
        }
    })?;
    tracing::debug!("firmware: {} status {}", source.name, response.status());
    let data = response
        .body_mut()
        .with_config()
        .limit(MAX_FILE)
        .read_to_vec()
        .map_err(|e| DownloadError::Http(e.to_string()))?;
    let hash = sha256_hex(&data);
    tracing::debug!(
        "firmware: {} {} bytes in {} ms, SHA-256 {hash} (expected {}, match {})",
        source.name,
        data.len(),
        started.elapsed().as_millis(),
        source.sha256,
        hash == source.sha256
    );
    if hash != source.sha256 {
        return Err(DownloadError::Hash(source.name));
    }
    Ok(data)
}

/// Writes through a temporary file, so a failed write leaves no half
/// file. The cache lives in the shared temp folder: a linked cache
/// folder is refused, and the temporary name is unguessable and
/// created exclusively, so nothing can be planted for the write (or
/// the rename) to follow
fn save(dir: &Path, name: &str, data: &[u8]) -> Result<(), DownloadError> {
    use std::io::Write as _;
    let fail = |e| DownloadError::Save(name.to_string(), e);
    let linked = |p: &Path| crate::os_hooks::os().is_reparse_point(p).ok() == Some(true);
    if linked(dir) {
        return Err(fail(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the firmware cache folder is a link",
        )));
    }
    std::fs::create_dir_all(dir).map_err(fail)?;
    let dst = dir.join(name);
    if linked(dir) || linked(&dst) {
        return Err(fail(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the firmware cache folder or target is a link",
        )));
    }
    let mut tmp = PathBuf::new();
    let mut file = None;
    for attempt in 0..16u32 {
        let nanos =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        tmp = dir.join(format!("{name}.download-{}-{nanos}-{attempt}", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => {
                file = Some(f);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(fail(e)),
        }
    }
    let Some(mut file) = file else {
        return Err(fail(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "no free temporary name for the cache write",
        )));
    };
    file.write_all(data).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        fail(e)
    })?;
    drop(file);
    std::fs::rename(&tmp, &dst).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        fail(e)
    })
}

/// Fetches the files of the chip whose firmware file this is into `dir`
/// (blocking): those missing or invalid there, a valid one is kept. Both
/// are fetched before either is saved. The names of the files saved.
pub fn download(dir: &Path, firmware_file: &str) -> Result<Vec<String>, DownloadError> {
    let (source, chip) = source_for(firmware_file).ok_or_else(|| DownloadError::Unknown(firmware_file.to_string()))?;
    let fw_name = format!("{}.bin", chip.fw_name);
    let cfg_name = format!("{}.bin", chip.cfg_name);
    let need_fw = chips::firmware_file_state(&dir.join(&fw_name)) != chips::FileState::Ok;
    let need_cfg = chips::config_file_state(&dir.join(&cfg_name)) != chips::FileState::Ok;
    let config = config_source(source, crate::stack::own_stack());
    tracing::debug!(
        "firmware download: {} into {}: {fw_name} needed {need_fw} (from {}), {cfg_name} needed {need_cfg} (from {:?})",
        chip.chip_name,
        dir.display(),
        source.firmware.name,
        config.map(|c| c.name)
    );

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(TIMEOUT))
        .user_agent(concat!("KikuLink/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let (cache, old) = (cache_dir(), old_cache_dir());
    let fw = if need_fw { Some(fetch_cached(&agent, &cache, old.as_deref(), &source.firmware)?) } else { None };
    let cfg = match (need_cfg, &config) {
        (false, _) => None,
        (true, Some(c)) => Some(fetch_cached(&agent, &cache, old.as_deref(), c)?),
        (true, None) => Some(Vec::new()),
    };

    let mut saved = Vec::new();
    for (name, data) in [(fw_name, fw), (cfg_name, cfg)] {
        if let Some(data) = data {
            save(dir, &name, &data)?;
            tracing::debug!("firmware download: saved {} ({} bytes)", dir.join(&name).display(), data.len());
            saved.push(name);
        }
    }
    tracing::info!(
        "firmware download for {}: saved {saved:?} (linux-firmware {LINUX_FIRMWARE_COMMIT:.7})",
        chip.chip_name
    );
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_downloads_content_counts_as_one() {
        assert!(!is_download(b""));
        assert!(!is_download(b"Realtech"));
        // Compared as lower-case hex
        for s in SOURCES.iter().flat_map(|s| [Some(s.firmware), s.config]).flatten() {
            assert!(s.sha256.len() == 64 && !s.sha256.contains(|c: char| c.is_ascii_uppercase()), "{}", s.name);
        }
    }

    #[test]
    fn the_cache_gives_back_only_files_with_the_expected_hash() {
        let cache = std::env::temp_dir().join(format!("kikulink-fwcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        // SHA-256 of "abc"
        let abc = src("abc.bin", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(cached(&cache, &abc), None);
        store(&cache, &abc, b"abc");
        assert_eq!(cached(&cache, &abc).as_deref(), Some(&b"abc"[..]));
        // A changed or damaged file is not used
        std::fs::write(cache.join("abc.bin"), b"abd").unwrap();
        assert_eq!(cached(&cache, &abc), None);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn the_old_cache_is_read_and_left_alone() {
        let base = std::env::temp_dir().join(format!("kikulink-fwcache-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (cache, old) = (base.join("new"), base.join("old"));
        let abc = src("abc.bin", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(cached_or_old(&cache, Some(&old), &abc), None);
        // A damaged file in the old cache is not used
        store(&old, &abc, b"abd");
        assert_eq!(cached_or_old(&cache, Some(&old), &abc), None);
        // A good one is, and copied to the new cache; the old file stays
        store(&old, &abc, b"abc");
        assert_eq!(cached_or_old(&cache, Some(&old), &abc).as_deref(), Some(&b"abc"[..]));
        assert_eq!(std::fs::read(cache.join("abc.bin")).unwrap(), b"abc");
        assert_eq!(std::fs::read(old.join("abc.bin")).unwrap(), b"abc");
        // The new cache comes first
        std::fs::write(old.join("abc.bin"), b"abd").unwrap();
        assert_eq!(cached_or_old(&cache, Some(&old), &abc).as_deref(), Some(&b"abc"[..]));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn cache_folders() {
        assert!(cache_dir().ends_with("kikulink-cache"));
        assert!(old_cache_dir().unwrap().ends_with("A2DPWB_cache"));
        // The service's: in its protected folder, in no place of its own
        // that the move or a bundle does not know
        let data = Path::new("data");
        assert_eq!(cache_dir_of(Some(data)), data.join("cache"));
        assert!(crate::service_data::classify("cache/rtl8761bu_fw.bin").is_some());
    }

    #[test]
    fn every_table_chip_but_custom_has_a_source() {
        for c in chips::REALTEK_CHIPS.iter().filter(|c| c.pid != chips::CUSTOM_CHIP_PID) {
            assert!(available(&format!("{}.bin", c.fw_name)), "{}", c.chip_name);
        }
        assert!(available("RTL8761BU_fw.bin"));
        assert!(!available("custom_fw.bin"));
        assert!(!available("rtl8761bu_config.bin"));
        assert!(!available("rtl8723bu_fw.bin"));
        for s in SOURCES {
            assert_eq!(s.firmware.sha256.len(), 64);
            assert!(s.firmware.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        }
    }

    #[test]
    fn a_chip_that_needs_a_config_file_gets_one() {
        let name = |pid, own| {
            let s = SOURCES.iter().find(|s| s.pid == pid).unwrap();
            config_source(s, own).map(|c| c.name)
        };
        assert_eq!((name(RTL8723DU, false), name(RTL8723DU, true)), (None, Some("rtl8821c_config.bin")));
        assert_eq!((name(0xC82C, true), name(0x8771, true)), (None, Some("rtl8761bu_config.bin")));
    }

    #[test]
    fn hashes_and_urls() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(
            url("rtl8822b_fw.bin"),
            "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/rtl_bt/rtl8822b_fw.bin?id=2f74cccbce855de867b985cb4add48390570ab9d"
        );
    }

    #[test]
    fn unknown_chip_fetches_nothing() {
        let dir = std::env::temp_dir().join("kikulink-fw-unknown");
        assert!(matches!(download(&dir, "custom_fw.bin"), Err(DownloadError::Unknown(_))));
        assert!(!dir.exists());
    }

    /// Valid files are kept: nothing to fetch, nothing saved
    #[test]
    fn present_files_are_kept() {
        let dir = std::env::temp_dir().join(format!("kikulink-fw-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut fw = b"Realtech".to_vec();
        fw.extend_from_slice(&[0, 0, 0, 0, 0x51, 0x04, 0xFD, 0x77]);
        std::fs::write(dir.join("rtl8852bu_fw.bin"), &fw).unwrap();
        std::fs::write(dir.join("rtl8852bu_config.bin"), b"").unwrap();
        assert_eq!(download(&dir, "rtl8852bu_fw.bin").unwrap(), Vec::<String>::new());
        assert_eq!(std::fs::read(dir.join("rtl8852bu_fw.bin")).unwrap(), fw);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Really asks kernel.org: `cargo test -p kikulink-core firmware -- --ignored`
    #[test]
    #[ignore = "network"]
    fn downloads_every_chip() {
        let dir = std::env::temp_dir().join(format!("kikulink-fw-net-{}", std::process::id()));
        for s in SOURCES {
            let chip = chips::realtek_chip(s.pid).unwrap();
            let fw = format!("{}.bin", chip.fw_name);
            let saved = download(&dir, &fw).unwrap();
            assert_eq!(saved.len(), 2, "{saved:?}");
            assert!(chips::firmware_check(&dir, s.pid, "").unwrap().present, "{}", chip.chip_name);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
