//! Files that a signed catalog vouches for: what a driver package installs
//! (firmware files too) is listed in its catalog by hash, and Windows keeps
//! the catalogs of the installed packages where only administrators can add
//! one. A file is trusted by its content here, wherever it is and whoever
//! can write to it.
//!
//! The content is read into memory once, and the hash is of those very
//! bytes: a handle that denies writes would not be enough, as a program can
//! still change a file it mapped before.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::sync::Mutex;

use windows::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError, HWND, WIN32_ERROR};
use windows::Win32::Security::Cryptography::Catalog::{
    CATALOG_INFO, CryptCATAdminAcquireContext2, CryptCATAdminEnumCatalogFromHash, CryptCATAdminReleaseCatalogContext,
    CryptCATAdminReleaseContext, CryptCATCatalogInfoFromContext,
};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_SHA1_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptHash,
};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_CATALOG_INFO, WINTRUST_DATA, WINTRUST_DATA_0, WTD_CHOICE_CATALOG,
    WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    WinVerifyTrust,
};
use windows::core::{GUID, PCWSTR, w};

/// The catalogs of driver packages and of Windows itself
/// (DRIVER_ACTION_VERIFY)
const DRIVER_CATALOGS: GUID = GUID::from_u128(0xf750e6c3_38ee_11d1_85e5_00c04fc295ee);

/// The largest file read (Intel's and MediaTek's drivers are a few MB)
const MAX_FILE: u64 = 64 << 20;

/// SHA-256 of contents found in a catalog: the screens ask often
static VOUCHED: Mutex<Option<HashSet<Vec<u8>>>> = Mutex::new(None);

/// [`read`] and [`signed`] together
pub fn read_signed(path: &Path) -> io::Result<Option<Vec<u8>>> {
    signed(&read(path)?)
}

/// The content of the file at `path`; the error `FileTooLarge` if it is too
/// large for any file of a driver that is read here. Users can put files of
/// any size where drivers have theirs.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > MAX_FILE {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    // It may have grown since
    let mut data = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_FILE {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(data)
}

/// What a file with the content `data` is used as, when a catalog that
/// Windows trusts lists it; None for one that none lists. A program (PE) is
/// returned without its own signature, which no hash covers. It has to be
/// the end of the file, and a file that only begins as a program does is
/// refused. An error: the catalogs could not be asked, which says nothing
/// about the file.
pub fn signed(data: &[u8]) -> io::Result<Option<Vec<u8>>> {
    if !is_signed(data)? {
        return Ok(None);
    }
    let mut data = data.to_vec();
    if let Kind::Program(pe) = Kind::of(&data) {
        data.truncate(pe.end);
        data[pe.checksum..pe.checksum + 4].fill(0);
        data[pe.directory..pe.directory + 8].fill(0);
    }
    Ok(Some(data))
}

/// Whether a trusted catalog lists `data`
fn is_signed(data: &[u8]) -> io::Result<bool> {
    let whole = hash(BCRYPT_SHA256_ALG_HANDLE, data)?;
    let known = |v: &Option<HashSet<Vec<u8>>>| v.as_ref().is_some_and(|v| v.contains(&whole));
    if known(&VOUCHED.lock().unwrap_or_else(|e| e.into_inner())) {
        return Ok(true);
    }
    let Some(covered) = covered(data) else { return Ok(false) };
    // Older packages have SHA-1 catalogs only
    for (name, alg) in [(w!("SHA256"), BCRYPT_SHA256_ALG_HANDLE), (w!("SHA1"), BCRYPT_SHA1_ALG_HANDLE)] {
        if in_catalog(name, &hash(alg, &covered)?)? {
            let mut v = VOUCHED.lock().unwrap_or_else(|e| e.into_inner());
            v.get_or_insert_default().insert(whole);
            return Ok(true);
        }
    }
    Ok(false)
}

/// The parts of a program that its hash leaves out
struct Pe {
    checksum: usize,
    /// The entry of the signature in the data directories
    directory: usize,
    /// Where the signature begins, else the end of the file
    end: usize,
}

/// What a file is, for its hash
enum Kind {
    Program(Pe),
    /// Hashed as a whole
    Other,
    /// Begins as a program does, but is not one whose hash covers all that
    /// is read from it
    Broken,
}

