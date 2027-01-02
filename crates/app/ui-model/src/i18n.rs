//! Translations: the flat JSON files of app/lang (shared with the core), all
//! built in. A key missing from a language shows the English text, as in v1.
//!
//! A text that names Windows can have a second one for the other systems,
//! under its key with [`SYSTEM_SUFFIX`]: the lookup takes that one there. The
//! suffix is for these pairs only.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};

use ipc::Msg;

/// The texts of a language: parts of its file as it is in the program, a
/// copy only where the JSON has an escape
type Dict = HashMap<&'static str, Cow<'static, str>>;

/// The languages of app/lang: code (file name) -> name in that language
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ja", "日本語"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("es", "Español"),
    ("ko", "한국어"),
    ("zh-CN", "简体中文"),
    ("zh-TW", "繁體中文"),
    ("uk", "Українська"),
    ("ru", "Русский"),
    ("th", "ไทย"),
    ("tr", "Türkçe"),
    ("pt-BR", "Português (Brasil)"),
];

fn source(code: &str) -> Option<&'static str> {
    Some(match code {
        "en" => include_str!("../../../../app/lang/en.json"),
        "ja" => include_str!("../../../../app/lang/ja.json"),
        "de" => include_str!("../../../../app/lang/de.json"),
        "fr" => include_str!("../../../../app/lang/fr.json"),
        "es" => include_str!("../../../../app/lang/es.json"),
        "ko" => include_str!("../../../../app/lang/ko.json"),
        "zh-CN" => include_str!("../../../../app/lang/zh-CN.json"),
        "zh-TW" => include_str!("../../../../app/lang/zh-TW.json"),
        "uk" => include_str!("../../../../app/lang/uk.json"),
        "ru" => include_str!("../../../../app/lang/ru.json"),
        "th" => include_str!("../../../../app/lang/th.json"),
        "tr" => include_str!("../../../../app/lang/tr.json"),
        "pt-BR" => include_str!("../../../../app/lang/pt-BR.json"),
        _ => return None,
    })
}

fn parse(code: &str) -> Option<Arc<Dict>> {
    #[derive(serde::Deserialize)]
    struct Text<'a>(#[serde(borrow)] Cow<'a, str>);
    let texts: HashMap<&'static str, Text<'static>> = serde_json::from_str(source(code)?).ok()?;
    let dict: Dict = texts.into_iter().map(|(k, t)| (k, t.0)).collect();
    Some(Arc::new(dict))
}

static ENGLISH: LazyLock<Arc<Dict>> = LazyLock::new(|| parse("en").expect("app/lang/en.json is valid"));

struct Current {
    code: &'static str,
    dict: Arc<Dict>,
}

static CURRENT: LazyLock<RwLock<Current>> =
    LazyLock::new(|| RwLock::new(Current { code: "en", dict: ENGLISH.clone() }));

/// The current language's code
pub fn lang() -> &'static str {
    CURRENT.read().unwrap_or_else(|e| e.into_inner()).code
}

/// A label with the colon its language puts after it: a full-width one in
/// Chinese, a space before it in French
pub fn with_colon(label: &str) -> String {
    match lang() {
        "zh-CN" | "zh-TW" => format!("{label}\u{ff1a}"),
        "fr" => format!("{label} :"),
        _ => format!("{label}:"),
    }
}

/// "<label>: <value>" as the language writes it ([`with_colon`]; no space
/// after a full-width colon)
pub fn labelled(label: &str, value: &str) -> String {
    match lang() {
        "zh-CN" | "zh-TW" => format!("{label}\u{ff1a}{value}"),
        _ => format!("{} {value}", with_colon(label)),
    }
}

/// The language of `code` (unknown codes: English)
fn resolve(code: &str) -> Current {
    let known = LANGUAGES.iter().find(|(c, _)| *c == code).map(|(c, _)| *c);
    match known.and_then(|c| parse(c).map(|d| (c, d))) {
        Some((c, dict)) if c != "en" => Current { code: c, dict },
        _ => Current { code: "en", dict: ENGLISH.clone() },
    }
}

