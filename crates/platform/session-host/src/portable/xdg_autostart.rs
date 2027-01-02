//! Starting with the desktop session on Linux: a desktop entry in the user's
//! autostart folder, by freedesktop.org's Desktop Application Autostart and
//! Desktop Entry specifications. Every desktop environment that follows them
//! starts what is there when the user signs in.
//!
//! The entry holds the same command line as Windows' Run value,
//! `"<program>" <options>`, quoted as the entry's format wants it.
//!
//! Not yet tried on a real desktop: the tests only check the files.

use std::ffi::OsString;
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::{env, fs};

/// The user's autostart folder; None without a home folder
pub(crate) fn folder() -> Option<PathBuf> {
    folder_of(env::var_os("XDG_CONFIG_HOME"), env::var_os("HOME"))
}

/// `config` counts only when it is an absolute path, by the XDG rules
fn folder_of(config: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let absolute = |dir: Option<OsString>| dir.map(PathBuf::from).filter(|d| d.is_absolute());
    let config = absolute(config).or_else(|| Some(absolute(home)?.join(".config")))?;
    Some(config.join("autostart"))
}

fn entry(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.desktop"))
}

/// The command line of the entry `name`; None if there is no such entry, or
/// it starts nothing. An entry the user turned off in the desktop's settings
/// is still there.
pub(crate) fn get(folder: &Path, name: &str) -> Result<Option<String>> {
    match fs::read_to_string(entry(folder, name)) {
        Ok(text) => Ok(command(&text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes the entry `name`, over one that is there
pub(crate) fn set(folder: &Path, name: &str, command: &str) -> Result<()> {
    let text = text(name, command).ok_or(ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    fs::write(entry(folder, name), text)
}

/// Ok(false): there was none
pub(crate) fn remove(folder: &Path, name: &str) -> Result<bool> {
    match fs::remove_file(entry(folder, name)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// No home folder, so no autostart folder
pub(crate) fn no_folder() -> Error {
    Error::new(ErrorKind::NotFound, "no home folder")
}

/// The characters with a meaning of their own inside a quoted program
const ESCAPED: [char; 4] = ['"', '`', '$', '\\'];

/// The entry's file for `command`; None for a command line that is not
/// `"<program>" <options>`, or that an entry cannot hold
fn text(name: &str, command: &str) -> Option<String> {
    let (program, options) = command.trim().strip_prefix('"')?.rsplit_once('"')?;
    if program.is_empty() || command.contains(char::is_control) {
        return None;
    }
    let mut exec = String::from('"');
    for c in program.chars() {
        if ESCAPED.contains(&c) {
            exec.push('\\');
        }
        exec.push(c);
    }
    exec.push('"');
    exec.push_str(options);
    // "%" starts a field code, and "\" an escape of the file's own
    let exec = exec.replace('%', "%%").replace('\\', r"\\");
    Some(format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\nTerminal=false\n"))
}

/// The command line in an entry's file, as [`text`] was given it
fn command(text: &str) -> Option<String> {
    let mut lines = text.lines().map(str::trim).skip_while(|l| *l != "[Desktop Entry]").skip(1);
    let exec = lines.by_ref().take_while(|l| !l.starts_with('[')).find_map(|l| {
        let (key, value) = l.split_once('=')?;
        (key.trim_end() == "Exec").then(|| value.trim_start())
    })?;
    let exec = unescape(exec).replace("%%", "%");
    let Some(quoted) = exec.strip_prefix('"') else {
        // Written by hand: the program is the first word
        let (program, options) = exec.split_once(' ').unwrap_or((&exec, ""));
        return (!program.is_empty()).then(|| format!("\"{program}\" {options}").trim_end().to_owned());
    };
    let mut escaped = false;
    let end = quoted.find(|c| {
        let ends = c == '"' && !escaped;
        escaped = c == '\\' && !escaped;
        ends
    })?;
    let (program, options) = quoted.split_at(end);
    Some(format!("\"{}{options}", unescape(program)))
}

/// Without the backslash before each character it stands before
fn unescape(text: &str) -> String {
    let mut chars = text.chars();
    let mut plain = String::with_capacity(text.len());
    while let Some(c) = chars.next() {
        plain.push(if c == '\\' { chars.next().unwrap_or(c) } else { c });
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_entry_is_written_read_and_removed() {
        let config = Folder(env::temp_dir().join(format!("bluecaster-autostart-{}", std::process::id())));
        let _ = fs::remove_dir_all(&config.0);
        let folder = config.0.join("autostart");
        assert_eq!(get(&folder, "BlueCaster").unwrap(), None);
        assert!(!remove(&folder, "BlueCaster").unwrap());

        let command = r#""/opt/Blue Caster/bluecaster-core" --background"#;
        set(&folder, "BlueCaster", command).unwrap();
        assert_eq!(
            fs::read_to_string(folder.join("BlueCaster.desktop")).unwrap(),
            "[Desktop Entry]\nType=Application\nName=BlueCaster\n\
             Exec=\"/opt/Blue Caster/bluecaster-core\" --background\nTerminal=false\n"
        );
        assert_eq!(get(&folder, "BlueCaster").unwrap().as_deref(), Some(command));
        assert_eq!(get(&folder, "Other").unwrap(), None);
        set(&folder, "BlueCaster", r#""/usr/bin/bluecaster-core" "#).unwrap();
        assert_eq!(get(&folder, "BlueCaster").unwrap().as_deref(), Some(r#""/usr/bin/bluecaster-core""#));
        assert_eq!(set(&folder, "BlueCaster", "no program").unwrap_err().kind(), ErrorKind::InvalidInput);

        assert!(remove(&folder, "BlueCaster").unwrap());
        assert_eq!(get(&folder, "BlueCaster").unwrap(), None);
    }

    #[test]
    fn any_program_path_comes_back_as_it_was() {
        let line = |command: &str| {
            let text = text("BlueCaster", command).unwrap();
            assert_eq!(self::command(&text).as_deref(), Some(command));
            text.lines().find_map(|l| l.strip_prefix("Exec=")).unwrap().to_owned()
        };
        // The examples of the specification: a quoted "$" has two
        // backslashes in the file, and a quoted backslash four
        assert_eq!(line(r#""/a/$x/core""#), r#""/a/\\$x/core""#);
        assert_eq!(line(r#""/a\b/core" --background"#), r#""/a\\\\b/core" --background"#);
        assert_eq!(line(r#""/100%/core""#), r#""/100%%/core""#);
        line(r#""/a"b/`c`/%f/\\/core" --background"#);
        line(r#""/home/名前/core" --background"#);
        // Would start a line of its own
        assert_eq!(text("BlueCaster", "\"/a\nHidden=true/core\""), None);
        assert_eq!(text("BlueCaster", "\"\" --background"), None);
    }

    #[test]
    fn entries_others_wrote_are_understood() {
        let read = |text: &str| command(text);
        let entry = "# note\n[Desktop Entry]\nName=x\nTryExec=no\nExec = /usr/bin/core --background\nHidden=true\n";
        assert_eq!(read(entry).as_deref(), Some(r#""/usr/bin/core" --background"#));
        assert_eq!(read("[Desktop Entry]\nExec=core").as_deref(), Some(r#""core""#));
        assert_eq!(read("[Desktop Entry]\nName=x\n[Desktop Action a]\nExec=core\n"), None);
        for nothing in ["", "Exec=core", "[Desktop Entry]\nExec=", "[Desktop Entry]\nExec=\"core"] {
            assert_eq!(read(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn the_folder_follows_the_xdg_rules() {
        let of = |config: Option<&str>, home: Option<&str>| folder_of(config.map(Into::into), home.map(Into::into));
        assert_eq!(of(Some("/c"), Some("/h")), Some("/c/autostart".into()));
        for unset in [None, Some(""), Some("c")] {
            assert_eq!(of(unset, Some("/h")), Some("/h/.config/autostart".into()));
        }
        assert_eq!(of(None, None), None);
        assert_eq!(of(None, Some("")), None);
    }
}
