//! The apps of application capture on Linux. An app is a program: all its
//! processes and all their PipeWire streams, as in the volume mixer. The list
//! comes from PipeWire, the processes from /proc.
//!
//! A process in a sandbox gives PipeWire the number it has in there, which
//! may be another process' here. So a stream belongs to an app by the name of
//! its program, and a process number only helps to choose among several.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{LazyLock, Mutex, MutexGuard};

use audio_devices::{PlayingApp, playing_apps};

use crate::audio_app::{AudioApp, pick_process};

const PROC: &str = "/proc";
/// The kernel cuts a process' own name off after this many bytes
const COMM_LEN: usize = 15;

/// Whether BlueCaster can capture a single application here: always with
/// PipeWire, and without it nothing is captured at all
pub fn app_capture_supported() -> bool {
    true
}

/// Apps that have a PipeWire stream, one entry per program, sorted by display
/// name (case-insensitive). Leaves out BlueCaster and the system sounds.
pub fn audio_apps() -> Vec<AudioApp> {
    let me = std::process::id();
    let own = program(Path::new(PROC), me).unwrap_or_default().to_lowercase();
    let playing = playing_apps().unwrap_or_else(|e| {
        tracing::debug!("audio apps: listing the streams failed: {e}");
        Vec::new()
    });
    let mut apps: Vec<AudioApp> = playing.into_iter().filter(|a| a.key != own).filter_map(listed).collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    tracing::debug!("audio apps: {} apps with a stream", apps.len());
    apps
}

/// None for a stream whose program is not known: nothing could find it again
fn listed(app: PlayingApp) -> Option<AudioApp> {
    let exe = app.binary?;
    let name = if app.name.eq_ignore_ascii_case(&exe) { exe.clone() } else { format!("{} ({exe})", app.name) };
    Some(AudioApp { process_id: app.process_ids.first().copied().unwrap_or(0), exe, name })
}

/// A process that [`find_process`] gave out: its number may be another
/// process' later
struct Given {
    exe: String,
    started: u64,
}

fn given() -> MutexGuard<'static, HashMap<u32, Given>> {
    static GIVEN: LazyLock<Mutex<HashMap<u32, Given>>> = LazyLock::new(Mutex::default);
    GIVEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Process ID of a running app with this program name (case-insensitive).
/// Of several, one with a stream, and of a process tree the top one.
pub fn find_process(exe: &str) -> Option<u32> {
    let root = Path::new(PROC);
    let matches = processes(root, exe);
    // The streams are only looked up when there is a choice to make
    let playing = if matches.len() > 1 { playing_apps().unwrap_or_default() } else { Vec::new() };
    let key = exe.to_lowercase();
    let sessions: Vec<u32> = playing.into_iter().filter(|a| a.key == key).flat_map(|a| a.process_ids).collect();
    let picked = pick_process(&matches, &sessions)?;
    let started = stat(root, picked)?.started;
    let mut given = given();
    given.retain(|&pid, g| running(root, pid, g.started));
    given.insert(picked, Given { exe: exe.to_owned(), started });
    Some(picked)
}

/// Whether the process that [`find_process`] gave out has exited
pub fn process_exited(process_id: u32) -> bool {
    given().get(&process_id).is_none_or(|g| !running(Path::new(PROC), process_id, g.started))
}

/// The program a process runs, as [`find_process`] was asked for it, for one
/// that still runs
pub(crate) fn program_of(process_id: u32) -> Option<String> {
    let root = Path::new(PROC);
    if let Some(g) = given().get(&process_id) {
        return running(root, process_id, g.started).then(|| g.exe.clone());
    }
    let started = stat(root, process_id).filter(|s| !s.zombie)?.started;
    let exe = program(root, process_id)?;
    given().insert(process_id, Given { exe: exe.clone(), started });
    Some(exe)
}

/// (process, parent) of each process that runs the program `exe`
fn processes(root: &Path, exe: &str) -> Vec<(u32, u32)> {
    if exe.is_empty() {
        return Vec::new();
    }
    let entries = fs::read_dir(root).into_iter().flatten().flatten();
    let pids = entries.filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
    pids.filter(|&pid| runs(root, pid, exe))
        .filter_map(|pid| stat(root, pid).filter(|s| !s.zombie).map(|s| (pid, s.parent)))
        .collect()
}

fn runs(root: &Path, pid: u32, exe: &str) -> bool {
    match program(root, pid) {
        Some(name) => name.to_lowercase() == exe.to_lowercase(),
        // The program of another user's process, or of a sandbox, is not
        // told, but its name is
        None => fs::read_to_string(root.join(pid.to_string()).join("comm")).is_ok_and(|comm| {
            let comm = comm.trim_end();
            let cut = exe.len().min(COMM_LEN);
            exe.as_bytes().get(..cut).is_some_and(|e| e.eq_ignore_ascii_case(comm.as_bytes()))
        }),
    }
}

/// The file name of the program a process runs
fn program(root: &Path, pid: u32) -> Option<String> {
    let path = fs::read_link(root.join(pid.to_string()).join("exe")).ok()?;
    let name = path.file_name()?.to_str()?;
    // An update has replaced the file since
    Some(name.strip_suffix(" (deleted)").unwrap_or(name).to_owned())
}

