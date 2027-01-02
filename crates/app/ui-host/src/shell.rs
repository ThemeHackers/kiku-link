//! Opening web pages, folders and files, saving a text file the user
//! names, and what the window reads from Windows (accent colours, the
//! licence texts' folder). They check their arguments: opening URLs or
//! paths is limited to what the screens need.

use std::path::{Path, PathBuf};

use serde::Serialize;
#[cfg(windows)]
use tokio::sync::oneshot;

use crate::system;

/// Opens a web page in the user's browser (https only)
pub fn open_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("only https URLs are opened".into());
    }
    system::open(url.as_ref()).map_err(|e| e.to_string())
}

/// Opens a folder in Explorer (the settings folder), creating it first if it
/// is not there yet, as v1's Open Config Folder did (the firmware files go
/// there before anything else wrote to it). Folders only: a file path would
/// run the file's program.
pub fn open_folder(path: &Path) -> Result<(), String> {
    let shown = path.display();
    if !path.is_absolute() {
        return Err(format!("{shown} is not a folder"));
    }
    if !path.exists() {
        std::fs::create_dir_all(path).map_err(|e| format!("{shown}: {e}"))?;
    }
    if !path.is_dir() {
        return Err(format!("{shown} is not a folder"));
    }
    system::open(path.as_os_str()).map_err(|e| e.to_string())
}

/// Shows a file selected in Explorer (an HCI capture)
pub fn reveal_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || !path.exists() {
        return Err(format!("{} does not exist", path.display()));
    }
    system::reveal(path).map_err(|e| e.to_string())
}

/// Longest text [`write_text`] writes and [`read_text`] reads
const SAVE_TEXT_MAX: usize = 1 << 20;

/// A file name to suggest in the Save dialog (no folder in it) and a text
/// short enough (an exported EQ)
pub fn check_save(name: &str, text: &str) -> Result<(), String> {
    if text.len() > SAVE_TEXT_MAX || name.is_empty() || name.contains(['\\', '/', ':']) {
        return Err("not a file name, or too long".into());
    }
    Ok(())
}

/// Writes `text` to the file the user picked in the Save dialog. Only
/// there: the caller names no path of its own. Blocks: not on the window's
/// thread.
pub fn write_text(path: &Path, text: &str) -> Result<(), String> {
    if text.len() > SAVE_TEXT_MAX {
        return Err("the text is too long".into());
    }
    std::fs::write(path, text).map_err(|e| e.to_string())?;
    tracing::info!("text file saved ({} bytes)", text.len());
    Ok(())
}

/// Reads the text file the user picked in the Open dialog (an EQ to
/// import); a file over [`SAVE_TEXT_MAX`] is refused. Blocks as
/// [`write_text`] does.
pub fn read_text(path: &Path) -> Result<String, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > SAVE_TEXT_MAX as u64 {
        return Err("the file is too large".to_owned());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    tracing::info!("text file read ({} bytes)", bytes.len());
    Ok(decode_text(&bytes))
}

/// Asks in Windows' Save As dialog where a file goes (a settings backup,
/// an exported EQ): `name` suggested, `extension` (without the dot) added
/// to a name typed without one -> the path, None when cancelled. `owner`:
/// the window's HWND (0: none), so that the dialog is modal to it. The
/// dialog runs on a thread of its own; the window's event loop runs on,
/// and the answer comes on the receiver. The other systems' dialogs are
/// the toolkit's (the window's os/portable/system.rs).
#[cfg(windows)]
pub fn pick_save_path(
    owner: isize,
    name: String,
    extension: &'static str,
) -> oneshot::Receiver<Result<Option<PathBuf>, String>> {
    pick(move || system::save_file(owner, &name, extension))
}

/// Asks in Windows' Open dialog for a file of `extension` (a settings
/// backup, an EQ to import) -> its path, None when cancelled. Runs as
/// [`pick_save_path`]'s dialog does.
#[cfg(windows)]
pub fn pick_open_path(owner: isize, extension: &'static str) -> oneshot::Receiver<Result<Option<PathBuf>, String>> {
    pick(move || system::open_file(owner, extension))
}

/// The folder a Save dialog of the other systems opens in: the user's
/// Documents, their home folder without one
#[cfg(not(windows))]
pub fn save_folder() -> PathBuf {
    save_folder_in(std::env::var_os("HOME").map(PathBuf::from))
}

#[cfg(any(not(windows), test))]
fn save_folder_in(home: Option<PathBuf>) -> PathBuf {
    let Some(home) = home.filter(|h| h.is_absolute()) else { return PathBuf::from("/") };
    let documents = home.join("Documents");
    if documents.is_dir() { documents } else { home }
}

/// The file a Save dialog of the other systems answered with, with
/// `extension` (without the dot) added to a name typed without one, as
/// Windows' dialog does. The dialog asked before replacing the file of the
/// name typed, not the one with the extension: if that one is there
/// (`exists`), the name stays as typed, so that nothing is replaced unasked.
#[cfg(any(not(windows), test))]
pub fn with_extension(path: PathBuf, extension: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    if path.extension().is_some_and(|e| !e.is_empty()) {
        return path;
    }
    let named = path.with_extension(extension);
    if exists(&named) { path } else { named }
}

