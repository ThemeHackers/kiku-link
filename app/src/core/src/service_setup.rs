//! `kikulink-core.exe --service-setup install|update|remove
//! [--restore-adapters] [--remove-data]`: the service add-on's set-up tool. The app starts it
//! elevated (one administrator prompt) from the per-user installation
//! folder. It replaces stage 4's `--install-service` / `--uninstall-service`,
//! which now run `install` and `remove` the same way.
//!
//! - **install**: copies what the service side needs ([`SERVICE_PROGRAMS`],
//!   [`SERVICE_DIRS`]) from this program's folder into
//!   `<Program Files>\KikuLink Service\` (created with an explicit,
//!   protected DACL: SYSTEM and the Administrators full, Users read and
//!   execute), registers the service with the program in that folder and
//!   starts it. A service that exists already (an earlier install, stage
//!   4's in the user's folder) is stopped, gets the new files and is
//!   pointed at that folder.
//! - **update**: stops the service (its agent and input helper end with
//!   it), replaces the files the same way, starts it again.
//! - **remove**: stops and deletes the service and deletes the folder;
//!   `--remove-data` also `%ProgramData%\KikuLink`. Links inside are
//!   removed, never followed. `--restore-adapters` (the uninstaller, when
//!   the user asked for it) first gives the adapters assigned while the
//!   service ran back to Windows: their driver records are in the service's
//!   data folder, which the uninstaller cannot read.
//!
//! Each copy goes to a temporary name in the target folder, is read back
//! and compared (size and SHA-256) with the source as read once, and only
//! then renamed into place; the file it replaces is kept until the service
//! started. If a step fails, what was done is undone: the files put back,
//! a service this run created deleted, a folder this run created removed.
//! The target folder and everything in it must not be a reparse point.
//!
//! # What the signature check protects against
//!
//! The tool runs elevated from a folder the user can write. Between the
//! administrator's approval and the copy, software running as the user
//! could replace the files beside it. So when this program is signed,
//! every program it copies must carry a valid Authenticode signature with
//! the same leaf certificate as this program ([`win_sys::authenticode`]),
//! checked through a handle that stays open with writes and deletion
//! denied, and the bytes copied are read from that same handle: the file
//! checked is the file copied. An unsigned tool is a developer build: it
//! copies without checking and says so.
//!
//! It does not protect against a replaced tool: the tool itself is what
//! the administrator approved, and a tool swapped before the prompt runs
//! whatever it likes, as with any installer started from a user's folder.
//! The UAC prompt shows the publisher of the signed tool (an unsigned one
//! shows "Unknown publisher"), which is the administrator's check. Revocation
//! is not checked. Licence files are data: compared, not signed.
//!
//! Output: one line per step, counts and states only (no paths). Exit
//! codes: see `EXIT_*`.

use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use win_sys::authenticode::{Policy, Signature};
use win_sys::handle_path::final_path;
use win_sys::service::InstallConfig;

/// The argument that runs the tool
pub const SETUP_ARG: &str = "--service-setup";
/// `remove`: first give the adapters recorded in the service's data folder
/// back to Windows
pub const RESTORE_ADAPTERS_ARG: &str = "--restore-adapters";
/// `remove`: also delete the service's data folder
pub const REMOVE_DATA_ARG: &str = "--remove-data";

/// Done
pub const EXIT_OK: i32 = 0;
/// Something else failed (the output says what); everything was undone
pub const EXIT_FAILED: i32 = 1;
/// Bad arguments
pub const EXIT_ARGS: i32 = 2;
/// Not run by an administrator (ERROR_ACCESS_DENIED's number)
pub const EXIT_NOT_ELEVATED: i32 = 5;
/// `update`: there is no service to update (ERROR_SERVICE_DOES_NOT_EXIST)
pub const EXIT_NOT_INSTALLED: i32 = 1060;
/// A file to copy is missing beside this program
pub const EXIT_FILES_MISSING: i32 = 20;
/// A program to copy is not signed by this program's publisher (or this
/// program's own signature is broken)
pub const EXIT_SOURCE_UNTRUSTED: i32 = 21;
/// The service folder, or something in it, is a link or not a folder; or
/// the service's data folder is, or cannot be secured
pub const EXIT_TARGET_UNSAFE: i32 = 22;
/// Writing or checking a copy failed
pub const EXIT_COPY_FAILED: i32 = 23;
/// The service could not be registered, stopped, started or deleted
pub const EXIT_SERVICE_FAILED: i32 = 24;
/// The tool runs from the service folder itself
pub const EXIT_WRONG_FOLDER: i32 = 25;
/// `remove --restore-adapters`: everything was removed, but not every
/// recorded adapter went back to Windows. Their records stay, also with
/// `--remove-data`.
pub const EXIT_ADAPTERS_LEFT: i32 = 26;
/// `remove --remove-data`: the service was removed, but not all of its data
pub const EXIT_DATA_LEFT: i32 = service_trust::EXIT_DATA_LEFT;

/// The programs the service side runs from its own folder: the core (the
/// service, the agent, the input helper, the elevated helper) and the
/// driver helper the agent starts from its folder. Nothing else is loaded
/// from the program's folder at run time: strings are built in, firmware,
/// the VB-CABLE pack and the logs live in the data folders.
pub const SERVICE_PROGRAMS: &[&str] = &[win_sys::service_files::CORE_EXE, win_sys::service_files::DRIVER_EXE];
/// Folders copied with everything in them (data: compared, not signed):
/// the licences that go with the programs, and KikuLink driver's package
/// (`driver`, developer mode). The driver helper looks for the package
/// beside itself, and in service mode the agent runs the helper of this
/// folder. Windows checks the package's own signature when it installs it.
pub const SERVICE_DIRS: &[&str] = &["licenses", "driver"];

/// How long a stop may take before the tool gives up
const STOP_WAIT: Duration = Duration::from_secs(30);
/// How long a file still in use (the agent or the helper ending) is tried
const IN_USE_WAIT: Duration = Duration::from_secs(10);
const IN_USE_AGAIN: Duration = Duration::from_millis(250);

/// What to do
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Install,
    Update,
    Remove { adapters: bool, data: bool },
    Start,
    Stop,
    Restart,
}

/// The arguments after `--service-setup`
pub fn parse(args: &[String]) -> Result<Action, String> {
    let mut it = args.iter().map(String::as_str);
    let mut action = match it.next() {
        Some("install") => Action::Install,
        Some("update") => Action::Update,
        Some("remove") => Action::Remove { adapters: false, data: false },
        Some("start") => Action::Start,
        Some("stop") => Action::Stop,
        Some("restart") => Action::Restart,
        Some(other) => return Err(format!("unknown action {other}")),
        None => return Err("an action is needed".into()),
    };
    for arg in it {
        match (&mut action, arg) {
            (Action::Remove { adapters, .. }, RESTORE_ADAPTERS_ARG) if !*adapters => *adapters = true,
            (Action::Remove { data, .. }, REMOVE_DATA_ARG) if !*data => *data = true,
            _ => return Err(format!("unexpected argument {arg}")),
        }
    }
    Ok(action)
}

/// Why a run failed, and its exit code
#[derive(Debug)]
pub struct Failure {
    pub code: i32,
    /// For the output: no paths
    pub what: String,
}

fn fail(code: i32, what: impl Into<String>) -> Failure {
    Failure { code, what: what.into() }
}

fn io_kind(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => format!("{} (error {n})", e.kind()),
        None => e.kind().to_string(),
    }
}

// ---- Sources ---------------------------------------------------------------

/// One file to copy, read once from a handle that stays open with writes
/// and deletion denied
pub struct Source {
    /// The path below the folder ("kikulink-core.exe", "licenses\x.txt")
    pub rel: PathBuf,
    /// A program (signature checked) or data
    pub program: bool,
    pub data: Vec<u8>,
    pub sha256: [u8; 32],
    /// Held until the copies are checked: nobody can change or replace
    /// the file meanwhile
    _file: File,
}

/// How a source's signature is read (the real one, or a test's)
pub trait Verifier {
    fn check(&self, file: &File, path: &Path) -> io::Result<Signature>;
}

/// WinVerifyTrust through the open handle
pub struct Authenticode;

impl Verifier for Authenticode {
    fn check(&self, file: &File, path: &Path) -> io::Result<Signature> {
        use std::os::windows::io::AsHandle;
        win_sys::authenticode::check_handle(file.as_handle(), path)
    }
}

/// Opens `path` for reading with only reading shared: no one can write,
/// rename or delete it while the handle is open
fn open_locked(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    // Opens the link itself if it is one: refused below
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn is_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 != 0
}