impl Kind {
    fn of(data: &[u8]) -> Kind {
        if !data.starts_with(b"MZ") {
            return Kind::Other;
        }
        Pe::of(data).map_or(Kind::Broken, Kind::Program)
    }
}

impl Pe {
    fn of(data: &[u8]) -> Option<Pe> {
        let u16_at = |at: usize| Some(u16::from_le_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?));
        let u32_at = |at: usize| Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize);
        let pe = u32_at(0x3C)?;
        if data.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
            return None;
        }
        let optional = pe + 24;
        let directories = match u16_at(optional)? {
            0x10B => optional + 96,
            0x20B => optional + 112,
            _ => return None,
        };
        // The fifth data directory
        let directory = directories + 4 * 8;
        let end = match (u32_at(directory)?, u32_at(directory + 4)?) {
            (0, 0) => data.len(),
            // The hash does not cover the entry, so anyone can change it. A
            // signature is the end of the file: nothing else can be passed
            // off as one.
            (at, size) if size > 0 && at.checked_add(size)? == data.len() => at,
            _ => return None,
        };
        (directory + 8 <= end).then_some(Pe { checksum: optional + 64, directory, end })
    }
}

/// What the hash in a catalog is of: the whole file, or a program without
/// its checksum and signature. None: [`Kind::Broken`]
fn covered(data: &[u8]) -> Option<std::borrow::Cow<'_, [u8]>> {
    let pe = match Kind::of(data) {
        Kind::Program(pe) => pe,
        Kind::Other => return Some(data.into()),
        Kind::Broken => return None,
    };
    let mut out = Vec::with_capacity(data.len() + 8);
    out.extend_from_slice(&data[..pe.checksum]);
    out.extend_from_slice(&data[pe.checksum + 4..pe.directory]);
    out.extend_from_slice(&data[pe.directory + 8..pe.end]);
    // Filled up to a multiple of 8, as for signing
    out.resize(out.len() + data.len().next_multiple_of(8) - data.len(), 0);
    Some(out.into())
}

fn hash(alg: BCRYPT_ALG_HANDLE, data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = vec![0u8; if alg == BCRYPT_SHA1_ALG_HANDLE { 20 } else { 32 }];
    // SAFETY: a pseudo handle; the buffers and their lengths. The output has
    // the algorithm's size.
    unsafe { BCryptHash(alg, None, data, &mut out) }.ok().map_err(io::Error::other)?;
    Ok(out)
}

/// The catalogs of drivers, closed when dropped
struct Admin(isize);

impl Drop for Admin {
    fn drop(&mut self) {
        // SAFETY: the context opened by in_catalog, closed once
        unsafe {
            let _ = CryptCATAdminReleaseContext(self.0, 0);
        }
    }
}

/// Whether a catalog whose signature Windows trusts holds `hash`. An error
/// is no answer: the Cryptographic Services may not run yet.
fn in_catalog(algorithm: PCWSTR, hash: &[u8]) -> io::Result<bool> {
    let mut admin = 0isize;
    // SAFETY: the out pointer, the GUID and the constant string live for the
    // call
    unsafe { CryptCATAdminAcquireContext2(&mut admin, Some(&DRIVER_CATALOGS), algorithm, None, None) }
        .map_err(io::Error::other)?;
    let admin = Admin(admin);
    let mut catalog = 0isize;
    let mut unknown = None;
    loop {
        let mut previous = catalog;
        // SAFETY: an open context and the hash; `previous` is the last
        // catalog context (closed by the call) or 0
        catalog = unsafe { CryptCATAdminEnumCatalogFromHash(admin.0, hash, None, Some(&mut previous)) };
        if catalog == 0 {
            // SAFETY: the last error of the call just made
            no_more(unsafe { GetLastError() })?;
            return unknown.map_or(Ok(false), Err);
        }
        let mut info = CATALOG_INFO { cbStruct: size_of::<CATALOG_INFO>() as u32, ..Default::default() };
        // SAFETY: the catalog context just returned; the structure has its size
        let named = unsafe { CryptCATCatalogInfoFromContext(catalog, &mut info, 0) }.map_err(io::Error::other);
        let vouches = named.and_then(|()| verify(&admin, &info, hash)).unwrap_or_else(|e| {
            unknown = Some(e);
            false
        });
        if vouches {
            // SAFETY: the catalog context, not used after this
            unsafe {
                let _ = CryptCATAdminReleaseCatalogContext(admin.0, catalog, 0);
            }
            return Ok(true);
        }
    }
}