/// A text file's contents: UTF-16 with its byte order mark (as Notepad may
/// save it), else UTF-8 (a BOM dropped, anything invalid replaced)
fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |be: bool| -> String {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| if be { u16::from_be_bytes(*c) } else { u16::from_le_bytes(*c) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, ..] => utf16(false),
        [0xFE, 0xFF, ..] => utf16(true),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(windows)]
fn pick(
    dialog: impl FnOnce() -> Result<Option<PathBuf>, String> + Send + 'static,
) -> oneshot::Receiver<Result<Option<PathBuf>, String>> {
    let (tx, rx) = oneshot::channel();
    let spawned = std::thread::Builder::new().name("file-dialog".into()).spawn(move || {
        let _ = tx.send(dialog());
    });
    if let Err(e) = spawned {
        tracing::warn!("cannot start the file dialog's thread: {e}");
    }
    rx
}

/// The licence texts next to the programs (installer and portable zip,
/// installer/build-release.ps1); None in a development build
pub fn licenses_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.join("licenses");
    dir.is_dir().then_some(dir)
}

/// The system's accent colour for each theme ("#rrggbb")
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Accent {
    pub light: String,
    pub dark: String,
}

/// The system's accent colours (read again when the window gets the focus, so
/// a change in its settings shows); None keeps the UI's default
pub fn accent_colors() -> Option<Accent> {
    system::accent_colors()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Refused before anything opens
    #[test]
    fn only_https_pages_absolute_folders_and_existing_files() {
        assert!(open_url("http://example.invalid/").is_err());
        assert!(open_url("file:///C:/Windows/notepad.exe").is_err());
        assert!(open_url("C:\\Windows\\notepad.exe").is_err());
        assert!(open_folder(Path::new("relative\\folder")).is_err());
        // A file, not a folder
        let exe = std::env::current_exe().unwrap();
        assert!(open_folder(&exe).is_err());
        assert!(reveal_path(Path::new("relative.txt")).is_err());
        assert!(reveal_path(&exe.with_file_name("no-such-file-ui-host.txt")).is_err());
    }

    #[test]
    fn save_names_carry_no_folder() {
        assert!(check_save("eq.txt", "text").is_ok());
        assert!(check_save("", "text").is_err());
        assert!(check_save("..\\eq.txt", "text").is_err());
        assert!(check_save("C:eq.txt", "text").is_err());
        assert!(check_save("eq.txt", &"x".repeat(SAVE_TEXT_MAX + 1)).is_err());
    }

    #[test]
    fn a_picked_text_file_is_written_and_read_back() {
        let dir = std::env::temp_dir().join(format!("ui-host-text-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("eq.txt");
        write_text(&path, "Preamp: -1 dB").unwrap();
        assert_eq!(read_text(&path).unwrap(), "Preamp: -1 dB");
        // As Notepad may save it
        std::fs::write(&path, b"\xFF\xFEP\0K\0").unwrap();
        assert_eq!(read_text(&path).unwrap(), "PK");
        // Too long: nothing is written, and such a file is not read
        assert!(write_text(&path, &"x".repeat(SAVE_TEXT_MAX + 1)).is_err());
        assert_eq!(read_text(&path).unwrap(), "PK");
        std::fs::write(&path, vec![b'x'; SAVE_TEXT_MAX + 1]).unwrap();
        assert!(read_text(&path).is_err());
        assert!(read_text(&dir.join("missing.txt")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_save_dialog_opens_in_documents_or_the_home_folder() {
        let home = std::env::temp_dir().join(format!("ui-host-home-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(save_folder_in(Some(home.clone())), home);
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        assert_eq!(save_folder_in(Some(home.clone())), home.join("Documents"));
        // No home folder known, or not a full path
        assert_eq!(save_folder_in(None), PathBuf::from("/"));
        assert_eq!(save_folder_in(Some(PathBuf::from("relative"))), PathBuf::from("/"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_name_typed_without_an_extension_gets_one() {
        let named = |typed: &str| with_extension(PathBuf::from(typed), "zip", |_| false);
        assert_eq!(named("/d/backup"), PathBuf::from("/d/backup.zip"));
        assert_eq!(named("/d.x/my backup."), PathBuf::from("/d.x/my backup.zip"));
        // One of the user's own stays
        for typed in ["/d/backup.zip", "/d/backup.ZIP", "/d/backup.old"] {
            assert_eq!(named(typed), PathBuf::from(typed));
        }
        // The dialog did not ask about this file
        let there = |p: &Path| p == Path::new("/d/backup.zip");
        assert_eq!(with_extension("/d/backup".into(), "zip", there), PathBuf::from("/d/backup"));
    }

    #[test]
    fn reads_text_in_utf8_or_utf16_with_its_mark() {
        assert_eq!(decode_text(b"Preamp: -1 dB"), "Preamp: -1 dB");
        assert_eq!(decode_text(b"\xEF\xBB\xBFPK"), "PK");
        assert_eq!(decode_text(b"\xFF\xFEP\0K\0"), "PK");
        assert_eq!(decode_text(b"\xFE\xFF\0P\0K"), "PK");
        assert_eq!(decode_text(b""), "");
    }
}