/// The relative paths to copy from `dir`: [`SERVICE_PROGRAMS`] (each must
/// be there) and the files of [`SERVICE_DIRS`] (if there). Links are
/// refused.
pub fn source_list(dir: &Path) -> Result<Vec<(PathBuf, bool)>, Failure> {
    let mut out = Vec::new();
    for p in SERVICE_PROGRAMS {
        match std::fs::symlink_metadata(dir.join(p)) {
            Ok(m) if m.is_file() && !is_reparse(&m) => out.push((PathBuf::from(p), true)),
            Ok(_) => return Err(fail(EXIT_SOURCE_UNTRUSTED, "a program to copy is not a plain file")),
            Err(_) => return Err(fail(EXIT_FILES_MISSING, "a program to copy is missing")),
        }
    }
    for d in SERVICE_DIRS {
        let root = dir.join(d);
        if std::fs::symlink_metadata(&root).is_err() {
            continue;
        }
        let mut stack = vec![PathBuf::from(d)];
        while let Some(rel) = stack.pop() {
            let meta = std::fs::symlink_metadata(dir.join(&rel)).map_err(|e| fail(EXIT_FILES_MISSING, io_kind(&e)))?;
            if is_reparse(&meta) {
                return Err(fail(EXIT_SOURCE_UNTRUSTED, "a file to copy is a link"));
            }
            if meta.is_dir() {
                let entries = std::fs::read_dir(dir.join(&rel)).map_err(|e| fail(EXIT_FILES_MISSING, io_kind(&e)))?;
                for e in entries {
                    let e = e.map_err(|e| fail(EXIT_FILES_MISSING, io_kind(&e)))?;
                    stack.push(rel.join(e.file_name()));
                }
            } else {
                out.push((rel, false));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Opens, reads, hashes and (programs) checks every file of `list`
pub fn open_sources(
    dir: &Path,
    list: &[(PathBuf, bool)],
    policy: &Policy,
    verifier: &dyn Verifier,
) -> Result<Vec<Source>, Failure> {
    if matches!(policy, Policy::Refuse) {
        return Err(fail(EXIT_SOURCE_UNTRUSTED, "this program's own signature is not valid"));
    }
    let mut out = Vec::with_capacity(list.len());
    for (rel, program) in list {
        let path = dir.join(rel);
        let mut file = open_locked(&path).map_err(|e| fail(EXIT_FILES_MISSING, io_kind(&e)))?;
        let meta = file.metadata().map_err(|e| fail(EXIT_FILES_MISSING, io_kind(&e)))?;
        if is_reparse(&meta) || !meta.is_file() {
            return Err(fail(EXIT_SOURCE_UNTRUSTED, "a file to copy is a link"));
        }
        let mut data = Vec::with_capacity(meta.len() as usize);
        file.read_to_end(&mut data).map_err(|e| fail(EXIT_FILES_MISSING, io_kind(&e)))?;
        if *program && policy.checks() {
            file.rewind().map_err(|e| fail(EXIT_FILES_MISSING, io_kind(&e)))?;
            let sig = verifier.check(&file, &path).map_err(|e| fail(EXIT_SOURCE_UNTRUSTED, io_kind(&e)))?;
            policy.admits(&sig).map_err(|why| fail(EXIT_SOURCE_UNTRUSTED, why))?;
        }
        let sha256 = Sha256::digest(&data).into();
        out.push(Source { rel: rel.clone(), program: *program, data, sha256, _file: file });
    }
    Ok(out)
}

// ---- The target folder -------------------------------------------------------

/// Refuses a target that is a link, or holds one anywhere inside
pub fn check_target(target: &Path) -> Result<(), Failure> {
    let unsafe_target = || fail(EXIT_TARGET_UNSAFE, "the service folder or a file in it is a link");
    let meta = match std::fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(fail(EXIT_TARGET_UNSAFE, io_kind(&e))),
    };
    if is_reparse(&meta) || !meta.is_dir() {
        return Err(unsafe_target());
    }
    let mut stack = vec![target.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| fail(EXIT_TARGET_UNSAFE, io_kind(&e)))? {
            let e = e.map_err(|e| fail(EXIT_TARGET_UNSAFE, io_kind(&e)))?;
            let m = std::fs::symlink_metadata(e.path()).map_err(|e| fail(EXIT_TARGET_UNSAFE, io_kind(&e)))?;
            if is_reparse(&m) {
                return Err(unsafe_target());
            }
            if m.is_dir() {
                stack.push(e.path());
            }
        }
    }
    Ok(())
}

fn temp_name(dest: &Path, tag: &str) -> PathBuf {
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dest.with_file_name(format!(".{name}.{tag}-{}", std::process::id()))
}

/// Deletes what earlier runs left beside `dest` (a replaced program that
/// was still running, so not deleted then): `.<name>.old-*`, `.<name>.new-*`
fn remove_leftovers(dest: &Path) {
    let (Some(dir), Some(name)) = (dest.parent(), dest.file_name()) else { return };
    let name = name.to_string_lossy();
    let (old, new) = (format!(".{name}.old-"), format!(".{name}.new-"));
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if (n.starts_with(&old) || n.starts_with(&new)) && e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Runs `f` until it works or `wait` passed, while it fails with a
/// sharing violation or access denied (a program still ending)
fn retry_in_use<T>(wait: Duration, mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let until = Instant::now() + wait;
    loop {
        match f() {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && Instant::now() < until => {
                std::thread::sleep(IN_USE_AGAIN)
            }
            r => return r,
        }
    }
}

/// The copies written next to their places, checked, not yet in place
pub struct Staged {
    /// (temporary copy, its place)
    files: Vec<(PathBuf, PathBuf)>,
    /// Folders this run created inside the target (removed on failure)
    made_dirs: Vec<PathBuf>,
}

impl Staged {
    /// Removes the temporary copies and the folders this run made
    pub fn discard(self) {
        for (tmp, _) in &self.files {
            let _ = std::fs::remove_file(tmp);
        }
        for d in self.made_dirs.iter().rev() {
            let _ = std::fs::remove_dir(d);
        }
    }
}

/// Writes each source to a temporary name in `target`, reads it back and
/// compares size and SHA-256 with the source. `target` exists and was
/// checked ([`check_target`]).
pub fn stage(target: &Path, sources: &[Source]) -> Result<Staged, Failure> {
    let mut staged = Staged { files: Vec::new(), made_dirs: Vec::new() };
    let r = (|| {
        for s in sources {
            let dest = target.join(&s.rel);
            if let Some(parent) = dest.parent() {
                let mut missing = Vec::new();
                let mut p = parent;
                while p != target && std::fs::symlink_metadata(p).is_err() {
                    missing.push(p.to_path_buf());
                    p = match p.parent() {
                        Some(q) => q,
                        None => break,
                    };
                }
                for d in missing.into_iter().rev() {
                    std::fs::create_dir(&d).map_err(|e| fail(EXIT_COPY_FAILED, io_kind(&e)))?;
                    staged.made_dirs.push(d);
                }
                let m = std::fs::symlink_metadata(parent).map_err(|e| fail(EXIT_COPY_FAILED, io_kind(&e)))?;
                if is_reparse(&m) || !m.is_dir() {
                    return Err(fail(EXIT_TARGET_UNSAFE, "a folder in the service folder is a link"));
                }
            }
            remove_leftovers(&dest);
            let tmp = temp_name(&dest, "new");
            let _ = std::fs::remove_file(&tmp);
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
                .map_err(|e| fail(EXIT_COPY_FAILED, io_kind(&e)))?;
            staged.files.push((tmp.clone(), dest));
            f.write_all(&s.data).map_err(|e| fail(EXIT_COPY_FAILED, io_kind(&e)))?;
            f.sync_all().map_err(|e| fail(EXIT_COPY_FAILED, io_kind(&e)))?;
            drop(f);
            let back = std::fs::read(&tmp).map_err(|e| fail(EXIT_COPY_FAILED, io_kind(&e)))?;
            let hash: [u8; 32] = Sha256::digest(&back).into();
            if back.len() != s.data.len() || hash != s.sha256 {
                return Err(fail(EXIT_COPY_FAILED, "a copy differs from its source"));
            }
        }
        Ok(())
    })();
    match r {
        Ok(()) => Ok(staged),
        Err(f) => {
            staged.discard();
            Err(f)
        }
    }
}

/// The copies in place; the files they replaced kept until [`Committed::finish`]
pub struct Committed {
    /// (place, the replaced file's temporary name if there was one)
    files: Vec<(PathBuf, Option<PathBuf>)>,
    made_dirs: Vec<PathBuf>,
}

impl Committed {
    /// Deletes the replaced files
    pub fn finish(self) {
        for (_, old) in self.files {
            if let Some(old) = old {
                let _ = std::fs::remove_file(old);
            }
        }
    }

    /// Puts the replaced files back (and removes the new ones that
    /// replaced nothing)
    pub fn rollback(self, in_use: Duration) {
        for (dest, old) in self.files.into_iter().rev() {
            match old {
                Some(old) => {
                    let _ = retry_in_use(in_use, || std::fs::remove_file(&dest).or_else(ignore_missing));
                    let _ = retry_in_use(in_use, || std::fs::rename(&old, &dest));
                }
                None => {
                    let _ = retry_in_use(in_use, || std::fs::remove_file(&dest));
                }
            }
        }
        for d in self.made_dirs.iter().rev() {
            let _ = std::fs::remove_dir(d);
        }
    }
}

fn ignore_missing(e: io::Error) -> io::Result<()> {
    if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) }
}

/// Moves the checked copies into place: each file it replaces is renamed
/// aside first. If a rename fails, everything done is put back.
pub fn commit(staged: Staged, in_use: Duration) -> Result<Committed, Failure> {
    let mut done = Committed { files: Vec::new(), made_dirs: staged.made_dirs };
    let mut rest = staged.files.into_iter();
    for (tmp, dest) in rest.by_ref() {
        let old = temp_name(&dest, "old");
        let had_old = match std::fs::symlink_metadata(&dest) {
            Ok(_) => {
                let _ = std::fs::remove_file(&old);
                if let Err(e) = retry_in_use(in_use, || std::fs::rename(&dest, &old)) {
                    let _ = std::fs::remove_file(&tmp);
                    let f = fail(EXIT_COPY_FAILED, io_kind(&e));
                    return Err(undo_commit(done, rest, f, in_use));
                }
                true
            }
            Err(_) => false,
        };
        if let Err(e) = retry_in_use(in_use, || std::fs::rename(&tmp, &dest)) {
            if had_old {
                let _ = std::fs::rename(&old, &dest);
            }
            let _ = std::fs::remove_file(&tmp);
            let f = fail(EXIT_COPY_FAILED, io_kind(&e));
            return Err(undo_commit(done, rest, f, in_use));
        }
        done.files.push((dest, had_old.then_some(old)));
    }
    Ok(done)
}

fn undo_commit(
    done: Committed,
    rest: impl Iterator<Item = (PathBuf, PathBuf)>,
    f: Failure,
    in_use: Duration,
) -> Failure {
    for (tmp, _) in rest {
        let _ = std::fs::remove_file(tmp);
    }
    done.rollback(in_use);
    f
}

/// Deletes `dir` and everything in it without following links: a link
/// inside is removed itself (std's remove_dir_all does not follow
/// symbolic links or junctions). A `dir` that is itself a link is
/// refused. Ok(false): there was nothing.
pub fn delete_tree(dir: &Path) -> Result<bool, Failure> {
    delete_tree_within(dir, IN_USE_WAIT)
}

/// [`delete_tree`], trying for up to `wait` while something in it is in use
fn delete_tree_within(dir: &Path, wait: Duration) -> Result<bool, Failure> {
    match std::fs::symlink_metadata(dir) {
        Ok(m) if is_reparse(&m) || !m.is_dir() => Err(fail(EXIT_TARGET_UNSAFE, "the folder is a link")),
        Ok(_) => retry_in_use(wait, || std::fs::remove_dir_all(dir))
            .map(|()| true)
            .map_err(|e| fail(EXIT_FAILED, io_kind(&e))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(fail(EXIT_FAILED, io_kind(&e))),
    }
}

/// Opens the folder `dir` so that nobody can move, delete or replace it, or
/// a folder above it, while the handle is open. A link is an error. An empty
/// folder can still be made a link in its place.
fn hold_folder(dir: &Path) -> io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_LIST_DIRECTORY: u32 = 0x1;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    let folder = std::fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)?;
    // Of the handle, not of whatever has the name by now
    let meta = folder.metadata()?;
    if is_reparse(&meta) || meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::new(io::ErrorKind::NotADirectory, "the folder is a link"));
    }
    Ok(folder)
}

