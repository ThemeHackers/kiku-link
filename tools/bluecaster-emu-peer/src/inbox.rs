//! The directory files are received into, and their names there.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A file has a temporary name until it is complete; an existing file is
/// never overwritten.
pub struct Inbox {
    pub folder: PathBuf,
    pub max_size: u64,
    /// What arrived
    pub files: Vec<Value>,
    parts: u32,
}

/// A file that is still coming in
pub struct IncomingFile {
    /// As the sender gave it, and as it is stored
    pub sent_name: String,
    pub name: String,
    pub kind: Option<String>,
    pub announced: Option<u64>,
    pub size: u64,
    hash: Sha256,
    started: Instant,
    part: PathBuf,
    file: File,
}

pub fn checksum(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

impl Inbox {
    pub fn new(folder: PathBuf, max_size: u64) -> io::Result<Inbox> {
        std::fs::create_dir_all(&folder)?;
        Ok(Inbox { folder, max_size, files: Vec::new(), parts: 0 })
    }

    pub fn open(&mut self) -> io::Result<IncomingFile> {
        self.parts += 1;
        let part = self.folder.join(format!(".incoming-{}-{}.part", std::process::id(), self.parts));
        Ok(IncomingFile {
            sent_name: String::new(),
            name: safe_name(""),
            kind: None,
            announced: None,
            size: 0,
            hash: Sha256::new(),
            started: Instant::now(),
            file: OpenOptions::new().write(true).create_new(true).open(&part)?,
            part,
        })
    }

    /// Moves a complete file to its name, or to "name (n)", and tells about it
    pub fn place(&mut self, file: IncomingFile) -> io::Result<Value> {
        let IncomingFile { sent_name, name, kind, announced, size, hash, started, part, file } = file;
        drop(file);
        let path = self.claim(&name).inspect_err(|_| _ = std::fs::remove_file(&part))?;
        std::fs::rename(&part, &path)?;
        let about = json!({
            "name": path.file_name().map(|n| n.to_string_lossy()),
            "sent_name": sent_name,
            "type": kind,
            "size": size,
            "announced_size": announced,
            "sha256": checksum(hash),
            "path": path.to_string_lossy(),
            "seconds": rounded(started.elapsed().as_secs_f64()),
        });
        self.files.push(about.clone());
        Ok(about)
    }

    /// Creates an empty file with a free name: a rename alone would overwrite
    fn claim(&self, name: &str) -> io::Result<PathBuf> {
        let (stem, extension) = split_extension(name);
        for n in 0..10_000 {
            let name = if n == 0 { name.to_string() } else { format!("{stem} ({n}){extension}") };
            let path = self.folder.join(name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("no free file name"))
    }
}

impl IncomingFile {
    pub fn set_name(&mut self, sent: String) {
        self.name = safe_name(&sent);
        self.sent_name = sent;
    }

    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.file.write_all(data)?;
        self.hash.update(data);
        self.size += data.len() as u64;
        Ok(())
    }

    pub fn discard(self) {
        drop(self.file);
        let _ = std::fs::remove_file(&self.part);
    }
}

pub fn rounded(seconds: f64) -> f64 {
    (seconds * 1e3).round() / 1e3
}

/// The extension with its dot; a name that starts with its only dot has none
fn split_extension(name: &str) -> (&str, &str) {
    let dot = name.rfind('.').filter(|dot| name[..*dot].chars().any(|c| c != '.'));
    name.split_at(dot.unwrap_or(name.len()))
}

/// The start of a text, at most `length` bytes of it
fn cut(text: &str, length: usize) -> &str {
    let end = (0..=length.min(text.len())).rev().find(|end| text.is_char_boundary(*end));
    &text[..end.unwrap_or(0)]
}

/// A file name for this directory, made from the one the sender gave: no
/// path, and no characters or names that Windows treats specially
pub fn safe_name(sent: &str) -> String {
    let name = sent.rsplit(['/', '\\']).next().unwrap_or_default();
    let special = |c: char| {
        // Control characters, those that change the direction of text, and
        // what Windows does not allow
        c.is_control()
            || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
            || "<>:\"|?*".contains(c)
    };
    let name: String = name.chars().map(|c| if special(c) { '_' } else { c }).collect();
    let mut name = name.trim_matches(' ').trim_end_matches(['.', ' ']).to_string();
    if is_reserved(&name) {
        name.insert(0, '_');
    }
    let (stem, extension) = split_extension(&name);
    let extension = cut(extension, 40);
    // File systems count 255 bytes or 255 units of UTF-16
    let name = format!("{}{extension}", cut(stem, 200 - extension.len()));
    let name = name.trim_end_matches(['.', ' ']);
    if name.is_empty() { "unnamed".into() } else { name.into() }
}

/// Device names Windows reserves, whatever the extension
fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_lowercase();
    let port = |start: &str| {
        let number = stem.strip_prefix(start).map(|n| n.chars().collect::<Vec<char>>());
        matches!(number.as_deref(), Some(['0'..='9' | '\u{B9}' | '\u{B2}' | '\u{B3}']))
    };
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$") || port("com") || port("lpt")
}

