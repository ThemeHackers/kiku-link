//! The service's data folder: created with a protected DACL that lets in
//! SYSTEM, the Administrators and the account the process runs as (the
//! service's own) and nobody else. Ordinary users get no access, not even
//! read: the folder holds pairing keys and the keyboard and mouse list,
//! and its logs can name devices. A user reaches the logs through the
//! core (a diagnostic bundle), not through the folder.
//!
//! The DACL is inherited by everything inside, and applied again to a
//! folder that exists already (its files included).
//!
//! Any user can create a folder in %ProgramData%, also this one, before the
//! service is there. So an existing folder counts only while its owner is one
//! of those accounts and nobody else may write to it. Anything else is moved
//! aside, never read ([`create_service_dir`]).

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetNamedSecurityInfoW,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorDacl,
    OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    PSID, SECURITY_ATTRIBUTES, UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows::Win32::Storage::FileSystem::CreateDirectoryW;
use windows::core::{BOOL, PCWSTR, PWSTR};

/// The folder's DACL as SDDL: protected (nothing inherited from above),
/// full access for SYSTEM, the Administrators and `own_sid`, inherited by
/// sub folders and files
pub fn service_dir_sddl(own_sid: &str) -> String {
    format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{own_sid})")
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

/// A security descriptor made from SDDL, freed on drop
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    fn from_sddl(sddl: &str) -> io::Result<Descriptor> {
        let text: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: text is NUL-terminated; sd receives a LocalAlloc'ed
        // descriptor that Drop frees.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(text.as_ptr()), SDDL_REVISION_1, &mut sd, None)
        }
        .map_err(io::Error::other)?;
        Ok(Descriptor(sd))
    }

    /// Its DACL (inside the descriptor)
    fn dacl(&self) -> io::Result<*mut ACL> {
        let (mut present, mut defaulted) = (BOOL::default(), BOOL::default());
        let mut dacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: self.0 is a valid descriptor; the out pointers are live.
        unsafe { GetSecurityDescriptorDacl(self.0, &mut present, &mut dacl, &mut defaulted) }
            .map_err(io::Error::other)?;
        if !present.as_bool() || dacl.is_null() {
            return Err(io::Error::other("the descriptor has no DACL"));
        }
        Ok(dacl)
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: allocated with LocalAlloc by the SDDL conversion or
            // GetNamedSecurityInfoW, freed once.
            unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
        }
    }
}

/// LocalSystem
pub const SYSTEM_SID: &str = "S-1-5-18";
/// The Administrators group
pub const ADMINISTRATORS_SID: &str = "S-1-5-32-544";

/// FILE_GENERIC_READ | FILE_GENERIC_EXECUTE, and the generic rights for them
const READ_RIGHTS: u32 = 0x0012_00A9 | 0x8000_0000 | 0x2000_0000;

/// An entry of a DACL
struct Ace {
    kind: u8,
    flags: u8,
    mask: u32,
    sid: String,
}

impl Ace {
    const ALLOWED: u8 = 0;
    const DENIED: u8 = 1;
    const INHERITED: u8 = 0x10;
}

/// Who owns a file or folder, and its DACL's entries (None: no DACL, open
/// to everyone)
struct Access {
    owner: String,
    aces: Option<Vec<Ace>>,
}

impl Access {
    /// Its owner is one of `trusted`, and nobody else has more than `rights`,
    /// not even in what will be made inside
    fn only(&self, trusted: &[&str], rights: u32) -> bool {
        let known = |sid: &str| trusted.contains(&sid);
        let harmless = |a: &Ace| match a.kind {
            Ace::DENIED => true,
            Ace::ALLOWED => known(&a.sid) || a.mask & !rights == 0,
            _ => false,
        };
        known(&self.owner) && self.aces.as_ref().is_some_and(|l| l.iter().all(harmless))
    }
}

fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: the callers pass a SID inside a descriptor that is alive; text
    // receives a LocalAlloc'ed string freed below.
    unsafe { ConvertSidToStringSidW(sid, &mut text) }.map_err(io::Error::other)?;
    // SAFETY: a NUL-terminated string from the call above.
    let s = unsafe { text.to_string() }.map_err(io::Error::other);
    // SAFETY: allocated by the conversion with LocalAlloc.
    unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    s
}