/// Empties `dir` but for the folder `keep` inside it, which stays with its
/// protected access rules. Links are removed, never followed.
///
/// An open handle keeps a folder in its place, but an empty folder can still
/// become a link there. One with something in it cannot, and `keep`, held
/// open, cannot leave: so every folder from `dir` down to it stays what it
/// is. All other folders are removed by std's remove_dir_all, which goes by
/// handles.
fn delete_all_but(dir: &Path, keep: &Path) -> io::Result<()> {
    let held = hold_folder(dir)?;
    let kept = match hold_folder(keep) {
        Ok(kept) => kept,
        // Nothing to keep: not there, or a link
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
            drop(held);
            return std::fs::remove_dir_all(dir);
        }
        Err(e) => return Err(e),
    };
    let inside = keep.strip_prefix(dir).map_err(io::Error::other)?;
    // Not one that a link led to
    let (is, wanted) = (final_path(&kept)?, final_path(&held)?.join(inside));
    if !is.as_os_str().eq_ignore_ascii_case(wanted.as_os_str()) {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    delete_beside(dir, keep)
}

/// Deletes all of `dir` that is not on the way to `keep`, which is held
fn delete_beside(dir: &Path, keep: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let meta = std::fs::symlink_metadata(&path)?;
        // A link to a folder is_dir() on neither, but goes as a folder
        let folder = {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
            meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0
        };
        match (folder, is_reparse(&meta)) {
            (true, false) if path == keep => {}
            (true, false) if keep.starts_with(&path) => delete_beside(&path, keep)?,
            (true, false) => std::fs::remove_dir_all(&path)?,
            (true, true) => std::fs::remove_dir(&path)?,
            (false, _) => std::fs::remove_file(&path)?,
        }
    }
    Ok(())
}

// ---- The service control manager -----------------------------------------------

/// What the tool asks of the service control manager (the real one needs
/// an administrator; tests use a fake)
pub trait Scm {
    /// The configured command line, None when there is no service
    fn command_line(&self) -> io::Result<Option<String>>;
    fn create(&self, config: &InstallConfig) -> io::Result<()>;
    fn set_command_line(&self, command_line: &str) -> io::Result<()>;
    fn start(&self) -> io::Result<()>;
    fn start_wait(&self) -> io::Result<()> {
        self.start()
    }
    /// Stops and waits; false: there is no service
    fn stop(&self) -> io::Result<bool>;
    /// false: there is no service
    fn delete(&self) -> io::Result<bool>;
}

/// The real manager, for the service [`ipc::access::SERVICE_NAME`]
pub struct RealScm;

impl Scm for RealScm {
    fn command_line(&self) -> io::Result<Option<String>> {
        use win_sys::service_query::{ServiceInfo, query};
        match query(ipc::access::SERVICE_NAME)? {
            ServiceInfo::NotInstalled => Ok(None),
            ServiceInfo::Denied => Err(io::Error::from_raw_os_error(5)),
            ServiceInfo::Found { command_line, .. } => Ok(Some(command_line)),
        }
    }
    fn create(&self, config: &InstallConfig) -> io::Result<()> {
        win_sys::service::install(config)
    }
    fn set_command_line(&self, command_line: &str) -> io::Result<()> {
        win_sys::service::set_command_line(ipc::access::SERVICE_NAME, command_line)
    }
    fn start(&self) -> io::Result<()> {
        win_sys::service::start(ipc::access::SERVICE_NAME)
    }
    fn start_wait(&self) -> io::Result<()> {
        win_sys::service::start_and_wait(ipc::access::SERVICE_NAME, Duration::from_secs(15))
    }
    fn stop(&self) -> io::Result<bool> {
        win_sys::service::stop(ipc::access::SERVICE_NAME, STOP_WAIT)
    }
    fn delete(&self) -> io::Result<bool> {
        win_sys::service::delete(ipc::access::SERVICE_NAME)
    }
}

/// How the folder gets its DACL (the real one needs an administrator;
/// tests make a plain folder)
pub trait Folder {
    /// Creates `dir` with the service folder's DACL, or sets it again
    fn protect(&self, dir: &Path) -> io::Result<()>;

    /// The service's existing data folder with what others could have put
    /// there moved aside (win_sys::acl::secure_service_dir)
    fn secure_data(&self, dir: &Path) -> io::Result<win_sys::acl::MovedAside>;
}

pub struct ProtectedFolder;

impl Folder for ProtectedFolder {
    fn protect(&self, dir: &Path) -> io::Result<()> {
        win_sys::service_files::protect_service_folder(dir)
    }

    fn secure_data(&self, dir: &Path) -> io::Result<win_sys::acl::MovedAside> {
        let moved = win_sys::acl::secure_service_dir(dir)?;
        crate::headless::tell_moved_aside(dir, &moved);
        Ok(moved)
    }
}

/// Gives recorded adapters back to Windows (the real one changes drivers;
/// tests use a fake)
pub trait Adapters {
    /// Runs `helper restore --records <records>`: its exit code
    fn restore(&self, helper: &Path, records: &Path) -> io::Result<i32>;
}

/// The driver helper. This program runs elevated, and so does the helper.
pub struct DriverHelper;

impl Adapters for DriverHelper {
    fn restore(&self, helper: &Path, records: &Path) -> io::Result<i32> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Its output names adapters and paths: this tool's has neither
        let status = std::process::Command::new(helper)
            .args(["restore", "--records"])
            .arg(records)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        Ok(status.code().unwrap_or(EXIT_FAILED))
    }
}

// ---- The steps ---------------------------------------------------------------

/// Everything a run needs, real or fake
pub struct Setup<'a> {
    /// This program's folder (the per-user installation)
    pub source: PathBuf,
    /// The service folder
    pub target: PathBuf,
    /// `%ProgramData%\KikuLink` (remove --remove-data)
    pub data: Option<PathBuf>,
    pub policy: Policy,
    pub verifier: &'a dyn Verifier,
    pub scm: &'a dyn Scm,
    pub folder: &'a dyn Folder,
    pub adapters: &'a dyn Adapters,
    pub in_use: Duration,
    /// Output lines (counts and states only)
    pub say: &'a dyn Fn(&str),
}

