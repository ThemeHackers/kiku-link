//! Starting at sign-in on macOS: a property list in the user's LaunchAgents
//! folder, by launchd.plist(5). launchd reads the folder when the user signs
//! in and starts what is there. Nothing here talks to launchd itself, so a
//! change counts from the next sign-in on.
//!
//! macOS tells the user that a program added itself, and lists it under
//! Login Items in System Settings. Turned off there, the file stays.
//!
//! Not run on a Mac yet: the tests only check the files.

use std::ffi::OsString;
use std::io::{ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::{env, fs};

/// The user's LaunchAgents folder; None without a home folder
#[cfg(target_os = "macos")]
pub(crate) fn folder() -> Option<PathBuf> {
    folder_of(env::var_os("HOME"))
}

fn folder_of(home: Option<OsString>) -> Option<PathBuf> {
    // Not is_absolute(), which wants a drive letter where the tests run on
    // Windows
    let home = home.map(PathBuf::from).filter(|h| h.has_root())?;
    Some(home.join("Library").join("LaunchAgents"))
}

/// What launchd knows the entry `name` by: for "BlueCaster" the identifier
/// of the app bundle (packaging/macos/Info.plist.in)
fn label(name: &str) -> String {
    format!("io.github.seiyafunaokajp.{}", name.to_lowercase())
}

fn entry(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{}.plist", label(name)))
}

/// The command line of the entry `name`; None if there is no such entry, or
/// it starts nothing. An entry the user turned off in System Settings is
/// still there.
pub(crate) fn get(folder: &Path, name: &str) -> Result<Option<String>> {
    match fs::read_to_string(entry(folder, name)) {
        Ok(text) => Ok(command(&text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes the entry `name`, over one that is there
pub(crate) fn set(folder: &Path, name: &str, command: &str) -> Result<()> {
    let text = text(&label(name), command).ok_or(ErrorKind::InvalidInput)?;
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

/// No home folder, so no LaunchAgents folder
#[cfg(target_os = "macos")]
pub(crate) fn no_folder() -> std::io::Error {
    std::io::Error::new(ErrorKind::NotFound, "no home folder")
}

/// In the path of an app that macOS runs from a copy of its own, as it does
/// with a download that was never moved: the copy is gone at the next sign-in
const TRANSLOCATED: &str = "/AppTranslocation/";

/// The entry's file for `command`; None for a command line that is not
/// `"<program>" <options>`, that a property list cannot hold, or whose
/// program will not be there at the next sign-in. The options are split at
/// the spaces.
///
/// - `ProcessType`: launchd slows down the processor and disk use of a job
///   that does not say it is interactive, and the core is started by this one.
/// - `AbandonProcessGroup`: what the program started outlives it, as when the
///   user opened it.
fn text(label: &str, command: &str) -> Option<String> {
    let (program, options) = command.trim().strip_prefix('"')?.rsplit_once('"')?;
    if program.is_empty() || command.contains(char::is_control) || program.contains(TRANSLOCATED) {
        return None;
    }
    let arguments: String = std::iter::once(program)
        .chain(options.split_whitespace())
        .map(|a| format!("\t\t<string>{}</string>\n", escape(a)))
        .collect();
    Some(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{}</string>
	<key>ProgramArguments</key>
	<array>
{arguments}	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>AbandonProcessGroup</key>
	<true/>
</dict>
</plist>
"#,
        escape(label)
    ))
}

/// The command line in an entry's file, as [`text`] was given it
fn command(text: &str) -> Option<String> {
    let (_, after) = text.split_once("<key>ProgramArguments</key>")?;
    let (array, _) = after.trim_start().strip_prefix("<array>")?.split_once("</array>")?;
    let mut arguments = array.split("<string>").skip(1).map(|a| a.split_once("</string>").map(|(a, _)| unescape(a)));
    let program = arguments.next()??;
    if program.is_empty() {
        return None;
    }
    let mut command = format!("\"{program}\"");
    for argument in arguments {
        command.push(' ');
        command.push_str(&argument?);
    }
    Some(command)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// "&amp;" last: what it stands for starts no other one
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORE: &str = r#""/Applications/BlueCaster.app/Contents/MacOS/bluecaster""#;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_entry_is_written_read_and_removed() {
        let library = Folder(env::temp_dir().join(format!("bluecaster-launch-agent-{}", std::process::id())));
        let _ = fs::remove_dir_all(&library.0);
        let folder = library.0.join("LaunchAgents");
        assert_eq!(get(&folder, "BlueCaster").unwrap(), None);
        assert!(!remove(&folder, "BlueCaster").unwrap());

        set(&folder, "BlueCaster", CORE).unwrap();
        assert!(folder.join("io.github.seiyafunaokajp.bluecaster.plist").is_file());
        assert_eq!(get(&folder, "BlueCaster").unwrap().as_deref(), Some(CORE));
        assert_eq!(get(&folder, "Other").unwrap(), None);
        set(&folder, "BlueCaster", r#""/opt/bluecaster" --a  --b "#).unwrap();
        assert_eq!(get(&folder, "BlueCaster").unwrap().as_deref(), Some(r#""/opt/bluecaster" --a --b"#));
        assert_eq!(set(&folder, "BlueCaster", "no program").unwrap_err().kind(), ErrorKind::InvalidInput);

        assert!(remove(&folder, "BlueCaster").unwrap());
        assert_eq!(get(&folder, "BlueCaster").unwrap(), None);
    }

    #[test]
    fn the_file_is_what_launchd_reads() {
        let expected = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>io.github.seiyafunaokajp.bluecaster</string>
	<key>ProgramArguments</key>
	<array>
		<string>/a &amp; b/bluecaster</string>
		<string>--x</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>AbandonProcessGroup</key>
	<true/>
</dict>
</plist>
"#;
        assert_eq!(text(&label("BlueCaster"), r#""/a & b/bluecaster" --x"#).as_deref(), Some(expected));
    }

    #[test]
    fn the_label_is_the_bundles_identifier() {
        let info = include_str!("../../../../../packaging/macos/Info.plist.in");
        let (_, after) = info.split_once("<key>CFBundleIdentifier</key>").unwrap();
        let (_, id) = after.split_once("<string>").unwrap();
        assert_eq!(id.split_once("</string>").unwrap().0, label("BlueCaster"));
    }

    #[test]
    fn any_program_path_comes_back_as_it_was() {
        for path in ["/a b/core", "/a&b/core", "/<a>/&lt;/core", "/&amp;lt;/core", r#"/a"b'c/core"#, "/Users/名前/core"]
        {
            let command = format!("\"{path}\" --x");
            assert_eq!(self::command(&text("l", &command).unwrap()), Some(command));
        }
        assert_eq!(text("l", "\"/a\n/core\""), None);
        assert_eq!(text("l", "\"\" --x"), None);
    }

    #[test]
    fn a_copy_that_macos_made_is_not_registered() {
        let copy = r#""/private/var/folders/x/T/AppTranslocation/1-2/d/BlueCaster.app/Contents/MacOS/bluecaster""#;
        assert_eq!(text("l", copy), None);
    }

    #[test]
    fn entries_others_wrote_are_understood() {
        let read = |arguments: &str| command(&format!("<dict><key>ProgramArguments</key>{arguments}</dict>"));
        let one_line = "\n<array><string>/bin/&quot;a&apos;</string><string>-b</string></array>";
        assert_eq!(read(one_line).as_deref(), Some(r#""/bin/"a'" -b"#));
        for nothing in ["", "<array/>", "<array></array>", "<array><string></string></array>", "<array><string>/a"] {
            assert_eq!(read(nothing), None, "{nothing}");
        }
        assert_eq!(command("<dict><key>Program</key><string>/a</string></dict>"), None);
    }

    #[test]
    fn the_folder_is_in_the_home_folder() {
        assert_eq!(folder_of(Some("/Users/u".into())), Some("/Users/u/Library/LaunchAgents".into()));
        for unset in [None, Some("".into()), Some("u".into())] {
            assert_eq!(folder_of(unset), None);
        }
    }
}
