//! Pairing over LE with headphones that also have BR/EDR: the link key it
//! leaves is the one the headphones made, and a classic link authenticates
//! with it. One pair of headphones, several runs of BlueCaster with the same
//! settings folder.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use crate::case::{Headset, LogCheck};
use crate::headphones::describe;
use crate::process::{Exit, Running};
use crate::stage::{Outcome, Stage};
use crate::suites::codecs::strings;
use crate::{BLUECASTER_ADDRESS, SINK_ADDRESS, checks, os, read_text, regex};

const LIMIT: Duration = Duration::from_secs(120);
/// How long a run streams
const SECONDS: &str = "3";
/// BlueCaster's type of a key from an unauthenticated pairing with Secure
/// Connections
const UNAUTHENTICATED: u8 = 7;
/// A key taken over from Windows
pub const SEEDED: &str = "00112233445566778899aabbccddeeff";

/// One start of BlueCaster, or what comes before it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    /// [`SEEDED`] is written as older builds did, in plain text
    Seed,
    /// The same, as a key whose pairing was authenticated, which one with
    /// BlueCaster itself never is
    SeedAuthenticated,
    Le,
    Classic,
}

impl Run {
    pub fn name(self) -> &'static str {
        match self {
            Run::Seed | Run::SeedAuthenticated => "seed",
            Run::Le => "le",
            Run::Classic => "classic",
        }
    }

    /// BlueCaster's type of the key it writes; None: it is a run
    fn seeds(self) -> Option<u8> {
        match self {
            Run::Seed => Some(4),
            Run::SeedAuthenticated => Some(8),
            Run::Le | Run::Classic => None,
        }
    }
}

/// What BlueCaster has as the link key after the last LE pairing
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKey {
    /// The one the headphones made
    Derived,
    /// What it had before
    Unchanged,
    /// None: the one from before is gone
    Dropped,
}

/// BlueCaster's own stack, used elsewhere, does not log how it derives a key.
/// That the headphones have the same key shows it, too
const ONLY_ON_WINDOWS: &[&str] = &["h6 key", "h7 key"];

#[derive(Debug, Clone, Copy)]
pub struct LePairingCase {
    /// Options of the headphones (`headphones.rs`)
    pub sink: &'static [&'static [&'static str]],
    pub runs: &'static [Run],
    pub key: LinkKey,
    pub logs: &'static [LogCheck],
}

/// The keys BlueCaster has for its adapter by address, with their types
type Keys = BTreeMap<String, (String, u8)>;

fn read_keys(text: &str) -> Keys {
    let entry = |line: &str| {
        // An adapter's own file has a fourth word on some lines: where the key
        // is from
        let words: Vec<&str> = line.split_whitespace().collect();
        let [address, key, kind, ..] = words[..] else { return None };
        Some((address.replace('-', ":"), (key.to_lowercase(), kind.parse().ok()?)))
    };
    text.lines().filter(|l| !l.starts_with('#')).filter_map(entry).collect()
}

fn keys_of(config: &Path) -> Result<Keys, String> {
    let folder = config.join("pairing");
    // The adapter's own file, which starts as a copy of the one for all
    let own = format!("link_keys_{}.txt", BLUECASTER_ADDRESS.replace(':', ""));
    let Some(path) = [own.as_str(), "link_keys.txt"].map(|name| folder.join(name)).into_iter().find(|p| p.exists())
    else {
        return Ok(Keys::new()); // no key yet
    };
    let data = os::read_secret(&path)?;
    Ok(read_keys(&String::from_utf8_lossy(&data)))
}

pub fn run(stage: &Stage, case: &LePairingCase) -> Result<Outcome, String> {
    let (mut devices, ports) = stage.headphones(&Headset::new(describe(&strings(case.sink))?))?;
    let config = stage.out.join("config");
    let mut outcome = Outcome::default();
    let mut keys = Vec::new();
    for (run, number) in case.runs.iter().zip(1..) {
        let name = format!("bluecaster-{number}-{}", run.name());
        if let Some(kind) = run.seeds() {
            let pairing = config.join("pairing");
            let line = format!("{} {SEEDED} {kind}\n", SINK_ADDRESS.replace(':', "-"));
            std::fs::create_dir_all(&pairing)
                .and_then(|()| std::fs::write(pairing.join("link_keys.txt"), line))
                .map_err(|e| format!("{}: {e}", pairing.display()))?;
        } else {
            let exit = start(stage, &name, &config, *run, ports[0])?.finish(LIMIT);
            // An LE run ends with an error after the pairing: these headphones
            // have no LE Audio services
            if exit == Exit::Timeout || *run == Run::Classic && !exit.ok() {
                outcome.failures.push(format!("run {number} ({}): BlueCaster exited with {exit}", run.name()));
            }
        }
        keys.push(keys_of(&config)?);
    }
    devices.iter_mut().for_each(Running::stop);
    let logs = case.logs.iter().filter(|check| cfg!(windows) || !ONLY_ON_WINDOWS.contains(&check.text));
    outcome.failures.extend(logs.filter_map(|check| checks::log(&stage.out, check)));
    outcome.failures.extend(judge(case, &keys, &read_text(&stage.out.join("sink.log"))));
    let stored = keys_after_le(case, &keys).1.is_some();
    outcome.detail = format!("link key after the LE pairing: {}", if stored { "stored" } else { "none" });
    Ok(outcome)
}

fn start(stage: &Stage, name: &str, config: &Path, run: Run, port: u16) -> Result<Running, String> {
    let capture = stage.out.join(format!("{name}.pklg"));
    let adapter = format!("127.0.0.1:{port}");
    let mut args = vec!["--cli", "--hci-tcp", &adapter, "-d", SINK_ADDRESS, "--test-tone", "--duration", SECONDS];
    args.extend(["--hci-capture-keep", "audio", "--hci-capture"]);
    let mut args: Vec<String> = args.into_iter().map(String::from).collect();
    args.push(capture.to_string_lossy().into_owned());
    let rest: &[&str] = if run == Run::Le { &["--le-audio"] } else { &["-c", "sbc"] };
    args.extend(rest.iter().map(|a| a.to_string()));
    stage.core(name, config, &args, &[("BLUECASTER_LOG", "debug")])
}

type Key<'a> = Option<&'a (String, u8)>;

/// The headphones' link key at BlueCaster before and after the last LE pairing
fn keys_after_le<'a>(case: &LePairingCase, keys: &'a [Keys]) -> (Key<'a>, Key<'a>) {
    let last = case.runs.iter().rposition(|r| *r == Run::Le).unwrap_or_default();
    let of = |i: usize| keys.get(i).and_then(|k| k.get(SINK_ADDRESS));
    (last.checked_sub(1).and_then(of), of(last))
}

