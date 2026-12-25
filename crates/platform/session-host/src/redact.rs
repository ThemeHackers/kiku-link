//! The session agent's log lines as they reach the core's log: counts and
//! states only.
//!
//! The agent runs code that also runs in the core's own process (the
//! [`crate::LocalHost`] path), and some of its log lines carry what only the
//! user's own log should hold: a device's or player's name, an endpoint ID,
//! a file path. Forwarded, those lines land in the core's log, which in
//! service mode is the machine's data and may go into a bug report. So each
//! forwarded line is reduced ([`reduce`]): by the agent before it leaves
//! (`LogForwardLayer`), and again by the core with what arrives (the core
//! cannot trust the agent), which also removes control characters (no
//! forged lines) and caps the length.
//!
//! What becomes a placeholder:
//! - quoted text (`"..."`, `\u{201C}...\u{201D}`): `<name>`. A log line that
//!   can run in the agent quotes the names it logs: a name without quotes
//!   cannot be told from the other words.
//! - a word with a backslash or a drive (`C:/`), and the few words between
//!   two such words (a path with spaces): `<path>`
//! - a word with a Linux or macOS path ([`posix_path_at`], the rule of the
//!   core's masker), and what follows it up to the next word with a '/', if
//!   that is close: `<path>`
//! - a file name with the extension of a program, library or data file:
//!   `<file>`
//! - an ID in braces (`{0.0.0.00000000}.{...}`) or a GUID: `<id>`
//! - a SID (`S-1-5-...`): `<sid>`
//! - a Bluetooth address: `<address>`
//! - a run of 16 or more hex digits with a letter (a key): `<hex>`

/// The longest line the core takes from the agent (characters)
pub(crate) const MAX_CHARS: usize = 2000;

/// Words between two path words that are taken as part of the path
const PATH_GAP: usize = 3;

/// File extensions whose names are redacted
const FILE_EXTENSIONS: &[&str] =
    &["exe", "dll", "sys", "lnk", "bat", "cmd", "ps1", "msi", "wav", "json", "txt", "log", "dmp", "pklg", "zip"];

/// The top folders of Linux and macOS systems
const POSIX_ROOTS: &[&str] = &[
    "home",
    "Users",
    "root",
    "var",
    "tmp",
    "private",
    "opt",
    "usr",
    "etc",
    "mnt",
    "media",
    "run",
    "Volumes",
    "Library",
    "Applications",
    "System",
];
/// A file name with one of these ends a Linux or macOS path at the next space
const FILE_ENDS: &[&str] = &[
    "log", "txt", "json", "csv", "md", "xml", "toml", "conf", "cfg", "ini", "plist", "service", "sh", "wav", "pklg",
    "bin", "dat", "dmp", "zip", "so", "dylib", "exe", "dll", "sys",
];
/// What stands before the '/' in a unit ("990 kbit/s", "3 /s")
const PER_SECOND: &[&str] =
    &["", "bit", "kbit", "Mbit", "B", "kB", "KB", "MB", "pkt", "pkts", "packets", "frames", "samples"];