/// The owner and DACL of `path`
fn access(path: &Path) -> io::Result<Access> {
    let name = wide(path.as_os_str());
    let mut sd = Descriptor(PSECURITY_DESCRIPTOR::default());
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: name is NUL-terminated; owner and dacl point into sd, which
    // Descriptor's Drop frees at the end of this function.
    let r = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(name.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            &mut sd.0,
        )
    };
    if r != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(r.0 as i32));
    }
    let owner = sid_text(owner)?;
    if dacl.is_null() {
        return Ok(Access { owner, aces: None });
    }
    // SAFETY: a valid ACL inside sd.
    let count = unsafe { (*dacl).AceCount };
    let mut aces = Vec::new();
    for i in 0..u32::from(count) {
        let mut ace = std::ptr::null_mut();
        // SAFETY: dacl is valid and i below its count.
        unsafe { GetAce(dacl, i, &mut ace) }.map_err(io::Error::other)?;
        // SAFETY: every entry starts with its header.
        let header = unsafe { *ace.cast::<ACE_HEADER>() };
        let mut entry = Ace { kind: header.AceType, flags: header.AceFlags, mask: 0, sid: String::new() };
        if matches!(entry.kind, Ace::ALLOWED | Ace::DENIED) {
            let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
            // SAFETY: both kinds have the layout of ACCESS_ALLOWED_ACE: the
            // mask, then the SID from SidStart on.
            let (mask, sid) = unsafe { ((*ace).Mask, PSID((&raw mut (*ace).SidStart).cast())) };
            entry.mask = mask;
            entry.sid = sid_text(sid)?;
        }
        aces.push(entry);
    }
    Ok(Access { owner, aces: Some(aces) })
}

/// Sets the DACL of `sd` on `path` (inherited by its contents); `how`:
/// whether it is protected from the parent's
fn set_dacl(path: &Path, sd: &Descriptor, how: OBJECT_SECURITY_INFORMATION) -> io::Result<()> {
    let name = wide(path.as_os_str());
    let dacl = sd.dacl()?;
    // SAFETY: name is NUL-terminated; dacl points into sd, alive for the
    // call.
    let r = unsafe {
        SetNamedSecurityInfoW(
            PCWSTR(name.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | how,
            None,
            None,
            Some(dacl.cast_const()),
            None,
        )
    };
    if r != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(r.0 as i32));
    }
    Ok(())
}

/// What was in the service's data folder and could not be trusted
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MovedAside {
    /// The folder itself, with all it held
    pub folder: bool,
    /// Files and folders in it
    pub items: usize,
    /// Where they are now
    pub to: Vec<PathBuf>,
}

impl MovedAside {
    pub fn any(&self) -> bool {
        self.folder || self.items > 0
    }
}

/// Creates `dir` (its parents as usual) with [`service_dir_sddl`] for the
/// account this process runs as. An existing folder is used only when it is
/// that account's, SYSTEM's or the Administrators', and nobody else may write
/// to it: otherwise it is moved aside ("<name>.untrusted-<n>" beside it) and
/// made anew. The same goes for each file and folder in it. What stays gets
/// the DACL again. A link in its place is an error.
pub fn create_service_dir(dir: &Path) -> io::Result<MovedAside> {
    let own = crate::pipe::current_user_sid()?;
    prepare(dir, &own, &[SYSTEM_SID, ADMINISTRATORS_SID, &own])
}

/// [`create_service_dir`] for an administrator's program: `dir` as the
/// service will want it. The administrator's own account is not trusted, as
/// it also runs programs without administrator rights.
pub fn secure_service_dir(dir: &Path) -> io::Result<MovedAside> {
    prepare(dir, ADMINISTRATORS_SID, &[SYSTEM_SID, ADMINISTRATORS_SID])
}