struct Stat {
    zombie: bool,
    parent: u32,
    /// In clock ticks since the computer started
    started: u64,
}

fn stat(root: &Path, pid: u32) -> Option<Stat> {
    parse_stat(&fs::read_to_string(root.join(pid.to_string()).join("stat")).ok()?)
}

/// proc_pid_stat(5): the name in parentheses may hold anything, also ")"
fn parse_stat(text: &str) -> Option<Stat> {
    let fields: Vec<&str> = text.rsplit_once(')')?.1.split_whitespace().collect();
    // Field 3 is the first of them
    let field = |number: usize| fields.get(number - 3).copied();
    Some(Stat {
        zombie: matches!(field(3)?, "Z" | "X"),
        parent: field(4)?.parse().ok()?,
        started: field(22)?.parse().ok()?,
    })
}

fn running(root: &Path, pid: u32, started: u64) -> bool {
    stat(root, pid).is_some_and(|s| !s.zombie && s.started == started)
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use super::*;

    #[test]
    fn a_process_is_read_whatever_its_name() {
        let line = |name: &str, state: &str| {
            format!("42 ({name}) {state} 7 42 42 0 -1 4194304 1 0 0 0 0 0 0 0 20 0 1 0 98765 1000 1 0")
        };
        for name in ["mpv", "a) R 1 (b", ""] {
            let s = parse_stat(&line(name, "S")).unwrap();
            assert_eq!((s.zombie, s.parent, s.started), (false, 7, 98_765), "{name}");
        }
        assert!(parse_stat(&line("mpv", "Z")).unwrap().zombie);
        assert!(parse_stat("42 (mpv) S 7").is_none() && parse_stat("").is_none());
    }

    #[test]
    fn processes_are_found_by_their_program() {
        let root = std::env::temp_dir().join(format!("bluecaster-proc-{}", std::process::id()));
        let process = |pid: u32, parent: u32, exe: Option<&str>, comm: &str, state: &str| {
            let dir = root.join(pid.to_string());
            fs::create_dir_all(&dir).unwrap();
            let stat = format!("{pid} ({comm}) {state} {parent} 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0 5 0 0");
            fs::write(dir.join("stat"), stat).unwrap();
            fs::write(dir.join("comm"), format!("{comm}\n")).unwrap();
            if let Some(exe) = exe {
                std::os::unix::fs::symlink(exe, dir.join("exe")).unwrap();
            }
        };
        process(10, 1, Some("/usr/lib/firefox/firefox"), "firefox", "S");
        process(11, 10, Some("/usr/lib/firefox/Firefox (deleted)"), "Web Content", "R");
        process(12, 10, Some("/usr/lib/firefox/firefox"), "firefox", "Z");
        process(20, 1, None, "a-very-long-pro", "S");
        process(30, 1, Some("/usr/bin/sh"), "firefox", "S");
        fs::create_dir_all(root.join("self")).unwrap();
        let found = |exe| {
            let mut p = processes(&root, exe);
            p.sort_unstable();
            p
        };
        assert_eq!(found("firefox"), [(10, 1), (11, 10)]);
        assert_eq!(found("a-very-long-program"), [(20, 1)]);
        assert_eq!(found("a-very"), []);
        assert_eq!(found(""), []);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_exit_is_noticed() {
        // A name of its own, so that no other process has it
        let exe = format!("bc-sleep-{}", std::process::id());
        let path = std::env::temp_dir().join(&exe);
        fs::copy("/bin/sleep", &path).unwrap();
        assert_eq!(find_process(&exe), None);
        let mut child = Command::new(&path).arg("60").stdin(Stdio::null()).spawn().unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        // Until it runs the program
        while find_process(&exe).is_none() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(find_process(&exe.to_uppercase()), Some(child.id()));
        assert!(!process_exited(child.id()));
        assert_eq!(program_of(child.id()).map(|p| p.to_lowercase()), Some(exe.clone()));
        child.kill().unwrap();
        // Dead, but its number is taken until the wait
        while !process_exited(child.id()) && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(process_exited(child.id()));
        assert_eq!((find_process(&exe), program_of(child.id())), (None, None));
        child.wait().unwrap();
        fs::remove_file(&path).unwrap();
        // One that was never asked for
        assert!(process_exited(u32::MAX));
    }

    #[test]
    fn an_app_is_listed_with_its_program() {
        let app = |binary: Option<&str>, name: &str| {
            let app = PlayingApp {
                key: String::new(),
                binary: binary.map(str::to_owned),
                name: name.into(),
                process_ids: vec![7, 8],
            };
            listed(app).map(|a| (a.process_id, a.exe, a.name))
        };
        assert_eq!(
            app(Some("firefox-bin"), "Firefox"),
            Some((7, "firefox-bin".into(), "Firefox (firefox-bin)".into()))
        );
        assert_eq!(app(Some("mpv"), "MPV"), Some((7, "mpv".into(), "mpv".into())));
        assert_eq!(app(None, "Some Player"), None);
    }
}