/// A Linux or macOS path at `i`. A '/' is no sign of one by itself
/// ("audio/x-sbc", "3/4", "https://a.b/c", "/UPDATE"), so:
/// - `~/name`, `~user/` ([`home_folder`]) and `/folder/name` count at the
///   start of a word: at the start of the text, after white space (Rust's and
///   JSON's `\\n` too), an opening quote or bracket, `=`, `,`, `;`, `|` or
///   `file://`. The folder has no space and at least one letter.
/// - below a top folder of the system ([`POSIX_ROOTS`]) `/folder/name` also
///   counts after any other character that is no part of a path, a URL or an
///   ASCII word (`path:/home/...`, or a Japanese word).
///
/// Not `/rustc/...` (the standard library in a backtrace, on Windows too) and
/// `/users/...` in lower case, as in the core's masker.
fn posix_path_at(text: &str, i: usize) -> bool {
    let b = text.as_bytes();
    let home = home_folder(text, i);
    let slash = i + home.unwrap_or(0);
    let name_at = |k: usize| b.get(k).is_some_and(|&c| !name_ends(c) && c != b' ');
    // `~user/` tells the user's name with nothing after it too
    let user = home.is_some_and(|len| len > 1);
    if b.get(slash) != Some(&b'/') || !(user || name_at(slash + 1)) {
        return false;
    }
    let before = &text[..i];
    let prev = before.chars().next_back();
    let starts_word = prev.is_none_or(|c| c.is_whitespace() || "\"'`\u{201C}\u{2018}\u{AB}([{=,;|".contains(c))
        || ["file://", "\\n", "\\r", "\\t"].iter().any(|e| before.ends_with(e));
    if home.is_some() {
        return starts_word;
    }
    let mut end = slash + 1;
    while name_at(end) {
        end += 1;
    }
    let folder = &text[slash + 1..end];
    let mut next = end;
    while b.get(next) == Some(&b'/') {
        next += 1;
    }
    let exempt = folder == "rustc" || (folder != "Users" && folder.eq_ignore_ascii_case("Users"));
    if next == end || !name_at(next) || exempt {
        return false;
    }
    if POSIX_ROOTS.contains(&folder) {
        let joins = |c: char| c.is_ascii_alphanumeric() || "/\\._<>)]}~%&?#*$".contains(c);
        return starts_word || prev.is_some_and(|c| !joins(c));
    }
    starts_word && folder.chars().any(char::is_alphabetic)
}

/// The length of the home folder at `i`, up to the '/' after it: `~`, or `~`
/// and a user's name. A name starts with a letter or '_', as '~' before a
/// number means "about" ("~3/4"), and "~kbit/s" is a unit.
fn home_folder(text: &str, i: usize) -> Option<usize> {
    let after = text.as_bytes()[i..].starts_with(b"~").then(|| &text[i + 1..])?;
    let (user, _) = after.split_once('/')?;
    let starts = user.chars().next().is_none_or(|c| c.is_alphabetic() || c == '_');
    let word = after.split_whitespace().next().unwrap_or_default();
    (starts && user.chars().all(|c| c.is_alphanumeric() || "._-".contains(c)) && !ratio_or_unit(word))
        .then_some(1 + user.len())
}

/// A word with a '/' that is a ratio, a date or a unit ("3/4", "2026/12/23",
/// "kbit/s"), not a part of a path
fn ratio_or_unit(word: &str) -> bool {
    let word = word.trim_matches(|c| "()[],.;:".contains(c));
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit());
    word.contains('/')
        && (word.split('/').all(digits) || word.strip_suffix("/s").is_some_and(|unit| PER_SECOND.contains(&unit)))
}

/// `name` is a file's ([`FILE_ENDS`]), with or without punctuation after it
fn ends_as_file(name: &str) -> bool {
    let name = name.trim_end_matches(|c| "'`,;.)]".contains(c));
    name.rsplit_once('.').is_some_and(|(_, ext)| FILE_ENDS.iter().any(|e| e.eq_ignore_ascii_case(ext)))
}

/// What a file name cannot contain, and where a path stops
fn name_ends(c: u8) -> bool {
    c < 0x20 || b"\\/:*?\"<>|".contains(&c)
}

/// A forwarded log line without names, IDs, paths and control characters,
/// at most [`MAX_CHARS`] long
pub(crate) fn reduce(message: &str) -> String {
    // Bounded work for a line of any length: what is cut here is cut anyway
    let clean: String = message.chars().take(2 * MAX_CHARS).map(|c| if is_hidden(c) { ' ' } else { c }).collect();
    let mut out = redact_words(&redact_quotes(&clean));
    if let Some((cut, _)) = out.char_indices().nth(MAX_CHARS) {
        out.truncate(cut);
        out.push_str("...");
    }
    out
}

