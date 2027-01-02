//! The cases, by suite.

pub mod auracast;
pub mod b2b;
pub mod codec_table;
pub mod codecs;
pub mod hearing_aid;
pub mod hid;
pub mod le_audio;
pub mod le_pairing;
pub mod le_probe;
pub mod link;
pub mod link_table;
pub mod multi;
pub mod multi_table;
pub mod peer;
pub mod receiver;
pub mod scan;
pub mod sink;
pub mod stack;
pub mod system;
pub mod voice;
pub mod window;

use crate::args::Options;
use crate::case::Case;

/// The programs a suite needs beside `bluecaster-core`
#[derive(Debug, Clone, Copy, Default)]
pub struct Needs {
    pub controllers: bool,
    pub peer: bool,
    pub headset: bool,
    pub phone: bool,
    pub hearing_aid: bool,
    pub le_headset: bool,
    pub le_probe: bool,
    pub broadcast_sink: bool,
    pub receiver: bool,
    pub hci_open: bool,
    pub decoder: bool,
}

#[derive(Debug, Clone)]
pub struct Suite {
    pub name: &'static str,
    /// What the summary counts
    pub title: &'static str,
    /// Its cases never run side by side
    pub one_at_a_time: bool,
    pub needs: Needs,
    pub cases: Vec<Case>,
}

/// A suite and those of its cases that will run
#[derive(Debug, Clone)]
pub struct Chosen {
    pub suite: Suite,
    pub cases: Vec<Case>,
}

pub fn all(options: &Options) -> Vec<Suite> {
    let mut suites = vec![
        b2b::suite(options),
        codecs::suite(options),
        scan::suite(),
        link::suite(),
        multi::suite(),
        sink::suite(),
        receiver::suite(),
        voice::suite(),
        peer::suite(),
        hid::suite(),
        le_audio::suite(),
        le_probe::suite(),
        auracast::suite(),
        le_pairing::suite(),
        hearing_aid::suite(),
        stack::suite(options),
        window::suite(options),
    ];
    suites.extend(system::suites(options));
    suites
}

/// The cases with these names, without those of `except`; all without a name.
/// Every name must fit a case
pub fn choose(suites: Vec<Suite>, names: &[String], except: &[String]) -> Result<Vec<Chosen>, String> {
    let fits = |suite: &Suite, case: &Case, name: &str| match name.split_once('/') {
        Some((of, name)) => of == suite.name && matches(name, case.name),
        None => matches(name, case.name),
    };
    let unknown = names.iter().chain(except).find(|n| !suites.iter().any(|s| s.cases.iter().any(|c| fits(s, c, n))));
    if let Some(name) = unknown {
        return Err(format!("{name}: no such case (--list prints them)"));
    }
    let chosen = suites.into_iter().map(|suite| {
        let among = |c: &Case, names: &[String]| names.iter().any(|n| fits(&suite, c, n));
        let wanted = |c: &&Case| (names.is_empty() || among(c, names)) && !among(c, except);
        let cases = suite.cases.iter().filter(wanted).cloned().collect();
        Chosen { suite, cases }
    });
    Ok(chosen.filter(|c| !c.cases.is_empty()).collect())
}

/// Whether a name fits a pattern in which `*` stands for any text
fn matches(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((start, rest)) => name
            .strip_prefix(start)
            .is_some_and(|name| (0..=name.len()).any(|i| name.is_char_boundary(i) && matches(rest, &name[i..]))),
    }
}

/// Why a case with these `bluecaster-core` arguments cannot run on this
/// system, or None
pub(crate) fn needs_windows<'a>(mut args: impl Iterator<Item = &'a str>) -> Option<&'static str> {
    if cfg!(windows) {
        return None;
    }
    args.find_map(|arg| match arg {
        "--session-agent" | "--capture-agent" => {
            Some("needs Windows: the session agent talks to the core over a named pipe")
        }
        "--hid-helper-record" => Some("needs Windows: the input helper is a Windows process with a named pipe"),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_choose_cases() {
        let chosen = |names: &[&str]| {
            let names: Vec<_> = names.iter().map(|n| n.to_string()).collect();
            let chosen = choose(all(&Options::default()), &names, &[])?;
            Ok(chosen.iter().flat_map(|c| c.cases.iter().map(|c| c.name)).collect::<Vec<_>>())
        };
        assert_eq!(chosen(&["b2b-opus", "sbc"]), Ok(vec!["b2b-opus", "sbc"]));
        assert_eq!(chosen(&["b2b/*"]).map(|c| c.len()), Ok(7));
        assert_eq!(chosen(&["huawei-*-drop"]), Ok(vec!["huawei-ldac-drop", "huawei-no-ldac-drop"]));
        assert_eq!(chosen(&["sbc", "nothing"]), Err("nothing: no such case (--list prints them)".to_string()));
        assert!(chosen(&["codecs/b2b-sbc"]).is_err());
    }

    #[test]
    fn cases_are_left_out() {
        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let chosen = |run: &[&str], except: &[&str]| {
            let chosen = choose(all(&Options::default()), &names(run), &names(except))?;
            Ok::<_, String>(chosen.iter().flat_map(|c| c.cases.iter().map(|c| c.name)).collect::<Vec<_>>())
        };
        assert_eq!(chosen(&["b2b-opus", "sbc"], &["b2b/*"]), Ok(vec!["sbc"]));
        let rest = chosen(&["le-audio/*"], &["le-audio/mcp-*"]).unwrap();
        assert!(rest.contains(&"stereo") && !rest.iter().any(|name| name.starts_with("mcp-")), "{rest:?}");
        let rest = chosen(&[], &["sbc"]).unwrap();
        assert!(rest.contains(&"aac") && !rest.contains(&"sbc"), "{rest:?}");
        // A name that fits nothing is a mistake here too
        assert_eq!(chosen(&["sbc"], &["nothing"]), Err("nothing: no such case (--list prints them)".to_string()));
    }

    /// A case that goes missing would go unnoticed. New cases need no change
    /// here
    #[test]
    fn no_suite_loses_cases() {
        let least = [
            ("b2b", 7),
            ("codecs", 199),
            ("scan", 3),
            ("link", 40),
            ("multi", 13),
            ("sink", 32),
            ("receiver", 12),
            ("voice", 13),
            ("peer", 20),
            ("hid", 25),
            ("le-audio", 73),
            ("le-probe", 5),
            ("auracast", 16),
            ("le-pairing", 6),
            ("asha", 7),
            ("stack", 13),
            ("window", 3),
            ("usb", 9),
            ("hci-socket", 21),
            ("share-linux", 10),
        ];
        let suites = all(&Options::default());
        assert_eq!(suites.iter().map(|s| s.name).collect::<Vec<_>>(), least.map(|(name, _)| name));
        for (suite, (name, least)) in suites.iter().zip(least) {
            assert!(suite.cases.len() >= least, "{name}: {} cases", suite.cases.len());
        }
    }

    #[test]
    fn names_are_unique_and_so_are_folders() {
        let suites = all(&Options::default());
        for of in [|c: &Case| c.name.to_string(), |c: &Case| c.folder.clone()] {
            let mut names: Vec<_> = suites.iter().flat_map(|s| s.cases.iter().map(of)).collect();
            names.sort();
            let count = names.len();
            names.dedup();
            assert_eq!(names.len(), count);
        }
    }
}