/// `keys`: what BlueCaster kept after each run
fn judge(case: &LePairingCase, keys: &[Keys], sink_log: &str) -> Vec<String> {
    let mut failures = Vec::new();
    let (before, after) = keys_after_le(case, keys);
    let told = regex("LE pairing: link key ([0-9a-f]{32}|-)");
    match told.captures_iter(sink_log).last().map(|c| c[1].to_string()) {
        None => failures.push("sink.log: no LE pairing".into()),
        Some(made) => match case.key {
            LinkKey::Derived => {
                if after != Some(&(made.clone(), UNAUTHENTICATED)) {
                    failures.push(format!("after the LE pairing BlueCaster keeps {after:?}, the sink made {made}"));
                }
                if before.is_some() && before.map(|k| &k.0) == after.map(|k| &k.0) {
                    failures.push("the classic key was not replaced".into());
                }
            }
            LinkKey::Unchanged if made != "-" || before != after => {
                failures.push(format!("a link key nobody agreed to: sink {made}, BlueCaster {after:?}"));
            }
            LinkKey::Dropped if before.is_none() || after.is_some() => {
                failures.push(format!("the older key {before:?} not dropped: {after:?}"));
            }
            LinkKey::Unchanged | LinkKey::Dropped => {}
        },
    }
    let others = keys.iter().flat_map(BTreeMap::keys).filter(|a| *a != SINK_ADDRESS).count();
    if others != 0 {
        failures.push(format!("link keys of {others} other address(es)"));
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    const MADE: &str = "0102030405060708090a0b0c0d0e0f10";

    fn kept(key: &str, kind: u8) -> Keys {
        read_keys(&format!("# address key type\n{} {} {kind}\n", SINK_ADDRESS.replace(':', "-"), key.to_uppercase()))
    }

    fn judged(key: LinkKey, keys: &[Keys], made: &str) -> Vec<String> {
        let case = LePairingCase { sink: &[], runs: &[Run::Seed, Run::Le], key, logs: &[] };
        judge(&case, keys, &format!("LE pairing: link key {made}\n"))
    }

    #[test]
    fn a_wrong_link_key_fails() {
        let seeded = kept(SEEDED, 4);
        let none = Vec::<String>::new();
        assert_eq!(judged(LinkKey::Derived, &[seeded.clone(), kept(MADE, 7)], MADE), none);
        assert_eq!(judged(LinkKey::Unchanged, &[seeded.clone(), seeded.clone()], "-"), none);
        assert_eq!(judged(LinkKey::Dropped, &[seeded.clone(), Keys::new()], MADE), none);
        for (key, after, made, why) in [
            (LinkKey::Derived, kept(MADE, 4), MADE, "after the LE pairing"),
            (LinkKey::Derived, kept(MADE, 7), SEEDED, "after the LE pairing"),
            (LinkKey::Derived, seeded.clone(), MADE, "after the LE pairing"),
            (LinkKey::Unchanged, kept(MADE, 7), "-", "a link key nobody agreed to"),
            (LinkKey::Unchanged, seeded.clone(), MADE, "a link key nobody agreed to"),
            (LinkKey::Dropped, seeded.clone(), MADE, "the older key"),
        ] {
            let failures = judged(key, &[seeded.clone(), after], made);
            assert!(failures.first().is_some_and(|f| f.starts_with(why)), "{key:?}: {failures:?}");
        }
        let case = LePairingCase { sink: &[], runs: &[Run::Le], key: LinkKey::Derived, logs: &[] };
        assert_eq!(judge(&case, &[Keys::new()], "nothing"), ["sink.log: no LE pairing"]);
        let copied = format!("{} {MADE} 7 copied", SINK_ADDRESS.replace(':', "-"));
        assert_eq!(read_keys(&copied), kept(MADE, 7));
        let mut others = kept(MADE, 7);
        others.insert("00:A2:D0:00:00:09".into(), (MADE.into(), 7));
        let told = format!("LE pairing: link key {MADE}\n");
        assert_eq!(judge(&case, &[others], &told), ["link keys of 1 other address(es)"]);
    }
}