/// Control characters, and the format characters that change how a line
/// reads (bidirectional overrides, zero-width characters)
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// Quoted text becomes `<name>`; an unclosed quote takes the rest of the
/// line
fn redact_quotes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        let close = match c {
            '"' => '"',
            '\u{201C}' => '\u{201D}',
            _ => {
                out.push(c);
                continue;
            }
        };
        // Up to the closing quote; in "..." a backslash escapes the next
        // character (Rust's debug format)
        while let Some(n) = chars.next() {
            if n == close {
                break;
            }
            if close == '"' && n == '\\' {
                chars.next();
            }
        }
        out.push_str("<name>");
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Plain,
    Path,
    Other(&'static str),
}

/// One word of the line: its leading and trailing punctuation, its core,
/// and the white space after it
struct Word<'a> {
    lead: &'a str,
    core: &'a str,
    trail: &'a str,
    space: &'a str,
    kind: Kind,
}

const LEAD: &[char] = &['(', '[', '<', '\'', '`', ','];
const TRAIL: &[char] = &[')', ']', '>', ',', ';', ':', '.', '\'', '`', '!', '?'];

fn split_words(s: &str) -> Vec<Word<'_>> {
    let mut words = Vec::new();
    let mut rest = s;
    // White space before the first word
    let first = rest.len() - rest.trim_start().len();
    if first > 0 {
        words.push(Word { lead: "", core: "", trail: "", space: &rest[..first], kind: Kind::Plain });
        rest = &rest[first..];
    }
    while !rest.is_empty() {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        let space_len = after.len() - after.trim_start().len();
        let (space, next) = after.split_at(space_len);
        let core_start = word.len() - word.trim_start_matches(LEAD).len();
        let (lead, tail) = word.split_at(core_start);
        let core = tail.trim_end_matches(TRAIL);
        let trail = &tail[core.len()..];
        words.push(Word { lead, core, trail, space, kind: kind(core) });
        rest = next;
    }
    words
}

fn redact_words(s: &str) -> String {
    let mut words = split_words(s);
    // The words between two path words close together: a path with spaces
    let paths: Vec<usize> = words.iter().enumerate().filter(|(_, w)| w.kind == Kind::Path).map(|(i, _)| i).collect();
    for pair in paths.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let between = &words[a + 1..b];
        if b - a <= PATH_GAP + 1
            && words[a].trail.is_empty()
            && between.iter().all(|w| w.kind == Kind::Plain && w.trail.is_empty())
        {
            for w in &mut words[a + 1..b] {
                w.kind = Kind::Path;
            }
        }
    }
    join_posix_paths(&mut words);
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < words.len() {
        let w = &words[i];
        match w.kind {
            Kind::Plain => {
                out.push_str(w.lead);
                out.push_str(w.core);
                out.push_str(w.trail);
                out.push_str(w.space);
            }
            Kind::Other(placeholder) => {
                out.push_str(w.lead);
                out.push_str(placeholder);
                out.push_str(w.trail);
                out.push_str(w.space);
            }
            Kind::Path => {
                // One placeholder for the whole path
                let mut last = i;
                while last + 1 < words.len() && words[last + 1].kind == Kind::Path && words[last].trail.is_empty() {
                    last += 1;
                }
                out.push_str(w.lead);
                out.push_str("<path>");
                out.push_str(words[last].trail);
                out.push_str(words[last].space);
                i = last;
            }
        }
        i += 1;
    }
    out
}

