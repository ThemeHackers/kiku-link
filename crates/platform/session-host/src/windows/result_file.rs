//! The file that the elevated driver helper writes its result to.
//!
//! The helper writes as an administrator to a path it is given, so the path
//! must not lead anywhere else by the time it does. The file is made here,
//! under a name nobody can know before, and held open: while it is, neither
//! the file nor a folder above it can be moved, deleted or replaced, and the
//! helper gets the path with all links followed. The helper opens the file
//! when it starts, without making one, refuses a path that leads through a
//! link, and keeps it open until it has written
//! (`win_sys::handle_path::open_in_place`). So this process may end meanwhile.
//! Other accounts and the user's sandboxed programs have no access (the
//! result can hold link keys).
//!
//! What remains: BlueCaster runs as the user, so another program of the same
//! user can read the file and write to it, as to everything of BlueCaster
//! that is installed for one user. If this process ends before the helper has
//! opened the file, such a program can also put another file there, but only
//! one at this very path.

use std::fs::File;
use std::io::{self, Read as _, Seek as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

const PREFIX: &str = "bluecaster-driver-";
/// Longer than any run of the helper
const STALE: Duration = Duration::from_secs(24 * 60 * 60);

pub(super) struct ResultFile {
    dir: PathBuf,
    /// Where the open file is, for the helper
    pub(super) path: PathBuf,
    /// None once it is to be deleted
    file: Option<File>,
}

impl ResultFile {
    /// In a new folder of `parent`
    pub(super) fn new(parent: &Path) -> io::Result<ResultFile> {
        let dir = parent.join(format!("{PREFIX}{}", win_sys::pipe_peer::random_hex(16)?));
        let new = ResultFile::in_new(dir)?;
        remove_stale(parent, &new.dir, STALE);
        Ok(new)
    }

    /// In the new folder `dir`: an error if something has that name
    fn in_new(dir: PathBuf) -> io::Result<ResultFile> {
        const FILE_SHARE_READ_WRITE: u32 = 0x1 | 0x2;
        win_sys::acl::create_private_dir(&dir)?;
        let mut out = ResultFile { dir, path: PathBuf::new(), file: None };
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ_WRITE)
            .open(out.dir.join("result.json"))?;
        out.path = win_sys::handle_path::final_path(&file)?;
        out.file = Some(file);
        Ok(out)
    }

    /// What was written, read from the file that was made here
    pub(super) fn read(&mut self) -> String {
        let mut text = String::new();
        let read = self.file.as_mut().map(|f| f.rewind().and_then(|()| f.read_to_string(&mut text)));
        if let Some(Err(e)) = read {
            tracing::warn!("the driver helper's result could not be read ({})", e.kind());
        }
        text
    }
}

/// Deletes the folders of earlier processes that ended before they could,
/// once they are `age` old: named like `own` and of the same owner. One that
/// is still in use stays, as its file is open.
fn remove_stale(parent: &Path, own: &Path, age: Duration) {
    let ours = |name: &str| {
        name.strip_prefix(PREFIX).is_some_and(|r| r.len() == 32 && r.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let Ok(owner) = win_sys::acl::owner_sid(own) else { return };
    let mut removed = 0;
    for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
        let path = entry.path();
        // Of a link itself: not a folder
        let old = entry
            .metadata()
            .is_ok_and(|m| m.is_dir() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|e| e >= age)));
        if path != own
            && old
            && ours(&entry.file_name().to_string_lossy())
            && win_sys::acl::owner_sid(&path).is_ok_and(|o| o == owner)
            && std::fs::remove_dir_all(&path).is_ok()
        {
            removed += 1;
        }
    }
    if removed > 0 {
        tracing::debug!("{removed} result folders of earlier runs of the driver helper were deleted");
    }
}

impl Drop for ResultFile {
    fn drop(&mut self) {
        self.file = None;
        if let Err(e) = std::fs::remove_dir_all(&self.dir) {
            tracing::warn!("the driver helper's result file was not deleted ({})", e.kind());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bc-result-file-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_helper_writes_to_the_file_that_was_made() {
        let parent = temp("write");
        let (mut out, other) = (ResultFile::new(&parent).unwrap(), ResultFile::new(&parent).unwrap());
        assert_ne!(out.dir, other.dir);
        assert_eq!(out.read(), "");
        // As the helper does (bluecaster-driver's main), also when this
        // process no longer has it open
        let mut helper = win_sys::handle_path::open_in_place(&out.path).unwrap();
        std::io::Write::write_all(&mut helper, b"{\"exit_code\":0}").unwrap();
        assert_eq!(out.read(), "{\"exit_code\":0}");
        let file = out.file.take();
        drop(file);
        assert!(std::fs::remove_file(&out.path).is_err());
        assert!(std::fs::rename(&out.dir, parent.join("moved")).is_err());
        drop(helper);
        // Only the accounts that need it
        let dacl = win_sys::acl::dacl_sddl(&out.dir).unwrap();
        assert!(dacl.starts_with("D:P") && !dacl.contains(";BU)") && !dacl.contains(";WD)"), "{dacl}");
        drop((out, other));
        assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 0);
        std::fs::remove_dir(&parent).unwrap();
    }

    #[test]
    fn folders_of_ended_processes_go() {
        let parent = temp("stale");
        let named = |c: &str| parent.join(format!("{PREFIX}{}", c.repeat(32)));
        for dir in [named("a"), named("x"), parent.join(format!("{PREFIX}abc")), parent.join("other")] {
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("result.json"), "x").unwrap();
        }
        let in_use = ResultFile::new(&parent).unwrap();
        assert!(named("a").is_dir(), "a new one may be another process's");
        let own = ResultFile::new(&parent).unwrap();
        remove_stale(&parent, &own.dir, Duration::ZERO);
        assert!(!named("a").exists());
        assert!(named("x").is_dir() && parent.join("other").is_dir() && parent.join(format!("{PREFIX}abc")).is_dir());
        assert!(in_use.path.is_file() && own.path.is_file());
        drop((in_use, own));
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn nothing_takes_its_place() {
        let parent = temp("place");
        // Something with the name is not used
        let taken = parent.join("taken");
        std::fs::create_dir(&taken).unwrap();
        assert!(ResultFile::in_new(taken.clone()).is_err());
        assert!(taken.is_dir());
        let out = ResultFile::new(&parent).unwrap();
        assert!(std::fs::remove_file(&out.path).is_err());
        assert!(std::fs::rename(&out.path, parent.join("moved")).is_err());
        assert!(std::fs::rename(&out.dir, parent.join("moved")).is_err());
        assert!(std::fs::rename(&parent, parent.with_extension("moved")).is_err());
        drop(out);
        std::fs::remove_dir_all(&parent).unwrap();
    }
}