/// Switches the language (unknown codes: English) -> whether it changed
pub fn set_language(code: &str) -> bool {
    if code == lang() {
        return false;
    }
    let next = resolve(code);
    let changed = next.code != lang();
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = next;
    changed
}

/// A printf argument: text is inserted as it is, a number gets the
/// precision, sign and integer conversion the placeholder asks for
#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Str(String),
    Num(f64),
}

impl From<&str> for Arg {
    fn from(s: &str) -> Arg {
        Arg::Str(s.to_owned())
    }
}
impl From<String> for Arg {
    fn from(s: String) -> Arg {
        Arg::Str(s)
    }
}
impl From<&String> for Arg {
    fn from(s: &String) -> Arg {
        Arg::Str(s.clone())
    }
}
macro_rules! num_arg {
    ($($t:ty),*) => {$(
        impl From<$t> for Arg {
            fn from(n: $t) -> Arg {
                Arg::Num(n as f64)
            }
        }
    )*};
}
num_arg!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64);

/// Ends the key of a text shown in place of its pair's outside Windows
const SYSTEM_SUFFIX: &str = "_system";

/// The text of `key` in `dict`, else in English: outside Windows the one for
/// the other systems first
fn lookup<'a>(dict: &'a Dict, key: &str, windows: bool) -> Option<&'a str> {
    let text = |key: &str| dict.get(key).or_else(|| ENGLISH.get(key)).map(|t| &**t);
    if windows { text(key) } else { text(&format!("{key}{SYSTEM_SUFFIX}")).or_else(|| text(key)) }
}

/// Texts for this thread only, in place of the current language's: tests
/// that share the process keep theirs
#[cfg(feature = "test-support")]
pub mod for_tests {
    use std::collections::BTreeSet;

    use super::*;

    thread_local! {
        static TEXTS: std::cell::RefCell<Option<Arc<Dict>>> = const { std::cell::RefCell::new(None) };
        static ASKED: std::cell::RefCell<BTreeSet<String>> = const { std::cell::RefCell::new(BTreeSet::new()) };
    }

    /// The keys of the texts asked for on this thread since the last call,
    /// while [`show`] is in force
    pub fn asked() -> BTreeSet<String> {
        ASKED.with(|a| std::mem::take(&mut *a.borrow_mut()))
    }

    /// The English text of `key` outside Windows, whatever system this is
    pub fn elsewhere(key: &str) -> &str {
        lookup(&ENGLISH, key, false).unwrap_or(key)
    }

    /// Shows the language `code` on this thread, each text `times` over (a
    /// language far longer than any there is)
    pub fn show(code: &str, times: usize) {
        let dict = parse(code).unwrap_or_else(|| panic!("no language {code}"));
        // Every key: one the language lacks shows its English text
        let texts = ENGLISH.keys().filter_map(|key| lookup(&dict, key, true).map(|t| (*key, t)));
        let texts = texts.map(|(key, t)| (key, Cow::Owned(vec![t; times].join(" ")))).collect();
        TEXTS.with(|c| *c.borrow_mut() = Some(Arc::new(texts)));
    }

    pub(super) fn template(key: &str) -> Option<String> {
        ASKED.with(|a| a.borrow_mut().insert(key.to_owned()));
        TEXTS.with(|c| c.borrow().as_ref().map(|d| lookup(d, key, cfg!(windows)).unwrap_or(key).to_owned()))
    }
}

fn template(key: &str) -> String {
    #[cfg(feature = "test-support")]
    if let Some(text) = for_tests::template(key) {
        return text;
    }
    let cur = CURRENT.read().unwrap_or_else(|e| e.into_inner());
    lookup(&cur.dict, key, cfg!(windows)).unwrap_or(key).to_owned()
}

/// The text of `key` in the current language. Shown as it is, as v1 did:
/// some strings have a literal "%" ("about 80% little room") that is no
/// placeholder
pub fn t(key: &str) -> String {
    template(key)
}