/// A Linux or macOS path with spaces: only its first word starts as a path,
/// so the next word with a '/' ("/Users/x/Library/Application Support/y"),
/// at most [`PATH_GAP`] words on, and the words up to it belong to it. Not
/// after a file name, and not a ratio, a unit or a URL.
fn join_posix_paths(words: &mut [Word<'_>]) {
    let mut i = 0;
    while i < words.len() {
        let w = &words[i];
        i += 1;
        if w.kind != Kind::Path || w.core.contains('\\') || !w.core.contains('/') || ends_as_file(w.core) {
            continue;
        }
        let mut open = w.trail.is_empty();
        for j in i..words.len().min(i + PATH_GAP + 1) {
            let next = &words[j];
            if !open || next.kind == Kind::Path || ratio_or_unit(next.core) || next.core.contains("://") {
                break;
            }
            if next.core.contains('/') {
                for w in &mut words[i..=j] {
                    w.kind = Kind::Path;
                }
                // Goes on from this word
                i = j;
                break;
            }
            open = next.kind == Kind::Plain && next.trail.is_empty();
        }
    }
}

fn kind(core: &str) -> Kind {
    if core.is_empty() {
        return Kind::Plain;
    }
    let b = core.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/';
    let posix = b.iter().enumerate().any(|(i, c)| matches!(c, b'/' | b'~') && posix_path_at(core, i));
    if core.contains('\\') || drive || posix || core.starts_with("file:") {
        return Kind::Path;
    }
    if has_braced_id(core) || has_guid(core) {
        return Kind::Other("<id>");
    }
    if has_sid(core) {
        return Kind::Other("<sid>");
    }
    if has_address(core) {
        return Kind::Other("<address>");
    }
    if is_long_hex(core) {
        return Kind::Other("<hex>");
    }
    if let Some((stem, ext)) = core.rsplit_once('.')
        && !stem.is_empty()
        && FILE_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(ext))
    {
        return Kind::Other("<file>");
    }
    Kind::Plain
}

/// `{...}` holding 8 or more hex digits, dots and dashes
fn has_braced_id(s: &str) -> bool {
    s.split('{').skip(1).any(|part| {
        part.split_once('}').is_some_and(|(inner, _)| {
            inner.len() >= 8 && inner.bytes().all(|c| c.is_ascii_hexdigit() || c == b'.' || c == b'-')
        })
    })
}

/// 8-4-4-4-12 hex digits anywhere in `s`
fn has_guid(s: &str) -> bool {
    let b = s.as_bytes();
    let dash = |i: usize| matches!(i, 8 | 13 | 18 | 23);
    b.windows(36).any(|w| w.iter().enumerate().all(|(i, &c)| if dash(i) { c == b'-' } else { c.is_ascii_hexdigit() }))
}

/// `S-1-` and a digit: a SID, also inside a longer word (a pipe name)
fn has_sid(s: &str) -> bool {
    s.match_indices("S-1-").any(|(i, _)| s.as_bytes().get(i + 4).is_some_and(u8::is_ascii_digit))
}

/// Six pairs of hex digits joined by `:` or `-`
fn has_address(s: &str) -> bool {
    s.as_bytes().windows(17).any(|w| {
        let sep = w[2];
        (sep == b':' || sep == b'-')
            && (0..6).all(|k| w[k * 3].is_ascii_hexdigit() && w[k * 3 + 1].is_ascii_hexdigit())
            && (0..5).all(|k| w[k * 3 + 2] == sep)
    })
}