/// A path below a directory. None: outside of it
pub fn inside(folder: &Path, path: &str) -> Option<PathBuf> {
    use std::path::Component;
    let path = Path::new(path);
    let mut parts = path.components();
    parts.all(|c| matches!(c, Component::Normal(_) | Component::CurDir)).then(|| folder.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_made_safe() {
        let cases = [
            ("a.txt", "a.txt"),
            ("../../a.txt", "a.txt"),
            ("C:\\x\\a.txt", "a.txt"),
            ("..", "unnamed"),
            ("", "unnamed"),
            ("dir/", "unnamed"),
            ("a.txt:stream", "a.txt_stream"),
            ("CON", "_CON"),
            ("nul.txt", "_nul.txt"),
            ("com1 .txt", "_com1 .txt"),
            ("lpt\u{B2}", "_lpt\u{B2}"),
            ("console.txt", "console.txt"),
            ("com12.txt", "com12.txt"),
            ("a. . ", "a"),
            ("\0\n", "__"),
            ("写真.jpg", "写真.jpg"),
            ("gpj\u{202E}.exe", "gpj_.exe"),
        ];
        for (sent, expected) in cases {
            assert_eq!(safe_name(sent), expected, "{sent:?}");
        }
        let long = safe_name(&("写".repeat(300) + ".jpg"));
        assert!(long.ends_with(".jpg") && long.len() <= 204);
        assert!(safe_name(&("a.".to_string() + &"x".repeat(500))).len() <= 204);
    }

    #[test]
    fn paths_stay_inside() {
        let folder = Path::new("files");
        assert_eq!(inside(folder, "received/a"), Some(folder.join("received/a")));
        assert_eq!(inside(folder, "./a"), Some(folder.join("./a")));
        for outside in ["..", "a/../../b", "/etc"] {
            assert_eq!(inside(folder, outside), None, "{outside}");
        }
        #[cfg(windows)]
        assert_eq!(inside(folder, "C:x"), None);
    }

    #[test]
    fn a_file_never_replaces_another() {
        let folder = std::env::temp_dir().join(format!("bluecaster-emu-peer-inbox-{}", std::process::id()));
        let mut inbox = Inbox::new(folder.clone(), 100).unwrap();
        for expected in ["a.txt", "a (1).txt", "a (2).txt"] {
            let mut file = inbox.open().unwrap();
            file.set_name("a.txt".into());
            file.write(expected.as_bytes()).unwrap();
            let about = inbox.place(file).unwrap();
            assert_eq!(about["name"], expected);
            assert_eq!(std::fs::read_to_string(folder.join(expected)).unwrap(), expected);
        }
        assert_eq!(inbox.files.len(), 3);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