fn prepare(dir: &Path, own: &str, trusted: &[&str]) -> io::Result<MovedAside> {
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let sd = Descriptor::from_sddl(&format!("O:{own}{}", service_dir_sddl(own)))?;
    let mut moved = MovedAside::default();
    // Again when somebody makes the folder in the moment it is gone
    for _ in 0..5 {
        if create_dir_with(dir, &sd)? {
            return Ok(moved);
        }
        let meta = match std::fs::symlink_metadata(dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            m => m?,
        };
        if crate::service_files::is_reparse_point(dir)? {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "the folder is a link"));
        }
        if !meta.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "a file is in the folder's place"));
        }
        if !is_trusted(dir, trusted)? {
            let to = aside_names(dir)
                .find(|p| std::fs::symlink_metadata(p).is_err_and(|e| e.kind() == io::ErrorKind::NotFound))
                .ok_or_else(|| io::Error::other("too many folders were moved aside"))?;
            std::fs::rename(dir, &to)?;
            moved.folder = true;
            moved.to.push(to);
            continue;
        }
        // Nobody else can change anything in it from here on
        let mut found = Contents::default();
        look_through(dir, trusted, &mut found)?;
        if !found.untrusted.is_empty() {
            moved.items = found.untrusted.len();
            moved.to.push(move_items(dir, &sd, &found.untrusted)?);
        }
        set_dacl(dir, &sd, PROTECTED_DACL_SECURITY_INFORMATION)?;
        let inherit = Descriptor::from_sddl("D:")?;
        for path in &found.own_dacl {
            set_dacl(path, &inherit, UNPROTECTED_DACL_SECURITY_INFORMATION)?;
        }
        return Ok(moved);
    }
    Err(io::Error::other("the folder comes back each time it is moved aside"))
}

/// Whether nobody but `trusted` owns or can change `path` itself. Not
/// readable for this process: not trusted.
fn is_trusted(path: &Path, trusted: &[&str]) -> io::Result<bool> {
    match access(path) {
        Ok(a) => Ok(a.only(trusted, READ_RIGHTS)),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(false),
        Err(e) => Err(e),
    }
}

/// The start of the names beside `dir` for what is moved aside, before a
/// number
fn aside_prefix(dir: &Path) -> String {
    format!("{}.untrusted-", dir.file_name().map(|n| n.to_string_lossy()).unwrap_or_default())
}

/// Names to move something of `dir` aside to: the first numbers, then ones
/// that nobody can have used up beforehand
fn aside_names(dir: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let random = || u64::from_str_radix(&crate::pipe_peer::random_hex(8).ok()?, 16).ok();
    let numbers = (1..100u64).chain((0..20).filter_map(move |_| random()));
    numbers.map(|n| dir.with_file_name(format!("{}{n}", aside_prefix(dir))))
}

/// What was ever moved aside from `dir` and is still beside it. Any user can
/// make something with such a name: it may not even be a folder. What
/// administrators or the system own comes first.
pub fn aside_of(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let prefix = aside_prefix(dir).to_lowercase();
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir.parent().unwrap_or(Path::new(".")))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let number = name.strip_prefix(&prefix).unwrap_or_default();
        if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
            found.push(entry.path());
        }
    }
    let admins = |p: &Path| access(p).is_ok_and(|a| [SYSTEM_SID, ADMINISTRATORS_SID].contains(&a.owner.as_str()));
    found.sort_by_cached_key(|p| (!admins(p), p.clone()));
    Ok(found)
}

/// Moves `items` of `dir` into a new folder beside it, with the DACL of
/// `sd`: which one
fn move_items(dir: &Path, sd: &Descriptor, items: &[PathBuf]) -> io::Result<PathBuf> {
    for to in aside_names(dir) {
        if !create_dir_with(&to, sd)? {
            continue;
        }
        for (i, item) in items.iter().enumerate() {
            let name = item.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            std::fs::rename(item, to.join(format!("{i}-{name}")))?;
        }
        return Ok(to);
    }
    Err(io::Error::other("too many folders were moved aside"))
}

/// What [`look_through`] found
#[derive(Default)]
struct Contents {
    /// Links, and what others own or can change (a folder with all it holds)
    untrusted: Vec<PathBuf>,
    /// The others with access rules of their own, a folder before what it
    /// holds
    own_dacl: Vec<PathBuf>,
}

fn look_through(dir: &Path, trusted: &[&str], found: &mut Contents) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if crate::service_files::is_reparse_point(&path)? || !is_trusted(&path, trusted)? {
            found.untrusted.push(path);
            continue;
        }
        let aces = access(&path)?.aces.unwrap_or_default();
        if aces.is_empty() || aces.iter().any(|a| a.flags & Ace::INHERITED == 0) {
            found.own_dacl.push(path.clone());
        }
        if path.is_dir() {
            look_through(&path, trusted, found)?;
        }
    }
    Ok(())
}