/// What the end of the list of catalogs means: that no other one has the
/// hash, or that they could not be asked
fn no_more(e: WIN32_ERROR) -> io::Result<()> {
    if e == ERROR_NOT_FOUND { Ok(()) } else { Err(io::Error::from_raw_os_error(e.0 as i32)) }
}

/// Windows' answer about a signature. Only what says that it is not valid
/// or not trusted is a no.
fn trusted(status: i32) -> io::Result<bool> {
    const TRUST_E_BAD_DIGEST: u32 = 0x8009_6010;
    // TRUST_E_* and CERT_E_*
    const FACILITY_CERT: u32 = 0x800B;
    // Could not be checked, though of that group
    const TRUST_E_PROVIDER_UNKNOWN: u32 = 0x800B_0001;
    match status as u32 {
        0 => Ok(true),
        TRUST_E_BAD_DIGEST => Ok(false),
        s if s >> 16 == FACILITY_CERT && s != TRUST_E_PROVIDER_UNKNOWN => Ok(false),
        _ => Err(io::Error::from_raw_os_error(status)),
    }
}

/// Whether the catalog's signature is valid and trusted, and covers `hash`
fn verify(admin: &Admin, catalog: &CATALOG_INFO, hash: &[u8]) -> io::Result<bool> {
    let tag: Vec<u16> = hash.iter().flat_map(|b| format!("{b:02X}").into_bytes()).map(u16::from).chain([0]).collect();
    let mut hash = hash.to_vec();
    let mut info = WINTRUST_CATALOG_INFO {
        cbStruct: size_of::<WINTRUST_CATALOG_INFO>() as u32,
        pcwszCatalogFilePath: PCWSTR(catalog.wszCatalogFile.as_ptr()),
        pcwszMemberTag: PCWSTR(tag.as_ptr()),
        // The hash is given: no file is read
        pcwszMemberFilePath: PCWSTR::null(),
        pbCalculatedFileHash: hash.as_mut_ptr(),
        cbCalculatedFileHash: hash.len() as u32,
        hCatAdmin: admin.0,
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_CATALOG,
        Anonymous: WINTRUST_DATA_0 { pCatalog: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_REVOCATION_CHECK_NONE,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: `data`, `info` and what they point to live for both calls; no
    // window (no UI). The second closes the state the first opened.
    let result = unsafe {
        let result = WinVerifyTrust(HWND(-1isize as *mut _), &mut action, (&raw mut data).cast());
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(HWND(-1isize as *mut _), &mut action, (&raw mut data).cast());
        result
    };
    trusted(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Files of this PC's driver store: some programs, some others
    fn store_files() -> Vec<PathBuf> {
        let store = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\DriverStore\FileRepository");
        let mut packages: Vec<PathBuf> = std::fs::read_dir(store).unwrap().flatten().map(|e| e.path()).collect();
        packages.sort();
        let (mut programs, mut others) = (Vec::new(), Vec::new());
        for file in packages.iter().filter_map(|p| std::fs::read_dir(p).ok()).flatten().flatten().map(|e| e.path()) {
            let len = std::fs::metadata(&file).map_or(0, |m| if m.is_file() { m.len() } else { 0 });
            // Some files have one byte or none
            if !(1024..4 << 20).contains(&len) {
                continue;
            }
            match file.extension().and_then(|e| e.to_str()) {
                Some("sys" | "dll") => programs.push(file),
                Some("inf" | "bin" | "dat") => others.push(file),
                _ => {}
            }
        }
        let spread = |v: Vec<PathBuf>| {
            let step = (v.len() / 25).max(1);
            v.into_iter().step_by(step)
        };
        spread(programs).chain(spread(others)).collect()
    }

    /// The hash of the bytes in memory is the one Windows makes of the file
    #[test]
    fn the_hash_is_windows_own() {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Security::Cryptography::Catalog::CryptCATAdminCalcHashFromFileHandle2;
        let mut admin = 0isize;
        // SAFETY: as in in_catalog
        unsafe { CryptCATAdminAcquireContext2(&mut admin, Some(&DRIVER_CATALOGS), w!("SHA256"), None, None) }.unwrap();
        let admin = Admin(admin);
        let files = store_files();
        assert!(files.len() > 10);
        for f in files {
            let file = std::fs::File::open(&f).unwrap();
            let mut theirs = [0u8; 32];
            let mut len = 32u32;
            // SAFETY: an open file; the buffer holds `len` bytes
            unsafe {
                CryptCATAdminCalcHashFromFileHandle2(
                    admin.0,
                    HANDLE(file.as_raw_handle()),
                    &mut len,
                    Some(theirs.as_mut_ptr()),
                    None,
                )
            }
            .unwrap();
            let data = std::fs::read(&f).unwrap();
            let covered = covered(&data).unwrap_or_else(|| panic!("{}", f.display()));
            let ours = hash(BCRYPT_SHA256_ALG_HANDLE, &covered).unwrap();
            assert_eq!(ours, theirs, "{}", f.display());
        }
    }

    #[test]
    fn a_drivers_files_are_signed_and_changed_ones_are_not() {
        let dir = std::env::temp_dir().join(format!("bc-catalog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files = store_files();
        let mut signed = [0, 0];
        for (i, f) in files.iter().enumerate() {
            let data = std::fs::read(f).unwrap();
            let Some(read) = read_signed(f).unwrap() else { continue };
            let program = matches!(Kind::of(&data), Kind::Program(_));
            signed[usize::from(program)] += 1;
            assert!(program || read == data);
            // Another place does not matter, one byte does
            let copy = dir.join(format!("{i}.bin"));
            std::fs::write(&copy, &data).unwrap();
            assert_eq!(read_signed(&copy).unwrap().as_ref(), Some(&read));
            let mut changed = data.clone();
            changed[data.len() / 3] ^= 1;
            std::fs::write(&copy, &changed).unwrap();
            assert_eq!(read_signed(&copy).unwrap(), None, "{}", f.display());
            // What no hash covers is not handed on
            if let Kind::Program(pe) = Kind::of(&data)
                && data.len() > pe.end + 16
            {
                let mut changed = data.clone();
                changed[data.len() - 1] ^= 0xFF;
                changed[pe.checksum] ^= 0xFF;
                std::fs::write(&copy, &changed).unwrap();
                assert_eq!(read_signed(&copy).unwrap(), Some(read));
            }
        }
        println!("{} files: {} signed others, {} signed programs", files.len(), signed[0], signed[1]);
        assert!(signed[0] > 0 && signed[1] > 0, "{signed:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Whoever can make a file of many GB cannot have it read
    #[test]
    fn a_file_that_is_too_large_is_not_read() {
        let path = std::env::temp_dir().join(format!("bc-catalog-large-{}.bin", std::process::id()));
        std::fs::write(&path, "").unwrap();
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let sparse = std::os::windows::process::CommandExt::creation_flags(
            std::process::Command::new("fsutil").args(["sparse", "setflag"]).arg(&path),
            CREATE_NO_WINDOW,
        )
        .output()
        .unwrap();
        assert!(sparse.status.success());
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_len(8 << 30).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(read_signed(&path).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "{:?}", started.elapsed());
        file.set_len(MAX_FILE + 1).unwrap();
        assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
        file.set_len(5).unwrap();
        assert_eq!(read(&path).unwrap(), vec![0; 5]);
        drop(file);
        std::fs::remove_file(&path).unwrap();
    }

    /// The hash leaves out where the signature is: it cannot be used to
    /// leave out anything else, or to cut a genuine file short
    #[test]
    fn a_moved_signature_is_refused() {
        let file = std::env::temp_dir().join(format!("bc-catalog-moved-{}.bin", std::process::id()));
        let read = |data: &[u8]| {
            std::fs::write(&file, data).unwrap();
            read_signed(&file).unwrap()
        };
        let (mut signed, mut with_signature) = (0, 0);
        for f in store_files() {
            let data = std::fs::read(&f).unwrap();
            let Kind::Program(pe) = Kind::of(&data) else { continue };
            let Some(genuine) = read(&data) else { continue };
            signed += 1;
            with_signature += u32::from(pe.end < data.len());
            let entry = |data: &mut Vec<u8>, at: usize, size: usize| {
                data[pe.directory..pe.directory + 4].copy_from_slice(&(at as u32).to_le_bytes());
                data[pe.directory + 4..pe.directory + 8].copy_from_slice(&(size as u32).to_le_bytes());
            };
            // Eight bytes of someone else's, passed off as the signature
            for at in [pe.directory + 8, pe.end / 2] {
                let mut forged = data[..pe.end].to_vec();
                forged.splice(at..at, *b"SMUGGLED");
                entry(&mut forged, at, 8);
                assert_eq!(read(&forged), None, "{}", f.display());
            }
            // At the end they are a signature: read without them
            let mut other = [&data[..pe.end], b"SMUGGLED"].concat();
            entry(&mut other, pe.end, 8);
            assert_eq!(read(&other).as_ref(), Some(&genuine), "{}", f.display());
            // Something after the signature, or a place without a size
            other.push(0);
            assert_eq!(read(&other), None, "{}", f.display());
            let mut half = data.clone();
            entry(&mut half, pe.end, 0);
            assert_eq!(read(&half), None, "{}", f.display());
            // What is hashed, as a file of its own
            assert_eq!(read(&covered(&data).unwrap()), None, "{}", f.display());
            // The entry reaching out of the file
            entry(&mut half, usize::MAX >> 32, 8);
            assert_eq!(read(&half), None, "{}", f.display());
        }
        std::fs::remove_file(&file).unwrap();
        println!("{signed} programs, {with_signature} with a signature of their own");
        assert!(signed > 0);
        assert!(covered(b"MZ, and nothing else").is_none());
    }

    #[test]
    fn a_file_in_no_catalog_is_not_signed() {
        let file = std::env::temp_dir().join(format!("bc-catalog-none-{}.bin", std::process::id()));
        std::fs::write(&file, b"Realtech, but made by someone else").unwrap();
        assert_eq!(read_signed(&file).unwrap(), None);
        std::fs::remove_file(&file).unwrap();
        assert!(read_signed(&file).is_err());
        // Listed by nobody: no catalog verifies for it either
        assert!(!in_catalog(w!("SHA256"), &[7; 32]).unwrap());
    }

    /// A trusted catalog does not vouch for a hash it does not hold
    #[test]
    fn a_catalog_vouches_only_for_its_own() {
        let signed = |f: &PathBuf| {
            let h = hash(BCRYPT_SHA256_ALG_HANDLE, &covered(&std::fs::read(f).unwrap()).unwrap()).unwrap();
            let mut admin = 0isize;
            // SAFETY: as in in_catalog
            unsafe { CryptCATAdminAcquireContext2(&mut admin, Some(&DRIVER_CATALOGS), w!("SHA256"), None, None) }
                .unwrap();
            let admin = Admin(admin);
            // SAFETY: as in in_catalog, the first catalog only
            let catalog = unsafe { CryptCATAdminEnumCatalogFromHash(admin.0, &h, None, None) };
            if catalog == 0 {
                return None;
            }
            let mut info = CATALOG_INFO { cbStruct: size_of::<CATALOG_INFO>() as u32, ..Default::default() };
            // SAFETY: as in in_catalog
            unsafe {
                CryptCATCatalogInfoFromContext(catalog, &mut info, 0).unwrap();
                let _ = CryptCATAdminReleaseCatalogContext(admin.0, catalog, 0);
            }
            Some((admin, info, h))
        };
        let (admin, info, h) = store_files().iter().find_map(signed).expect("a SHA-256 catalog");
        assert!(verify(&admin, &info, &h).unwrap());
        let mut other = h.clone();
        other[0] ^= 1;
        assert!(!verify(&admin, &info, &other).unwrap());
    }

    /// A lookup that failed is not the answer "in no catalog"
    #[test]
    fn a_failed_lookup_is_an_error() {
        assert!(no_more(ERROR_NOT_FOUND).is_ok());
        // Access denied, the RPC server is unavailable, no service
        for code in [5, 1722, 1062] {
            assert_eq!(no_more(WIN32_ERROR(code)).unwrap_err().raw_os_error(), Some(code as i32));
        }
        // No algorithm makes such a hash
        assert!(in_catalog(w!("SHA256"), &[7; 5]).is_err());
        assert!(trusted(0).unwrap());
        // No signature, not trusted, another root, another content
        for status in [0x800B_0100u32, 0x800B_0004, 0x800B_0109, 0x8009_6010] {
            assert!(!trusted(status as i32).unwrap());
        }
        // The system could not check it, the catalog could not be read
        for status in [0x8009_6001u32, 0x8009_2003, 0x8007_06BA, 0x800B_0001] {
            assert!(trusted(status as i32).is_err());
        }
    }
}