/// 16 or more hex digits (after an optional `0x`) with at least one letter
fn is_long_hex(s: &str) -> bool {
    let digits = s.strip_prefix("0x").unwrap_or(s);
    digits.len() >= 16
        && digits.bytes().all(|c| c.is_ascii_hexdigit())
        && digits.bytes().any(|c| c.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines of the agent's code paths as they are written today, and what
    /// the core's log gets
    #[test]
    fn names_ids_and_paths_do_not_reach_the_core() {
        let cases = [
            // session-host host/media/smtc.rs
            (r#"MCP: media player "Spotify Premium": playing"#, "MCP: media player <name>: playing"),
            (
                "MCP media: player \u{201C}SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify\u{201D} is \"Spotify\"",
                "MCP media: player <name> is <name>",
            ),
            (
                r"MCP media: player C:\Program Files\Mozilla Firefox\firefox.exe is <name>",
                "MCP media: player <path> is <name>",
            ),
            // audio-render render.rs and wav.rs
            (
                "voice link: rendering the microphone to \u{201C}Speakers (Realtek(R) Audio)\u{201D}, 48000 Hz, prefill 40 ms",
                "voice link: rendering the microphone to <name>, 48000 Hz, prefill 40 ms",
            ),
            (
                r"voice link: microphone to C:\Users\Jane Mary Doe\AppData\Local\Temp\mic.wav (16000 Hz)",
                "voice link: microphone to <path> (16000 Hz)",
            ),
            (
                r"voice link: C:\Users\jane\mic.wav written, 16000 samples (1.0 s)",
                "voice link: <path> written, 16000 samples (1.0 s)",
            ),
            // audio-capture devices.rs, loopback.rs; win-sys audio_policy.rs
            (
                "audio devices: setting default render endpoint to {0.0.0.00000000}.{a6d5c3f1-1d2e-4b5a-9c8d-0123456789ab}",
                "audio devices: setting default render endpoint to <id>",
            ),
            (
                r#"audio devices: 2 active render endpoints, default Some("{0.0.0.00000000}.{a6d5c3f1-1d2e-4b5a-9c8d-0123456789ab}")"#,
                "audio devices: 2 active render endpoints, default Some(<name>)",
            ),
            (
                r"audio capture: device not found: SWD\MMDEVAPI\{0.0.0.00000000}.{a6d5c3f1-1d2e-4b5a-9c8d-0123456789ab}",
                "audio capture: device not found: <path>",
            ),
            (
                "audio_policy: default input a6d5c3f1-1d2e-4b5a-9c8d-0123456789ab (Console): 0x00000000",
                "audio_policy: default input <id> (Console): 0x00000000",
            ),
            // audio-capture apps.rs, mixer.rs
            ("audio apps: Discord.exe: 2 processes", "audio apps: <file>: 2 processes"),
            (
                "mixer: spotify.exe: volume Some(20), muted None: Ok(1)",
                "mixer: <file>: volume Some(20), muted None: Ok(1)",
            ),
            // win-sys autostart.rs, elevation.rs, pipe.rs
            (
                r#"autostart: write HKCU\Software\Microsoft\Windows\CurrentVersion\Run\BlueCaster = "C:\BlueCaster\bluecaster-core.exe" --background: Ok(())"#,
                "autostart: write <path> = <name> --background: Ok(())",
            ),
            (
                r"pipe: instance of \\.\pipe\bluecaster-agent-S-1-5-21-1004336348-1177238915-682003330-1001 created (first true, owner S-1-5-21-1004336348-1177238915-682003330-1001)",
                "pipe: instance of <path> created (first true, owner <sid>)",
            ),
            // The log header: bluecaster-core 3.0.3 (x86_64) starting: ..., <exe path>
            (
                r"bluecaster-core 3.0.3 (x86_64) starting: pid 4, Windows build 26200, C:\Users\jane\AppData\Local\Programs\BlueCaster\bluecaster-core.exe",
                "bluecaster-core 3.0.3 (x86_64) starting: pid 4, Windows build 26200, <path>",
            ),
            ("file:///C:/Users/jane/x.wav opened", "<path> opened"),
            ("C:/Users/jane/x.wav opened", "<path> opened"),
            // Should never be there, and are not forwarded if they are
            ("key for 00:1A:7D:DA:71:13 stored", "key for <address> stored"),
            ("link key 0123456789abcdef0123456789abcdef", "link key <hex>"),
        ];
        for (line, want) in cases {
            assert_eq!(reduce(line), want, "{line}");
            // The core reduces again what the agent reduced: no change
            assert_eq!(reduce(want), want, "{want}");
        }
    }

    #[test]
    fn counts_and_states_are_kept() {
        for line in [
            "capture agent: channel opened (2 open)",
            "MCP: dry run: PLAY (nothing sent to Windows)",
            "media key PlayPause: dry run, not sent",
            "shell (test): tray model 1 with 1 menu item(s)",
            "render: channel closed, 12 record(s) read (0 open)",
            "audio capture started: 48000 Hz, 2 ch, F32, event mode, period 10 ms",
            "capture agent: open failed (DeviceNotFound, HRESULT Some(80070490))",
            "audio capture: loop running, wait 10 ms, qpc 1234567890123456789, buffer 3840 bytes",
            "voice link: render last 10 s: 480000 frames, 0 silence, 0 underruns, 0 overflow",
            "session agent: lost (process 4242, the pipe was closed), 0 request(s) failed",
            "12:34:56 tick, version 3.0.3, ratio 1.5.",
        ] {
            assert_eq!(reduce(line), line);
        }
    }

    #[test]
    fn linux_and_macos_paths_do_not_reach_the_core() {
        for (line, want) in [
            ("voice link: /home/taro/mic.wav written, 16000 samples", "voice link: <path> written, 16000 samples"),
            ("dump: /Users/taro/Library/Application Support/BlueCaster/logs/x.log", "dump: <path>"),
            ("in /Users/taro/Library/Application Support/BlueCaster/logs, 3 files", "in <path>, 3 files"),
            ("open /Volumes/Taro Yamada Disk/a b/c.wav (3.0 MB)", "open <path> (3.0 MB)"),
            ("temp /private/var/folders/x1/abc123/T/bc.sock: refused", "temp <path>: refused"),
            ("socket=/run/user/1000/bluecaster.sock", "<path>"),
            ("config ~/.config/bluecaster found", "config <path> found"),
            ("config ~taro/.config/bluecaster found", "config <path> found"),
            ("('/mnt/c/Users/taro/x') and path:/home/taro", "('<path>') and <path>"),
            ("file:///home/taro/x.wav opened", "<path> opened"),
            ("moved /home/a/x.log to /tmp/b/x.log", "moved <path>"),
            ("/home/taro/x.log 3/4 done, audio/x-sbc", "<path> 3/4 done, audio/x-sbc"),
            ("/usr/bin/bluecaster at 990 kbit/s", "<path> at 990 kbit/s"),
        ] {
            assert_eq!(reduce(line), want, "{line}");
            assert_eq!(reduce(want), want, "{want}");
        }
        for line in [
            "https://example.com/a/b and https://example.com/home/x",
            "audio/x-sbc over L2CAP/AVDTP, A2DP/AVRCP and/or HFP",
            "3/4 of 48000/2, 1/6 voice links on 2026/12/23 (87.5 /s)",
            "990 kbit/s, 84 pkt/s, 5 ms/frame",
            r"at /rustc/0123456789/library/std/src/backtrace.rs:331",
            "started with /UPDATE /SILENT, ~3/4 done, ~5 ms, ~48 kHz, ~990 kbit/s",
        ] {
            assert_eq!(reduce(line), line);
        }
    }

    /// The two maskers' cases (posix_paths.txt): the same texts hold a path
    #[test]
    fn what_counts_as_a_path_is_as_in_the_maskers() {
        for line in include_str!("../../../app/ui-model/src/posix_paths.txt").lines() {
            let paths = |text: &str| (0..text.len()).any(|i| text.is_char_boundary(i) && posix_path_at(text, i));
            if let Some(text) = line.strip_prefix("< ") {
                assert!(paths(text), "{text}");
            } else if let Some(text) = line.strip_prefix("= ") {
                assert!(!paths(text), "{text}");
            }
        }
    }

    #[test]
    fn no_forged_lines_and_no_endless_lines() {
        assert_eq!(
            reduce("done\n2026-11-22 12:00:00.000  INFO bluecaster_core: fake"),
            "done 2026-11-22 12:00:00.000  INFO bluecaster_core: fake"
        );
        assert_eq!(reduce("a\u{202E}b\u{200B}c\r\u{1b}[31m"), "a b c  [31m");
        let long = "x".repeat(MAX_CHARS * 3);
        let cut = reduce(&long);
        assert_eq!(cut.chars().count(), MAX_CHARS + 3);
        assert!(cut.ends_with("..."));
        // Multi-byte characters are cut whole
        assert_eq!(reduce(&"\u{3042}".repeat(MAX_CHARS + 1)).chars().count(), MAX_CHARS + 3);
    }

    #[test]
    fn quotes_without_an_end_take_the_rest() {
        assert_eq!(reduce(r#"player "Spot\"ify" ok"#), "player <name> ok");
        assert_eq!(reduce(r#"player "Spotify: playing"#), "player <name>");
        assert_eq!(reduce("player \u{201C}Spotify: playing"), "player <name>");
        assert_eq!(reduce(""), "");
        assert_eq!(reduce("  two  spaces "), "  two  spaces ");
    }
}