/// Refuses a `dir` that is itself a link (a junction planted ahead of
/// the service could otherwise aim the DACL below, and every service
/// write after it, at some other folder)
fn refuse_reparse(dir: &Path) -> io::Result<()> {
    match crate::service_files::is_reparse_point(dir) {
        Ok(true) => Err(io::Error::new(io::ErrorKind::PermissionDenied, "the folder is a link, refusing to follow it")),
        Ok(false) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Creates `dir` with the DACL of `sddl`, or sets it on an existing one
/// (inherited by its contents). A `dir` that is a link is refused, so
/// a junction planted at this path cannot redirect the DACL (and the
/// service's data) into its target
pub fn protect_dir(dir: &Path, sddl: &str) -> io::Result<()> {
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    refuse_reparse(dir)?;
    let sd = Descriptor::from_sddl(sddl)?;
    if !create_dir_with(dir, &sd)? && !dir.is_dir() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    // An existing folder (and its contents) get it too
    set_dacl(dir, &sd, PROTECTED_DACL_SECURITY_INFORMATION)
}

/// Creates the folder `dir`, which must not be there yet, for files that
/// other accounts run but cannot change: SYSTEM, the Administrators and this
/// process's account have full access, users read and execute. It is made
/// with these rules, and nothing that has the name already is taken over.
pub fn create_read_only_dir(dir: &Path) -> io::Result<()> {
    let own = crate::pipe::current_user_sid()?;
    let sd = Descriptor::from_sddl(&format!(
        "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{own})(A;OICI;0x1200a9;;;BU)"
    ))?;
    if create_dir_with(dir, &sd)? { Ok(()) } else { Err(io::Error::from(io::ErrorKind::AlreadyExists)) }
}

/// [`create_read_only_dir`] for files that no other user may read either:
/// only SYSTEM, the Administrators and this process's account have access.
/// Programs of that account at a lower integrity level (a browser's sandbox)
/// can neither read nor write.
pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    let own = crate::pipe::current_user_sid()?;
    let sd =
        Descriptor::from_sddl(&format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{own})S:(ML;OICI;NWNR;;;ME)"))?;
    if create_dir_with(dir, &sd)? { Ok(()) } else { Err(io::Error::from(io::ErrorKind::AlreadyExists)) }
}

/// Creates `dir` with the owner and DACL of `sd`; false: something has that
/// name already
fn create_dir_with(dir: &Path, sd: &Descriptor) -> io::Result<bool> {
    let path = wide(dir.as_os_str());
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0.0,
        bInheritHandle: false.into(),
    };
    // Made with the DACL: no moment in which it has the parent's
    // SAFETY: path is NUL-terminated; attrs and its descriptor live for the
    // call.
    match unsafe { CreateDirectoryW(PCWSTR(path.as_ptr()), Some(&attrs)) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => Ok(false),
        Err(e) => Err(io::Error::other(e)),
    }
}

/// The SID of the owner of a file or folder
pub fn owner_sid(path: &Path) -> io::Result<String> {
    access(path).map(|a| a.owner)
}

