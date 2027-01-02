//! What an app is on macOS, for application capture. Asks the system
//! nothing, so it is tested on every system.
//!
//! An app is a bundle, a folder "Name.app", and its helpers are in there too:
//! a browser plays through one of those. So a process belongs to the
//! outermost bundle its program is in, and the app's name is the bundle's. A
//! program in no bundle is an app of its own, by its file name.

use std::collections::HashSet;
use std::hash::Hash;

/// BlueCaster's own programs, in its bundle or beside each other
const OWN_PROGRAMS: [&str; 2] = ["bluecaster", "bluecaster-core"];
/// Where macOS keeps the programs that are no apps for the user. Its apps
/// (Music, TV) are in /System/Applications.
const SYSTEM_PROGRAMS: [&str; 5] =
    ["/System/Library/", "/System/Volumes/Preboot/", "/usr/libexec/", "/usr/sbin/", "/sbin/"];

/// The app of the program at `path`: "Music" for
/// "/System/Applications/Music.app/Contents/MacOS/Music"
pub(crate) fn app_of(path: &str) -> Option<&str> {
    let (folders, program) = path.rsplit_once('/')?;
    let bundle = folders.split('/').filter_map(bundle_name).next();
    bundle.or(Some(program)).filter(|name| !name.is_empty())
}

/// "Name" for "Name.app"
fn bundle_name(folder: &str) -> Option<&str> {
    let (name, extension) = folder.rsplit_once('.')?;
    (extension.eq_ignore_ascii_case("app") && !name.is_empty()).then_some(name)
}

/// Whether the program at `path` belongs to the app `name`, as a setting has
/// it: in any case, and with ".app" or without
pub(crate) fn belongs(path: &str, name: &str) -> bool {
    let name = bundle_name(name).unwrap_or(name);
    app_of(path).is_some_and(|app| app.to_lowercase() == name.to_lowercase())
}

/// Whether the app of the program at `path` is offered. Many programs of
/// macOS use the audio system all the time: they are offered only while they
/// play, as Safari's pages do through one of them. BlueCaster never is.
pub(crate) fn offered(path: &str, plays: bool) -> bool {
    let program = path.rsplit('/').next().unwrap_or_default();
    let in_bundle = path.split('/').any(|folder| bundle_name(folder).is_some());
    let of_the_system = SYSTEM_PROGRAMS.iter().any(|folder| path.starts_with(folder));
    !OWN_PROGRAMS.contains(&program) && (plays || (in_bundle && !of_the_system))
}

/// The first process of the app among the ancestors of `pid`, which is one
/// of the app's. `parent` gives the parent of a process if that is the app's
/// too.
pub(crate) fn top(pid: u32, parent: impl Fn(u32) -> Option<u32>) -> u32 {
    // A parent's number can be another process' by now: no endless walk
    (0..64).try_fold(pid, |pid, _| parent(pid).filter(|&p| p != pid).ok_or(pid)).unwrap_or_else(|top| top)
}

/// What to record now that the app has the processes `now`, if that is not
/// what is recorded. While it has none, the recording stays as it is: the app
/// may start another helper.
pub(crate) fn changed<T: Eq + Hash>(recorded: &[T], now: Vec<T>) -> Option<Vec<T>> {
    let same = recorded.iter().collect::<HashSet<_>>() == now.iter().collect::<HashSet<_>>();
    (!same && !now.is_empty()).then_some(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MUSIC: &str = "/System/Applications/Music.app/Contents/MacOS/Music";
    const BROWSER: &str = "/Applications/Some Browser.app/Contents/MacOS/Some Browser";
    const HELPER: &str = "/Applications/Some Browser.app/Contents/Frameworks/Some Browser Framework.framework/Versions/1.2/Helpers/Some Browser Helper.app/Contents/MacOS/Some Browser Helper";
    const WEB_PAGES: &str = "/System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.GPU.xpc/Contents/MacOS/com.apple.WebKit.GPU";

    #[test]
    fn a_helper_belongs_to_the_outermost_bundle() {
        assert_eq!(app_of(MUSIC), Some("Music"));
        assert_eq!(app_of(BROWSER), Some("Some Browser"));
        assert_eq!(app_of(HELPER), Some("Some Browser"));
        assert_eq!(app_of(WEB_PAGES), Some("com.apple.WebKit.GPU"));
        assert_eq!(app_of("/opt/homebrew/bin/mpv"), Some("mpv"));
        assert_eq!(app_of("/Users/a/v1.2/.app/player"), Some("player"));
        assert_eq!(app_of("/Applications/Player 1.2.APP/Contents/MacOS/p"), Some("Player 1.2"));
        assert_eq!((app_of(""), app_of("/bin/")), (None, None));
    }

    #[test]
    fn an_app_is_found_by_its_name() {
        for name in ["Some Browser", "some browser", "Some Browser.app"] {
            assert!(belongs(HELPER, name) && belongs(BROWSER, name) && !belongs(MUSIC, name), "{name}");
        }
        assert!(!belongs(HELPER, "Some Browser Helper") && !belongs(MUSIC, ""));
        assert!(!belongs("/bin/", ""));
    }

    #[test]
    fn programs_of_the_system_are_offered_while_they_play() {
        assert!(offered(MUSIC, false) && offered(HELPER, false));
        for path in
            [WEB_PAGES, "/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder", "/opt/homebrew/bin/mpv"]
        {
            assert!(offered(path, true) && !offered(path, false), "{path}");
        }
        for path in ["/Applications/BlueCaster.app/Contents/MacOS/bluecaster-core", "/src/target/debug/bluecaster"] {
            assert!(!offered(path, true), "{path}");
        }
    }

    #[test]
    fn a_helper_leads_to_the_apps_first_process() {
        let parent = |pid| match pid {
            30 => Some(20),
            20 => Some(10),
            7 => Some(7),
            8 => Some(9),
            9 => Some(8),
            _ => None,
        };
        assert_eq!((top(30, parent), top(10, parent), top(7, parent)), (10, 10, 7));
        // Two that name each other
        assert!([8, 9].contains(&top(8, parent)));
    }

    #[test]
    fn a_recording_follows_the_apps_processes() {
        assert_eq!(changed(&[1, 2], vec![2, 1]), None);
        assert_eq!(changed(&[1], vec![1, 2]), Some(vec![1, 2]));
        assert_eq!(changed(&[1, 2], vec![3]), Some(vec![3]));
        assert_eq!(changed(&[1, 2], vec![]), None);
    }
}