impl Setup<'_> {
    fn core(&self) -> PathBuf {
        self.target.join(win_sys::service_files::CORE_EXE)
    }

    fn command_line(&self) -> String {
        crate::service_host::install_config(&self.core()).command_line
    }

    fn sources(&self) -> Result<Vec<Source>, Failure> {
        if win_sys::service_files::same_path(&self.source, &self.target) {
            return Err(fail(EXIT_WRONG_FOLDER, "run from the per-user installation, not the service folder"));
        }
        let list = source_list(&self.source)?;
        let sources = open_sources(&self.source, &list, &self.policy, self.verifier)?;
        let programs = sources.iter().filter(|s| s.program).count();
        let checked =
            if self.policy.checks() { "signatures checked" } else { "developer build: signatures not checked" };
        (self.say)(&format!("{programs} programs and {} other files read ({checked})", sources.len() - programs));
        Ok(sources)
    }

    /// Copies the files: the folder made or protected again, copies
    /// staged, checked and moved into place. Returns the commit and
    /// whether this run created the folder.
    fn copy(&self, sources: &[Source]) -> Result<(Committed, bool), Failure> {
        check_target(&self.target)?;
        let made = std::fs::symlink_metadata(&self.target).is_err();
        self.folder.protect(&self.target).map_err(|e| fail(EXIT_COPY_FAILED, io_kind(&e)))?;
        // Made a link meanwhile? Checked again.
        check_target(&self.target)?;
        let staged = match stage(&self.target, sources) {
            Ok(s) => s,
            Err(f) => {
                if made {
                    let _ = std::fs::remove_dir_all(&self.target);
                }
                return Err(f);
            }
        };
        match commit(staged, self.in_use) {
            Ok(c) => {
                (self.say)(&format!("{} files copied and checked", sources.len()));
                Ok((c, made))
            }
            Err(f) => {
                if made {
                    let _ = std::fs::remove_dir_all(&self.target);
                }
                Err(f)
            }
        }
    }

    fn undo_files(&self, committed: Committed, made: bool) {
        committed.rollback(self.in_use);
        if made {
            let _ = std::fs::remove_dir_all(&self.target);
        }
        (self.say)("the files were put back");
    }

    /// The data folder made one that only administrators can have written
    /// to: before anything in it is used here. The service must not run.
    /// Without a folder, one is made if `create` says so, before anybody
    /// else can. True: something was moved aside.
    fn secure_data(&self, create: bool) -> Result<bool, Failure> {
        let wanted = |d: &&PathBuf| create || std::fs::symlink_metadata(d).is_ok();
        let Some(d) = self.data.as_ref().filter(wanted) else { return Ok(false) };
        let moved = self.folder.secure_data(d).map_err(|e| {
            let what = if e.kind() == io::ErrorKind::InvalidInput {
                "the service's data folder is a link: delete the link and try again".into()
            } else {
                format!(
                    "the service's data folder cannot be secured ({}): rename or delete the folder and try again",
                    io_kind(&e)
                )
            };
            fail(EXIT_TARGET_UNSAFE, what)
        })?;
        if moved.any() {
            let to: Vec<String> = moved.to.iter().map(|p| p.display().to_string()).collect();
            (self.say)(&format!(
                "other accounts could change some of the service's data, so that data was moved to {}",
                to.join(" and ")
            ));
        }
        Ok(moved.any())
    }

    pub fn install(&self) -> Result<(), Failure> {
        let sources = self.sources()?;
        let existing = self.scm.command_line().map_err(|e| fail(EXIT_SERVICE_FAILED, io_kind(&e)))?;
        if existing.is_some() {
            self.scm.stop().map_err(|e| fail(EXIT_SERVICE_FAILED, io_kind(&e)))?;
            (self.say)("the service was stopped");
        }
        let had_data = self.data.as_ref().is_some_and(|d| std::fs::symlink_metadata(d).is_ok());
        if let Err(f) = self.secure_data(true) {
            if existing.is_some() {
                let _ = self.scm.start();
            }
            return Err(f);
        }
        let installed = self.install_files(&sources, existing);
        if installed.is_err()
            && !had_data
            && let Some(d) = &self.data
        {
            // Only while it is empty
            let _ = std::fs::remove_dir(d);
        }
        installed
    }

    /// [`Setup::install`] with the data folder made: the files, then the
    /// service
    fn install_files(&self, sources: &[Source], existing: Option<String>) -> Result<(), Failure> {
        let (committed, made) = self.copy(sources)?;
        // Added again over an earlier service's data: the user's files
        // since then replace it (before the service starts and reads it)
        if existing.is_none()
            && let Some(d) = &self.data
        {
            match kikulink_core::service_data::move_again(d) {
                Ok(true) => (self.say)("the user's data will be copied again"),
                Ok(false) => {}
                Err(e) => (self.say)(&format!("the earlier data stays: {}", io_kind(&e))),
            }
        }
        let wanted = self.command_line();
        let registered = match &existing {
            None => self.scm.create(&crate::service_host::install_config(&self.core())).map(|()| true),
            Some(c) if c == &wanted => Ok(false),
            Some(_) => self.scm.set_command_line(&wanted).map(|()| false),
        };
        let created = match registered {
            Ok(c) => c,
            Err(e) => {
                self.undo_files(committed, made);
                // The old registration and files: leave it running again
                if existing.is_some() {
                    let _ = self.scm.start();
                }
                return Err(fail(EXIT_SERVICE_FAILED, io_kind(&e)));
            }
        };
        (self.say)(if created { "the service was registered" } else { "the service now runs from its folder" });
        if let Err(e) = self.scm.start() {
            if created {
                let _ = self.scm.delete();
                (self.say)("the service was deleted again");
            } else if let Some(old) = &existing
                && old != &wanted
            {
                let _ = self.scm.set_command_line(old);
            }
            self.undo_files(committed, made);
            if existing.is_some() {
                let _ = self.scm.start();
            }
            return Err(fail(EXIT_SERVICE_FAILED, io_kind(&e)));
        }
        committed.finish();
        (self.say)("the service was started");
        Ok(())
    }

    pub fn update(&self) -> Result<(), Failure> {
        let existing = self.scm.command_line().map_err(|e| fail(EXIT_SERVICE_FAILED, io_kind(&e)))?;
        let Some(old) = existing else { return Err(fail(EXIT_NOT_INSTALLED, "the service is not installed")) };
        let sources = self.sources()?;
        self.scm.stop().map_err(|e| fail(EXIT_SERVICE_FAILED, io_kind(&e)))?;
        (self.say)("the service was stopped");
        let (committed, made) = match self.copy(&sources) {
            Ok(c) => c,
            Err(f) => {
                let _ = self.scm.start();
                return Err(f);
            }
        };
        let wanted = self.command_line();
        if old != wanted
            && let Err(e) = self.scm.set_command_line(&wanted)
        {
            self.undo_files(committed, made);
            let _ = self.scm.start();
            return Err(fail(EXIT_SERVICE_FAILED, io_kind(&e)));
        }
        if let Err(e) = self.scm.start() {
            if old != wanted {
                let _ = self.scm.set_command_line(&old);
            }
            self.undo_files(committed, made);
            let _ = self.scm.start();
            return Err(fail(EXIT_SERVICE_FAILED, io_kind(&e)));
        }
        committed.finish();
        (self.say)("the service was started");
        Ok(())
    }

    /// Gives the adapters recorded in the service's data folder back to
    /// Windows. False: not all of them.
    fn restore_adapters(&self) -> bool {
        let Some(records) = self.data.as_deref().map(kikulink_core::paths::driver_records_dir) else { return true };
        let recorded = std::fs::read_dir(&records)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
            .count();
        if recorded == 0 {
            (self.say)("no adapters are recorded");
            return true;
        }
        // The service folder's helper only: users can replace the one beside
        // this program
        let helper = self.target.join(win_sys::service_files::DRIVER_EXE);
        let restored = check_target(&self.target).map_err(|f| f.what).and_then(|()| {
            if !helper.is_file() {
                return Err("the driver helper is missing".into());
            }
            self.adapters.restore(&helper, &records).map_err(|e| io_kind(&e))
        });
        match restored {
            Ok(0) => {
                (self.say)(&format!("{recorded} recorded adapters handled"));
                true
            }
            Ok(code) => {
                (self.say)(&format!("not every recorded adapter was given back (exit code {code})"));
                false
            }
            Err(e) => {
                (self.say)(&format!("the recorded adapters were not given back: {e}"));
                false
            }
        }
    }

    /// Deletes the folders that data was moved aside to: pairing keys can be
    /// in them. Any user can make something with such a name: a link or a
    /// file stays, and is not followed. False: some folder is left, also one
    /// that could not be opened.
    fn delete_set_aside(&self, data: &Path) -> bool {
        let mut left = match win_sys::acl::aside_of(data) {
            Ok(all) => all,
            Err(e) => {
                (self.say)(&format!("the data that was moved aside was not found: {}", io_kind(&e)));
                return false;
            }
        };
        // One deadline for all of them, however many a user made. The
        // administrators' own come first, and each has its try before any is
        // tried again. The deletion of one folder is not cut short: std's
        // remove_dir_all, which follows no link, cannot be interrupted.
        let until = Instant::now() + self.in_use;
        let mut deleted = 0;
        loop {
            left.retain(|p| {
                if Instant::now() >= until {
                    return true;
                }
                match delete_tree_within(p, Duration::ZERO) {
                    Ok(there) => {
                        deleted += usize::from(there);
                        false
                    }
                    // Only what is known to be a link or a file is left out
                    Err(f) => f.code != EXIT_TARGET_UNSAFE,
                }
            });
            if left.is_empty() || Instant::now() >= until {
                break;
            }
            std::thread::sleep(IN_USE_AGAIN);
        }
        let found = deleted + left.len();
        if found > 0 {
            (self.say)(&format!("{deleted} of {found} folders with data that was moved aside were deleted"));
        }
        left.is_empty()
    }

    pub fn remove(&self, adapters: bool, data: bool) -> Result<(), Failure> {
        let stopped = self.scm.stop().map_err(|e| fail(EXIT_SERVICE_FAILED, io_kind(&e)))?;
        if stopped {
            (self.say)("the service was stopped");
        }
        // After the service let go of the adapters, before its helper and
        // the records go, and while it is still registered: without it, a
        // window that is still open starts the user's own core, which would
        // take the adapters again
        //
        // Nothing in the data folder is used, or deleted, before it is one
        // that only administrators can have written to
        let secured = if adapters || data { self.secure_data(false) } else { Ok(false) };
        if let Err(f) = &secured {
            (self.say)(&f.what);
        }
        // The helper does what the records say, as an administrator. They
        // may be among what was moved aside.
        let restored = !adapters || (matches!(secured, Ok(false)) && self.restore_adapters());
        if adapters && !matches!(secured, Ok(false)) {
            (self.say)(
                "the records of the adapters' drivers could not be trusted, so no driver was changed. To return an \
                 adapter to Windows, uninstall it in Device Manager. If Windows offers to remove the driver, select \
                 that too. Then choose Scan for hardware changes.",
            );
        }
        if stopped {
            self.scm.delete().map_err(|e| fail(EXIT_SERVICE_FAILED, io_kind(&e)))?;
            (self.say)("the service was deleted");
        } else {
            (self.say)("the service is not installed");
        }
        if delete_tree(&self.target)? {
            (self.say)("the service folder was deleted");
        }
        let mut data_gone = !data || secured.is_ok();
        if data
            && let Some(d) = &self.data
            && secured.is_ok()
        {
            if restored {
                match delete_tree(d) {
                    Ok(true) => (self.say)("the service's data was deleted"),
                    Ok(false) => {}
                    Err(f) => {
                        (self.say)(&format!("the service's data was not deleted: {}", f.what));
                        data_gone = false;
                    }
                }
            } else if d.is_dir() {
                // What the adapters' drivers were is needed to restore them
                // later
                let records = kikulink_core::paths::driver_records_dir(d);
                match retry_in_use(IN_USE_WAIT, || delete_all_but(d, &records)) {
                    Ok(()) => (self.say)("the service's data was deleted, except the adapters' driver records"),
                    Err(e) => (self.say)(&format!("the service's data was not deleted: {}", io_kind(&e))),
                }
            }
            data_gone &= self.delete_set_aside(d);
        }
        if !restored {
            return Err(fail(EXIT_ADAPTERS_LEFT, "the service was removed, but not every adapter was given back"));
        }
        if !data_gone {
            return Err(fail(EXIT_DATA_LEFT, "the service was removed, but some of its data is left"));
        }
        Ok(())
    }

    /// Starts an installed Windows service and waits for it to report running.
    pub fn start_service(&self) -> Result<(), Failure> {
        if self.scm.command_line().map_err(|e| fail(EXIT_SERVICE_FAILED, io_kind(&e)))?.is_none() {
            return Err(fail(EXIT_NOT_INSTALLED, "the service is not installed"));
        }
        self.scm.start_wait().map_err(|e| fail(EXIT_SERVICE_FAILED, io_kind(&e)))?;
        (self.say)("the service was started");
        Ok(())
    }

    /// Stops the installed Windows service if it is present.
    pub fn stop_service(&self) -> Result<(), Failure> {
        if !self.scm.stop().map_err(|e| fail(EXIT_SERVICE_FAILED, io_kind(&e)))? {
            return Err(fail(EXIT_NOT_INSTALLED, "the service is not installed"));
        }
        (self.say)("the service was stopped");
        Ok(())
    }

    /// Restarts the installed Windows service cleanly.
    pub fn restart_service(&self) -> Result<(), Failure> {
        self.stop_service()?;
        self.start_service()
    }

    pub fn run(&self, action: Action) -> Result<(), Failure> {
        match action {
            Action::Install => self.install(),
            Action::Update => self.update(),
            Action::Remove { adapters, data } => self.remove(adapters, data),
            Action::Start => self.start_service(),
            Action::Stop => self.stop_service(),
            Action::Restart => self.restart_service(),
        }
    }
}

/// `%ProgramData%\KikuLink`, where the Windows service keeps its data
pub(crate) fn service_data_dir() -> Option<PathBuf> {
    win_sys::service::program_data_dir().ok().map(|d| d.join(kikulink_core::paths::FOLDER_NAME))
}

/// Stops and removes the KikuLink Windows service and its Program Files
/// folder, leaving [`service_data_dir`] intact until the caller finishes
/// reading driver records from it.
pub(crate) fn remove_service_only() -> Result<(), Failure> {
    let target = win_sys::service_files::service_folder()
        .map_err(|e| fail(EXIT_FAILED, format!("Program Files is not known: {}", io_kind(&e))))?;
    let say = |s: &str| println!("{s}");
    let setup = Setup {
        source: PathBuf::new(),
        target,
        data: None,
        policy: Policy::Unchecked,
        verifier: &Authenticode,
        scm: &RealScm,
        folder: &ProtectedFolder,
        in_use: IN_USE_WAIT,
        say: &say,
    };
    setup.remove(false)
}

