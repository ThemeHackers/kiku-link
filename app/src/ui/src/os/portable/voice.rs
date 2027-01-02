//! The voices of macOS and Linux, through the program each has for them, which
//! writes the speech to a file or to its output. A voice that plays the speech
//! itself is of no use: it has to reach one speaker.
//!
//! - macOS: `say`, which every Mac has
//! - Linux: `espeak-ng`, or the older `espeak`, where one is installed. The
//!   desktop's own speech service (Speech Dispatcher) only plays.
//!
//! Not run on a Mac yet.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The program that speaks; None: there is no voice here
fn program() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        // Its full path, so that nothing in PATH takes its place
        return Some(PathBuf::from("/usr/bin/say")).filter(|p| p.is_file());
    }
    installed(&std::env::var_os("PATH")?)
}

fn installed(path: &OsStr) -> Option<PathBuf> {
    let folders: Vec<PathBuf> = std::env::split_paths(path).filter(|f| f.is_absolute()).collect();
    ["espeak-ng", "espeak"].iter().find_map(|name| folders.iter().map(|f| f.join(name)).find(|p| p.is_file()))
}

/// Whether this system has a voice
pub fn available() -> bool {
    program().is_some()
}

/// `text` spoken by a voice of `lang` ("ru", "pt-BR"), else by the usual one:
/// a WAVE file
pub fn speak(text: &str, lang: &str) -> Result<Vec<u8>, String> {
    let program = program().ok_or("no voice is installed")?;
    if cfg!(target_os = "macos") { say(program, text, lang) } else { espeak(program, text, lang) }
}

/// What a program writes to its output
fn output(command: &mut Command) -> Result<Vec<u8>, String> {
    let out = command.stdin(Stdio::null()).stderr(Stdio::null()).output().map_err(|e| format!("no speech: {e}"))?;
    if out.status.success() { Ok(out.stdout) } else { Err(format!("no speech: {}", out.status)) }
}

// ---- Linux ------------------------------------------------------------------

fn espeak(program: PathBuf, text: &str, lang: &str) -> Result<Vec<u8>, String> {
    let speak = |voice: &[&str]| {
        // -b 1: the text is UTF-8, whatever the locale
        output(Command::new(&program).args(["--stdout", "-b", "1"]).args(voice).args(["--", text]))
            .and_then(|wav| if wav.is_empty() { Err("no speech: nothing came".into()) } else { Ok(wav) })
    };
    // It fails for a language it has no voice of
    speak(&["-v", &espeak_voice(lang)]).or_else(|_| speak(&[]))
}

/// Its voices have the languages' names in small letters, and Chinese by the
/// name of Mandarin
fn espeak_voice(lang: &str) -> String {
    match lang.to_ascii_lowercase() {
        zh if zh.starts_with("zh") => "cmn".into(),
        lang => lang,
    }
}

// ---- macOS ------------------------------------------------------------------

/// Through a file: `say` cannot write to a pipe
fn say(program: PathBuf, text: &str, lang: &str) -> Result<Vec<u8>, String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let file = std::env::temp_dir().join(format!("bluecaster-say-{}-{number}.wav", std::process::id()));
    let voices = output(Command::new(&program).args(["-v", "?"])).unwrap_or_default();
    let mut command = Command::new(&program);
    if let Some(voice) = say_voice(&String::from_utf8_lossy(&voices), lang) {
        command.args(["-v", &voice]);
    }
    command.args(["--file-format=WAVE", "--data-format=LEI16@22050", "-o"]).arg(&file).arg(text);
    let spoken = output(&mut command).and_then(|_| std::fs::read(&file).map_err(|e| format!("no speech: {e}")));
    let _ = std::fs::remove_file(&file);
    spoken
}

/// The voice of `lang` in the list of `say -v ?`, else the first one of its
/// language; None: the user's usual voice. The list starts with American joke
/// voices (Bells, Bubbles), so English alone is taken from elsewhere. A line of
/// the list:
/// `Eddy (English (UK)) en_GB    # Hello! My name is Eddy.`
fn say_voice(list: &str, lang: &str) -> Option<String> {
    let lang = lang.replace('-', "_").to_lowercase();
    let voices: Vec<(&str, String)> = list
        .lines()
        .filter_map(|line| {
            let (voice, of) = line.split_once('#')?.0.trim_end().rsplit_once(char::is_whitespace)?;
            Some((voice.trim(), of.replace('-', "_").to_lowercase()))
        })
        .collect();
    let language = |l: &str| l.split('_').next().unwrap_or_default().to_owned();
    let exact = voices.iter().find(|(_, of)| *of == lang);
    let near = || voices.iter().find(|(_, of)| language(of) == language(&lang) && of != "en_us");
    exact.or_else(near).map(|(voice, _)| (*voice).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_of_the_language_is_chosen() {
        let list = "Albert              en_US    # Hello! My name is Albert.\n\
                    Eddy (English (UK)) en_GB    # Hello! My name is Eddy.\n\
                    Joana               pt_PT    # Olá! Chamo-me Joana.\n\
                    Luciana             pt_BR    # Olá! O meu nome é Luciana.\n\
                    Meijia              zh_TW    # 你好，我叫美佳。\n\
                    no voice\n";
        let voice = |lang: &str| say_voice(list, lang);
        assert_eq!(voice("en").as_deref(), Some("Eddy (English (UK))"));
        assert_eq!(voice("en-GB").as_deref(), Some("Eddy (English (UK))"));
        assert_eq!(voice("pt-BR").as_deref(), Some("Luciana"));
        assert_eq!(voice("zh-CN").as_deref(), Some("Meijia"));
        assert_eq!(voice("ja"), None);
        assert_eq!(say_voice("", "en"), None);

        assert_eq!(["pt-BR", "zh-TW", "ja"].map(espeak_voice), ["pt-br", "cmn", "ja"]);
    }

    #[test]
    fn the_newer_program_goes_first() {
        let folder = std::env::temp_dir().join(format!("bluecaster-voice-{}", std::process::id()));
        let (a, b) = (folder.join("a"), folder.join("b"));
        for dir in [&a, &b] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let path = std::env::join_paths([&a, &b]).unwrap();
        assert_eq!(installed(&path), None);
        std::fs::write(a.join("espeak"), "").unwrap();
        assert_eq!(installed(&path), Some(a.join("espeak")));
        std::fs::write(b.join("espeak-ng"), "").unwrap();
        assert_eq!(installed(&path), Some(b.join("espeak-ng")));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// With whatever this machine has, maybe nothing
    #[test]
    fn a_word_is_spoken_where_there_is_a_voice() {
        if !available() {
            println!("no voice here: nothing is checked");
            return;
        }
        for lang in ["en", "pt-BR", "zh-TW", "xx"] {
            let speech = crate::speech::speak("Front left", lang).unwrap();
            let loudest = speech.samples.iter().map(|s| s.unsigned_abs()).max();
            println!("{lang}: {} samples at {} Hz, up to {loudest:?}", speech.samples.len(), speech.rate);
            assert!(speech.samples.len() as u32 > speech.rate / 4 && loudest > Some(1000));
        }
    }
}
