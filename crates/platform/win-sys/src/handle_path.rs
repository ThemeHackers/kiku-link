//! Where an open file or folder is, whatever has its name by now

use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_NAME_NORMALIZED, GETFINALPATHNAMEBYHANDLE_FLAGS, GetFileInformationByHandle,
    GetFinalPathNameByHandleW, VOLUME_NAME_GUID,
};

/// The path of what `file` has open, with every link in it followed
/// (`\\?\C:\...`). On a volume that has neither a letter nor a folder:
/// `\\?\Volume{...}\...`, which opens the same.
pub fn final_path(file: &File) -> io::Result<PathBuf> {
    const ERROR_PATH_NOT_FOUND: i32 = 3;
    match path_of(file, FILE_NAME_NORMALIZED) {
        Err(e) if e.raw_os_error() == Some(ERROR_PATH_NOT_FOUND) => path_of(file, VOLUME_NAME_GUID),
        r => r,
    }
}

/// Opens the plain file `path`, which has to be there, for writing, and
/// keeps it and the folders above it in their places while it is open. A
/// link anywhere in `path` is an error, and so is a file that has another
/// name too: the file would not be the one that was meant.
pub fn open_in_place(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let file = File::options()
        .write(true)
        .share_mode(FILE_SHARE_READ_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let plain = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_lowercase();
    let meta = file.metadata()?;
    if !meta.is_file() || plain(&final_path(&file)?) != plain(&std::path::absolute(path)?) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "there is a link in the path"));
    }
    if names(&file)? != 1 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the file has another name too"));
    }
    Ok(file)
}

/// How many names (hard links) the open file has
fn names(file: &File) -> io::Result<u32> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: an open handle and a structure that is written
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }?;
    Ok(info.nNumberOfLinks)
}

fn path_of(file: &File, form: GETFINALPATHNAMEBYHANDLE_FLAGS) -> io::Result<PathBuf> {
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: an open handle and a buffer passed with its length
        let n = unsafe { GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut buf, form) };
        match n as usize {
            0 => return Err(io::Error::last_os_error()),
            n if n < buf.len() => return Ok(std::ffi::OsString::from_wide(&buf[..n]).into()),
            // The length it needs, with the NUL
            n => buf.resize(n + 1, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_is_of_the_open_file() {
        let dir = std::env::temp_dir().join(format!("bc-handle-path-{}", std::process::id()));
        // Longer than the first buffer
        let deep = (0..12).fold(dir.clone(), |d, _| d.join("a-folder-with-a-rather-long-name-of-fifty-characters"));
        let deep = std::path::Path::new(r"\\?\").join(deep);
        for folder in [&dir, &deep] {
            std::fs::create_dir_all(folder).unwrap();
            let path = folder.join("file");
            let file = File::create(&path).unwrap();
            assert_eq!(final_path(&file).unwrap(), std::fs::canonicalize(&path).unwrap());
        }
        std::fs::remove_dir_all(std::path::Path::new(r"\\?\").join(&dir)).unwrap();
    }

    #[test]
    fn a_volume_without_a_letter_has_a_path_too() {
        // As the caller has it: with every link and short name followed
        let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let path = temp.join(format!("bc-volume-path-{}", std::process::id()));
        std::fs::write(&path, "x").unwrap();
        let form = path_of(&File::open(&path).unwrap(), VOLUME_NAME_GUID).unwrap();
        assert!(form.to_string_lossy().starts_with(r"\\?\Volume{"), "{}", form.display());
        drop(open_in_place(&path).unwrap());
        assert_eq!(std::fs::read_to_string(&form).unwrap(), "x");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_file_to_write_is_not_reached_through_a_link() {
        use std::os::windows::fs::OpenOptionsExt;
        // As the caller has it: with every link followed
        let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = temp.join(format!("bc-in-place-{}", std::process::id()));
        let (real, link) = (dir.join("real"), dir.join("link"));
        std::fs::create_dir_all(&real).unwrap();
        std::fs::create_dir_all(&link).unwrap();
        std::fs::write(real.join("file"), "x").unwrap();
        // Not there: not made. A folder: no
        assert!(open_in_place(&real.join("other")).is_err() && !real.join("other").exists());
        assert!(open_in_place(&real).is_err());
        let file = open_in_place(&real.join("file")).unwrap();
        assert!(std::fs::remove_file(real.join("file")).is_err());
        assert!(std::fs::rename(&real, dir.join("moved")).is_err());
        drop(file);
        // Under two names, by either; under one again
        std::fs::hard_link(real.join("file"), real.join("again")).unwrap();
        for name in ["file", "again"] {
            assert_eq!(open_in_place(&real.join(name)).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
        std::fs::remove_file(real.join("again")).unwrap();
        assert!(open_in_place(&real.join("file")).is_ok());
        let folder = File::options().write(true).read(true).custom_flags(0x0220_0000).open(&link).unwrap();
        assert!(make_link(&folder, std::path::Path::new(real.to_str().unwrap().trim_start_matches(r"\\?\"))));
        drop(folder);
        assert_eq!(std::fs::read_to_string(link.join("file")).unwrap(), "x");
        let e = open_in_place(&link.join("file")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Makes the open folder a link to `to` in its place
    fn make_link(folder: &File, to: &std::path::Path) -> bool {
        use windows::Win32::System::IO::DeviceIoControl;
        const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
        const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
        let target: Vec<u16> = format!(r"\??\{}", to.display()).encode_utf16().collect();
        let len = (target.len() * 2) as u16;
        let mut data = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
        for v in [8 + len + 4, 0, 0, len, len + 2, 0].into_iter().chain(target).chain([0, 0]) {
            data.extend(v.to_le_bytes());
        }
        // SAFETY: an open handle; the input with its length, no output
        unsafe {
            DeviceIoControl(
                HANDLE(folder.as_raw_handle()),
                FSCTL_SET_REPARSE_POINT,
                Some(data.as_ptr().cast()),
                data.len() as u32,
                None,
                0,
                None,
                None,
            )
        }
        .is_ok()
    }

    /// What the service set-up relies on when it empties a folder: an open
    /// handle does not stop an empty folder from becoming a link, something
    /// in the folder does
    #[test]
    fn a_folder_with_something_in_it_does_not_become_a_link() {
        use std::os::windows::fs::OpenOptionsExt;
        let open = |p: &std::path::Path, share: u32, write: bool| {
            const FLAGS: u32 = 0x0220_0000; // backup semantics, open the link itself
            std::fs::OpenOptions::new().read(true).write(write).share_mode(share).custom_flags(FLAGS).open(p).unwrap()
        };
        let dir = std::env::temp_dir().join(format!("bc-becomes-link-{}", std::process::id()));
        let (folder, child, elsewhere) = (dir.join("folder"), dir.join("folder").join("child"), dir.join("elsewhere"));
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        // Shared for reading and writing, not for deleting
        let (_held, held_child) = (open(&folder, 3, false), open(&child, 3, false));
        let theirs = open(&folder, 7, true);
        assert!(!make_link(&theirs, &elsewhere));
        assert!(std::fs::remove_dir(&child).is_err());
        assert!(std::fs::rename(&child, dir.join("moved")).is_err());
        drop(held_child);
        std::fs::remove_dir(&child).unwrap();
        assert!(make_link(&theirs, &elsewhere));
        drop((_held, theirs));
        std::fs::remove_dir(&folder).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
