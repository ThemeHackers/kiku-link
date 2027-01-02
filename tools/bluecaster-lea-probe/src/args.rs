//! The command line.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use bluecaster_emu_usb::Choice;

use crate::ascs::Preferred;
use crate::player::Play;
use crate::profile;

pub const USAGE: &str = "\
bluecaster-lea-probe --transport ADAPTER [options]

Poses as LE Audio headphones and records what a phone, a PC or a USB dongle
sets up and sends. Pair the source with \"LEA Probe\". Ctrl+C stops the probe.

  --transport ADAPTER   the Bluetooth adapter to use:
                          usb:VENDOR:PRODUCT or usb:N  over USB
                          hciN                         an adapter that Linux controls
                          tcp:HOST:PORT                a virtual adapter
  --firmware-dir DIR    firmware for the USB adapter (default: BlueCaster's
                        firmware folder)
  --profile NAME        the headphones to pose as: earfun-air-pro-4 (default)
  --name NAME           the Bluetooth name (default: \"LEA Probe\")
  --out DIR             where the records go (default: lea_probe next to this
                        program). They contain Bluetooth addresses and keys
  --keys FILE           where pairings are kept (default: lea_probe_keys.json
                        next to this program)
  --save-sdus N         saves the first N SDUs of each stream (default 2000;
                        0 saves none)
  --no-mic              leaves out the microphone
  --mic-fill BYTE       sends microphone data that consists of this byte only,
                        such as 0 or 0xFF
  --no-classic          LE only: hides the probe from classic Bluetooth
  --adv-interval MS     the advertising interval, 20-10240 (default 100)
  --stats-every SECONDS how often to log statistics (default 5)
  --preferred-framing N, --preferred-rtn N, --preferred-latency MS
                        the QoS settings the probe asks for (default 0, 2, 20)
  --play DEVICE         also plays LC3 audio on this output: a number from --list-audio, or part of a name
  --play-volume PERCENT the playback volume (default 50)
  --play-buffer MS      the playback buffer (default 40)
  --list-audio          lists the audio outputs";

/// Longer names do not fit into an advertisement
const LONGEST_NAME: usize = 29;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// The address of a virtual adapter
    Tcp(String),
    /// Of Linux: the number in `hciN`
    System(u16),
    /// With the text it was given as
    Usb(Choice, String),
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Link::Tcp(address) => write!(f, "tcp:{address}"),
            Link::System(number) => write!(f, "hci{number}"),
            Link::Usb(_, adapter) => write!(f, "usb:{adapter}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub link: Link,
    pub firmware_dir: Option<PathBuf>,
    pub profile: String,
    pub name: Option<String>,
    pub out: PathBuf,
    pub keys: PathBuf,
    pub save_sdus: u32,
    pub microphone: bool,
    pub mic_fill: Option<u8>,
    pub classic: bool,
    /// In slots of 0.625 ms
    pub advertising_interval: u16,
    pub stats_every: Duration,
    pub preferred: Preferred,
    pub play: Option<Play>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Task {
    Probe(Box<Args>),
    ListAudio,
    Help,
}

fn number(name: &str, value: &str, least: f64, most: f64) -> Result<f64, String> {
    let number = value.parse().ok().filter(|n: &f64| (least..=most).contains(n));
    number.ok_or_else(|| format!("{name}: expected a number from {least} to {most}, got {value}"))
}

fn whole<T: TryFrom<u32>>(name: &str, value: &str, most: u32) -> Result<T, String> {
    let digits = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X"));
    let number = digits.map_or_else(|| value.parse().ok(), |hex| u32::from_str_radix(hex, 16).ok());
    let number = number.filter(|n| *n <= most).and_then(|n| T::try_from(n).ok());
    number.ok_or_else(|| format!("{name}: expected a whole number from 0 to {most}, got {value}"))
}

fn link(text: &str) -> Result<Link, String> {
    let wrong = || format!("{text}: expected usb:VENDOR:PRODUCT, usb:N, hciN or tcp:HOST:PORT");
    if let Some(number) = text.strip_prefix("hci") {
        return number.parse().map(Link::System).map_err(|_| wrong());
    }
    match text.split_once(':') {
        Some(("tcp" | "tcp-client", address)) => Ok(Link::Tcp(address.into())),
        Some(("usb", adapter)) => Ok(Link::Usb(adapter.parse()?, adapter.into())),
        _ => Err(wrong()),
    }
}

pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Task, String> {
    let beside = |name: &str| std::env::current_exe().map(|exe| exe.with_file_name(name)).unwrap_or(name.into());
    let mut transport = None;
    let mut parsed = Args {
        link: Link::System(0),
        firmware_dir: None,
        profile: profile::NAMES[0].into(),
        name: None,
        out: beside("lea_probe"),
        keys: beside("lea_probe_keys.json"),
        save_sdus: 2000,
        microphone: true,
        mic_fill: None,
        classic: true,
        advertising_interval: 160,
        stats_every: Duration::from_secs(5),
        preferred: Preferred { framing: 0, retransmissions: 2, latency: 20 },
        play: None,
    };
    let mut play = Play { device: String::new(), gain: 0.5, buffer_ms: 40 };
    while let Some(arg) = args.next() {
        // --name VALUE or --name=VALUE
        let (name, mut given) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name.to_string(), Some(value.to_string())),
            _ => (arg, None),
        };
        let mut value = || given.take().or_else(|| args.next()).ok_or_else(|| format!("{name}: missing value"));
        match name.as_str() {
            "--help" | "-h" => return Ok(Task::Help),
            "--list-audio" => return Ok(Task::ListAudio),
            "--transport" => transport = Some(link(&value()?)?),
            // The second is the name it had in the first version
            "--firmware-dir" | "--rtk-firmware-dir" => parsed.firmware_dir = Some(value()?.into()),
            "--profile" => {
                parsed.profile = value()?;
                if profile::named(&parsed.profile).is_none() {
                    return Err(format!("--profile: expected {}, got {}", profile::NAMES.join(" or "), parsed.profile));
                }
            }
            "--name" => {
                let text = value()?;
                if text.is_empty() || text.len() > LONGEST_NAME {
                    return Err(format!("--name: expected 1 to {LONGEST_NAME} bytes"));
                }
                parsed.name = Some(text);
            }
            "--out" => parsed.out = value()?.into(),
            "--keys" => parsed.keys = value()?.into(),
            "--save-sdus" => parsed.save_sdus = whole(&name, &value()?, u32::MAX)?,
            "--no-mic" => parsed.microphone = false,
            "--mic-fill" => parsed.mic_fill = Some(whole(&name, &value()?, 0xFF)?),
            "--no-classic" => parsed.classic = false,
            "--adv-interval" => {
                parsed.advertising_interval = (number(&name, &value()?, 20.0, 10240.0)? / 0.625).round() as u16;
            }
            "--stats-every" => {
                parsed.stats_every = Duration::from_secs_f64(number(&name, &value()?, 0.1, 86400.0)?);
            }
            "--preferred-framing" => parsed.preferred.framing = whole(&name, &value()?, 1)?,
            "--preferred-rtn" => parsed.preferred.retransmissions = whole(&name, &value()?, 0xFF)?,
            "--preferred-latency" => parsed.preferred.latency = whole(&name, &value()?, 0x0FA0)?,
            "--play" => {
                play.device = value()?;
                parsed.play = Some(play.clone());
            }
            "--play-volume" => play.gain = number(&name, &value()?, 0.0, 1000.0)? as f32 / 100.0,
            "--play-buffer" => play.buffer_ms = number(&name, &value()?, 1.0, 10_000.0)? as u32,
            _ => return Err(format!("{name}: unknown option")),
        }
        if given.is_some() {
            return Err(format!("{name} does not take a value"));
        }
    }
    parsed.play = parsed.play.map(|chosen| Play { device: chosen.device, ..play });
    if parsed.mic_fill.is_some() && !parsed.microphone {
        return Err("--mic-fill and --no-mic cannot be used together".into());
    }
    parsed.link = transport.ok_or("--transport is missing")?;
    Ok(Task::Probe(Box::new(parsed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Result<Task, String> {
        parse(text.split_whitespace().map(str::to_owned))
    }

    fn args(text: &str) -> Args {
        match of(text) {
            Ok(Task::Probe(args)) => *args,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn options_are_read() {
        assert_eq!(of("--list-audio"), Ok(Task::ListAudio));
        assert_eq!(of("--name x --help"), Ok(Task::Help));
        let a = args("--transport usb:0B05:1D70 --rtk-firmware-dir fw --mic-fill 0x0A --adv-interval 30");
        assert_eq!(a.link, Link::Usb(Choice::Id(0x0B05, 0x1D70), "0B05:1D70".into()));
        assert_eq!((a.firmware_dir, a.mic_fill, a.advertising_interval), (Some("fw".into()), Some(10), 48));
        assert_eq!((a.stats_every, a.save_sdus, a.microphone, a.classic), (Duration::from_secs(5), 2000, true, true));
        // In any order
        let play = args("--transport=hci1 --play 3 --play-volume 100 --no-mic").play;
        assert_eq!(play, Some(Play { device: "3".into(), gain: 1.0, buffer_ms: 40 }));
        for (text, expected) in
            [("tcp:a:1", "tcp:a:1"), ("tcp-client:a:1", "tcp:a:1"), ("hci12", "hci12"), ("usb:0", "usb:0")]
        {
            assert_eq!(args(&format!("--transport {text}")).link.to_string(), expected);
        }
    }

    #[test]
    fn wrong_options_are_told() {
        assert!(of("").is_err());
        for wrong in [
            "--transport hci",
            "--transport com3",
            "--transport usb:x",
            "--transport",
            "--profile x",
            "--mic-fill 256",
            "--mic-fill 0 --no-mic",
            "--no-mic=1",
            "--adv-interval 10",
            "--stats-every 0",
            "--preferred-framing 2",
            "--name 123456789012345678901234567890",
            "--lc3-dll x",
            "stray",
        ] {
            assert!(of(&format!("--transport hci0 {wrong}")).is_err(), "{wrong}");
        }
    }
}