/// `--service-setup ...` (and stage 4's `--install-service` /
/// `--uninstall-service`): the exit code
pub fn run(args: &[String]) -> i32 {
    win_sys::console::attach_parent();
    let action = match parse(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\nusage: {SETUP_ARG} install|update|remove [{RESTORE_ADAPTERS_ARG}] [{REMOVE_DATA_ARG}]|start|stop|restart");
            return EXIT_ARGS;
        }
    };
    if !win_sys::elevation::is_elevated() {
        eprintln!(
            "{SETUP_ARG} requires administrator rights. Open the command prompt as an administrator and try again."
        );
        return EXIT_NOT_ELEVATED;
    }
    let say = |s: &str| println!("{s}");
    let source = match std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        Some(s) => s,
        None => {
            eprintln!("this program's folder is not known");
            return EXIT_FAILED;
        }
    };
    let target = match win_sys::service_files::service_folder() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("Program Files is not known: {}", io_kind(&e));
            return EXIT_FAILED;
        }
    };
    let data = service_data_dir();
    // Removing and runtime start/stop/restart copy no files: no signatures needed
    let policy = match action {
        Action::Remove { .. } | Action::Start | Action::Stop | Action::Restart => Policy::Unchecked,
        _ => match win_sys::authenticode::own_signature() {
            Ok(own) => Policy::from_own(&own),
            Err(e) => {
                eprintln!("this program's signature cannot be read: {}", io_kind(&e));
                return EXIT_SOURCE_UNTRUSTED;
            }
        },
    };
    let setup = Setup {
        source,
        target,
        data,
        policy,
        verifier: &Authenticode,
        scm: &RealScm,
        folder: &ProtectedFolder,
        adapters: &DriverHelper,
        in_use: IN_USE_WAIT,
        say: &say,
    };
    match setup.run(action) {
        Ok(()) => EXIT_OK,
        Err(f) => {
            eprintln!("{}", f.what);
            f.code
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::windows::process::CommandExt;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn arguments() {
        assert_eq!(parse(&a(&["install"])), Ok(Action::Install));
        assert_eq!(parse(&a(&["update"])), Ok(Action::Update));
        let remove = |adapters, data| Ok(Action::Remove { adapters, data });
        assert_eq!(parse(&a(&["remove"])), remove(false, false));
        assert_eq!(parse(&a(&["remove", "--remove-data"])), remove(false, true));
        assert_eq!(parse(&a(&["remove", "--restore-adapters"])), remove(true, false));
        assert_eq!(parse(&a(&["remove", "--restore-adapters", "--remove-data"])), remove(true, true));
        assert_eq!(parse(&a(&["remove", "--remove-data", "--restore-adapters"])), remove(true, true));
        assert!(parse(&a(&["remove", "--remove-data", "--remove-data"])).is_err());
        assert!(parse(&a(&["update", "--restore-adapters"])).is_err());
        assert_eq!(parse(&a(&["start"])), Ok(Action::Start));
        assert_eq!(parse(&a(&["stop"])), Ok(Action::Stop));
        assert_eq!(parse(&a(&["restart"])), Ok(Action::Restart));
        assert!(parse(&a(&["start", "extra"])).is_err());
        assert!(parse(&a(&["install", "--remove-data"])).is_err());
        assert!(parse(&a(&["remove", "--remove-data", "x"])).is_err());
        assert!(parse(&a(&[])).is_err());
        assert!(parse(&a(&["repair"])).is_err());
    }

    /// The release package (installer/build-release.ps1) puts these
    /// programs beside each other, and the installer ([Files]) installs the
    /// package as it is. Every program but the UI and its island must be
    /// copied to the service folder: a new program in the package fails
    /// this test until it is in [`SERVICE_PROGRAMS`] (or named here as
    /// UI-only).
    #[test]
    fn the_list_covers_the_packages_programs() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let ps1 = std::fs::read_to_string(root.join("installer/build-release.ps1")).unwrap();
        let line = ps1
            .lines()
            .find(|l| l.trim_start().starts_with("foreach ($name in ") && l.contains("'kikulink-core'"))
            .expect("the package's program list in build-release.ps1");
        let names: Vec<String> =
            line.split('\'').enumerate().filter(|(i, _)| i % 2 == 1).map(|(_, n)| format!("{n}.exe")).collect();
        assert!(names.len() >= 3, "{names:?}");
        for n in &names {
            if n == win_sys::service_files::UI_EXE || n == win_sys::service_files::ISLAND_EXE {
                assert!(!SERVICE_PROGRAMS.contains(&n.as_str()), "the UI stays in the user's folder");
            } else {
                assert!(SERVICE_PROGRAMS.contains(&n.as_str()), "{n} is in the package but not copied");
            }
        }
        // The licences go into the package as licenses\
        assert!(ps1.contains("$licDir = Join-Path $docDir 'licenses'"));
        // -DriverPackageDir puts KikuLink driver's package into driver\
        assert!(ps1.contains("$driverDir = Join-Path $pkgDir 'driver'"));
        assert!(SERVICE_DIRS.contains(&"driver"));
        // [Files] installs the package folder and nothing else beside it
        let iss = std::fs::read_to_string(root.join("installer/KikuLink.iss")).unwrap();
        let files: Vec<&str> = iss
            .split("\n[Files]")
            .nth(1)
            .unwrap()
            .lines()
            .skip(1)
            .take_while(|l| !l.trim_start().starts_with('['))
            .map(str::trim)
            .filter(|l| l.starts_with("Source:"))
            .collect();
        for f in &files {
            let ok = f.starts_with(r#"Source: "{#PkgDir}\*"; DestDir: "{app}""#) || f.contains("dontcopy");
            assert!(ok, "a new [Files] line: does the service need it? {f}");
        }
        assert!(!files.is_empty());
    }

    struct Dirs {
        root: PathBuf,
    }

    impl Dirs {
        fn new(tag: &str) -> Dirs {
            let root = std::env::temp_dir().join(format!("bc-setup-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("src/licenses/third-party")).unwrap();
            for (f, c) in [
                ("kikulink.exe", "ui"),
                ("kikulink-core.exe", "core v2"),
                ("kikulink-driver.exe", "driver v2"),
                ("licenses/README.txt", "readme"),
                ("licenses/third-party/x.txt", "x"),
            ] {
                std::fs::write(root.join("src").join(f), c).unwrap();
            }
            Dirs { root }
        }
        fn src(&self) -> PathBuf {
            self.root.join("src")
        }
        fn dst(&self) -> PathBuf {
            self.root.join("KikuLink Service")
        }
        fn data(&self) -> PathBuf {
            self.root.join("ProgramData-KikuLink")
        }
    }

    impl Drop for Dirs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    struct FakeVerifier(Signature);
    impl Verifier for FakeVerifier {
        fn check(&self, _: &File, _: &Path) -> io::Result<Signature> {
            Ok(self.0.clone())
        }
    }

    /// A per-file signature: the file's first bytes name its signer
    struct ByContent;
    impl Verifier for ByContent {
        fn check(&self, file: &File, _: &Path) -> io::Result<Signature> {
            let mut s = String::new();
            (&*file).read_to_string(&mut s)?;
            Ok(if s.starts_with("evil") { Signature::Valid(signer("EE")) } else { Signature::Valid(signer("AA")) })
        }
    }

    fn signer(t: &str) -> win_sys::authenticode::Signer {
        win_sys::authenticode::Signer { thumbprint: t.into(), subject: "Seiya Funaoka".into() }
    }

    #[derive(Default)]
    struct FakeScm {
        command_line: RefCell<Option<String>>,
        calls: RefCell<Vec<String>>,
        fail_start: bool,
        fail_create: bool,
    }

    impl Scm for FakeScm {
        fn command_line(&self) -> io::Result<Option<String>> {
            Ok(self.command_line.borrow().clone())
        }
        fn create(&self, c: &InstallConfig) -> io::Result<()> {
            self.calls.borrow_mut().push("create".into());
            if self.fail_create {
                return Err(io::Error::from_raw_os_error(1073));
            }
            *self.command_line.borrow_mut() = Some(c.command_line.clone());
            Ok(())
        }
        fn set_command_line(&self, c: &str) -> io::Result<()> {
            self.calls.borrow_mut().push(format!("set {c}"));
            *self.command_line.borrow_mut() = Some(c.into());
            Ok(())
        }
        fn start(&self) -> io::Result<()> {
            self.calls.borrow_mut().push("start".into());
            if self.fail_start { Err(io::Error::from_raw_os_error(1053)) } else { Ok(()) }
        }
        fn stop(&self) -> io::Result<bool> {
            self.calls.borrow_mut().push("stop".into());
            Ok(self.command_line.borrow().is_some())
        }
        fn delete(&self) -> io::Result<bool> {
            self.calls.borrow_mut().push("delete".into());
            Ok(self.command_line.borrow_mut().take().is_some())
        }
    }

    struct PlainFolder;
    impl Folder for PlainFolder {
        fn protect(&self, dir: &Path) -> io::Result<()> {
            std::fs::create_dir_all(dir)
        }
        fn secure_data(&self, dir: &Path) -> io::Result<win_sys::acl::MovedAside> {
            std::fs::create_dir_all(dir).map(|()| win_sys::acl::MovedAside::default())
        }
    }

    /// As [`PlainFolder`], with a data folder others could change (`Some`:
    /// how much of it), or that is a link
    struct UntrustedData(Option<win_sys::acl::MovedAside>);
    impl Folder for UntrustedData {
        fn protect(&self, dir: &Path) -> io::Result<()> {
            std::fs::create_dir_all(dir)
        }
        fn secure_data(&self, _: &Path) -> io::Result<win_sys::acl::MovedAside> {
            self.0.clone().ok_or_else(|| io::ErrorKind::InvalidInput.into())
        }
    }

    /// Records that others could have written never reach the elevated
    /// helper, and the data stays for a look at it
    #[test]
    fn untrusted_data_is_not_used() {
        let to = vec![PathBuf::from("set-aside-here")];
        let moved = win_sys::acl::MovedAside { folder: false, items: 1, to };
        for untrusted in [UntrustedData(Some(moved)), UntrustedData(None)] {
            let d = Dirs::new("untrusted-data");
            let records = kikulink_core::paths::driver_records_dir(&d.data());
            std::fs::create_dir_all(&records).unwrap();
            std::fs::write(records.join("a.json"), "{}").unwrap();
            std::fs::write(d.data().join("settings.json"), "{}").unwrap();
            let (scm, v) = (FakeScm::default(), FakeVerifier(Signature::Unsigned));
            let mut s = setup(&d, &scm, &v, Policy::Unchecked);
            s.folder = &untrusted;
            let said = RefCell::new(String::new());
            let say = |t: &str| said.borrow_mut().push_str(t);
            s.say = &say;
            // NoAdapters panics when the helper runs
            assert_eq!(s.remove(true, true).unwrap_err().code, EXIT_ADAPTERS_LEFT);
            assert!(records.join("a.json").is_file());
            // Where the data is, and what to do about the adapters
            assert_eq!(said.borrow().contains("set-aside-here"), untrusted.0.is_some());
            assert!(said.borrow().contains("Device Manager"));
            // Nothing is deleted in a folder that others may still change
            if untrusted.0.is_none() {
                assert_eq!(read(d.data().join("settings.json")), "{}");
                assert_eq!(s.remove(false, true).unwrap_err().code, EXIT_DATA_LEFT);
                assert_eq!(read(d.data().join("settings.json")), "{}");
            }
            let installed = s.install();
            match untrusted.0 {
                Some(_) => installed.unwrap(),
                None => assert_eq!(installed.unwrap_err().code, EXIT_TARGET_UNSAFE),
            }
        }
    }

    /// `--remove-data` takes what was moved aside earlier too, and nothing
    /// that a link with such a name leads to
    #[test]
    fn data_moved_aside_is_deleted_with_the_data() {
        let d = Dirs::new("set-aside");
        let beside = |tail: &str| d.root.join(format!("ProgramData-KikuLink.untrusted-{tail}"));
        for tail in ["1", "27", "mine"] {
            std::fs::create_dir_all(beside(tail).join("pairing")).unwrap();
            std::fs::write(beside(tail).join("pairing").join("link_keys.txt"), "x").unwrap();
        }
        let elsewhere = d.root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("theirs"), "x").unwrap();
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        for link in [beside("3"), beside("1").join("logs")] {
            let made = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .args([&link, &elsewhere])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .unwrap();
            assert!(made.status.success());
        }
        std::fs::write(beside("4"), "a file").unwrap();
        let (scm, v) = (FakeScm::default(), FakeVerifier(Signature::Unsigned));
        // Only when the data is to go
        setup(&d, &scm, &v, Policy::Unchecked).remove(false, false).unwrap();
        assert!(beside("1").is_dir());
        let mut s = setup(&d, &scm, &v, Policy::Unchecked);
        s.in_use = Duration::from_secs(10);
        s.remove(false, true).unwrap();
        assert!(!beside("1").exists() && !beside("27").exists());
        assert!(beside("mine").is_dir() && beside("4").is_file());
        assert_eq!(read(elsewhere.join("theirs")), "x");
        let _ = std::fs::remove_dir(beside("3"));
    }

    /// Many folders with something open in them do not add up their waits,
    /// and the others go meanwhile
    #[test]
    fn folders_moved_aside_share_one_deadline() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = Dirs::new("set-aside-in-use");
        let beside = |n: usize| d.root.join(format!("ProgramData-KikuLink.untrusted-{n}"));
        let mut open = Vec::new();
        for n in 1..=6 {
            std::fs::create_dir_all(beside(n)).unwrap();
            let file = beside(n).join("link_keys.txt");
            std::fs::write(&file, "x").unwrap();
            if n < 6 {
                // Nobody can delete it meanwhile
                open.push(std::fs::OpenOptions::new().read(true).share_mode(1).open(file).unwrap());
            }
        }
        let (scm, v) = (FakeScm::default(), FakeVerifier(Signature::Unsigned));
        let mut s = setup(&d, &scm, &v, Policy::Unchecked);
        s.in_use = Duration::from_secs(1);
        let started = Instant::now();
        assert_eq!(s.remove(false, true).unwrap_err().code, EXIT_DATA_LEFT);
        assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
        assert!(beside(1).is_dir() && !beside(6).exists());
        drop(open);
        s.remove(false, true).unwrap();
        assert!((1..=6).all(|n| !beside(n).exists()));
    }

    /// Once the time is over, no other folder is begun
    #[test]
    fn no_folder_is_begun_after_the_deadline() {
        let d = Dirs::new("set-aside-late");
        let folder = d.root.join("ProgramData-KikuLink.untrusted-1");
        std::fs::create_dir_all(&folder).unwrap();
        let (scm, v) = (FakeScm::default(), FakeVerifier(Signature::Unsigned));
        let mut s = setup(&d, &scm, &v, Policy::Unchecked);
        s.in_use = Duration::ZERO;
        assert_eq!(s.remove(false, true).unwrap_err().code, EXIT_DATA_LEFT);
        assert!(folder.is_dir());
    }

    /// A folder that cannot be opened may have pairing keys in it: it counts
    /// as left, and the exit code says so
    #[test]
    fn a_folder_moved_aside_that_cannot_be_opened_is_left() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let d = Dirs::new("set-aside-closed");
        let folder = d.root.join("ProgramData-KikuLink.untrusted-1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("link_keys.txt"), "x").unwrap();
        // Shared with nobody
        let open = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&folder)
            .unwrap();
        assert!(hold_folder(&folder).is_err());
        let said = RefCell::new(Vec::new());
        let say = |s: &str| said.borrow_mut().push(s.to_string());
        let (scm, v) = (FakeScm::default(), FakeVerifier(Signature::Unsigned));
        let mut s = setup(&d, &scm, &v, Policy::Unchecked);
        s.in_use = Duration::from_millis(500);
        s.say = &say;
        assert_eq!(s.remove(false, true).unwrap_err().code, EXIT_DATA_LEFT);
        assert!(said.borrow().iter().any(|l| l.starts_with("0 of 1 folders")), "{:?}", said.borrow());
        drop(open);
        s.remove(false, true).unwrap();
        assert!(!folder.exists());
    }

    /// The data folder is there, with its access rules, before the files are
    /// copied: nobody else can make it meanwhile. A failed installation takes
    /// it back, and removing never makes one.
    #[test]
    fn the_data_folder_is_made_before_the_files_are_copied() {
        struct Watched(PathBuf);
        impl Folder for Watched {
            fn protect(&self, dir: &Path) -> io::Result<()> {
                assert!(self.0.is_dir(), "the data folder comes first");
                std::fs::create_dir_all(dir)
            }
            fn secure_data(&self, dir: &Path) -> io::Result<win_sys::acl::MovedAside> {
                PlainFolder.secure_data(dir)
            }
        }
        for fail_create in [false, true] {
            let d = Dirs::new("data-first");
            let folder = Watched(d.data());
            let (scm, v) = (FakeScm { fail_create, ..FakeScm::default() }, FakeVerifier(Signature::Unsigned));
            let mut s = setup(&d, &scm, &v, Policy::Unchecked);
            s.folder = &folder;
            assert_eq!(s.install().is_err(), fail_create);
            assert_eq!(d.data().is_dir(), !fail_create);
            if fail_create {
                s.remove(false, true).unwrap();
                assert!(!d.data().exists());
            }
        }
    }

    /// While a folder's entries are deleted, nobody can put a link in its
    /// place or above it
    #[test]
    fn a_held_folder_stays_in_its_place() {
        let d = Dirs::new("held");
        let inner = d.data().join("a").join("b");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("file"), "x").unwrap();
        let held = hold_folder(&inner).unwrap();
        assert!(std::fs::rename(&inner, d.data().join("c")).is_err());
        assert!(std::fs::rename(d.data().join("a"), d.data().join("c")).is_err());
        // Its entries can go
        std::fs::remove_file(inner.join("file")).unwrap();
        drop(held);
        std::fs::rename(&inner, d.data().join("c")).unwrap();
        // Neither a file nor what is not there
        std::fs::write(d.data().join("file"), "x").unwrap();
        assert!(hold_folder(&d.data().join("file")).is_err());
        assert!(hold_folder(&inner).is_err());
    }

    /// The kept folder and what is in it stay, everything else goes, and no
    /// link is followed
    #[test]
    fn all_but_the_kept_folder_is_deleted() {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let d = Dirs::new("all-but");
        let (dir, elsewhere) = (d.data(), d.root.join("elsewhere"));
        let link = |at: &Path, to: &Path| {
            let made = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .args([at, to])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .unwrap();
            assert!(made.status.success());
        };
        let keep = dir.join("adapters").join("driver");
        for folder in [&keep, &dir.join("logs").join("old"), &elsewhere.join("driver")] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("record.json"), "x").unwrap();
        }
        std::fs::write(dir.join("settings.json"), "x").unwrap();
        std::fs::write(dir.join("adapters").join("other"), "x").unwrap();
        link(&dir.join("adapters").join("link"), &elsewhere);
        delete_all_but(&dir, &keep).unwrap();
        assert_eq!(read(keep.join("record.json")), "x");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(std::fs::read_dir(dir.join("adapters")).unwrap().count(), 1);
        assert_eq!(read(elsewhere.join("driver").join("record.json")), "x");
        // A link on the way to it: nothing is deleted
        std::fs::remove_dir_all(dir.join("adapters")).unwrap();
        link(&dir.join("adapters"), &elsewhere);
        std::fs::write(dir.join("settings.json"), "x").unwrap();
        assert!(delete_all_but(&dir, &keep).is_err());
        assert!(dir.join("settings.json").is_file());
        assert_eq!(read(elsewhere.join("driver").join("record.json")), "x");
        // Nothing to keep: all of it goes
        std::fs::remove_dir(dir.join("adapters")).unwrap();
        delete_all_but(&dir, &keep).unwrap();
        assert!(!dir.exists());
        assert!(elsewhere.join("driver").is_dir());
    }

    /// No test here changes a driver
    struct NoAdapters;
    impl Adapters for NoAdapters {
        fn restore(&self, _: &Path, _: &Path) -> io::Result<i32> {
            panic!("the driver helper was run")
        }
    }

    fn setup<'a>(d: &Dirs, scm: &'a FakeScm, v: &'a dyn Verifier, policy: Policy) -> Setup<'a> {
        Setup {
            source: d.src(),
            target: d.dst(),
            data: Some(d.data()),
            policy,
            verifier: v,
            scm,
            folder: &PlainFolder,
            adapters: &NoAdapters,
            in_use: Duration::ZERO,
            say: &|_| {},
        }
    }

    fn read(p: PathBuf) -> String {
        std::fs::read_to_string(p).unwrap_or_else(|_| "<none>".into())
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    out.push(name);
                }
                if e.path().is_dir() {
                    stack.push(e.path());
                }
            }
        }
        out
    }

    #[test]
    fn the_source_list_has_the_programs_and_the_licences() {
        let d = Dirs::new("list");
        let list = source_list(&d.src()).unwrap();
        let names: Vec<(String, bool)> = list.iter().map(|(p, b)| (p.display().to_string(), *b)).collect();
        assert_eq!(
            names,
            [
                ("kikulink-core.exe".to_string(), true),
                ("kikulink-driver.exe".to_string(), true),
                (r"licenses\README.txt".to_string(), false),
                (r"licenses\third-party\x.txt".to_string(), false),
            ]
        );
        // The UI is never copied
        assert!(!names.iter().any(|(n, _)| n == "kikulink.exe"));
        std::fs::remove_file(d.src().join("kikulink-driver.exe")).unwrap();
        assert_eq!(source_list(&d.src()).unwrap_err().code, EXIT_FILES_MISSING);
    }

    #[test]
    fn install_copies_checks_registers_and_starts() {
        let d = Dirs::new("install");
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        setup(&d, &scm, &v, Policy::Unchecked).install().unwrap();
        assert_eq!(read(d.dst().join("kikulink-core.exe")), "core v2");
        assert_eq!(read(d.dst().join("kikulink-driver.exe")), "driver v2");
        assert_eq!(read(d.dst().join(r"licenses\third-party\x.txt")), "x");
        assert!(!d.dst().join("kikulink.exe").exists());
        assert_eq!(*scm.calls.borrow(), ["create", "start"]);
        let cmd = scm.command_line.borrow().clone().unwrap();
        assert_eq!(cmd, format!("\"{}\" --service", d.dst().join("kikulink-core.exe").display()));
        assert!(leftovers(&d.dst()).is_empty(), "{:?}", leftovers(&d.dst()));
    }

    /// A release with KikuLink driver's package (build-release.ps1
    /// -DriverPackageDir): the helper of the service folder looks for it
    /// beside itself
    #[test]
    fn the_driver_package_follows_the_helper() {
        let d = Dirs::new("driver-package");
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        let files = ["kikulinkusb.inf", "kikulinkusb.sys", "kikulinkusb.cat"];
        // Installed from a release without the package: no folder
        setup(&d, &scm, &v, Policy::Unchecked).install().unwrap();
        assert!(!d.dst().join("driver").exists());
        // Updates bring it, and then replace it
        for version in ["v1", "v2"] {
            std::fs::create_dir_all(d.src().join("driver")).unwrap();
            for f in files {
                std::fs::write(d.src().join("driver").join(f), format!("{f} {version}")).unwrap();
            }
            setup(&d, &scm, &v, Policy::Unchecked).update().unwrap();
            for f in files {
                assert_eq!(read(d.dst().join("driver").join(f)), format!("{f} {version}"));
            }
            assert!(leftovers(&d.dst()).is_empty(), "{:?}", leftovers(&d.dst()));
        }
        let helper = d.dst().join(win_sys::service_files::DRIVER_EXE);
        let inf = win_sys::driver::BindingMethod::own_driver_inf_beside(&helper).unwrap();
        assert_eq!(read(inf), "kikulinkusb.inf v2");
        // Removing the service removes the package with it
        setup(&d, &scm, &v, Policy::Unchecked).remove(false, false).unwrap();
        assert!(!d.dst().exists());
    }

    #[test]
    fn install_over_the_stage_4_service_points_it_at_the_folder() {
        let d = Dirs::new("repoint");
        let old = r#""C:\Users\u\AppData\Local\KikuLink\kikulink-core.exe" --service"#.to_string();
        let scm = FakeScm { command_line: RefCell::new(Some(old)), ..Default::default() };
        let v = FakeVerifier(Signature::Unsigned);
        setup(&d, &scm, &v, Policy::Unchecked).install().unwrap();
        let calls = scm.calls.borrow();
        assert_eq!(calls[0], "stop");
        assert!(calls[1].starts_with("set \"") && calls[1].contains("KikuLink Service"), "{calls:?}");
        assert_eq!(calls[2], "start");
    }

    #[test]
    fn a_failed_start_undoes_the_install() {
        let d = Dirs::new("install-fail");
        let scm = FakeScm { fail_start: true, ..Default::default() };
        let v = FakeVerifier(Signature::Unsigned);
        let e = setup(&d, &scm, &v, Policy::Unchecked).install().unwrap_err();
        assert_eq!(e.code, EXIT_SERVICE_FAILED);
        assert_eq!(*scm.calls.borrow(), ["create", "start", "delete"]);
        assert!(scm.command_line.borrow().is_none());
        assert!(!d.dst().exists(), "the folder this run made is gone");
    }

    #[test]
    fn a_failed_registration_undoes_the_copy() {
        let d = Dirs::new("create-fail");
        let scm = FakeScm { fail_create: true, ..Default::default() };
        let v = FakeVerifier(Signature::Unsigned);
        assert_eq!(setup(&d, &scm, &v, Policy::Unchecked).install().unwrap_err().code, EXIT_SERVICE_FAILED);
        assert!(!d.dst().exists());
    }

    #[test]
    fn update_replaces_the_files_and_a_failed_start_puts_them_back() {
        let d = Dirs::new("update");
        let v = FakeVerifier(Signature::Unsigned);
        let scm = FakeScm::default();
        setup(&d, &scm, &v, Policy::Unchecked).install().unwrap();
        // Version 3 beside the tool
        std::fs::write(d.src().join("kikulink-core.exe"), "core v3").unwrap();
        let scm2 = FakeScm {
            command_line: RefCell::new(scm.command_line.borrow().clone()),
            fail_start: true,
            ..Default::default()
        };
        let e = setup(&d, &scm2, &v, Policy::Unchecked).update().unwrap_err();
        assert_eq!(e.code, EXIT_SERVICE_FAILED);
        assert_eq!(read(d.dst().join("kikulink-core.exe")), "core v2", "the old files are back");
        assert_eq!(*scm2.calls.borrow(), ["stop", "start", "start"], "and the old service is tried again");
        assert!(leftovers(&d.dst()).is_empty(), "{:?}", leftovers(&d.dst()));
        // Now it starts
        let scm3 = FakeScm { command_line: RefCell::new(scm.command_line.borrow().clone()), ..Default::default() };
        setup(&d, &scm3, &v, Policy::Unchecked).update().unwrap();
        assert_eq!(read(d.dst().join("kikulink-core.exe")), "core v3");
        assert_eq!(*scm3.calls.borrow(), ["stop", "start"]);
        assert!(leftovers(&d.dst()).is_empty());
    }

    #[test]
    fn update_needs_an_installed_service() {
        let d = Dirs::new("update-none");
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        assert_eq!(setup(&d, &scm, &v, Policy::Unchecked).update().unwrap_err().code, EXIT_NOT_INSTALLED);
        assert!(scm.calls.borrow().is_empty());
    }

    #[test]
    fn signatures_must_match_the_tools_own() {
        let d = Dirs::new("signed");
        let scm = FakeScm::default();
        let own = Policy::SameSigner(signer("AA"));
        // Same signer: copied
        setup(&d, &scm, &ByContent, own.clone()).install().unwrap();
        // A program replaced by one signed by someone else: refused before
        // anything changes
        std::fs::write(d.src().join("kikulink-driver.exe"), "evil driver").unwrap();
        let scm2 = FakeScm { command_line: RefCell::new(scm.command_line.borrow().clone()), ..Default::default() };
        let e = setup(&d, &scm2, &ByContent, own.clone()).update().unwrap_err();
        assert_eq!(e.code, EXIT_SOURCE_UNTRUSTED);
        assert!(scm2.calls.borrow().is_empty(), "the service was not even stopped");
        assert_eq!(read(d.dst().join("kikulink-driver.exe")), "driver v2");
        // Unsigned programs under a signed tool: refused
        let v = FakeVerifier(Signature::Unsigned);
        assert_eq!(setup(&d, &FakeScm::default(), &v, own.clone()).install().unwrap_err().code, EXIT_SOURCE_UNTRUSTED);
        let v = FakeVerifier(Signature::Invalid(-1));
        assert_eq!(setup(&d, &FakeScm::default(), &v, own).install().unwrap_err().code, EXIT_SOURCE_UNTRUSTED);
        // A tool whose own signature is broken trusts nothing
        let v = FakeVerifier(Signature::Valid(signer("AA")));
        assert_eq!(
            setup(&d, &FakeScm::default(), &v, Policy::Refuse).install().unwrap_err().code,
            EXIT_SOURCE_UNTRUSTED
        );
    }

    /// The file checked is the file copied: while the sources are open,
    /// nobody can write, rename or delete them
    #[test]
    fn sources_cannot_change_while_open() {
        let d = Dirs::new("locked");
        let list = source_list(&d.src()).unwrap();
        let sources = open_sources(&d.src(), &list, &Policy::Unchecked, &FakeVerifier(Signature::Unsigned)).unwrap();
        let core = d.src().join("kikulink-core.exe");
        assert!(std::fs::OpenOptions::new().write(true).open(&core).is_err(), "write");
        assert!(std::fs::rename(&core, d.src().join("moved.exe")).is_err(), "rename");
        assert!(std::fs::remove_file(&core).is_err(), "delete");
        assert_eq!(sources[0].data, b"core v2");
        drop(sources);
        assert!(std::fs::OpenOptions::new().write(true).open(&core).is_ok());
    }

    #[test]
    fn a_copy_that_differs_is_caught_and_cleaned_up() {
        let d = Dirs::new("differs");
        std::fs::create_dir_all(d.dst()).unwrap();
        let list = source_list(&d.src()).unwrap();
        let mut sources =
            open_sources(&d.src(), &list, &Policy::Unchecked, &FakeVerifier(Signature::Unsigned)).unwrap();
        // What was read once no longer matches the hash: stands for a copy
        // that came out different
        sources[1].sha256 = [0; 32];
        let e = stage(&d.dst(), &sources).err().unwrap();
        assert_eq!(e.code, EXIT_COPY_FAILED);
        assert!(leftovers(&d.dst()).is_empty());
        assert!(!d.dst().join("licenses").exists(), "folders it made are gone");
    }

    #[test]
    fn a_failed_rename_puts_everything_back() {
        let d = Dirs::new("rename");
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        setup(&d, &scm, &v, Policy::Unchecked).install().unwrap();
        std::fs::write(d.src().join("kikulink-core.exe"), "core v3").unwrap();
        std::fs::write(d.src().join("kikulink-driver.exe"), "driver v3").unwrap();
        // The driver is in use (open without delete sharing): its rename fails
        let hold = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new().read(true).share_mode(1).open(d.dst().join("kikulink-driver.exe")).unwrap()
        };
        let list = source_list(&d.src()).unwrap();
        let sources = open_sources(&d.src(), &list, &Policy::Unchecked, &v).unwrap();
        let staged = stage(&d.dst(), &sources).unwrap();
        assert_eq!(commit(staged, Duration::ZERO).err().unwrap().code, EXIT_COPY_FAILED);
        drop(hold);
        assert_eq!(read(d.dst().join("kikulink-core.exe")), "core v2", "the core went back");
        assert_eq!(read(d.dst().join("kikulink-driver.exe")), "driver v2");
        assert!(leftovers(&d.dst()).is_empty(), "{:?}", leftovers(&d.dst()));
    }

    /// A junction needs no administrator (mklink /J); a symbolic link
    /// would (or developer mode), so the junction stands for both
    fn junction(link: &Path, to: &Path) -> bool {
        use std::os::windows::process::CommandExt;
        // cmd.exe is a console program: started from a test process
        // without a console, it would open a terminal window on the
        // desktop (tests/service_setup.rs checks every such spawn)
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(to)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    #[test]
    fn links_in_or_as_the_target_are_refused() {
        let d = Dirs::new("reparse");
        let elsewhere = d.root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("keep.txt"), "keep").unwrap();
        // The target itself a junction
        assert!(junction(&d.dst(), &elsewhere), "mklink /J");
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        assert_eq!(setup(&d, &scm, &v, Policy::Unchecked).install().unwrap_err().code, EXIT_TARGET_UNSAFE);
        assert!(scm.calls.borrow().is_empty());
        assert_eq!(read(elsewhere.join("keep.txt")), "keep");
        assert!(leftovers(&elsewhere).is_empty());
        std::fs::remove_dir(d.dst()).unwrap();
        // A junction inside the target
        std::fs::create_dir_all(d.dst()).unwrap();
        assert!(junction(&d.dst().join("licenses"), &elsewhere));
        assert_eq!(check_target(&d.dst()).unwrap_err().code, EXIT_TARGET_UNSAFE);
        assert_eq!(setup(&d, &scm, &v, Policy::Unchecked).install().unwrap_err().code, EXIT_TARGET_UNSAFE);
        // Removing deletes the junction, not what it points to
        let removing = setup(&d, &scm, &v, Policy::Unchecked);
        removing.remove(false, false).unwrap();
        assert!(!d.dst().exists());
        assert_eq!(read(elsewhere.join("keep.txt")), "keep");
        // A data folder that is a junction is refused as a whole
        assert!(junction(&d.data(), &elsewhere));
        assert_eq!(setup(&d, &scm, &v, Policy::Unchecked).remove(false, true).unwrap_err().code, EXIT_DATA_LEFT);
        assert_eq!(read(elsewhere.join("keep.txt")), "keep");
        std::fs::remove_dir(d.data()).unwrap();
        // A source program that is a junction (folder) is refused
        std::fs::remove_file(d.src().join("kikulink-driver.exe")).unwrap();
        assert!(junction(&d.src().join("kikulink-driver.exe"), &elsewhere));
        assert_eq!(source_list(&d.src()).unwrap_err().code, EXIT_SOURCE_UNTRUSTED);
    }

    #[test]
    fn remove_stops_deletes_and_keeps_the_data_unless_asked() {
        let d = Dirs::new("remove");
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        setup(&d, &scm, &v, Policy::Unchecked).install().unwrap();
        std::fs::create_dir_all(d.data().join("logs")).unwrap();
        std::fs::write(d.data().join("logs/x.log"), "x").unwrap();
        let s = setup(&d, &scm, &v, Policy::Unchecked);
        s.remove(false, false).unwrap();
        assert!(!d.dst().exists());
        assert!(d.data().join("logs/x.log").exists());
        assert!(scm.command_line.borrow().is_none());
        assert_eq!(scm.calls.borrow()[2..], ["stop", "delete"]);
        // Again, with the data: nothing installed is fine
        s.remove(false, true).unwrap();
        assert!(!d.data().exists());
    }

    /// The driver helper as `remove --restore-adapters` runs it: what was
    /// still there at that moment, and the exit code to answer with
    struct FakeHelper<'a> {
        scm: &'a FakeScm,
        code: i32,
        ran: RefCell<Vec<(PathBuf, PathBuf)>>,
    }
    impl Adapters for FakeHelper<'_> {
        fn restore(&self, helper: &Path, records: &Path) -> io::Result<i32> {
            assert!(helper.is_file() && records.join("a.json").is_file());
            assert_eq!(self.scm.calls.borrow().last().unwrap(), "stop");
            assert!(self.scm.command_line.borrow().is_some(), "the service is still registered");
            self.ran.borrow_mut().push((helper.into(), records.into()));
            Ok(self.code)
        }
    }

    #[test]
    fn remove_gives_the_recorded_adapters_back_first() {
        for (code, expected) in [(0, None), (4, Some(EXIT_ADAPTERS_LEFT))] {
            let d = Dirs::new(&format!("restore-{code}"));
            let scm = FakeScm::default();
            let v = FakeVerifier(Signature::Unsigned);
            setup(&d, &scm, &v, Policy::Unchecked).install().unwrap();
            let records = d.data().join(r"adapters\driver");
            std::fs::create_dir_all(&records).unwrap();
            std::fs::write(records.join("a.json"), "{}").unwrap();
            std::fs::write(d.data().join("settings.json"), "{}").unwrap();
            std::fs::write(d.data().join(r"adapters\other.json"), "{}").unwrap();
            std::fs::create_dir_all(d.data().join(r"devices\x")).unwrap();
            let helper = FakeHelper { scm: &scm, code, ran: RefCell::default() };
            let mut s = setup(&d, &scm, &v, Policy::Unchecked);
            s.adapters = &helper;
            assert_eq!(s.remove(true, true).err().map(|f| f.code), expected);
            // The helper only administrators can replace
            assert_eq!(*helper.ran.borrow(), [(d.dst().join("kikulink-driver.exe"), records.clone())]);
            // Adapters left behind do not keep the service
            assert!(scm.command_line.borrow().is_none());
            assert!(!d.dst().exists());
            // Their records stay: they are what restores them later
            let left = |dir: &Path| -> Vec<PathBuf> {
                std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect()
            };
            if code == 0 {
                assert!(!d.data().exists());
            } else {
                assert_eq!(left(&d.data()), [d.data().join("adapters")]);
                assert_eq!(left(&d.data().join("adapters")), [records.as_path()]);
                assert_eq!(left(&records), [records.join("a.json")]);
            }
        }
    }

    #[test]
    fn without_records_or_the_argument_no_driver_changes() {
        let d = Dirs::new("no-restore");
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        let s = setup(&d, &scm, &v, Policy::Unchecked);
        // No records (NoAdapters panics when it is asked)
        s.install().unwrap();
        s.remove(true, false).unwrap();
        let records = d.data().join(r"adapters\driver");
        std::fs::create_dir_all(&records).unwrap();
        std::fs::write(records.join("a.json"), "{}").unwrap();
        // Not asked for: the records stay with the data
        s.install().unwrap();
        s.remove(false, false).unwrap();
        assert!(records.join("a.json").is_file());
        // Without the service folder's helper nothing is run in its place
        assert_eq!(s.remove(true, false).unwrap_err().code, EXIT_ADAPTERS_LEFT);
        assert!(records.join("a.json").is_file());
    }

    /// The move into the service (service_data) and the rule for
    /// settings.set agree: a settings file with everything on brings nothing
    /// that an ordinary client may not set, but for the exceptions named
    /// here
    #[test]
    fn the_move_brings_nothing_that_needs_an_administrator() {
        use kikulink_core::settings::Settings;
        crate::os::install();
        fn all_on(v: &mut serde_json::Value) {
            match v {
                serde_json::Value::Bool(b) => *b = true,
                serde_json::Value::Object(o) => o.values_mut().for_each(all_on),
                _ => {}
            }
        }
        let mut s = Settings { remote_sink: "10.0.0.1".into(), ..Settings::default() };
        s.pc_link.role = "receive".into();
        s.pc_link.host = "10.0.0.1".into();
        s.pc_link.mic_output = "x".into();
        s.dev_log.keep_days = 300;
        s.dev_debug.mtk_command = "01 02".into();
        s.dev_vendors.insert("oppo".into(), serde_json::from_str(r#"{"mode":"always"}"#).unwrap());
        s.shared_radio_adapter = "0A12:0001".into();
        s.bt_chip_pid = 0x8771;
        s.bt_chip_fw_stem = "rtl8761bu".into();
        s.afh = "6,11".into();
        let mut file = serde_json::to_value(&s).unwrap();
        all_on(&mut file);
        let moved =
            kikulink_core::service_data::check(session_host::migration::Item::Settings, file.to_string().as_bytes())
                .unwrap();
        let mut moved: Settings = serde_json::from_slice(&moved).unwrap();
        let fresh = Settings::default();
        let needs_admin =
            |s: &Settings| crate::state::admin_settings_change(&fresh, &crate::state::test_ipc_settings(s));
        assert!(needs_admin(&moved));
        assert!(!moved.debug_mode);
        // The two agree on every override: with all of them on in the
        // service, only the ones the move resets need an administrator
        let mut all = fresh.clone();
        all.dev_overrides = moved.dev_overrides;
        assert!(!needs_admin(&all));
        all.dev_overrides.packet_dump = true;
        assert!(needs_admin(&all));
        // Only shows a page, and only once an administrator turned developer
        // mode on
        assert!(moved.dev_features.peripherals);
        moved.dev_features.peripherals = false;
        assert!(!needs_admin(&moved));
        assert!(!moved.hid_host && !moved.own_driver && !moved.dev_overrides.packet_dump);
    }

    #[test]
    fn added_again_over_kept_data_the_users_files_are_copied_again() {
        let d = Dirs::new("readd");
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        let marker = d.data().join(kikulink_core::service_data::MARKER);
        std::fs::create_dir_all(d.data()).unwrap();
        std::fs::write(&marker, "{}").unwrap();
        // Installed over a running service: its data stays as it is
        *scm.command_line.borrow_mut() = Some("old".into());
        setup(&d, &scm, &v, Policy::Unchecked).install().unwrap();
        assert!(marker.exists());
        // Removed without its data, then added again: copied again
        let s = setup(&d, &scm, &v, Policy::Unchecked);
        s.remove(false, false).unwrap();
        s.install().unwrap();
        assert!(!marker.exists());
        assert!(d.data().join(kikulink_core::service_data::PENDING).exists());
    }

    #[test]
    fn leftovers_of_earlier_runs_are_cleaned_up() {
        let d = Dirs::new("leftovers");
        std::fs::create_dir_all(d.dst()).unwrap();
        std::fs::write(d.dst().join(".kikulink-core.exe.old-1234"), "old").unwrap();
        std::fs::write(d.dst().join(".kikulink-core.exe.new-99"), "half").unwrap();
        std::fs::write(d.dst().join("other.txt"), "kept").unwrap();
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        setup(&d, &scm, &v, Policy::Unchecked).install().unwrap();
        assert!(leftovers(&d.dst()).is_empty(), "{:?}", leftovers(&d.dst()));
        assert_eq!(read(d.dst().join("other.txt")), "kept");
    }

    #[test]
    fn the_tool_does_not_copy_onto_itself() {
        let d = Dirs::new("self");
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        let mut s = setup(&d, &scm, &v, Policy::Unchecked);
        s.target = d.src();
        assert_eq!(s.install().unwrap_err().code, EXIT_WRONG_FOLDER);
    }

    #[test]
    fn start_stop_and_restart_actions_use_scm() {
        let d = Dirs::new("lifecycle");
        let scm = FakeScm::default();
        let v = FakeVerifier(Signature::Unsigned);
        let s = setup(&d, &scm, &v, Policy::Unchecked);

        // Missing service returns EXIT_NOT_INSTALLED.
        assert_eq!(s.run(Action::Start).unwrap_err().code, EXIT_NOT_INSTALLED);
        assert_eq!(s.run(Action::Stop).unwrap_err().code, EXIT_NOT_INSTALLED);
        assert_eq!(s.run(Action::Restart).unwrap_err().code, EXIT_NOT_INSTALLED);

        *scm.command_line.borrow_mut() = Some("kikulink-core.exe --service".into());
        scm.calls.borrow_mut().clear();

        s.run(Action::Start).unwrap();
        s.run(Action::Stop).unwrap();
        s.run(Action::Restart).unwrap();
        assert_eq!(*scm.calls.borrow(), vec!["start", "stop", "stop", "start"]);
    }
}