/// The DACL of a file or folder as SDDL ("D:P(A;OICI;FA;;;SY)...")
pub fn dacl_sddl(path: &Path) -> io::Result<String> {
    let name = wide(path.as_os_str());
    let mut sd = Descriptor(PSECURITY_DESCRIPTOR::default());
    // SAFETY: name is NUL-terminated; sd.0 receives a LocalAlloc'ed
    // descriptor that Descriptor's Drop frees.
    let r = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(name.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            &mut sd.0,
        )
    };
    if r != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(r.0 as i32));
    }
    let mut text = PWSTR::null();
    // SAFETY: sd.0 is a valid descriptor; text receives a LocalAlloc'ed
    // string freed below.
    unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd.0,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            None,
        )
    }
    .map_err(io::Error::other)?;
    // SAFETY: a NUL-terminated string from the call above.
    let s = unsafe { text.to_string() }.map_err(io::Error::other);
    // SAFETY: allocated by the conversion with LocalAlloc.
    unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ACEs of an SDDL DACL: "(A;OICI;FA;;;SY)" -> ["A;OICI;FA;;;SY"]
    fn aces(sddl: &str) -> Vec<String> {
        sddl.split('(').skip(1).map(|a| a.trim_end_matches(')').to_string()).collect()
    }

    /// The trustee of an ACE (its last field)
    fn trustee(ace: &str) -> &str {
        ace.rsplit(';').next().unwrap_or_default()
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("kikulink-acl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Runs `f` as this account at the low integrity level
    fn at_low_integrity<R>(f: impl FnOnce() -> R) -> R {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{
            CreateWellKnownSid, DuplicateTokenEx, ImpersonateLoggedOnUser, RevertToSelf, SID_AND_ATTRIBUTES,
            SecurityImpersonation, SetTokenInformation, TOKEN_ALL_ACCESS, TOKEN_MANDATORY_LABEL, TokenImpersonation,
            TokenIntegrityLevel, WinLowLabelSid,
        };
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        const SE_GROUP_INTEGRITY: u32 = 0x20;
        // SAFETY: handles opened here and closed at the end; the SID's buffer
        // is large enough for any and lives until the token has it. Only this
        // thread impersonates, and stops before the function returns.
        unsafe {
            let (mut own, mut low) = (HANDLE::default(), HANDLE::default());
            OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own).unwrap();
            DuplicateTokenEx(own, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenImpersonation, &mut low).unwrap();
            let mut sid = [0u32; 17];
            let mut len = size_of_val(&sid) as u32;
            let sid = PSID(sid.as_mut_ptr().cast());
            CreateWellKnownSid(WinLowLabelSid, None, Some(sid), &mut len).unwrap();
            let label =
                TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: sid, Attributes: SE_GROUP_INTEGRITY } };
            let size = size_of::<TOKEN_MANDATORY_LABEL>() as u32 + len;
            SetTokenInformation(low, TokenIntegrityLevel, (&raw const label).cast(), size).unwrap();
            ImpersonateLoggedOnUser(low).unwrap();
            let r = f();
            RevertToSelf().unwrap();
            let _ = (CloseHandle(own), CloseHandle(low));
            r
        }
    }

    #[test]
    fn a_sandboxed_program_has_no_access_to_a_private_folder() {
        let base = temp("low");
        std::fs::create_dir_all(&base).unwrap();
        let (private, plain) = (base.join("private"), base.join("plain"));
        create_private_dir(&private).unwrap();
        create_read_only_dir(&plain).unwrap();
        for d in [&private, &plain] {
            std::fs::write(d.join("result"), "x").unwrap();
        }
        let access = |d: &Path| {
            let file = d.join("result");
            let write = std::fs::File::options().append(true).open(&file).is_ok();
            (std::fs::read(&file).is_ok(), write, std::fs::write(d.join("new"), "").is_ok())
        };
        assert_eq!(at_low_integrity(|| access(&private)), (false, false, false));
        // It is the label that does it
        assert_eq!(at_low_integrity(|| access(&plain)), (true, false, false));
        assert_eq!(access(&private), (true, true, true));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_new_folder_is_for_system_administrators_and_its_account_only() {
        let base = temp("new");
        let dir = base.join("data");
        create_service_dir(&dir).unwrap();
        let sid = crate::pipe::current_user_sid().unwrap();
        let sddl = dacl_sddl(&dir).unwrap();
        assert!(sddl.starts_with("D:P"), "{sddl}");
        let list = aces(&sddl);
        assert_eq!(list.len(), 3, "{sddl}");
        let mut who: Vec<&str> = list.iter().map(|a| trustee(a)).collect();
        who.sort_unstable();
        // The built-in Administrator account (RID 500, the user of some
        // build machines) is written as "LA", not as its SID
        let own = if sid.ends_with("-500") { "LA" } else { sid.as_str() };
        let mut want = vec!["BA", "SY", own];
        want.sort_unstable();
        assert_eq!(who, want, "{sddl}");
        // Full access, inherited by folders and files, nothing denied
        assert!(list.iter().all(|a| a.starts_with("A;OICI;FA;")), "{sddl}");
        // Users, Everyone, Authenticated Users: nothing
        assert!(!list.iter().any(|a| ["BU", "WD", "AU", "IU"].contains(&trustee(a))), "{sddl}");
        // A file made inside inherits exactly that
        std::fs::write(dir.join("f.txt"), "x").unwrap();
        let file = dacl_sddl(&dir.join("f.txt")).unwrap();
        assert_eq!(aces_of_kind(&file, "ID"), 3, "{file}");
        assert_eq!(aces(&file).len(), 3, "{file}");
        let _ = std::fs::remove_dir_all(&base);
    }

    fn aces_of_kind(sddl: &str, flag: &str) -> usize {
        aces(sddl).iter().filter(|a| a.split(';').nth(1).is_some_and(|f| f.contains(flag))).count()
    }

    #[test]
    fn an_existing_folder_and_its_files_get_the_dacl() {
        let base = temp("existing");
        let dir = base.join("data");
        // Nothing of %TEMP%'s own rules, which may let others write
        create_service_dir(&base).unwrap();
        std::fs::create_dir_all(dir.join("pairing")).unwrap();
        std::fs::write(dir.join("pairing").join("link_keys.txt"), "x").unwrap();
        assert!(!dacl_sddl(&dir).unwrap().starts_with("D:P"));
        assert_eq!(create_service_dir(&dir).unwrap(), MovedAside::default());
        let sddl = dacl_sddl(&dir).unwrap();
        assert!(sddl.starts_with("D:P") && aces(&sddl).len() == 3, "{sddl}");
        let file = dacl_sddl(&dir.join("pairing").join("link_keys.txt")).unwrap();
        let file_aces = aces(&file);
        assert_eq!(file_aces.len(), 3, "{file}");
        assert!(file_aces.iter().all(|a| a.contains("ID")), "{file}");
        // Again: the same, nothing added
        create_service_dir(&dir).unwrap();
        assert_eq!(dacl_sddl(&dir).unwrap(), sddl);
        let _ = std::fs::remove_dir_all(&base);
    }

    fn icacls(args: &[&std::ffi::OsStr]) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("icacls").args(args).creation_flags(CREATE_NO_WINDOW).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// Lets every user change `path`, with an entry of its own
    fn open_to_users(path: &Path) {
        let rights = if path.is_dir() { "*S-1-5-32-545:(OI)(CI)M" } else { "*S-1-5-32-545:M" };
        icacls(&[path.as_os_str(), "/grant".as_ref(), rights.as_ref()]);
    }

    /// The folder was there before the service, and others can write to it:
    /// nothing in it is used
    #[test]
    fn a_folder_others_can_write_to_is_moved_aside() {
        let base = temp("planted");
        let dir = base.join("data");
        std::fs::create_dir_all(dir.join("adapters")).unwrap();
        std::fs::write(dir.join("migration.json"), "planted").unwrap();
        open_to_users(&dir);
        let aside = |n: u32| vec![base.join(format!("data.untrusted-{n}"))];
        assert_eq!(create_service_dir(&dir).unwrap(), MovedAside { folder: true, items: 0, to: aside(1) });
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert!(base.join("data.untrusted-1").join("migration.json").is_file());
        let sddl = dacl_sddl(&dir).unwrap();
        assert!(sddl.starts_with("D:P") && aces(&sddl).len() == 3, "{sddl}");
        // The next start finds the fresh folder, and leaves it alone
        std::fs::write(dir.join("settings.json"), "own").unwrap();
        assert_eq!(create_service_dir(&dir).unwrap(), MovedAside::default());
        assert!(dir.join("settings.json").is_file());
        // Another time: under another name
        open_to_users(&dir);
        assert!(create_service_dir(&dir).unwrap().folder);
        assert!(base.join("data.untrusted-2").join("settings.json").is_file());
        // Names that others used up do not stop it
        for n in 3..100 {
            std::fs::create_dir(base.join(format!("data.untrusted-{n}"))).unwrap();
        }
        std::fs::write(base.join("data.untrusted-x"), "").unwrap();
        std::fs::write(base.join("data.untrusted-"), "").unwrap();
        std::fs::write(dir.join("settings.json"), "third").unwrap();
        open_to_users(&dir);
        let moved = create_service_dir(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(moved.to[0].join("settings.json")).unwrap(), "third");
        let all = aside_of(&dir).unwrap();
        assert!(all.len() == 100 && all.contains(&moved.to[0]), "{all:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The owner can change the rules later, whatever they are now
    #[test]
    fn a_folder_of_another_owner_is_moved_aside() {
        let base = temp("owner");
        let dir = base.join("data");
        create_service_dir(&dir).unwrap();
        let own = crate::pipe::current_user_sid().unwrap();
        assert_eq!(access(&dir).unwrap().owner, own);
        let other = [SYSTEM_SID, ADMINISTRATORS_SID];
        assert_eq!(
            prepare(&dir, &own, &other).unwrap(),
            MovedAside { folder: true, items: 0, to: vec![base.join("data.untrusted-1")] }
        );
        assert!(base.join("data.untrusted-1").is_dir());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn only_what_others_can_change_inside_is_moved_aside() {
        let base = temp("inside");
        let dir = base.join("data");
        create_service_dir(&dir).unwrap();
        for sub in ["firmware", "pairing"] {
            std::fs::create_dir(dir.join(sub)).unwrap();
            std::fs::write(dir.join(sub).join("a"), sub).unwrap();
        }
        std::fs::write(dir.join("settings.json"), "own").unwrap();
        open_to_users(&dir.join("firmware"));
        open_to_users(&dir.join("pairing").join("a"));
        // Others may only read this one: it stays, without the entry
        icacls(&[dir.join("settings.json").as_os_str(), "/grant".as_ref(), "*S-1-5-32-545:R".as_ref()]);
        // A link, wherever it leads
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("theirs"), "x").unwrap();
        junction(&dir.join("logs"), &elsewhere);
        assert_eq!(
            create_service_dir(&dir).unwrap(),
            MovedAside { folder: false, items: 3, to: vec![base.join("data.untrusted-1")] }
        );
        let mut left: Vec<_> =
            std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort_unstable();
        assert_eq!(left, ["pairing", "settings.json"]);
        assert_eq!(std::fs::read_dir(dir.join("pairing")).unwrap().count(), 0);
        let settings = dacl_sddl(&dir.join("settings.json")).unwrap();
        assert!(aces(&settings).len() == 3 && aces_of_kind(&settings, "ID") == 3, "{settings}");
        let aside = base.join("data.untrusted-1");
        assert_eq!(std::fs::read_dir(&aside).unwrap().count(), 3);
        assert!(!dacl_sddl(&aside).unwrap().contains(";;;BU)"));
        assert!(elsewhere.join("theirs").is_file());
        assert_eq!(create_service_dir(&dir).unwrap(), MovedAside::default());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_read_only_folder_is_new_and_users_only_read_there() {
        let base = temp("read-only");
        std::fs::create_dir_all(&base).unwrap();
        let dir = base.join("setup");
        create_read_only_dir(&dir).unwrap();
        std::fs::write(dir.join("setup.exe"), "x").unwrap();
        for p in [dir.clone(), dir.join("setup.exe")] {
            let users: Vec<u32> =
                access(&p).unwrap().aces.unwrap().iter().filter(|a| a.sid == "S-1-5-32-545").map(|a| a.mask).collect();
            assert_eq!(users, [0x12_00A9], "{}", p.display());
        }
        // Whatever is there already is not used
        std::fs::create_dir(base.join("folder")).unwrap();
        std::fs::write(base.join("file"), "x").unwrap();
        junction(&base.join("link"), &dir);
        for taken in ["setup", "folder", "file", "link"] {
            assert_eq!(create_read_only_dir(&base.join(taken)).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    fn junction(link: &Path, to: &Path) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([link, to])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn a_link_in_the_folders_place_is_an_error() {
        let base = temp("link");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let before = dacl_sddl(&elsewhere).unwrap();
        junction(&base.join("data"), &elsewhere);
        assert_eq!(create_service_dir(&base.join("data")).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(dacl_sddl(&elsewhere).unwrap(), before);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_junction_in_the_way_is_refused_and_its_target_untouched() {
        let base = temp("junction");
        let target = base.join("target");
        std::fs::create_dir_all(&target).unwrap();
        let before = dacl_sddl(&target).unwrap();
        let link = base.join("data");
        let link_s = link.to_string_lossy().into_owned();
        let target_s = target.to_string_lossy().into_owned();
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J", &link_s, &target_s])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(made, "mklink /J must succeed for this test");
        assert!(create_service_dir(&link).is_err(), "a junction must be refused");
        assert_eq!(dacl_sddl(&target).unwrap(), before, "the junction target's DACL is untouched");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_file_in_the_way_is_an_error() {
        let base = temp("file");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("data"), "not a folder").unwrap();
        assert!(create_service_dir(&base.join("data")).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
