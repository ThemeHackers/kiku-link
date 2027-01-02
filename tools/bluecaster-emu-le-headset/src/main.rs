//! Emulated LE Audio headphones, or one earbud, on a virtual adapter of
//! `bluecaster-emu`. What they do is in `headset.rs` and `ascs.rs`;
//! docs/emu-test-dev.md says how they are used.

#![forbid(unsafe_code)]

mod ascs;
mod client;
mod headset;
mod microphone;
mod quality;
mod roles;
mod set;
mod volume;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use bluecaster_emu_host::capture::Capture;
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Host, KeyRefusal, transport};

use ascs::Refused;
use client::Script;
use headset::{Description, Headset, Later};
use microphone::{HZ_16000, HZ_32000};
use roles::Gaming;
use set::{Change, Lock, Member};
use volume::{Press, Volume};

const USAGE: &str = "\
bluecaster-emu-le-headset --transport tcp:HOST:PORT [options]

  --transport tcp:HOST:PORT  a virtual adapter of bluecaster-emu
  --name NAME                (default: BlueCaster LE)
  --locations N              1: front left, 2: front right, 3: both, 0: none, for mono (default: 3)
  --endpoints N              how many streams it takes (default: 2)
  --channels N[,N]           how many channels a stream may have (default: 1,2)
  --game-codec               lists the codec of Game Mode, too
  --microphone HZ[,HZ]       has a microphone, which sends a tone: 16000, 32000
  --tmap-role BITS           what it is for (default: 0x0008, it plays media)
  --gmap-role BITS           ... in games
  --game-features BITS       what it can do as a game terminal, with --gmap-role
  --read-roles               asks the client what it is for
  --privacy                  advertises with private addresses, a new one after each link
  --targeted                 asks known devices to connect
  --contexts BITS            what it takes audio for (default: 0x000f)
  --contexts-after SECONDS   takes no audio until this long after the first connection
  --refuse-enable WHICH      all, game or short-frames: these streams cannot be enabled
  --release-waits            a released stream stays until its isochronous stream is gone
  --drop-link-after SECONDS  ends the first link after this long
  --reencryption HOW         what happens when the second link is encrypted: no-key or ends-link
  --battery LEVEL            has a battery, in percent
  --battery-change SECONDS:LEVEL
                             the level changes this long after the first connection
  --set KEY                  is one of a coordinated set, whose key it gives plaintext or encrypted
  --set-rank N               ... its place in it (default: 1)
  --set-size N               ... how many there are (default: 2)
  --set-lock-denied N        ... refuses to be locked this many times
  --set-no-lock              ... cannot be locked
  --set-not-shown            ... does not say so in its advertisements
  --set-change SECONDS:WHAT  ... tells of a change this long after the first connection: size:N,
                             rank:N, key, late-key (the first read of it is empty), broken-key
                             (too short) or wrong-key (not the one that is read then). May be
                             given more than once
  --out-of-range             does not advertise at all
  --volume LEVEL             has a volume, 0 to 255
  --muted                    ... and is muted
  --press SECONDS:LEVEL      a button sets the volume this long after the first connection
  --press-before-write LEVEL ... just before the client first sets it
  --press-after-write LEVEL  ... just after that
  --volume-counter-jumps SECONDS
                             the change counter changes this long after the client first read it
  --client SCRIPT            uses a service of the client on the first link: SERVICE/STEP,STEP,
                             with the steps read, read:UUID, subscribe, subscribe:LAST,
                             write:UUID:HEX, ask:UUID:HEX (waits for the notification),
                             tell:UUID:HEX (the same without a response), await:UUID,
                             race:UUID:ASKED:HEX, hash and sleep:SECONDS
  --client-again SCRIPT      ... on those after it
  --att-mtu N                the longest ATT packet it takes
  --services-change          has one more service from the second link on
  --no-database-hash         ... and no hash that tells it
  --sony-quality MODE        has Sony's setting for the link: 0, high reliability, or 2, low latency.
                             A change ends the link
  --silent-gatt              answers no request for its services
  --capture FILE             writes its HCI traffic to a .pklg file, including addresses and keys
  --capture-after-links N    leaves out the first N links