/// The text of `key` in the current language with printf arguments
pub fn tf(key: &str, args: &[Arg]) -> String {
    let template = template(key);
    if args.is_empty() { template } else { printf(&template, args) }
}

/// `t!("key")`, or `t!("key", a, b)` with printf arguments (text or numbers)
#[macro_export]
macro_rules! t {
    ($key:expr) => {
        $crate::i18n::t($key)
    };
    ($key:expr, $($arg:expr),+ $(,)?) => {
        $crate::i18n::tf($key, &[$($crate::i18n::Arg::from($arg)),+])
    };
}

fn msg_args(msg: &Msg) -> Vec<Arg> {
    msg.args.iter().map(Arg::from).collect()
}

/// The text of a core message
pub fn tm(msg: Option<&Msg>) -> String {
    match msg {
        Some(m) if !m.key.is_empty() => tf(&m.key, &msg_args(m)),
        _ => String::new(),
    }
}

/// The English text of a core message, as the core's Msg::english makes it
/// (the text fields next to a Msg, such as FlowStepView.detail)
pub fn english_text(msg: &Msg) -> String {
    let template = english(&msg.key);
    if msg.args.is_empty() { template } else { printf(&template, &msg_args(msg)) }
}

/// The English text of `key`, whatever language is shown
pub fn english(key: &str) -> String {
    ENGLISH.get(key).map_or(key, |t| t).to_owned()
}

/// Whether a key exists in English
pub fn has_key(key: &str) -> bool {
    ENGLISH.contains_key(key)
}

/// Whether a key exists in the language `code` itself (not by falling back
/// to English)
pub fn has_key_in(code: &str, key: &str) -> bool {
    parse(code).is_some_and(|d| d.contains_key(key))
}

/// printf-style formatting of the translation strings (%s %d %u %zu %llu
/// %.1f %+d %%), as the core's Msg::english does
/// (crates/app/core/src/messages.rs)
pub fn printf(template: &str, args: &[Arg]) -> String {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::with_capacity(template.len() + 16);
    let mut next = 0;
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        // %% or %[flags][width][.prec][length]conv; anything else stays
        let mut j = i + 1;
        if chars.get(j) == Some(&'%') {
            out.push('%');
            i = j + 1;
            continue;
        }
        let mut flags = String::new();
        while let Some(c) = chars.get(j).filter(|c| "-+#0".contains(**c)) {
            flags.push(*c);
            j += 1;
        }
        let mut width = String::new();
        while let Some(c) = chars.get(j).filter(|c| c.is_ascii_digit()) {
            width.push(*c);
            j += 1;
        }
        let mut prec: Option<usize> = None;
        if chars.get(j) == Some(&'.') && chars.get(j + 1).is_some_and(|c| c.is_ascii_digit()) {
            let mut p = String::new();
            j += 1;
            while let Some(c) = chars.get(j).filter(|c| c.is_ascii_digit()) {
                p.push(*c);
                j += 1;
            }
            prec = p.parse().ok();
        }
        for len in ["hh", "ll", "h", "l", "z", "j", "t"] {
            let l: Vec<char> = len.chars().collect();
            if chars[j.min(chars.len())..].starts_with(&l) {
                j += l.len();
                break;
            }
        }
        let Some(conv) = chars.get(j).copied().filter(|c| "diuxXfFeEgGcsp".contains(*c)) else {
            out.push('%');
            i += 1;
            continue;
        };
        i = j + 1;
        let arg = args.get(next);
        next += 1;
        let Some(arg) = arg else { continue };
        let mut s = match arg {
            Arg::Str(s) => s.clone(),
            Arg::Num(n) => {
                let mut s = match conv {
                    'f' | 'F' => format!("{:.*}", prec.unwrap_or(6), n),
                    'd' | 'i' | 'u' => format!("{}", n.trunc() as i64),
                    'x' => format!("{:x}", n.trunc() as i64),
                    'X' => format!("{:X}", n.trunc() as i64),
                    _ => js_number(*n),
                };
                if flags.contains('+') && *n >= 0.0 && "dif".contains(conv) {
                    s.insert(0, '+');
                }
                s
            }
        };
        if let Ok(w) = width.parse::<usize>() {
            let len = s.chars().count();
            if len < w {
                let pad = w - len;
                if flags.contains('-') {
                    s.extend(std::iter::repeat_n(' ', pad));
                } else {
                    let fill = if flags.contains('0') { '0' } else { ' ' };
                    s = std::iter::repeat_n(fill, pad).chain(s.chars()).collect();
                }
            }
        }
        out.push_str(&s);
    }
    out
}

