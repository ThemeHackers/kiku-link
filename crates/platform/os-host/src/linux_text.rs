//! Reads what Linux says in /proc, in os-release and in the language variables. Plain text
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

/// The distribution and the kernel as one text ("Ubuntu 24.04.3 LTS, kernel
/// 6.8.0-45-generic"), from the files `os-release` and
/// `/proc/sys/kernel/osrelease`. None when neither says anything.
pub(crate) fn version(os_release: Option<&str>, kernel: Option<&str>) -> Option<String> {
    let name = os_release.and_then(distribution);
    let kernel = kernel.map(str::trim).filter(|k| !k.is_empty());
    match (name, kernel) {
        (None, None) => None,
        (Some(name), None) => Some(name),
        (name, Some(kernel)) => Some(format!("{}, kernel {kernel}", name.as_deref().unwrap_or("Linux"))),
    }
}

/// The distribution's name with its version, from an os-release file
/// (os-release(5)): PRETTY_NAME, else NAME and VERSION_ID
fn distribution(os_release: &str) -> Option<String> {
    let field = |name: &str| {
        // From the end: as in a shell, the last one counts
        let mut fields = os_release.lines().rev().filter_map(|l| l.trim().split_once('='));
        fields.find(|(n, _)| *n == name).map(|(_, v)| unquoted(v)).filter(|v| !v.is_empty())
    };
    field("PRETTY_NAME").or_else(|| {
        let name = field("NAME")?;
        Some(match field("VERSION_ID") {
            Some(version) => format!("{name} {version}"),
            None => name,
        })
    })
}

/// A value as a shell assignment writes it: in quotes of either kind or none.
/// Outside single quotes, a backslash keeps the character after it.
fn unquoted(value: &str) -> String {
    let value = value.trim();
    let inside = |quote: char| value.strip_prefix(quote).and_then(|v| v.strip_suffix(quote));
    if let Some(literal) = inside('\'') {
        return literal.trim().to_owned();
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = inside('"').unwrap_or(value).chars();
    while let Some(c) = chars.next() {
        out.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    out.trim().to_owned()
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
    fn the_distribution_and_the_kernel() {
        let ubuntu = "PRETTY_NAME=\"Ubuntu 24.04.3 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nID=ubuntu\n";
        let kernel = Some("6.8.0-45-generic\n");
        assert_eq!(version(Some(ubuntu), kernel).as_deref(), Some("Ubuntu 24.04.3 LTS, kernel 6.8.0-45-generic"));
        assert_eq!(version(Some(ubuntu), None).as_deref(), Some("Ubuntu 24.04.3 LTS"));
        // Without the file, or without a name in it
        for none in [None, Some(""), Some("# nothing\nID=x\nVERSION_ID=1\n")] {
            assert_eq!(version(none, kernel).as_deref(), Some("Linux, kernel 6.8.0-45-generic"));
            assert_eq!(version(none, Some("\n")), None);
        }
    }

    #[test]
    fn the_distributions_name() {
        assert_eq!(distribution("NAME=Fedora\nVERSION_ID=43\n").as_deref(), Some("Fedora 43"));
        assert_eq!(distribution("NAME='Arch Linux'\nPRETTY_NAME=\n").as_deref(), Some("Arch Linux"));
        // A comment is no field, and the last value counts
        let twice = "#PRETTY_NAME=a\nPRETTY_NAME=b\r\n PRETTY_NAME=\"c\"\n";
        assert_eq!(distribution(twice).as_deref(), Some("c"));
        assert_eq!(distribution("PRETTY_NAME").as_deref(), None);
    }

    #[test]
    fn values_as_a_shell_writes_them() {
        for (value, text) in [
            ("plain", "plain"),
            ("\"two words\"", "two words"),
            (r#""a \"b\" \$c \\ d""#, r#"a "b" $c \ d"#),
            (r"'a \ b'", r"a \ b"),
            ("\"open", "\"open"),
            ("\"", "\""),
            ("", ""),
        ] {
            assert_eq!(unquoted(value), text, "{value}");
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
