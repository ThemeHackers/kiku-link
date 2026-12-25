//! Reads what Linux says in /proc and in the language variables. Plain text
//! in, values out: nothing here asks the system, so the tests run
//! everywhere.

use std::time::Duration;

/// The user's languages as BCP 47 names, first choice first, from the
/// variables `var` gives. LC_ALL, LC_MESSAGES and LANG name the locale, the
/// first one set counts; LANGUAGE then lists the languages to try instead,
/// except in the plain "C" locale.
pub(crate) fn languages(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let set = |name: &str| var(name).filter(|v| !v.is_empty());
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(set);
    let Some(own) = locale.as_deref().and_then(language_name) else { return Vec::new() };
    let mut names: Vec<String> = Vec::new();
    for name in set("LANGUAGE").iter().flat_map(|l| l.split(':')).filter_map(language_name) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        names.push(own);
    }
    names
}

/// "ja-JP" from a locale's name (`ja_JP.UTF-8`), "sr-Latn-RS" from
/// `sr_RS@latin`. None for "C", "POSIX" and what is no language.
fn language_name(locale: &str) -> Option<String> {
    let (name, modifier) = locale.split_once('@').unwrap_or((locale, ""));
    let name = name.split('.').next()?;
    let mut parts = name.split(['_', '-']);
    let language = parts.next()?;
    let letters = language.bytes().all(|b| b.is_ascii_alphabetic());
    if !letters || !(2..=3).contains(&language.len()) {
        return None;
    }
    let mut tag = language.to_ascii_lowercase();
    match modifier {
        "latin" => tag.push_str("-Latn"),
        "cyrillic" => tag.push_str("-Cyrl"),
        _ => {}
    }
    for part in parts {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        tag.push('-');
        tag.push_str(part);
    }
    Some(tag)
}

/// `/proc/uptime`: the time since the start, sleep included
pub(crate) fn uptime(text: &str) -> Option<Duration> {
    Duration::try_from_secs_f64(text.split_whitespace().next()?.parse().ok()?).ok()
}

/// What a process costs, from its `/proc/<pid>/stat`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cost {
    /// User and kernel, all threads
    pub(crate) cpu: Duration,
    pub(crate) threads: u32,
}

/// The unit of the CPU times in `/proc/<pid>/stat`: 1/100 s on every
/// processor BlueCaster is built for (`getconf CLK_TCK`)
pub(crate) const TICKS_PER_SECOND: u64 = 100;

pub(crate) fn cost(stat: &str) -> Option<Cost> {
    // The program's name stands in parentheses and may hold any character;
    // the state, field 3, is the first one after it
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let field = |number: usize| fields.get(number - 3)?.parse::<u64>().ok();
    let ticks = field(14)?.checked_add(field(15)?)?;
    let cpu = Duration::from_millis(ticks.checked_mul(1000 / TICKS_PER_SECOND)?);
    Some(Cost { cpu, threads: field(20)?.try_into().ok()? })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &[(&str, &str)]) -> Vec<String> {
        languages(|name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned()))
    }

    #[test]
    fn the_first_variable_set_names_the_locale() {
        assert_eq!(with(&[("LANG", "ja_JP.UTF-8")]), ["ja-JP"]);
        assert_eq!(with(&[("LC_MESSAGES", "de_DE.UTF-8"), ("LANG", "ja_JP.UTF-8")]), ["de-DE"]);
        assert_eq!(with(&[("LC_ALL", "fr_FR"), ("LC_MESSAGES", "de_DE"), ("LANG", "ja_JP")]), ["fr-FR"]);
        // An empty one counts as not set
        assert_eq!(with(&[("LC_ALL", ""), ("LANG", "ja_JP.UTF-8"), ("LANGUAGE", "")]), ["ja-JP"]);
        assert!(with(&[]).is_empty());
    }

    #[test]
    fn a_language_list_goes_first() {
        assert_eq!(with(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "zh_TW:zh::ja:zh_TW")]), ["zh-TW", "zh", "ja"]);
        // Not in the plain locale, nor without one
        assert!(with(&[("LC_ALL", "C"), ("LANG", "en_US.UTF-8"), ("LANGUAGE", "ja")]).is_empty());
        assert!(with(&[("LANGUAGE", "ja")]).is_empty());
    }

    #[test]
    fn a_locales_name_as_a_language() {
        assert_eq!(language_name("pt_BR.UTF-8").as_deref(), Some("pt-BR"));
        assert_eq!(language_name("de_DE@euro").as_deref(), Some("de-DE"));
        assert_eq!(language_name("sr_RS.UTF-8@latin").as_deref(), Some("sr-Latn-RS"));
        assert_eq!(language_name("ko").as_deref(), Some("ko"));
        for none in ["C", "C.UTF-8", "POSIX", "", "/usr/share/x", "en_"] {
            assert_eq!(language_name(none), None, "{none}");
        }
    }

    #[test]
    fn the_time_since_the_start() {
        assert_eq!(uptime("350735.47 234388.90\n"), Some(Duration::from_secs_f64(350_735.47)));
        assert_eq!(uptime(""), None);
        assert_eq!(uptime("-1 0"), None);
    }

    #[test]
    fn a_process_and_its_cost() {
        // A name with spaces and parentheses
        let stat = "42 (a) b (c) S 1 42 42 0 -1 4194560 900 0 0 0 150 25 7 8 20 0 12 0 5000 1000000 500\n";
        assert_eq!(cost(stat), Some(Cost { cpu: Duration::from_millis(1750), threads: 12 }));
        assert_eq!(cost("42 (a) S 1"), None);
        assert_eq!(cost(""), None);
    }
}
