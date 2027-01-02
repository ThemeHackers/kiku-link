//! Crash reports of a panic on other systems than Windows (there
//! win_sys::crash writes them, with a minidump): a short text file in
//! `logs/crash/`, named and laid out as Windows' so that the core lists it
//! and the diagnostic bundle takes it in the same way.
//!
//! File: `<dir>/<prefix>-YYYYMMDD-HHMMSS-mmm.txt`; the last [`KEEP`] of a
//! prefix are kept. Only panics: a crash in native code (a signal) leaves no
//! report, the system's own crash reporter has it.
//!
//! The user's home folder is written as `~`. A panic's message or the paths
//! in a backtrace can name it.
//!
//! The window process (ui-host) compiles this file too (`#[path]`), so it
//! uses only std and time.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

/// Reports kept per prefix (as win_sys::crash)
pub const KEEP: usize = 5;
/// Reports written per process run at most (a panic loop writes no more)
const MAX_PER_RUN: u32 = 3;

/// Where one process's reports go, and what they say of it
#[derive(Debug)]
pub struct Reports {
    dir: PathBuf,
    prefix: String,
    /// "bluecaster-core 3.2.0", the first line
    about: String,
    /// The system ("macOS 15.1, build 24B83")
    os: String,
    home: Option<String>,
    written: AtomicU32,
}

static REPORTS: OnceLock<Reports> = OnceLock::new();

/// [`write`] puts its reports in `dir` from now on. Call once, early in main.
pub fn install(dir: &Path, prefix: &str, about: &str, os: &str) {
    let home = std::env::var("HOME").ok();
    let _ = REPORTS.set(Reports::new(dir, prefix, about, os, home));
}

/// Writes a report of a panic: `reason` with `details` (a backtrace) -> its
/// file. None if [`install`] was not called, the run's reports are used up,
/// or writing failed.
pub fn write(reason: &str, details: &str) -> Option<PathBuf> {
    REPORTS.get()?.write(reason, details)
}

impl Reports {
    /// `home`: the user's home folder, which no report names
    pub fn new(dir: &Path, prefix: &str, about: &str, os: &str, home: Option<String>) -> Reports {
        Reports {
            dir: dir.to_path_buf(),
            prefix: prefix.into(),
            about: about.into(),
            os: os.into(),
            home,
            written: AtomicU32::new(0),
        }
    }

    /// See [`write`]
    pub fn write(&self, reason: &str, details: &str) -> Option<PathBuf> {
        if self.written.fetch_add(1, Ordering::Relaxed) >= MAX_PER_RUN {
            return None;
        }
        std::fs::create_dir_all(&self.dir).ok()?;
        let path = self.dir.join(format!("{}-{}.txt", self.prefix, stamp()));
        std::fs::write(&path, self.text(reason, details)).ok()?;
        prune(&self.dir, &self.prefix);
        Some(path)
    }

    /// The third line is the reason: the core shows it (its crashes.rs)
    fn text(&self, reason: &str, details: &str) -> String {
        let text = format!("{}\nprocess {} on {}\n{reason}\n\n{details}\n", self.about, std::process::id(), self.os);
        match &self.home {
            Some(home) => without_home(&text, home),
            None => text,
        }
    }
}

/// `text` with the folder `home` as `~`: where it is a whole folder's path,
/// not a part of a longer one's
fn without_home(text: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    // No home folder ("/"), or none that tells who the user is
    if home.is_empty() {
        return text.into();
    }
    let part_of_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(home) {
        let (before, found) = rest.split_at(at);
        let after = &found[home.len()..];
        out.push_str(before);
        // A '.' may also end the sentence
        let longer =
            after.strip_prefix('.').unwrap_or(after).starts_with(part_of_name) || before.ends_with(part_of_name);
        out.push_str(if longer { home } else { "~" });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// "YYYYMMDD-HHMMSS-mmm", local time
fn stamp() -> String {
    let t = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    )
}

/// Keeps the newest [`KEEP`] reports of `prefix` (the names sort by time)
fn prune(dir: &Path, prefix: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let start = format!("{prefix}-");
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with(&start) && n.ends_with(".txt"))
        .collect();
    names.sort();
    for name in &names[..names.len().saturating_sub(KEEP)] {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bluecaster-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_report_has_the_version_the_system_the_reason_and_the_backtrace() {
        let dir = folder("crash-report");
        let reports = Reports::new(&dir.join("logs"), "x", "x 3.2.0", "macOS 15.1", Some("/Users/taro".into()));
        let path = reports.write("panic in thread main: at a.rs:1:2", "0: /Users/taro/src/a.rs").unwrap();
        let name = path.file_name().unwrap().to_str().unwrap();
        // "x-YYYYMMDD-HHMMSS-mmm.txt", as the core's crashes.rs reads it
        assert_eq!((name.len(), &name[..2], &name[10..11], &name[17..18], &name[21..]), (25, "x-", "-", "-", ".txt"));
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "x 3.2.0");
        assert_eq!(lines[1], format!("process {} on macOS 15.1", std::process::id()));
        assert_eq!(lines[2..], ["panic in thread main: at a.rs:1:2", "", "0: ~/src/a.rs"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_writes_a_few_reports_and_the_newest_stay() {
        let dir = folder("crash-keep");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..KEEP + 1 {
            std::fs::write(dir.join(format!("x-20201021-1200{i:02}-000.txt")), "").unwrap();
        }
        std::fs::write(dir.join("other-20200101-000000-000.txt"), "").unwrap();
        let reports = Reports::new(&dir, "x", "x", "Linux", None);
        let written: Vec<bool> = (0..MAX_PER_RUN + 1)
            .map(|_| {
                // A name of its own each time
                std::thread::sleep(std::time::Duration::from_millis(2));
                reports.write("r", "").is_some()
            })
            .collect();
        assert_eq!(written, [true, true, true, false]);
        let mut names: Vec<String> =
            std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names.len(), KEEP + 1);
        assert_eq!(
            names[..3],
            ["other-20200101-000000-000.txt", "x-20201021-120004-000.txt", "x-20201021-120005-000.txt"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_home_folder_is_not_named() {
        let w = |text: &str| without_home(text, "/home/taro");
        assert_eq!(w("at /home/taro/a.rs:1, \"/home/taro\" or /home/taro."), "at ~/a.rs:1, \"~\" or ~.");
        assert_eq!(
            w("/home/taro2/a /home/taro.old/b /mnt/home/taro/c"),
            "/home/taro2/a /home/taro.old/b /mnt/home/taro/c"
        );
        assert_eq!(without_home("/home/taro/a", "/home/taro/"), "~/a");
        // Without a home folder of its own
        assert_eq!(without_home("/a/b", "/"), "/a/b");
        assert_eq!(without_home("/a/b", ""), "/a/b");
    }
}