Prints READY and its address once it can be connected to, then one line per event.";

struct Args {
    transport: String,
    description: Description,
    capture: Option<PathBuf>,
    capture_after_links: u32,
}

fn number<T: std::str::FromStr>(text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("{text}: not a number it takes"))
}

/// Bits in hexadecimal, with 0x
fn bits(text: &str) -> Result<u16, String> {
    let digits = text.strip_prefix("0x").and_then(|digits| u16::from_str_radix(digits, 16).ok());
    digits.ok_or_else(|| format!("{text}: expected 0x and hexadecimal digits"))
}

fn byte(text: &str) -> Result<u8, String> {
    bits(text)?.try_into().map_err(|_| format!("{text}: more than 8 bits"))
}

fn seconds(text: &str) -> Result<Duration, String> {
    Duration::try_from_secs_f64(number(text)?).map_err(|e| format!("{text}: {e}"))
}

fn percent(text: &str) -> Result<u8, String> {
    number(text).ok().filter(|level| *level <= 100).ok_or_else(|| format!("{text}: expected 0 to 100"))
}

/// None: the usage was asked for
fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut transport = None;
    let (mut capture, mut capture_after_links) = (None, 0);
    let mut d = Description::default();
    let mut features = None;
    let mut member = Member {
        encrypted: false,
        size: 2,
        rank: 1,
        shown: true,
        lock: Some(Lock::default()),
        tells_rank: false,
        new_key: false,
    };
    let (mut in_set, mut volume) = (false, None::<Volume>);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg}: a value is missing"));
        match arg.as_str() {
            "--help" | "-h" => return Ok(None),
            "--transport" => {
                let given = value()?;
                let address = given.strip_prefix("tcp:");
                transport = Some(address.ok_or_else(|| format!("{given}: expected tcp:HOST:PORT"))?.to_string());
            }
            "--name" => d.name = value()?,
            "--locations" => d.locations = number(&value()?)?,
            "--endpoints" => d.endpoints = number(&value()?)?,
            "--channels" => {
                d.channel_counts = value()?.split(',').map(number).collect::<Result<_, _>>()?;
                if d.channel_counts.iter().any(|n| !(1..=8).contains(n)) {
                    return Err("--channels: expected 1 to 8".into());
                }
            }
            "--game-codec" => d.game_codec = true,
            "--microphone" => {
                let rate = |hz: &str| match hz {
                    "16000" => Ok(HZ_16000),
                    "32000" => Ok(HZ_32000),
                    _ => Err(format!("{hz}: expected 16000 or 32000")),
                };
                d.microphone = value()?.split(',').map(rate).collect::<Result<_, _>>()?;
            }
            "--tmap-role" => d.tmap_role = bits(&value()?)?,
            "--gmap-role" => d.gaming = Some(Gaming { role: byte(&value()?)?, features: 0 }),
            "--game-features" => features = Some(byte(&value()?)?),
            "--read-roles" => d.reads_roles = true,
            "--contexts" => d.contexts = bits(&value()?)?,
            "--privacy" => d.privacy = true,
            "--targeted" => d.targeted = true,
            "--contexts-after" => d.contexts_after = Some(seconds(&value()?)?),
            "--refuse-enable" => {
                d.refused = Some(match value()?.as_str() {
                    "all" => Refused::All,
                    "game" => Refused::Game,
                    "short-frames" => Refused::ShortFrames,
                    other => return Err(format!("{other}: expected all, game or short-frames")),
                });
            }
            "--release-waits" => d.release_waits = true,
            "--drop-link-after" => d.drops_after = Some(seconds(&value()?)?),
            "--reencryption" => {
                d.reencryption = Some(match value()?.as_str() {
                    "no-key" => KeyRefusal::NoKey,
                    "ends-link" => KeyRefusal::EndsLink,
                    other => return Err(format!("{other}: expected no-key or ends-link")),
                });
            }
            "--battery" => d.battery = Some(percent(&value()?)?),
            "--battery-change" => {
                let given = value()?;
                let (after, level) = given.split_once(':').ok_or("--battery-change: expected SECONDS:LEVEL")?;
                d.battery_change = Some((seconds(after)?, percent(level)?));
            }
            "--set" => {
                in_set = true;
                member.encrypted = match value()?.as_str() {
                    "plaintext" => false,
                    "encrypted" => true,
                    other => return Err(format!("{other}: expected plaintext or encrypted")),
                };
            }
            "--set-rank" => member.rank = number(&value()?)?,
            "--set-size" => member.size = number(&value()?)?,
            "--set-lock-denied" => member.lock = Some(Lock::denying(number(&value()?)?)),
            "--set-no-lock" => member.lock = None,
            "--set-not-shown" => member.shown = false,
            "--set-change" => {
                let given = value()?;
                let (after, what) = given.split_once(':').ok_or("--set-change: expected SECONDS:WHAT")?;
                let change = Change::parse(what)?;
                member.tells_rank |= matches!(change, Change::Rank(_));
                d.set_changes.push((seconds(after)?, change));
            }
            "--out-of-range" => d.out_of_range = true,
            "--volume" => volume = Some(Volume::new(number(&value()?)?)),
            "--muted" | "--press" | "--press-before-write" | "--press-after-write" | "--volume-counter-jumps" => {
                let volume = volume.as_mut().ok_or_else(|| format!("{arg} comes after --volume"))?;
                match arg.as_str() {
                    "--muted" => volume.muted = true,
                    "--press" => {
                        let given = value()?;
                        let (after, level) = given.split_once(':').ok_or("--press: expected SECONDS:LEVEL")?;
                        volume.presses.push((seconds(after)?, number(level)?));
                    }
                    "--press-before-write" => volume.press_at_write = Some((Press::Before, number(&value()?)?)),
                    "--press-after-write" => volume.press_at_write = Some((Press::After, number(&value()?)?)),
                    _ => volume.counter_jumps = Some(seconds(&value()?)?),
                }
            }
            "--client" => d.scripts[0] = Some(Script::parse(&value()?)?),
            "--client-again" => d.scripts[1] = Some(Script::parse(&value()?)?),
            "--att-mtu" => d.att_mtu = Some(number(&value()?)?),
            "--services-change" => d.services_change = true,
            "--no-database-hash" => d.no_database_hash = true,
            "--sony-quality" => {
                let mode = number(&value()?)?;
                d.quality =
                    Some(if matches!(mode, 0 | 2) { mode } else { return Err(format!("{mode}: expected 0 or 2")) });
            }
            "--silent-gatt" => d.silent = true,
            "--capture" => capture = Some(value()?.into()),
            "--capture-after-links" => capture_after_links = number(&value()?)?,
            _ => return Err(format!("{arg}: unknown argument")),
        }
    }
    if let Some(features) = features {
        d.gaming.as_mut().ok_or("--game-features needs --gmap-role")?.features = features;
    }
    d.member = in_set.then_some(member);
    d.volume = volume;
    let transport = transport.ok_or("no --transport given")?;
    Ok(Some(Args { transport, description: d, capture, capture_after_links }))
}