/// A number as JavaScript's String() writes it: no ".0" on whole numbers
pub fn js_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 { format!("{}", n as i64) } else { format!("{n}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<Arg> {
        v.iter().map(|x| Arg::from(*x)).collect()
    }

    #[test]
    fn printf_fills_the_placeholders_the_language_files_use() {
        assert_eq!(
            printf("try %d/%d, %zu found, %.1f kHz, 100%%", &s(&["2", "3", "4", "48.0"])),
            "try 2/3, 4 found, 48.0 kHz, 100%"
        );
        assert_eq!(
            printf("%s (%s), Bluetooth %s, L2CAP MTU %u", &s(&["sink", "host", "5.0", "672"])),
            "sink (host), Bluetooth 5.0, L2CAP MTU 672"
        );
        assert_eq!(printf("%llu dropped (%.2f%%)", &s(&["12", "0.50"])), "12 dropped (0.50%)");
    }

    #[test]
    fn printf_formats_numbers_by_the_conversion() {
        assert_eq!(printf("%.1f kHz", &[44.1.into()]), "44.1 kHz");
        assert_eq!(printf("%.0f kbps", &[989.6.into()]), "990 kbps");
        assert_eq!(printf("%d", &[3.7.into()]), "3");
        assert_eq!(printf("RSSI %+d dB", &[4.into()]), "RSSI +4 dB");
        assert_eq!(printf("RSSI %+d dB", &[(-4).into()]), "RSSI -4 dB");
    }

    #[test]
    fn printf_leaves_missing_arguments_empty() {
        assert_eq!(printf("a %s b %s", &s(&["x"])), "a x b ");
    }

    // The language is global and tests run in parallel, so no test
    // switches it: the other modules' tests read English texts
    #[test]
    fn translations() {
        assert_eq!(t!("status.connecting_retry", 2, 3), "Connection failed, trying again (2/3)...");
        let msg = Msg { key: "status.scan_complete".into(), args: vec!["4".into()] };
        assert_eq!(tm(Some(&msg)), "Scan complete: 4 device(s) found");
        // An unknown key shows itself, so it is noticed
        assert_eq!(t("no.such.key"), "no.such.key");
        let text = |code: &str, key: &str| resolve(code).dict.get(key).cloned().unwrap_or_default();
        assert_eq!(resolve("ja").code, "ja");
        assert_eq!(text("ja", "ui.nav.home"), "ホーム");
        assert_eq!(text("de", "ui.nav.home"), "Start");
        assert_ne!(text("de", "connection.connect"), "");
        assert_eq!(resolve("th").code, "th");
        assert_eq!(text("th", "_language_name"), "ไทย");
        assert_eq!(text("th", "ui.nav.home"), "หน้าหลัก");
        assert_eq!(resolve("xx").code, "en");
        assert_eq!(text("xx", "ui.nav.home"), "Home");
    }

    /// Every language carries every key of en.json: one missing falls back to
    /// English (the screen is half translated), so no test noticed them
    #[test]
    fn every_language_has_every_key() {
        for (code, _) in LANGUAGES {
            let dict = parse(code).unwrap();
            let missing: Vec<&&str> = ENGLISH.keys().filter(|k| !dict.contains_key(*k)).collect();
            assert!(
                missing.is_empty(),
                "{code}.json has no {}/{} key(s): {:?}",
                missing.len(),
                ENGLISH.len(),
                &missing[..missing.len().min(8)]
            );
        }
    }

    #[test]
    fn the_other_systems_have_texts_of_their_own() {
        let text = |code: &str, key: &str, windows: bool| lookup(&resolve(code).dict, key, windows).unwrap().to_owned();
        let key = "capture.volume_sync";
        assert_eq!(text("en", key, true), "Windows Volume Sync");
        assert_eq!(text("en", key, false), "System Volume Sync");
        assert!(text("ja", key, true).contains("Windows"));
        assert!(!text("ja", key, false).contains("Windows"));
        // Shift with Shut down does something on Windows only
        for key in WINDOWS_ADVICE {
            assert!(text("en", key, true).contains("Shift"), "{key}");
            for (code, _) in LANGUAGES {
                let other = text(code, key, false);
                assert!(!["Shift", "Umschalt", "Mayús", "Maj "].iter().any(|k| other.contains(k)), "{code}: {key}");
            }
        }
        // One text for every system
        for windows in [true, false] {
            assert_eq!(text("en", "settings.theme", windows), "Theme");
            assert_eq!(text("en", "receiver.source", windows), "Source");
        }
        // This system's
        assert_eq!(t(key), text("en", key, cfg!(windows)));
        assert_eq!(lookup(&ENGLISH, "no.such.key", false), None);
    }

    /// `text` says "PC", which a Mac is not called, as a word of its own: also
    /// beside Japanese or Korean letters
    fn says_pc(text: &str) -> bool {
        text.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "PC" | "PCs"))
    }

    /// Texts with steps for Windows only that do not name it: Shift with Shut
    /// down skips its fast startup
    const WINDOWS_ADVICE: [&str; 2] = ["error.firmware_load_failed", "error.btstack_no_answer"];

    /// The suffix is the lookup's: a key that ends in it for another reason
    /// would replace the text of the key before it
    #[test]
    fn every_system_text_pairs_with_one_that_names_windows_or_a_pc() {
        let pairs: Vec<&str> = ENGLISH.keys().copied().filter(|k| k.ends_with(SYSTEM_SUFFIX)).collect();
        assert!(!pairs.is_empty());
        for key in pairs {
            let base = key.strip_suffix(SYSTEM_SUFFIX).unwrap();
            let windows = ENGLISH.get(base).unwrap_or_else(|| panic!("{key} has no {base}"));
            assert!(
                windows.contains("Windows")
                    || windows.contains("WinUSB")
                    || says_pc(windows)
                    || WINDOWS_ADVICE.contains(&base),
                "{base} names neither Windows nor a PC"
            );
            for (code, _) in LANGUAGES {
                let text = resolve(code).dict.get(key).cloned().unwrap_or_default();
                assert!(!text.is_empty(), "{code}: {key} is missing");
                for name in ["Windows", "WinUSB", "Zadig"] {
                    assert!(!text.contains(name), "{code}: {key} names {name}");
                }
                // "PC" in Russian and Ukrainian, and in Japanese
                assert!(!says_pc(&text) && !text.contains("ПК") && !text.contains("パソコン"), "{code}: {key} says PC");
            }
        }
    }

    #[test]
    fn lists_every_language_file() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../app/lang");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".json").map(str::to_owned))
            .collect();
        files.sort();
        let mut codes: Vec<String> = LANGUAGES.iter().map(|(c, _)| (*c).to_owned()).collect();
        codes.sort();
        assert_eq!(codes, files);
        for (code, name) in LANGUAGES {
            let texts = parse(code).unwrap();
            assert_eq!(texts.get("_language_name").map(|t| &**t), Some(*name));
            // Every text as the file has it
            let file: HashMap<String, String> = serde_json::from_str(source(code).unwrap()).unwrap();
            assert_eq!(texts.len(), file.len(), "{code}");
            assert!(file.iter().all(|(k, v)| texts.get(k.as_str()).is_some_and(|t| t == v)), "{code}");
        }
    }
}