fn run(args: Args) -> Result<(), String> {
    let create = |path: &PathBuf| Capture::create(path).map_err(|e| format!("{}: {e}", path.display()));
    let capture = args.capture.as_ref().map(create).transpose()?;
    let capture = capture.map(|c| c.after_links(args.capture_after_links));
    let link = transport::tcp(&args.transport).map_err(|e| format!("{}: {e}", args.transport))?;
    let host = Host::new(args.description.config(), KeyStore::in_memory());
    let (sender, put_off) = channel();
    let name = args.description.name.clone();
    let runtime = Runtime::start(link, host, Headset::new(args.description, sender), capture)?;
    let address = runtime.with(Headset::turn_on);
    println!("READY tcp:{} address={address}", args.transport);
    // Its threads do the rest, until it is stopped. This one does what is due
    let mut due: Vec<(Instant, Later)> = Vec::new();
    loop {
        due.sort_by_key(|(at, _)| *at);
        let wait = due.first().map_or(Duration::MAX, |(at, _)| at.saturating_duration_since(Instant::now()));
        match put_off.recv_timeout(wait) {
            Ok((after, what)) => due.push((Instant::now() + after, what)),
            Err(RecvTimeoutError::Timeout) => {
                let (_, what) = due.remove(0);
                match what {
                    Later::ReadRoles(link) => {
                        let (runtime, name) = (runtime.clone(), name.clone());
                        std::thread::spawn(move || match roles::read(&runtime, link) {
                            Ok(lines) => lines.iter().for_each(|line| println!("{name}: {line}")),
                            Err(e) => println!("{name}: problem: reading the roles of the client: {e}"),
                        });
                    }
                    Later::RunScript(link, count) => {
                        let (runtime, name) = (runtime.clone(), name.clone());
                        if let Some(script) = runtime.with(|headset, _| headset.script(count)) {
                            let say = move |line: &str| println!("{name}: client {count}: {line}");
                            std::thread::spawn(move || script.run(&runtime, link, &say));
                        }
                    }
                    what => runtime.with(|headset, host| headset.act(host, what)),
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                runtime.end_capture();
                return Ok(());
            }
        }
    }
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let Err(e) = run(args) else { return ExitCode::SUCCESS };
    eprintln!("{e}");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_read() {
        let of = |text: &str| parse(text.split_whitespace().map(str::to_owned));
        let args =
            of("--transport tcp:x --locations 1 --endpoints 1 --channels 1 --battery-change 4:55 --refuse-enable game");
        let Args { transport, description: d, .. } = args.unwrap().unwrap();
        assert_eq!((transport.as_str(), d.locations, d.endpoints, d.channel_counts), ("x", 1, 1, vec![1]));
        assert_eq!((d.battery_change, d.refused), (Some((Duration::from_secs(4), 55)), Some(Refused::Game)));
        let games =
            "--transport tcp:x --gmap-role 0x02 --game-features 0x3C --microphone 16000,32000 --contexts 0x0006";
        let Args { description: d, .. } = of(games).unwrap().unwrap();
        assert_eq!((d.gaming, d.contexts), (Some(Gaming { role: 2, features: 0x3C }), 6));
        assert_eq!(d.microphone, [HZ_16000, HZ_32000]);
        let earbud = "--transport tcp:x --set encrypted --set-rank 2 --set-lock-denied 3 --set-change 3:rank:1 \
                      --set-change 4:key --volume 100 --press 6:200 --press-after-write 40 --client 1849/read --att-mtu 64";
        let Args { description: d, .. } = of(earbud).unwrap().unwrap();
        let member = Member {
            encrypted: true,
            size: 2,
            rank: 2,
            shown: true,
            lock: Some(Lock::denying(3)),
            tells_rank: true,
            new_key: false,
        };
        let changes = [(3, Change::Rank(1)), (4, Change::Key)].map(|(at, what)| (Duration::from_secs(at), what));
        assert_eq!(d.set_changes, changes);
        let volume = Volume {
            presses: vec![(Duration::from_secs(6), 200)],
            press_at_write: Some((Press::After, 40)),
            ..Volume::new(100)
        };
        assert_eq!((d.member, d.volume, d.att_mtu), (Some(member), Some(volume), Some(64)));
        assert!(d.scripts[0].is_some() && d.scripts[1].is_none());
        assert!(of("--help").unwrap().is_none());
        for wrong in [
            "",
            "--transport usb:0",
            "--transport tcp:x --channels 0",
            "--transport tcp:x --contexts-after -1",
            "--transport tcp:x --battery 101",
            "--transport tcp:x --microphone 48000",
            "--transport tcp:x --contexts 6",
            "--transport tcp:x --gmap-role 0x100",
            "--transport tcp:x --game-features 0x3C",
            "--transport tcp:x --reencryption never",
            "--transport tcp:x --set open",
            "--transport tcp:x --set plaintext --set-change key",
            "--transport tcp:x --muted",
            "--transport tcp:x --sony-quality 1",
            "--transport tcp:x --client 1849",
        ] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
    }
}
